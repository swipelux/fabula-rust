//! Word search over everything a reader may read.

mod words;

use std::collections::BTreeMap;

use fabula_core::document::Text;
use fabula_core::registry::{Answer, Asking, Tool};
use fabula_core::rusqlite::{Connection, OptionalExtension, Transaction, params};
use fabula_core::{Done, Error, ItemRef, Manifest, Module, Registry, Result, Setup, Step, Store, View};
use serde::Deserialize;
use serde_json::{Value, json};

use words::Words;

/// A passage is about this long: enough to be understood, short enough to be read.
const LONG: usize = 900;
/// The best passages of one audience that are looked at before the filters.
const LOOKED_AT: usize = 1_000;

const TABLES: &[&str] = &["create table passage (
    id integer primary key,
    item_id text not null references item (id),
    ord integer not null,
    start integer not null,
    stop integer not null,
    -- us, them, unknown or both
    side text not null,
    audience_id integer not null,
    unique (item_id, ord)
) strict;"];

pub struct Search;

impl Module for Search {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "search",
            about: "Word search in every text, and the tool search",
            needs: &[],
            default_on: true,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let words = Words::new(&setup.config.company.languages)?;
        registry.tables("search", TABLES);
        registry.view(View::new(
            "passages",
            "A stretch of an item's text, as `search` finds it.",
            "select p.item_id, p.ord, p.side,
                    (select group_concat(line, char(10)) from (
                         select coalesce(y.name || ': ', '') || cast(substr(
                                    cast(d.text as blob), max(s.start, p.start) + 1,
                                    min(s.stop, p.stop) - max(s.start, p.start)) as text) as line
                         from main.segment s left join main.party y on y.item_id = s.item_id and y.ord = s.speaker
                         where s.item_id = p.item_id and s.start < p.stop and s.stop > p.start order by s.ord)) as text
             from main.passage p join main.item i on i.id = p.item_id join main.document d on d.item_id = p.item_id
             where {shown i}",
        ));
        registry.step(Index { words: words.clone() });
        registry.tool(Tool::new(
            "search",
            "Finds words in calls, mail, chat, issues, documents and pages. Gives passages with their item's id. Words are \
             matched in their other forms too (`invoices` finds `invoice`), not by meaning: try other words when nothing fits.",
            json!({ "type": "object", "additionalProperties": false, "required": ["words"], "properties": {
                "words": { "type": "string" },
                "entity": { "type": "string", "description": "Only items this entity took part in, by its id" },
                "channel": { "type": "string", "description": "call, mail, chat, issue, doc, ..." },
                "source": { "type": "string" },
                "side": { "type": "string", "enum": ["us", "them"], "description": "Whose words" },
                "since": { "type": "string", "description": "A day: 2026-01-31" },
                "until": { "type": "string" },
                "limit": { "type": "integer", "default": 10, "maximum": 50 }
            } }),
            move |asking, ask| search(&words, asking, &ask),
        ));
        Ok(())
    }
}

struct Index {
    words: Words,
}

struct Cut {
    start: usize,
    stop: usize,
    side: String,
}

/// Cuts a text into passages at its own seams: between stretches, and inside a long one between sentences.
fn cut(text: &Text) -> Vec<Cut> {
    let mut cuts: Vec<Cut> = Vec::new();
    for stretch in text.stretches.iter().filter(|stretch| stretch.role != "system") {
        for (start, stop) in pieces(&text.text, stretch.start, stretch.stop) {
            match cuts.last_mut() {
                Some(last) if stop - last.start <= LONG => {
                    last.stop = stop;
                    if last.side != stretch.side {
                        "both".clone_into(&mut last.side);
                    }
                }
                _ => cuts.push(Cut { start, stop, side: stretch.side.clone() }),
            }
        }
    }
    cuts
}

fn pieces(text: &str, start: usize, stop: usize) -> Vec<(usize, usize)> {
    let mut pieces = Vec::new();
    let mut from = start;
    while stop - from > LONG {
        let most = text.floor_char_boundary(from + LONG);
        let window = &text[from..most];
        // The last end of a sentence, else the last space, else right here.
        let seam =
            window.rfind(['.', '!', '?', '\n']).filter(|seam| *seam > LONG / 3).or_else(|| window.rfind(' '));
        let to = seam.map_or(most, |seam| text.ceil_char_boundary(from + seam + 1));
        pieces.push((from, to));
        from = to;
    }
    if from < stop {
        pieces.push((from, stop));
    }
    pieces
}

/// Each audience has its own index. How often a word stands in texts a reader may not read can then never move an answer.
fn index_of(audience: i64) -> String {
    format!("words_{audience}")
}

