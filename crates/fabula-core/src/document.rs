//! A document as stored: one text, and which stretch of it is whose.

use std::collections::{BTreeMap, BTreeSet};

use fabula_protocol::{Document, SegmentRole};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::Value;

use crate::mask::mask;
use crate::{Result, clock, evidence};

/// A document's text is its segments with an empty line between. Ranges in it are bytes of UTF-8.
fn lay_out(document: &Document) -> (String, Vec<(usize, usize)>) {
    let mut text = String::new();
    let mut ranges = Vec::with_capacity(document.segments.len());
    for segment in &document.segments {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        let start = text.len();
        text.push_str(&mask(segment.text.trim()));
        ranges.push((start, text.len()));
    }
    (text, ranges)
}

const fn role(role: SegmentRole) -> &'static str {
    match role {
        SegmentRole::Body => "body",
        SegmentRole::Quoted => "quoted",
        SegmentRole::System => "system",
        SegmentRole::File => "file",
    }
}

/// Replaces what is held of an item's document. Quotes already taken from it are looked for again in the new text, and those
/// that no longer stand stop counting in the same transaction.
pub(crate) fn save(tx: &Transaction<'_>, item: &str, rev: i64, document: &Document) -> Result<()> {
    let (text, ranges) = lay_out(document);
    let lost = lost(tx, item, document, &text)?;
    tx.execute("delete from party where item_id = ?1", [item])?;
    tx.execute("delete from segment where item_id = ?1", [item])?;
    tx.execute(
        "insert or replace into document (item_id, rev, kind, channel, title, url, at, noise, fields, text)
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            item,
            rev,
            serde_json::to_value(document.kind)?.as_str(),
            document.channel,
            document.title.as_deref().map(mask),
            document.url,
            document.at.map(clock::stamp),
            document.noise,
            serde_json::to_string(&mask_within(serde_json::to_value(&document.fields)?))?,
            text,
        ],
    )?;
    let mut party = tx.prepare_cached(
        "insert into party (item_id, ord, kind, name, role, keys, organisation) values (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    for (ord, one) in document.parties.iter().enumerate() {
        party.execute(params![
            item,
            ord,
            serde_json::to_value(one.kind)?.as_str(),
            one.name,
            one.role,
            serde_json::to_string(&one.keys)?,
            one.organisation.as_ref().map(serde_json::to_string).transpose()?,
        ])?;
    }
    let mut segment = tx.prepare_cached(
        "insert into segment (item_id, ord, start, stop, speaker, role, at) values (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    for (ord, (one, (start, stop))) in document.segments.iter().zip(ranges).enumerate() {
        let speaker = one.speaker.filter(|speaker| *speaker < document.parties.len());
        segment.execute(params![
            item,
            ord,
            start,
            stop,
            speaker,
            role(one.role),
            one.at.map(clock::stamp)
        ])?;
    }
    evidence::look_again(tx, item, rev, &text, lost)
}

/// All of an item that a model is shown, or that says whom its words are about, as one hash. None before it was first parsed.
pub(crate) fn as_shown(tx: &Transaction<'_>, item: &str) -> Result<Option<String>> {
    let sql = "select json_array(d.kind, d.channel, d.title, d.at, d.noise, d.text,
                   (select json_group_array(json_array(start, stop, speaker, role, at)) from (
                        select * from segment where item_id = d.item_id order by ord)),
                   (select json_group_array(json_array(kind, name, role, side, keys, organisation, person_id, organisation_id)) from (
                        select * from party where item_id = d.item_id order by ord)))
               from document d where d.item_id = ?1";
    let shown: Option<String> = tx.prepare_cached(sql)?.query_row([item], |row| row.get(0)).optional()?;
    Ok(shown.map(|shown| crate::id::hash_bytes(shown.as_bytes())))
}

/// Whether the words of each stretch of the old text still stand in one said by the same side and in the same way. When someone turns out to be
/// one of us, or a stretch to be copied, what a model made of it rests on words that count no longer. What was added around them changes nothing.
pub(crate) fn said_as_before(tx: &Transaction<'_>, item: &str, old: &Text) -> Result<bool> {
    let new = Text::load(tx, item)?.unwrap_or_default();
    let words =
        |text: &'_ Text, one: &Stretch| text.text.get(one.start..one.stop).unwrap_or_default().to_owned();
    let now: BTreeSet<_> =
        new.stretches.iter().map(|one| (words(&new, one), one.side.as_str(), one.role.as_str())).collect();
    Ok(old.stretches.iter().all(|one| {
        let said = (words(old, one), one.side.as_str(), one.role.as_str());
        // Most stand as they were. Only for one that does not are all the others looked through.
        now.contains(&said)
            || now
                .iter()
                .any(|(text, side, role)| (*side, *role) == (said.1, said.2) && text.contains(&said.0))
    }))
}

