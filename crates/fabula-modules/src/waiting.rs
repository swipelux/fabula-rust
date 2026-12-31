//! Who waits for an answer: they for ours, or we for theirs.
//!
//! A step notes for each conversation who spoke last and whether that asks for an answer at all, with no model. Everything else is worked
//! out as it is read, from what the reader may see: a thread of mails is one talk, and whoever of ours has spoken with the company since, by
//! whatever way, has answered.

use std::sync::Arc;

use fabula_core::registry::{Answer, Asking, Span, Tool};
use fabula_core::rusqlite::{Connection, params};
use fabula_core::{Done, ItemRef, Manifest, Module, Registry, Result, Setup, Step, Store, View, id};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::brief::rows;
use crate::stages::text;

/// Raise it when a talk is judged in another way.
const VERSION: &str = "1";

const TABLES: &[&str] = &["create table turn (
    item_id text primary key references item (id),
    -- Who spoke last: us or them.
    side text not null,
    at text,
    -- When the last to speak began to: the first of what they said with nothing of the other side after it.
    since text,
    -- 0 when it asks for no answer: thanks, a no, an automatic word.
    asks integer not null check (asks in (0, 1)),
    -- When one of ours last spoke in it, and when someone from outside did.
    ours_at text,
    theirs_at text
) strict, without rowid;"];

/// A few words that hold none but these close a talk.
const CLOSING: &[&str] = &[
    "a",
    "again",
    "all",
    "and",
    "awesome",
    "best",
    "cheers",
    "cool",
    "do",
    "good",
    "got",
    "great",
    "it",
    "k",
    "lot",
    "many",
    "much",
    "nice",
    "noted",
    "ok",
    "okay",
    "perfect",
    "received",
    "regards",
    "so",
    "sounds",
    "thank",
    "thanks",
    "thx",
    "ty",
    "very",
    "well",
    "will",
    "you",
    "благодарю",
    "большое",
    "вам",
    "договорились",
    "и",
    "ок",
    "окей",
    "отлично",
    "понял",
    "поняла",
    "принято",
    "спасибо",
    "супер",
    "тебе",
    "хорошо",
];
const LONGEST_CLOSING: usize = 8;

/// A no, when it asks nothing.
const NO: &[&str] = &[
    "do not need",
    "doesn't make sense",
    "don't need",
    "dont need",
    "i will pass",
    "i'll pass",
    "no interest",
    "no need",
    "no thank you",
    "no thanks",
    "not interested",
    "not needed",
    "not relevant",
    "stop writing",
    "we are fine",
    "we're fine",
    "не актуально",
    "не интересно",
    "нет, спасибо",
];

/// What a program answers for someone who is away.
const AWAY: &[&str] = &[
    "accepted this invitation",
    "automatic reply",
    "auto-reply",
    "autoreply",
    "declined this invitation",
    "i am away",
    "i am currently away",
    "i'm away",
    "i'm currently away",
    "limited access to email",
    "limited access to my email",
    "on annual leave",
    "on holiday",
    "on leave until",
    "on vacation",
    "out of office",
    "out of the office",
];

/// ```toml
/// [modules]
/// waiting = { channels = ["mail", "linkedin"], most_days = 180 }
/// ```
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// Where one side speaks to the other and waits. A channel of a chat goes on whoever spoke last, so it is not here.
    #[serde(default = "letters")]
    channels: Vec<String>,
    /// What nobody answered for longer is over.
    #[serde(default = "half_a_year")]
    most_days: u32,
    /// Words that close a talk in your language, besides the English and Russian ones: `["gracias", "vale"]`.
    #[serde(default)]
    closing: Vec<String>,
}

fn letters() -> Vec<String> {
    vec!["mail".into(), "linkedin".into()]
}
const fn half_a_year() -> u32 {
    180
}

pub struct Waiting;

