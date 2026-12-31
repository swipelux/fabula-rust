//! What a word means here, and what a query that names something wrong is told.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use bench::Bench;
use serde_json::{Value, json};

const PACK: &str = "
[[terms]]
id = 'take_rate'
name = 'Take rate'
also = ['our margin']
means = 'What we keep of each payment.'
views = ['items']
query = 'select 1'
[[questions]]
id = 'budget'
ask = 'What budget do they name?'
[[measures]]
id = 'talks_held'
about = 'Talks of the week.'
query = 'select 1 as value'
";

fn terms(bench: &Bench, words: &str) -> Vec<Value> {
    bench.run("ben", "terms", json!({ "words": words })).unwrap()["result"].as_array().unwrap().clone()
}

#[test]
fn a_word_leads_to_the_term_the_topic_the_measure_and_the_view() {
    let bench = Bench::with_files("", &[("packs/base/pack.toml", PACK)]);
    let rate = json!({ "term": "Take rate", "means": "What we keep of each payment.", "also": ["our margin"], "views": ["items"], "query": "select 1" });
    assert_eq!(terms(&bench, "margin"), std::slice::from_ref(&rate));
    assert_eq!(terms(&bench, "Take-Rate")[0], rate);
    assert_eq!(terms(&bench, "budget")[0]["read"], "claims where topic = 'budget'");
    assert_eq!(terms(&bench, "talks week")[0]["measure"], "talks_held");
    assert_eq!(terms(&bench, "entity names")[0]["view"], "entity_names");
    assert_eq!(terms(&bench, ""), [json!("Take rate")]);
    assert!(terms(&bench, "warp drive").is_empty());
}

#[test]
fn a_query_that_names_something_wrong_is_told_what_there_is() {
    let bench = Bench::new("");
    let said = |sql: &str| bench.run("ben", "query", json!({ "sql": sql })).unwrap_err().to_string();
    let column = said("select i.colour from items i");
    assert!(column.contains("no column `colour`. `items` has id, source"), "{column}");
    let view = said("select * from entity_state");
    assert!(view.contains("only the views") && view.contains("such as entity_ids"), "{view}");
    // A table is there, and what is not is told in the same words.
    assert_eq!(said("select * from access_key"), said("select * from some_thing"));
}

#[test]
fn what_was_asked_in_vain_is_counted_for_those_who_keep_the_packs() {
    let bench = Bench::new("[modules]\nglossary = { gaps = 'owners' }\n");
    for words in
        ["Warp drive", "warp-drive", "vic@fund.test", "Vic told me on Friday that they would pay us 40"]
    {
        terms(&bench, words);
    }
    for sql in ["select colour from items", "select * from deals"] {
        bench.run("ben", "query", json!({ "sql": sql })).unwrap_err();
    }
    let gaps = "select kind, word, times from gaps order by kind, word";
    assert_eq!(
        bench.rows("ann", gaps),
        [
            json!({ "kind": "column", "word": "colour", "times": 1 }),
            json!({ "kind": "term", "word": "warp drive", "times": 2 }),
            json!({ "kind": "view", "word": "deals", "times": 1 }),
        ]
    );
    assert!(bench.rows("ben", gaps).is_empty());
    let quiet = Bench::new("");
    terms(&quiet, "warp drive");
    assert!(quiet.rows("ann", gaps).is_empty(), "nothing is counted unless the config says for whom");
}
