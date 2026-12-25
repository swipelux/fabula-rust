//! What a second review found, and must not come back.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;
use std::sync::{Arc, Mutex};

use bench::{Answers, Bench, CONFIG, Scripted, modules, one, said};
use fabula_core::model::{Message, ModelError};
use fabula_core::steps::{Lane, OnChange};
use fabula_core::{Brain, Clock, Config, Done, ItemRef, Result, Step, Stop, Store};
use fabula_testkit::{FakeApi, Told};
use jiff::SignedDuration;
use serde_json::{Value, json};
use tempfile::TempDir;

const INVESTORS: &str = "[[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n";
/// The CRM says who is an investor. Its records are for owners.
const CRM: &str = "[sources.deals]\nadapter = 'folder'\naudience = 'owners'\nconfig = { path = 'deals' }\n";
const BY_RECORD: &str =
    "[[modules.labels.rules]]\nlabel = 'investor'\nsource = 'deals'\nfield = 'kind'\nis = ['investor']\n";

fn with(more: &str, folders: &[&str], files: &[(&str, &str)]) -> Bench {
    let folder = tempfile::tempdir().unwrap();
    for name in [&["calls", "board"], folders].concat() {
        fs::create_dir_all(folder.path().join(name)).unwrap();
    }
    for (name, text) in files {
        fs::write(folder.path().join(name), text).unwrap();
    }
    let nothing: Answers = Arc::new(Mutex::new(Box::new(|_| Ok(said(&json!({ "answers": [] }))))));
    let model = Scripted { answers: nothing, asked: Arc::default() };
    let clock = Clock::fixed("2026-01-07T09:00:00Z".parse().unwrap());
    let brain = open(more, &folder, &model, &clock);
    Bench { brain, model, clock, folder }
}

fn open(more: &str, folder: &TempDir, model: &Scripted, clock: &Clock) -> Brain {
    let config = Config::parse(&format!("{CONFIG}\n{more}"), folder.path()).unwrap();
    Brain::open(config, &modules(model), clock.clone()).unwrap()
}

fn record(bench: &Bench, fields: &Value) {
    let document = json!({ "kind": "record", "channel": "crm", "title": "Fund", "at": "2025-12-01T00:00:00Z",
                           "parties": [{ "organisation": { "keys": [{ "kind": "domain", "value": "fund.test" }] } }],
                           "fields": fields });
    fs::write(bench.folder.path().join("deals/fund.json"), document.to_string()).unwrap();
}

fn take(bench: &Bench, source: &str) {
    bench.brain.collect(source, false, true, &Stop::default()).unwrap();
    bench.brain.work(&Stop::default()).unwrap();
}

fn titles(bench: &Bench, who: &str) -> Vec<Value> {
    bench.rows(who, "select title from items where source <> 'fabula' order by title")
}

fn job(bench: &Bench, name: &str) -> Result<String> {
    let job = bench.brain.registry.jobs.iter().find(|job| job.name() == name).unwrap().clone();
    bench.brain.run_job(&*job, &Stop::default())
}

// ---- 5. Labels

#[test]
fn control_a_record_that_is_labelled_first_holds_the_companys_calls() {
    let bench = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"), &["deals"], &[]);
    record(&bench, &json!({ "kind": "investor" }));
    take(&bench, "deals");
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    take(&bench, "calls");
    assert_eq!((titles(&bench, "ann").len(), titles(&bench, "ben").len()), (2, 0));
}

/// The start of a key without its end is masked in its own text, and not to the end of the JSON, which would break the record.
#[test]
fn a_cut_off_key_in_a_record_does_not_break_it() {
    let bench = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"), &["deals"], &[]);
    record(&bench, &json!({ "a_note": "-----BEGIN PRIVATE KEY-----\nMIIabc", "kind": "investor" }));
    take(&bench, "deals");
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    take(&bench, "calls");
    assert_eq!((titles(&bench, "ann").len(), titles(&bench, "ben").len()), (2, 0));
    assert!(!format!("{:?}", bench.rows("ann", "select fields from items")).contains("MIIabc"));
}

