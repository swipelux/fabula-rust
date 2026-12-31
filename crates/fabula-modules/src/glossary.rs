//! What words mean here, and where what they mean can be read: the company's own terms from its packs, the topics of claims, the stages,
//! the measures and the views. What was asked for in vain is counted, so that whoever keeps the packs learns what is missing.

use std::sync::Arc;

use fabula_core::reader::describe;
use fabula_core::registry::{Answer, Asking, Tool};
use fabula_core::rusqlite::params;
use fabula_core::{Error, Manifest, Module, Registry, Result, Setup, View, audience};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::pack::Pack;

const TABLES: &[&str] = &["create table gap (
    day text not null,
    -- `term`, `view` or `column`.
    kind text not null,
    word text not null,
    times integer not null,
    audience_id integer not null references audience (id),
    primary key (day, kind, word, audience_id)
) strict, without rowid;"];

/// Of what fits.
const MOST: usize = 8;
/// A longer one is no term but a sentence, which may tell of somebody.
const LONGEST: usize = 40;

/// ```toml
/// [modules]
/// glossary = { gaps = "owners" }
/// ```
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// Who sees what was asked for in vain. Without it nothing is counted.
    gaps: Option<String>,
}

pub struct Glossary;

impl Module for Glossary {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "glossary",
            about: "What words mean here and where to read it, from your packs' terms; the tool terms",
            needs: &["lookup"],
            default_on: true,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let settings: Settings = setup.settings()?;
        registry.tables("glossary", TABLES);
        registry.view(View::new(
            "gaps",
            "What was asked for in vain: a `term` nobody explained, a `view` or a `column` that a query named and there is not. For whoever \
             keeps the packs.",
            "select g.day, g.kind, g.word, g.times from main.gap g where {mine g.audience_id}",
        ));
        if let Some(audience) = settings.gaps {
            if !setup.config.audiences().contains_key(&audience) {
                let what = format!("nobody is in the audience `{audience}`");
                return Err(Error::config("modules.glossary.gaps", what));
            }
            registry.on_miss(move |asking, kind, word| keep(asking, &audience, kind, word));
        }
        let entries: Arc<[Entry]> = entries(&Pack::load(&setup.config.root, &setup.config.packs)?).into();
        registry.tool(Tool::new(
            "terms",
            "What a word means here, such as a measure or a word of the trade, and where to read it: the view, the topic, the query. Ask it \
             before you write SQL. Without words it lists all terms.",
            json!({ "type": "object", "additionalProperties": false, "properties": {
                "words": { "type": "string", "description": "A term, or some words of it" }
            } }),
            move |asking, ask| terms(asking, &entries, ask),
        ));
        Ok(())
    }
}

/// Something that has a name here.
#[derive(Clone, Debug)]
struct Entry {
    /// What people call it.
    names: Vec<String>,
    /// What else it says of itself.
    says: String,
    told: Value,
}

impl Entry {
    fn new(names: impl IntoIterator<Item = String>, says: &str, told: Value) -> Self {
        Self { names: names.into_iter().map(|name| plain(&name)).collect(), says: plain(says), told }
    }

    /// How near it is to what was asked, 0 the nearest. None when it has not all of the words.
    fn far(&self, asked: &str) -> Option<usize> {
        let words: Vec<&str> = asked.split(' ').collect();
        let has = |text: &str, word: &str| text.split(' ').any(|one| one.starts_with(word));
        if self.names.iter().any(|name| name == asked) {
            return Some(0);
        }
        if self.names.iter().any(|name| format!(" {name} ").contains(&format!(" {asked} "))) {
            return Some(1);
        }
        if self.names.iter().any(|name| words.iter().all(|word| has(name, word))) {
            return Some(2);
        }
        words
            .iter()
            .all(|word| has(&self.says, word) || self.names.iter().any(|name| has(name, word)))
            .then_some(3)
    }
}

/// Words in small letters with one space between them: `next_step`, `Next step` and `next-step` are one.
fn plain(text: &str) -> String {
    let text = text.to_lowercase();
    text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ")
}

