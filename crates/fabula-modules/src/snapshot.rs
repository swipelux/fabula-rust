//! What is written down at the end of each week, so that next week can say what changed and why. What is written is what an
//! audience could see then, and what rests on an item goes from sight with that item.

use std::collections::BTreeSet;
use std::time::Duration;

use fabula_core::evidence::{self, Evidence};
use fabula_core::protocol::Timestamp;
use fabula_core::registry::{Answer, Asking, Job, Tool};
use fabula_core::rusqlite::{Connection, ToSql, Transaction, params};
use fabula_core::{
    Brain, Error, Manifest, Module, Reader, Registry, Result, Setup, Stop, View, audience, id, stamp,
};
use jiff::ToSpan;
use jiff::tz::TimeZone;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::pack::{Measure, Pack};

const TABLES: &[&str] = &["create table snapshot (
    id text primary key,
    -- The week that ended: 2026-W01.
    week text not null,
    audience_id integer not null references audience (id),
    made_at text not null,
    unique (week, audience_id)
) strict;
create table snapshot_row (
    id text primary key,
    snapshot_id text not null references snapshot (id),
    measure text not null,
    key text not null,
    value text not null,
    -- 1 when it was shown by an item or a claim: it is then seen only by who may see that. Else it is a count.
    rests integer not null check (rests in (0, 1)),
    unique (snapshot_id, measure, key)
) strict;"];

/// Rows of one measure.
const MOST_ROWS: usize = 50_000;
/// A measure that takes longer is stopped.
const PATIENCE: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// One snapshot for each of these, of what it may see.
    #[serde(default = "everyone")]
    audiences: Vec<String>,
    /// Where a week begins and ends: `Europe/Berlin`.
    #[serde(default = "utc")]
    time_zone: String,
}

fn everyone() -> Vec<String> {
    vec!["everyone".into()]
}

fn utc() -> String {
    "UTC".into()
}

pub struct Snapshots;

impl Module for Snapshots {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "snapshot",
            about: "What your packs' measures say at the end of each week, and what changed since the one before; the tool changes",
            needs: &["lookup"],
            default_on: false,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let settings: Settings = setup.settings()?;
        let zone = TimeZone::get(&settings.time_zone).map_err(|_| {
            let what = format!("`{}` is no time zone; write one like Europe/Berlin", settings.time_zone);
            Error::config("modules.snapshot.time_zone", what)
        })?;
        for name in &settings.audiences {
            if !setup.config.audiences().contains_key(name) {
                let what = format!("nobody is in the audience `{name}`");
                return Err(Error::config("modules.snapshot.audiences", what));
            }
        }
        let measures = Pack::load(&setup.config.root, &setup.config.packs)?.measures;
        if measures.is_empty() {
            return Err(Error::config("modules.snapshot", "no pack in use has a measure; `base` has some"));
        }
        registry.tables("snapshot", TABLES);
        registry.view(View::new(
            "snapshots",
            "What each measure said at the end of a week. `key` is what it is of: a company's id, a channel. `rests_on` is what \
             showed it then.",
            "select s.week, s.made_at, s.audience_id, r.measure, coalesce(e.canonical_id, r.key) as key, r.value,
                    (select v.item_id from main.evidence v where v.thing_id = r.id order by v.ord limit 1) as rests_on
             from main.snapshot_row r join main.snapshot s on s.id = r.snapshot_id left join main.entity e on e.id = r.key
             where {mine s.audience_id} and (r.rests = 0 or {backed r.id})",
        ));
        let about: Vec<(String, String)> =
            measures.iter().map(|measure| (measure.id.clone(), measure.about.clone())).collect();
        registry.tool(Tool::new(
            "changes",
            "What changed in a week: each measure at its end against the week before, with what shows each change.",
            json!({ "type": "object", "additionalProperties": false, "properties": {
                "week": { "type": "string", "description": "2026-W01; without it, the last one that ended" },
                "measure": { "type": "string", "description": "Only this one" }
            } }),
            move |asking, ask: Ask| changes(&about, asking, &ask),
        ));
        registry.job(Write { audiences: settings.audiences, zone, measures });
        Ok(())
    }
}

