//! Chats that people give to a bot in their own Telegram. Telegram is stood in for: nothing here shows that the live one answers so.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::sync::{Arc, Mutex};

use bench::Bench;
use fabula_core::Stop;
use fabula_testkit::{FakeApi, Told};
use serde_json::{Value, json};

const ANN: i64 = 11;
const STRANGER: i64 = 66;
/// 2026-01-03, at noon.
const NOON: i64 = 1_767_441_600;

/// Telegram keeps an update until it is asked for a later one.
#[derive(Clone, Default)]
struct Updates(Arc<Mutex<(i64, Vec<Value>)>>);

impl Updates {
    fn send(&self, mut update: Value) {
        let mut held = self.0.lock().unwrap();
        held.0 += 1;
        update["update_id"] = json!(held.0);
        held.1.push(update);
    }
    fn says(&self, connection: &str, kind: &str, number: i64, (from, at): (i64, i64), text: &str) {
        self.send(json!({ kind: { "business_connection_id": connection, "message_id": number, "date": at, "text": text,
            "from": { "id": from }, "chat": { "id": 77, "type": "private", "first_name": "Vic", "last_name": "Reed", "username": "VicReed" } } }));
    }
    fn left(&self) -> usize {
        self.0.lock().unwrap().1.len()
    }
}

fn telegram(updates: &Updates) -> FakeApi {
    let updates = updates.clone();
    FakeApi::start(move |ask| {
        let body: Value = serde_json::from_str(&ask.body).unwrap();
        let result = match ask.path.as_str() {
            "/bot1:token/getUpdates" => {
                assert_eq!(body["allowed_updates"][1], "business_message");
                let mut held = updates.0.lock().unwrap();
                if let Some(offset) = body["offset"].as_i64() {
                    held.1.retain(|update| update["update_id"].as_i64().unwrap() >= offset);
                }
                json!(held.1.iter().take(3).collect::<Vec<_>>())
            }
            "/bot1:token/getBusinessConnection" => {
                let account = if body["business_connection_id"] == "anns" { ANN } else { STRANGER };
                json!({ "id": body["business_connection_id"], "user": { "id": account, "first_name": "Eve" }, "is_enabled": true })
            }
            other => panic!("nothing else may be asked: {other}"),
        };
        Told::json(&json!({ "ok": true, "result": result }))
    })
}

fn bench(api: &FakeApi, more: &str) -> Bench {
    Bench::with_files(
        &format!(
            "[sources.telegram]\nadapter = 'telegram'\naudience = 'everyone'\nsecrets = {{ token = 'file:token' }}\n\
             config = {{ accounts = ['{ANN}'], url = '{}'{more} }}\n",
            api.url
        ),
        &[("token", "1:token")],
    )
}

fn read(bench: &Bench) {
    for run in bench.brain.collect("telegram", false, false, &Stop::default()).unwrap() {
        assert_eq!(run.error, None);
    }
    bench.brain.work(&Stop::default()).unwrap();
}

const SAID: &str = "select i.title, l.speaker, l.text from lines l join items i on i.id = l.item_id where i.channel = 'telegram' order by i.at, l.ord";

fn said(bench: &Bench, who: &str) -> Vec<(String, String)> {
    let rows = bench.rows(who, SAID);
    rows.iter()
        .map(|row| {
            (row["speaker"].as_str().unwrap_or("?").to_owned(), row["text"].as_str().unwrap().to_owned())
        })
        .collect()
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(who, text)| ((*who).to_owned(), (*text).to_owned())).collect()
}

