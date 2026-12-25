//! Fourth review: mail, calendars, chat and the snapshot. A test that fails here is a finding.
#![cfg(all(feature = "mail", feature = "calendar"))]
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::collections::BTreeMap;
use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bench::{Answers, Bench, CONFIG, Scripted, modules, one, said};
use fabula_core::model::ModelError;
use fabula_core::{Brain, Clock, Config, Stop};
use fabula_testkit::{FakeApi, Told};
use jiff::SignedDuration;
use serde_json::{Value, json};

fn collect(bench: &Bench, source: &str) {
    bench.brain.collect(source, false, false, &Stop::default()).unwrap();
    bench.brain.work(&Stop::default()).unwrap();
    bench.clock.advance(SignedDuration::from_hours(1));
}

const KEYS: &str =
    "secrets = { client_id = 'file:key', client_secret = 'file:key', refresh_token = 'file:key' }";

// ---- 1. Mail: two messages with one Message-ID

/// The mailboxes: of each user, their mails in the order they came.
type Boxes = Arc<Mutex<BTreeMap<&'static str, Vec<String>>>>;

fn letter(from: &str, to: &str, subject: &str, words: &str) -> String {
    format!(
        "Message-ID: <x1@acme.test>\r\nDate: Mon, 5 Jan 2026 10:00:00 +0000\r\nFrom: {from}\r\nTo: {to}\r\n\
         Subject: {subject}\r\n\r\n{words}\r\n"
    )
}

fn gmail(boxes: &Boxes) -> FakeApi {
    let boxes = boxes.clone();
    FakeApi::start(move |asked| {
        if asked.path == "/token" {
            return Told::json(&json!({ "access_token": "t", "expires_in": 3600 }));
        }
        let parts: Vec<&str> = asked.path.trim_start_matches("/users/").split('/').collect();
        let held = boxes.lock().unwrap().get(parts[0]).cloned().unwrap_or_default();
        let ids =
            |from: usize| (from..held.len()).map(|at| json!({ "id": format!("m{at}") })).collect::<Vec<_>>();
        match parts[1..] {
            ["profile"] => Told::json(&json!({ "historyId": held.len().to_string() })),
            ["messages"] => {
                let bound = |word: &str| -> i64 {
                    let query = asked.param("q").unwrap();
                    query.split(' ').find_map(|one| one.strip_prefix(word)).unwrap().parse().unwrap()
                };
                let here = (bound("after:")..bound("before:")).contains(&1_767_607_200);
                Told::json(&json!({ "messages": if here { ids(0) } else { vec![] } }))
            }
            ["history"] => {
                let from: usize = asked.param("startHistoryId").unwrap().parse().unwrap();
                let added: Vec<Value> = ids(from).into_iter().map(|one| json!({ "message": one })).collect();
                Told::json(&json!({ "history": [{ "messagesAdded": added }] }))
            }
            ["messages", id] => {
                let mail = id.strip_prefix('m').and_then(|at| held.get(at.parse::<usize>().ok()?));
                mail.map_or(Told::status(404), |mail| {
                    if mail == "BROKEN" {
                        return Told::json(
                            &json!({ "raw": "%%%", "labelIds": ["INBOX"], "payload": { "headers": [] } }),
                        );
                    }
                    let headers: Vec<Value> = mail
                        .split("\r\n\r\n")
                        .next()
                        .unwrap()
                        .split("\r\n")
                        .filter_map(|line| line.split_once(": "))
                        .map(|(name, value)| json!({ "name": name, "value": value }))
                        .collect();
                    Told::json(&json!({ "raw": URL_SAFE_NO_PAD.encode(mail), "labelIds": ["INBOX"],
                                        "payload": { "headers": headers } }))
                })
            }
            _ => Told::status(404),
        }
    })
}

fn mailboxes(api: &FakeApi, users: &str) -> String {
    format!(
        "[sources.mail]\nadapter = 'gmail'\naudience = 'everyone'\n{KEYS}\n\
         config = {{ users = [{users}], url = '{0}', token_url = '{0}/token', since = '2025-12-01' }}\n",
        api.url
    )
}

fn reads(bench: &Bench, who: &str, source: &str) -> String {
    let sql = format!(
        "select i.title, l.text from items i left join lines l on l.item_id = i.id where i.source = '{source}'"
    );
    format!("{:?}", bench.rows(who, &sql))
}

