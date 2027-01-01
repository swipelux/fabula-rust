//! Steps take an item from raw to known, and the state of each is recorded.

use std::collections::BTreeMap;

use jiff::SignedDuration;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Clock, Config, Result, Stop, Store, audience, collect, id, store};

/// The kernel's own step: the document, who took part and who may read it, in one transaction.
pub const PARSE: &str = "parse";
/// Failures after which a step waits for a person.
const TRIES: i64 = 3;
/// Items whose results are written in one transaction.
const GROUP: usize = 100;
/// Groups of one step before the next step has its turn.
const TURN: usize = 10;

/// What a step uses, so that a slow kind of work does not hold up the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    Machine,
    Model,
}

/// What happens to finished work when the step itself changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnChange {
    #[default]
    Rerun,
    /// The work stands, marked as made by an older version, until a person asks for it again: running it costs money.
    Keep,
}

/// The item a step works on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemRef {
    pub id: String,
    pub source: String,
    pub stream: String,
    pub external_id: String,
    pub rev: i64,
    pub shown: bool,
    pub audience: Option<i64>,
    /// Until when it was put off for this worker. When the queue says otherwise, someone has set it waiting anew.
    pub(crate) taken: String,
}

type Write = Box<dyn FnOnce(&Transaction<'_>) -> Result<Made> + Send>;

/// What a write says of its result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Made {
    /// The steps after it run again.
    New,
    /// It is as it was, in all that a model is shown. What a model made of it stands: asking again costs money.
    Same,
}

/// What a step found.
pub enum Done {
    /// Written together with the step's new state. If the item changed meanwhile it is dropped, and the step runs again.
    Write(Write),
    /// Not for this item, with why.
    Skip(String),
    /// Cannot be done now, through no fault of the item: what its source needs is not there. It is not a failed try.
    Later { why: String, wait: SignedDuration },
    /// Nor could any other item be done now: a budget is used up, a model is down. The whole step rests.
    Rest { why: String, wait: SignedDuration },
}

impl Done {
    pub fn write(work: impl FnOnce(&Transaction<'_>) -> Result<()> + Send + 'static) -> Self {
        Self::Write(Box::new(move |tx| work(tx).map(|()| Made::New)))
    }

    pub(crate) fn made(work: impl FnOnce(&Transaction<'_>) -> Result<Made> + Send + 'static) -> Self {
        Self::Write(Box::new(work))
    }
}

pub trait Step: Send + Sync {
    fn name(&self) -> &str;

    /// The step whose result this one reads.
    fn after(&self) -> &str {
        PARSE
    }

    fn lane(&self) -> Lane {
        Lane::Machine
    }

    /// All that shapes the result besides the item: a version, a prompt, a model's name. Most steps treat every source alike.
    fn made_with(&self, source: &str) -> String;

    fn on_change(&self) -> OnChange {
        OnChange::Rerun
    }

    /// The settings by which it passes an item over. When they change, what was passed over is looked at again.
    fn passes_over(&self) -> String {
        String::new()
    }

    /// Whether it runs again when an item gets another audience, or is hidden or shown again. A step that was skipped always
    /// does.
    fn minds_audience(&self) -> bool {
        self.lane() == Lane::Machine
    }

    /// Whether it puts on the labels by which the config's rules say who may read an item.
    fn decides_audience(&self) -> bool {
        false
    }

    /// The sources whose records give labels to the companies in them, and so to other items of these companies.
    fn labels_from(&self) -> Vec<String> {
        Vec::new()
    }

    /// Whether it has anything to do with items of this source, kind (`conversation`, `record`, …) and channel. Those it has nothing to do with are
    /// passed over all at once at the start, and not one by one: there may be a hundred thousand records beside a few hundred talks. What it goes by
    /// belongs into `passes_over`, so that they are looked at again when it changes.
    fn concerns(&self, _source: &str, _kind: &str, _channel: &str) -> bool {
        true
    }

    /// Works out the result. Holds no transaction, so it may take its time.
    fn run(&self, store: &Store, item: &ItemRef) -> Result<Done>;
}

/// The time an item is about: when it was said, or when it came in.
///
/// Records that give labels come before everything, as other items wait for them.
const NEWEST: &str = "(select case when exists (select 1 from step cross join json_each(step.labels_from) f where f.value = i.source)
         then 'first ' else '' end || coalesce(d.at, i.changed_at)
     from item i left join document d on d.item_id = i.id where i.id = ?2)";

/// Sets a step waiting for an item.
pub fn wake(tx: &Transaction<'_>, clock: &Clock, step: &str, item: &str, rev: i64) -> Result<()> {
    let now = clock.stamp();
    tx.prepare_cached(&format!(
        "insert into step_state (step, item_id, rev, made_with, state, due_at, at, newest)
         values (?1, ?2, ?3, '', 'waiting', ?4, ?4, {NEWEST})
         on conflict (step, item_id) do update set rev = excluded.rev, state = 'waiting', tries = 0, why = null,
             due_at = excluded.due_at, at = excluded.at, newest = excluded.newest",
    ))?
    .execute(params![step, item, rev, now])?;
    // A record that gives labels: until it is through, its company's other items may get another audience.
    tx.prepare_cached(
        "update meta set value = 'again' where key = 'labels_ready' and value = 'yes' and exists (
             select 1 from step cross join item i on i.id = ?1
             where step.decides_audience = 1 and i.source in (select value from json_each(step.labels_from)))",
    )?
    .execute([item])?;
    Ok(())
}

