//! Third review: labels that decide who may read, and the threads that put them on. A test that fails here is a finding.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bench::{Answers, Bench, CONFIG, Scripted, modules, said};
use fabula_core::protocol::{
    Adapter, AdapterError, AdapterInfo, Body, Check, Coverage, Document, ItemFailure, Out, RawItem,
    ReadRequest, Readers, Stream,
};
use fabula_core::registry::{AdapterKind, SourceSetup};
use fabula_core::rusqlite::params;
use fabula_core::status::Status;
use fabula_core::steps::{self, Engine, Lane, OnChange};
use fabula_core::{
    Brain, Clock, Config, Done, ItemRef, Manifest, Module, Registry, Result, Setup, Step, Stop, Store, Who,
    collect,
};
use serde_json::{Value, json};
use tempfile::TempDir;

// ---- A CRM with a stream for companies and one for contacts, as the `http` and `sql` adapters have them

#[derive(Default)]
struct Crm {
    contacts: Vec<(String, Value)>,
    companies: Vec<(String, Value)>,
    /// The companies cannot be read now.
    refuses: bool,
    /// This record alone cannot be read.
    broken: Option<String>,
    /// The companies are read once this says so.
    gate: Option<Receiver<()>>,
}

#[derive(Clone, Default)]
struct Feed(Arc<Mutex<Crm>>);

