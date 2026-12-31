//! What became of what was open. A question of a pack may say how its answers end: a promise is `kept`, a refusal is `lifted`. Later talks
//! with the same company are read for it, and an end counts only with a quote from one of them.
//!
//! It is a job of its own and not a part of reading, because history is read newest first: when a promise is found, the talk that kept it
//! was often read long before. So a company is looked at once nothing of it waits to be read.

mod prompt;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use fabula_core::claim::{self, Claim, ClaimKind};
use fabula_core::document::Text;
use fabula_core::evidence::{self, Evidence, Quote, locate};
use fabula_core::model::{Model, ModelError, wait_after};
use fabula_core::registry::{Answer, Asking, Job, Span, Tool};
use fabula_core::rusqlite::{Connection, Transaction, params};
use fabula_core::{
    Brain, Clock, Error, Manifest, Module, Registry, Result, Setup, Stop, Store, View, audience,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::brief::rows;
use crate::pack::{Pack, Question};
use crate::stages::text;
use prompt::{Ended, Sheet};

const BY: &str = "outcomes";
/// What stands when nothing ended it.
const OPEN: &str = "open";

const TABLES: &[&str] = &["-- How a matter ended: each end is a claim of its own.
create table matter_end (
    matter_id text not null references claim (id),
    end_id text not null references claim (id),
    primary key (matter_id, end_id)
) strict, without rowid;
-- Which later talk was read for which matter, as it was then.
create table matter_asked (
    matter_id text not null references claim (id),
    item_id text not null references item (id),
    rev integer not null,
    primary key (matter_id, item_id)
) strict, without rowid;"];

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(default = "reader")]
    model: String,
    #[serde(default = "ten")]
    every_minutes: u64,
    /// Requests in one go.
    #[serde(default = "twenty")]
    at_once: usize,
    /// Matters of a company that are looked at together, the newest first.
    #[serde(default = "thirty")]
    most_matters: usize,
    /// How much of the talks goes into one request.
    #[serde(default = "sixty_thousand")]
    most_chars: usize,
}

fn reader() -> String {
    "reader".into()
}
const fn ten() -> u64 {
    10
}
const fn twenty() -> usize {
    20
}
const fn thirty() -> usize {
    30
}
const fn sixty_thousand() -> usize {
    60_000
}

pub struct Outcomes;

impl Module for Outcomes {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "outcomes",
            about: "What became of promises, refusals and other open matters, read from later talks; the tools matters and settle",
            needs: &["reading", "statements"],
            default_on: false,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let settings: Settings = setup.settings()?;
        let model = setup.models.named("modules.outcomes.model", &settings.model)?;
        let questions = Pack::load(&setup.config.root, &setup.config.packs)?.questions;
        let questions: Vec<Question> = questions.into_iter().filter(|one| !one.ends.is_empty()).collect();
        if questions.is_empty() {
            return Err(Error::config(
                "modules.outcomes",
                "no question of the packs in use says how its answers end; give one `ends`",
            ));
        }
        registry.tables("outcomes", TABLES);
        registry.view(view(&questions)?);
        registry.facet("open_matters", |asking, entity| {
            let sql = "select id, topic, value, side, substr(at, 1, 10) as day from matters
                 where entity_id = ?1 and state = 'open' order by at desc";
            let found = asking.reader.query(sql, &[&entity], 30)?.rows;
            Ok((!found.is_empty()).then(|| found.into_iter().map(Value::Object).collect()))
        });
        registry.section("matters", section);
        let ends: BTreeSet<&str> =
            questions.iter().flat_map(|one| one.ends.keys()).map(String::as_str).chain([OPEN]).collect();
        let topics: Vec<&str> = questions.iter().map(|one| one.id.as_str()).collect();
        registry.tool(Tool::new(
            "matters",
            "What was promised, refused or asked, and what became of it: `open`, or how it ended, with the words that show it. The newest \
             first. `settle` sets one right.",
            json!({ "type": "object", "additionalProperties": false, "properties": {
                "entity": { "type": "string", "description": "Only of this company or person" },
                "topic": { "type": "string", "enum": topics },
                "side": { "type": "string", "enum": ["us", "them"], "description": "Whose words they are" },
                "state": { "type": "string", "enum": ends, "default": OPEN },
                "from": { "type": "integer", "default": 0 },
                "limit": { "type": "integer", "default": 25, "maximum": 100 }
            } }),
            list,
        ));
        let known = questions.clone();
        registry.tool(
            Tool::new(
                "settle",
                "Says what became of a matter, when you know better than Fabula: that it ended, or that it is open still. Your word stands \
                 against what is read, until `retract` takes it back.",
                json!({ "type": "object", "additionalProperties": false, "required": ["id", "state", "why"], "properties": {
                    "id": { "type": "string", "description": "The id of the matter, from `matters`" },
                    "state": { "type": "string", "enum": ends },
                    "why": { "type": "string", "description": "How you know" },
                    "audience": { "type": "string", "default": "everyone" }
                } }),
                move |asking, ask| settle(asking, &known, ask),
            )
            .that_writes(),
        );
        let company = setup.config.company.clone();
        registry.job(Look {
            settings,
            model,
            questions,
            company: format!("{}. {}", company.name, company.about),
        });
        Ok(())
    }
}

