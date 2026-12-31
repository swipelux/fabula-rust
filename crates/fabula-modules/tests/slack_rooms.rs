//! A Slack channel that is made private, however it is done. Slack is stood in for.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::sync::{Arc, Mutex};

use bench::Bench;
use fabula_core::Stop;
use fabula_testkit::{FakeApi, Told};
use jiff::SignedDuration;
use serde_json::{Value, json};

/// The workspace: one channel, whose name, privacy and members a test changes.
#[derive(Clone)]
struct Room {
    name: String,
    private: bool,
    members: Vec<&'static str>,
}

fn workspace(room: Arc<Mutex<Room>>) -> FakeApi {
    FakeApi::start(move |asked| {
        let room = room.lock().unwrap().clone();
        let param = |name: &str| asked.param(name).unwrap_or_default().to_owned();
        Told::json(&match asked.path.as_str() {
            "/conversations.list" => {
                let listed = !room.private || param("types").contains("private_channel");
                let one =
                    json!({ "id": "C1", "name": room.name, "is_member": true, "is_private": room.private });
                json!({ "ok": true, "channels": if listed { vec![one] } else { vec![] } })
            }
            "/conversations.members" => json!({ "ok": true, "members": room.members }),
            "/users.info" if param("user") == "USTRANGER" => {
                json!({ "ok": false, "error": "user_not_found" })
            }
            "/users.info" => {
                let email = if param("user") == "UANN" { "ann@acme.test" } else { "ben@acme.test" };
                json!({ "ok": true, "user": { "real_name": param("user"), "profile": { "email": email } } })
            }
            "/conversations.history" => {
                let oldest: i64 = param("oldest").parse().unwrap_or_default();
                // 1 December 2025 and 4 January 2026.
                let all =
                    [(1_764_600_000_i64, "The layoffs are in March."), (1_767_520_800, "Lunch at noon.")];
                let said: Vec<Value> = all
                    .iter()
                    .filter(|(at, _)| *at >= oldest)
                    .map(|(at, text)| json!({ "ts": format!("{at}.000100"), "user": "UANN", "text": text }))
                    .collect();
                json!({ "ok": true, "messages": said })
            }
            _ => json!({ "ok": true }),
        })
    })
}

fn config(api: &FakeApi, more: &str) -> String {
    format!(
        "[sources.chat]\nadapter = 'slack'\naudience = 'everyone'\nsecrets = {{ token = 'file:bot' }}\nconfig = {{ url = '{}'{more} }}\n",
        api.url
    )
}

fn bench(api: &FakeApi, more: &str) -> Bench {
    Bench::with_files(&config(api, more), &[("bot", "xoxb")])
}

fn collect(bench: &Bench) {
    bench.brain.collect("chat", false, false, &Stop::default()).unwrap();
    bench.brain.work(&Stop::default()).unwrap();
}

fn sees(bench: &Bench, who: &str) -> usize {
    bench.rows(who, "select i.title, l.text from items i join lines l on l.item_id = i.id where i.source = 'chat' order by i.at").len()
}

fn room(name: &str, private: bool) -> Room {
    Room { name: name.into(), private, members: if private { vec!["UANN"] } else { vec!["UANN", "UBEN"] } }
}

/// Reads a public channel, lets `change` happen to it, reads again an hour later, and gives what Ben and Ann see.
fn after(settings: &str, change: Room) -> (usize, usize) {
    let now = Arc::new(Mutex::new(room("team", false)));
    let api = workspace(now.clone());
    let bench = bench(&api, settings);
    collect(&bench);
    assert_eq!((sees(&bench, "ben"), sees(&bench, "ann")), (2, 2));
    *now.lock().unwrap() = change;
    bench.clock.advance(SignedDuration::from_hours(1));
    collect(&bench);
    (sees(&bench, "ben"), sees(&bench, "ann"))
}

#[test]
fn a_channel_that_was_made_private_is_closed_at_the_next_read_the_old_days_too() {
    // Private ones are not read: nobody can say who may see it, so nobody does.
    assert_eq!(after("", room("team", true)), (0, 0));
    // Private ones are read: its members see it.
    assert_eq!(after(", private = true", room("team", true)), (0, 2));
    // Renamed on the way.
    assert_eq!(after(", private = true", room("board", true)), (0, 2));
}

#[test]
fn a_private_channel_can_be_open_to_all_of_the_audience() {
    let all = ", private = true, read_by = 'audience'";
    assert_eq!(after(all, room("team", true)), (2, 2));
    // To be read at all it takes `private = true`.
    assert_eq!(after(", read_by = 'audience'", room("team", true)), (0, 0));
}

/// A customer is in it whose address Slack does not tell. Its members cannot be named then, but nobody has to name them.
#[test]
fn a_private_channel_with_a_stranger_in_it_is_held_unless_all_may_read_it() {
    let shared = || Room { members: vec!["UANN", "USTRANGER"], ..room("team", true) };
    assert_eq!(after(", private = true", shared()), (0, 0));
    assert_eq!(after(", private = true, read_by = 'audience'", shared()), (2, 2));
}

#[test]
fn channels_that_were_open_to_all_close_when_the_setting_is_taken_back() {
    let api = workspace(Arc::new(Mutex::new(room("team", true))));
    let open = bench(&api, ", private = true, read_by = 'audience'");
    collect(&open);
    assert_eq!((sees(&open, "ben"), sees(&open, "ann")), (2, 2));
    let closed = open.restart(&config(&api, ", private = true"));
    assert_eq!((sees(&closed, "ben"), sees(&closed, "ann")), (0, 0), "nothing shows before it was read anew");
    collect(&closed);
    assert_eq!((sees(&closed, "ben"), sees(&closed, "ann")), (0, 2));
}
