//! What the tests of the adapters share.
#![allow(dead_code, reason = "each test file uses a part of it")]

use std::collections::BTreeMap;

use fabula_core::http::Http;
use fabula_core::protocol::{
    Adapter, AdapterError, Coverage, GoneBy, ItemFailure, Mode, Out, RawItem, ReadRequest, Readers,
};
use fabula_core::registry::SourceSetup;
use fabula_modules::sources::kinds;
use serde_json::Value;

pub fn make(kind: &str, config: Value, secrets: &[(&str, &str)], root: &std::path::Path) -> Box<dyn Adapter> {
    try_make(kind, config, secrets, root).unwrap()
}

pub fn try_make(
    kind: &str,
    config: Value,
    secrets: &[(&str, &str)],
    root: &std::path::Path,
) -> Result<Box<dyn Adapter>, AdapterError> {
    let secrets: BTreeMap<_, _> =
        secrets.iter().map(|(name, value)| ((*name).into(), (*value).into())).collect();
    let setup =
        SourceSetup { name: "test".into(), config, secrets, http: Http::new(), root: root.to_owned() };
    let found = kinds().into_iter().find(|one| one.info().kind == kind).unwrap();
    found.build(setup)
}

#[derive(Default)]
pub struct Got {
    pub items: BTreeMap<String, RawItem>,
    pub gone: Vec<String>,
    pub seen: Vec<String>,
    pub failed: Vec<ItemFailure>,
    pub cursor: Option<Value>,
}

impl Out for Got {
    fn item(&mut self, item: RawItem) -> Result<(), AdapterError> {
        self.items.insert(item.id.clone(), item);
        Ok(())
    }
    fn seen(&mut self, id: &str) -> Result<(), AdapterError> {
        self.seen.push(id.into());
        Ok(())
    }
    fn gone(&mut self, id: &str, _: GoneBy) -> Result<(), AdapterError> {
        self.gone.push(id.into());
        Ok(())
    }
    fn readers(&mut self, _: &Readers) -> Result<(), AdapterError> {
        Ok(())
    }
    fn failed(&mut self, failure: ItemFailure) -> Result<(), AdapterError> {
        self.failed.push(failure);
        Ok(())
    }
    fn checkpoint(&mut self, cursor: Value) -> Result<(), AdapterError> {
        self.cursor = Some(cursor);
        Ok(())
    }
}

pub fn read(
    adapter: &mut dyn Adapter,
    stream: &str,
    cursor: Option<Value>,
) -> (Got, Result<Coverage, AdapterError>) {
    let mode = if cursor.is_some() { Mode::Changes } else { Mode::Full };
    ask(adapter, &ReadRequest { stream: stream.into(), mode, cursor, known: None })
}

pub fn ask(adapter: &mut dyn Adapter, ask: &ReadRequest) -> (Got, Result<Coverage, AdapterError>) {
    let mut got = Got::default();
    let done = adapter.read(ask, &mut got);
    (got, done)
}
