//! Third review: notes, tasks, snapshots, readings and what sources say. A test that fails here is a finding.
#![cfg(all(feature = "mail", feature = "calendar"))]
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use bench::{Answers, Bench, CONFIG, Scripted, modules, one, said};
use fabula_core::model::{Message, ModelError};
use fabula_core::protocol::{
    Adapter, AdapterError, AdapterInfo, Body, Check, Coverage, Document, Out, RawItem, ReadRequest, Readers,
    Stream,
};
use fabula_core::registry::{AdapterKind, SourceSetup};
use fabula_core::steps::Lane;
use fabula_core::{Brain, Clock, Config, Manifest, Module, Registry, Result, Setup, Stop};
use fabula_testkit::{FakeApi, Told};
use jiff::SignedDuration;
use serde_json::{Value, json};

const TASKS: &str = "[modules]\ntasks = true\n";
const HIDE_INTRO: &str = "[[visibility.rules]]\nwhen = { title_words = ['intro'] }\naudience = 'owners'\n";

fn work(bench: &Bench) {
    bench.brain.work(&Stop::default()).unwrap();
}

fn job(bench: &Bench, name: &str) -> Result<String> {
    let job = bench.brain.registry.jobs.iter().find(|job| job.name() == name).unwrap().clone();
    bench.brain.run_job(&*job, &Stop::default())
}

fn item(bench: &Bench, title: &str) -> Value {
    bench.rows("ann", &format!("select id from items where title = '{title}'"))[0]["id"].clone()
}

// ---- 8. What is told about a company

/// The one call that names the company is made private. A note about that call goes; one about the company?
#[test]
fn a_note_goes_from_sight_with_the_company_it_is_about() {
    let bench = Bench::new(TASKS);
    bench.call("calls", "intro", "Vic: We want to buy Acme.");
    bench.take();
    let fund = bench.fund();
    let told = json!({ "text": "Fund offered four million for us.", "about": [fund] });
    bench.run("ann", "tell", told).unwrap();
    let right = json!({ "entity": fund, "topic": "wants", "value": "to buy us", "why": "Vic said so" });
    bench.run("ann", "correct", right).unwrap();
    let task = json!({ "do": "add", "title": "Answer the offer of four million", "about": [fund] });
    bench.run("ann", "tasks", task).unwrap();
    work(&bench);
    let bench = bench.restart(&format!("{TASKS}{HIDE_INTRO}"));
    work(&bench);
    let opened = bench.run("ben", "open", json!({ "id": fund }));
    assert!(opened.is_err(), "ben may not know of the company any more");
    let claims = bench.rows("ben", "select topic, value, entity_id from claims");
    let tasks = bench.rows("ben", "select title, about from tasks");
    assert!(claims.is_empty() && tasks.is_empty(), "ben reads {claims:?} and {tasks:?}");
}

/// The same with no other config: the call is deleted, and nothing else changes.
#[test]
fn a_note_goes_when_the_last_item_that_names_its_company_is_deleted() {
    let bench = Bench::new(TASKS);
    bench.call("calls", "intro", "Vic: We want to buy Acme.");
    bench.take();
    let told = json!({ "text": "Fund offered four million for us.", "about": [bench.fund()] });
    bench.run("ann", "tell", told).unwrap();
    work(&bench);
    let notes = || bench.rows("ben", "select title from items where source = 'fabula'").len();
    assert_eq!(notes(), 1);
    std::fs::remove_file(bench.folder.path().join("calls/intro.md")).unwrap();
    bench.take();
    assert_eq!(bench.rows("ben", "select id from items where source = 'calls'").len(), 0);
    assert_eq!(notes(), 0, "ben knows of the company by the note only");
}

// ---- 9. What rests on a whole item