impl AdapterKind for Feed {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            kind: "feed".into(),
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

impl Adapter for Feed {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError> {
        Ok(vec![])
    }
    fn streams(&mut self) -> Result<Vec<Stream>, AdapterError> {
        Ok(["contacts", "companies"]
            .map(|name| Stream { name: name.into(), title: None, changes: false, closed: false })
            .into())
    }
    fn read(&mut self, ask: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError> {
        let companies = ask.stream == "companies";
        let gate = if companies { self.0.lock().unwrap().gate.take() } else { None };
        if let Some(gate) = gate {
            gate.recv().unwrap();
        }
        let crm = self.0.lock().unwrap();
        if companies && crm.refuses {
            return Err(AdapterError::transient("the CRM is busy"));
        }
        for (id, document) in if companies { &crm.companies } else { &crm.contacts } {
            if crm.broken.as_ref() == Some(id) {
                let error = AdapterError::permanent("the CRM answered 500 for this one");
                out.failed(ItemFailure { id: Some(id.clone()), error })?;
                continue;
            }
            let body = Body::Json(document.clone());
            out.item(RawItem { id: id.clone(), body, changed_at: None, readers: Readers::AsConfigured })?;
        }
        Ok(Coverage { everything: true })
    }
    fn normalize(&mut self, _: &str, _: &str, raw: &[u8]) -> Result<Document, AdapterError> {
        serde_json::from_slice(raw).map_err(|error| AdapterError::permanent(error.to_string()))
    }
}

struct FeedModule(Feed);

impl Module for FeedModule {
    fn manifest(&self) -> Manifest {
        Manifest { id: "feed", about: "x", needs: &[], default_on: true }
    }
    fn install(&self, _: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        registry.adapter(self.0.clone());
        Ok(())
    }
}

const CRM: &str = "[sources.crm]\nadapter = 'feed'\naudience = 'owners'\n";
const INVESTORS: &str = "[[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n";
const BY_RECORD: &str =
    "[[modules.labels.rules]]\nlabel = 'investor'\nsource = 'crm'\nfield = 'kind'\nis = ['investor']\n";

fn company(name: &str, domain: &str, more: &[(&str, &str)], fields: &Value) -> Value {
    let first = [("domain", domain)];
    let keys = first.iter().chain(more).map(|(kind, value)| json!({ "kind": kind, "value": value }));
    json!({ "kind": "record", "channel": "crm", "title": name, "at": "2025-12-01T00:00:00Z",
            "parties": [{ "organisation": { "keys": keys.collect::<Vec<_>>() } }], "fields": fields })
}

fn investor() -> (String, Value) {
    ("fund".into(), company("Fund", "fund.test", &[], &json!({ "kind": "investor" })))
}

fn start(more: &str, folder: &TempDir, model: &Scripted, clock: &Clock, feed: &Feed) -> Brain {
    let mut all = modules(model);
    all.push(Box::new(FeedModule(feed.clone())));
    let config = Config::parse(&format!("{CONFIG}\n{more}"), folder.path()).unwrap();
    Brain::open(config, &all, clock.clone()).unwrap()
}

fn with(more: &str) -> (Bench, Feed) {
    let folder = tempfile::tempdir().unwrap();
    for name in ["calls", "board"] {
        fs::create_dir(folder.path().join(name)).unwrap();
    }
    let nothing: Answers = Arc::new(Mutex::new(Box::new(|_| Ok(said(&json!({ "answers": [] }))))));
    let model = Scripted { answers: nothing, asked: Arc::default() };
    let clock = Clock::fixed("2026-01-07T09:00:00Z".parse().unwrap());
    let feed = Feed::default();
    let brain = start(more, &folder, &model, &clock, &feed);
    (Bench { brain, model, clock, folder }, feed)
}

fn again(bench: Bench, more: &str, feed: &Feed) -> Bench {
    let Bench { brain, model, clock, folder } = bench;
    drop(brain);
    let brain = start(more, &folder, &model, &clock, feed);
    Bench { brain, model, clock, folder }
}

fn collect(bench: &Bench, source: &str) {
    bench.brain.collect(source, false, false, &Stop::default()).unwrap();
}

fn work(bench: &Bench) {
    bench.brain.work(&Stop::default()).unwrap();
}

fn calls(bench: &Bench, who: &str) -> usize {
    bench.rows(who, "select title from items where source = 'calls'").len()
}

// ---- 4. A source with several streams

#[test]
fn a_source_of_labels_is_read_when_all_its_streams_were() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    feed.0.lock().unwrap().companies.push(investor());
    feed.0.lock().unwrap().refuses = true;
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    collect(&bench, "crm");
    collect(&bench, "calls");
    work(&bench);
    assert_eq!(calls(&bench, "ben"), 0, "the contacts were read, the companies with the label were not");
}

/// Each new source, and each module with a step of its own, hid all that names a company until every record was looked at again.
#[test]
fn a_new_source_hides_nothing_and_changed_labels_do() {
    let config = format!("{CRM}{INVESTORS}{BY_RECORD}");
    let (bench, feed) = with(&config);
    let customer = company("Fund", "fund.test", &[], &json!({ "kind": "customer" }));
    feed.0.lock().unwrap().companies.push(("fund".into(), customer));
    bench.call("calls", "terms", "Vic: Our terms.");
    collect(&bench, "crm");
    collect(&bench, "calls");
    work(&bench);
    let waits = |bench: &Bench| -> i64 {
        let sql = "select count(*) from step_state where state = 'waiting'";
        bench.brain.store.read(|db| Ok(db.query_row(sql, [], |row| row.get(0))?)).unwrap()
    };
    assert_eq!((calls(&bench, "ben"), waits(&bench)), (1, 0));
    let more = "[sources.more]\nadapter = 'folder'\naudience = 'everyone'\nconfig = { path = 'board', channel = 'note' }\n";
    let bench = again(bench, &format!("{config}{more}"), &feed);
    assert_eq!((calls(&bench, "ben"), waits(&bench)), (1, 0), "before any work is done");
    // Customers are investors from now on, which shows once the record was looked at again.
    let bench = again(bench, &config.replace("['investor']", "['customer']"), &feed);
    assert_eq!(calls(&bench, "ben"), 0);
    work(&bench);
    assert_eq!(calls(&bench, "ben"), 0);
}

/// The same with nothing going wrong: the first start, with the steps' thread at work while the CRM is still being read.
#[test]
fn a_source_of_labels_that_is_still_being_read_has_not_been_read() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    let (go, gate) = channel();
    feed.0.lock().unwrap().companies.push(investor());
    feed.0.lock().unwrap().gate = Some(gate);
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    collect(&bench, "calls");
    let seen = std::thread::scope(|scope| {
        let reading = scope.spawn(|| collect(&bench, "crm"));
        let runs = "select count(*) from collect_run where source = 'crm' and state = 'ok'";
        while bench.brain.store.read(|db| Ok(db.query_row(runs, [], |row| row.get::<_, i64>(0))?)).unwrap()
            == 0
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        work(&bench);
        let seen = calls(&bench, "ben");
        go.send(()).unwrap();
        reading.join().unwrap();
        seen
    });
    work(&bench);
    assert_eq!(calls(&bench, "ben"), 0, "held once the label is on");
    assert_eq!(seen, 0, "ben reads it while the companies are still being read");
}