/// What we owe and others owe us, how much of it, and what ended in these days.
fn section(asking: &Asking<'_>, span: &Span) -> Result<Option<Value>> {
    let entity = span.of.as_ref().map(|of| of.entity.clone().unwrap_or_default());
    // Whoever took part in the talk in which it was said.
    let of = "(?1 is null or exists (select 1 from evidence v join parties p on p.item_id = v.item_id where v.thing_id = m.id and p.person_id = ?1))";
    let open = format!(
        "select m.topic, m.side, count(*) as open from matters m where m.state = 'open' and {of} group by 1, 2 order by 3 desc"
    );
    let shown = "m.id, m.topic, m.side, m.value, m.state, (select e.name from entities e where e.id = m.entity_id) as name";
    let ended = format!(
        "select {shown} from matters m where m.ended_at >= ?2 and {of} order by m.ended_at desc, m.id"
    );
    let newest = format!(
        "select {shown} from matters m where m.state = 'open' and m.side = 'us' and m.at >= ?2 and {of} order by m.at desc, m.id"
    );
    let open = rows(asking, &open, &[&entity], 30)?;
    let ended = rows(asking, &ended, &[&entity, &span.since], span.most)?;
    if open.is_empty() && ended.is_empty() {
        return Ok(None);
    }
    let ours = rows(asking, &newest, &[&entity, &span.since], span.most)?;
    Ok(Some(json!({ "open": open, "said_by_us_of_late": ours, "ended": ended })))
}

/// The topic of the claim that says how a matter of a topic ended.
fn end_of(topic: &str) -> String {
    format!("{topic}.end")
}

/// A person's word comes before what was read, and of either the latest.
fn view(questions: &[Question]) -> Result<View> {
    let topics = questions.iter().map(|one| text(&one.id)).collect::<Result<Vec<_>>>()?.join(", ");
    Ok(View::new(
        "matters",
        "Something open between us and someone, and what became of it: `state` is `open` or how it ended, `ended_at` when that was said, \
         `end_id` the claim that shows it. `topic` and `value` are those of the claim with this id.",
        &format!(
            "select c.id, c.topic, e.canonical_id as entity_id, c.value, c.side, c.at, coalesce(n.state, '{OPEN}') as state,
                    case when n.state <> '{OPEN}' then n.at end as ended_at, n.id as end_id
             from main.claim c left join main.entity e on e.id = c.entity_id left join (
                 select m.matter_id, x.id, x.value ->> 'is' as state, x.at,
                        row_number() over (partition by m.matter_id order by x.kind = 'decided' desc, x.at desc, x.id) as place
                 from main.matter_end m join main.claim x on x.id = m.end_id
                 where x.state = 'current' and {{backed x.id}}) n on n.matter_id = c.id and n.place = 1
             where c.state = 'current' and c.kind = 'said' and c.topic in ({topics}) and {{backed c.id}}"
        ),
    ))
}

