//! Measures search and reading against questions whose answers are known.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use fabula_core::{Brain, Who};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::ask::who;

/// Hits that are looked at. What is further down nobody reads.
const DEEP: usize = 10;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Questions {
    #[serde(default)]
    search: Vec<Search>,
    #[serde(default)]
    reading: Vec<Reading>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    /// Sorts the result.
    #[serde(default)]
    kind: String,
    words: String,
    /// Who asks; else `--as`.
    r#as: Option<String>,
    /// The items, by the end of their id at the source, any of which is right.
    #[serde(default)]
    finds: Vec<String>,
    /// Items that may not be among what is found: this reader may not see them.
    #[serde(default)]
    never: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reading {
    item: String,
    /// A question of a pack.
    question: String,
    /// One answer must hold one of these, in any case.
    #[serde(default)]
    says: Vec<String>,
    /// Nothing of the kind was said: any answer is a mistake.
    #[serde(default)]
    none: bool,
}

/// How a group of questions went.
#[derive(Default)]
struct Score {
    asked: usize,
    first: usize,
    among: usize,
    /// One for a first place, a half for a second, and so on.
    height: f64,
}

pub fn run(brain: &Brain, file: &Path, name: Option<&str>, ask: bool) -> Result<bool> {
    let text = std::fs::read_to_string(file).with_context(|| format!("{} cannot be read", file.display()))?;
    let questions: Questions = toml::from_str(&text).with_context(|| file.display().to_string())?;
    if questions.search.is_empty() && questions.reading.is_empty() {
        bail!("{} has no [[search]] and no [[reading]]", file.display());
    }
    let asker = who(brain, name)?;
    let mut well = search(brain, &asker, &questions.search, Through::Search)?;
    if ask {
        well &= search(brain, &asker, &questions.search, Through::Ask)?;
    }
    reading(brain, &asker, &questions.reading)?;
    Ok(well)
}

/// Puts each question to a tool and says where the right text stood.
fn search(brain: &Brain, asker: &Who, questions: &[Search], through: Through) -> Result<bool> {
    let mut scores: BTreeMap<&str, Score> = BTreeMap::new();
    let (mut leaked, mut missed) = (Vec::new(), Vec::new());
    for question in questions {
        let named = question.r#as.as_deref().map(|name| Who::named(&brain.config, name)).transpose()?;
        let found = through.items(brain, named.as_ref().unwrap_or(asker), &question.words)?;
        let place = |wanted: &[String]| {
            found.iter().position(|item| wanted.iter().any(|one| item.ends_with(one.as_str())))
        };
        if !question.never.is_empty() {
            leaked.extend(place(&question.never).map(|_| question.words.as_str()));
            continue;
        }
        let score = scores.entry(&question.kind).or_default();
        score.asked += 1;
        match place(&question.finds) {
            Some(place) => {
                score.first += usize::from(place == 0);
                score.among += 1;
                score.height += 1.0 / (place + 1) as f64;
            }
            None => missed.push(question.words.as_str()),
        }
    }
    if !scores.is_empty() {
        println!("{:<17} asked  first  found  height", through.name());
    }
    for (kind, score) in &scores {
        let kind = if kind.is_empty() { "all" } else { kind };
        let height = score.height / score.asked as f64;
        println!("  {kind:<15} {:>5}  {:>5}  {:>5}  {height:.2}", score.asked, score.first, score.among);
    }
    missed.iter().for_each(|words| println!("  not found: {words}"));
    leaked.iter().for_each(|words| println!("  LEAK, this reader may not see what was found: {words}"));
    Ok(leaked.is_empty())
}

/// Which tool looks it up.
#[derive(Clone, Copy)]
enum Through {
    Search,
    /// A model that uses the tools. Each question costs some calls.
    Ask,
}

impl Through {
    const fn name(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Ask => "ask",
        }
    }

    /// The items it gives, by their ids at the source, the first one first, and each once.
    fn items(self, brain: &Brain, asker: &Who, words: &str) -> Result<Vec<String>> {
        let found = match self {
            Self::Search => brain.call(asker, "search", json!({ "words": words, "limit": DEEP }))?.result,
            Self::Ask => brain.call(asker, "ask", json!({ "question": words }))?.result["sources"].take(),
        };
        let mut items: Vec<String> = Vec::new();
        let sql = "select i.external_id from item i where i.id = ?1
                   or i.id in (select v.item_id from evidence v where v.thing_id = ?1)";
        for hit in found.as_array().into_iter().flatten() {
            let id = hit["item_id"].as_str().or_else(|| hit["id"].as_str()).unwrap_or_default();
            let external = brain.store.read(|db| {
                let mut statement = db.prepare_cached(sql)?;
                let rows = statement.query_map([id], |row| row.get(0))?;
                Ok(rows.collect::<fabula_core::rusqlite::Result<Vec<String>>>()?)
            })?;
            for one in external {
                if !items.contains(&one) {
                    items.push(one);
                }
            }
        }
        Ok(items)
    }
}

