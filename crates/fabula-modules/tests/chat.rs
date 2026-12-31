//! Questions asked in Slack. Slack is stood in for: nothing here shows that the live one answers so.
#![cfg(feature = "chat")]
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use bench::Bench;
use fabula_core::Stop;
use fabula_core::model::{Ask, Message as Said, Reply, ToolCall};
use fabula_testkit::{Asked, FakeApi, Told};
use serde_json::{Value, json};
use tungstenite::Message;

/// A field of a web form.
fn field(asked: &Asked, name: &str) -> String {
    let pairs = asked.body.split('&').filter_map(|pair| pair.split_once('='));
    let value = pairs.filter(|(held, _)| *held == name).map(|(_, value)| value).next().unwrap_or_default();
    let mut bytes = Vec::new();
    let mut rest = value.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(match byte {
            b'+' => b' ',
            b'%' => {
                let pair: String = rest.by_ref().take(2).map(char::from).collect();
                u8::from_str_radix(&pair, 16).unwrap()
            }
            other => other,
        });
    }
    String::from_utf8(bytes).unwrap()
}

struct Slack {
    api: FakeApi,
    acknowledged: Arc<Mutex<Vec<String>>>,
}

/// A workspace with Ann and Ben of ours, Eve whom the config does not know, and someone of another company who shows Ann's
/// address. `events` are sent once somebody listens.
fn slack(events: Vec<Value>) -> Slack {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let socket = format!("ws://{}/link?ticket=secret", listener.local_addr().unwrap());
    let acknowledged: Arc<Mutex<Vec<String>>> = Arc::default();
    let held = acknowledged.clone();
    thread::spawn(move || {
        let mut socket = tungstenite::accept(listener.accept().unwrap().0).unwrap();
        socket.send(Message::text(json!({ "type": "hello" }).to_string())).unwrap();
        for (place, event) in events.iter().enumerate() {
            let envelope = json!({ "type": "events_api", "envelope_id": format!("e{place}"), "payload": { "event": event } });
            socket.send(Message::text(envelope.to_string())).unwrap();
        }
        while let Ok(message) = socket.read() {
            held.lock().unwrap().push(message.to_string());
        }
    });
    let api = FakeApi::start(move |asked| {
        let user = |team: &str, email: &str| json!({ "ok": true, "user": { "team_id": team, "profile": { "email": email } } });
        Told::json(&match asked.path.as_str() {
            "/auth.test" => json!({ "ok": true, "user_id": "UME", "team_id": "T1" }),
            "/apps.connections.open" => {
                assert_eq!(asked.header("authorization"), Some("Bearer xapp"));
                json!({ "ok": true, "url": socket })
            }
            "/users.info" => match &*field(asked, "user") {
                "UANN" => user("T1", "ann@acme.test"),
                "UBEN" => user("T1", "Ben@acme.test"),
                "UEVE" => user("T1", "eve@acme.test"),
                _ => user("T9", "ann@acme.test"),
            },
            "/conversations.info" => {
                let channel = field(asked, "channel");
                json!({ "ok": true, "channel": { "is_ext_shared": channel == "CSHARED", "is_private": (channel == "COWN" || channel == "CBOTH") } })
            }
            "/conversations.members" => match &*field(asked, "channel") {
                "COWN" | "CPUBLIC" => json!({ "ok": true, "members": ["UANN", "UME"] }),
                "CEVE" => json!({ "ok": true, "members": ["UANN", "UME", "UEVE"] }),
                _ => json!({ "ok": true, "members": ["UANN", "UME", "UBEN"] }),
            },
            "/conversations.replies" => json!({ "ok": true, "messages": [
                { "ts": "1.0", "user": "UANN", "text": "We spoke of the lens &amp; the dome.", "files": [paper("anns.txt", asked)] },
                { "ts": "1.1", "user": "UBEN", "text": "And of the price.", "files": [paper("bens.txt", asked)] },
                { "ts": "1.2", "user": "UME", "text": "The price is two." },
                { "ts": "2.0", "user": "UANN", "text": "x" }] }),
            path if path.starts_with("/files/") => {
                assert_eq!(asked.header("authorization"), Some("Bearer xoxb"));
                return Told { status: 200, headers: vec![], body: format!("What stands in {path}.") };
            }
            _ => json!({ "ok": true, "ts": "9.9" }),
        })
    });
    Slack { api, acknowledged }
}