/// A week of the calendar, and where it begins and ends.
struct Week {
    name: String,
    from: Timestamp,
    to: Timestamp,
}

/// The last week that is over.
fn last_week(now: Timestamp, zone: &TimeZone) -> Result<Week> {
    let wrong = |error: jiff::Error| Error::broken(format!("the week could not be worked out: {error}"));
    let today = zone.to_datetime(now).date();
    let back = i64::from(today.weekday().to_monday_zero_offset());
    let monday = today.checked_sub(back.days()).map_err(wrong)?;
    let before = monday.checked_sub(7.days()).map_err(wrong)?;
    let midnight = |day: jiff::civil::Date| zone.to_timestamp(day.at(0, 0, 0, 0)).map_err(wrong);
    let week = before.iso_week_date();
    let name = format!("{}-W{:02}", week.year(), week.week());
    Ok(Week { name, from: midnight(before)?, to: midnight(monday)? })
}

struct Write {
    audiences: Vec<String>,
    zone: TimeZone,
    measures: Vec<Measure>,
}

struct Row {
    measure: String,
    key: String,
    value: String,
    shown_by: Option<ShownBy>,
}

/// An item or a claim that showed a row.
struct ShownBy {
    id: String,
    evidence: Vec<Evidence>,
    /// Whether it is in a model's words.
    by_model: bool,
}

impl ShownBy {
    /// Whether it still shows. Meanwhile words may have been taken out of it, or it was hidden.
    fn still_shows(&self, reader: &Reader) -> Result<bool> {
        let view = if id::kind(&self.id) == Some("item") { "items" } else { "claims" };
        let sql = format!("select 1 as one from {view} where id = ?1");
        Ok(!reader.query(&sql, &[&self.id], 1)?.rows.is_empty())
    }
}

impl Job for Write {
    fn name(&self) -> &'static str {
        "snapshot"
    }

    fn every(&self) -> Duration {
        Duration::from_secs(3_600)
    }

    fn run(&self, brain: &Brain, stop: &Stop) -> Result<String> {
        let week = last_week(brain.store.clock.now(), &self.zone)?;
        let mut written = 0;
        for name in &self.audiences {
            let audience = brain.store.read(|db| audience::named(db, name))?;
            let id = id::make("snap", &[&week.name, &audience.to_string()]);
            let sql = "select exists (select 1 from snapshot where id = ?1)";
            let there: bool = brain.store.read(|db| Ok(db.query_row(sql, [&id], |row| row.get(0))?))?;
            if there || stop.is_set() {
                continue;
            }
            if let Some(what) = brain.store.read(|db| still_being_read(db, brain, audience))? {
                return Ok(format!("{}: not written yet, {what}", week.name));
            }
            let theirs = brain.store.read(|db| audience::open_to_all_of(db, &brain.config, audience))?;
            let reader = Reader::with_audiences(&brain.store, theirs, &brain.registry.views)?
                .with_patience(PATIENCE)
                .with_most(MOST_ROWS);
            let mut rows = Vec::new();
            for measure in self.measures.iter().filter(|measure| is_there(brain, measure)) {
                rows.extend(self.take(brain, &reader, measure, &week)?);
            }
            brain.store.write(|tx| {
                // Nobody else writes while we do, so what the reader sees now is how it is.
                let mut stand = Vec::with_capacity(rows.len());
                for row in rows {
                    if row.shown_by.as_ref().map_or(Ok(true), |by| by.still_shows(&reader))? {
                        stand.push(row);
                    }
                }
                save(tx, &id, &week.name, audience, &brain.store.clock.stamp(), &stand)
            })?;
            written += 1;
        }
        Ok(format!("{}: {written} written", week.name))
    }
}