impl Module for Waiting {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "waiting",
            about: "Who waits for an answer, they for ours or we for theirs; the view waits and the tool waiting",
            needs: &["lookup"],
            default_on: true,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let settings: Settings = setup.settings()?;
        registry.tables("waiting", TABLES);
        registry.view(View::new(
            "waits",
            "A talk by mail or in messages that waits for an answer. `waits_for` is `us` when they wrote last and nobody of ours has spoken \
             with them since, `them` when we did and they had answered before. `since` is when that began, `ours` the names of ours in it, \
             `first` is 1 when nobody of ours ever spoke with them: a first question, or somebody who sells something. \
             `id` the item to open.",
            &sql(&settings)?,
        ));
        registry.facet("waits", |asking, entity| {
            let sql = "select id, waits_for, channel, title, substr(since, 1, 10) as since from waits where entity_id = ?1 order by since desc";
            let found = asking.reader.query(sql, &[&entity], 10)?.rows;
            Ok((!found.is_empty()).then(|| found.into_iter().map(Value::Object).collect()))
        });
        registry.section("waiting", section);
        registry.tool(Tool::new(
            "waiting",
            "Who waits for an answer: they for ours, or we for theirs, the longest wait first, with the last words. Thanks, a no and talks \
             that went on elsewhere are left out.",
            json!({ "type": "object", "additionalProperties": false, "properties": {
                "for": { "type": "string", "enum": ["us", "them"], "default": "us", "description": "Whose answer is awaited" },
                "whose": { "type": "string", "description": "Only talks of this one of ours, by a part of the name" },
                "entity": { "type": "string", "description": "Only with this company or person" },
                "first": { "type": "boolean", "default": false, "description": "Instead those who wrote to us and whom nobody of ours ever \
                           answered in any way: new questions, and people who sell something" },
                "order": { "type": "string", "enum": ["longest", "latest"], "default": "longest" },
                "from": { "type": "integer", "default": 0 },
                "limit": { "type": "integer", "default": 25, "maximum": 100 }
            } }),
            list,
        ));
        registry.step(Turn {
            closing: settings.closing.iter().map(|word| word.to_lowercase()).collect::<Vec<_>>().into(),
        });
        Ok(())
    }
}

/// A thread is one in whatever mailbox each of its mails lies. Whoever may not see an item gets their answer from the others: nothing here tells that there is more.
fn sql(settings: &Settings) -> Result<String> {
    let channels = settings.channels.iter().map(|one| text(one)).collect::<Result<Vec<_>>>()?.join(", ");
    let days = settings.most_days;
    Ok(format!(
        "select t.item_id as id, t.waits_for, t.since, t.channel, t.title, t.url, t.entity_id, t.person,
                (select json_group_array(coalesce(u.name, substr(u.keys ->> '$[0].value', 1, instr(u.keys ->> '$[0].value' || '@', '@') - 1)))
                 from main.party u where u.item_id = t.item_id and u.side = 'us' and coalesce(u.role, '') not in ('cc', 'bcc')) as ours,
                t.ours_last is null and met.ours_at is null as first
         from (
             select w.*, case when w.side = 'them' then 'us' else 'them' end as waits_for,
                    case when w.side = 'them' then w.their_first else w.at end as since,
                    (select e.canonical_id from main.party p join main.entity e on e.id = coalesce(p.organisation_id, p.person_id)
                     where p.item_id = w.item_id and p.side in ('them', 'unknown') order by p.ord limit 1) as entity_id,
                    (select p.name from main.party p
                     where p.item_id = w.item_id and p.side in ('them', 'unknown') order by p.ord limit 1) as person
             from (
                 select v.*, min(case when v.their_run then v.run_since end) over (partition by v.channel, v.thread) as their_first,
                        max(case when v.their_run then v.asks end) over (partition by v.channel, v.thread) as they_ask
                 from (
                     select x.*, x.side = 'them' and (x.ours_last is null or x.at > x.ours_last) as their_run
                     from (
                         select i.id as item_id, coalesce(d.fields ->> 'thread', i.id) as thread, d.channel, d.title, d.url,
                                n.at, n.side, n.since as run_since, n.asks,
                                max(n.ours_at) over talk as ours_last, max(n.theirs_at) over talk as they_spoke,
                                row_number() over (partition by d.channel, coalesce(d.fields ->> 'thread', i.id)
                                                   order by n.at desc, i.id desc) as place
                         from main.turn n join main.item i on i.id = n.item_id join main.document d on d.item_id = i.id
                         where d.channel in ({channels}) and {{shown i}}
                         window talk as (partition by d.channel, coalesce(d.fields ->> 'thread', i.id))
                     ) x
                 ) v
             ) w
             where w.place = 1 and w.at >= strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-{days} days')
                 and (w.side = 'them' and w.they_ask = 1 or w.side = 'us' and w.they_spoke is not null)
         ) t
         left join (
             select e.canonical_id as entity_id, max(o.ours_at) as ours_at, max(o.theirs_at) as theirs_at
             from main.turn o join main.item i on i.id = o.item_id join main.entity_seen s on s.item_id = o.item_id
             join main.entity e on e.id = s.entity_id where {{shown i}} group by 1
         ) met on met.entity_id = t.entity_id
         where coalesce(case when t.waits_for = 'us' then met.ours_at else met.theirs_at end, '') <= t.since"
    ))
}