#[test]
fn a_chat_is_one_item_a_day_with_its_edits_and_without_what_was_deleted() {
    let updates = Updates::default();
    let api = telegram(&updates);
    let bench = bench(&api, ", read_by = 'audience'");
    updates.says("anns", "business_message", 1, (77, NOON), "We need two lenses.");
    updates.says("anns", "business_message", 2, (ANN, NOON + 60), "Which ones?");
    updates.says("anns", "business_message", 3, (77, NOON + 120), "Never mind.");
    updates.says("anns", "business_message", 4, (77, NOON + 180), "Big ones.");
    read(&bench);
    assert_eq!(updates.left(), 0, "what was kept Telegram may forget");
    assert_eq!(said(&bench, "ben").len(), 4);

    updates.says("anns", "edited_business_message", 4, (77, NOON + 180), "Small ones.");
    updates.send(json!({ "deleted_business_messages": { "business_connection_id": "anns", "chat": { "id": 77 }, "message_ids": [3] } }));
    updates.says("anns", "business_message", 5, (77, NOON + 86_400), "Good morning.");
    read(&bench);
    assert_eq!(
        said(&bench, "ben"),
        pairs(&[
            ("Vic Reed", "We need two lenses."),
            ("?", "Which ones?"),
            ("Vic Reed", "Small ones."),
            ("Vic Reed", "Good morning.")
        ])
    );
    let items = "select title, count(*) as n from items where channel = 'telegram' group by 1";
    assert_eq!(bench.rows("ben", items), [json!({ "title": "Telegram with Vic Reed", "n": 2 })]);

    updates.send(json!({ "deleted_business_messages": { "business_connection_id": "anns", "chat": { "id": 77 }, "message_ids": [5] } }));
    read(&bench);
    assert_eq!(bench.rows("ben", items)[0]["n"], 1, "a day of which nothing is left is gone");
}

#[test]
fn of_an_account_that_the_config_does_not_name_nothing_is_kept() {
    let updates = Updates::default();
    let api = telegram(&updates);
    let bench = bench(&api, ", read_by = 'audience'");
    updates.says("eves", "business_message", 1, (77, NOON), "A secret of Eve's.");
    updates
        .send(json!({ "business_connection": { "id": "anns", "user": { "id": ANN }, "is_enabled": true } }));
    updates.says("anns", "business_message", 1, (77, NOON), "Hello.");
    updates
        .send(json!({ "business_connection": { "id": "anns", "user": { "id": ANN }, "is_enabled": false } }));
    updates.says("anns", "business_message", 2, (77, NOON + 60), "After she took it back.");
    read(&bench);
    assert_eq!(said(&bench, "ann"), pairs(&[("Vic Reed", "Hello.")]));
    let path = bench.folder.path().join("fabula.db");
    let (file, log) =
        (std::fs::read(&path).unwrap(), std::fs::read(path.with_extension("db-wal")).unwrap_or_default());
    let holds = |bytes: &[u8]| bytes.windows(9).any(|part| part == b"secret of");
    assert!(!holds(&file) && !holds(&log), "not in the cursor either");
}

#[test]
fn a_chat_shows_to_the_one_who_had_it() {
    let updates = Updates::default();
    let api = telegram(&updates);
    let bench = bench(&api, " }\n[people.cleo]\nkeys = ['telegram:11']\n[modules]\nsearch = { ");
    updates.says("anns", "business_message", 1, (77, NOON), "Hello.");
    read(&bench);
    assert!(said(&bench, "ben").is_empty() && said(&bench, "ann").is_empty());
    assert_eq!(said(&bench, "cleo"), pairs(&[("Vic Reed", "Hello.")]));
}

#[test]
fn groups_and_telegrams_own_codes_are_not_read_and_a_picture_is_named() {
    let updates = Updates::default();
    let api = telegram(&updates);
    let bench = bench(&api, ", read_by = 'audience'");
    let message = |chat: Value, more: Value| {
        let mut message = json!({ "business_connection_id": "anns", "message_id": 9, "date": NOON, "from": { "id": 77 }, "chat": chat });
        message.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        updates.send(json!({ "business_message": message }));
    };
    message(json!({ "id": 777_000, "type": "private" }), json!({ "text": "Login code: 12345" }));
    message(json!({ "id": -5, "type": "group" }), json!({ "text": "In a group" }));
    message(
        json!({ "id": 78, "type": "private", "username": "bot" }),
        json!({ "text": "By a bot", "from": { "id": 78, "is_bot": true } }),
    );
    message(
        json!({ "id": 77, "type": "private", "first_name": "Vic" }),
        json!({ "photo": [{}], "caption": "the lens" }),
    );
    read(&bench);
    assert_eq!(said(&bench, "ben"), pairs(&[("Vic", "[photo] the lens")]));
}