fn forget(tx: &Transaction<'_>, item: &str) -> Result<()> {
    let mut statement = tx.prepare_cached("select id, audience_id from passage where item_id = ?1")?;
    let held = statement
        .query_map([item], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<fabula_core::rusqlite::Result<Vec<(i64, i64)>>>()?;
    for (passage, audience) in held {
        tx.execute(&format!("delete from {} where rowid = ?1", index_of(audience)), [passage])?;
    }
    tx.execute("delete from passage where item_id = ?1", [item])?;
    Ok(())
}

impl Step for Index {
    fn name(&self) -> &'static str {
        "index"
    }

    fn made_with(&self, _: &str) -> String {
        format!("1 {}", self.words.languages())
    }

    fn run(&self, store: &Store, item: &ItemRef) -> Result<Done> {
        let id = item.id.clone();
        let (Some(audience), true) = (item.audience, item.shown) else {
            return Ok(Done::write(move |tx| forget(tx, &id)));
        };
        let held = store.read(|db| {
            let title =
                db.query_row("select title from document where item_id = ?1", [&id], |row| row.get(0));
            Ok((Text::load(db, &id)?.unwrap_or_default(), title.optional()?.flatten()))
        })?;
        let (text, title): (Text, Option<String>) = held;
        let title = self.words.of(&title.unwrap_or_default());
        let passages: Vec<(Cut, String)> = cut(&text)
            .into_iter()
            .map(|cut| {
                let words = self.words.of(&text.text[cut.start..cut.stop]);
                (cut, words)
            })
            .collect();
        Ok(Done::write(move |tx| {
            forget(tx, &id)?;
            let index = index_of(audience);
            tx.execute_batch(&format!(
                "create virtual table if not exists {index} using fts5(title, words, content = '', contentless_delete = 1)"
            ))?;
            for (ord, (cut, words)) in passages.iter().enumerate() {
                tx.prepare_cached(
                    "insert into passage (item_id, ord, start, stop, side, audience_id) values (?1, ?2, ?3, ?4, ?5, ?6)",
                )?
                .execute(params![id, ord, cut.start, cut.stop, cut.side, audience])?;
                let sql = format!("insert into {index} (rowid, title, words) values (?1, ?2, ?3)");
                tx.prepare_cached(&sql)?.execute(params![tx.last_insert_rowid(), title, words])?;
            }
            Ok(())
        }))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    words: String,
    entity: Option<String>,
    channel: Option<String>,
    source: Option<String>,
    side: Option<String>,
    since: Option<String>,
    until: Option<String>,
    #[serde(default = "ten")]
    limit: usize,
}

const fn ten() -> usize {
    10
}

/// A passage as readers know it: its item, and which of the item's it is.
type Place = (String, i64);

/// The best passages of each audience the reader is in: those with every word first, each group by BM25.
fn ranked(db: &Connection, audiences: &[i64], all: &str, any: &str) -> Result<Vec<Place>> {
    let mut best: BTreeMap<i64, (u8, f64)> = BTreeMap::new();
    for audience in audiences {
        let index = index_of(*audience);
        let there: bool =
            db.query_row("select exists (select 1 from sqlite_schema where name = ?1)", [&index], |row| {
                row.get(0)
            })?;
        if !there {
            continue;
        }
        let sql = format!(
            "select rowid, bm25({index}, 4.0, 1.0) from {index} where {index} match ?1 order by 2 limit {LOOKED_AT}"
        );
        for (tier, terms) in [(0, all), (1, any)] {
            let mut statement = db.prepare(&sql)?;
            let hits = statement.query_map([terms], |row| Ok((row.get(0)?, row.get(1)?)))?;
            for hit in hits {
                let (passage, score) = hit?;
                best.entry(passage).or_insert((tier, score));
            }
        }
    }
    let mut ranked: Vec<_> = best.into_iter().collect();
    ranked.sort_by(|a, b| a.1.0.cmp(&b.1.0).then(a.1.1.total_cmp(&b.1.1)).then(b.0.cmp(&a.0)));
    let mut place = db.prepare_cached("select item_id, ord from passage where id = ?1")?;
    let places = ranked
        .into_iter()
        .map(|(passage, _)| place.query_row([passage], |row| Ok((row.get(0)?, row.get(1)?))).optional());
    Ok(places.filter_map(Result::transpose).collect::<fabula_core::rusqlite::Result<_>>()?)
}

fn search(words: &Words, asking: &Asking<'_>, ask: &Ask) -> Result<Answer> {
    let Some((all, any)) = words.question(&ask.words) else {
        return Err(Error::refused("give at least one word"));
    };
    let ranked = asking.brain.store.read(|db| ranked(db, asking.reader.audiences(), &all, &any))?;
    let limit = ask.limit.clamp(1, 50);
    // The order is ours; what of it may be seen is the reader's connection's to say.
    let found = asking.reader.query(
        "select p.item_id, i.title, i.channel, i.source, i.at, i.url, p.side, p.text
         from json_each(?1) hit
         join passages p on p.item_id = hit.value ->> 0 and p.ord = hit.value ->> 1 join items i on i.id = p.item_id
         where (?2 is null or i.channel = ?2) and (?3 is null or i.source = ?3) and (?4 is null or p.side in (?4, 'both'))
           and (?5 is null or i.at >= ?5) and (?6 is null or i.at < ?6 || 'T99')
           and (?7 is null or exists (select 1 from parties y where y.item_id = i.id and ?7 in (y.person_id, y.organisation_id)))
         order by hit.key",
        &[
            &serde_json::to_string(&ranked)?,
            &ask.channel,
            &ask.source,
            &ask.side,
            &ask.since,
            &ask.until,
            &ask.entity,
        ],
        limit,
    )?;
    let rows: Value = found.rows.iter().cloned().map(Value::Object).collect();
    let mut answer = Answer::of(rows);
    if found.more {
        answer = answer.note(format!("only the best {limit}; there are more"));
    }
    if found.rows.is_empty() {
        answer = answer.note("no text you may read has these words; try others, or fewer filters");
    }
    Ok(answer)
}
