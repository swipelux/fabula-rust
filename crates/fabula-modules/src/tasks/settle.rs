//! A task that waits for a stage of the ladder is done by itself when its company comes to it, or shows it once more.

use std::time::Duration;

use fabula_core::evidence;
use fabula_core::registry::Job;
use fabula_core::rusqlite::{Connection, OptionalExtension};
use fabula_core::{Brain, Reader, Result, Stop, audience};

use super::{behind, event};
use crate::stages::SIGNS;

/// Whose hand it was, in the task's history.
const BY: &str = "fabula";

pub struct Settle;

/// A task that waits, and those who see it.
struct Waits {
    task: String,
    audience: i64,
    /// Since when: what came before is not what it waits for.
    since: String,
}

/// What it waited for.
struct Came {
    title: String,
    day: String,
    rests_on: String,
}

impl Job for Settle {
    fn name(&self) -> &'static str {
        "tasks"
    }

    fn every(&self) -> Duration {
        Duration::from_mins(10)
    }

    fn run(&self, brain: &Brain, stop: &Stop) -> Result<String> {
        if !brain.registry.views.iter().any(|view| view.name == SIGNS) {
            return Ok("no stage to wait for".into());
        }
        let mut done = 0;
        let mut reader: Option<(i64, Reader)> = None;
        for one in brain.store.read(waiting)? {
            if stop.is_set() {
                break;
            }
            // Only by what everybody who sees the task may read: that it is done would tell the others of it.
            if reader.as_ref().is_none_or(|(audience, _)| *audience != one.audience) {
                let theirs =
                    brain.store.read(|db| audience::open_to_all_of(db, &brain.config, one.audience))?;
                reader = Some((
                    one.audience,
                    Reader::with_audiences(&brain.store, theirs, &brain.registry.views)?,
                ));
            }
            let Some((_, theirs)) = &reader else { continue };
            if let Some(came) = came(theirs, &one)? {
                done += usize::from(finish(brain, &one.task, &came)?);
            }
        }
        Ok(format!("{done} done by themselves"))
    }
}

fn waiting(db: &Connection) -> Result<Vec<Waits>> {
    let sql = "select id, audience_id, coalesce(waits_since, made_at) from task
               where until is not null and hidden is null and state in ('open', 'claimed') order by audience_id, id";
    let mut statement = db.prepare(sql)?;
    let rows = statement
        .query_map([], |row| Ok(Waits { task: row.get(0)?, audience: row.get(1)?, since: row.get(2)? }))?;
    Ok(rows.collect::<fabula_core::rusqlite::Result<_>>()?)
}

/// The first sign since it waits.
fn came(reader: &Reader, waits: &Waits) -> Result<Option<Came>> {
    let sql = format!(
        "select s.title, substr(s.at, 1, 10) as day, s.rests_on
         from tasks t join json_each(t.about) a join entity_ids n on n.id = a.value
         join {SIGNS} s on s.entity_id = n.entity_id and s.stage = t.until
         where t.id = ?1 and s.at > ?2 order by s.at, s.rests_on"
    );
    let row = reader.query(&sql, &[&waits.task, &waits.since], 1)?.rows.pop();
    Ok(row.map(|row| {
        let text = |name: &str| row[name].as_str().unwrap_or_default().to_owned();
        Came { title: text("title"), day: text("day"), rests_on: text("rests_on") }
    }))
}

/// It goes from sight with what shows that it is done.
fn finish(brain: &Brain, task: &str, came: &Came) -> Result<bool> {
    let shows = brain.store.read(|db| behind(db, std::slice::from_ref(&came.rests_on)))?;
    let now = brain.store.clock.stamp();
    brain.store.write(|tx| {
        let sql = "select state from task where id = ?1 and state in ('open', 'claimed') and until is not null";
        if tx.query_row(sql, [task], |row| row.get::<_, String>(0)).optional()?.is_none() {
            return Ok(false);
        }
        let mut rests_on = evidence::of(tx, &[task.to_owned()])?;
        rests_on.extend(shows);
        evidence::rest_on(tx, task, &rests_on)?;
        let over = "update task set state = 'done', claimed_by = null, claimed_until = null, changed_at = ?2 where id = ?1";
        tx.execute(over, [task, &now])?;
        event(tx, task, &now, BY, "done", &format!("{} on {}: {}", came.title, came.day, came.rests_on))?;
        Ok(true)
    })
}
