//! An adapter that is a program of its own keeps the same contract, and one that misbehaves harms nothing.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use fabula_core::process::ProcessAdapter;
use fabula_core::protocol::{Adapter, AdapterError, ErrorClass};
use fabula_testkit::conformance;
use serde_json::{Value, json};

fn example() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/adapter-python")
}

fn start(command: &[&str], config: Value) -> Result<ProcessAdapter, AdapterError> {
    let command: Vec<String> = command.iter().map(|word| (*word).to_owned()).collect();
    ProcessAdapter::start(&command, &example(), config, BTreeMap::from([("token".into(), "s3cret".into())]))
}

/// A program that answers `ready`, then runs these lines of Python for each further message.
fn program(body: &str) -> Result<ProcessAdapter, AdapterError> {
    let code = format!(
        "import sys, json, os, time\nfor n, line in enumerate(sys.stdin):\n    if n == 0:\n        print('{{\"type\": \"ready\"}}', flush=True)\n        continue\n    {body}"
    );
    start(&["python3", "-c", &code], json!({}))
}

#[test]
fn the_example_keeps_the_contract() {
    let config = json!({ "file": "records.jsonl" });
    let found =
        conformance::problems(&mut || Box::new(start(&["python3", "adapter.py"], config.clone()).unwrap()));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_example_says_what_it_is_before_it_has_a_config() {
    let info = ProcessAdapter::info(&["python3".into(), "adapter.py".into()], &example()).unwrap();
    assert_eq!((info.kind.as_str(), info.document_version), ("lines", 1));
}

#[test]
fn a_broken_program_keeps_nothing_else_from_working() {
    let folder = tempfile::tempdir().unwrap();
    let config = "[company]\nname = 'A'\n[people.ann]\n[sources.bad]\nadapter = 'process'\naudience = 'everyone'\n\
                  config = { command = ['python3', '-c', 'import sys; sys.exit(3)'] }\n";
    let config = fabula_core::Config::parse(config, folder.path()).unwrap();
    let brain = fabula_core::Brain::open(config, &[], fabula_core::Clock::default()).unwrap();
    assert!(brain.collect("bad", false, false, &fabula_core::Stop::default()).is_err());
    let who = fabula_core::Who::named(&brain.config, "ann").unwrap();
    assert!(brain.reader(&who).unwrap().query("select * from items", &[], 1).unwrap().rows.is_empty());
    assert!(!brain.check_source("bad")[0].ok);
}

#[test]
fn a_program_that_will_not_parse_without_its_secret_is_told_of() {
    let folder = tempfile::tempdir().unwrap();
    let program = r#"
import json, sys
for line in sys.stdin:
    ask = json.loads(line)
    kind = ask["type"]
    if kind == "info":
        told = {"type": "info", "kind": "x", "title": "x", "summary": "x", "document_version": 1, "config_schema": {}, "secrets": []}
    elif kind == "start":
        told = {"type": "ready"} if "token" in ask["secrets"] else {"type": "error", "class": "permanent", "message": "no token"}
    elif kind == "streams":
        told = {"type": "streams", "streams": [{"name": "all", "changes": False}]}
    elif kind == "read":
        print(json.dumps({"type": "item", "id": "1", "json": {"a": 1}, "readers": "as_configured"}))
        told = {"type": "done", "everything": True}
    print(json.dumps(told), flush=True)
"#;
    std::fs::write(folder.path().join("greedy.py"), program).unwrap();
    std::fs::write(folder.path().join("token"), "s3cret").unwrap();
    let config = "[company]\nname = 'A'\n[people.ann]\n[sources.calls]\nadapter = 'process'\naudience = 'everyone'\n\
                  config = { command = ['python3', 'greedy.py'] }\nsecrets = { token = 'file:token' }\n";
    let config = fabula_core::Config::parse(config, folder.path()).unwrap();
    let brain = fabula_core::Brain::open(config, &[], fabula_core::Clock::default()).unwrap();
    let stop = fabula_core::Stop::default();
    assert_eq!(brain.collect("calls", false, false, &stop).unwrap()[0].new, 1);
    brain.work(&stop).unwrap();
    let troubles = fabula_core::status::Status::of(&brain).unwrap().troubles;
    assert!(
        troubles.iter().any(|one| one.about == "parse calls" && one.what.contains("1 items")),
        "{troubles:?}"
    );
    assert!(brain.starts_to_parse("calls").is_err());
}

#[test]
fn a_print_on_standard_output_is_told_apart_from_an_answer() {
    let error = program("print('loading...', flush=True)").unwrap().check().unwrap_err();
    assert_eq!(error.class, ErrorClass::Permanent);
    assert!(
        error.message.contains("must log to standard error") && !error.message.contains("loading"),
        "{error}"
    );
}

#[test]
fn a_program_that_ends_or_hangs_is_an_error_not_a_wait_for_ever() {
    assert_eq!(program("sys.exit(1)").unwrap().check().unwrap_err().class, ErrorClass::Transient);
    let mut silent = program("time.sleep(60)").unwrap().with_silence(Duration::from_millis(300));
    assert!(silent.check().unwrap_err().message.contains("said nothing"));
}

#[test]
fn a_program_gets_its_own_secrets_and_none_of_our_environment() {
    // Cargo sets this for the test itself; the program must not see it.
    assert!(std::env::var("CARGO_MANIFEST_DIR").is_ok());
    let tell = "print(json.dumps({'type': 'checks', 'checks': [{'what': k, 'ok': True} for k in os.environ]}), flush=True)";
    let seen = program(tell).unwrap().check().unwrap();
    assert!(seen.iter().all(|check| !check.what.starts_with("CARGO")), "{seen:?}");
}

#[test]
fn a_program_that_is_not_there_is_a_mistake_of_the_config() {
    let error = start(&["no-such-program"], json!({})).err().unwrap();
    assert_eq!(error.class, ErrorClass::Config);
}