/// Masks each text in a value. Masking the JSON as a whole could swallow a quote mark and break it.
fn mask_within(value: Value) -> Value {
    match value {
        Value::String(text) => mask(&text).into(),
        Value::Array(list) => list.into_iter().map(mask_within).collect(),
        Value::Object(map) => {
            Value::Object(map.into_iter().map(|(name, value)| (mask(&name), mask_within(value))).collect())
        }
        other => other,
    }
}

/// Whether anything a model may have seen of an item is not in its new text: a stretch, the title, a name. A model's answer is in its
/// own words over all it saw, so it may tell what was taken out though its quote still stands.
fn lost(tx: &Transaction<'_>, item: &str, document: &Document, text: &str) -> Result<bool> {
    let Some(old) = Text::load(tx, item)? else { return Ok(false) };
    let title = "select title from document where item_id = ?1";
    let title: Option<String> = tx.prepare_cached(title)?.query_row([item], |row| row.get(0))?;
    let mut names = tx.prepare_cached("select name from party where item_id = ?1 and name is not null")?;
    let names = names.query_map([item], |row| row.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    let named = |name: &String| document.parties.iter().any(|party| party.name.as_ref() == Some(name));
    let words = |stretch: &Stretch| old.text.get(stretch.start..stretch.stop).unwrap_or_default();
    Ok(title.is_some_and(|title| document.title.as_deref().map(mask) != Some(title))
        || !names.iter().all(named)
        || !old.stretches.iter().all(|stretch| text.contains(words(stretch)))
        || fewer_say_the_same(&old, document))
}

/// Whether someone who said a thing no longer says it, or not as often: of two that answered yes, one took it back.
fn fewer_say_the_same(old: &Text, document: &Document) -> bool {
    let mut left: BTreeMap<(Option<String>, String), usize> = BTreeMap::new();
    for segment in &document.segments {
        let speaker = segment.speaker.and_then(|place| document.parties.get(place)?.name.clone());
        *left.entry((speaker, mask(segment.text.trim()))).or_default() += 1;
    }
    let mut said: BTreeMap<&str, usize> = BTreeMap::new();
    for stretch in &old.stretches {
        *said.entry(old.text.get(stretch.start..stretch.stop).unwrap_or_default()).or_default() += 1;
    }
    // Only words that stood there more than once: that others are gone is seen above, and words may move within a text.
    let twice = |stretch: &&Stretch| said[old.text.get(stretch.start..stretch.stop).unwrap_or_default()] > 1;
    old.stretches.iter().filter(twice).any(|stretch| {
        let words = old.text.get(stretch.start..stretch.stop).unwrap_or_default().to_owned();
        match left.get_mut(&(stretch.speaker.clone(), words)) {
            Some(times) if *times > 0 => {
                *times -= 1;
                false
            }
            _ => true,
        }
    })
}

/// One stretch of a stored document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stretch {
    pub start: usize,
    pub stop: usize,
    pub speaker: Option<String>,
    /// `us`, `them`, `bot` or `unknown`.
    pub side: String,
    /// `body`, `quoted`, `system` or `file`.
    pub role: String,
}

/// A stored document's text and its stretches, in order.
#[derive(Clone, Debug, Default)]
pub struct Text {
    pub text: String,
    pub stretches: Vec<Stretch>,
}

impl Text {
    pub fn load(connection: &Connection, item: &str) -> Result<Option<Self>> {
        let text: Option<String> = connection
            .prepare_cached("select text from document where item_id = ?1")?
            .query_row([item], |row| row.get(0))
            .optional()?;
        let Some(text) = text else { return Ok(None) };
        let mut statement = connection.prepare_cached(
            "select s.start, s.stop, p.name, coalesce(p.side, 'unknown'), s.role
             from segment s left join party p on p.item_id = s.item_id and p.ord = s.speaker
             where s.item_id = ?1 order by s.ord",
        )?;
        let stretches = statement.query_map([item], |row| {
            Ok(Stretch {
                start: row.get(0)?,
                stop: row.get(1)?,
                speaker: row.get(2)?,
                side: row.get(3)?,
                role: row.get(4)?,
            })
        })?;
        Ok(Some(Self { text, stretches: stretches.collect::<rusqlite::Result<_>>()? }))
    }

    /// The stretches a range touches.
    pub fn touched(&self, start: usize, stop: usize) -> impl Iterator<Item = &Stretch> {
        self.stretches.iter().filter(move |one| one.start < stop && start < one.stop)
    }
}
