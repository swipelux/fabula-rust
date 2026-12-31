//! A brain on a real database, with a model that says what a test tells it.
#![allow(dead_code, reason = "each test file uses a part of it")]
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

pub mod feed;

use std::fs;
use std::sync::{Arc, Mutex};

use fabula_core::model::{Ask, ModelClient, ModelError, Reply};
use fabula_core::{Brain, Clock, Config, Manifest, Module, Registry, Result, Setup, Stop, Who};
use serde_json::{Value, json};
use tempfile::TempDir;

pub type Answers = Arc<Mutex<Box<dyn FnMut(&Ask) -> Result<Reply, ModelError> + Send>>>;

#[derive(Clone)]
pub struct Scripted {
    pub answers: Answers,
    pub asked: Arc<Mutex<Vec<Ask>>>,
}

impl ModelClient for Scripted {
    fn ask(&self, ask: &Ask) -> Result<Reply, ModelError> {
        self.asked.lock().unwrap().push(ask.clone());
        (self.answers.lock().unwrap())(ask)
    }
}

pub struct ScriptedProvider(pub Scripted);

impl Module for ScriptedProvider {
    fn manifest(&self) -> Manifest {
        // `providers` is set up before the modules that need a model.
        Manifest { id: "providers", about: "A model a test writes", needs: &[], default_on: true }
    }

    fn install(&self, _: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let model = self.0.clone();
        registry.provider("scripted", Arc::new(move |_, _| Ok(Arc::new(model.clone()))));
        Ok(())
    }
}

pub struct Bench {
    pub brain: Brain,
    pub model: Scripted,
    pub clock: Clock,
    pub folder: TempDir,
}

pub const CONFIG: &str = r#"
packs = ["base"]
[company]
name = "Acme"
about = "We sell telescopes."
domains = ["acme.test"]
[people.ann]
email = "ann@acme.test"
audiences = ["owners"]
[people.ben]
email = "ben@acme.test"
[agents.helper]
[models.reader]
provider = "scripted"
[sources.calls]
adapter = "folder"
audience = "everyone"
config = { path = "calls", channel = "call" }
[sources.board]
adapter = "folder"
audience = "owners"
config = { path = "board", channel = "call" }
"#;

pub fn modules(model: &Scripted) -> Vec<Box<dyn Module>> {
    let mut modules = fabula_modules::all();
    modules.retain(|module| module.manifest().id != "providers");
    modules.insert(0, Box::new(ScriptedProvider(model.clone())));
    modules
}

impl Bench {
    pub fn new(config: &str) -> Self {
        Self::with_files(config, &[])
    }

    /// With these files beside the config.
    pub fn with_files(config: &str, files: &[(&str, &str)]) -> Self {
        let folder = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let path = folder.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        for name in ["calls", "board"] {
            fs::create_dir(folder.path().join(name)).unwrap();
        }
        let nothing: Answers = Arc::new(Mutex::new(Box::new(|_| Ok(said(&json!({ "answers": [] }))))));
        let model = Scripted { answers: nothing, asked: Arc::default() };
        let clock = Clock::fixed("2026-01-05T09:00:00Z".parse().unwrap());
        let brain = Self::open(config, &folder, &model, &clock);
        Self { brain, model, clock, folder }
    }

    pub fn open(config: &str, folder: &TempDir, model: &Scripted, clock: &Clock) -> Brain {
        let config = Config::parse(&format!("{CONFIG}\n{config}"), folder.path()).unwrap();
        Brain::open(config, &modules(model), clock.clone()).unwrap()
    }

    pub fn restart(self, config: &str) -> Self {
        let Self { brain, model, clock, folder } = self;
        drop(brain);
        let brain = Self::open(config, &folder, &model, &clock);
        Self { brain, model, clock, folder }
    }

    pub fn answer(&self, answer: impl FnMut(&Ask) -> Result<Reply, ModelError> + Send + 'static) {
        *self.model.answers.lock().unwrap() = Box::new(answer);
    }

    /// A call of Vic at Fund with Ben.
    pub fn call(&self, folder: &str, name: &str, talk: &str) {
        let head = format!(
            "---\ntitle: {name}\ndate: 2026-01-0{}\nparticipants: Ben Low <ben@acme.test>, Vic Reed <vic@fund.test>\n---\n",
            1 + name.len() % 4
        );
        fs::write(self.folder.path().join(folder).join(format!("{name}.md")), format!("{head}{talk}"))
            .unwrap();
    }

    pub fn take(&self) {
        for source in ["calls", "board"] {
            for run in self.brain.collect(source, false, false, &Stop::default()).unwrap() {
                assert_eq!(run.error, None);
            }
        }
        self.brain.work(&Stop::default()).unwrap();
    }

    pub fn run(&self, who: &str, tool: &str, arguments: Value) -> Result<Value> {
        let who = Who::named(&self.brain.config, who)?;
        self.brain.call(&who, tool, arguments).map(|answer| answer.to_json())
    }

    pub fn rows(&self, who: &str, sql: &str) -> Vec<Value> {
        self.run(who, "query", json!({ "sql": sql })).unwrap()["result"].as_array().unwrap().clone()
    }

    pub fn asked(&self) -> usize {
        self.model.asked.lock().unwrap().len()
    }

    pub fn fund(&self) -> String {
        let found = self.run("ann", "find", json!({ "name": "fund.test" })).unwrap();
        found["result"]["entities"][0]["id"].as_str().unwrap().to_owned()
    }
}

pub fn said(value: &Value) -> Reply {
    Reply { text: value.to_string(), ..Reply::default() }
}

pub fn one(question: &str, value: &str, quote: &str) -> Value {
    json!({ "question": question, "value": value, "quotes": [quote] })
}
