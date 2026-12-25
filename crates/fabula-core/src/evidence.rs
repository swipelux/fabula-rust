//! What a derived thing rests on, and the check that a quote is really there.

use regex::Regex;
use rusqlite::{Connection, Transaction, params};

use crate::document::Text;
use crate::{Error, Result};

/// Where a quote stands in an item, with the words that stand there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quote {
    pub start: usize,
    pub stop: usize,
    /// The item's own words, never the model's.
    pub words: String,
    /// `us`, `them` or `unknown`.
    pub side: String,
}

/// Why a quote does not count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoQuote {
    TooShort,
    NotThere,
    /// It stands only in a quoted message, a system line or a bot's words.
    NotSaidHere,
}

impl NoQuote {
    pub const fn why(self) -> &'static str {
        match self {
            Self::TooShort => "the quote is too short to prove anything",
            Self::NotThere => "the quote does not stand in the source",
            Self::NotSaidHere => "the quote is only in copied or automatic text",
        }
    }
}

/// Finds a quote. White space may differ, and the case of the first letter; nothing else may.
///
/// Words both sides said prove nothing about who said them, so their side is `unknown`.
pub fn locate(text: &Text, quote: &str) -> Result<Quote, NoQuote> {
    let places = places(&text.text, quote)?;
    let mut said =
        places.iter().filter_map(|(start, stop)| side(text, *start, *stop).map(|side| (*start, *stop, side)));
    let (start, stop, first) = said.next().ok_or(NoQuote::NotSaidHere)?;
    let side = if said.all(|(.., other)| other == first) { first } else { "unknown".to_owned() };
    Ok(Quote { start, stop, words: text.text[start..stop].to_owned(), side })
}

fn places(text: &str, quote: &str) -> Result<Vec<(usize, usize)>, NoQuote> {
    let words: Vec<&str> = quote.split_whitespace().collect();
    if words.iter().map(|word| word.chars().filter(|c| c.is_alphanumeric()).count()).sum::<usize>() < 3 {
        return Err(NoQuote::TooShort);
    }
    let found = |pattern: &str| -> Vec<(usize, usize)> {
        let pattern = Regex::new(pattern).ok();
        pattern.map(|p| p.find_iter(text).map(|hit| (hit.start(), hit.end())).collect()).unwrap_or_default()
    };
    let body: Vec<String> = words.iter().map(|word| regex::escape(word)).collect();
    let exact = found(&body.join(r"\s+"));
    if !exact.is_empty() {
        return Ok(exact);
    }
    // A model starts a sentence with a capital the speaker did not use. Only that, only at the start of a word.
    let joined = body.join(r"\s+");
    let loose = joined.chars().next().filter(|first| first.is_alphabetic()).map(|first| {
        let rest = &joined[first.len_utf8()..];
        found(&format!(r"\b[{}{}]{rest}", first.to_lowercase(), first.to_uppercase()))
    });
    match loose {
        Some(hits) if hits.len() == 1 => Ok(hits),
        _ => Err(NoQuote::NotThere),
    }
}

/// Whose words a range holds. None when any of it was not said here.
fn side(text: &Text, start: usize, stop: usize) -> Option<String> {
    let mut side: Option<&str> = None;
    for one in text.touched(start, stop) {
        if one.role != "body" || one.side == "bot" {
            return None;
        }
        side = match side {
            None => Some(&one.side),
            Some(held) if held == one.side => Some(held),
            Some(_) => Some("unknown"),
        };
    }
    side.map(ToOwned::to_owned)
}

/// One thing a derived thing rests on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evidence {
    pub item: String,
    pub rev: i64,
    /// None when the whole item is the evidence: a record, an event.
    pub quote: Option<Quote>,
}

/// Replaces what `thing` rests on. Evidence is never empty: a thing with none would show to nobody.
pub fn rest_on(tx: &Transaction<'_>, thing: &str, evidence: &[Evidence]) -> Result<()> {
    write(tx, thing, evidence, false)
}

/// The same for what a model wrote. Its words may tell of more than it quotes, so they go with anything that is taken out.
pub fn rest_model_words_on(tx: &Transaction<'_>, thing: &str, evidence: &[Evidence]) -> Result<()> {
    write(tx, thing, evidence, true)
}