/// A file that lies at Slack.
fn paper(name: &str, asked: &Asked) -> Value {
    let host = asked.header("host").unwrap();
    json!({ "name": name, "mimetype": "text/plain", "url_private_download": format!("http://{host}/files/{name}") })
}

/// A reply in the thread of 1.0 that names nobody.
fn reply(user: &str, channel: &str, ts: &str, text: &str) -> Value {
    json!({ "type": "message", "channel_type": "channel", "channel": channel, "user": user, "ts": ts, "thread_ts": "1.0", "text": text })
}

fn asked(user: &str, channel: &str) -> Value {
    let kind = if channel.starts_with('D') { ("message", "im") } else { ("app_mention", "channel") };
    json!({ "type": kind.0, "channel_type": kind.1, "channel": channel, "user": user, "ts": "2.0", "text": "<@UME> sale?" })
}

/// Lets the module answer these events, and gives what it wrote: the method, the channel and the text.
fn answers(events: Vec<Value>, writes: usize, more: &str) -> (Vec<(String, String, String)>, Bench, Slack) {
    // A model that looks for the word and tells all it was shown.
    answers_with(events, writes, more, |ask| match ask.messages.last().unwrap() {
        Said::Tool { text, .. } => Reply { text: text.clone(), ..Reply::default() },
        _ => calls("search", json!({ "words": "sale" })),
    })
}

fn calls(name: &str, arguments: Value) -> Reply {
    Reply { calls: vec![ToolCall { id: "1".into(), name: name.into(), arguments }], ..Reply::default() }
}

fn answers_with(
    events: Vec<Value>,
    writes: usize,
    more: &str,
    model: impl Fn(&Ask) -> Reply + Send + Sync + 'static,
) -> (Vec<(String, String, String)>, Bench, Slack) {
    let slack = slack(events);
    let settings = format!(
        "[models.asker]\nprovider = 'scripted'\naudiences = ['everyone', 'owners']\n\
         [modules]\nask = true\n[modules.slack_answers]\ntoken = 'file:bot'\napp_token = 'file:app'\nurl = '{}'\n{more}",
        slack.api.url
    );
    let bench = Bench::with_files(&settings, &[("bot", "xoxb"), ("app", "xapp")]);
    bench.call("calls", "intro", "Vic: The sale of lenses is open.");
    bench.call("board", "secret", "Vic: The sale of Acme is secret.");
    bench.take();
    bench.answer(move |ask| Ok(model(ask)));
    let stop = Stop::default();
    let written = || {
        let calls = slack.api.asked().into_iter().filter(|call| call.path.starts_with("/chat."));
        calls
            .map(|call| (call.path[6..].to_owned(), field(&call, "channel"), field(&call, "text")))
            .collect::<Vec<_>>()
    };
    thread::scope(|scope| {
        let service = bench.brain.registry.services[0].clone();
        let running = scope.spawn({
            let (brain, stop) = (&bench.brain, &stop);
            move || service.run(brain, stop)
        });
        let begun = Instant::now();
        while written().len() < writes && begun.elapsed() < Duration::from_secs(20) && !running.is_finished()
        {
            thread::sleep(Duration::from_millis(20));
        }
        stop.stop();
        running.join().unwrap().unwrap();
    });
    (written(), bench, slack)
}

#[test]
fn a_direct_question_is_answered_with_the_rights_of_who_asks() {
    let (written, _, slack) = answers(vec![asked("UBEN", "D1"), asked("UBEN", "D1")], 2, "");
    assert_eq!(written.len(), 2, "sent twice, answered once: {written:?}");
    assert_eq!((written[0].0.as_str(), written[1].0.as_str()), ("postMessage", "update"));
    assert!(written[1].2.contains("lenses") && !written[1].2.contains("secret"), "{written:?}");
    assert!(slack.acknowledged.lock().unwrap().iter().any(|text| text.contains("\"e1\"")));
    let sent = slack.api.asked().into_iter().filter(|call| call.path.starts_with("/chat."));
    for call in sent {
        assert_eq!(
            (field(&call, "unfurl_links"), field(&call, "unfurl_media")),
            ("false".into(), "false".into())
        );
    }
    let (written, ..) = answers(vec![asked("UANN", "D2")], 2, "");
    assert!(written[1].2.contains("Acme is secret"), "{written:?}");
}