/// While the sources are read for the first time, what is held is no week. Written down, it would make all of the next one new. A source
/// that cannot be read holds this up for a week at most.
fn still_being_read(db: &Connection, brain: &Brain, audience: i64) -> Result<Option<String>> {
    let one = |sql: &str, given: &[&dyn ToSql]| -> Result<bool> {
        Ok(db.query_row(sql, given, |row| row.get::<_, Option<bool>>(0))?.unwrap_or_default())
    };
    let week_ago = stamp(brain.store.clock.now() - 168.hours());
    let settled = "select exists (select 1 from snapshot where audience_id = ?1) or min(started_at) <= ?2 from collect_run";
    if one(settled, &[&audience, &week_ago])? {
        return Ok(None);
    }
    let read = "select exists (select 1 from collect_run where source = ?1 and state = 'ok') and not exists (
                    select 1 from stream s where s.source = ?1 and s.listed = 1 and not exists (
                        select 1 from collect_run r where r.source = s.source and r.stream = s.name and r.state = 'ok'))";
    for (name, _) in brain.config.sources.iter().filter(|(_, source)| source.enabled) {
        if !one(read, &[name])? {
            return Ok(Some(format!("the source {name} was not read to its end once")));
        }
    }
    let waits = "select exists (select 1 from step_state where step = 'parse' and state = 'waiting')";
    Ok(one(waits, &[])?.then(|| "what came in is still worked through".to_owned()))
}

fn is_there(brain: &Brain, measure: &Measure) -> bool {
    measure.needs.as_ref().is_none_or(|need| brain.registry.views.iter().any(|view| view.name == *need))
}

impl Write {
    fn take(&self, brain: &Brain, reader: &Reader, measure: &Measure, week: &Week) -> Result<Vec<Row>> {
        let wrong = |what: String| Error::broken(format!("the measure `{}`: {what}", measure.id));
        let (from, to) = (stamp(week.from), stamp(week.to));
        let given: [&dyn ToSql; 2] = [&from, &to];
        let used = if measure.query.contains("?2") { 2 } else { usize::from(measure.query.contains("?1")) };
        let found = reader.query(&measure.query, &given[..used], MOST_ROWS);
        let found = found.map_err(|error| wrong(error.to_string()))?;
        if found.more {
            return Err(wrong(format!("it gives more than {MOST_ROWS} rows; count or group them")));
        }
        let rows = found.rows.iter().map(|row| self.row(brain, measure, row)).collect::<Result<Vec<_>>>()?;
        let mut keys = BTreeSet::new();
        // Of two rows with one key only one could be kept, and it must not rest on what showed the other.
        if let Some(twice) = rows.iter().find(|row| !keys.insert(&row.key)) {
            return Err(wrong(format!("two rows have the key `{}`; group them", twice.key)));
        }
        Ok(rows)
    }

    fn row(&self, brain: &Brain, measure: &Measure, row: &Map<String, Value>) -> Result<Row> {
        let wrong = |what: &str| Error::broken(format!("the measure `{}`: {what}", measure.id));
        let plain = |value: &Value| value.as_str().map_or_else(|| value.to_string(), ToOwned::to_owned);
        let value = row.get("value").ok_or_else(|| wrong("its query gives no column `value`"))?;
        let key = row.get("key").filter(|key| !key.is_null()).map(plain).unwrap_or_default();
        let rests_on = row.get("rests_on").and_then(Value::as_str);
        // A count tells nothing of anyone. A row about a company does, and must go when what shows it goes.
        if key.starts_with("ent_") && rests_on.is_none() {
            return Err(wrong("a row about a company needs `rests_on`, or it could not be taken back"));
        }
        let shown_by = rests_on.map(|id| brain.store.read(|db| behind(db, id))).transpose()?;
        Ok(Row { measure: measure.id.clone(), key, value: plain(value), shown_by })
    }
}

/// The items behind an item's or a claim's id, and whether a model wrote what they show.
fn behind(db: &Connection, id: &str) -> Result<ShownBy> {
    let own = id.to_owned();
    if id::kind(id) == Some("item") {
        let rev = db.query_row("select rev from item where id = ?1", [id], |row| row.get(0))?;
        let evidence = vec![Evidence { item: id.to_owned(), rev, quote: None }];
        return Ok(ShownBy { id: own, evidence, by_model: false });
    }
    let sql = "select exists (select 1 from claim where id = ?1 and kind = 'said')";
    let by_model = db.query_row(sql, [id], |row| row.get(0))?;
    Ok(ShownBy { evidence: evidence::of(db, std::slice::from_ref(&own))?, id: own, by_model })
}