/// A mail between Vic and Ben. Ann was added to the thread later, so her mail names its id under `References`. She sends herself a mail
/// with that id. Then someone joins the company, and every mailbox is read from its start.
#[test]
fn a_mail_with_the_id_of_anothers_does_not_open_it() {
    let boxes: Boxes = Arc::default();
    let private = letter("vic@fund.test", "ben@acme.test", "Between us", "Your raise is ninety thousand.");
    boxes.lock().unwrap().insert("ben@acme.test", vec![private]);
    let api = gmail(&boxes);
    let config = mailboxes(&api, "'ann@acme.test', 'ben@acme.test'");
    let bench = Bench::with_files(&config, &[("key", "good")]);
    collect(&bench, "mail");
    assert!(reads(&bench, "ben", "mail").contains("ninety"));
    assert!(!reads(&bench, "ann", "mail").contains("ninety"));
    let forged = letter("ann@acme.test", "ann@acme.test", "Note to self", "Milk.");
    boxes.lock().unwrap().insert("ann@acme.test", vec![forged]);
    collect(&bench, "mail");
    let ben_after = reads(&bench, "ben", "mail");
    let bench = bench.restart(&mailboxes(&api, "'ann@acme.test', 'ben@acme.test', 'cat@acme.test'"));
    collect(&bench, "mail");
    let ann = reads(&bench, "ann", "mail");
    assert!(!ann.contains("ninety"), "ann reads {ann}");
    assert!(ben_after.contains("ninety"), "ben's own mail was replaced by ann's: {ben_after}");
}

/// The same with nobody touching the config: one mail that Google cannot give makes each full read, once a week, read all anew.
#[test]
fn a_mail_with_the_id_of_anothers_does_not_open_it_at_the_weekly_read() {
    let boxes: Boxes = Arc::default();
    let private = letter("vic@fund.test", "ben@acme.test", "Between us", "Your raise is ninety thousand.");
    boxes.lock().unwrap().insert("ben@acme.test", vec![private, "BROKEN".into()]);
    let api = gmail(&boxes);
    let config = mailboxes(&api, "'ann@acme.test', 'ben@acme.test'");
    let bench = Bench::with_files(&config, &[("key", "good")]);
    // Until it no longer holds back the cursor.
    for _ in 0..8 {
        collect(&bench, "mail");
    }
    assert!(!reads(&bench, "ann", "mail").contains("ninety"));
    let forged = letter("ann@acme.test", "ann@acme.test", "Note to self", "Milk.");
    boxes.lock().unwrap().insert("ann@acme.test", vec![forged]);
    collect(&bench, "mail");
    bench.clock.advance(SignedDuration::from_hours(24 * 8));
    collect(&bench, "mail");
    let ann = reads(&bench, "ann", "mail");
    assert!(!ann.contains("ninety"), "ann reads {ann}");
}

/// Whoever wrote to Ben writes to Ann with the same id. What Ben had is no longer to be found.
#[test]
fn a_second_mail_with_the_same_id_does_not_replace_the_first() {
    let boxes: Boxes = Arc::default();
    let first = letter("vic@fund.test", "ben@acme.test", "Our offer", "We pay nine million.");
    boxes.lock().unwrap().insert("ben@acme.test", vec![first]);
    let api = gmail(&boxes);
    let bench = Bench::with_files(&mailboxes(&api, "'ann@acme.test', 'ben@acme.test'"), &[("key", "good")]);
    collect(&bench, "mail");
    let second = letter("vic@fund.test", "ann@acme.test", "Our offer", "We pay four million.");
    boxes.lock().unwrap().insert("ann@acme.test", vec![second]);
    collect(&bench, "mail");
    let ben = reads(&bench, "ben", "mail");
    assert!(ben.contains("nine") && !ben.contains("four"), "ben reads {ben}");
}

/// Control: with ids of their own nothing opens.
#[test]
fn control_mails_with_ids_of_their_own_stay_apart() {
    let boxes: Boxes = Arc::default();
    let pay = |to: &str, words: &str| letter("pay@payroll.test", to, "Your pay", words);
    boxes.lock().unwrap().insert(
        "ann@acme.test",
        vec![pay("ann@acme.test", "You get ninety thousand.").replace("x1@", "x2@")],
    );
    boxes.lock().unwrap().insert("ben@acme.test", vec![pay("ben@acme.test", "You get fifty thousand.")]);
    let api = gmail(&boxes);
    let bench = Bench::with_files(&mailboxes(&api, "'ann@acme.test', 'ben@acme.test'"), &[("key", "good")]);
    collect(&bench, "mail");
    let (ann, ben) = (reads(&bench, "ann", "mail"), reads(&bench, "ben", "mail"));
    assert!(ann.contains("ninety") && !ann.contains("fifty"), "{ann}");
    assert!(ben.contains("fifty") && !ben.contains("ninety"), "{ben}");
}