/// Something open, as its asker is told of it.
struct Matter {
    id: String,
    topic: String,
    entity: String,
    value: String,
    side: String,
    at: String,
    words: String,
    /// The items it rests on.
    items: Vec<(String, i64)>,
}

/// A talk that came later than some of them.
struct Talk {
    item: String,
    rev: i64,
    at: String,
    channel: String,
    title: Option<String>,
    text: Text,
}

struct Look {
    settings: Settings,
    model: Arc<Model>,
    questions: Vec<Question>,
    company: String,
}

impl Job for Look {
    fn name(&self) -> &'static str {
        "outcomes"
    }

    fn every(&self) -> Duration {
        Duration::from_secs(self.settings.every_minutes * 60)
    }

    fn run(&self, brain: &Brain, stop: &Stop) -> Result<String> {
        let store = &brain.store;
        let (mut asked, mut ended, mut failed) = (0, 0, 0);
        for company in store.read(|db| self.companies(db))? {
            while asked + failed < self.settings.at_once && !stop.is_set() {
                let Some(batch) = store.read(|db| self.batch(db, &company))? else { break };
                match self.look(store, &batch) {
                    Ok(Looked::At(found)) => {
                        asked += batch.sheets.len();
                        ended += found;
                    }
                    Ok(Looked::Later(why)) => {
                        return Ok(format!("{ended} ended, {asked} asked; stopped: {why}"));
                    }
                    // One company that cannot be looked at does not keep the others from being so.
                    Err(error) => {
                        tracing::warn!(company, %error, "what became of its matters could not be read");
                        failed += 1;
                        break;
                    }
                }
            }
        }
        Ok(format!("{ended} ended, {asked} asked, {failed} failed"))
    }
}

enum Looked {
    At(usize),
    Later(String),
}

/// What one company is asked about at once.
struct Batch {
    matters: Vec<Matter>,
    talks: Vec<Talk>,
    sheets: Vec<Sheet>,
}

impl Look {
    fn topics(&self) -> Result<String> {
        Ok(serde_json::to_string(&self.questions.iter().map(|one| &one.id).collect::<Vec<_>>())?)
    }

    /// Those with something open of which nothing waits to be read, the one heard of last first.
    fn companies(&self, db: &Connection) -> Result<Vec<String>> {
        let mut statement = db.prepare_cached(
            "select e.canonical_id from claim c join entity e on e.id = c.entity_id
             where c.state = 'current' and c.kind = 'said' and c.topic in (select value from json_each(?1))
             group by 1
             having not exists (
                 select 1 from entity same join entity_seen s on s.entity_id = same.id join item i on i.id = s.item_id and i.shown = 1
                 join document d on d.item_id = i.id and d.kind = 'conversation'
                 join step_state r on r.item_id = i.id and r.step = 'read' and r.state = 'waiting'
                 where same.canonical_id = e.canonical_id)
             order by max(c.at) desc",
        )?;
        let rows = statement.query_map([self.topics()?], |row| row.get(0))?;
        Ok(rows.collect::<fabula_core::rusqlite::Result<_>>()?)
    }

    fn batch(&self, db: &Connection, company: &str) -> Result<Option<Batch>> {
        let matters = self.open(db, company)?;
        let Some(first) = matters.iter().map(|matter| matter.at.clone()).min() else { return Ok(None) };
        let mut talks = Vec::new();
        let mut sheets: Vec<Sheet> = vec![Vec::new()];
        let mut held = 0;
        for talk in self.later(db, company, &first)? {
            if !is_new(db, &matters, &talk)? {
                continue;
            }
            let pieces = crate::reading::prompt::parts(&talk.text, self.settings.most_chars);
            let size: usize = pieces.iter().map(String::len).sum();
            if !talks.is_empty() && held + size > self.settings.most_chars {
                break;
            }
            held += size;
            talks.push(talk);
            for piece in pieces {
                let full = sheets.last().is_some_and(|sheet| {
                    let so_far: usize = sheet.iter().map(|(_, piece)| piece.len()).sum();
                    so_far > 0 && so_far + piece.len() > self.settings.most_chars
                });
                if full {
                    sheets.push(Vec::new());
                }
                if let Some(sheet) = sheets.last_mut() {
                    sheet.push((talks.len(), piece));
                }
            }
        }
        Ok((!talks.is_empty()).then_some(Batch { matters, talks, sheets }))
    }

