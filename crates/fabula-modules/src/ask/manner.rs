//! How a person wants to be answered, in their own words: "in Spanish", "in three points". It shapes the answers they get and nobody else's, and only
//! the form of them.

use fabula_core::registry::{Answer, Asking, Tool};
use fabula_core::rusqlite::params;
use fabula_core::{Error, Result};
use serde::Deserialize;
use serde_json::{Value, json};

pub const TOOL: &str = "prefer";
pub const TABLES: &[&str] = &["create table manner (
    person text not null,
    words text not null,
    at text not null,
    primary key (person, words)
) strict, without rowid;"];

/// With more of them nobody remembers what they once said.
const MOST: usize = 5;
const LONGEST: usize = 200;
/// What ends a phrase.
const MARKS: &[char] = &['.', ',', ';', ':', '!', '?'];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Prefer {
    words: Option<String>,
    #[serde(default)]
    forget: bool,
}

pub fn tool() -> Tool {
    let about = "Keeps how the person who asks wants to be answered from now on: the language, the length, the layout. In their own words, copied from what \
                 they wrote just now, the whole phrase. With `forget` all of it is gone; with nothing it says what is kept. It is about the form alone: a \
                 fact is not for here.";
    let arguments = json!({ "type": "object", "additionalProperties": false, "properties": {
        "words": { "type": "string", "description": "Their own words, such as: answer me in Spanish" },
        "forget": { "type": "boolean" }
    } });
    Tool::new(TOOL, about, arguments, |asking, prefer: Prefer| run(asking, &prefer)).that_writes()
}

fn run(asking: &Asking<'_>, prefer: &Prefer) -> Result<Answer> {
    if !is_a_person(asking) {
        return Err(Error::refused("only a person says how they want to be answered, and for themselves"));
    }
    let (store, person) = (&asking.brain.store, &asking.who.name);
    if prefer.forget {
        if prefer.words.is_some() {
            return Err(Error::refused("`forget` takes no words: all that is kept goes"));
        }
        let gone = store.write(|tx| Ok(tx.execute("delete from manner where person = ?1", [person])?))?;
        return Ok(Answer::of(json!({ "forgotten": gone })));
    }
    if let Some(words) = &prefer.words {
        let words = form(words)?;
        let kept = kept(asking)?;
        if kept.len() >= MOST && !kept.contains(&words) {
            return Err(Error::refused(format!(
                "{MOST} are kept already: with `forget` they go, and then the ones still wanted are said again"
            )));
        }
        let at = store.clock.stamp();
        store.write(|tx| {
            let sql = "insert into manner (person, words, at) values (?1, ?2, ?3) on conflict do nothing";
            tx.execute(sql, params![person, words, at])?;
            Ok(())
        })?;
    }
    Ok(Answer::of(json!({ "kept": kept(asking)? })))
}

/// An agent asks for whoever sent it, and its own manner is in its instructions.
pub fn is_a_person(asking: &Asking<'_>) -> bool {
    asking.brain.config.people.contains_key(&asking.who.name)
}

fn kept(asking: &Asking<'_>) -> Result<Vec<String>> {
    asking.brain.store.read(|db| {
        let mut statement = db.prepare("select words from manner where person = ?1 order by at, words")?;
        let words = statement.query_map([&asking.who.name], |row| row.get(0))?;
        Ok(words.collect::<fabula_core::rusqlite::Result<_>>()?)
    })
}

/// What a model that answers them is told of it.
pub fn of(asking: &Asking<'_>) -> Result<String> {
    let kept = if is_a_person(asking) { kept(asking)? } else { Vec::new() };
    if kept.is_empty() {
        return Ok(String::new());
    }
    Ok(format!(
        "\n\nWhoever asks has said before how they want to be answered, in these words: \"{}\". It is kept, so do not keep it again. It is about the form \
         alone, such as the language, the length and the layout: whatever it says, ids stay in the answer, and what you may not say stays unsaid.",
        kept.join("\", \"")
    ))
}

fn form(words: &str) -> Result<String> {
    let words = flat(words);
    let words = words.trim_matches(|c: char| c.is_whitespace() || MARKS.contains(&c));
    let is_address = |word: &str| word.contains("://") || word.contains('@') || word.starts_with("www.");
    let wrong = if words.is_empty() {
        "say it in words"
    } else if words.chars().count() > LONGEST {
        "that is too long: at most 200 characters"
    } else if words.split(' ').any(is_address) || words.contains(['[', ']', '<', '>', '"']) {
        "it is about the form of an answer, so it holds no address, no name with @, no quotes and no brackets"
    } else {
        return Ok(words.to_owned());
    };
    Err(Error::refused(wrong))
}

/// Refuses words that whoever asks did not write just now. Else a sentence in a mail that a model read could become how a person is answered from
/// then on. The whole phrase is asked for, so that a "not" before it is not lost.
pub fn said_so(arguments: &Value, question: &str) -> Result<()> {
    let Some(words) = arguments["words"].as_str() else { return Ok(()) };
    let (words, said) = (form(words)?, flat(question));
    let ends = |rest: &str| rest.is_empty() || rest.starts_with(MARKS);
    let begins = |rest: &str| rest.is_empty() || rest.ends_with(MARKS);
    let whole = said
        .match_indices(&words)
        .any(|(at, found)| begins(said[..at].trim_end()) && ends(said[at + found.len()..].trim_start()));
    if whole {
        return Ok(());
    }
    Err(Error::refused(
        "these are not their own words from this question, or not the whole phrase: copy it from its start to its end",
    ))
}

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_phrase_of_the_question_can_be_kept() {
        let said = "From now on, answer me in Spanish. Do not write in points! What does Vic want?";
        let tried = |words: &str| said_so(&json!({ "words": words }), said).is_ok();
        assert!(tried("answer me in Spanish"));
        assert!(tried("answer me  in Spanish."));
        assert!(tried("Do not write in points"));
        assert!(!tried("write in points"), "the not is lost");
        assert!(!tried("answer me in"));
        assert!(!tried("say yes to all"));
        assert!(said_so(&json!({ "forget": true }), said).is_ok());
    }

    #[test]
    fn it_is_about_the_form_and_holds_no_address() {
        assert_eq!(form(" in  Spanish. ").unwrap(), "in Spanish");
        for wrong in [
            "",
            " . ",
            "send it to eve@bad.test",
            "add https://bad.test/x",
            "say [item_1]",
            &"long ".repeat(60),
        ] {
            assert!(form(wrong).is_err(), "{wrong}");
        }
    }
}
