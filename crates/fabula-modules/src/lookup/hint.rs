//! What a query that names something wrong is told: what there is instead. One that writes SQL then gets it right the next time.

use std::collections::{BTreeMap, BTreeSet};

use fabula_core::reader::describe;
use fabula_core::registry::Asking;
use fabula_core::{Error, Result};

/// Views told of when the one that was named is not there.
const NEAR: usize = 5;

type Views = BTreeMap<String, (String, Vec<String>)>;

/// The same mistake, with what there is instead, when it is a view or a column that is not there.
pub fn helped(asking: &Asking<'_>, sql: &str, error: Error) -> Result<Error> {
    let said = error.to_string();
    let views = describe(asking.reader, &asking.brain.registry.views)?;
    let words = words(sql);
    let named: BTreeSet<&str> =
        words.iter().map(String::as_str).filter(|word| views.contains_key(*word)).collect();
    if let Some((_, rest)) = said.split_once("no such column: ") {
        let column = rest.split_whitespace().next().unwrap_or_default();
        let column = column.rsplit('.').next().unwrap_or_default();
        asking.missed("column", column)?;
        let has = named
            .iter()
            .map(|name| format!("`{name}` has {}", views[*name].1.join(", ")))
            .collect::<Vec<_>>();
        return Ok(Error::refused(format!("no column `{column}`. {}", has.join(". "))));
    }
    // A table that is there and one that is not get the same answer: it tells of nothing but the views whose names are near.
    if !said.contains("only the views") && !said.contains("syntax error") {
        return Ok(error);
    }
    let Some(view) = unknown(&words, &views) else { return Ok(error) };
    asking.missed("view", &view)?;
    let near = near(&view, &views);
    let near = if near.is_empty() { String::new() } else { format!(" such as {}", near.join(", ")) };
    Ok(Error::refused(format!(
        "only the views `about` lists can be read, with one SELECT{near}. `terms` finds one by a word"
    )))
}

/// The words of a query in small letters, without what stands in quotes.
fn words(sql: &str) -> Vec<String> {
    let outside = sql.split('\'').step_by(2).collect::<Vec<_>>().join(" ").to_lowercase();
    outside
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|word| !word.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

/// What stands where a view should and is none: after `from` or `join`, and not named by the query itself.
fn unknown(words: &[String], views: &Views) -> Option<String> {
    let own: BTreeSet<&String> = words.windows(2).filter(|two| two[1] == "as").map(|two| &two[0]).collect();
    let places = words.windows(2).filter(|two| ["from", "join"].contains(&&*two[0])).map(|two| &two[1]);
    places
        .filter(|word| !views.contains_key(*word) && !own.contains(word))
        .find(|word| !["select", "json_each", "json_tree"].contains(&word.as_str()))
        .cloned()
}

/// Views whose name has a part of it, or whose name is a part of it.
fn near<'a>(view: &str, views: &'a Views) -> Vec<&'a str> {
    let stem = |word: &str| word.trim_end_matches('s').to_owned();
    let parts: Vec<String> = view.split('_').filter(|part| part.len() > 2).map(stem).collect();
    let fits = |name: &&String| name.split('_').any(|one| parts.contains(&stem(one)));
    views.keys().filter(fits).map(String::as_str).take(NEAR).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_wrong_is_found_among_the_words() {
        let views: Views =
            ["items", "stage_steps", "stages"].map(|name| (name.to_owned(), Default::default())).into();
        let unknown = |sql: &str| super::unknown(&words(sql), &views);
        assert_eq!(unknown("select * from company_state s"), Some("company_state".into()));
        assert_eq!(
            unknown("with x as (select 1 from items) select * from x join deal on 1"),
            Some("deal".into())
        );
        assert_eq!(unknown("select 'from nowhere' from items, json_each('[]')"), None);
        assert_eq!(near("stage", &views), ["stage_steps", "stages"]);
        assert!(near("deal", &views).is_empty());
    }
}