fn write(tx: &Transaction<'_>, thing: &str, evidence: &[Evidence], by_model: bool) -> Result<()> {
    if evidence.is_empty() {
        return Err(Error::broken(format!("{thing} was written with no evidence")));
    }
    tx.execute("delete from evidence where thing_id = ?1", [thing])?;
    let mut insert = tx.prepare_cached(
        "insert into evidence (thing_id, ord, item_id, rev, start, stop, quote, by_model)
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for (ord, one) in evidence.iter().enumerate() {
        let quote = one.quote.as_ref();
        insert.execute(params![
            thing,
            ord,
            one.item,
            one.rev,
            quote.map(|quote| quote.start),
            quote.map(|quote| quote.stop),
            quote.map(|quote| &quote.words),
            by_model,
        ])?;
    }
    Ok(())
}

/// Says which companies and people a thing is about: it goes from sight with any of them.
pub fn is_about(tx: &Transaction<'_>, thing: &str, entities: &[String]) -> Result<()> {
    let mut insert =
        tx.prepare_cached("insert into about (thing_id, entity_id) values (?1, ?2) on conflict do nothing")?;
    for entity in entities {
        insert.execute([thing, entity])?;
    }
    Ok(())
}

/// The companies and people among these ids, and those that the others are about.
pub fn entities_of(connection: &Connection, ids: &[String]) -> Result<Vec<String>> {
    let mut statement = connection.prepare_cached(
        "with given (id) as (select value from json_each(?1))
         select e.id from given join entity e on e.id = given.id
         union select a.entity_id from given join about a on a.thing_id = given.id",
    )?;
    let rows = statement.query_map([serde_json::to_string(ids)?], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The evidence of other things, for what is made from them.
pub fn of(connection: &Connection, things: &[String]) -> Result<Vec<Evidence>> {
    let mut statement = connection.prepare_cached(
        "select distinct item_id, rev, start, stop, quote from evidence
         where thing_id in (select value from json_each(?1)) order by item_id, start",
    )?;
    let rows = statement.query_map([serde_json::to_string(things)?], |row| {
        let quote: Option<String> = row.get(4)?;
        let quote = match quote {
            Some(words) => {
                Some(Quote { start: row.get(2)?, stop: row.get(3)?, words, side: "unknown".into() })
            }
            None => None,
        };
        Ok(Evidence { item: row.get(0)?, rev: row.get(1)?, quote })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// After an item's text changed: moves each quote to where its words stand now, or marks it as no longer holding. When something was
/// taken out of the text, nothing a model wrote from it holds until it is written again; what a person said of it does.
pub(crate) fn look_again(tx: &Transaction<'_>, item: &str, rev: i64, text: &str, lost: bool) -> Result<()> {
    let mut statement = tx.prepare_cached(
        "select thing_id, ord, quote from evidence where item_id = ?1 and quote is not null",
    )?;
    let held = statement
        .query_map([item], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<Vec<(String, i64, String)>>>()?;
    // What a model wrote and once held no more stays so until it is written again.
    let mut update = tx.prepare_cached(
        "update evidence set holds = case by_model when 1 then min(holds, ?3) else ?3 end, rev = ?4, start = coalesce(?5, start), stop = coalesce(?6, stop)
         where thing_id = ?1 and ord = ?2",
    )?;
    for (thing, ord, quote) in held {
        let place = text.find(&quote).map(|start| (start, start + quote.len()));
        update.execute(params![
            thing,
            ord,
            place.is_some(),
            rev,
            place.map(|place| place.0),
            place.map(|place| place.1)
        ])?;
    }
    if lost { drop_what_a_model_wrote(tx, item) } else { Ok(()) }
}

/// Nothing a model wrote from an item holds until it is written again.
pub(crate) fn drop_what_a_model_wrote(tx: &Transaction<'_>, item: &str) -> Result<()> {
    tx.prepare_cached("update evidence set holds = 0 where item_id = ?1 and by_model = 1")?
        .execute([item])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Stretch;

    fn talk(lines: &[(&str, &str, &str)]) -> Text {
        let mut text = Text::default();
        for (side, role, words) in lines {
            if !text.text.is_empty() {
                text.text.push_str("\n\n");
            }
            let start = text.text.len();
            text.text.push_str(words);
            text.stretches.push(Stretch {
                start,
                stop: text.text.len(),
                speaker: None,
                side: (*side).into(),
                role: (*role).into(),
            });
        }
        text
    }

    #[test]
    fn a_quote_is_found_across_white_space_and_keeps_the_sources_own_words() {
        let text = talk(&[("them", "body", "we need  invoices\nin euros")]);
        let quote = locate(&text, "We need invoices in euros").unwrap();
        assert_eq!(quote.words, "we need  invoices\nin euros");
        assert_eq!(quote.side, "them");
    }

    #[test]
    fn a_paraphrase_is_not_a_quote() {
        let text = talk(&[("them", "body", "we need invoices in euros")]);
        for made_up in
            ["we want invoices in euros", "we need invoices in Euros", "we need invoices in euros now"]
        {
            assert_eq!(locate(&text, made_up), Err(NoQuote::NotThere), "{made_up}");
        }
    }

    #[test]
    fn copied_and_automatic_words_are_no_evidence() {
        let text = talk(&[("them", "quoted", "the price is fine"), ("bot", "body", "ticket was closed")]);
        assert_eq!(locate(&text, "the price is fine"), Err(NoQuote::NotSaidHere));
        assert_eq!(locate(&text, "ticket was closed"), Err(NoQuote::NotSaidHere));
    }

    #[test]
    fn words_both_sides_said_are_nobodys() {
        let text = talk(&[("us", "body", "that works for us"), ("them", "body", "yes, that works for us")]);
        assert_eq!(locate(&text, "that works for us").unwrap().side, "unknown");
        assert_eq!(locate(&text, "yes, that works").unwrap().side, "them");
    }

    #[test]
    fn a_word_or_two_letters_prove_nothing() {
        let text = talk(&[("them", "body", "ok, no")]);
        assert_eq!(locate(&text, "no"), Err(NoQuote::TooShort));
    }
}
