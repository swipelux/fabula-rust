//! Third review: what sources say of their readers. A test that fails here is a finding.
#![cfg(all(feature = "mail", feature = "calendar"))]
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bench::Bench;
use fabula_core::Stop;
use fabula_testkit::{FakeApi, Told};
use jiff::SignedDuration;
use serde_json::{Value, json};

fn collect(bench: &Bench, source: &str) {
    bench.brain.collect(source, false, false, &Stop::default()).unwrap();
    bench.brain.work(&Stop::default()).unwrap();
    bench.clock.advance(SignedDuration::from_hours(1));
}

// ---- 15. Slack: private channels whose members are not told

/// Three private channels that were always so, and one that was open until today. The token may not ask who is in them.
#[test]
fn a_channel_made_private_is_held_though_three_others_are_refused_first() {
    let closed = Arc::new(Mutex::new(false));
    let held = closed.clone();
    let api = FakeApi::start(move |asked| {
        let now = *held.lock().unwrap();
        Told::json(&match asked.path.as_str() {
            "/conversations.list" => {
                let room = |id: &str, private: bool| json!({ "id": id, "name": id.to_lowercase(), "is_member": true, "is_private": private });
                json!({ "ok": true, "channels": [room("C1", true), room("C2", true), room("C3", true), room("C4", now)] })
            }
            "/conversations.members" => json!({ "ok": false, "error": "missing_scope" }),
            "/users.info" => {
                json!({ "ok": true, "user": { "real_name": "Ann", "profile": { "email": "ann@acme.test" } } })
            }
            "/conversations.history" => {
                json!({ "ok": true, "messages": [{ "ts": "1767520800.000100", "user": "UANN", "text": "The layoffs are in March." }] })
            }
            _ => json!({ "ok": true }),
        })
    });
    let config = format!(
        "[sources.chat]\nadapter = 'slack'\naudience = 'everyone'\nsecrets = {{ token = 'file:bot' }}\nconfig = {{ url = '{}', private = true }}\n",
        api.url
    );
    let bench = Bench::with_files(&config, &[("bot", "xoxb")]);
    let seen = || bench.rows("ben", "select title from items where source = 'chat'");
    // The first read ends at the third refusal; the open channel is read when it is asked for alone.
    collect(&bench, "chat");
    if seen().is_empty() {
        eprintln!("the open channel is never read at all, as the read ends at the third refusal");
        let sql = "select count(*) from collect_run where stream like 'c4/%'";
        let read: i64 = bench.brain.store.read(|db| Ok(db.query_row(sql, [], |row| row.get(0))?)).unwrap();
        assert!(read > 0, "a channel that is open to everyone is never read");
    }
    *closed.lock().unwrap() = true;
    collect(&bench, "chat");
    assert!(seen().is_empty(), "ben still reads {:?}", seen());
}

/// The same, the three being closed together with it: a channel that was read while all was well.
#[test]
fn channels_made_private_together_are_all_held() {
    let closed = Arc::new(Mutex::new(false));
    let held = closed.clone();
    let api = FakeApi::start(move |asked| {
        let now = *held.lock().unwrap();
        Told::json(&match asked.path.as_str() {
            "/conversations.list" => {
                let room = |id: &str| json!({ "id": id, "name": id.to_lowercase(), "is_member": true, "is_private": now });
                json!({ "ok": true, "channels": [room("C1"), room("C2"), room("C3"), room("C4")] })
            }
            "/conversations.members" => json!({ "ok": false, "error": "missing_scope" }),
            "/users.info" => {
                json!({ "ok": true, "user": { "real_name": "Ann", "profile": { "email": "ann@acme.test" } } })
            }
            "/conversations.history" => {
                json!({ "ok": true, "messages": [{ "ts": "1767520800.000100", "user": "UANN", "text": "The layoffs are in March." }] })
            }
            _ => json!({ "ok": true }),
        })
    });
    let config = format!(
        "[sources.chat]\nadapter = 'slack'\naudience = 'everyone'\nsecrets = {{ token = 'file:bot' }}\nconfig = {{ url = '{}', private = true }}\n",
        api.url
    );
    let bench = Bench::with_files(&config, &[("bot", "xoxb")]);
    collect(&bench, "chat");
    let seen = || bench.rows("ben", "select title from items where source = 'chat'");
    assert_eq!(seen().len(), 4);
    *closed.lock().unwrap() = true;
    collect(&bench, "chat");
    collect(&bench, "chat");
    assert!(seen().is_empty(), "ben still reads {:?}", seen());
}