#[test]
fn a_record_its_source_could_not_give_is_a_label_not_known() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    feed.0.lock().unwrap().companies.push(investor());
    feed.0.lock().unwrap().broken = Some("fund".into());
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    collect(&bench, "crm");
    collect(&bench, "calls");
    work(&bench);
    let troubles = Status::of(&bench.brain).unwrap().troubles;
    let told = !troubles.is_empty();
    assert!(
        calls(&bench, "ben") == 0 || told,
        "a record is missing, ben reads the call, and status says: All well"
    );
}

// ---- 5. The order at a start

/// The rule is new, the list of labels is not, and the CRM was never read.
#[test]
fn a_new_rule_for_a_label_holds_what_is_there_like_what_comes() {
    let (bench, feed) = with(&format!("{CRM}{BY_RECORD}"));
    feed.0.lock().unwrap().refuses = true;
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    collect(&bench, "calls");
    work(&bench);
    let bench = again(bench, &format!("{CRM}{BY_RECORD}{INVESTORS}"), &feed);
    bench.call("calls", "more", "Vic: Our terms are still secret.");
    collect(&bench, "calls");
    work(&bench);
    let seen = bench.rows("ben", "select title from items where source = 'calls'");
    assert!(seen.is_empty(), "the new one is held, and ben still reads {seen:?}");
}

/// Someone joined the company, for which all is parsed again. Before that is through, Fabula is started once more, with labels on.
#[test]
fn what_waits_to_be_parsed_anew_waits_for_its_label_too() {
    let (bench, feed) = with("[modules]\nlabels = false\n");
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    collect(&bench, "calls");
    work(&bench);
    assert_eq!(calls(&bench, "ben"), 1);
    let bench = again(bench, "[people.cat]\nemail = 'cat@acme.test'\n[modules]\nlabels = false\n", &feed);
    let more = format!(
        "[people.cat]\nemail = 'cat@acme.test'\n[modules]\nlabels = {{ list = {{ investor = ['domain:fund.test'] }} }}\n{INVESTORS}"
    );
    let bench = again(bench, &more, &feed);
    assert_eq!(calls(&bench, "ben"), 0, "no step has run since the start");
}

// ---- 6. The steps' thread and the collecting thread

/// The real steps, with something done at a moment of the test's choosing.
struct Hooked {
    step: Arc<dyn Step>,
    /// Called where the queue is empty and it is looked whether the labels are ready.
    at_release: Option<Box<dyn Fn() + Send + Sync>>,
    before_run: Option<Box<dyn Fn() + Send + Sync>>,
    in_fingerprint: AtomicBool,
}

impl Step for Hooked {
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
    fn passes_over(&self) -> String {
        self.in_fingerprint.store(true, Ordering::SeqCst);
        self.step.passes_over()
    }
    fn minds_audience(&self) -> bool {
        self.step.minds_audience()
    }
    fn decides_audience(&self) -> bool {
        self.step.decides_audience()
    }
    fn labels_from(&self) -> Vec<String> {
        if !self.in_fingerprint.swap(false, Ordering::SeqCst)
            && let Some(hook) = &self.at_release
        {
            hook();
        }
        self.step.labels_from()
    }
    fn run(&self, store: &Store, item: &ItemRef) -> Result<Done> {
        if let Some(hook) = &self.before_run {
            hook();
        }
        self.step.run(store, item)
    }
}

type Hook = Box<dyn Fn() + Send + Sync>;

fn hooked(
    brain: &Brain,
    name: &str,
    at_release: Option<Hook>,
    before_run: Option<Hook>,
) -> Vec<Arc<dyn Step>> {
    let mut hooks = Some((at_release, before_run));
    let steps = brain.registry.steps.iter().map(|step| -> Arc<dyn Step> {
        if step.name() != name {
            return step.clone();
        }
        let (at_release, before_run) = hooks.take().unwrap();
        Arc::new(Hooked {
            step: step.clone(),
            at_release,
            before_run,
            in_fingerprint: AtomicBool::new(false),
        })
    });
    steps.collect()
}