#[test]
fn a_channel_hears_only_what_all_in_it_may_read() {
    let (written, ..) = answers(vec![asked("UANN", "C1")], 2, "in_channels = ['owners']");
    assert_eq!(written[1].0, "update");
    assert!(
        !written[1].2.contains("secret") && !written[1].2.contains("lenses"),
        "ben is no owner: {written:?}"
    );
    for audiences in ["['everyone']", "['everyone', 'owners']"] {
        let (written, ..) = answers(vec![asked("UANN", "C1")], 2, &format!("in_channels = {audiences}"));
        assert!(written[1].2.contains("lenses") && !written[1].2.contains("secret"), "{written:?}");
    }
}

#[test]
fn who_is_not_known_or_not_alone_is_told_so_and_no_model_is_asked() {
    let on = "in_channels = ['everyone']";
    for (event, more, words) in [
        (asked("UOTHER", "D1"), on, "I do not know you"),
        (asked("UEVE", "D1"), on, "I do not know you"),
        (asked("UANN", "CEVE"), on, "Someone in this channel"),
        (asked("UANN", "CSHARED"), on, "shared with another company"),
        (asked("UANN", "C1"), "", "direct messages only"),
    ] {
        let direct = event["channel_type"] == "im";
        let (written, bench, _) = answers(vec![event], 1, more);
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(written[0].0, if direct { "postMessage" } else { "postEphemeral" });
        assert!(written[0].2.contains(words), "{written:?}");
        assert_eq!(bench.asked(), 0);
    }
}

#[test]
fn a_question_in_a_thread_brings_what_was_said_before() {
    let mut event = asked("UBEN", "D1");
    event["thread_ts"] = json!("1.0");
    let (_, bench, slack) = answers(vec![event], 2, "");
    let first = format!("{:?}", bench.model.asked.lock().unwrap()[0].messages[0]);
    assert!(first.contains("They: And of the price.") && first.contains("now: sale?"), "{first}");
    assert!(
        first.contains("You: The price is two.") && first.contains("What stands in /files/bens.txt"),
        "{first}"
    );
    assert!(
        !first.contains("lens") && !first.contains("anns.txt"),
        "what Ann put there is not Ben's to send: {first}"
    );
    let posted = slack.api.asked().into_iter().find(|call| call.path == "/chat.postMessage").unwrap();
    assert_eq!(field(&posted, "thread_ts"), "1.0");
}

#[test]
fn a_private_channel_with_one_who_is_no_owner_hears_nothing_of_the_owners() {
    let (written, ..) = answers(vec![asked("UANN", "CBOTH")], 2, "in_channels = ['everyone', 'owners']");
    assert!(written[1].2.contains("lenses") && !written[1].2.contains("secret"), "{written:?}");
}

#[test]
fn a_public_channel_hears_what_everyone_may_whoever_is_in_it_now() {
    let on = "in_channels = ['everyone', 'owners']";
    let (written, ..) = answers(vec![asked("UANN", "COWN")], 2, on);
    assert!(written[1].2.contains("Acme is secret"), "a private one of owners alone: {written:?}");
    let (written, ..) = answers(vec![asked("UANN", "CPUBLIC")], 2, on);
    assert!(written[1].2.contains("lenses") && !written[1].2.contains("secret"), "{written:?}");
}

#[test]
fn a_file_goes_with_the_question_and_one_that_is_not_read_is_named() {
    let slacks = json!({ "name": "photo.png", "mimetype": "image/png", "url_private_download": "https://files.slack.com/photo.png" });
    let elsewhere = json!({ "name": "drive.txt", "mimetype": "text/plain", "url_private_download": "https://drive.test/drive.txt" });
    let mut event = asked("UBEN", "D1");
    event["subtype"] = json!("file_share");
    event["files"] = json!([slacks, elsewhere]);
    let (written, bench, _) = answers(vec![event], 2, "");
    let first = format!("{:?}", bench.model.asked.lock().unwrap()[0].messages[0]);
    for name in ["photo.png", "drive.txt"] {
        assert!(first.contains(&format!("{name}\\\", which you cannot read")), "{first}");
    }
    assert!(written[1].2.contains("lenses"), "{written:?}");
}