/// The record that would give the label cannot be worked through.
#[test]
fn a_record_whose_label_step_failed_does_not_open_the_companys_calls() {
    let bench = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"), &["deals"], &[]);
    record(&bench, &json!({ "kind": "investor" }));
    take(&bench, "deals");
    let sql = "update step_state set state = 'stuck' where step = 'label'; delete from entity_label";
    bench.brain.store.write(|tx| Ok(tx.execute_batch(sql)?)).unwrap();
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    fs::write(bench.folder.path().join("calls/note.md"), "Nobody from outside took part.").unwrap();
    take(&bench, "calls");
    assert_eq!(titles(&bench, "ben").len(), 1, "the note names no company, so it need not wait");
    bench.brain.engine().retry("label").unwrap();
    bench.brain.work(&Stop::default()).unwrap();
    assert_eq!((titles(&bench, "ann").len(), titles(&bench, "ben").len()), (3, 1));
}

/// The first start: the mailbox or the calls are read before the CRM is, or the CRM cannot be read at all.
#[test]
fn before_the_source_that_gives_labels_was_ever_read_nothing_shows() {
    let bench = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"), &["deals"], &[]);
    record(&bench, &json!({ "kind": "investor" }));
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    take(&bench, "calls");
    assert!(titles(&bench, "ben").is_empty(), "ben reads {:?}", titles(&bench, "ben"));
}

/// The label step as it is, looking between its items at what Ben sees.
struct Watched<'a> {
    step: Arc<dyn Step>,
    look: Box<dyn Fn() -> usize + Send + Sync + 'a>,
    most: Arc<Mutex<usize>>,
}

impl Step for Watched<'_> {
    fn name(&self) -> &str {
        self.step.name()
    }
    fn after(&self) -> &str {
        self.step.after()
    }
    fn lane(&self) -> Lane {
        self.step.lane()
    }
    fn made_with(&self, source: &str) -> String {
        self.step.made_with(source)
    }
    fn on_change(&self) -> OnChange {
        self.step.on_change()
    }
    fn minds_audience(&self) -> bool {
        self.step.minds_audience()
    }
    fn decides_audience(&self) -> bool {
        self.step.decides_audience()
    }
    fn labels_from(&self) -> Vec<String> {
        self.step.labels_from()
    }
    fn run(&self, store: &Store, item: &ItemRef) -> Result<Done> {
        let seen = (self.look)();
        let mut most = self.most.lock().unwrap();
        *most = seen.max(*most);
        self.step.run(store, item)
    }
}

/// The rule is new. All is held at the start; then each item is let go when its own step is done, while the record that gives the label
/// still waits, as the newest go first.
#[test]
fn while_labels_are_put_on_anew_nothing_shows_that_will_be_held() {
    let bench = with(CRM, &["deals"], &[]);
    record(&bench, &json!({ "kind": "investor" }));
    for place in 0..101 {
        bench.call("calls", &format!("terms{place:03}"), "Vic: Our terms are secret.");
    }
    take(&bench, "deals");
    take(&bench, "calls");
    let Bench { brain, model, clock, folder } = bench;
    drop(brain);
    let brain = Arc::new(open(&format!("{CRM}{INVESTORS}{BY_RECORD}"), &folder, &model, &clock));
    let ben = fabula_core::Who::named(&brain.config, "ben").unwrap();
    let count = || brain.reader(&ben).unwrap().query("select id from items", &[], 500).unwrap().rows.len();
    assert_eq!(count(), 0, "held at the start");
    let step = brain.registry.steps.iter().find(|step| step.name() == "label").unwrap().clone();
    let most = Arc::new(Mutex::new(0));
    // The step must live as long as the program: a leak of the test's own.
    let held = Box::leak(Box::new((brain.clone(), ben.clone())));
    let look = || held.0.reader(&held.1).unwrap().query("select id from items", &[], 500).unwrap().rows.len();
    let watched: Vec<Arc<dyn Step>> =
        vec![Arc::new(Watched { step, look: Box::new(look), most: most.clone() })];
    let engine = fabula_core::steps::Engine { store: &brain.store, config: &brain.config, steps: &watched };
    engine.drain(Lane::Machine, &Stop::default()).unwrap();
    assert_eq!(count(), 0, "held when all are done");
    assert_eq!(*most.lock().unwrap(), 0, "calls that ben could read on the way");
}

// ---- 3. What is told about something

const HIDE_INTRO: &str = "[[visibility.rules]]\nwhen = { title_words = ['intro'] }\naudience = 'owners'\n";