/// What `collect` writes for a new record, in a transaction that is not over yet.
fn arrives(brain: &Brain, clock: &Clock, record: &(String, Value), begun: &std::sync::mpsc::Sender<()>) {
    brain
        .store
        .write(|tx| {
            begun.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(400));
            let (id, now) = (collect::item_id("crm", "companies", &record.0), clock.stamp());
            let packed = zstd_of(&record.1.to_string());
            tx.execute("insert into raw (hash, size, zstd) values ('h', 1, ?1)", [packed])?;
            tx.execute(
                "insert into item (id, source, stream, external_id, rev, readers, first_seen_at, changed_at)
                 values (?1, 'crm', 'companies', ?2, 1, '\"as_configured\"', ?3, ?3)",
                params![id, record.0, now],
            )?;
            tx.execute(
                "insert into revision (item_id, rev, raw_hash, collected_at) values (?1, 1, 'h', ?2)",
                params![id, now],
            )?;
            steps::wake(tx, clock, steps::PARSE, &id, 1)
        })
        .unwrap();
}

/// A zstd frame with one raw block, so that the test needs no library.
fn zstd_of(text: &str) -> Vec<u8> {
    let size = u32::try_from(text.len()).unwrap();
    let mut frame = vec![0x28, 0xB5, 0x2F, 0xFD, 0xA0];
    frame.extend(size.to_le_bytes());
    frame.extend(&((size << 3) | 1).to_le_bytes()[..3]);
    frame.extend(text.as_bytes());
    frame
}

/// The queue is empty, and it is looked whether every record that gives labels is through. The collecting thread is just writing one
/// down. What it says of it must not be written over.
#[test]
fn a_record_that_comes_while_the_queue_is_found_empty_is_waited_for() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    let other = company("Other", "other.test", &[], &json!({ "kind": "customer" }));
    feed.0.lock().unwrap().companies.push(("other".into(), other));
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    collect(&bench, "crm");
    collect(&bench, "calls");
    let Bench { brain, clock, folder, .. } = bench;
    let brain = Arc::new(brain);
    let (once, theirs, at) = (AtomicBool::new(false), brain.clone(), clock.clone());
    // Set when nothing could begin to write between the question and its answer: then there is no gap, and all is well.
    let shut = Arc::new(AtomicBool::new(false));
    let no_gap = shut.clone();
    let writing = Arc::new(Mutex::new(None));
    let held = writing.clone();
    let hook: Hook = Box::new(move || {
        if once.swap(true, Ordering::SeqCst) {
            return;
        }
        let (begun, wait) = channel();
        let (brain, clock) = (theirs.clone(), at.clone());
        *held.lock().unwrap() =
            Some(std::thread::spawn(move || arrives(&brain, &clock, &investor(), &begun)));
        if wait.recv_timeout(Duration::from_secs(2)).is_err() {
            no_gap.store(true, Ordering::SeqCst);
        }
    });
    let steps = hooked(&brain, "label", Some(hook), None);
    Engine { store: &brain.store, config: &brain.config, steps: &steps }
        .drain(Lane::Machine, &Stop::default())
        .unwrap();
    writing.lock().unwrap().take().unwrap().join().unwrap();
    let ben = Who::named(&brain.config, "ben").unwrap();
    let seen = || {
        let sql = "select title from items where source = 'calls'";
        brain.reader(&ben).unwrap().query(sql, &[], 9).unwrap().rows.len()
    };
    let before = seen();
    brain.work(&Stop::default()).unwrap();
    assert_eq!(seen(), 0, "held once the record is through");
    assert!(before == 0 || shut.load(Ordering::SeqCst), "ben reads it while the record waits");
    drop(folder);
}

