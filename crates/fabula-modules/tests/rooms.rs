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
