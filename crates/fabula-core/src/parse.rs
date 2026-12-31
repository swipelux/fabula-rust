//! The kernel's own step: what an item says, who took part and who may read it.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use fabula_protocol::{Adapter, Document, ErrorClass};
use jiff::SignedDuration;
use rusqlite::{OptionalExtension, Transaction};

use crate::steps::{Done, ItemRef, Made, PARSE, Step};
use crate::workshop::Workshop;
use crate::{Clock, Config, Error, Result, Store, audience, collect, document, evidence, id, identity};

/// Reads a stored item through its adapter. Nothing between the three writes can be seen: an item shows only once it is known
/// who took part in it.
pub struct Parse {
    config: Arc<Config>,
    workshop: Workshop,
    /// Made when first needed, and again after one broke.
    adapters: Mutex<BTreeMap<String, Box<dyn Adapter>>>,
    /// The document version of each source's adapter.
    versions: Mutex<BTreeMap<String, u32>>,
    /// What of each source's settings shapes its documents.
    shapes: BTreeMap<String, String>,
}

impl Parse {
    pub fn new(
        config: Arc<Config>,
        workshop: Workshop,
        versions: BTreeMap<String, u32>,
        shapes: BTreeMap<String, String>,
    ) -> Self {
        Self { config, workshop, adapters: Mutex::default(), versions: Mutex::new(versions), shapes }
    }

    fn versions(&self) -> MutexGuard<'_, BTreeMap<String, u32>> {
        self.versions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes an adapter's version. True when it is another than before.
    pub fn note_version(&self, source: &str, version: u32) -> bool {
        self.versions().insert(source.to_owned(), version) != Some(version)
    }

    /// What the adapter says of an item, or why it cannot be asked now.
    fn normalize(&self, item: &ItemRef, raw: &[u8]) -> Result<Result<Document, String>> {
        let mut adapters = self.adapters.lock().unwrap_or_else(PoisonError::into_inner);
        if !adapters.contains_key(&item.source) {
            match self.workshop.without_secrets(&item.source) {
                Ok(adapter) => drop(adapters.insert(item.source.clone(), adapter)),
                Err(error) => return Ok(Err(error.to_string())),
            }
        }
        let Some(adapter) = adapters.get_mut(&item.source) else {
            return Err(Error::broken("an adapter went missing"));
        };
        match adapter.normalize(&item.stream, &item.external_id, raw) {
            Ok(document) => Ok(Ok(document)),
            Err(error) => {
                // A program that ended or hangs. The next item gets a new one, and this one some tries: it may be what ends it.
                if error.class == ErrorClass::Transient {
                    adapters.remove(&item.source);
                }
                Err(error.into())
            }
        }
    }
}

impl Step for Parse {
    fn name(&self) -> &str {
        PARSE
    }

    fn made_with(&self, source: &str) -> String {
        let us: Vec<_> = self.config.people.values().map(|person| (&person.email, &person.keys)).collect();
        let company = &self.config.company;
        let company = (&company.domains, &company.shared_domains, &company.name, &company.no_company);
        let version = self.versions().get(source).copied().unwrap_or_default();
        let (version, words) = (version.to_string(), format!("{company:?}{us:?}"));
        let shapes = self.shapes.get(source).filter(|shapes| !shapes.is_empty());
        let parts = ["3", &version, &words].into_iter().chain(shapes.map(String::as_str));
        id::hash_parts(&parts.collect::<Vec<_>>())
    }

    fn minds_audience(&self) -> bool {
        false
    }

    fn run(&self, store: &Store, item: &ItemRef) -> Result<Done> {
        let raw = collect::raw(store, &item.id)?;
        let document = if item.source == collect::OWN {
            serde_json::from_slice(&raw)?
        } else if self.config.sources.contains_key(&item.source) {
            match self.normalize(item, &raw)? {
                Ok(document) => document,
                Err(why) => return Ok(Done::Later { why, wait: SignedDuration::from_mins(10) }),
            }
        } else {
            return Ok(Done::Skip(format!("the source {} is not in the config", item.source)));
        };
        // What people call the stream is no part of the item, as it can change with not a word said.
        let document = match (&document.title, stream_title(store, item)?) {
            (None, Some(stream)) => {
                let day = document.at.map(|at| format!(", {}", at.strftime("%Y-%m-%d"))).unwrap_or_default();
                Document { title: Some(format!("{stream}{day}")), ..document }
            }
            _ => document,
        };
        if document.channel.trim().is_empty() {
            return Err(Error::broken("the adapter gave a document with no channel"));
        }
        let (config, clock, item) = (self.config.clone(), store.clock.clone(), item.clone());
        Ok(Done::made(move |tx| {
            let before = document::as_shown(tx, &item.id)?;
            save(tx, &config, &clock, (&item.id, item.rev), &document)?;
            let same = before.is_some() && before == document::as_shown(tx, &item.id)?;
            Ok(if same { Made::Same } else { Made::New })
        }))
    }
}

fn stream_title(store: &Store, item: &ItemRef) -> Result<Option<String>> {
    let sql = "select title from stream where source = ?1 and name = ?2";
    store.read(|db| {
        Ok(db.query_row(sql, [&item.source, &item.stream], |row| row.get(0)).optional()?.flatten())
    })
}

/// Writes what an item says, who took part and who may read it.
pub(crate) fn save(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    item: (&str, i64),
    document: &Document,
) -> Result<()> {
    // Those about what it names now, and about what it no longer does.
    let mut notes = audience::notes_about(tx, item.0)?;
    let before = identity::companies_of(tx, item.0)?;
    let old = document::Text::load(tx, item.0)?.unwrap_or_default();
    document::save(tx, item.0, item.1, document)?;
    identity::tie(tx, config, clock, item.0)?;
    let now = identity::companies_of(tx, item.0)?;
    if !now.is_subset(&before) {
        audience::no_longer_stays(tx, item.0)?;
    }
    // The words may stand and yet be someone else's, or of another company than a model was told.
    if !before.is_subset(&now) || !document::said_as_before(tx, item.0, &old)? {
        evidence::drop_what_a_model_wrote(tx, item.0)?;
    }
    audience::decide(tx, config, clock, item.0)?;
    notes.extend(audience::notes_about(tx, item.0)?);
    audience::decide_all(tx, config, clock, &notes)
}
