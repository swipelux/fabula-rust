//! Who waits for an answer, from threads of mail and from messages, as each reader may know it.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;

use bench::Bench;
use serde_json::{Value, json};

/// A day as many days before now, as the wait is told by the clock of the machine.
fn ago(days: i64) -> String {
    let day = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24 * days);
    day.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

const BEN: (&str, &str) = ("Ben Low", "ben@acme.test");
const VIC: (&str, &str) = ("Vic Reed", "vic@fund.test");

fn mail(
    bench: &Bench,
    (folder, name): (&str, &str),
    (thread, days): (&str, i64),
    (from, to): ((&str, &str), (&str, &str)),
    text: &str,
) {
    let party = |(name, email): (&str, &str), role: &str| json!({ "name": name, "role": role, "keys": [{ "kind": "email", "value": email }] });
    let mail = json!({ "kind": "conversation", "channel": "mail", "title": name, "at": ago(days), "fields": { "thread": thread },
                       "parties": [party(from, "author"), party(to, "to")], "segments": [{ "speaker": 0, "text": text }] });
    fs::write(bench.folder.path().join(folder).join(format!("{name}.json")), mail.to_string()).unwrap();
}

fn waiting(bench: &Bench, who: &str, ask: Value) -> Vec<Value> {
    bench.run(who, "waiting", ask).unwrap()["result"].as_array().unwrap().clone()
}

fn titles(rows: &[Value]) -> Vec<&str> {
    rows.iter().map(|row| row["title"].as_str().unwrap()).collect()
}

#[test]
fn a_thread_waits_for_us_from_their_first_mail_with_no_answer() {
    let bench = Bench::new("");
    mail(&bench, ("calls", "offer"), ("t1", 9), (BEN, VIC), "Here is our offer.");
    mail(&bench, ("calls", "question"), ("t1", 7), (VIC, BEN), "What does it cost?");
    mail(&bench, ("calls", "again"), ("t1", 5), (VIC, BEN), "Thanks");
    bench.take();
    let rows = waiting(&bench, "ben", json!({}));
    assert_eq!(
        (titles(&rows), &rows[0]["days"], &rows[0]["ours"]),
        (vec!["again"], &json!(7), &json!(["Ben Low"]))
    );
    assert_eq!(rows[0]["last_words"], "Thanks");
    assert_eq!(waiting(&bench, "ben", json!({ "whose": "low" })).len(), 1);
    assert!(waiting(&bench, "ben", json!({ "whose": "ann" })).is_empty());
    assert_eq!(
        bench.run("ben", "open", json!({ "id": bench.fund() })).unwrap()["result"]["waits"][0]["waits_for"],
        "us"
    );
    // Ben answers, and now they are awaited.
    mail(&bench, ("calls", "answer"), ("t1", 2), (BEN, VIC), "Ten a month.");
    bench.take();
    assert!(waiting(&bench, "ben", json!({})).is_empty());
    let theirs = waiting(&bench, "ben", json!({ "for": "them" }));
    assert_eq!((titles(&theirs), &theirs[0]["days"]), (vec!["answer"], &json!(2)));
}

#[test]
fn thanks_old_talks_and_letters_nobody_answered_do_not_wait() {
    let bench = Bench::new("");
    mail(&bench, ("calls", "thanks"), ("t1", 3), (VIC, BEN), "Ok, thank you!");
    mail(&bench, ("calls", "old"), ("t2", 200), (("Kim", "kim@lake.test"), BEN), "Are you there?");
    mail(
        &bench,
        ("calls", "cold"),
        ("t3", 3),
        (BEN, ("Lea", "lea@pond.test")),
        "May I show you a telescope?",
    );
    bench.take();
    for whom in ["us", "them"] {
        assert!(waiting(&bench, "ben", json!({ "for": whom })).is_empty(), "{whom}");
    }
}

/// They asked by mail, and Ben told them in a call. A call of before counts for nothing.
#[test]
fn an_answer_in_another_way_is_an_answer() {
    let bench = Bench::new("");
    mail(&bench, ("calls", "offer"), ("t1", 30), (BEN, VIC), "Here is our offer.");
    mail(&bench, ("calls", "question"), ("t1", 7), (VIC, BEN), "What does it cost?");
    let call = |bench: &Bench, days: i64| {
        let day = &ago(days)[..10];
        let talk = format!(
            "---\ntitle: call\ndate: {day}\nparticipants: Ben Low <ben@acme.test>, Vic Reed <vic@fund.test>\n---\nBen: Ten a month.\nVic: Good."
        );
        fs::write(bench.folder.path().join(format!("calls/call-{days}.md")), talk).unwrap();
        bench.take();
    };
    call(&bench, 20);
    assert_eq!(waiting(&bench, "ben", json!({})).len(), 1);
    call(&bench, 1);
    assert!(waiting(&bench, "ben", json!({})).is_empty());
}

