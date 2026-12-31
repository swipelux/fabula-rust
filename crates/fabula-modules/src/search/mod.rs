//! Word search over everything a reader may read.

mod words;

use std::collections::{BTreeMap, BTreeSet};

use fabula_core::document::Text;
use fabula_core::registry::{Answer, Asking, Tool};
use fabula_core::rusqlite::{Connection, OptionalExtension, Transaction, params};
use fabula_core::{Done, Error, ItemRef, Manifest, Module, Registry, Result, Setup, Step, Store, View};
use serde::Deserialize;
use serde_json::{Value, json};

use words::Words;

/// A passage is about this long: enough to be understood, short enough to be read.
const LONG: usize = 900;
/// The best passages of one audience that are looked at. Many may be of one talk.
const LOOKED_AT: usize = 3_000;
/// A word in more than one of so many passages is a common one, once it stands in more than a few.
const COMMON: i64 = 8;
const FEW: i64 = 200;

const TABLES: &[&str] = &[
    "create table passage (
    id integer primary key,
    item_id text not null references item (id),
    ord integer not null,
    start integer not null,
    stop integer not null,
    -- us, them, unknown or both
    side text not null,
    audience_id integer not null,
    unique (item_id, ord)
) strict;",
    // 1 when all of it was only copied from elsewhere, as the mail that an answer has below it.
    "alter table passage add column quoted integer not null default 0 check (quoted in (0, 1));
     create index passage_audience on passage (audience_id);",
];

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
            "Finds words in calls, mail, chat, issues, documents and pages. Gives the best passage of each talk or document with its item's id; \
             `more_in_it` says how many more fit there. Words are matched in their other forms too (`invoices` finds `invoice`), not by \
             meaning: try other words when nothing fits.",
            json!({ "type": "object", "additionalProperties": false, "required": ["words"], "properties": {
                "words": { "type": "string" },
                "entity": { "type": "string", "description": "Only items this company or person took part in or is named in, by its id" },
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
    quoted: bool,
}

/// Cuts a text into passages at its own seams: between stretches, and inside a long one between sentences. What was copied from elsewhere is
/// in none with what is new.
fn cut(text: &Text) -> Vec<Cut> {
    let mut cuts: Vec<Cut> = Vec::new();
    for stretch in text.stretches.iter().filter(|stretch| stretch.role != "system") {
        let quoted = stretch.role == "quoted";
        for (start, stop) in pieces(&text.text, stretch.start, stretch.stop) {
            match cuts.last_mut() {
                Some(last) if last.quoted == quoted && stop - last.start <= LONG => {
                    last.stop = stop;
                    if last.side != stretch.side {
                        "both".clone_into(&mut last.side);
                    }
                }
                _ => cuts.push(Cut { start, stop, side: stretch.side.clone(), quoted }),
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
        format!("2 {}", self.words.languages())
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
                "create virtual table if not exists {index} using fts5(title, words, content = '', contentless_delete = 1);
                 create virtual table if not exists {index}_terms using fts5vocab({index}, 'row')"
            ))?;
            for (ord, (cut, words)) in passages.iter().enumerate() {
                tx.prepare_cached(
                    "insert into passage (item_id, ord, start, stop, side, audience_id, quoted) values (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )?
                .execute(params![id, ord, cut.start, cut.stop, cut.side, audience, cut.quoted])?;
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

/// A passage as readers know it: its item, and which of the item's it is. And how many more of the same talk fit.
type Place = (String, i64, usize);

/// How well a passage fits: the smaller the better.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
struct Fit {
    /// 0 with every word that tells something, 1 with any; and in between, words that were only copied from elsewhere.
    tier: u8,
    score: f64,
}

/// The passages that fit best, one for each talk: a thread of mails, a day in a channel, a call. `limits` narrow what is looked at, so that
/// nothing is cut off before it is asked for. What was hidden since it was indexed does not stand in the way of the rest of its talk; what may be
/// seen is for the reader's connection to say.
fn ranked(db: &Connection, audiences: &[i64], words: &Words, ask: &Ask) -> Result<Vec<Place>> {
    let mut best: BTreeMap<i64, Fit> = BTreeMap::new();
    for audience in audiences {
        let index = index_of(*audience);
        if !is_there(db, &index)? {
            continue;
        }
        let Some((all, any)) = words.question(&ask.words, |forms| is_common(db, *audience, forms))? else {
            continue;
        };
        let sql = format!(
            "select hit.rowid, bm25({index}, 4.0, 1.0), p.quoted from {index} hit
             join passage p on p.id = hit.rowid join item i on i.id = p.item_id join document d on d.item_id = i.id
             where {index} match ?1 and i.shown = 1 and i.audience_id = p.audience_id and (?2 is null or d.channel = ?2) and (?3 is null or i.source = ?3)
                 and (?4 is null or p.side in (?4, 'both'))
                 and (?5 is null or coalesce(d.at, i.first_seen_at) >= ?5) and (?6 is null or coalesce(d.at, i.first_seen_at) < ?6 || 'T99')
                 and (?7 is null or p.item_id in (
                     select s.item_id from entity asked join entity same on same.canonical_id = asked.canonical_id
                     join entity_seen s on s.entity_id = same.id where asked.id = ?7))
             order by 2 limit {LOOKED_AT}"
        );
        for (tier, terms) in [(0, &all), (2, &any)] {
            let mut statement = db.prepare(&sql)?;
            let limits = params![terms, ask.channel, ask.source, ask.side, ask.since, ask.until, ask.entity];
            let hits = statement.query_map(limits, |row| {
                Ok((row.get(0)?, Fit { tier: tier + row.get::<_, u8>(2)?, score: row.get(1)? }))
            })?;
            for hit in hits {
                let (passage, fit) = hit?;
                best.entry(passage).or_insert(fit);
            }
        }
    }
    let mut ranked: Vec<_> = best.into_iter().collect();
    ranked.sort_by(|a, b| a.1.tier.cmp(&b.1.tier).then(a.1.score.total_cmp(&b.1.score)).then(b.0.cmp(&a.0)));
    let mut place = db.prepare_cached(
        "select p.item_id, p.ord, case when d.channel = 'mail' then coalesce(d.fields ->> 'thread', p.item_id) else p.item_id end
         from passage p join document d on d.item_id = p.item_id where p.id = ?1",
    )?;
    let mut talks: BTreeMap<String, usize> = BTreeMap::new();
    let mut places: Vec<Place> = Vec::new();
    for (passage, _) in ranked {
        let found =
            place.query_row([passage], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).optional()?;
        let Some((item, ord, talk)): Option<(String, i64, String)> = found else { continue };
        match talks.get(&talk) {
            Some(at) => places[*at].2 += 1,
            None => {
                talks.insert(talk, places.len());
                places.push((item, ord, 0));
            }
        }
    }
    Ok(places)
}

fn is_there(db: &Connection, table: &str) -> Result<bool> {
    let sql = "select exists (select 1 from sqlite_schema where name = ?1)";
    Ok(db.prepare_cached(sql)?.query_row([table], |row| row.get(0))?)
}

/// Whether a word stands in so many of an audience's passages that it tells nothing: `the`, `our`, `you`. Counted and not listed, so that it
/// holds in every language, and by what this audience may read alone.
fn is_common(db: &Connection, audience: i64, forms: &BTreeSet<String>) -> Result<bool> {
    let index = index_of(audience);
    // An index that an older version made has none before the next text comes in.
    if !is_there(db, &format!("{index}_terms"))? {
        return Ok(false);
    }
    let mut statement =
        db.prepare_cached(&format!("select coalesce(sum(doc), 0) from {index}_terms where term = ?1"))?;
    let mut held: i64 = 0;
    for form in forms {
        held = held.max(statement.query_row([form], |row| row.get(0))?);
    }
    if held < FEW {
        return Ok(false);
    }
    let all = "select count(*) from passage where audience_id = ?1";
    let all: i64 = db.prepare_cached(all)?.query_row([audience], |row| row.get(0))?;
    Ok(held * COMMON > all)
}

fn search(words: &Words, asking: &Asking<'_>, ask: &Ask) -> Result<Answer> {
    if words.of(&ask.words).is_empty() {
        return Err(Error::refused("give at least one word"));
    }
    let ranked = asking.brain.store.read(|db| ranked(db, asking.reader.audiences(), words, ask))?;
    let limit = ask.limit.clamp(1, 50);
    // The order is ours; what of it may be seen is the reader's connection's to say.
    let found = asking.reader.query(
        "select p.item_id, i.title, i.channel, i.source, i.at, i.url, p.side, p.text, hit.value ->> 2 as more_in_it
         from json_each(?1) hit
         join passages p on p.item_id = hit.value ->> 0 and p.ord = hit.value ->> 1 join items i on i.id = p.item_id
         where (?2 is null or i.channel = ?2) and (?3 is null or i.source = ?3) and (?4 is null or p.side in (?4, 'both'))
           and (?5 is null or i.at >= ?5) and (?6 is null or i.at < ?6 || 'T99')
           and (?7 is null or i.id in (select item_id from entity_items where entity_id = (select entity_id from entity_ids where id = ?7)))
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