// ---- 16. Google Calendar: one calendar that cannot be opened

fn meeting(id: &str, host: &str, updated: &str, more: &Value) -> Value {
    let mut event = json!({ "id": id, "status": "confirmed", "updated": updated, "summary": format!("Meeting {id}"),
        "start": { "dateTime": "2026-01-07T10:00:00Z" }, "end": { "dateTime": "2026-01-07T10:30:00Z" },
        "organizer": { "email": host },
        "attendees": [{ "email": host }, { "email": "ben@acme.test" }] });
    event.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    event
}

/// Cat's calendar cannot be opened any more. Cat hosts a meeting with Ben; Ann hosts another and marks it as private now.
#[test]
fn a_calendar_that_cannot_be_opened_does_not_keep_the_others_news_out() {
    let later = Arc::new(Mutex::new(false));
    let changed = later.clone();
    let api = FakeApi::start(move |asked| {
        if asked.path == "/token" {
            return Told::json(&json!({ "access_token": "t", "expires_in": 3600 }));
        }
        let user = asked.path.split('/').nth(2).unwrap().to_owned();
        let now = *changed.lock().unwrap();
        let old = "2026-01-02T00:00:00Z";
        let new = "2026-01-04T00:00:00Z";
        let (a, b) = if now {
            // Ben's copy of Cat's meeting changes; Ann marks hers.
            (
                meeting("a1", "cat@acme.test", new, &json!({ "location": "Room 2" })),
                meeting("b1", "ann@acme.test", new, &json!({ "visibility": "private" })),
            )
        } else {
            (meeting("a1", "cat@acme.test", old, &json!({})), meeting("b1", "ann@acme.test", old, &json!({})))
        };
        let events = match user.as_str() {
            "cat@acme.test" if now => return Told::status(403),
            "cat@acme.test" => vec![a],
            "ann@acme.test" => vec![b],
            _ if now => vec![a],
            _ => vec![a, b],
        };
        if let Some(id) = asked.path.split('/').nth(4) {
            return events
                .into_iter()
                .find(|one| one["id"] == id)
                .map_or(Told::status(404), |one| Told::json(&one));
        }
        Told::json(&json!({ "updated": "2026-01-03T00:00:00Z", "items": events }))
    });
    let config = format!(
        "[sources.cal]\nadapter = 'google_calendar'\naudience = 'everyone'\n\
         secrets = {{ client_id = 'file:key', client_secret = 'file:key', refresh_token = 'file:key' }}\n\
         config = {{ users = ['ann@acme.test', 'ben@acme.test', 'cat@acme.test'], url = '{0}', token_url = '{0}/token', read_by = 'audience' }}\n",
        api.url
    );
    let bench = Bench::with_files(&config, &[("key", "good")]);
    collect(&bench, "cal");
    let seen = || {
        let rows = bench.rows("helper", "select title from items where source = 'cal' order by title");
        format!("{rows:?}")
    };
    assert!(seen().contains("Meeting b1"), "{}", seen());
    *later.lock().unwrap() = true;
    collect(&bench, "cal");
    collect(&bench, "cal");
    assert!(!seen().contains("Meeting b1"), "one who was not asked reads what is private now: {}", seen());
}

// ---- 17. A mail to a group