fn reading(brain: &Brain, asker: &Who, questions: &[Reading]) -> Result<()> {
    if questions.is_empty() {
        return Ok(());
    }
    if !brain.registry.views.iter().any(|view| view.name == "readings") {
        println!("reading           off: turn on the module `reading` to measure it");
        return Ok(());
    }
    let (mut found, mut wanted, mut silent, mut quiet) = (0, 0, 0, 0);
    let mut wrong = Vec::new();
    for question in questions {
        let passed_over = question.none && is_passed_over(brain, question)?;
        let read = if passed_over { Some(Vec::new()) } else { answers(brain, asker, question)? };
        let Some(answers) = read else {
            wrong.push(format!("not read yet: {} {}", question.item, question.question));
            continue;
        };
        let said = answers.join(" | ");
        if question.none {
            quiet += 1;
            silent += usize::from(answers.is_empty());
            if !answers.is_empty() {
                wrong.push(format!("made up: {} {}: {said}", question.item, question.question));
            }
            continue;
        }
        wanted += 1;
        let right = question.says.iter().any(|word| said.to_lowercase().contains(&word.to_lowercase()));
        found += usize::from(right);
        if !right {
            wrong.push(format!("missed: {} {}: {said}", question.item, question.question));
        }
    }
    println!(
        "reading           {found} of {wanted} found, silent {silent} of {quiet} times when nothing was said"
    );
    let count = "select state, count(*) as answers from readings group by 1 order by 1";
    for row in brain.reader(asker)?.query(count, &[], 10)?.rows {
        println!("  {:<15} {:>5}", row["state"].as_str().unwrap_or_default(), row["answers"]);
    }
    wrong.iter().for_each(|line| println!("  {line}"));
    Ok(())
}

/// Whether the reading does not even look at this text, such as a talk among colleagues.
fn is_passed_over(brain: &Brain, question: &Reading) -> Result<bool> {
    let sql = "select exists (select 1 from step_state s join item i on i.id = s.item_id
               where s.step = 'read' and s.state = 'skipped' and i.external_id like '%' || ?1)";
    Ok(brain.store.read(|db| Ok(db.query_row(sql, [&question.item], |row| row.get(0))?))?)
}

/// The answers to a question about an item. None when it was not read.
fn answers(brain: &Brain, asker: &Who, question: &Reading) -> Result<Option<Vec<String>>> {
    let reader = brain.reader(asker)?;
    let item = "select r.item_id from readings r join items i on i.id = r.item_id
                where i.external_id like '%' || ?1 and r.question = ?2";
    let Some(row) = reader.query(item, &[&question.item, &question.question], 1)?.rows.pop() else {
        return Ok(None);
    };
    let claims = "select distinct c.value from claims c join evidence v on v.thing_id = c.id
                  where v.item_id = ?1 and c.topic = ?2 and c.kind = 'said'";
    let id = row["item_id"].as_str().unwrap_or_default();
    let rows = reader.query(claims, &[&id, &question.question], 50)?.rows;
    let plain = |row: &serde_json::Map<String, Value>| {
        let value: Value = serde_json::from_str(row["value"].as_str()?).ok()?;
        Some(value.as_str().map_or_else(|| value.to_string(), ToOwned::to_owned))
    };
    Ok(Some(rows.iter().filter_map(plain).collect()))
}
