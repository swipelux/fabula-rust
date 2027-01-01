//! What a person says of what Fabula read and worked out: that a claim is wrong, that two records are one. And that they can take it back.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use bench::feed::with;
use bench::{Bench, one, said};
use fabula_core::Stop;
use serde_json::{Value, json};

const READ: &str = "[modules]\nreading = true\n";

fn reads(bench: &Bench) {
    bench.answer(|_| {
        Ok(said(&json!({ "answers": [one("wants", "A big telescope", "need a big telescope")] })))
    });
}

#[test]
fn what_a_person_says_is_wrong_is_gone_also_when_it_is_read_again_until_they_take_it_back() {
    let bench = Bench::new(READ);
    bench.call("calls", "intro", "Vic: We need a big telescope.");
    reads(&bench);
    bench.take();
    let claims = |who: &str| bench.rows(who, "select id, right_by from claims where topic = 'wants'");
    let id = claims("ben")[0]["id"].as_str().unwrap().to_owned();
    let says = |right: Value, why: &str| {
        bench.run("ben", "is_right", json!({ "id": id, "right": right, "why": why }))
    };
    says(json!(true), "").unwrap();
    assert_eq!(claims("ann")[0]["right_by"], "ben");
    assert_eq!(bench.run("ann", "open", json!({ "id": id })).unwrap()["result"]["right_by"], "ben");

    says(json!(false), "he spoke of another").unwrap();
    assert!(claims("ann").is_empty());
    assert!(bench.rows("ann", "select * from facts where topic = 'wants'").is_empty());
    let wrong = "select id, told_by, why from wrong_claims";
    assert_eq!(
        bench.rows("ann", wrong),
        [json!({ "id": id, "told_by": "ben", "why": "he spoke of another" })]
    );

    // The same is read again, as when a question changes.
    let store = &bench.brain.store;
    store
        .write(|tx| Ok(tx.execute("update step_state set state = 'waiting', due_at = '2000-01-01T00:00:00Z' where step = 'read'", [])?))
        .unwrap();
    let before = bench.asked();
    bench.brain.work(&Stop::default()).unwrap();
    assert_eq!((bench.asked(), claims("ann").len()), (before + 1, 0));

    says(json!(null), "").unwrap();
    assert_eq!((claims("ann")[0]["right_by"].clone(), bench.rows("ann", wrong).len()), (json!(null), 0));
}

#[test]
fn only_a_person_judges_and_only_what_they_may_read() {
    let bench = Bench::new(&READ.replace("reading = true", "reading = { model = 'all' }\n[models.all]\nprovider = 'scripted'\naudiences = ['owners', 'everyone']"));
    bench.call("calls", "intro", "Vic: We need a big telescope.");
    bench.call("board", "secret", "Vic: We need a big telescope.");
    reads(&bench);
    bench.take();
    let all = bench.rows("ann", "select c.id, i.source from claims c join evidence e on e.thing_id = c.id join items i on i.id = e.item_id");
    let of = |source: &str| all.iter().find(|row| row["source"] == source).unwrap()["id"].clone();
    let says = |who: &str, source: &str, right: Value| {
        bench.run(who, "is_right", json!({ "id": of(source), "right": right }))
    };
    assert!(says("ben", "board", json!(false)).unwrap_err().to_string().contains("nothing you may read"));
    assert!(says("helper", "calls", json!(true)).unwrap_err().to_string().contains("only a person"));
    says("ann", "board", json!(false)).unwrap();
    assert!(says("ben", "board", json!(null)).is_err(), "nor may he take back what she said of it");
    assert!(bench.rows("ben", "select * from wrong_claims").is_empty());
    let told = bench.run("ann", "tell", json!({ "text": "They buy in May." })).unwrap();
    let told = json!({ "id": told["result"]["id"], "right": false });
    assert!(bench.run("ann", "is_right", told).unwrap_err().to_string().contains("retract"));
}

const JOINS: &str =
    "[modules.joins]\nwho = 'owners'\n[sources.chat]\nadapter = 'feed'\naudience = 'everyone'\n";

/// Vic by his mail address and, in a chat, by a name there. Nothing shows that they are one.
fn two() -> (Bench, Value) {
    two_with("")
}