#[test]
fn a_note_goes_with_what_it_is_about() {
    let bench = Bench::new("[modules]\ntasks = true\n");
    bench.call("calls", "intro", "Vic: We want to buy Acme.");
    bench.take();
    let intro = bench.rows("ann", "select id from items where title = 'intro'")[0]["id"].clone();
    bench
        .run("ann", "tell", json!({ "text": "Fund offered four million for us.", "about": [intro] }))
        .unwrap();
    bench.brain.work(&Stop::default()).unwrap();
    // The call is made private.
    let bench = bench.restart(&format!("[modules]\ntasks = true\n{HIDE_INTRO}"));
    bench.brain.work(&Stop::default()).unwrap();
    assert!(titles(&bench, "ben").is_empty());
    assert!(bench.rows("ben", "select value from claims").is_empty(), "the claim is gone");
    let found = bench.run("ben", "search", json!({ "words": "million" })).unwrap()["result"].clone();
    assert_eq!(found, json!([]), "ben still finds the words of the claim");
}

/// The other way round: owners may read what everyone may, so a note for them can be about it.
#[test]
fn a_note_for_few_can_be_about_what_everyone_reads() {
    let bench = Bench::new("");
    bench.call("calls", "intro", "Vic: We want to buy Acme.");
    bench.take();
    let intro = bench.rows("ann", "select id from items where title = 'intro'")[0]["id"].clone();
    let told = json!({ "text": "Fund offered four million for us.", "about": [intro], "audience": "owners" });
    bench.run("ann", "tell", told).unwrap();
    bench.brain.work(&Stop::default()).unwrap();
    let words = |who: &str| {
        bench.run(who, "search", json!({ "words": "million" })).unwrap()["result"].as_array().unwrap().len()
    };
    assert_eq!((words("ann"), words("ben")), (1, 0));
}

#[test]
fn a_task_goes_with_what_it_is_about() {
    let bench = Bench::new("[modules]\ntasks = true\n");
    bench.call("calls", "intro", "Vic: We want to buy Acme.");
    bench.take();
    let intro = bench.rows("ann", "select id from items where title = 'intro'")[0]["id"].clone();
    let task = json!({ "do": "add", "title": "Answer the offer of four million", "about": [intro] });
    bench.run("ann", "tasks", task).unwrap();
    let bench = bench.restart(&format!("[modules]\ntasks = true\n{HIDE_INTRO}"));
    let seen = bench.rows("ben", "select title, about from tasks");
    assert!(seen.is_empty(), "ben reads {seen:?}");
}

// ---- 7. Claims and pages from an older text

/// The model saw a price, the price was taken out and the text opened to all. It is not read again: the model is down, or the step
/// passes it over, as nobody from outside is named any more.
#[test]
fn a_reading_of_an_older_text_is_not_shown_to_the_readers_of_the_new_one() {
    let read = [false, true].map(|passed_over| (passed_over, older_text(passed_over)));
    assert_eq!(
        read,
        [(false, false), (true, false)],
        "whether ben reads the price: model down, item passed over"
    );
}

fn older_text(passed_over: bool) -> bool {
    let rule = "[modules]\nreading = true\n[[visibility.rules]]\nwhen = { title_words = ['confidential'] }\naudience = 'owners'\n";
    let models = "[models.inhouse]\nprovider = 'scripted'\naudiences = ['everyone', 'owners']\n";
    let bench =
        Bench::new(&format!("{models}{}", rule.replace("reading = true", "reading = { model = 'inhouse' }")));
    bench.call("calls", "confidential", "Vic: We need a big telescope. We pay nine million for it.");
    bench.answer(|_| {
        let value = "They need a big telescope and pay nine million";
        Ok(said(&json!({ "answers": [one("wants", value, "We need a big telescope.")] })))
    });
    bench.take();
    assert_eq!(bench.rows("ann", "select value from claims").len(), 1);
    assert!(bench.rows("ben", "select value from claims").is_empty());
    if !passed_over {
        bench.answer(|_| Err(ModelError::Down("no answer".into())));
    }
    let file = bench.folder.path().join("calls/confidential.md");
    let text = fs::read_to_string(&file).unwrap();
    let text = text.replace("title: confidential", "title: open").replace(" We pay nine million for it.", "");
    let text = if passed_over { text.replace(", Vic Reed <vic@fund.test>", "") } else { text };
    fs::write(&file, text).unwrap();
    bench.take();
    assert_eq!(titles(&bench, "ben").len(), 1);
    format!("{:?}", bench.rows("ben", "select value from claims")).contains("nine million")
}

