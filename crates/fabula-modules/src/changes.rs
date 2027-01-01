//! What changed on the pages that are watched: the lines that came and those that went, each time a page said something new. Every version of a page is
//! kept anyway; this is so that nobody has to lay two of them side by side.

use std::collections::{BTreeMap, BTreeSet};

use fabula_core::document::Text;
use fabula_core::registry::{Asking, Span};
use fabula_core::rusqlite::{OptionalExtension, params};
use fabula_core::{Done, ItemRef, Manifest, Module, Registry, Result, Setup, Step, Store, View};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::brief::rows;

const TABLES: &[&str] = &["create table page_now (
    item_id text primary key references item (id),
    rev integer not null,
    lines text not null
) strict;
create table page_change (
    item_id text not null references item (id),
    rev integer not null,
    at text not null,
    came text not null,
    went text not null,
    came_lines integer not null,
    went_lines integer not null,
    primary key (item_id, rev)
) strict, without rowid;"];

/// Of one change. How many there were stands beside them.
const MOST_LINES: usize = 60;
const LONGEST_LINE: usize = 400;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {}

pub struct Changes;

impl Module for Changes {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "changes",
            about: "What came and what went on the pages that a source of the kind `web` watches, for the brief and as a view",
            needs: &["lookup"],
            default_on: true,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let Settings {} = setup.settings()?;
        // Only of pages that anyone can read: a line that went is kept here, also one that was taken out of another source because nobody may see it.
        let watched = setup.config.sources.iter().filter(|(_, source)| source.adapter == "web");
        let sources: BTreeSet<String> = watched.map(|(name, _)| name.clone()).collect();
        if sources.is_empty() {
            return Ok(());
        }
        registry.tables("changes", TABLES);
        registry.view(View::new(
            "page_changes",
            "What changed on a watched page, one row each time it said something new: `came` and `went` are lists of lines, and `came_lines` and `went_lines` \
             how many there were. A line that was rewritten stands in both. For the company of a page join `entity_items`.",
            "select c.item_id as id, i.source, d.title, d.url, c.at, c.came, c.went, c.came_lines, c.went_lines
             from main.page_change c join main.item i on i.id = c.item_id join main.document d on d.item_id = i.id where {shown i}",
        ));
        registry.section("changed_pages", section);
        registry.step(Compare { sources });
        Ok(())
    }
}

/// The pages that changed in these days, the latest first, with the first lines of what came and went.
fn section(asking: &Asking<'_>, span: &Span) -> Result<Option<Value>> {
    // Nobody of ours has a part in them.
    if span.of.is_some() {
        return Ok(None);
    }
    let first = |lines: &str| {
        format!("(select json_group_array(value) from (select value from json_each(c.{lines}) limit 5))")
    };
    let sql = format!(
        "select id, title, url, substr(at, 1, 10) as day, came_lines, went_lines, {} as came, {} as went from page_changes c
         where at >= ?1 order by at desc, id",
        first("came"),
        first("went")
    );
    let mut changed = rows(asking, &sql, &[&span.since], span.most)?;
    for one in &mut changed {
        for lines in ["came", "went"] {
            one[lines] = serde_json::from_str(one[lines].as_str().unwrap_or("[]"))?;
        }
    }
    Ok((!changed.is_empty()).then(|| changed.into()))
}

struct Compare {
    sources: BTreeSet<String>,
}

impl Step for Compare {
    fn name(&self) -> &'static str {
        "compare"
    }

    fn made_with(&self, _: &str) -> String {
        "1".into()
    }

    /// Who may see it the view asks as it is read.
    fn minds_audience(&self) -> bool {
        false
    }

    fn passes_over(&self) -> String {
        self.sources.iter().cloned().collect::<Vec<_>>().join(" ")
    }

    fn concerns(&self, source: &str, _: &str, _: &str) -> bool {
        self.sources.contains(source)
    }

    fn run(&self, store: &Store, item: &ItemRef) -> Result<Done> {
        if !self.sources.contains(&item.source) {
            return Ok(Done::Skip("it is no watched page".into()));
        }
        let (now, before, at) = store.read(|db| {
            let before = "select rev, lines from page_now where item_id = ?1";
            let before: Option<(i64, String)> =
                db.query_row(before, [&item.id], |row| Ok((row.get(0)?, row.get(1)?))).optional()?;
            let at = "select collected_at from revision where item_id = ?1 and rev = ?2";
            let at: Option<String> =
                db.query_row(at, params![item.id, item.rev], |row| row.get(0)).optional()?;
            Ok((Text::load(db, &item.id)?.unwrap_or_default().text, before, at))
        })?;
        let now: Vec<String> = now.lines().map(str::trim).filter(|line| !line.is_empty()).map(cut).collect();
        let changed = match &before {
            Some((rev, lines)) if *rev != item.rev => {
                Some(differ(&serde_json::from_str::<Vec<String>>(lines)?, &now))
            }
            _ => None,
        };
        let changed = changed.filter(|(came, went)| !came.is_empty() || !went.is_empty());
        let (id, rev, at) = (item.id.clone(), item.rev, at.unwrap_or_else(|| store.clock.stamp()));
        Ok(Done::write(move |tx| {
            tx.execute(
                "insert into page_now (item_id, rev, lines) values (?1, ?2, ?3)
                 on conflict (item_id) do update set rev = excluded.rev, lines = excluded.lines",
                params![id, rev, json!(now).to_string()],
            )?;
            if let Some((came, went)) = changed {
                let some = |lines: &[String]| json!(lines[..lines.len().min(MOST_LINES)]).to_string();
                tx.execute(
                    "insert into page_change (item_id, rev, at, came, went, came_lines, went_lines) values (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     on conflict (item_id, rev) do nothing",
                    params![id, rev, at, some(&came), some(&went), came.len(), went.len()],
                )?;
            }
            Ok(())
        }))
    }
}

fn cut(line: &str) -> String {
    line.chars().take(LONGEST_LINE).collect()
}

/// The lines that came and those that went. One that only moved is neither.
fn differ(before: &[String], now: &[String]) -> (Vec<String>, Vec<String>) {
    let less = |these: &[String], those: &[String]| -> Vec<String> {
        let mut held: BTreeMap<&str, usize> = BTreeMap::new();
        for line in those {
            *held.entry(line).or_default() += 1;
        }
        let is_new = |line: &&String| match held.get_mut(line.as_str()) {
            Some(left) if *left > 0 => {
                *left -= 1;
                false
            }
            _ => true,
        };
        these.iter().filter(is_new).cloned().collect()
    };
    (less(now, before), less(before, now))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_that_moved_is_no_change_and_one_that_stands_twice_is() {
        let lines = |text: &str| text.split(' ').map(ToOwned::to_owned).collect::<Vec<_>>();
        assert_eq!(differ(&lines("a b c"), &lines("c a b")), (vec![], vec![]));
        assert_eq!(differ(&lines("a b"), &lines("a d a")), (lines("d a"), lines("b")));
    }
}
