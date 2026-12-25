//! A source with the streams and records a test gives it.

use std::fs;
use std::sync::{Arc, Mutex};

use fabula_core::protocol::{
    Adapter, AdapterError, AdapterInfo, Body, Check, Coverage, Document, Out, RawItem, ReadRequest, Readers,
    Stream,
};
use fabula_core::registry::{AdapterKind, SourceSetup};
use fabula_core::{Brain, Clock, Config, Manifest, Module, Registry, Result, Setup};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::{Answers, Bench, CONFIG, Scripted, modules, said};

#[derive(Default)]
pub struct Table {
    name: &'static str,
    rows: Vec<(String, Value)>,
    refuses: bool,
}

/// A source with the streams and records a test gives it.
#[derive(Clone, Default)]
pub struct Feed(pub Arc<Mutex<Vec<Table>>>);

impl Feed {
    pub fn table(&self, name: &'static str, rows: &[(&str, Value)]) {
        let mut all = self.0.lock().unwrap();
        all.retain(|one| one.name != name);
        let rows = rows.iter().map(|(id, row)| ((*id).to_owned(), row.clone())).collect();
        all.push(Table { name, rows, refuses: false });
    }
    pub fn refuse(&self, name: &'static str) {
        self.0.lock().unwrap().push(Table { name, rows: vec![], refuses: true });
    }
    pub fn drop_table(&self, name: &str) {
        self.0.lock().unwrap().retain(|one| one.name != name);
    }
}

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
        let all = self.0.lock().unwrap();
        Ok(all
            .iter()
            .map(|one| Stream { name: one.name.into(), title: None, changes: false, closed: false })
            .collect())
    }
    fn read(&mut self, ask: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError> {
        let all = self.0.lock().unwrap();
        let table = all.iter().find(|one| one.name == ask.stream).unwrap();
        if table.refuses {
            return Err(AdapterError::transient("the CRM is busy"));
        }
        for (id, row) in &table.rows {
            let body = Body::Json(row.clone());
            out.item(RawItem { id: id.clone(), body, changed_at: None, readers: Readers::AsConfigured })?;
        }
        Ok(Coverage { everything: true })
    }
    fn normalize(&mut self, _: &str, _: &str, raw: &[u8]) -> Result<Document, AdapterError> {
        // What the host says of a program that ended while it worked on a record.
        if raw.windows(6).any(|part| part == b"poison") {
            return Err(AdapterError::transient("the program ended"));
        }
        serde_json::from_slice(raw).map_err(|error| AdapterError::permanent(error.to_string()))
    }
}

pub struct FeedModule(Feed);

impl Module for FeedModule {
    fn manifest(&self) -> Manifest {
        Manifest { id: "feed", about: "x", needs: &[], default_on: true }
    }
    fn install(&self, _: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        registry.adapter(self.0.clone());
        Ok(())
    }
}

pub fn start(more: &str, folder: &TempDir, model: &Scripted, clock: &Clock, feed: &Feed) -> Brain {
    let mut all = modules(model);
    all.push(Box::new(FeedModule(feed.clone())));
    let config = Config::parse(&format!("{CONFIG}\n{more}"), folder.path()).unwrap();
    Brain::open(config, &all, clock.clone()).unwrap()
}

pub fn with(more: &str) -> (Bench, Feed) {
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

pub fn again(bench: Bench, more: &str, feed: &Feed) -> Bench {
    let Bench { brain, model, clock, folder } = bench;
    drop(brain);
    let brain = start(more, &folder, &model, &clock, feed);
    Bench { brain, model, clock, folder }
}