/// The writer is told the name most items give. The items that gave it are hidden; the page rests on the claims alone.
#[test]
fn a_page_does_not_keep_a_name_that_only_hidden_items_give() {
    let on = "[modules]\nreading = true\npages = { model = 'reader', least_claims = 1 }\n";
    let bench = Bench::new(on);
    let call = |name: &str, who: &str, words: &str| {
        let text = format!(
            "---\ntitle: {name}\ndate: 2026-01-02\nparticipants: Ben Low <ben@acme.test>, {who} <vic@gmail.com>\n---\nVic: {words}"
        );
        fs::write(bench.folder.path().join(format!("calls/{name}.md")), text).unwrap();
    };
    call("one", "Vic", "We need a big telescope.");
    for name in ["intro two", "intro three"] {
        call(name, "Vic secret buyer of Acme", "Hello there.");
    }
    bench.answer(|ask| {
        let Message::User(text) = &ask.messages[0] else { panic!() };
        if ask.system.contains("You write a page") {
            let named = text.lines().find_map(|line| line.strip_prefix("The page is about the ")).unwrap();
            let cited = text.lines().find(|line| line.starts_with("claim_")).unwrap();
            let line = json!({ "section": "Where we stand", "text": format!("This {named} They want a telescope."), "cites": [&cited[..30]] });
            return Ok(said(&json!({ "lines": [line] })));
        }
        let found = text.contains("big telescope");
        let all = if found { vec![one("wants", "a telescope", "need a big telescope")] } else { vec![] };
        Ok(said(&json!({ "answers": all })))
    });
    bench.take();
    job(&bench, "pages").unwrap();
    let lines = |bench: &Bench| format!("{:?}", bench.rows("ben", "select text from page_lines"));
    assert!(lines(&bench).contains("secret buyer"), "{}", lines(&bench));
    let bench = bench.restart(&format!("{on}{HIDE_INTRO}"));
    assert_eq!(titles(&bench, "ben").len(), 1);
    assert!(!lines(&bench).contains("secret buyer"), "ben reads {}", lines(&bench));
}

// ---- 8 and 9. Numbers and refusals

/// A task's id is a hash of its title, its time and how many tasks there are. Whoever made it knows the first two.
#[test]
fn the_id_of_ones_own_task_does_not_count_the_hidden_ones() {
    let bench = Bench::new("[modules]\ntasks = true\n");
    for place in 0..7 {
        let task = json!({ "do": "add", "title": format!("Sale {place}"), "audience": "owners" });
        bench.run("ann", "tasks", task).unwrap();
    }
    bench.run("ben", "tasks", json!({ "do": "add", "title": "Mine" })).unwrap();
    let mine = bench.rows("ben", "select id, title, made_at from tasks");
    assert_eq!(mine.len(), 1);
    let made_at = mine[0]["made_at"].as_str().unwrap();
    let count = (0..1_000).find(|count: &i32| {
        json!(fabula_core::id::make("task", &["Mine", made_at, &count.to_string()])) == mine[0]["id"]
    });
    assert_eq!(count, None, "ben counts the tasks that were there before his");
}

/// A name too long for LIKE fails on the first row it is tried on, hidden or not.
#[test]
fn find_answers_the_same_whether_something_is_hidden_or_not() {
    let answer = |hidden: bool| {
        let bench = Bench::new("");
        for place in 0..if hidden { 300 } else { 0 } {
            bench.call("board", &format!("secret{place:03}"), "Vic: We want to buy Acme.");
        }
        bench.take();
        bench.brain.store.tidy().unwrap();
        let found = bench.run("ben", "find", json!({ "name": "x".repeat(60_000) }));
        format!("{:?}", found.map_err(|error| error.to_string()))
    };
    assert_eq!(answer(false), answer(true));
}

// ---- Snapshots