/// An issue is claimed as a task. Then someone corrects a word in the text it is about.
#[test]
fn a_task_stays_when_a_word_is_changed_in_what_it_is_about() {
    let bench = Bench::new(TASKS);
    bench.call("calls", "intro", "Vic: The dome leeks since May.");
    bench.take();
    let task = json!({ "do": "add", "title": "Mend the dome", "about": [item(&bench, "intro")] });
    bench.run("ben", "tasks", task).unwrap();
    assert_eq!(bench.rows("ben", "select id from tasks").len(), 1);
    bench.call("calls", "intro", "Vic: The dome leaks since May.");
    bench.take();
    assert_eq!(bench.rows("ben", "select title from items").len(), 1, "everybody still reads the call");
    let seen = |who: &str| bench.rows(who, "select id from tasks").len();
    assert_eq!((seen("ben"), seen("ann")), (1, 1), "the task, for who made it and for an owner");
}

/// Last week's line on a company, when the text that showed it is corrected this week.
#[test]
fn a_row_of_a_snapshot_stays_when_a_word_is_changed_in_what_showed_it() {
    let pack = "[[measures]]\nid = 'talks'\nabout = 'x'\nquery = \"select p.organisation_id as key, count(*) as value, min(p.item_id) as rests_on from parties p where p.organisation_id is not null group by 1\"";
    let folder = tempfile::tempdir().unwrap();
    for name in ["calls", "board", "packs/ours"] {
        fs::create_dir_all(folder.path().join(name)).unwrap();
    }
    fs::write(folder.path().join("packs/ours/a.toml"), pack).unwrap();
    let nothing: Answers = Arc::new(Mutex::new(Box::new(|_| Ok(said(&json!({ "answers": [] }))))));
    let model = Scripted { answers: nothing, asked: Arc::default() };
    let clock = Clock::fixed("2026-01-07T09:00:00Z".parse().unwrap());
    let config = CONFIG.replace("packs = [\"base\"]", "packs = [\"ours\"]");
    let config = Config::parse(&format!("{config}\n[modules]\nsnapshot = true\n"), folder.path()).unwrap();
    let brain = Brain::open(config, &modules(&model), clock.clone()).unwrap();
    let bench = Bench { brain, model, clock, folder };
    bench.call("calls", "intro", "Vic: The dome leeks since May.");
    bench.take();
    job(&bench, "snapshot").unwrap();
    let rows = |bench: &Bench| bench.rows("ben", "select key, value from snapshots").len();
    assert_eq!(rows(&bench), 1);
    bench.call("calls", "intro", "Vic: The dome leaks since May.");
    bench.take();
    assert_eq!(rows(&bench), 1, "the call is still there for ben to read");
}

// ---- 10. The view `evidence`

/// Owners have a task about a call that everyone reads.
#[test]
fn a_hidden_task_does_not_show_in_the_evidence_of_what_it_is_about() {
    let bench = Bench::new(TASKS);
    bench.call("calls", "intro", "Vic: Hello.");
    bench.take();
    let call = item(&bench, "intro");
    let task =
        json!({ "do": "add", "title": "Fire whoever took this call", "about": [call], "audience": "owners" });
    bench.run("ann", "tasks", task).unwrap();
    assert!(bench.rows("ben", "select id from tasks").is_empty());
    let seen = bench.rows("ben", "select thing_id, item_id from evidence");
    assert!(seen.is_empty(), "ben sees that something hidden rests on the call: {seen:?}");
}

/// The same for the page and the snapshot that owners have.
#[test]
fn a_hidden_page_does_not_show_in_the_evidence_of_what_it_rests_on() {
    let on = "[modules]\nreading = true\npages = { model = 'inhouse', least_claims = 1, audiences = ['owners'] }\n";
    let models = "[models.inhouse]\nprovider = 'scripted'\naudiences = ['everyone', 'owners']\n";
    let bench = Bench::new(&format!("{models}{on}"));
    bench.call("calls", "one", "Vic: We need a big telescope.");
    bench.answer(|ask| {
        let Message::User(text) = &ask.messages[0] else { panic!() };
        if ask.system.contains("You write a page") {
            let cited = text.lines().find(|line| line.starts_with("claim_")).unwrap();
            let line = json!({ "section": "Where we stand", "text": "They want a telescope.", "cites": [&cited[..30]] });
            return Ok(said(&json!({ "lines": [line] })));
        }
        Ok(said(&json!({ "answers": [one("wants", "a telescope", "need a big telescope")] })))
    });
    bench.take();
    job(&bench, "pages").unwrap();
    assert_eq!(bench.rows("ann", "select text from page_lines").len(), 1);
    assert!(bench.rows("ben", "select text from page_lines").is_empty());
    let sql = "select thing_id, quote from evidence where thing_id not in (select id from claims)";
    let seen = bench.rows("ben", sql);
    assert!(seen.is_empty(), "ben sees what the owners' page rests on: {seen:?}");
}