    /// What is open of a company, but for what a person said something of.
    fn open(&self, db: &Connection, company: &str) -> Result<Vec<Matter>> {
        let mut statement = db.prepare_cached(
            "select c.id, c.topic, c.entity_id, c.value, coalesce(c.side, 'unknown'), c.at,
                    (select group_concat(v.quote, ' … ') from evidence v where v.thing_id = c.id),
                    (select json_group_array(json_array(i.id, i.rev)) from evidence v join item i on i.id = v.item_id where v.thing_id = c.id)
             from claim c join entity e on e.id = c.entity_id
             where e.canonical_id = ?1 and c.state = 'current' and c.kind = 'said' and c.at is not null
                 and c.topic in (select value from json_each(?2))
                 and not exists (select 1 from evidence v join item i on i.id = v.item_id
                                 where v.thing_id = c.id and (v.holds = 0 or i.shown = 0))
                 and not exists (select 1 from matter_end m join claim n on n.id = m.end_id
                                 where m.matter_id = c.id and n.state = 'current'
                                     and not exists (select 1 from evidence v join item i on i.id = v.item_id
                                                     where v.thing_id = n.id and (v.holds = 0 or i.shown = 0)))
             order by c.at desc, c.id",
        )?;
        let rows = statement.query_map([company, &self.topics()?], |row| {
            Ok(Matter {
                id: row.get(0)?,
                topic: row.get(1)?,
                entity: row.get(2)?,
                value: row.get(3)?,
                side: row.get(4)?,
                at: row.get(5)?,
                words: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
                items: serde_json::from_str(&row.get::<_, String>(7)?).unwrap_or_default(),
            })
        })?;
        let mut open = Vec::new();
        for matter in rows {
            let matter = matter?;
            if self.may_read(db, &matter.items)? {
                open.push(matter);
            }
            if open.len() == self.settings.most_matters {
                break;
            }
        }
        Ok(open)
    }

    /// Conversations with a company after a moment, in the order they took place.
    fn later(&self, db: &Connection, company: &str, after: &str) -> Result<Vec<Talk>> {
        let mut statement = db.prepare_cached(
            "select distinct i.id, i.rev, d.at, d.channel, d.title
             from entity same join entity_seen s on s.entity_id = same.id join item i on i.id = s.item_id
             join document d on d.item_id = i.id and d.rev = i.rev
             where same.canonical_id = ?1 and i.shown = 1 and d.kind = 'conversation' and d.at > ?2 order by d.at, i.id",
        )?;
        let rows = statement.query_map([company, after], |row| {
            Ok(Talk {
                item: row.get(0)?,
                rev: row.get(1)?,
                at: row.get(2)?,
                channel: row.get(3)?,
                title: row.get(4)?,
                text: Text::default(),
            })
        })?;
        let mut talks = Vec::new();
        for talk in rows {
            let mut talk = talk?;
            if self.may_read(db, &[(talk.item.clone(), talk.rev)])? {
                talk.text = Text::load(db, &talk.item)?.unwrap_or_default();
                talks.push(talk);
            }
        }
        Ok(talks)
    }