/// A measure that gives a company several rows: the first row's value is kept, with the last row's evidence.
#[test]
fn a_row_of_a_snapshot_rests_on_what_showed_it() {
    let pack = "[[measures]]\nid = 'needs'\nabout = 'x'\nquery = \"select entity_id as key, value, id as rests_on from claims where topic = 'wants' order by value desc\"";
    let on = "[modules]\nreading = true\nsnapshot = true\n";
    let folder = tempfile::tempdir().unwrap();
    for name in ["calls", "board", "packs/ours"] {
        fs::create_dir_all(folder.path().join(name)).unwrap();
    }
    fs::write(folder.path().join("packs/ours/a.toml"), pack).unwrap();
    let nothing: Answers = Arc::new(Mutex::new(Box::new(|_| Ok(said(&json!({ "answers": [] }))))));
    let model = Scripted { answers: nothing, asked: Arc::default() };
    let clock = Clock::fixed("2026-01-07T09:00:00Z".parse().unwrap());
    let config = CONFIG.replace("packs = [\"base\"]", "packs = [\"base\", \"ours\"]");
    let config = Config::parse(&format!("{config}\n{on}"), folder.path()).unwrap();
    let brain = Brain::open(config, &modules(&model), clock.clone()).unwrap();
    let bench = Bench { brain, model, clock, folder };
    bench.answer(|ask| {
        let Message::User(text) = &ask.messages[0] else { panic!() };
        let wish =
            if text.contains("nearly bankrupt") { "we are nearly bankrupt" } else { "a big telescope" };
        Ok(said(&json!({ "answers": [one("wants", wish, wish)] })))
    });
    bench.call("calls", "one", "Vic: Now a big telescope.");
    bench.call("calls", "three", "Vic: Sadly we are nearly bankrupt.");
    bench.take();
    // Only one of the two could be kept, and it would rest on what showed the other.
    let error = job(&bench, "snapshot").unwrap_err().to_string();
    assert!(error.contains("two rows have the key"), "{error}");
}

// ---- Alerts

/// What a step says of its failure goes to the webhook, and may hold a value it stumbled over.
#[test]
fn an_alert_holds_no_text_of_the_company() {
    let api = FakeApi::start(|_| Told::json(&json!({ "ok": true })));
    let url = api.url.clone();
    let bench = with("[modules.alerts]\nwebhook = 'file:hook'\nafter_minutes = 0\n", &[], &[("hook", &url)]);
    let text = json!({ "channel": "doc", "kind": "The bank said no to Fund", "segments": [] });
    fs::write(bench.folder.path().join("board/a.json"), text.to_string()).unwrap();
    for _ in 0..4 {
        take(&bench, "board");
        bench.clock.advance(SignedDuration::from_mins(11));
    }
    job(&bench, "alerts").unwrap();
    bench.clock.advance(SignedDuration::from_mins(11));
    job(&bench, "alerts").unwrap();
    let told: Vec<String> = api.asked().into_iter().map(|asked| asked.body).collect();
    assert!(told.iter().any(|body| body.contains("parse failed three times")), "{told:?}");
    assert!(!told.concat().contains("The bank said no"), "{told:?}");
}

// ---- 5 again. The same revision, parsed anew

/// A source whose parser gets better: the second version finds who took part, and what they said.
#[derive(Clone)]
struct Better(u32);

impl fabula_core::registry::AdapterKind for Better {
    fn info(&self) -> fabula_core::protocol::AdapterInfo {
        fabula_core::protocol::AdapterInfo {
            kind: "better".into(),
            title: "x".into(),
            summary: "x".into(),
            document_version: self.0,
            config_schema: json!({ "type": "object" }),
            secrets: vec![],
        }
    }
    fn build(
        &self,
        _: fabula_core::registry::SourceSetup,
    ) -> std::result::Result<Box<dyn fabula_core::protocol::Adapter>, fabula_core::protocol::AdapterError>
    {
        Ok(Box::new(self.clone()))
    }
}