/// A task everyone reads waits for one that only owners still do.
#[test]
fn whether_a_hidden_task_is_done_does_not_show() {
    let bench = Bench::new(TASKS);
    bench.call("calls", "intro", "Vic: Hello.");
    bench.take();
    let first = json!({ "do": "add", "title": "Sell to Fund", "about": [item(&bench, "intro")] });
    let first = bench.run("ann", "tasks", first).unwrap()["result"]["id"].clone();
    bench.run("ann", "tasks", json!({ "do": "add", "title": "Tell the staff", "after": [first] })).unwrap();
    let bench = bench.restart(&format!("{TASKS}{HIDE_INTRO}"));
    work(&bench);
    let seen = |bench: &Bench| bench.rows("ben", "select title, ready, after from tasks");
    assert_eq!(seen(&bench).len(), 1);
    let before = seen(&bench);
    bench.run("ann", "tasks", json!({ "do": "done", "id": first })).unwrap();
    assert_eq!(before, seen(&bench), "ben sees when the hidden one was done");
}

// ---- 11. A reading that goes on while the text is parsed anew

/// A program that parses its own items, and is upgraded while Fabula runs.
#[derive(Clone, Default)]
struct Program(Arc<AtomicBool>);

impl AdapterKind for Program {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            kind: "talks".into(),
            title: "x".into(),
            summary: "x".into(),
            document_version: 1,
            config_schema: json!({ "type": "object" }),
            secrets: vec![],
        }
    }
    fn build(&self, _: SourceSetup) -> Result<Box<dyn Adapter>, AdapterError> {
        Ok(Box::new(self.clone()))
    }
}

