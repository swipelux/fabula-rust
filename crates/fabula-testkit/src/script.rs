use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use fabula_protocol::{
    Adapter, AdapterError, Body, Check, Coverage, Document, GoneBy, ItemFailure, Mode, Out, RawItem,
    ReadRequest, Readers, Stream,
};
use serde_json::{Value, json};

/// A source held in memory. A copy shares what it holds, so a test keeps one and gives one away.
///
/// Its items are documents as JSON. Each change gets a number, and the cursor is the last number read.
#[derive(Clone, Default)]
pub struct Script(Arc<Mutex<Held>>);

#[derive(Default)]
struct Held {
    changes: u64,
    items: BTreeMap<String, One>,
    /// Ids that cannot be read, until a test says otherwise.
    broken: Vec<String>,
    /// Told as deleted at the next read of changes.
    told_gone: Vec<String>,
    /// The next read ends with this after the first item.
    breaks_off: Option<AdapterError>,
    /// The listing is not whole, and the source says so.
    partial: bool,
    /// Its items never change: a later full read only names those it gave before.
    names_known: bool,
    /// The source does not name its stream.
    unlisted: bool,
    /// Said of the whole stream at the start of each read.
    all_readers: Option<Readers>,
    reads: Vec<Mode>,
}

struct One {
    change: u64,
    document: Document,
    readers: Readers,
}

impl Script {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds an item or changes it.
    pub fn put(&self, id: &str, document: Document) -> &Self {
        self.put_for(id, document, Readers::AsConfigured)
    }

    pub fn put_for(&self, id: &str, document: Document, readers: Readers) -> &Self {
        let mut held = self.held();
        held.changes += 1;
        let change = held.changes;
        held.items.insert(id.to_owned(), One { change, document, readers });
        self
    }

    /// Removes an item without a word: only a full listing shows it.
    pub fn lose(&self, id: &str) -> &Self {
        self.held().items.remove(id);
        self
    }

    /// Removes an item and says so at the next read.
    pub fn delete(&self, id: &str) -> &Self {
        let mut held = self.held();
        held.items.remove(id);
        held.told_gone.push(id.to_owned());
        self
    }

    pub fn break_item(&self, id: &str, broken: bool) -> &Self {
        let mut held = self.held();
        held.broken.retain(|other| other != id);
        if broken {
            held.broken.push(id.to_owned());
        }
        self
    }

    pub fn break_off_with(&self, error: AdapterError) -> &Self {
        self.held().breaks_off = Some(error);
        self
    }

    pub fn list_partly(&self, partial: bool) -> &Self {
        self.held().partial = partial;
        self
    }

    pub fn name_known(&self) -> &Self {
        self.held().names_known = true;
        self
    }

    pub fn unlist(&self, unlisted: bool) -> &Self {
        self.held().unlisted = unlisted;
        self
    }

    pub fn all_read_by(&self, readers: Readers) -> &Self {
        self.held().all_readers = Some(readers);
        self
    }

    /// Whoever reads it waits until what this gives is dropped.
    pub fn keep_waiting(&self) -> impl Drop + '_ {
        self.held()
    }

    /// How it was read so far.
    pub fn reads(&self) -> Vec<Mode> {
        self.held().reads.clone()
    }
}

impl Adapter for Script {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError> {
        Ok(vec![Check::ok("open the script")])
    }

    fn streams(&mut self) -> Result<Vec<Stream>, AdapterError> {
        let stream = Stream { name: "all".into(), title: None, changes: true, closed: false };
        Ok(if self.held().unlisted { vec![] } else { vec![stream] })
    }

    fn read(&mut self, ask: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError> {
        let mut held = self.held();
        held.reads.push(ask.mode);
        let number = |held: &Option<Value>| held.as_ref().and_then(Value::as_u64).unwrap_or(0);
        let known = if held.names_known { number(&ask.known) } else { 0 };
        for (id, _) in held.items.iter().filter(|(_, one)| one.change <= known) {
            out.seen(id)?;
        }
        if let Some(readers) = &held.all_readers {
            out.readers(readers)?;
        }
        let since = number(&ask.cursor).max(known);
        for id in std::mem::take(&mut held.told_gone) {
            out.gone(&id, GoneBy::Event)?;
        }
        let mut due: Vec<_> = held.items.iter().filter(|(_, one)| one.change > since).collect();
        due.sort_by_key(|(_, one)| one.change);
        for (id, one) in due {
            if held.broken.contains(id) {
                let error = AdapterError::permanent("this item cannot be read");
                out.failed(ItemFailure { id: Some(id.clone()), error })?;
            } else {
                let body = serde_json::to_value(&one.document)
                    .map_err(|e| AdapterError::permanent(e.to_string()))?;
                let readers = one.readers.clone();
                out.item(RawItem { id: id.clone(), body: Body::Json(body), changed_at: None, readers })?;
            }
            if let Some(error) = &held.breaks_off {
                let error = error.clone();
                held.breaks_off = None;
                return Err(error);
            }
            out.checkpoint(json!(one.change))?;
        }
        out.checkpoint(json!(held.changes))?;
        Ok(Coverage { everything: ask.mode == Mode::Full && !held.partial })
    }

    fn normalize(&mut self, _: &str, _: &str, raw: &[u8]) -> Result<Document, AdapterError> {
        serde_json::from_slice(raw).map_err(|error| AdapterError::permanent(error.to_string()))
    }
}
