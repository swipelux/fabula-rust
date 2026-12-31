//! What a search puts first: each talk once, by what was said in it and not by what was copied, and nothing cut off before it is asked for.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fmt::Write as _;
use std::fs;

use bench::Bench;
use serde_json::{Value, json};

/// A mail of a thread: what is new in it, and what it copies from the one before.
fn mail(bench: &Bench, name: &str, thread: &str, day: u8, new: &str, copied: &str) {
    let party =
        |name: &str, email: &str| json!({ "name": name, "keys": [{ "kind": "email", "value": email }] });
    let mail = json!({ "kind": "conversation", "channel": "mail", "title": name, "at": format!("2026-01-{day:02}T10:00:00Z"),
        "fields": { "thread": thread }, "parties": [party("Vic Reed", "vic@fund.test"), party("Ben Low", "ben@acme.test")],
        "segments": [{ "speaker": 0, "text": new }, { "role": "quoted", "text": copied }] });
    fs::write(bench.folder.path().join(format!("calls/{name}.json")), mail.to_string()).unwrap();
}

fn found(bench: &Bench, ask: Value) -> Vec<(String, u64)> {
    let rows = bench.run("ben", "search", ask).unwrap()["result"].as_array().unwrap().clone();
    rows.iter()
        .map(|row| (row["title"].as_str().unwrap().to_owned(), row["more_in_it"].as_u64().unwrap()))
        .collect()
}

#[test]
fn a_thread_takes_one_place_with_what_was_said_and_not_with_what_was_copied() {
    let bench = Bench::new("");
    let offer = "We take ten basis points for handling a telescope.";
    mail(&bench, "Offer", "t1", 1, offer, "");
    mail(&bench, "Answer", "t1", 2, "Fine.", offer);
    mail(&bench, "Once more", "t1", 3, "Done, thank you.", offer);
    mail(&bench, "Another", "t2", 1, "Handling a telescope is extra, by the hour and with two people.", "");
    // Only a copy is held, as when somebody passes a mail on.
    mail(&bench, "Passed on", "t3", 1, "See below.", "Telescope handling costs nothing at Lake.");
    bench.take();
    assert_eq!(
        found(&bench, json!({ "words": "handling telescope" })),
        [("Offer".to_owned(), 2), ("Another".to_owned(), 0), ("Passed on".to_owned(), 0)]
    );
}

/// A long talk with so many passages, each with these words in it.
fn long(bench: &Bench, name: &str, passages: usize, words: &str) {
    let mut talk = String::new();
    for at in 0..passages {
        writeln!(talk, "Vic Reed: {words} {}", format!("w{at} ").repeat(850 / format!("w{at} ").len()))
            .unwrap();
    }
    bench.call("calls", name, &talk);
}

#[test]
fn a_word_that_stands_everywhere_is_not_asked_for() {
    let bench = Bench::new("");
    long(&bench, "Long", 260, "our");
    bench.call("calls", "Close", "Vic Reed: Telescope handling, telescope handling.");
    let filler = "and so on for quite a while about the weather and the food ".repeat(5);
    bench.call(
        "calls",
        "Far",
        &format!("Vic Reed: In our house {filler} a telescope {filler} needs handling."),
    );
    bench.take();
    let first = |words: &str| found(&bench, json!({ "words": words })).first().cloned().unwrap().0;
    assert_eq!(first("our telescope handling"), "Close");
    assert!(!found(&bench, json!({ "words": "our" })).is_empty(), "when there is no other word it counts");
}

#[test]
fn what_is_asked_for_is_not_cut_off_by_what_is_not() {
    let bench = Bench::new("");
    long(&bench, "Telescope", 3_400, "telescope telescope");
    mail(&bench, "Quiet", "t1", 1, &format!("{} telescope", "Many other words stand here. ".repeat(12)), "");
    bench.take();
    assert_eq!(found(&bench, json!({ "words": "telescope", "channel": "mail" })), [("Quiet".to_owned(), 0)]);
    let company = json!({ "words": "telescope", "entity": bench.fund(), "until": "2026-01-01" });
    assert_eq!(found(&bench, company), [("Quiet".to_owned(), 0)]);
}