    /// Whether the model may be sent all of these, and they are as they were.
    fn may_read(&self, db: &Connection, items: &[(String, i64)]) -> Result<bool> {
        for (item, rev) in items {
            let sql = "select case when shown = 1 and rev = ?2 then audience_id end from item where id = ?1";
            let audience: Option<i64> =
                db.prepare_cached(sql)?.query_row(params![item, rev], |row| row.get(0))?;
            let Some(audience) = audience else { return Ok(false) };
            if !self.model.may_read_audience(&audience::name_of(db, audience)?) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn look(&self, store: &Store, batch: &Batch) -> Result<Looked> {
        let all: Vec<(String, i64)> = batch
            .matters
            .iter()
            .flat_map(|matter| matter.items.clone())
            .chain(batch.talks.iter().map(|talk| (talk.item.clone(), talk.rev)))
            .collect();
        let mut found = Vec::new();
        for sheet in &batch.sheets {
            let ask = prompt::ask(&self.company, &self.questions, &batch.matters, &batch.talks, sheet);
            // The last thing before the request: what was gathered may have been hidden since.
            let still = || store.read(|db| self.may_read(db, &all)).unwrap_or(false);
            match self.model.ask_if(&ask, BY, None, still) {
                Ok(reply) => found.extend(prompt::ended(&reply)?),
                Err(ModelError::NoLonger) => return Ok(Looked::At(0)),
                Err(error) if wait_after(&error).is_some() => return Ok(Looked::Later(error.to_string())),
                Err(error) => return Err(Error::broken(error.to_string())),
            }
        }
        let proven = self.proven(batch, &found);
        store.write(|tx| {
            // Nobody else writes while we do, so what is so now is how it is.
            if !self.may_read(tx, &all)? {
                return Ok(Looked::At(0));
            }
            let mut kept = 0;
            for (matter, end, talk, quotes) in &proven {
                kept += usize::from(save(tx, &store.clock, matter, end, talk, quotes)?);
            }
            for matter in &batch.matters {
                for talk in batch.talks.iter().filter(|talk| talk.at > matter.at) {
                    tx.prepare_cached(
                        "insert into matter_asked (matter_id, item_id, rev) values (?1, ?2, ?3)
                         on conflict (matter_id, item_id) do update set rev = excluded.rev",
                    )?
                    .execute(params![matter.id, talk.item, talk.rev])?;
                }
            }
            Ok(Looked::At(kept))
        })
    }

    /// Of what the model says those that hold: a matter and a later talk that there are, an end it can have, and quotes that stand in the
    /// talk. Of two ends of one matter the later talk's.
    fn proven<'a>(
        &self,
        batch: &'a Batch,
        found: &'a [Ended],
    ) -> Vec<(&'a Matter, &'a str, &'a Talk, Vec<Quote>)> {
        let mut proven: Vec<(&Matter, &str, &Talk, Vec<Quote>)> = Vec::new();
        for one in found {
            let matter = one.matter.checked_sub(1).and_then(|place| batch.matters.get(place));
            let talk = one.talk.checked_sub(1).and_then(|place| batch.talks.get(place));
            let (Some(matter), Some(talk)) = (matter, talk) else { continue };
            let question = self.questions.iter().find(|question| question.id == matter.topic);
            let can_end = question.is_some_and(|question| question.ends.contains_key(&one.end));
            let quotes: Option<Vec<Quote>> =
                one.quotes.iter().map(|quote| locate(&talk.text, quote).ok()).collect();
            let Some(quotes) = quotes.filter(|quotes| !quotes.is_empty() && can_end && talk.at > matter.at)
            else {
                continue;
            };
            match proven.iter_mut().find(|held| held.0.id == matter.id) {
                Some(held) if held.2.at < talk.at => *held = (matter, &one.end, talk, quotes),
                Some(_) => {}
                None => proven.push((matter, &one.end, talk, quotes)),
            }
        }
        proven
    }
}

/// Whether some of the matters were not held against this talk yet, as it is now.
fn is_new(db: &Connection, matters: &[Matter], talk: &Talk) -> Result<bool> {
    let earlier: Vec<&String> =
        matters.iter().filter(|matter| matter.at < talk.at).map(|matter| &matter.id).collect();
    let sql = "select exists (select 1 from json_each(?1) one where not exists (
                   select 1 from matter_asked a where a.matter_id = one.value and a.item_id = ?2 and a.rev = ?3))";
    let given = serde_json::to_string(&earlier)?;
    Ok(db.prepare_cached(sql)?.query_row(params![given, talk.item, talk.rev], |row| row.get(0))?)
}

