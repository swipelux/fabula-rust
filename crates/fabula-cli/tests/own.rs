//! The example of a module of one's own does what it says, and shows nobody what they may not see.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

#[path = "../examples/own.rs"]
#[allow(dead_code, reason = "its `main` is for the example")]
mod own;

use std::fs;

use fabula_core::{Brain, Clock, Config, Module, Stop, Who};
use serde_json::{Value, json};

const CONFIG: &str = "
[company]
name = 'Acme'
about = 'We sell telescopes.'
domains = ['acme.test']
[people.ann]
email = 'ann@acme.test'
audiences = ['owners']
[people.ben]
email = 'ben@acme.test'
[sources.calls]
adapter = 'folder'
audience = 'everyone'
config = { path = 'calls', channel = 'call' }
[sources.board]
adapter = 'folder'
audience = 'owners'
config = { path = 'board', channel = 'call' }
[modules]
";

fn brain(folder: &std::path::Path, modules: &[Box<dyn Module>], more: &str) -> Result<Brain, String> {
    let config = Config::parse(&format!("{CONFIG}{more}"), folder).map_err(|error| error.to_string())?;
    let clock = Clock::fixed("2026-03-01T09:00:00Z".parse().unwrap());
    Brain::open(config, modules, clock).map_err(|error| error.to_string())
}

fn call(folder: &std::path::Path, place: &str, day: &str, who: &str) {
    fs::create_dir_all(folder.join(place)).unwrap();
    let text = format!(
        "---\ndate: {day}\nparticipants: Ben Low <ben@acme.test>, Vic Reed <vic@{who}>\n---\nVic Reed: Hello."
    );
    fs::write(folder.join(place).join(format!("{who}.md")), text).unwrap();
}

fn quiet(brain: &Brain, who: &str, ask: Value) -> Vec<String> {
    let answer = brain.call(&Who::named(&brain.config, who).unwrap(), "quiet", ask).unwrap();
    answer.result.as_array().unwrap().iter().map(|one| one["name"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn a_module_of_ones_own_answers_with_the_rights_of_whoever_asks() {
    let folder = tempfile::tempdir().unwrap();
    call(folder.path(), "calls", "2026-01-05", "fund.test");
    call(folder.path(), "calls", "2026-02-27", "bank.test");
    call(folder.path(), "board", "2026-01-02", "secret.test");
    let brain = brain(folder.path(), &own::modules(), "quiet = { days = 14 }").unwrap();
    for source in ["calls", "board"] {
        brain.collect(source, false, false, &Stop::default()).unwrap();
    }
    brain.work(&Stop::default()).unwrap();
    assert_eq!(quiet(&brain, "ann", json!({})), ["fund.test", "secret.test"]);
    assert_eq!(quiet(&brain, "ben", json!({})), ["fund.test"]);
    assert_eq!(quiet(&brain, "ben", json!({ "days": 1 })), ["bank.test", "fund.test"]);
}

#[test]
fn what_is_wrong_with_a_module_is_told_at_the_start() {
    let folder = tempfile::tempdir().unwrap();
    let wrong = |modules: &[Box<dyn Module>], more: &str| brain(folder.path(), modules, more).err().unwrap();
    assert!(wrong(&own::modules(), "quiet = { weeks = 2 }").contains("weeks"));
    assert!(wrong(&fabula_modules::all(), "quiet = true").contains("no such module"));
    let twice: Vec<_> = own::modules().into_iter().chain(own::modules()).collect();
    assert!(wrong(&twice, "").contains("two modules are called `providers`"));
}