fn save(tx: &Transaction<'_>, id: &str, week: &str, audience: i64, now: &str, rows: &[Row]) -> Result<()> {
    tx.execute(
        "insert into snapshot (id, week, audience_id, made_at) values (?1, ?2, ?3, ?4)",
        params![id, week, audience, now],
    )?;
    for row in rows {
        let row_id = id::make("snaprow", &[id, &row.measure, &row.key]);
        tx.execute(
            "insert into snapshot_row (id, snapshot_id, measure, key, value, rests) values (?1, ?2, ?3, ?4, ?5, ?6)
             on conflict do nothing",
            params![row_id, id, row.measure, row.key, row.value, row.shown_by.is_some()],
        )?;
        match &row.shown_by {
            Some(ShownBy { evidence, by_model: true, .. }) => {
                evidence::rest_model_words_on(tx, &row_id, evidence)?;
            }
            Some(ShownBy { evidence, .. }) => evidence::rest_on(tx, &row_id, evidence)?,
            None => {}
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    week: Option<String>,
    measure: Option<String>,
}

fn changes(about: &[(String, String)], asking: &Asking<'_>, ask: &Ask) -> Result<Answer> {
    // Of the snapshots a reader may see, the one of the widest view: the most rows.
    let sql =
        "select week, audience_id, made_at, count(*) as rows from snapshots where ?1 is null or week = ?1
               group by week, audience_id order by week desc, rows desc";
    let Some(now) = asking.reader.query(sql, &[&ask.week], 1)?.rows.pop() else {
        let what = "no week is written down yet that you may read; the first is, when a week ends";
        return Ok(Answer::of(json!({})).note(what));
    };
    let (week, audience) = (now["week"].as_str().unwrap_or_default(), now["audience_id"].as_i64());
    let sql = "select max(week) as week from snapshots where audience_id = ?1 and week < ?2";
    let before = asking.reader.query(sql, &[&audience, &week], 1)?.rows.pop();
    let before = before.and_then(|row| Some(row["week"].as_str()?.to_owned()));
    let mut measures = Vec::new();
    let mut cut = false;
    for (measure, about) in about.iter().filter(|(id, _)| ask.measure.as_ref().is_none_or(|one| one == id)) {
        let found = asking.reader.query(
            "with now as (select * from snapshots where audience_id = ?1 and week = ?2 and measure = ?4),
                  old as (select * from snapshots where audience_id = ?1 and week = ?3 and measure = ?4)
             select key, e.name, was, value, rests_on from (
                 select now.key, old.value as was, now.value, now.rests_on
                 from now left join old on old.key = now.key where now.value is not old.value
                 union all
                 select old.key, old.value, null, null from old where not exists (select 1 from now where now.key = old.key))
             left join entities e on e.id = key order by was is null, value is null, key",
            &[&audience, &week, &before, measure],
            100,
        )?;
        cut |= found.more;
        let rows = found.rows.into_iter().map(|row| {
            let mut one = json!({ "key": row["key"], "was": row["was"], "is": row["value"], "rests_on": row["rests_on"] });
            if row["name"].is_string() {
                one["name"] = row["name"].clone();
            }
            one
        });
        let rows: Vec<Value> = rows.collect();
        measures.push(json!({ "measure": measure, "about": about, "changes": rows }));
    }
    let mut answer = Answer::of(json!({ "week": week, "against": before, "measures": measures }));
    if before.is_none() {
        answer = answer.note("this is the first week written down: everything is new");
    }
    Ok(if cut {
        answer.note("only the first 100 changes of a measure; `query` reads `snapshots`")
    } else {
        answer
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_week_ends_on_sunday_where_the_company_is() {
        let week =
            |now: &str, zone: &str| last_week(now.parse().unwrap(), &TimeZone::get(zone).unwrap()).unwrap();
        // Monday, 5 January 2026, half past midnight in Berlin.
        let berlin = week("2026-01-04T23:30:00Z", "Europe/Berlin");
        assert_eq!((berlin.name.as_str(), stamp(berlin.to).as_str()), ("2026-W01", "2026-01-04T23:00:00Z"));
        assert_eq!(week("2026-01-04T23:30:00Z", "UTC").name, "2025-W52");
        assert_eq!(stamp(berlin.from), "2025-12-28T23:00:00Z");
    }
}
