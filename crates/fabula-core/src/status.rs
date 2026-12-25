//! How it goes: what runs, what waits, and what a person must look at. For the operator, so it is not filtered: it holds names
//! of sources and counts, never a text.

use fabula_protocol::Readers;
use jiff::{SignedDuration, Timestamp};
use rusqlite::Connection;

use crate::{Brain, Config, Result, audience, clock, collect, config, identity};

/// Something a person must look at, and what to do about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trouble {
    /// What it is about, the same for as long as it lasts, whatever the words say: `source crm/deals`.
    pub about: String,
    /// In our own words: it may be sent elsewhere.
    pub what: String,
    /// What went wrong in the words of whatever it was, which can hold a piece of a text. For the operator's own eyes.
    pub detail: Option<String>,
    pub fix: String,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub troubles: Vec<Trouble>,
    pub sources: Vec<SourceStatus>,
    /// Step, state, how many items.
    pub steps: Vec<(String, String, i64)>,
    /// Why items are not shown, and how many.
    pub not_shown: Vec<(String, i64)>,
    /// Job, when it last ended well, what it said.
    pub jobs: Vec<(String, Option<String>, String)>,
    /// Model, calls today, tokens in and out, errors.
    pub models: Vec<(String, i64, i64, i64, i64)>,
    pub items: i64,
    now: Timestamp,
}

#[derive(Clone, Debug)]
pub struct SourceStatus {
    pub name: String,
    pub enabled: bool,
    pub last_ok_at: Option<String>,
    pub items: i64,
    pub errors: Vec<String>,
}

type Row<T> = rusqlite::Result<T>;

