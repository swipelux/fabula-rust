//! A stage that a record shows only by the words of its title: the agreement, and not every paper that was signed.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;

use bench::Bench;
use serde_json::json;

const LADDER: &str = "
[[stages]]
id = 'signed'
title = 'Signed'
when = [{ source = 'calls', field = 'status', is = ['completed'], titled = ['MSA', 'Services agreement'], not_titled = ['nda', 'amendment'] }]
";

#[test]
fn a_paper_shows_the_stage_by_whole_words_of_its_title() {
    let bench = Bench::with_files("[modules]\nstages = true\n", &[("packs/base/pack.toml", LADDER)]);
    let papers = [
        ("one", "Please sign: Lake_MSA-v2 (1).pdf", "completed", true),
        ("two", "Master  Services\u{2003}Agreement", "completed", false),
        ("three", "SERVICES - agreement, final", "completed", true),
        ("four", "Lake MSA", "sent", false),
        ("five", "Amendment to the MSA", "completed", false),
        ("six", "Lake (NDA) and services agreement", "completed", false),
        ("seven", "Mandarin services agreement", "completed", true),
        ("eight", "Themsar", "completed", false),
    ];
    for (name, title, status, _) in papers {
        let party = json!({ "organisation": { "name": name, "keys": [{ "kind": "domain", "value": format!("{name}.test") }] } });
        let paper = json!({ "kind": "record", "channel": "paper", "title": title, "at": "2026-01-02T00:00:00Z", "fields": { "status": status }, "parties": [party] });
        fs::write(bench.folder.path().join(format!("calls/{name}.json")), paper.to_string()).unwrap();
    }
    bench.take();
    let signed = bench.rows("ben", "select e.name from stages s join entities e on e.id = s.entity_id");
    let mut signed: Vec<&str> = signed.iter().map(|row| row["name"].as_str().unwrap()).collect();
    signed.sort_unstable();
    let mut wanted: Vec<&str> = papers.iter().filter(|paper| paper.3).map(|paper| paper.0).collect();
    wanted.sort_unstable();
    assert_eq!(signed, wanted);
}
