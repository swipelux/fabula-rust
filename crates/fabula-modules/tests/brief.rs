//! What to know now, of all of us and of one: put together from what each module says, as each reader may know it.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;

use bench::Bench;
use serde_json::{Value, json};

const BEN: (&str, &str) = ("Ben Low", "ben@acme.test");
const VIC: (&str, &str) = ("Vic Reed", "vic@fund.test");
const KIM: (&str, &str) = ("Kim Pond", "kim@lake.test");

fn put(bench: &Bench, (folder, name): (&str, &str), mut item: Value, people: &[(&str, &str)]) {
    let party =
        |(name, email): &(&str, &str)| json!({ "name": name, "keys": [{ "kind": "email", "value": email }] });
    item["title"] = json!(name);
    item["parties"] = people.iter().map(party).collect();
    fs::write(bench.folder.path().join(folder).join(format!("{name}.json")), item.to_string()).unwrap();
}

fn call(bench: &Bench, at: (&str, &str), day: &str, people: &[(&str, &str)]) {
    let talk = json!({ "kind": "conversation", "channel": "call", "at": day, "segments": [{ "speaker": people.len() - 1, "text": "We want ten." }] });
    put(bench, at, talk, people);
}

fn meeting(bench: &Bench, at: (&str, &str), day: &str, people: &[(&str, &str)]) {
    put(bench, at, json!({ "kind": "event", "channel": "meeting", "at": day }), people);
}

fn brief(bench: &Bench, who: &str, ask: Value) -> Value {
    bench.run(who, "brief", ask).unwrap()["result"].clone()
}

/// A meeting before the next call, to which the one or the other said no.
fn turned_down(bench: &Bench, name: &str, by: usize) {
    let path = bench.folder.path().join(format!("calls/{name}.json"));
    meeting(bench, ("calls", name), "2026-01-05T09:45:00Z", &[BEN, VIC]);
    let mut item: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    item["parties"][by]["role"] = json!("declined");
    fs::write(path, item.to_string()).unwrap();
}

/// It is 9:00 on 5 January.
fn bench() -> Bench {
    let bench = Bench::new("[modules]\ntasks = true\n");
    call(&bench, ("calls", "Terms"), "2026-01-03T10:00:00Z", &[BEN, VIC]);
    call(&bench, ("board", "Sale"), "2026-01-04T10:00:00Z", &[BEN, VIC]);
    call(&bench, ("calls", "Before"), "2025-12-01T10:00:00Z", &[BEN, VIC]);
    call(&bench, ("calls", "Only Ann"), "2026-01-02T10:00:00Z", &[("Ann Hill", "ann@acme.test"), KIM]);
    meeting(&bench, ("calls", "Over"), "2026-01-05T07:00:00Z", &[BEN, KIM]);
    meeting(&bench, ("calls", "Among us"), "2026-01-05T09:30:00Z", &[BEN, ("Ann Hill", "ann@acme.test")]);
    meeting(&bench, ("calls", "Ten more"), "2026-01-05T10:00:00Z", &[BEN, VIC]);
    turned_down(&bench, "Not for Ben", 0);
    turned_down(&bench, "Not for Vic", 1);
    meeting(&bench, ("calls", "Later"), "2026-01-07T10:00:00Z", &[BEN, KIM]);
    bench.take();
    bench
}