fn entries(pack: &Pack) -> Vec<Entry> {
    let terms = pack.terms.iter().map(|one| {
        let names = [one.id.clone(), one.name.clone()].into_iter().chain(one.also.iter().cloned());
        let mut told = json!({ "term": one.name, "means": one.means });
        for (key, value) in
            [("also", json!(one.also)), ("views", json!(one.views)), ("query", json!(one.query))]
        {
            if !value.is_null() && value != json!([]) {
                told[key] = value;
            }
        }
        Entry::new(names, &one.means, told)
    });
    let topics = pack.questions.iter().map(|one| {
        let told = json!({ "topic": one.id, "answers": one.ask, "guide": one.guide, "read": format!("claims where topic = '{}'", one.id) });
        Entry::new([one.id.clone()], &format!("{} {}", one.ask, one.guide), told)
    });
    let stages = pack.stages.iter().map(|one| {
        let told = json!({ "stage": one.id, "title": one.title, "read": "stages, stage_steps" });
        Entry::new([one.id.clone(), one.title.clone()], "", told)
    });
    let measures = pack.measures.iter().map(|one| {
        let told = json!({ "measure": one.id, "means": one.about, "read": format!("snapshots where measure = '{}'", one.id) });
        Entry::new([one.id.clone()], &one.about, told)
    });
    terms.chain(topics).chain(stages).chain(measures).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    #[serde(default)]
    words: String,
}

fn terms(asking: &Asking<'_>, entries: &[Entry], ask: Ask) -> Result<Answer> {
    let asked = plain(&ask.words);
    if asked.is_empty() {
        let all: Vec<&Value> = entries.iter().filter_map(|one| one.told.get("term")).collect();
        let answer = Answer::of(json!(all));
        return Ok(if all.is_empty() {
            answer.note("no pack in use has `terms`; ask for a word to look among topics and views")
        } else {
            answer
        });
    }
    let views = describe(asking.reader, &asking.brain.registry.views)?;
    let views: Vec<Entry> = views
        .into_iter()
        .map(|(name, (about, columns))| {
            let told = json!({ "view": name, "about": about, "columns": columns.join(", ") });
            Entry::new([name], &format!("{about} {}", columns.join(" ")), told)
        })
        .collect();
    let mut found: Vec<(usize, usize, &Value)> = entries
        .iter()
        .chain(&views)
        .enumerate()
        .filter_map(|(at, one)| Some((one.far(&asked)?, at, &one.told)))
        .collect();
    found.sort_by_key(|(far, at, _)| (*far, *at));
    if found.is_empty() {
        // An address or a number may be somebody's.
        if ask.words.chars().all(|c| c.is_alphabetic() || " -_'".contains(c)) {
            asking.missed("term", &asked)?;
        }
        return Ok(Answer::of(json!([])).note(
            "nothing here is called so; `about` lists the views and topics, `search` looks inside texts",
        ));
    }
    let more = found.len() > MOST;
    let answer = Answer::of(found.into_iter().take(MOST).map(|(.., told)| told.clone()).collect());
    Ok(if more { answer.note(format!("only the nearest {MOST}")) } else { answer })
}

/// Counts it, if it is a word and not a sentence, a name with an address or a number that may be somebody's.
fn keep(asking: &Asking<'_>, audience: &str, kind: &str, word: &str) -> Result<()> {
    let word = word.trim().to_lowercase();
    let a_word = |c: char| c.is_alphabetic() || c == '_' || c == ' ';
    if word.is_empty() || word.chars().count() > LONGEST || !word.chars().all(a_word) {
        return Ok(());
    }
    let store = &asking.brain.store;
    let day = store.clock.stamp()[..10].to_owned();
    store.write(|tx| {
        tx.execute(
            "insert into gap (day, kind, word, times, audience_id) values (?1, ?2, ?3, 1, ?4)
             on conflict do update set times = times + 1",
            params![day, kind, word, audience::named(tx, audience)?],
        )?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_term_is_found_by_any_of_its_names_and_the_nearest_first() {
        let entry =
            |names: &[&str], says: &str| Entry::new(names.iter().map(ToString::to_string), says, Value::Null);
        let rate = entry(&["take_rate", "Take rate", "our margin"], "What we keep of each payment.");
        for (asked, far) in [
            ("take rate", Some(0)),
            ("margin", Some(1)),
            ("rate tak", Some(2)),
            ("rate payment", Some(3)),
            ("rate of churn", None),
            ("ake", None),
        ] {
            assert_eq!(rate.far(asked), far, "{asked}");
        }
        assert_eq!(plain("  Next-step_No. 1 "), "next step no 1");
    }
}