fn all<T>(
    db: &Connection,
    sql: &str,
    values: &[&str],
    read: impl FnMut(&rusqlite::Row<'_>) -> Row<T>,
) -> Result<Vec<T>> {
    let mut statement = db.prepare(sql)?;
    let rows = statement.query_map(rusqlite::params_from_iter(values), read)?;
    Ok(rows.collect::<Row<_>>()?)
}

/// How it stands with one stream of a source, or with the source itself when it could not name its streams.
struct Run {
    stream: String,
    title: Option<String>,
    failed: bool,
    error: String,
    /// Items the last full listing left out. It counts until another one says otherwise.
    doubted: i64,
    /// When it was last listed to its end, or first tried.
    whole_at: String,
}

fn runs(db: &Connection, source: &str) -> Result<Vec<Run>> {
    // Streams the source still names, and the last try when that one named none.
    let sql = "with last (id) as (select max(id) from collect_run where source = ?1 group by stream)
         select r.stream, s.title, r.state = 'failed', coalesce(r.error, ''),
             coalesce((select w.doubted from collect_run w where w.source = r.source and w.stream = r.stream
                       and w.mode = 'full' and w.state = 'ok' order by w.id desc limit 1), 0),
             coalesce((select max(w.finished_at) from collect_run w where w.source = r.source and w.stream = r.stream
                       and w.mode = 'full' and w.state = 'ok'),
                      (select min(w.started_at) from collect_run w where w.source = r.source and w.stream = r.stream))
         from last join collect_run r on r.id = last.id
         left join stream s on s.source = r.source and s.name = r.stream
         where s.listed = 1 or (r.stream = '' and r.id = (select max(id) from collect_run where source = ?1))";
    all(db, sql, &[source], |row| {
        Ok(Run {
            stream: row.get(0)?,
            title: row.get(1)?,
            failed: row.get(2)?,
            error: row.get(3)?,
            doubted: row.get(4)?,
            whole_at: row.get(5)?,
        })
    })
}

impl Status {
    pub fn of(brain: &Brain) -> Result<Self> {
        let today = clock::stamp(brain.store.clock.now())[..10].to_owned();
        let mut status = brain.store.read(|db| {
            let mut status = Self {
                now: brain.store.clock.now(),
                steps: crate::steps::counts(db)?,
                not_shown: all(db, "select why, count(*) from item where shown = 0 group by 1 order by 2 desc", &[], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?,
                jobs: all(db, "select name, ok_at, coalesce(error, said, '') from job_state order by name", &[], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?,
                models: all(
                    db,
                    "select model, count(*), coalesce(sum(input_tokens), 0), coalesce(sum(output_tokens), 0), count(error)
                     from model_call where at >= ?1 group by 1 order by 1",
                    &[&today],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
                )?,
                items: db.query_row("select count(*) from item", [], |row| row.get(0))?,
                ..Self::default()
            };
            for (name, source) in &brain.config.sources {
                status.source(db, name, source)?;
            }
            status.stuck(db)?;
            status.not_parsed(db)?;
            status.silent_models(db)?;
            status.held_back(db)?;
            status.rules_for_nothing(db, &brain.config)?;
            status.passed_on(db, &brain.config)?;
            for look in &brain.registry.lookouts {
                status.troubles.extend(look(db)?);
            }
            if brain.config.has_label_rules() {
                status.waiting_for_labels(db, &brain.config, &brain.engine().label_sources())?;
            }
            Ok(status)
        })?;
        status.jobs_failing(brain)?;
        Ok(status)
    }

    fn trouble(&mut self, about: impl Into<String>, what: impl Into<String>, fix: impl Into<String>) {
        self.troubles.push(Trouble { about: about.into(), what: what.into(), detail: None, fix: fix.into() });
    }

    /// Adds to the last trouble what it said of itself.
    fn detail(&mut self, detail: String) {
        if let Some(last) = self.troubles.last_mut() {
            last.detail = Some(detail).filter(|detail| !detail.is_empty());
        }
    }

    /// What waits for a source that gives labels and was never read to its end.
    fn waiting_for_labels(&mut self, db: &Connection, config: &Config, sources: &[String]) -> Result<()> {
        let sql = "select count(*) from item where why = ?1";
        let waiting: i64 = db.query_row(sql, [audience::NOT_LABELLED], |row| row.get(0))?;
        for source in sources.iter().filter(|_| waiting > 0) {
            if !collect::was_read_whole(db, config, source)? {
                let what = format!(
                    "{waiting} items wait for the labels of {source}, which was never read to its end"
                );
                self.trouble(format!("labels {source}"), what, format!("fabula collect {source}"));
            }
        }
        Ok(())
    }

    /// What nobody reads until the operator does something.
    fn held_back(&mut self, db: &Connection) -> Result<()> {
        let count = |why: &str| -> Result<i64> {
            Ok(db.query_row("select count(*) from item where why = ?1", [why], |row| row.get(0))?)
        };
        let older = count(audience::OLDER)?;
        if older > 0 {
            let what = format!(
                "{older} items came in through a Fabula that still runs with an older config; nobody reads them"
            );
            self.trouble("older config", what, "start it again");
        }
        for (a, b, why) in identity::unsure_pairs(db, 5)? {
            let what = format!(
                "two companies or people may be one ({why}); until you say, labels of either only hold back"
            );
            self.trouble(
                format!("pair {a} {b}"),
                what,
                format!("fabula join {a} {b}, or fabula part {a} {b}"),
            );
        }
        let failed = all(db, "select source, count(*) from item_failure group by 1", &[], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for (source, failed) in failed {
            let what =
                format!("{source} could not give {failed} of its items; what they say is missing here");
            self.trouble(
                format!("items {source}"),
                what,
                format!("fabula collect {source}, and look at the source"),
            );
        }
        Ok(())
    }

    /// A model whose last calls all failed, or that has not answered since a while. What waits for it is not lost, and nothing else would
    /// tell. After one failure all work for it rests, so three in a row may take long to come.
    fn silent_models(&mut self, db: &Connection) -> Result<()> {
        let a_while_ago = clock::stamp(self.now - SignedDuration::from_mins(2));
        let silent = all(
            db,
            "select model, max(error) from (
                 select model, error, at, row_number() over (partition by model order by id desc) as place from model_call)
             where place <= 3 group by model
             having count(error) = 3 or (max(case when place = 1 then error end) is not null and max(case when place = 1 then at end) < ?1)",
            &[&a_while_ago],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )?;
        for (model, error) in silent {
            let fix = "fabula check --models; what waits is done when it answers again";
            self.trouble(format!("model {model}"), format!("the model {model} does not answer"), fix);
            self.detail(error);
        }
        Ok(())
    }

    fn source(&mut self, db: &Connection, name: &str, source: &config::Source) -> Result<()> {
        let last_ok_at = db.query_row(
            "select max(finished_at) from collect_run where source = ?1 and state = 'ok'",
            [name],
            |row| row.get(0),
        )?;
        let items = db.query_row("select count(*) from item where source = ?1", [name], |row| row.get(0))?;
        let mut errors = Vec::new();
        for run in runs(db, name)?.iter().filter(|_| source.enabled) {
            // What people call a stream can tell something by itself: it is for the operator's eyes only.
            let titled = |rest: &str| match &run.title {
                Some(title) => format!("{title}: {rest}"),
                None => rest.to_owned(),
            };
            let place =
                if run.stream.is_empty() { name.to_owned() } else { format!("{name}/{}", run.stream) };
            if run.failed {
                let what = format!("{place} was not read");
                self.trouble(format!("source {place}"), what, format!("fabula check {name}"));
                self.detail(titled(&run.error));
                errors.push(titled(&run.error));
            }
            if run.doubted > 0 {
                let what = format!(
                    "{place} left out {} items it had before, too many to believe; none was taken as deleted",
                    run.doubted
                );
                let fix = format!(
                    "look at the source; if they are gone: fabula collect {name} --full --allow-gone"
                );
                self.trouble(format!("listing {place}"), what, fix);
                self.detail(run.title.clone().unwrap_or_default());
            }
            let patience = SignedDuration::try_from(source.full_every * 2).unwrap_or(SignedDuration::MAX);
            let since = run.whole_at.parse::<Timestamp>().unwrap_or(Timestamp::MIN);
            if !run.stream.is_empty() && self.now.duration_since(since) > patience {
                let what = format!(
                    "{place} was not read to its end since {}; what was deleted there since still shows",
                    run.whole_at.get(..10).unwrap_or_default()
                );
                self.trouble(format!("whole {place}"), what, format!("fabula collect {name} --full"));
                self.detail(run.title.clone().unwrap_or_default());
            }
        }
        self.withheld(db, name)?;
        let given_up: i64 =
            db.query_row("select count(*) from item_failure where source = ?1", [name], |row| row.get(0))?;
        if given_up > 0 {
            errors.push(format!("{given_up} items could not be read"));
        }
        let enabled = source.enabled;
        self.sources.push(SourceStatus { name: name.to_owned(), enabled, last_ok_at, items, errors });
        Ok(())
    }

    /// What a source gave and of which it does not say, or no longer, who may read it.
    fn withheld(&mut self, db: &Connection, name: &str) -> Result<()> {
        let unknown = serde_json::to_string(&Readers::Unknown)?;
        let held = all(
            db,
            "select coalesce(t.title, i.stream), count(*) from item i
             left join stream t on t.source = i.source and t.name = i.stream
             where i.source = ?1 and i.shown = 0 and i.readers = ?2 and i.gone_at is null group by 1 order by 1",
            &[name, &unknown],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )?;
        if held.is_empty() {
            return Ok(());
        }
        let items: i64 = held.iter().map(|(_, items)| items).sum();
        let what = format!(
            "{items} items of {name} show to nobody: it does not say who may read them, does not name their stream any more, or was \
             not read since its settings changed"
        );
        let fix = format!(
            "fabula check {name}, then fabula collect {name}; if they are gone for good: fabula collect {name} --allow-gone"
        );
        self.trouble(format!("held {name}"), what, fix);
        self.detail(held.into_iter().map(|(stream, _)| stream).collect::<Vec<_>>().join(", "));
        Ok(())
    }

    /// Rules for a stream or a channel that there is not. One would think that they keep something back.
    fn rules_for_nothing(&mut self, db: &Connection, config: &Config) -> Result<()> {
        for (place, rule) in config.visibility.rules.iter().enumerate() {
            let place = place + 1;
            if let Some(stream) = &rule.when.stream {
                let sql = "select count(*) > 0 and not coalesce(max(name = ?2 or title is ?2), 0) from stream
                     where ?1 is null or source = ?1";
                let nothing: bool = db.query_row(sql, (&rule.when.source, stream), |row| row.get(0))?;
                let own = rule.when.source.as_ref().is_none_or(|source| source == collect::OWN)
                    && config.audiences().contains_key(stream);
                if nothing && !own {
                    let what = format!(
                        "rule {place} is for a stream that is not there; what it should cover goes by the next rule"
                    );
                    self.trouble(format!("rule {place}"), what, "`fabula collect` names the streams");
                    self.detail(stream.clone());
                }
            }
            if let Some(channel) = &rule.when.channel {
                // Nothing may have come by it yet. But from the source that the rule names something has, or a stream is called so.
                let sql = "select not exists (select 1 from document d join item i on i.id = d.item_id
                                              where d.channel = ?2 and (?1 is null or i.source = ?1))
                         and ((?1 is not null and exists (select 1 from item i join document d on d.item_id = i.id where i.source = ?1))
                              or exists (select 1 from stream where name = ?2 or title = ?2))";
                if db.query_row(sql, (&rule.when.source, channel), |row| row.get(0))? {
                    let what = format!(
                        "rule {place} is for a channel by which nothing came: `channel` is mail, chat, call or what a source is set to"
                    );
                    let fix = "for a channel of Slack write `stream`";
                    self.trouble(format!("rule {place} channel"), what, fix);
                    self.detail(channel.clone());
                }
            }
        }
        Ok(())
    }

    /// People whose address changed, or went from one to another.
    fn passed_on(&mut self, db: &Connection, config: &Config) -> Result<()> {
        let held = all(db, "select email, name, since from address", &[], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<String>>(2)?))
        })?;
        for (email, name, since) in held {
            let Some(person) = config.people.get(&name) else { continue };
            if person.email.as_ref() == Some(&email) {
                let Some(since) = since.filter(|_| person.since.is_none()) else { continue };
                let day = since.get(..10).unwrap_or_default();
                let what = format!(
                    "{name} has the address of someone who had another name; mails and meetings from before {day} do not show to {name}"
                );
                let fix = format!("write people.{name}.since: the day the address became theirs");
                self.trouble(format!("address {name}"), what, fix);
            } else if person.former.is_none() && !person.is_also(&email) {
                let what = format!(
                    "{name} had another address before; mails and meetings for that one do not show to {name}"
                );
                let fix =
                    format!("write it into people.{name}.former, or `former = []` if it was not theirs");
                self.trouble(format!("former {name}"), what, fix);
                self.detail(email);
            }
        }
        Ok(())
    }

    fn stuck(&mut self, db: &Connection) -> Result<()> {
        let stuck = all(
            db,
            "select step, count(*), max(why) from step_state where state = 'stuck' group by 1",
            &[],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, Option<String>>(2)?)),
        )?;
        for (step, count, why) in stuck {
            self.trouble(
                format!("step {step}"),
                format!("{step} failed three times on {count} items"),
                format!("fabula retry {step}"),
            );
            self.detail(why.unwrap_or_default());
        }
        Ok(())
    }

    /// Items whose adapter cannot be asked what they say, as it does not start. They wait and are not failed, so nothing else would tell.
    fn not_parsed(&mut self, db: &Connection) -> Result<()> {
        let waiting = all(
            db,
            "select i.source, count(*), max(s.why) from step_state s join item i on i.id = s.item_id
             where s.step = 'parse' and s.state = 'waiting' and s.why is not null group by 1",
            &[],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, String>(2)?)),
        )?;
        for (source, count, why) in waiting {
            self.trouble(
                format!("parse {source}"),
                format!(
                    "{count} items of {source} are not shown: its adapter did not start to say what they hold"
                ),
                format!("fabula test-adapter {source}"),
            );
            self.detail(why);
        }
        Ok(())
    }

    fn jobs_failing(&mut self, brain: &Brain) -> Result<()> {
        let sql = "select name, error from job_state where error is not null";
        let failed = brain
            .store
            .read(|db| all(db, sql, &[], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))))?;
        for (name, error) in failed {
            let what = format!("the job {name} failed");
            self.trouble(
                format!("job {name}"),
                what,
                "it is tried again at its next turn; `fabula status` says why",
            );
            self.detail(error);
        }
        Ok(())
    }
}