/// Ann answered where Ben may not look. For him it waits, and nothing tells him that there is more.
#[test]
fn who_may_not_see_the_answer_is_told_that_it_waits() {
    let bench = Bench::new("");
    mail(&bench, ("calls", "offer"), ("t1", 30), (BEN, VIC), "Here is our offer.");
    mail(&bench, ("calls", "question"), ("t1", 7), (VIC, BEN), "What does it cost?");
    mail(&bench, ("board", "answer"), ("t1", 5), (("Ann", "ann@acme.test"), VIC), "For you ten a month.");
    bench.take();
    assert_eq!((waiting(&bench, "ben", json!({})).len(), waiting(&bench, "helper", json!({})).len()), (1, 1));
    assert!(waiting(&bench, "ann", json!({})).is_empty());
    assert_eq!(
        titles(&waiting(&bench, "ann", json!({ "for": "them" }))),
        ["answer"],
        "one thread in two mailboxes"
    );
}

#[test]
fn in_messages_the_last_word_counts_and_the_channels_are_yours_to_name() {
    let bench = Bench::new("[modules]\nwaiting = { channels = ['linkedin'], closing = ['gracias'] }\n");
    let talk = |name: &str, said: &[(usize, i64, &str)]| {
        let said: Vec<Value> = said
            .iter()
            .map(|(who, days, text)| json!({ "speaker": who, "at": ago(*days), "text": text }))
            .collect();
        let talk = json!({ "kind": "conversation", "channel": "linkedin", "title": name, "at": ago(1),
                           "parties": [{ "name": "Ben Low", "keys": [{ "kind": "email", "value": "ben@acme.test" }], "role": "sender" },
                                       { "name": name, "keys": [{ "kind": "email", "value": format!("{name}@{name}.test") }] }],
                           "segments": said });
        fs::write(bench.folder.path().join(format!("calls/{name}.json")), talk.to_string()).unwrap();
    };
    talk("asks", &[(0, 9, "Hello."), (1, 6, "Tell me more"), (1, 4, "Please")]);
    talk("closed", &[(0, 9, "Here it is."), (1, 6, "Gracias")]);
    talk("ours", &[(0, 9, "Hello."), (1, 6, "Tell me more"), (0, 3, "Here it is.")]);
    mail(&bench, ("calls", "mail"), ("t1", 7), (VIC, BEN), "What does it cost?");
    bench.take();
    let rows = waiting(&bench, "ben", json!({}));
    assert_eq!((titles(&rows), &rows[0]["days"]), (vec!["asks"], &json!(6)));
    assert_eq!(titles(&waiting(&bench, "ben", json!({ "for": "them" }))), ["ours"]);
}

/// Lea writes to us for the first time, and nobody of ours ever wrote to her. It may be a customer, and it may be someone who sells.
#[test]
fn a_first_letter_stands_apart_and_is_not_lost() {
    let bench = Bench::new("");
    mail(&bench, ("calls", "new"), ("t1", 4), (("Lea", "lea@pond.test"), BEN), "Can we buy a telescope?");
    mail(&bench, ("calls", "offer"), ("t2", 9), (BEN, VIC), "Here is our offer.");
    mail(&bench, ("calls", "other"), ("t3", 5), (VIC, BEN), "Something else: do you repair?");
    bench.take();
    assert_eq!(
        titles(&waiting(&bench, "ben", json!({}))),
        ["other"],
        "with Vic we have spoken before, in another thread"
    );
    assert_eq!(titles(&waiting(&bench, "ben", json!({ "first": true }))), ["new"]);
    let told = bench.run("ben", "waiting", json!({})).unwrap();
    assert!(told["notes"][0].as_str().unwrap().starts_with("1 more wrote to us"), "{told}");
}

/// A profile that names no company, as many do.
#[test]
fn someone_of_whom_nothing_is_known_waits_too() {
    let bench = Bench::new("");
    let said = [(0, 9, "Hello."), (1, 6, "Tell me more")];
    let said: Vec<Value> = said
        .iter()
        .map(|(who, days, text)| json!({ "speaker": who, "at": ago(*days), "text": text }))
        .collect();
    let talk = json!({ "kind": "conversation", "channel": "linkedin", "title": "Max", "at": ago(6),
                       "parties": [{ "name": "Ben Low", "keys": [{ "kind": "email", "value": "ben@acme.test" }], "role": "sender" },
                                   { "name": "Max", "keys": [{ "kind": "linkedin", "value": "in/max" }] }], "segments": said });
    fs::write(bench.folder.path().join("calls/max.json"), talk.to_string()).unwrap();
    bench.take();
    let rows = waiting(&bench, "ben", json!({}));
    assert_eq!((titles(&rows), &rows[0]["person"]), (vec!["Max"], &json!("Max")));
}