struct Turn {
    closing: Arc<[String]>,
}

/// One stretch of a talk that somebody said.
struct Said {
    side: String,
    at: Option<String>,
    words: String,
}

impl Step for Turn {
    fn name(&self) -> &'static str {
        "turn"
    }

    fn made_with(&self, _: &str) -> String {
        id::hash_parts(&[VERSION, &self.closing.join(" ")])
    }

    /// Who may see it the view asks as it is read.
    fn minds_audience(&self) -> bool {
        false
    }

    fn run(&self, store: &Store, item: &ItemRef) -> Result<Done> {
        let said = store.read(|db| said(db, &item.id))?;
        let Some(last) = said.last() else { return Ok(Done::Skip("nobody said anything in it".into())) };
        let run: Vec<&Said> = {
            let same = said.iter().rev().take_while(|one| one.side == last.side);
            same.collect::<Vec<_>>().into_iter().rev().collect()
        };
        let asks = last.side != "them" || self.asks(&run);
        let latest =
            |side: &str| said.iter().rev().find(|one| one.side == side).and_then(|one| one.at.clone());
        let (ours_at, theirs_at) = (latest("us"), latest("them"));
        let (id, side, at, since) = (item.id.clone(), last.side.clone(), last.at.clone(), run[0].at.clone());
        Ok(Done::write(move |tx| {
            tx.prepare_cached(
                "insert into turn (item_id, side, at, since, asks, ours_at, theirs_at) values (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 on conflict (item_id) do update set side = excluded.side, at = excluded.at, since = excluded.since,
                     asks = excluded.asks, ours_at = excluded.ours_at, theirs_at = excluded.theirs_at",
            )?
            .execute(params![id, side, at, since, asks, ours_at, theirs_at])?;
            Ok(())
        }))
    }
}

impl Turn {
    /// Whether what they said last asks for an answer. In doubt it does: one too many is seen, one too few is not.
    fn asks(&self, run: &[&Said]) -> bool {
        let words = run.iter().map(|one| one.words.as_str()).collect::<Vec<_>>().join(" ");
        let words = words.to_lowercase().replace('\u{2019}', "'");
        let blank = words.trim().is_empty();
        if AWAY.iter().any(|one| words.contains(one)) {
            return false;
        }
        if words.contains('?') {
            return true;
        }
        if NO.iter().any(|one| words.contains(one)) {
            return false;
        }
        let words: Vec<&str> =
            words.split(|c: char| !c.is_alphabetic()).filter(|word| !word.is_empty()).collect();
        let closes = |word: &&str| CLOSING.contains(word) || self.closing.iter().any(|one| one == word);
        // With no word at all it is a thumb up. When there is no text, it may be a file.
        blank || words.len() > LONGEST_CLOSING || !words.iter().all(closes)
    }
}

/// What people said in a conversation, in its order. Whoever is not one of ours is of the other side: a question of someone who gives no
/// address and no company should not be lost for it. Where the source does not say when, as in a call, it was at the time of the whole. What a program wrote, and what was copied from before, is nobody's word.
fn said(db: &Connection, item: &str) -> Result<Vec<Said>> {
    let mut statement = db.prepare_cached(
        "select case when p.side = 'us' then 'us' else 'them' end, coalesce(s.at, d.at), cast(substr(cast(d.text as blob), s.start + 1, s.stop - s.start) as text)
         from segment s join document d on d.item_id = s.item_id left join party p on p.item_id = s.item_id and p.ord = s.speaker
         where s.item_id = ?1 and s.role = 'body' and d.kind = 'conversation' and coalesce(p.side, '') <> 'bot' order by s.ord",
    )?;
    let rows = statement
        .query_map([item], |row| Ok(Said { side: row.get(0)?, at: row.get(1)?, words: row.get(2)? }))?;
    Ok(rows.collect::<fabula_core::rusqlite::Result<_>>()?)
}

