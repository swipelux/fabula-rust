//! A CRM's record names the channel of its company, by its id or by the address of its page.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use bench::Bench;
use fabula_core::Stop;
use fabula_testkit::{FakeApi, Told};
use serde_json::json;

fn seen(channel: &'static str, rooms: &str) -> Vec<serde_json::Value> {
    let api = FakeApi::start(move |_| {
        Told::json(&json!([{ "id": 1, "name": "Lake", "site": "lake.test", "channel": channel }]))
    });
    let recipe = format!(
        "base = '{}'\n[[streams]]\nname = 'companies'\npath = '/companies'\n[streams.document]\nkind = 'record'\nchannel = 'crm'\n\
         title = '{{name}}'\n[[streams.document.parties]]\nname = 'owner'\n[[streams.document.parties]]\norganisation = 'name'\ndomain = 'site'\n",
        api.url
    );
    let config = format!(
        "[sources.crm]\nadapter = 'http'\naudience = 'everyone'\nconfig = {{ recipe = 'ours.toml'{rooms} }}\n"
    );
    let bench = Bench::with_files(&config, &[("ours.toml", &recipe)]);
    let talk = "---\ntitle: Standup\ndate: 2026-01-02\nparticipants: Ben Low <ben@acme.test>\n---\nBen Low: They want ten.";
    std::fs::write(bench.folder.path().join("calls/Standup.md"), talk).unwrap();
    bench.take();
    bench.brain.collect("crm", false, false, &Stop::default()).unwrap();
    bench.brain.work(&Stop::default()).unwrap();
    let sql = "select i.title from items i join entity_items s on s.item_id = i.id
               join entities e on e.id = s.entity_id where i.source = 'calls' and e.kind = 'organisation' and e.name = 'Lake'";
    bench.rows("ben", sql)
}

#[test]
fn a_record_gives_its_company_a_channel_by_its_id_or_its_address() {
    let stream = Bench::new("");
    stream.call("calls", "Any", "Vic Reed: Hello.");
    stream.take();
    let stream =
        stream.rows("ben", "select stream from items limit 1")[0]["stream"].as_str().unwrap().to_owned();
    assert_eq!(stream, "files", "what the test below names");
    let rooms = ", rooms = { companies = { calls = 'channel' } }";
    let found = [json!({ "title": "Standup" })];
    assert_eq!(seen("files", rooms), found);
    assert_eq!(seen("https://acme.chat.test/archives/files/?thread=1", rooms), found);
    assert!(seen("files", "").is_empty(), "only where the config says so");
    assert!(seen("", rooms).is_empty());
}

#[test]
fn rooms_of_records_that_name_no_company_are_refused() {
    let recipe = "base = 'http://localhost'\n[[streams]]\nname = 'notes'\npath = '/notes'\n[streams.document]\nkind = 'record'\nchannel = 'crm'\ntitle = '{name}'\n";
    let config = "[sources.crm]\nadapter = 'http'\naudience = 'everyone'\nconfig = { recipe = 'ours.toml', rooms = { notes = { calls = 'channel' } } }\n";
    let bench = Bench::with_files(config, &[("ours.toml", recipe)]);
    let said =
        bench.brain.collect("crm", false, false, &Stop::default()).map(|_| ()).unwrap_err().to_string();
    assert!(said.contains("name no company"), "{said}");
}

#[test]
fn a_person_says_of_a_talk_whose_it_is_and_it_stays_so_when_it_is_read_again() {
    let bench = Bench::new("");
    bench.call("calls", "Known", "Vic Reed: Hello.");
    let talk = |folder: &str, name: &str, words: &[&str]| {
        let parties = json!([{ "name": "Ben Low", "keys": [{ "kind": "email", "value": "ben@acme.test" }] }, { "name": "Kim", "keys": [{ "kind": "handle", "value": "kim" }] }]);
        let said: Vec<_> = words.iter().map(|text| json!({ "speaker": 1, "text": text })).collect();
        let talk = json!({ "kind": "conversation", "channel": "call", "title": name, "at": "2026-01-02T00:00:00Z", "parties": parties, "segments": said });
        std::fs::write(bench.folder.path().join(format!("{folder}/{name}.json")), talk.to_string()).unwrap();
    };
    talk("calls", "Private address", &["We want ten."]);
    talk("board", "Of the owners", &["We want ten."]);
    bench.take();
    let fund = bench.fund();
    let of_fund = |who: &str| -> Vec<String> {
        let sql = format!(
            "select i.title from items i join entity_items e on e.item_id = i.id where e.entity_id = '{fund}' order by 1"
        );
        bench.rows(who, &sql).iter().map(|row| row["title"].as_str().unwrap().to_owned()).collect()
    };
    let item = |title: &str| {
        bench.rows("ann", &format!("select id from items where title = '{title}'"))[0]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (open, hidden) = (item("Private address"), item("Of the owners"));
    assert_eq!(of_fund("ann"), ["Known"]);
    bench.run("ben", "belongs", json!({ "id": open, "company": fund })).unwrap();
    assert_eq!(of_fund("ben"), ["Known", "Private address"]);
    // It is read anew, and her word stands.
    talk("calls", "Private address", &["We want ten.", "And ten more."]);
    bench.take();
    assert_eq!(of_fund("ben"), ["Known", "Private address"]);
    bench.run("ben", "belongs", json!({ "id": open })).unwrap();
    assert_eq!(of_fund("ben"), ["Known"]);

    let kim =
        bench.rows("ben", "select person_id as id from parties where name = 'Kim' limit 1")[0]["id"].clone();
    for wrong in [
        json!({ "id": hidden, "company": fund }),
        json!({ "id": "board/files", "company": fund }),
        json!({ "id": "nowhere/files", "company": fund }),
        json!({ "id": open, "company": kim }),
    ] {
        assert!(bench.run("ben", "belongs", wrong.clone()).is_err(), "{wrong}");
    }
    bench.run("ann", "belongs", json!({ "id": "board/files", "company": fund })).unwrap();
    assert_eq!(
        (of_fund("ann"), of_fund("ben")),
        (vec!["Known".to_owned(), "Of the owners".to_owned()], vec!["Known".to_owned()])
    );
}