/// Vic writes to team@, which is Ann and Ben. Google gives each of them a copy, that says no more of who got it.
#[test]
fn a_mail_to_a_group_shows_to_each_in_whose_mailbox_it_is() {
    let arrived = Arc::new(Mutex::new(1));
    let held = arrived.clone();
    let api = FakeApi::start(move |asked| {
        if asked.path == "/token" {
            return Told::json(&json!({ "access_token": "t", "expires_in": 3600 }));
        }
        let parts: Vec<&str> = asked.path.trim_start_matches("/users/").split('/').collect();
        let there = parts[0] == "ann@acme.test" || *held.lock().unwrap() > 1;
        let mail = "Message-ID: <g1@fund.test>\r\nDate: Mon, 5 Jan 2026 10:00:00 +0000\r\nFrom: vic@fund.test\r\n\
                    To: team@acme.test\r\nSubject: To all of you\r\n\r\nWe come on Friday.\r\n";
        let one = json!({ "id": "m1" });
        match parts[1..] {
            ["profile"] => Told::json(&json!({ "historyId": if there { "1" } else { "0" } })),
            ["messages"] => {
                let bound = |word: &str| -> i64 {
                    let query = asked.param("q").unwrap();
                    query.split(' ').find_map(|one| one.strip_prefix(word)).unwrap().parse().unwrap()
                };
                let here = there && (bound("after:")..bound("before:")).contains(&1_767_607_200);
                Told::json(&json!({ "messages": if here { vec![one] } else { vec![] } }))
            }
            ["history"] => {
                let new = there && asked.param("startHistoryId") == Some("0");
                let added = json!([{ "messagesAdded": [{ "message": one }] }]);
                Told::json(&json!({ "history": if new { added } else { json!([]) } }))
            }
            ["messages", "m1"] if there => {
                Told::json(&json!({ "raw": URL_SAFE_NO_PAD.encode(mail), "labelIds": ["INBOX"] }))
            }
            _ => Told::status(404),
        }
    });
    let config = format!(
        "[sources.mail]\nadapter = 'gmail'\naudience = 'everyone'\n\
         secrets = {{ client_id = 'file:key', client_secret = 'file:key', refresh_token = 'file:key' }}\n\
         config = {{ users = ['ann@acme.test', 'ben@acme.test'], url = '{0}', token_url = '{0}/token', since = '2025-12-01' }}\n",
        api.url
    );
    let bench = Bench::with_files(&config, &[("key", "good")]);
    let seen = |who: &str| bench.rows(who, "select title from items where source = 'mail'").len();
    collect(&bench, "mail");
    let first = (seen("ann"), seen("ben"));
    // Ben's copy comes a minute later.
    *arrived.lock().unwrap() = 2;
    collect(&bench, "mail");
    let then = (seen("ann"), seen("ben"));
    assert_eq!((first, then), ((1, 0), (1, 1)), "(ann, ben) with her copy, and with his too");
}

/// Ann's calendar does not answer when it is asked for her copy of a meeting that only Ben's calendar gave. An hour later it does.
#[test]
fn a_hosts_calendar_that_was_silent_is_asked_again() {
    let silent = Arc::new(Mutex::new(true));
    let held = silent.clone();
    let api = FakeApi::start(move |asked| {
        if asked.path == "/token" {
            return Told::json(&json!({ "access_token": "t", "expires_in": 3600 }));
        }
        let bens = asked.path.split('/').nth(2) == Some("ben@acme.test");
        let one = meeting("m1", "ann@acme.test", "2026-01-02T00:00:00Z", &json!({}));
        match asked.path.split('/').nth(4) {
            Some(_) if *held.lock().unwrap() => Told::status(503).header("retry-after", "0"),
            Some(_) => Told::json(&one),
            // It is new to Ben each time he is asked from the beginning, and never to Ann.
            None => {
                let new = bens && asked.param("updatedMin").is_none();
                Told::json(
                    &json!({ "updated": "2026-01-03T00:00:00Z", "items": if new { vec![one] } else { vec![] } }),
                )
            }
        }
    });
    let config = format!(
        "[sources.cal]\nadapter = 'google_calendar'\naudience = 'everyone'\n\
         secrets = {{ client_id = 'file:key', client_secret = 'file:key', refresh_token = 'file:key' }}\n\
         config = {{ users = ['ann@acme.test', 'ben@acme.test'], url = '{0}', token_url = '{0}/token', read_by = 'audience' }}\n",
        api.url
    );
    let bench = Bench::with_files(&config, &[("key", "good")]);
    let seen =
        || ["ben", "helper"].map(|who| bench.rows(who, "select id from items where source = 'cal'").len());
    collect(&bench, "cal");
    assert_eq!(seen(), [1, 0], "it may be private: only for those who were asked to it");
    *silent.lock().unwrap() = false;
    collect(&bench, "cal");
    assert_eq!(seen(), [1, 1]);
}