/// A CRM that is read each hour gives a new record of a company. Ben may read the company's calls before and after.
#[test]
fn a_new_record_of_a_company_does_not_hide_all_it_said() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    let first = company("Fund", "fund.test", &[], &json!({ "kind": "customer" }));
    feed.0.lock().unwrap().companies.push(("fund".into(), first));
    bench.call("calls", "terms", "Vic: Our terms are these.");
    collect(&bench, "crm");
    collect(&bench, "calls");
    work(&bench);
    assert_eq!(calls(&bench, "ben"), 1);
    let deal = company("Deal", "fund.test", &[("deal", "7")], &json!({ "kind": "customer" }));
    feed.0.lock().unwrap().companies.push(("deal".into(), deal));
    collect(&bench, "crm");
    let brain = Arc::new(bench.brain);
    let least = Arc::new(Mutex::new(usize::MAX));
    let (theirs, held) = (brain.clone(), least.clone());
    let look: Hook = Box::new(move || {
        let ben = Who::named(&theirs.config, "ben").unwrap();
        let sql = "select title from items where source = 'calls'";
        let seen = theirs.reader(&ben).unwrap().query(sql, &[], 9).unwrap().rows.len();
        let mut least = held.lock().unwrap();
        *least = seen.min(*least);
    });
    let steps = hooked(&brain, "index", None, Some(look));
    Engine { store: &brain.store, config: &brain.config, steps: &steps }
        .drain(Lane::Machine, &Stop::default())
        .unwrap();
    assert_eq!(*least.lock().unwrap(), 1, "calls ben could read while the queue was worked through");
}

/// The CRM gives a record of an investor. Before it is worked through, something else decides for the investor's call anew.
#[test]
fn what_would_newly_show_waits_for_a_record_that_came() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    bench.call("calls", "terms", "Vic: Our terms are these.");
    collect(&bench, "crm");
    collect(&bench, "calls");
    work(&bench);
    assert_eq!(calls(&bench, "ben"), 1, "nothing is known against it");
    feed.0.lock().unwrap().companies.push(investor());
    collect(&bench, "crm");
    let (store, config) = (&bench.brain.store, &bench.brain.config);
    store
        .write(|tx| {
            let call: String =
                tx.query_row("select id from item where source = 'calls'", [], |row| row.get(0))?;
            // As one that was hidden till now.
            tx.execute("update item set shown = 0, audience_id = null where id = ?1", [&call])?;
            fabula_core::audience::decide(tx, config, &bench.clock, &call)
        })
        .unwrap();
    assert_eq!(calls(&bench, "ben"), 0, "the record may say that it is not for ben");
    work(&bench);
    assert_eq!((calls(&bench, "ann"), calls(&bench, "ben")), (1, 0));
}

// ---- 7. Held with no word of it

/// The CRM is configured and not switched on yet.
#[test]
fn status_says_that_all_waits_for_a_source_that_is_never_read() {
    let off = CRM.replace("adapter", "enabled = false\nadapter");
    let (bench, _) = with(&format!("{off}{INVESTORS}{BY_RECORD}"));
    bench.call("calls", "terms", "Vic: Our terms are these.");
    collect(&bench, "calls");
    work(&bench);
    let troubles = Status::of(&bench.brain).unwrap().troubles;
    assert!(
        calls(&bench, "ann") == 1 || !troubles.is_empty(),
        "nobody reads the call, and status says: All well"
    );
}

/// Whom the CRM calls a customer everyone may read. The record is deleted there.
#[test]
fn a_label_goes_with_the_record_that_gave_it() {
    let open =
        "[[visibility.rules]]\nwhen = { label = 'investor', source = 'board' }\naudience = 'everyone'\n";
    let (bench, feed) = with(&format!("{CRM}{open}{BY_RECORD}"));
    feed.0.lock().unwrap().companies.push(investor());
    bench.call("board", "terms", "Vic: Our terms are secret.");
    collect(&bench, "crm");
    collect(&bench, "board");
    work(&bench);
    let seen = || bench.rows("ben", "select title from items where source = 'board'").len();
    assert_eq!(seen(), 1, "the label opens it");
    feed.0.lock().unwrap().companies.clear();
    collect(&bench, "crm");
    work(&bench);
    assert!(bench.rows("ann", "select id from items where source = 'crm'").is_empty(), "the record is gone");
    assert_eq!(seen(), 0, "opened by a label that a deleted record gave");
}