impl Adapter for Program {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError> {
        Ok(vec![])
    }
    fn streams(&mut self) -> Result<Vec<Stream>, AdapterError> {
        Ok(vec![Stream { name: "all".into(), title: None, changes: false, closed: false }])
    }
    fn read(&mut self, _: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError> {
        let body = Body::Text("raw".into());
        out.item(RawItem { id: "a".into(), body, changed_at: None, readers: Readers::AsConfigured })?;
        Ok(Coverage { everything: true })
    }
    fn normalize(&mut self, _: &str, _: &str, _: &[u8]) -> Result<Document, AdapterError> {
        let text = if self.0.load(Ordering::SeqCst) {
            "We need a big telescope."
        } else {
            "We need a big telescope. Our bank gave us up."
        };
        let document = json!({ "kind": "conversation", "channel": "call", "title": "Call",
            "segments": [{ "text": text, "speaker": 0 }],
            "parties": [{ "name": "Vic", "keys": [{ "kind": "email", "value": "vic@fund.test" }] }] });
        Ok(serde_json::from_value(document).unwrap())
    }
}

impl Module for Program {
    fn manifest(&self) -> Manifest {
        Manifest { id: "talks", about: "x", needs: &[], default_on: true }
    }
    fn install(&self, _: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        registry.adapter(self.clone());
        Ok(())
    }
}

/// The model reads. The upgraded program takes a line out of the same revision meanwhile, and the item waits to be read again.
#[test]
fn a_reading_of_what_a_better_parser_took_out_is_not_kept() {
    let folder = tempfile::tempdir().unwrap();
    for name in ["calls", "board"] {
        fs::create_dir(folder.path().join(name)).unwrap();
    }
    let (asked, wait_asked) = std::sync::mpsc::channel::<()>();
    let (go, wait_go) = std::sync::mpsc::channel::<()>();
    let mut first = true;
    let answers: Answers = Arc::new(Mutex::new(Box::new(move |_| {
        let mut value = "a telescope";
        if std::mem::take(&mut first) {
            asked.send(()).unwrap();
            wait_go.recv().unwrap();
            value = "a telescope, though their bank gave them up";
        }
        Ok(said(&json!({ "answers": [one("wants", value, "We need a big telescope.")] })))
    })));
    let model = Scripted { answers, asked: Arc::default() };
    let clock = Clock::fixed("2026-01-07T09:00:00Z".parse().unwrap());
    let program = Program::default();
    let mut all = modules(&model);
    all.push(Box::new(program.clone()));
    let text = format!(
        "{CONFIG}\n[sources.talks]\nadapter = 'talks'\naudience = 'everyone'\n[modules]\nreading = true\n"
    );
    let brain = Brain::open(Config::parse(&text, folder.path()).unwrap(), &all, clock.clone()).unwrap();
    let bench = Bench { brain, model, clock, folder };
    bench.brain.collect("talks", false, false, &Stop::default()).unwrap();
    bench.brain.engine().drain(Lane::Machine, &Stop::default()).unwrap();
    std::thread::scope(|scope| {
        let reading = scope.spawn(|| bench.brain.engine().drain(Lane::Model, &Stop::default()).unwrap());
        wait_asked.recv().unwrap();
        program.0.store(true, Ordering::SeqCst);
        // What `Engine::sync` writes when a program tells another version.
        let sql = "update step_state set state = 'waiting', tries = 0, due_at = ?1 where step = 'parse'";
        bench.brain.store.write(|tx| Ok(tx.execute(sql, [bench.clock.stamp()])?)).unwrap();
        bench.brain.engine().drain(Lane::Machine, &Stop::default()).unwrap();
        go.send(()).unwrap();
        reading.join().unwrap();
    });
    work(&bench);
    let lines = format!("{:?}", bench.rows("ben", "select text from lines"));
    assert!(!lines.contains("bank"), "{lines}");
    let seen = format!("{:?}", bench.rows("ben", "select value from claims"));
    assert!(!seen.contains("bank"), "it waited to be read again, and was not: {seen}");
}

/// The model is down for a day. The text loses a price, and an hour later gets one more line.
#[test]
fn what_a_model_wrote_of_an_older_text_does_not_come_back_with_an_edit() {
    let bench = Bench::new("[modules]\nreading = true\n");
    bench.call("calls", "one", "Vic: We need a big telescope. We pay nine million for it.");
    bench.answer(|_| {
        let value = "They need a big telescope and pay nine million";
        Ok(said(&json!({ "answers": [one("wants", value, "We need a big telescope.")] })))
    });
    bench.take();
    bench.answer(|_| Err(ModelError::Down("no answer".into())));
    let claims = |bench: &Bench| format!("{:?}", bench.rows("ben", "select value from claims"));
    assert!(claims(&bench).contains("nine million"));
    bench.call("calls", "one", "Vic: We need a big telescope.");
    bench.take();
    assert!(!claims(&bench).contains("nine million"), "gone with the words");
    bench.call("calls", "one", "Vic: We need a big telescope.\nBen: Fine.");
    bench.take();
    assert!(!claims(&bench).contains("nine million"), "ben reads {}", claims(&bench));
}

// ---- 12. A Slack channel that gets another name

#[test]
fn what_was_told_about_a_channel_outlives_its_name() {
    let name = Arc::new(Mutex::new("team"));
    let held = name.clone();
    let api = FakeApi::start(move |asked| {
        Told::json(&match asked.path.as_str() {
            "/conversations.list" => {
                let one = json!({ "id": "C1", "name": *held.lock().unwrap(), "is_member": true, "is_private": false });
                json!({ "ok": true, "channels": [one] })
            }
            "/users.info" => {
                json!({ "ok": true, "user": { "real_name": "Ann", "profile": { "email": "ann@acme.test" } } })
            }
            "/conversations.history" => {
                let said =
                    json!({ "ts": "1767520800.000100", "user": "UANN", "text": "We take the old dome." });
                json!({ "ok": true, "messages": [said] })
            }
            _ => json!({ "ok": true }),
        })
    });
    let config = format!(
        "{TASKS}[sources.chat]\nadapter = 'slack'\naudience = 'everyone'\nsecrets = {{ token = 'file:bot' }}\nconfig = {{ url = '{}' }}\n",
        api.url
    );
    let bench = Bench::with_files(&config, &[("bot", "xoxb")]);
    let collect = || {
        bench.brain.collect("chat", false, false, &Stop::default()).unwrap();
        work(&bench);
        bench.clock.advance(SignedDuration::from_hours(1));
    };
    collect();
    let day = bench.rows("ann", "select id from items where source = 'chat'")[0]["id"].clone();
    bench.run("ann", "tell", json!({ "text": "It was cheap.", "about": [day] })).unwrap();
    bench.run("ann", "tasks", json!({ "do": "add", "title": "Fetch the dome", "about": [day] })).unwrap();
    work(&bench);
    let count = |sql: &str| bench.rows("ann", sql).len();
    let all = || {
        (
            count("select id from items where source = 'chat'"),
            count("select id from claims"),
            count("select id from tasks"),
        )
    };
    assert_eq!(all(), (1, 1, 1));
    *name.lock().unwrap() = "domes";
    collect();
    collect();
    assert_eq!(all(), (1, 1, 1), "the day, what was told about it, and the task");
}

// ---- 13. Google Calendar

/// Only Ben's calendar is read. Ann of the same company hosts, and marked the meeting as private, which his copy does not say.
#[test]
fn a_host_of_ours_whose_calendar_is_not_read_may_have_marked_it_as_private() {
    let api = FakeApi::start(move |asked| {
        if asked.path == "/token" {
            return Told::json(&json!({ "access_token": "t", "expires_in": 3600 }));
        }
        let event = json!({ "id": "m1", "status": "confirmed", "updated": "2026-01-02T00:00:00Z", "summary": "Interview",
            "start": { "dateTime": "2026-01-07T10:00:00Z" }, "end": { "dateTime": "2026-01-07T10:30:00Z" },
            "organizer": { "email": "ann@acme.test" },
            "attendees": [{ "email": "ann@acme.test" }, { "email": "ben@acme.test" }] });
        Told::json(&json!({ "updated": "2026-01-03T00:00:00Z", "items": [event] }))
    });
    let config = format!(
        "[sources.cal]\nadapter = 'google_calendar'\naudience = 'everyone'\n\
         secrets = {{ client_id = 'file:key', client_secret = 'file:key', refresh_token = 'file:key' }}\n\
         config = {{ users = ['ben@acme.test'], url = '{0}', token_url = '{0}/token', read_by = 'audience' }}\n",
        api.url
    );
    let bench = Bench::with_files(&config, &[("key", "good")]);
    bench.brain.collect("cal", false, false, &Stop::default()).unwrap();
    work(&bench);
    let seen = |who: &str| bench.rows(who, "select title from items where source = 'cal'").len();
    assert_eq!((seen("ben"), seen("helper")), (1, 0), "who was asked to it, and who was not");
}

// ---- 14. A task on its way to GitHub

/// Between two turns of the sync, what the task is about is made private.
#[test]
fn a_task_about_what_was_hidden_does_not_go_to_github() {
    let api = FakeApi::start(|asked| {
        Told::json(&match asked.body.is_empty() {
            true => json!([]),
            false => json!({ "number": 7, "title": "x", "state": "open", "html_url": "https://hub.test/7" }),
        })
    });
    let settings =
        format!("[modules.tasks.github]\ntoken = 'file:key'\nrepos = ['acme/app']\nurl = '{}'\n", api.url);
    let bench = Bench::with_files(&settings, &[("key", "k")]);
    bench.call("calls", "intro", "Vic: We want to buy Acme.");
    bench.take();
    let task = json!({ "do": "add", "title": "Answer the offer of four million", "about": [item(&bench, "intro")],
                       "repo": "acme/app" });
    bench.run("ann", "tasks", task).unwrap();
    let bench = bench.restart(&format!("{settings}{HIDE_INTRO}"));
    work(&bench);
    assert!(bench.rows("ben", "select title from tasks").is_empty());
    job(&bench, "github_tasks").unwrap();
    let sent: Vec<String> = api.asked().into_iter().map(|asked| asked.body).collect();
    assert!(!sent.concat().contains("four million"), "GitHub was told {sent:?}");
}