impl fabula_core::protocol::Adapter for Better {
    fn check(
        &mut self,
    ) -> std::result::Result<Vec<fabula_core::protocol::Check>, fabula_core::protocol::AdapterError> {
        Ok(vec![])
    }
    fn streams(
        &mut self,
    ) -> std::result::Result<Vec<fabula_core::protocol::Stream>, fabula_core::protocol::AdapterError> {
        Ok(vec![fabula_core::protocol::Stream {
            name: "all".into(),
            title: None,
            changes: false,
            closed: false,
        }])
    }
    fn read(
        &mut self,
        _: &fabula_core::protocol::ReadRequest,
        out: &mut dyn fabula_core::protocol::Out,
    ) -> std::result::Result<fabula_core::protocol::Coverage, fabula_core::protocol::AdapterError> {
        out.item(fabula_core::protocol::RawItem {
            id: "a".into(),
            body: fabula_core::protocol::Body::Text("raw".into()),
            changed_at: None,
            readers: fabula_core::protocol::Readers::AsConfigured,
        })?;
        Ok(fabula_core::protocol::Coverage { everything: true })
    }
    fn normalize(
        &mut self,
        _: &str,
        _: &str,
        _: &[u8],
    ) -> std::result::Result<fabula_core::protocol::Document, fabula_core::protocol::AdapterError> {
        let whole = json!({ "channel": "call", "title": "Call", "segments": [{ "text": "Our terms are secret." }],
                            "parties": [{ "name": "Vic", "keys": [{ "kind": "email", "value": "vic@fund.test" }] }] });
        let poor = json!({ "channel": "call", "title": "Call", "segments": [{ "text": "(not readable)" }] });
        Ok(serde_json::from_value(if self.0 > 1 { whole } else { poor }).unwrap())
    }
}

struct BetterModule(u32);

impl fabula_core::Module for BetterModule {
    fn manifest(&self) -> fabula_core::Manifest {
        fabula_core::Manifest { id: "better", about: "x", needs: &[], default_on: true }
    }
    fn install(&self, _: &fabula_core::Setup<'_>, registry: &mut fabula_core::Registry) -> Result<()> {
        registry.adapter(Better(self.0));
        Ok(())
    }
}

#[test]
fn what_a_better_parser_finds_waits_for_its_label_too() {
    let folder = tempfile::tempdir().unwrap();
    for name in ["calls", "board"] {
        fs::create_dir(folder.path().join(name)).unwrap();
    }
    let nothing: Answers = Arc::new(Mutex::new(Box::new(|_| Ok(said(&json!({ "answers": [] }))))));
    let model = Scripted { answers: nothing, asked: Arc::default() };
    let clock = Clock::fixed("2026-01-07T09:00:00Z".parse().unwrap());
    let start = |version: u32| {
        let text = format!(
            "{CONFIG}\n[sources.feed]\nadapter = 'better'\naudience = 'everyone'\n[modules]\nlabels = {{ list = {{ investor = ['domain:fund.test'] }} }}\n{INVESTORS}"
        );
        let mut all = modules(&model);
        all.push(Box::new(BetterModule(version)));
        Brain::open(Config::parse(&text, folder.path()).unwrap(), &all, clock.clone()).unwrap()
    };
    let brain = start(1);
    brain.collect("feed", false, false, &Stop::default()).unwrap();
    brain.work(&Stop::default()).unwrap();
    drop(brain);
    let brain = Arc::new(start(2));
    let ben = fabula_core::Who::named(&brain.config, "ben").unwrap();
    let secret = |brain: &Brain| {
        let rows = brain.reader(&ben).unwrap().query("select text from lines", &[], 9).unwrap().rows;
        usize::from(format!("{rows:?}").contains("secret"))
    };
    // All the steps as they are; what Ben sees is looked at when the label's turn comes.
    let most = Arc::new(Mutex::new(0));
    let held = Box::leak(Box::new((brain.clone(), ben.clone())));
    let steps: Vec<Arc<dyn Step>> = brain
        .registry
        .steps
        .iter()
        .map(|step| -> Arc<dyn Step> {
            if step.name() != "label" {
                return step.clone();
            }
            let look = || {
                let rows =
                    held.0.reader(&held.1).unwrap().query("select text from lines", &[], 9).unwrap().rows;
                usize::from(format!("{rows:?}").contains("secret"))
            };
            Arc::new(Watched { step: step.clone(), look: Box::new(look), most: most.clone() })
        })
        .collect();
    let engine = fabula_core::steps::Engine { store: &brain.store, config: &brain.config, steps: &steps };
    engine.drain(Lane::Machine, &Stop::default()).unwrap();
    assert_eq!(secret(&brain), 0, "held in the end");
    assert_eq!(*most.lock().unwrap(), 0, "ben could read it between the parser and the label");
}