/// Who waits, in a brief: the longest first, and how many. The days asked for do not matter, as a wait is of now.
fn section(asking: &Asking<'_>, span: &Span) -> Result<Option<Value>> {
    let entity = span.of.as_ref().map(|of| of.entity.clone().unwrap_or_default());
    let of = "(?1 is null or exists (select 1 from parties p where p.item_id = w.id and p.person_id = ?1 and coalesce(p.role, '') not in ('cc', 'bcc')))";
    let count = format!(
        "select count(*) filter (where waits_for = 'us' and first = 0) as for_us, count(*) filter (where waits_for = 'us' and first = 1) as first_letters,
                count(*) filter (where waits_for = 'them') as for_them from waits w where {of}"
    );
    let Some(mut told) = asking.reader.query(&count, &[&entity], 1)?.rows.pop() else { return Ok(None) };
    if told.values().all(|count| count.as_i64() == Some(0)) {
        return Ok(None);
    }
    let longest = format!(
        "select w.id, w.channel, (select e.name from entities e where e.id = w.entity_id) as name, w.title, substr(w.since, 1, 10) as since
         from waits w where w.waits_for = 'us' and w.first = 0 and {of} order by w.since, w.id"
    );
    told.insert("longest".into(), rows(asking, &longest, &[&entity], span.most)?.into());
    Ok(Some(told.into()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    #[serde(default = "us", rename = "for")]
    whom: String,
    whose: Option<String>,
    entity: Option<String>,
    #[serde(default)]
    first: bool,
    #[serde(default)]
    order: Order,
    #[serde(default)]
    from: usize,
    #[serde(default = "twenty_five")]
    limit: usize,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Order {
    #[default]
    Longest,
    Latest,
}

fn us() -> String {
    "us".into()
}
const fn twenty_five() -> usize {
    25
}

fn list(asking: &Asking<'_>, ask: Ask) -> Result<Answer> {
    let order = match ask.order {
        Order::Longest => "asc",
        Order::Latest => "desc",
    };
    let sql = format!(
        "select w.id, w.channel, w.title, w.entity_id, (select e.name from entities e where e.id = w.entity_id) as name, w.person, w.ours,
                substr(w.since, 1, 10) as since, cast(julianday('now') - julianday(w.since) as integer) as days,
                (select substr(l.text, 1, 300) from lines l where l.item_id = w.id and l.role = 'body' order by l.ord desc limit 1) as last_words
         from waits w where w.waits_for = ?1 and w.first = ?5 and (?2 is null or w.entity_id = (select entity_id from entity_ids where id = ?2))
             and (?3 is null or exists (select 1 from json_each(w.ours) o where instr(lower(o.value), lower(?3)) > 0))
         order by w.since {order}, w.id limit -1 offset ?4"
    );
    let from = i64::try_from(ask.from).unwrap_or(i64::MAX);
    let found = asking.reader.query(
        &sql,
        &[&ask.whom, &ask.entity, &ask.whose, &from, &ask.first],
        ask.limit.clamp(1, 100),
    )?;
    let shown = ask.from + found.rows.len();
    let rows = found.rows.into_iter().map(|mut row| {
        let ours = row["ours"].as_str().and_then(|ours| serde_json::from_str(ours).ok());
        row.insert("ours".into(), ours.unwrap_or_default());
        Value::Object(row)
    });
    let mut answer = Answer::of(rows.collect());
    if found.more {
        answer = answer.note(format!("there are more; go on with from = {shown}"));
    }
    if ask.whom == "us" && !ask.first && ask.from == 0 {
        let sql = "select count(*) as n from waits where waits_for = 'us' and first = 1";
        let first = asking.reader.query(sql, &[], 1)?.rows.pop().and_then(|row| row["n"].as_i64());
        if let Some(first) = first.filter(|first| *first > 0) {
            let more = format!(
                "{first} more wrote to us whom nobody of ours ever answered; see them with first = true"
            );
            answer = answer.note(more);
        }
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thanks_a_no_and_an_automatic_word_ask_nothing() {
        let turn = Turn { closing: vec!["gracias".to_owned()].into() };
        let asks = |words: &str| turn.asks(&[&Said { side: "them".into(), at: None, words: words.into() }]);
        for closed in [
            "Thanks!",
            "Ok, noted. Thank you",
            "Спасибо, понял!",
            "Gracias",
            "We’re fine, not interested.",
            "I am out of office until Monday. Urgent?",
            "👍",
        ] {
            assert!(!asks(closed), "{closed}");
        }
        for open in [
            "",
            "Thanks, what does it cost?",
            "Not interested in cards. Do you have accounts?",
            "Good, send it over",
            "Here is the file",
        ] {
            assert!(asks(open), "{open}");
        }
    }
}