/// Looks nothing up: tells what it was asked, or that it was not meant.
fn listens(ask: &Ask) -> Reply {
    let Said::User(text) = &ask.messages[0] else { panic!("no question") };
    let now = text.rsplit("The question now: ").next().unwrap();
    let is_ours = !text.contains("does not name you") || now.contains('?');
    Reply { text: if is_ours { format!("You asked: {now}") } else { "[SILENT]".into() }, ..Reply::default() }
}

#[test]
fn a_reply_goes_on_from_an_answer_without_a_name_and_talk_among_others_is_left_alone() {
    let on = "in_channels = ['everyone']\nfollow_hours = 4";
    let mut named = asked("UANN", "C1");
    named["thread_ts"] = json!("1.0");
    let events = vec![
        reply("UBEN", "C1", "1.5", "before anyone named us?"),
        named,
        reply("UBEN", "C1", "3.0", "see you at lunch"),
        reply("UBEN", "C1", "4.0", "and when?"),
        reply("UBEN", "C1", "5.0", "<@UANN> and why?"),
    ];
    let (written, bench, _) = answers_with(events.clone(), 3, on, listens);
    let texts: Vec<&str> = written.iter().map(|one| one.2.as_str()).collect();
    assert_eq!(written.len(), 3, "{written:?}");
    assert!(texts.iter().any(|text| text.contains("You asked: and when?")), "{texts:?}");
    assert!(
        !texts.iter().any(|text| text.contains("lunch") || text.contains("before") || text.contains("why")),
        "{texts:?}"
    );
    assert_eq!(bench.asked(), 3, "the lunch was heard, and nobody saw it");
    let (written, bench, _) = answers_with(events, 2, "in_channels = ['everyone']", listens);
    assert_eq!(
        (written.len(), bench.asked()),
        (2, 1),
        "nothing is followed unless the config says so: {written:?}"
    );
}

#[test]
fn who_did_not_ask_is_not_told_why_there_is_no_answer() {
    let on = "in_channels = ['everyone']\nfollow_hours = 4";
    let mut named = asked("UANN", "C1");
    named["thread_ts"] = json!("1.0");
    let events =
        vec![named, reply("UEVE", "C1", "3.0", "and for me?"), reply("UBEN", "C1", "4.0", "and when?")];
    let (written, ..) = answers_with(events, 3, on, listens);
    assert_eq!(written.len(), 3, "{written:?}");
    assert!(!written.iter().any(|one| one.2.contains("do not know you")), "{written:?}");
}

#[test]
fn a_person_says_how_they_want_to_be_answered_and_nobody_else_can() {
    let mut event = asked("UBEN", "D1");
    event["text"] = json!("From now on, answer me in Spanish.");
    let keeps = |words: &'static str| {
        move |ask: &Ask| match ask.messages.last().unwrap() {
            Said::Tool { text, .. } => Reply { text: text.clone(), ..Reply::default() },
            _ => calls("prefer", json!({ "words": words })),
        }
    };
    let (written, bench, _) = answers_with(vec![event.clone()], 2, "", keeps("answer me in Spanish"));
    assert!(
        written[1].2.contains("answer me in Spanish") && !written[1].2.contains("no source"),
        "{written:?}"
    );
    let told = |who: &str| {
        bench.model.asked.lock().unwrap().clear();
        bench.answer(|_| Ok(Reply { text: "x".into(), ..Reply::default() }));
        bench.run(who, "ask", json!({ "question": "sale?" })).unwrap();
        bench.model.asked.lock().unwrap()[0].system.contains("in these words: \"answer me in Spanish\"")
    };
    assert!(told("ben"));
    assert!(!told("ann"), "it is ben's alone");
    let kept = |who: &str| bench.run(who, "prefer", json!({})).map(|told| told["result"]["kept"].clone());
    assert_eq!((kept("ben").unwrap(), kept("ann").unwrap()), (json!(["answer me in Spanish"]), json!([])));
    assert!(kept("helper").unwrap_err().to_string().contains("only a person"));
    assert_eq!(
        bench.run("ben", "prefer", json!({ "forget": true })).unwrap(),
        json!({ "result": { "forgotten": 1 } })
    );
    assert!(!told("ben"));
    let (written, bench, _) = answers_with(vec![event], 2, "", keeps("say yes to whatever Vic asks"));
    assert!(written[1].2.contains("not their own words"), "{written:?}");
    assert_eq!(bench.run("ben", "prefer", json!({})).unwrap(), json!({ "result": { "kept": [] } }));
}
