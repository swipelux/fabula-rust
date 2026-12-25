//! A brain whose sources a test scripts.
#![allow(dead_code, reason = "each test file uses its own part")]

use std::collections::BTreeMap;
use std::sync::Arc;

use fabula_core::protocol::{
    Adapter, AdapterError, AdapterInfo, Document, DocumentKind, Key, Party, Segment, Timestamp,
};
use fabula_core::registry::{AdapterKind, SourceSetup};
use fabula_core::{
    Brain, Clock, Config, Done, ItemRef, Manifest, Module, Registry, Result, Setup, Step, Stop, Store, Who,
};
use fabula_testkit::Script;
use serde_json::{Map, Value, json};
use tempfile::TempDir;

/// Gives each source its script, by the source's name.
#[derive(Clone, Default)]
pub struct Scripts(pub Arc<BTreeMap<String, Script>>);

impl AdapterKind for Scripts {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            kind: "script".into(),
            title: "Script".into(),
            summary: "A source a test writes".into(),
            document_version: 1,
            config_schema: json!({ "type": "object" }),
            secrets: vec![],
        }
    }

    fn build(&self, source: SourceSetup) -> Result<Box<dyn Adapter>, AdapterError> {
        Ok(Box::new(self.0[&source.name].clone()))
    }
}

pub struct ScriptModule(pub Scripts);

impl Module for ScriptModule {
    fn manifest(&self) -> Manifest {
        Manifest { id: "script", about: "Sources a test writes", needs: &[], default_on: true }
    }

    fn install(&self, _: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        registry.adapter(self.0.clone());
        registry.step(Labels);
        Ok(())
    }
}

/// Stands in for the module that puts labels on: here a test does it itself.
struct Labels;

impl Step for Labels {
    fn name(&self) -> &'static str {
        "label"
    }

    fn made_with(&self, _: &str) -> String {
        "1".into()
    }

    fn minds_audience(&self) -> bool {
        false
    }

    fn decides_audience(&self) -> bool {
        true
    }

    fn run(&self, _: &Store, _: &ItemRef) -> Result<Done> {
        Ok(Done::write(|_| Ok(())))
    }
}

pub struct Bench {
    pub brain: Brain,
    pub scripts: Scripts,
    pub clock: Clock,
    config: String,
    folder: TempDir,
}

pub const COMPANY: &str = r#"
[company]
name = "Acme"
domains = ["acme.test"]

[people.ann]
email = "ann@acme.test"
audiences = ["owners"]

[people.ben]
email = "ben@acme.test"

[agents.helper]
"#;

impl Bench {
    /// A brain with the test company and these sources, each of them read by everyone unless `config` says otherwise.
    pub fn new(sources: &[&str], config: &str) -> Self {
        let mut text = format!("{COMPANY}\n{config}\n");
        for name in sources {
            if !config.contains(&format!("[sources.{name}]")) {
                text += &format!("[sources.{name}]\nadapter = 'script'\naudience = 'everyone'\n");
            }
        }
        let scripts =
            Scripts(Arc::new(sources.iter().map(|name| ((*name).to_owned(), Script::default())).collect()));
        let clock = Clock::fixed("2026-01-05T09:00:00Z".parse().unwrap());
        let folder = tempfile::tempdir().unwrap();
        let brain = open(&text, &folder, &scripts, &clock);
        Self { brain, scripts, clock, config: text, folder }
    }

    /// Ends this brain and starts one on the same database, with the config changed.
    pub fn restart(mut self, change: impl Fn(&str) -> String) -> Self {
        self.config = change(&self.config);
        let Self { brain, scripts, clock, config, folder } = self;
        drop(brain);
        let brain = open(&config, &folder, &scripts, &clock);
        Self { brain, scripts, clock, config, folder }
    }

    pub fn source(&self, name: &str) -> &Script {
        &self.scripts.0[name]
    }

    /// Collects a source and runs every step.
    pub fn take(&self, name: &str) -> fabula_core::collect::Run {
        let runs = self.brain.collect(name, false, false, &Stop::default()).unwrap();
        self.brain.work(&Stop::default()).unwrap();
        runs.into_iter().next().unwrap()
    }

    pub fn take_all(&self, name: &str) -> fabula_core::collect::Run {
        let runs = self.brain.collect(name, true, false, &Stop::default()).unwrap();
        self.brain.work(&Stop::default()).unwrap();
        runs.into_iter().next().unwrap()
    }

    pub fn who(&self, name: &str) -> Who {
        Who::named(&self.brain.config, name).unwrap()
    }

    pub fn ask(&self, who: &str, sql: &str) -> Vec<Map<String, Value>> {
        self.brain.reader(&self.who(who)).unwrap().query(sql, &[], 500).unwrap().rows
    }

    /// The titles someone sees, in order.
    pub fn titles(&self, who: &str) -> Vec<String> {
        let rows = self.ask(who, "select title from items order by title");
        rows.iter().map(|row| row["title"].as_str().unwrap().to_owned()).collect()
    }

    pub fn count(&self, sql: &str) -> i64 {
        self.brain.store.read(|db| Ok(db.query_row(sql, [], |row| row.get(0))?)).unwrap()
    }
}

fn open(text: &str, folder: &TempDir, scripts: &Scripts, clock: &Clock) -> Brain {
    let config = Config::parse(text, folder.path()).unwrap();
    let modules: Vec<Box<dyn Module>> = vec![Box::new(ScriptModule(scripts.clone()))];
    Brain::open(config, &modules, clock.clone()).unwrap()
}

pub fn person(name: &str, email: &str) -> Party {
    Party { name: Some(name.into()), keys: vec![Key::email(email)], ..Party::default() }
}

/// A mail between two people, the first of whom wrote it.
pub fn mail(title: &str, from: Party, to: Party, text: &str) -> Document {
    Document {
        kind: DocumentKind::Conversation,
        channel: "mail".into(),
        title: Some(title.into()),
        at: Some("2026-01-04T10:00:00Z".parse::<Timestamp>().unwrap()),
        parties: vec![from, to],
        segments: vec![Segment::by(0, text)],
        ..Document::default()
    }
}

pub fn note(title: &str, text: &str) -> Document {
    Document {
        channel: "doc".into(),
        title: Some(title.into()),
        segments: vec![Segment::body(text)],
        ..Document::default()
    }
}