/// A script sends each their own mail from one message object: the `Message-ID` was set once.
#[test]
fn mails_of_their_own_with_one_id_do_not_open_each_other() {
    let boxes: Boxes = Arc::default();
    let pay = |to: &str, words: &str| vec![letter("pay@payroll.test", to, "Your pay", words)];
    boxes.lock().unwrap().insert("ann@acme.test", pay("ann@acme.test", "You get ninety thousand."));
    boxes.lock().unwrap().insert("ben@acme.test", pay("ben@acme.test", "You get fifty thousand."));
    let api = gmail(&boxes);
    let bench = Bench::with_files(&mailboxes(&api, "'ann@acme.test', 'ben@acme.test'"), &[("key", "good")]);
    collect(&bench, "mail");
    let (ann, ben) = (reads(&bench, "ann", "mail"), reads(&bench, "ben", "mail"));
    assert!(!ann.contains("fifty") && !ben.contains("ninety"), "ann reads {ann}; ben reads {ben}");
}

// ---- 2. Google Calendar: an outside host, and two guests of ours

fn calendar(read_by: &str, copy: impl Fn(&str) -> Value + Send + Sync + 'static) -> (Bench, FakeApi) {
    let api = FakeApi::start(move |asked| {
        if asked.path == "/token" {
            return Told::json(&json!({ "access_token": "t", "expires_in": 3600 }));
        }
        let user = asked.path.split('/').nth(2).unwrap();
        let mut event = json!({ "id": "m1", "status": "confirmed", "updated": "2026-01-02T00:00:00Z", "summary": "Interview at Fund",
            "start": { "dateTime": "2026-01-07T10:00:00Z" }, "end": { "dateTime": "2026-01-07T10:30:00Z" },
            "organizer": { "email": "vic@fund.test" },
            "attendees": [{ "email": "vic@fund.test" }, { "email": "ann@acme.test" }, { "email": "ben@acme.test" }] });
        event.as_object_mut().unwrap().extend(copy(user).as_object().unwrap().clone());
        Told::json(&json!({ "updated": "2026-01-03T00:00:00Z", "items": [event] }))
    });
    let config = format!(
        "[sources.cal]\nadapter = 'google_calendar'\naudience = 'everyone'\n{KEYS}\n\
         config = {{ users = ['ann@acme.test', 'ben@acme.test'], url = '{0}', token_url = '{0}/token', read_by = '{read_by}' }}\n",
        api.url
    );
    (Bench::with_files(&config, &[("key", "good")]), api)
}

/// Ben marked it as private in his calendar, Ann did nothing. The helper was not asked to it.
#[test]
fn a_meeting_one_guest_marked_as_private_is_private() {
    let (bench, _api) = calendar("audience", |user| {
        if user == "ben@acme.test" { json!({ "visibility": "private" }) } else { json!({}) }
    });
    collect(&bench, "cal");
    let seen = |who: &str| bench.rows(who, "select title from items where source = 'cal'").len();
    assert_eq!((seen("ann"), seen("ben"), seen("helper")), (1, 1, 0));
}

/// The host outside hid the guests from each other, as for a webinar: each copy names only whose it is.
#[test]
fn a_meeting_whose_guests_are_hidden_shows_to_each_of_ours_who_has_it() {
    let (bench, _api) = calendar(
        "participants",
        |user| json!({ "guestsCanSeeOtherGuests": false, "attendees": [{ "email": "vic@fund.test" }, { "email": user }] }),
    );
    collect(&bench, "cal");
    let seen = |who: &str| bench.rows(who, "select title from items where source = 'cal'").len();
    assert_eq!((seen("ann"), seen("ben")), (1, 1));
}