#[test]
fn one_of_us_gets_their_next_call_and_what_to_know_before_it() {
    let bench = bench();
    let task = json!({ "do": "add", "title": "Send the paper", "owner": "ben", "due": "2026-01-04", "about": [bench.fund()] });
    bench.run("ann", "tasks", task).unwrap();
    bench.run("ann", "tell", json!({ "text": "They pay late.", "about": [bench.fund()] })).unwrap();

    let told = brief(&bench, "ben", json!({ "who": "me" }));
    let next = &told["next_call"];
    assert_eq!(
        (&told["who"]["name"], &next["title"], &next["in_minutes"]),
        (&json!("ben"), &json!("Ten more"), &json!(60))
    );
    assert_eq!(next["with"][0]["name"], "Vic Reed");
    let company = &next["companies"][0];
    assert_eq!(
        (&company["id"], &company["tasks"][0]["title"]),
        (&json!(bench.fund()), &json!("Send the paper"))
    );
    assert_eq!(company["their_last_words"][0]["text"], "We want ten.");
    assert_eq!(
        company["their_last_words"][0]["day"], "2026-01-03",
        "what the owners alone may read is not told"
    );
    assert_eq!(
        (&told["tasks"]["late"], &told["tasks"]["next"][0]["title"]),
        (&json!(1), &json!("Send the paper"))
    );
    let titles = |list: &Value| {
        list.as_array()
            .unwrap()
            .iter()
            .map(|one| one["title"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(titles(&told["meetings"]), ["Ten more", "Later"]);
    assert_eq!(titles(&told["talks"]["calls"]), ["Terms"], "of these days, and those they were in");
    assert!(told["told"].is_null(), "ben told nothing");

    // Before that call is over for half an hour it is still the next, and then there is none within a day.
    bench.clock.advance(jiff::SignedDuration::from_mins(89));
    assert_eq!(brief(&bench, "ben", json!({ "who": "ben" }))["next_call"]["in_minutes"], -29);
    bench.clock.advance(jiff::SignedDuration::from_mins(1));
    assert!(brief(&bench, "ben", json!({ "who": "ben" }))["next_call"].is_null());
}

#[test]
fn all_of_us_and_each_of_us_are_told_what_the_reader_may_know() {
    let bench = bench();
    bench
        .run("ann", "tell", json!({ "text": "We sell to nobody.", "kind": "decision", "audience": "owners" }))
        .unwrap();
    let calls = |who: &str, ask: Value| brief(&bench, who, ask)["talks"]["calls"].as_array().unwrap().len();
    assert_eq!((calls("ann", json!({})), calls("ben", json!({}))), (3, 2));
    assert_eq!(calls("ann", json!({ "days": 60 })), 4);
    assert_eq!(brief(&bench, "ann", json!({}))["told"][0]["value"], "We sell to nobody.");
    let theirs = brief(&bench, "ben", json!({}));
    assert!(theirs["told"].is_null() && theirs["tasks"].is_null() && theirs["next_call"].is_null());

    let each = brief(&bench, "ben", json!({ "who": "each", "sections": ["talks"] }))["each"].clone();
    let one = |who: &str| each[who]["talks"]["calls"][0]["title"].clone();
    assert_eq!((one("ann"), one("ben")), (json!("Only Ann"), json!("Terms")));
    assert!(each["ann"]["meetings"].is_null(), "only what was asked for");
}

#[test]
fn a_name_is_taken_as_people_say_it_and_never_guessed() {
    let bench = Bench::new("[people.benjamin]\nemail = 'bj@acme.test'\n[people.zoe]\n");
    call(&bench, ("calls", "Terms"), "2026-01-03T10:00:00Z", &[BEN, ("Zoe Pike", "bj@acme.test"), VIC]);
    bench.take();
    let who = |name: &str| {
        bench.run("ann", "brief", json!({ "who": name })).map(|told| told["result"]["who"]["name"].clone())
    };
    for (said, meant) in [
        ("ben", "ben"),
        ("BEN", "ben"),
        ("Low", "ben"),
        ("ben low", "ben"),
        ("me", "ann"),
        ("benj", "benjamin"),
    ] {
        assert_eq!(who(said).unwrap(), meant, "{said}");
    }
    assert!(who("be").unwrap_err().to_string().contains("ben or benjamin"));
    assert!(who("zoe").is_ok(), "the config's own name comes first");
    assert!(who("Vic").unwrap_err().to_string().contains("nobody of ours"));
    let wrong = bench.run("ann", "brief", json!({ "sections": ["gossip"] })).unwrap_err().to_string();
    assert!(wrong.contains("talks"), "{wrong}");
}

const SHOWS: &str = r#"
[[in_brief]]
id = "heard"
query = "select title from items where kind = 'conversation' and at >= ?1 order by at desc"
[[in_brief]]
id = "count"
one = true
query = "select count(*) as talks, json_group_array(title) as titles from items where at between ?1 and ?2 and kind = 'conversation'"
[[in_brief]]
id = "far"
needs = "nowhere"
query = "select * from nowhere"
[[in_brief]]
id = "wrong"
query = "select colour from items"
[[of_company]]
id = "spoke"
one = true
query = "select count(*) as times from entity_items where entity_id = ?1"
"#;

#[test]
fn a_pack_adds_to_the_brief_and_to_a_companys_card_what_each_reader_may_see() {
    let bench = Bench::with_files("", &[("packs/base/pack.toml", SHOWS)]);
    call(&bench, ("calls", "Terms"), "2026-01-03T10:00:00Z", &[BEN, VIC]);
    call(&bench, ("board", "Sale"), "2026-01-04T10:00:00Z", &[BEN, VIC]);
    call(&bench, ("calls", "Before"), "2025-12-01T10:00:00Z", &[BEN, VIC]);
    bench.take();
    let told = |who: &str| brief(&bench, who, json!({}));
    assert_eq!(told("ann")["heard"], json!([{ "title": "Sale" }, { "title": "Terms" }]));
    assert_eq!(
        (&told("ben")["heard"], &told("ben")["count"]),
        (&json!([{ "title": "Terms" }]), &json!({ "talks": 1, "titles": ["Terms"] }))
    );
    let ben = told("ben");
    assert!(
        ben["far"].is_null() && ben["wrong"]["wrong_in_the_pack"].as_str().unwrap().contains("colour"),
        "{ben}"
    );
    assert!(brief(&bench, "ben", json!({ "who": "ben" }))["heard"].is_null(), "whose it is, nobody says");
    let card =
        |who: &str| bench.run(who, "open", json!({ "id": bench.fund() })).unwrap()["result"]["spoke"].clone();
    assert_eq!((card("ann"), card("ben")), (json!({ "times": 3 }), json!({ "times": 2 })));
    let vic =
        bench.rows("ben", "select person_id as id from parties where side = 'them' limit 1")[0]["id"].clone();
    assert!(
        bench.run("ben", "open", json!({ "id": vic })).unwrap()["result"]["spoke"].is_null(),
        "a person is no company"
    );
}
