//! The next step with a company: a task about it with an owner and a day, that is done by itself when what it waits for comes.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;

use bench::Bench;
use fabula_core::Stop;
use serde_json::{Value, json};

const LADDER: &str = "
[[stages]]
id = 'signed'
title = 'Signed'
when = [{ channels = ['paper'] }]
";

fn bench() -> Bench {
    let bench =
        Bench::with_files("[modules]\nstages = true\ntasks = true\n", &[("packs/base/pack.toml", LADDER)]);
    // A first word of them, so that the company is known.
    paper(&bench, "calls", "Intent", 2);
    bench
}

/// A paper that Vic at Fund signed on a day of January.
fn paper(bench: &Bench, folder: &str, name: &str, day: u8) {
    let paper = json!({ "kind": "conversation", "channel": "paper", "title": name, "at": format!("2026-01-{day:02}T12:00:00Z"),
        "parties": [{ "name": "Vic Reed", "keys": [{ "kind": "email", "value": "vic@fund.test" }] }],
        "segments": [{ "speaker": 0, "text": "Signed." }] });
    fs::write(bench.folder.path().join(folder).join(format!("{name}.json")), paper.to_string()).unwrap();
    bench.take();
}

fn add(bench: &Bench, who: &str, more: &Value) -> Result<String, String> {
    let mut task = json!({ "do": "add", "title": "Get it signed", "about": [bench.fund()] });
    task.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    let added = bench.run(who, "tasks", task).map_err(|error| error.to_string())?;
    Ok(added["result"]["id"].as_str().unwrap().to_owned())
}

fn settle(bench: &Bench) -> String {
    let job = bench.brain.registry.jobs.iter().find(|job| job.name() == "tasks").unwrap();
    bench.brain.run_job(&**job, &Stop::default()).unwrap()
}

fn state(bench: &Bench, who: &str, task: &str) -> Value {
    let rows = bench.rows(who, &format!("select state from tasks where id = '{task}'"));
    rows.first().map_or(Value::Null, |row| row["state"].clone())
}

#[test]
fn a_next_step_is_done_by_itself_when_what_it_waits_for_comes_after_it() {
    let bench = bench();
    let step =
        add(&bench, "ann", &json!({ "owner": "ben", "due": "2026-01-09", "until": "signed" })).unwrap();
    let list = |ask: Value| bench.run("ben", "tasks", ask).unwrap()["result"].as_array().unwrap().clone();
    let theirs = list(json!({ "do": "list", "owner": "ben", "about": [bench.fund()] }));
    let told = |row: &Value| json!([row["id"], row["owner"], row["due"], row["until"], row["about"]]);
    assert_eq!(
        theirs.iter().map(told).collect::<Vec<_>>(),
        [json!([step, "ben", "2026-01-09", "signed", [bench.fund()]])]
    );
    assert!(list(json!({ "do": "list", "owner": "ann" })).is_empty());
    let shown = bench.run("ben", "open", json!({ "id": bench.fund() })).unwrap()["result"]["tasks"].clone();
    assert_eq!((&shown[0]["id"], &shown[0]["owner"]), (&json!(step), &json!("ben")));

    // The paper of before the step is not the one it waits for, though it shows the stage.
    assert_eq!(settle(&bench), "0 done by themselves");
    paper(&bench, "calls", "Contract", 7);
    assert_eq!(settle(&bench), "1 done by themselves");
    let open = bench.run("ben", "open", json!({ "id": step })).unwrap()["result"].clone();
    assert_eq!((&open["state"], &open["events"][1]["who"]), (&json!("done"), &json!("fabula")));
    assert!(open["events"][1]["note"].as_str().unwrap().starts_with("Signed on 2026-01-07: item_"));
    assert!(bench.run("ben", "open", json!({ "id": bench.fund() })).unwrap()["result"]["tasks"].is_null());

    // Opened again, it waits for nothing until someone says for what, and then only for what comes after.
    bench
        .run("ben", "tasks", json!({ "do": "reopen", "id": step, "note": "They signed the wrong one." }))
        .unwrap();
    assert_eq!(
        (settle(&bench).as_str(), state(&bench, "ben", &step)),
        ("0 done by themselves", json!("open"))
    );
    bench.clock.advance(jiff::SignedDuration::from_hours(72));
    bench.run("ben", "tasks", json!({ "do": "change", "id": step, "until": "signed", "due": "" })).unwrap();
    assert_eq!(settle(&bench), "0 done by themselves");
    assert_eq!(
        bench.rows("ben", "select due, until from tasks"),
        [json!({ "due": null, "until": "signed" })]
    );
    paper(&bench, "calls", "The right one", 9);
    assert_eq!(settle(&bench), "1 done by themselves");
}

#[test]
fn a_step_is_not_done_by_what_some_who_see_it_may_not_read() {
    let bench = bench();
    let step = |who: &str, audience: &str| {
        add(&bench, who, &json!({ "until": "signed", "audience": audience })).unwrap()
    };
    let (open, theirs) = (step("ann", "everyone"), step("ann", "owners"));
    paper(&bench, "board", "Secret deal", 7);
    assert_eq!(settle(&bench), "1 done by themselves");
    assert_eq!((state(&bench, "ann", &open), state(&bench, "ann", &theirs)), (json!("open"), json!("done")));
    assert_eq!(state(&bench, "ben", &open), json!("open"));
    // And what is done goes from sight with the paper that shows it.
    paper(&bench, "calls", "Contract", 8);
    settle(&bench);
    assert_eq!(state(&bench, "ben", &open), json!("done"));
    fs::remove_file(bench.folder.path().join("calls/Contract.json")).unwrap();
    bench.brain.collect("calls", true, true, &Stop::default()).unwrap();
    bench.brain.work(&Stop::default()).unwrap();
    assert_eq!(state(&bench, "ben", &open), Value::Null);
}

#[test]
fn a_step_that_nobody_would_do_or_that_waits_in_vain_is_refused() {
    let bench = bench();
    let refused = |more: Value| add(&bench, "ann", &more).unwrap_err();
    assert!(refused(json!({ "due": "Friday" })).contains("is a day"));
    assert!(refused(json!({ "owner": "ben", "audience": "owners" })).contains("would not see it"));
    assert!(refused(json!({ "owner": "zoe" })).contains("nobody is called"));
    assert!(refused(json!({ "until": "paid" })).contains("there are signed"));
    let nobody = json!({ "do": "add", "title": "Get it signed", "until": "signed" });
    assert!(bench.run("ann", "tasks", nobody).unwrap_err().to_string().contains("name the company"));

    let step = add(&bench, "ann", &json!({ "audience": "owners" })).unwrap();
    let change = |more: Value| {
        let mut ask = json!({ "do": "change", "id": step });
        ask.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        bench.run("ann", "tasks", ask)
    };
    assert!(change(json!({ "owner": "ben" })).is_err(), "ben would not see it");
    assert!(change(json!({})).is_err());
    change(json!({ "owner": "ann", "goal": "First sales", "note": "I take it." })).unwrap();
    let row = "select t.owner, t.goal, e.what, e.note from tasks t join task_events e on e.task_id = t.id where e.ord = 1";
    assert_eq!(
        bench.rows("ann", row),
        [
            json!({ "owner": "ann", "goal": "First sales", "what": "changed", "note": "owner: ann, goal: First sales. I take it." })
        ]
    );
    assert!(bench.run("ann", "tasks", json!({ "do": "reopen", "id": step })).is_err(), "it is not over");
}