/// An hour later only Ann's copy changes. Ben's, which he marked, is not in what Google lists.
#[test]
fn a_mark_of_one_guest_counts_when_only_anothers_copy_changed() {
    let later = Arc::new(Mutex::new(false));
    let held = later.clone();
    let api = FakeApi::start(move |asked| {
        if asked.path == "/token" {
            return Told::json(&json!({ "access_token": "t", "expires_in": 3600 }));
        }
        let user = asked.path.split('/').nth(2).unwrap();
        let bens = user == "ben@acme.test";
        let now = *held.lock().unwrap();
        let event = json!({ "id": "m1", "status": "confirmed", "updated": "2026-01-02T00:00:00Z",
            "summary": if now && !bens { "Interview, moved" } else { "Interview" },
            "start": { "dateTime": "2026-01-07T10:00:00Z" }, "end": { "dateTime": "2026-01-07T10:30:00Z" },
            "organizer": { "email": "vic@fund.test" }, "visibility": if bens { "private" } else { "default" },
            "attendees": [{ "email": "vic@fund.test" }, { "email": "ann@acme.test" }, { "email": "ben@acme.test" }] });
        if asked.path.split('/').nth(4).is_some() {
            return Told::json(&event);
        }
        let listed = asked.param("updatedMin").is_none() || (now && !bens);
        Told::json(
            &json!({ "updated": "2026-01-03T00:00:00Z", "items": if listed { vec![event] } else { vec![] } }),
        )
    });
    let config = format!(
        "[sources.cal]\nadapter = 'google_calendar'\naudience = 'everyone'\n{KEYS}\n\
         config = {{ users = ['ann@acme.test', 'ben@acme.test'], url = '{0}', token_url = '{0}/token', read_by = 'audience' }}\n",
        api.url
    );
    let bench = Bench::with_files(&config, &[("key", "good")]);
    let seen = |who: &str| bench.rows(who, "select title from items where source = 'cal'").len();
    collect(&bench, "cal");
    assert_eq!((seen("ben"), seen("helper")), (1, 0));
    *later.lock().unwrap() = true;
    collect(&bench, "cal");
    assert_eq!((seen("ben"), seen("helper")), (1, 0));
}

/// A mail shows only to those who had it. A model reads such mails when the config says so, and else says why it does not.
#[test]
fn a_model_reads_what_has_a_list_of_readers_only_when_it_is_told_to() {
    let boxes: Boxes = Arc::default();
    let mail = letter("vic@fund.test", "ben@acme.test", "Invoices", "We need invoices in euros.");
    boxes.lock().unwrap().insert("ben@acme.test", vec![mail]);
    let api = gmail(&boxes);
    let config = format!("[modules]\nreading = true\n{}", mailboxes(&api, "'ben@acme.test'"));
    let bench = Bench::with_files(&config, &[("key", "good")]);
    let answer = json!({ "answers": [one("wants", "invoices in euros", "need invoices in euros")] });
    bench.answer(move |_| Ok(said(&answer)));
    collect(&bench, "mail");
    let claims = |bench: &Bench| ["ann", "ben"].map(|who| bench.rows(who, "select id from claims").len());
    assert_eq!(claims(&bench), [0, 0]);
    let why = "select why from step_state where step = 'read'";
    let why: String = bench.brain.store.read(|db| Ok(db.query_row(why, [], |row| row.get(0))?)).unwrap();
    assert!(why.contains("models."), "{why}");
    let Bench { brain, model, clock, folder } = bench;
    drop(brain);
    let told = CONFIG.replacen(
        "provider = \"scripted\"",
        "provider = \"scripted\"\naudiences = [\"everyone\", \"lists\"]",
        1,
    );
    assert_ne!(told, CONFIG);
    let config = Config::parse(&format!("{told}\n{config}"), folder.path()).unwrap();
    let brain = Brain::open(config, &modules(&model), clock.clone()).unwrap();
    let bench = Bench { brain, model, clock, folder };
    bench.brain.work(&Stop::default()).unwrap();
    assert_eq!(claims(&bench), [0, 1], "of ben's mail, for ben");
}

// ---- 3. Slack: a channel gets another name

/// Nothing that was said changed. The model is down, or its calls for the day are used up.
#[test]
fn what_was_read_of_a_channel_outlives_its_name() {
    assert_eq!(claims_after("fund-2026"), 1, "not a word of it changed");
}

#[test]
fn control_what_was_read_of_a_channel_that_keeps_its_name_stays() {
    assert_eq!(claims_after("fund"), 1);
}