/// Keeps an end, unless the matter is gone or a person said something of it meanwhile.
fn save(
    tx: &Transaction<'_>,
    clock: &Clock,
    matter: &Matter,
    end: &str,
    talk: &Talk,
    quotes: &[Quote],
) -> Result<bool> {
    let sql = "select state = 'current' and not exists (
                   select 1 from matter_end m join claim n on n.id = m.end_id
                   where m.matter_id = claim.id and n.kind = 'decided' and n.state = 'current') from claim where id = ?1";
    let stands: bool = tx.prepare_cached(sql)?.query_row([&matter.id], |row| row.get(0))?;
    if !stands {
        return Ok(false);
    }
    let shown = quotes.iter().map(|quote| Evidence {
        item: talk.item.clone(),
        rev: talk.rev,
        quote: Some(quote.clone()),
    });
    // It tells of the matter too, so whoever may not see that does not see its end.
    let evidence = shown.chain(evidence::of(tx, std::slice::from_ref(&matter.id))?).collect();
    let id = claim::write(
        tx,
        clock,
        &Claim {
            kind: ClaimKind::Said,
            topic: end_of(&matter.topic),
            entity: Some(matter.entity.clone()),
            value: json!({ "of": matter.id, "is": end }),
            side: Some(quotes[0].side.clone()),
            at: Some(talk.at.clone()),
            by: BY.into(),
            evidence,
        },
    )?;
    tie(tx, &matter.id, &id)?;
    Ok(true)
}

fn tie(tx: &Transaction<'_>, matter: &str, end: &str) -> Result<()> {
    let sql = "insert into matter_end (matter_id, end_id) values (?1, ?2) on conflict do nothing";
    tx.prepare_cached(sql)?.execute([matter, end])?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    entity: Option<String>,
    topic: Option<String>,
    side: Option<String>,
    #[serde(default = "open")]
    state: String,
    #[serde(default)]
    from: usize,
    #[serde(default = "twenty_five")]
    limit: usize,
}

fn open() -> String {
    OPEN.into()
}
const fn twenty_five() -> usize {
    25
}

fn list(asking: &Asking<'_>, ask: List) -> Result<Answer> {
    let sql = "select m.id, m.topic, m.entity_id, (select e.name from entities e where e.id = m.entity_id) as name, m.value, m.side,
                      substr(m.at, 1, 10) as day, m.state, substr(m.ended_at, 1, 10) as ended_on, m.end_id
               from matters m where (?1 is null or m.entity_id = (select entity_id from entity_ids where id = ?1))
                   and (?2 is null or m.topic = ?2) and (?3 is null or m.side = ?3) and m.state = ?4
               order by m.at desc, m.id limit -1 offset ?5";
    let limit = ask.limit.clamp(1, 100);
    let from = i64::try_from(ask.from).unwrap_or(i64::MAX);
    let found = asking.reader.query(sql, &[&ask.entity, &ask.topic, &ask.side, &ask.state, &from], limit)?;
    let shown = ask.from + found.rows.len();
    let answer = Answer::of(found.rows.into_iter().map(Value::Object).collect());
    Ok(if found.more { answer.note(format!("there are more; go on with from = {shown}")) } else { answer })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settle {
    id: String,
    state: String,
    why: String,
    #[serde(default = "everyone")]
    audience: String,
}

fn everyone() -> String {
    "everyone".into()
}

fn settle(asking: &Asking<'_>, questions: &[Question], ask: Settle) -> Result<Answer> {
    let sql = "select topic, value, entity_id from matters where id = ?1";
    let Some(matter) = asking.reader.query(sql, &[&ask.id], 1)?.rows.pop() else {
        return Err(Error::refused("there is no such matter; `matters` gives their ids"));
    };
    let topic = matter["topic"].as_str().unwrap_or_default();
    let question = questions.iter().find(|question| question.id == topic);
    if ask.state != OPEN && !question.is_some_and(|question| question.ends.contains_key(&ask.state)) {
        return Err(Error::refused(format!(
            "a matter of the topic `{topic}` does not end as `{}`",
            ask.state
        )));
    }
    let what = crate::statements::Word {
        topic: end_of(topic),
        entity: matter["entity_id"].as_str().map(ToOwned::to_owned),
        value: json!({ "of": ask.id, "is": ask.state }),
        text: format!("{topic} is {}: {}", ask.state, ask.why.trim()),
    };
    crate::statements::say(asking, what, &ask.id, &ask.audience, |tx, id| tie(tx, &ask.id, id))
}