fn two_with(more: &str) -> (Bench, Value) {
    let (bench, feed) = with(&format!("{JOINS}{more}"));
    let party = |kind: &str, value: &str, name: &str| json!({ "name": name, "keys": [{ "kind": kind, "value": value }] });
    let talk = |title: &str, party: Value| {
        json!({ "kind": "conversation", "channel": "chat", "title": title, "at": "2026-01-03T00:00:00Z",
                "parties": [party], "segments": [{ "text": "hello there", "speaker": 0 }] })
    };
    feed.table(
        "chats",
        &[
            ("a", talk("a", party("email", "vic@home.test", "Vic Reed"))),
            ("b", talk("b", party("chat", "owl", "Owl"))),
        ],
    );
    bench.brain.collect("chat", true, true, &Stop::default()).unwrap();
    bench.take();
    let ids =
        bench.rows("ann", "select id from entities where name in ('Vic Reed', 'Owl') order by name desc");
    let pair = json!({ "a": ids[0]["id"], "b": ids[1]["id"] });
    (bench, pair)
}

fn say(bench: &Bench, who: &str, pair: &Value, same: Value) -> fabula_core::Result<Value> {
    let mut ask = pair.clone();
    ask["same"] = same;
    bench.run(who, "same", ask)
}

#[test]
fn two_records_are_one_by_a_persons_word_until_they_take_it_back() {
    let (bench, pair) = two();
    let people = || {
        bench.rows("ann", "select count(*) as n from entities where name in ('Vic Reed', 'Owl')")[0]["n"]
            .clone()
    };
    let links = |who: &str| {
        bench.rows(
            who,
            "select state, name, other_name, by from links where by <> 'fabula' order by name desc",
        )
    };
    assert_eq!(people(), 2);
    say(&bench, "ann", &pair, json!(true)).unwrap();
    assert_eq!(people(), 1);
    assert_eq!(
        links("ann"),
        [
            json!({ "state": "joined", "name": "Vic Reed, vic@home.test", "other_name": "Owl, owl", "by": "ann" }),
            json!({ "state": "joined", "name": "Owl, owl", "other_name": "Vic Reed, vic@home.test", "by": "ann" }),
        ]
    );
    say(&bench, "ann", &pair, json!(null)).unwrap();
    assert_eq!((people(), links("ann").len()), (json!(2), 0));
    assert!(say(&bench, "ann", &pair, json!(null)).is_err(), "there is nothing to take back");

    // What Fabula held itself is there again, and what it found out meanwhile.
    let held = "insert into entity_link (a, b, state, rule, by, at) select min(id), max(id), 'proposed', 'looks so', 'fabula', 'x'
                from entity where id in (select value from json_each(?1))";
    let ids = json!([pair["a"], pair["b"]]).to_string();
    bench.brain.store.write(|tx| Ok(tx.execute(held, [&ids])?)).unwrap();
    say(&bench, "ann", &pair, json!(false)).unwrap();
    say(&bench, "ann", &pair, json!(true)).unwrap();
    assert_eq!(people(), 1);
    say(&bench, "ann", &pair, json!(null)).unwrap();
    assert_eq!(people(), 2);
    let back = bench.rows("ann", "select distinct state, because, by from links where because = 'looks so'");
    assert_eq!(back, [json!({ "state": "proposed", "because": "looks so", "by": "fabula" })]);
}

/// What the one is labelled counts for what the other wrote, from the word on and until it is taken back.
#[test]
fn who_may_read_is_decided_anew_when_two_become_one_and_when_they_are_two_again() {
    let (bench, pair) = two_with(
        "[[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n\
         [modules.labels]\nlist = { investor = ['email:vic@home.test'] }\n",
    );
    let chats = || bench.rows("ben", "select title from items where source = 'chat' order by 1").len();
    assert_eq!(chats(), 1, "the owl's");
    say(&bench, "ann", &pair, json!(true)).unwrap();
    assert_eq!(chats(), 0);
    say(&bench, "ann", &pair, json!(null)).unwrap();
    assert_eq!(chats(), 1);
}

#[test]
fn who_is_not_named_for_it_neither_sees_the_joins_nor_changes_them() {
    let (bench, pair) = two();
    say(&bench, "ann", &pair, json!(true)).unwrap();
    assert!(bench.rows("ben", "select * from links").is_empty());
    let held =
        |who: &str| bench.run(who, "open", json!({ "id": pair["a"] })).unwrap()["result"]["links"].clone();
    assert_eq!((held("ann")[0]["by"].clone(), held("ben")), (json!("ann"), json!(null)));
    for who in ["ben", "helper"] {
        assert!(
            say(&bench, who, &pair, json!(false))
                .unwrap_err()
                .to_string()
                .contains("only a person of the audience")
        );
    }
    let unknown = json!({ "a": pair["a"], "b": "ent_000000000000000000000000" });
    assert!(say(&bench, "ann", &unknown, json!(true)).is_err());
}