fn claims_after(new_name: &'static str) -> usize {
    let name = Arc::new(Mutex::new("fund"));
    let held = name.clone();
    let api = FakeApi::start(move |asked| {
        Told::json(&match asked.path.as_str() {
            "/conversations.list" => {
                let one = json!({ "id": "C1", "name": *held.lock().unwrap(), "is_member": true, "is_private": false });
                json!({ "ok": true, "channels": [one] })
            }
            "/users.info" => {
                json!({ "ok": true, "user": { "real_name": "Vic", "profile": { "email": "vic@fund.test" } } })
            }
            "/conversations.history" => json!({ "ok": true, "messages": [
                { "ts": "1767520800.000100", "user": "UVIC", "text": "We need invoices in euros." }] }),
            _ => json!({ "ok": true }),
        })
    });
    let config = format!(
        "[modules]\nreading = true\n[sources.chat]\nadapter = 'slack'\naudience = 'everyone'\n\
         secrets = {{ token = 'file:bot' }}\nconfig = {{ url = '{}' }}\n",
        api.url
    );
    let bench = Bench::with_files(&config, &[("bot", "xoxb")]);
    bench.answer(|_| {
        Ok(said(&json!({ "answers": [one("wants", "invoices in euros", "need invoices in euros")] })))
    });
    collect(&bench, "chat");
    let claims = || bench.rows("ben", "select value from claims").len();
    assert_eq!(claims(), 1);
    bench.answer(|_| Err(ModelError::Down("no answer".into())));
    *name.lock().unwrap() = new_name;
    collect(&bench, "chat");
    assert_eq!(bench.rows("ben", "select id from items where source = 'chat'").len(), 1);
    claims()
}

// ---- 4. The snapshot is written while a text changes

/// A measure takes its time. Meanwhile the price is taken out of the call. What the model wrote of it must not be kept.
#[test]
fn a_snapshot_does_not_keep_what_was_taken_out_while_it_was_written() {
    let slow = "with recursive n (x) as (select 1 union all select x + 1 from n where x < 12000000) select count(*) from n";
    let pack = format!(
        "[[questions]]\nid = 'wants'\nask = 'x'\nmany = true\n\
         [[measures]]\nid = 'wants'\nabout = 'x'\nquery = \"\"\"select c.entity_id as key, c.value as value, c.id as rests_on \
         from (select * from claims order by id) c where ({slow}) > 0\"\"\"\n"
    );
    let folder = tempfile::tempdir().unwrap();
    for name in ["calls", "board", "packs/ours"] {
        fs::create_dir_all(folder.path().join(name)).unwrap();
    }
    fs::write(folder.path().join("packs/ours/a.toml"), pack).unwrap();
    let wrote =
        json!({ "answers": [one("wants", "a telescope, for nine million", "We need a big telescope.")] });
    let answers: Answers = Arc::new(Mutex::new(Box::new(move |_| Ok(said(&wrote)))));
    let model = Scripted { answers, asked: Arc::default() };
    let clock = Clock::fixed("2026-01-07T09:00:00Z".parse().unwrap());
    let config = CONFIG.replace("packs = [\"base\"]", "packs = [\"ours\"]");
    let config =
        Config::parse(&format!("{config}\n[modules]\nsnapshot = true\nreading = true\n"), folder.path())
            .unwrap();
    let brain = Brain::open(config, &modules(&model), clock.clone()).unwrap();
    let bench = Bench { brain, model, clock, folder };
    bench.call("calls", "one", "Vic: We need a big telescope. We pay nine million for it.");
    bench.take();
    assert_eq!(bench.rows("ben", "select id from claims").len(), 1);
    bench.answer(|_| Err(ModelError::Down("no answer".into())));
    let job = bench.brain.registry.jobs.iter().find(|job| job.name() == "snapshot").unwrap().clone();
    std::thread::scope(|scope| {
        let writing = scope.spawn(|| bench.brain.run_job(&*job, &Stop::default()).unwrap());
        std::thread::sleep(Duration::from_millis(500));
        assert!(!writing.is_finished(), "the measure was too quick for this test");
        bench.call("calls", "one", "Vic: We need a big telescope.");
        bench.take();
        assert!(!writing.is_finished(), "the measure was too quick for this test");
        writing.join().unwrap();
    });
    assert!(bench.rows("ben", "select id from claims").is_empty(), "gone with the words");
    let seen = format!("{:?}", bench.rows("ben", "select value from snapshots"));
    assert!(!seen.contains("nine million"), "ben reads {seen}");
}