/// Why a step passed over what it says does not concern it. Who may read the item changes nothing in that.
const NOT_FOR_IT: &str = "it has nothing to do with these";

/// Sets waiting what must be done again now that an item has other readers.
pub(crate) fn wake_for_audience(tx: &Transaction<'_>, clock: &Clock, item: &str) -> Result<()> {
    tx.prepare_cached(
        "update step_state set state = 'waiting', tries = 0, due_at = ?2 where item_id = ?1 and step <> 'parse'
             and (state = 'skipped' and why is not ?3 or step in (select name from step where minds_audience = 1))",
    )?
    .execute([item, &clock.stamp(), NOT_FOR_IT])?;
    Ok(())
}

/// By what the steps that put labels on were made when they last ran, for each source.
const LABELLED_BY: &str = "labelled_by";
/// The sources that give labels, and by what each source's items were labelled.
type LabelledBy = (Vec<String>, BTreeMap<String, Vec<String>>);

/// The steps that run, and their order.
pub struct Engine<'a> {
    pub store: &'a Store,
    pub config: &'a Config,
    pub steps: &'a [std::sync::Arc<dyn Step>],
}

impl Engine<'_> {
    /// Brings the queue in line with the steps there are now: a step that is new waits for every item its forerunner is done
    /// with, and one that changed waits again, unless its work is to be kept.
    pub fn sync(&self) -> Result<()> {
        let now = self.store.clock.stamp();
        // Nothing to look through when the steps are those of the last start: a step that is done wakes the next by itself.
        let steps = self.fingerprint();
        if self.store.read(|db| store::get(db, "steps"))?.as_ref() == Some(&steps) {
            return Ok(());
        }
        self.store.write(|tx| {
            let passed = passed_over(tx)?;
            let there: Vec<(String, String, String)> = {
                let mut statement = tx.prepare("select distinct i.source, d.kind, d.channel from item i join document d on d.item_id = i.id")?;
                let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            tx.execute("delete from step", [])?;
            for step in self.steps {
                tx.execute(
                    "insert into step (name, after, minds_audience, passes_over, decides_audience, labels_from)
                     values (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        step.name(),
                        step.after(),
                        step.minds_audience(),
                        step.passes_over(),
                        step.decides_audience(),
                        serde_json::to_string(&step.labels_from())?
                    ],
                )?;
                for source in sources(tx)?.iter().filter(|_| step.on_change() == OnChange::Rerun) {
                    tx.execute(
                        "update step_state set state = 'waiting', tries = 0, due_at = ?3
                         where step = ?1 and made_with <> ?2 and state <> 'waiting'
                             and item_id in (select id from item where source = ?4)",
                        params![step.name(), step.made_with(source), now, source],
                    )?;
                }
                if passed.get(step.name()).is_some_and(|before| *before != step.passes_over()) {
                    tx.execute(
                        "update step_state set state = 'waiting', due_at = ?2 where step = ?1 and state = 'skipped'",
                        params![step.name(), now],
                    )?;
                }
                if step.name() != PARSE {
                    tx.execute(
                        "insert into step_state (step, item_id, rev, made_with, state, due_at, at, newest)
                         select ?1, before.item_id, before.rev, '', 'waiting', ?3, ?3, coalesce(d.at, i.changed_at)
                         from step_state before join item i on i.id = before.item_id
                         left join document d on d.item_id = before.item_id
                         where before.step = ?2 and before.state = 'done'
                         on conflict (step, item_id) do nothing",
                        params![step.name(), step.after(), now],
                    )?;
                }
                for (source, kind, channel) in &there {
                    if !step.concerns(source, kind, channel) {
                        tx.execute(
                            "update step_state set state = 'skipped', why = ?6, at = ?5
                             where step = ?1 and state = 'waiting' and item_id in (
                                 select i.id from item i join document d on d.item_id = i.id where i.source = ?2 and d.kind = ?3 and d.channel = ?4)",
                            params![step.name(), source, kind, channel, now, NOT_FOR_IT],
                        )?;
                    }
                }
            }
            // Looked at again when the queue is empty.
            let ready = self.labels_are_ready(tx)?;
            store::set(tx, audience::LABELS_READY, &ready)?;
            self.hold_unlabelled(tx)?;
            store::set(tx, "steps", &steps)
        })
    }

    /// How it stands with the labels after a start with other steps or sources. While those that put labels on are as they were, what is labelled stays so:
    /// else each new source would hide all that names a company until the last record was looked at again.
    fn labels_are_ready(&self, tx: &Transaction<'_>) -> Result<String> {
        let needed = self.label_sources();
        let steps = self.steps.iter().filter(|step| step.decides_audience());
        // By source, as a new one changes nothing for the others.
        let made_with = |source: &String| -> Vec<String> {
            steps.clone().map(|step| format!("{} {}", step.name(), step.made_with(source))).collect()
        };
        let now: BTreeMap<&String, Vec<String>> =
            self.config.sources.keys().map(|source| (source, made_with(source))).collect();
        let before = store::get(tx, LABELLED_BY)?;
        store::set(tx, LABELLED_BY, &json!([needed, now]).to_string())?;
        if needed.is_empty() {
            return Ok("yes".to_owned());
        }
        let before: Option<LabelledBy> = before.and_then(|before| serde_json::from_str(&before).ok());
        let same = before.is_some_and(|(from, by)| {
            from == needed && by.iter().all(|(source, by)| now.get(source).is_none_or(|now| now == by))
        });
        let was = store::get(tx, audience::LABELS_READY)?.unwrap_or_default();
        if !same || was != "yes" {
            return Ok(if same && was == "again" { was } else { "no".to_owned() });
        }
        let waits: bool = tx.query_row(
            "select exists (select 1 from step_state s join item i on i.id = s.item_id
                 where s.state in ('waiting', 'failed') and i.source in (select value from json_each(?1))
                     and s.step in (select name from step where decides_audience = 1 union select 'parse'))",
            [serde_json::to_string(&needed)?],
            |row| row.get(0),
        )?;
        Ok(if waits { "again" } else { "yes" }.to_owned())
    }

    /// What showed by labels that are being put on anew is held until they are.
    fn hold_unlabelled(&self, tx: &Transaction<'_>) -> Result<()> {
        if !self.config.has_label_rules() {
            return Ok(());
        }
        let mut statement = tx.prepare(
            "select i.id from item i where i.shown = 1 and exists (
                 select 1 from step where decides_audience = 1 and not exists (
                     select 1 from step_state s where s.step = step.name and s.item_id = i.id and s.rev = i.rev
                         and s.state in ('done', 'skipped')))",
        )?;
        let items = statement.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
        for item in items {
            audience::decide(tx, self.config, &self.store.clock, &item)?;
        }
        Ok(())
    }

    pub(crate) fn label_sources(&self) -> Vec<String> {
        self.steps.iter().filter(|step| step.decides_audience()).flat_map(|step| step.labels_from()).collect()
    }

    fn fingerprint(&self) -> String {
        let own = crate::collect::OWN.to_owned();
        let sources: Vec<&String> = self.config.sources.keys().chain([&own]).collect();
        let steps = self.steps.iter().map(|step| {
            let made_with: Vec<_> = sources.iter().map(|source| (source, step.made_with(source))).collect();
            let keeps = step.on_change() == OnChange::Keep;
            json!([
                step.name(),
                step.after(),
                step.minds_audience(),
                step.passes_over(),
                keeps,
                made_with,
                step.decides_audience(),
                step.labels_from()
            ])
        });
        id::hash_parts(&[&Value::from_iter(steps).to_string()])
    }

    /// Finished work that an older version of a step made and that was kept.
    pub fn outdated(&self, step: &dyn Step) -> Result<i64> {
        self.store.read(|db| {
            let mut all = 0;
            for source in sources(db)? {
                let sql =
                    "select count(*) from step_state where step = ?1 and made_with <> ?2 and state = 'done'
                               and item_id in (select id from item where source = ?3)";
                all += db.query_row(sql, params![step.name(), step.made_with(&source), source], |row| {
                    row.get::<_, i64>(0)
                })?;
            }
            Ok(all)
        })
    }

    /// Gives a step's stuck and failed items another three tries.
    pub fn retry(&self, step: &str) -> Result<usize> {
        self.store.write(|tx| {
            tx.execute("update step set rests_until = null where name = ?1", [step])?;
            Ok(tx.execute(
                "update step_state set state = 'waiting', tries = 0, due_at = ?2
                 where step = ?1 and state in ('stuck', 'failed')",
                [step, &self.store.clock.stamp()],
            )?)
        })
    }

    /// Ends the rest of the steps that ask a model: when Fabula starts, its budget may be another, or whoever runs it put the model right.
    pub fn end_rests(&self) -> Result<()> {
        self.store.write(|tx| {
            tx.execute("update step set rests_until = null", [])?;
            Ok(())
        })
    }

    /// Sets that work waiting again.
    pub fn rerun(&self, step: &dyn Step) -> Result<usize> {
        self.store.write(|tx| {
            let mut all = 0;
            for source in sources(tx)? {
                all += tx.execute(
                    "update step_state set state = 'waiting', tries = 0, due_at = ?3
                     where step = ?1 and made_with <> ?2 and state = 'done'
                         and item_id in (select id from item where source = ?4)",
                    params![step.name(), step.made_with(&source), self.store.clock.stamp(), source],
                )?;
            }
            Ok(all)
        })
    }

    /// Runs what is due in a lane, until nothing is due. Says how many items it took.
    pub fn drain(&self, lane: Lane, stop: &Stop) -> Result<usize> {
        if lane == Lane::Machine {
            // A source that gives labels may have other settings than when it was read.
            self.release_labelled(false)?;
        }
        let mut taken = 0;
        let mut found = true;
        while found && !stop.is_set() {
            found = false;
            for step in self.steps.iter().filter(|step| step.lane() == lane) {
                // Each step in turn, so that what was parsed first is labelled and shown long before the last is parsed.
                for _ in 0..TURN {
                    let (done, goes_on) = self.run_next(&**step, stop)?;
                    taken += done;
                    found |= done > 0;
                    if !goes_on || stop.is_set() {
                        break;
                    }
                }
            }
            if lane == Lane::Machine {
                self.release_labelled(false)?;
            }
        }
        if lane == Lane::Machine {
            self.release_labelled(taken > 0)?;
        }
        Ok(taken)
    }

    /// Looks how it stands with the sources that give labels, and decides for what waited for them. `anyhow`: also when nothing
    /// changed, as a record that had failed may be through now.
    fn release_labelled(&self, anyhow: bool) -> Result<()> {
        if !self.config.has_label_rules() {
            return Ok(());
        }
        let needed = self.label_sources();
        let sources = serde_json::to_string(&needed)?;
        // Asked and written at once: a record that comes in between must not be overlooked.
        let (was, is) = self.store.write(|tx| {
            let was = store::get(tx, audience::LABELS_READY)?.unwrap_or_else(|| "no".to_owned());
            let mut through: bool = tx.query_row(
                "select not exists (
                     select 1 from json_each(?1) needed
                     where exists (select 1 from step_state s join item i on i.id = s.item_id
                                   where s.state in ('waiting', 'failed') and i.source = needed.value
                                       and s.step in (select name from step where decides_audience = 1 union select 'parse')))",
                [&sources],
                |row| row.get(0),
            )?;
            for source in &needed {
                through = through && collect::was_read_whole(tx, self.config, source)?;
            }
            let is = match (through, was.as_str()) {
                (true, _) => "yes",
                (false, "no") => "no",
                (false, _) => "again",
            };
            store::set(tx, audience::LABELS_READY, is)?;
            Ok((was, is))
        })?;
        if is != "yes" || (was == is && !anyhow) {
            return Ok(());
        }
        let mut last = String::new();
        loop {
            let waiting = self.store.read(|db| audience::waiting(db, &last))?;
            let Some(end) = waiting.last() else { return Ok(()) };
            end.clone_into(&mut last);
            self.store.write(|tx| audience::decide_all(tx, self.config, &self.store.clock, &waiting))?;
        }
    }

    /// Takes the newest items that are due and writes their results together. Says how many were done, and whether there may be
    /// more to do now.
    fn run_next(&self, step: &dyn Step, stop: &Stop) -> Result<(usize, bool)> {
        // A model takes its time, and its answer is not to be lost with those after it.
        let most = if step.lane() == Lane::Model { 1 } else { GROUP };
        let items = self.claim(step, most)?;
        let (mut results, mut rests) = (Vec::with_capacity(items.len()), false);
        for item in &items {
            let done = if rests || stop.is_set() { None } else { Some(step.run(self.store, item)) };
            rests |= matches!(done, Some(Ok(Done::Rest { .. })));
            results.push((item, done));
        }
        let done = results.iter().filter(|(_, done)| done.is_some()).count();
        let ours = self.fingerprint();
        self.store.write(|tx| {
            // Another Fabula was started since with other steps than ours: what we finish now is looked at again at the next start.
            if store::get(tx, "steps")?.is_some_and(|theirs| theirs != ours) {
                store::set(tx, "steps", "finished by an older one")?;
            }
            for (item, done) in results {
                match done {
                    Some(done) => self.settle(tx, step, item, done)?,
                    // Not come to: it waits as if it had not been taken.
                    None => wake(tx, &self.store.clock, step.name(), &item.id, item.rev)?,
                }
            }
            Ok(())
        })?;
        Ok((done, !items.is_empty() && !rests))
    }

    /// Picks items and puts them off a while, so that no other worker takes them and a crash gives them back.
    fn claim(&self, step: &dyn Step, most: usize) -> Result<Vec<ItemRef>> {
        let clock = &self.store.clock;
        self.store.write(|tx| {
            let mut statement = tx.prepare_cached(
                "select i.id, i.source, i.stream, i.external_id, i.rev, i.shown, i.audience_id
                 from step_state s join item i on i.id = s.item_id
                 where s.step = ?1 and s.state in ('waiting', 'failed') and s.due_at <= ?2
                     and not exists (select 1 from step where name = ?1 and rests_until > ?2)
                 order by s.newest desc limit ?3",
            )?;
            let until = clock.stamp_in(SignedDuration::from_mins(20));
            let items = statement.query_map(params![step.name(), clock.stamp(), most], |row| {
                Ok(ItemRef {
                    id: row.get(0)?,
                    source: row.get(1)?,
                    stream: row.get(2)?,
                    external_id: row.get(3)?,
                    rev: row.get(4)?,
                    shown: row.get(5)?,
                    audience: row.get(6)?,
                    taken: until.clone(),
                })
            })?;
            let items = items.collect::<rusqlite::Result<Vec<_>>>()?;
            let mut put_off =
                tx.prepare_cached("update step_state set due_at = ?3 where step = ?1 and item_id = ?2")?;
            for item in &items {
                put_off.execute(params![step.name(), item.id, until])?;
            }
            Ok(items)
        })
    }

    fn settle(
        &self,
        tx: &Transaction<'_>,
        step: &dyn Step,
        item: &ItemRef,
        done: Result<Done>,
    ) -> Result<()> {
        let now: (i64, bool, Option<i64>) =
            tx.query_row("select rev, shown, audience_id from item where id = ?1", [&item.id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
        let queue = "select due_at from step_state where step = ?1 and item_id = ?2";
        let due: String = tx.prepare_cached(queue)?.query_row([step.name(), &item.id], |row| row.get(0))?;
        // The item moved while the step worked, or was set waiting anew. For a step that reads what may be shown, so did who may
        // see it.
        let moved = now.0 != item.rev
            || due != item.taken
            || (step.name() != PARSE && (now.1, now.2) != (item.shown, item.audience));
        if moved {
            return wake(tx, &self.store.clock, step.name(), &item.id, now.0);
        }
        let mark = Mark { clock: &self.store.clock, step, item };
        match done {
            Ok(Done::Write(write)) => {
                // Its own savepoint: what a failed write began is undone, and the failure is still recorded.
                tx.execute_batch("savepoint work")?;
                match write(tx) {
                    Ok(made) => {
                        tx.execute_batch("release work")?;
                        mark.set(tx, "done", None)?;
                        self.wake_followers(tx, step.name(), item, made)?;
                        // Its label is on now, or what was parsed anew waits for it.
                        let decides = step.decides_audience()
                            || (step.name() == PARSE && self.config.has_label_rules());
                        if decides {
                            audience::decide(tx, self.config, &self.store.clock, &item.id)?;
                        }
                        Ok(())
                    }
                    Err(error) => {
                        tx.execute_batch("rollback to work; release work")?;
                        mark.failed(tx, &error.to_string())
                    }
                }
            }
            Ok(Done::Skip(why)) => mark.set(tx, "skipped", Some(&why)),
            Ok(Done::Later { why, wait }) => mark.later(tx, &why, wait),
            Ok(Done::Rest { why, wait }) => mark.rest(tx, &why, wait),
            Err(error) => mark.failed(tx, &error.to_string()),
        }
    }

    fn wake_followers(&self, tx: &Transaction<'_>, step: &str, item: &ItemRef, made: Made) -> Result<()> {
        let is_done = "select exists (select 1 from step_state where step = ?1 and item_id = ?2 and rev = ?3 and state = 'done')";
        let mut followers =
            self.steps.iter().filter(|next| next.after() == step && next.name() != step).peekable();
        if followers.peek().is_none() {
            return Ok(());
        }
        let about: Option<(String, String)> = tx
            .prepare_cached("select kind, channel from document where item_id = ?1")?
            .query_row([&item.id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        for next in followers {
            // It would only say so, and for a model's step that takes its turn among the talks it is for.
            if about.as_ref().is_some_and(|(kind, channel)| !next.concerns(&item.source, kind, channel)) {
                continue;
            }
            let stands = made == Made::Same && next.lane() == Lane::Model;
            if stands
                && tx
                    .prepare_cached(is_done)?
                    .query_row((next.name(), &item.id, item.rev), |row| row.get(0))?
            {
                continue;
            }
            wake(tx, &self.store.clock, next.name(), &item.id, item.rev)?;
        }
        Ok(())
    }
}

fn passed_over(db: &Connection) -> Result<BTreeMap<String, String>> {
    let mut statement = db.prepare("select name, passes_over from step")?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn sources(db: &Connection) -> Result<Vec<String>> {
    let mut statement = db.prepare_cached("select distinct source from item")?;
    let sources = statement.query_map([], |row| row.get(0))?;
    Ok(sources.collect::<rusqlite::Result<_>>()?)
}

/// Writes how a step ended for an item.
struct Mark<'a> {
    clock: &'a Clock,
    step: &'a dyn Step,
    item: &'a ItemRef,
}

impl Mark<'_> {
    fn set(&self, tx: &Transaction<'_>, state: &str, why: Option<&str>) -> Result<()> {
        tx.prepare_cached(
            "update step_state set state = ?3, why = ?4, tries = 0, rev = ?5, made_with = ?6, at = ?7
             where step = ?1 and item_id = ?2",
        )?
        .execute(params![
            self.step.name(),
            self.item.id,
            state,
            why,
            self.item.rev,
            self.step.made_with(&self.item.source),
            self.clock.stamp()
        ])?;
        Ok(())
    }

    fn later(&self, tx: &Transaction<'_>, why: &str, wait: SignedDuration) -> Result<()> {
        tx.execute(
            "update step_state set state = 'waiting', why = ?3, due_at = ?4, at = ?5 where step = ?1 and item_id = ?2",
            params![self.step.name(), self.item.id, why, self.clock.stamp_in(wait), self.clock.stamp()],
        )?;
        Ok(())
    }

    fn rest(&self, tx: &Transaction<'_>, why: &str, wait: SignedDuration) -> Result<()> {
        self.later(tx, why, SignedDuration::ZERO)?;
        let until = self.clock.stamp_in(wait);
        tx.execute("update step set rests_until = ?2 where name = ?1", [self.step.name(), &until])?;
        Ok(())
    }

    fn failed(&self, tx: &Transaction<'_>, why: &str) -> Result<()> {
        tracing::warn!(step = self.step.name(), item = self.item.id, why, "a step failed");
        // One minute, then ten.
        tx.execute(
            "update step_state set tries = tries + 1, why = ?3, at = ?4, made_with = ?7,
                 state = case when tries + 1 >= ?5 then 'stuck' else 'failed' end,
                 due_at = case when tries = 0 then ?6 else ?8 end
             where step = ?1 and item_id = ?2",
            params![
                self.step.name(),
                self.item.id,
                why,
                self.clock.stamp(),
                TRIES,
                self.clock.stamp_in(SignedDuration::from_mins(1)),
                self.step.made_with(&self.item.source),
                self.clock.stamp_in(SignedDuration::from_mins(10)),
            ],
        )?;
        Ok(())
    }
}

/// How many items stand in each state of each step.
pub fn counts(db: &Connection) -> Result<Vec<(String, String, i64)>> {
    let mut statement =
        db.prepare("select step, state, count(*) from step_state group by 1, 2 order by 1, 2")?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