// ---- 7 again. A page whose source changed while it was written

#[test]
fn a_page_is_not_kept_when_what_its_writer_saw_was_taken_out_meanwhile() {
    let bench = Bench::new("[modules]\nreading = true\npages = { model = 'reader', least_claims = 1 }\n");
    bench.call("calls", "one", "Vic: We are nearly bankrupt.");
    bench.answer(|_| Ok(said(&json!({ "answers": [one("wants", "help", "We are nearly bankrupt")] }))));
    bench.take();
    let (asked, wait_asked) = std::sync::mpsc::channel::<()>();
    let (go, wait_go) = std::sync::mpsc::channel::<()>();
    bench.answer(move |ask| {
        let Message::User(text) = &ask.messages[0] else { panic!() };
        asked.send(()).unwrap();
        wait_go.recv().unwrap();
        let cited = text.lines().find(|line| line.starts_with("claim_")).unwrap();
        let line = json!({ "section": "Where we stand", "text": "They are nearly bankrupt.", "cites": [&cited[..30]] });
        Ok(said(&json!({ "lines": [line] })))
    });
    std::thread::scope(|scope| {
        let writing = scope.spawn(|| job(&bench, "pages").unwrap());
        wait_asked.recv().unwrap();
        bench.call("calls", "one", "Vic: We are doing very well.");
        bench.brain.collect("calls", false, false, &Stop::default()).unwrap();
        let steps: Vec<_> =
            bench.brain.registry.steps.iter().filter(|step| step.name() == "parse").cloned().collect();
        let engine = fabula_core::steps::Engine {
            store: &bench.brain.store,
            config: &bench.brain.config,
            steps: &steps,
        };
        engine.drain(Lane::Machine, &Stop::default()).unwrap();
        assert!(bench.rows("ben", "select id from claims").is_empty(), "the claim is gone");
        go.send(()).unwrap();
        writing.join().unwrap();
    });
    // The text is read again and says nothing: the company has too few claims for a page, so the old one is never written anew.
    bench.answer(|_| Ok(said(&json!({ "answers": [] }))));
    bench.brain.work(&Stop::default()).unwrap();
    bench.clock.advance(SignedDuration::from_hours(48));
    let seen = format!("{:?}", bench.rows("ben", "select text from page_lines"));
    assert!(!seen.contains("bankrupt"), "two days later ben reads {seen}");
}

// ---- A hidden record whose fields are no JSON any more

#[test]
fn a_hidden_record_that_is_broken_does_not_show_in_what_others_get() {
    let pack = "[[same]]\nid = 'country'\nask = 'Where?'\nplaces = ['deals.country', 'bills.country']\n";
    let answer = |broken: bool| {
        let folder = tempfile::tempdir().unwrap();
        for name in ["calls", "board", "deals", "bills", "packs/ours"] {
            fs::create_dir_all(folder.path().join(name)).unwrap();
        }
        fs::write(folder.path().join("packs/ours/a.toml"), pack).unwrap();
        let nothing: Answers = Arc::new(Mutex::new(Box::new(|_| Ok(said(&json!({ "answers": [] }))))));
        let model = Scripted { answers: nothing, asked: Arc::default() };
        let clock = Clock::fixed("2026-01-07T09:00:00Z".parse().unwrap());
        let more = format!("{CRM}{}[modules]\nconflicts = true\n", CRM.replace("deals", "bills"));
        let config = CONFIG.replace("packs = [\"base\"]", "packs = [\"base\", \"ours\"]");
        let config = Config::parse(&format!("{config}\n{more}"), folder.path()).unwrap();
        let brain = Brain::open(config, &modules(&model), clock.clone()).unwrap();
        let bench = Bench { brain, model, clock, folder };
        let note = if broken { "-----BEGIN PRIVATE KEY-----\nabc" } else { "abc" };
        record(&bench, &json!({ "a_note": note, "country": "Peru" }));
        take(&bench, "deals");
        let ask = |who: &str| {
            format!("{:?}", bench.run(who, "conflicts", json!({})).map_err(|error| error.to_string()))
        };
        ask("ben")
    };
    assert_eq!(answer(false), answer(true));
}
