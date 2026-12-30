use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{AdapterError, Document};

/// What an adapter is, before it has a config or a key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdapterInfo {
    /// The name a config uses: `kind = "github"`.
    pub kind: String,
    pub title: String,
    pub summary: String,
    /// Raise it whenever [`Adapter::normalize`] would give another document for the same raw item: every stored item of
    /// this kind is then parsed again.
    pub document_version: u32,
    /// JSON Schema of the source's `config` table. A setting by which the source says who may read what it gives has
    /// `"decides_readers": true` beside its type: when it changes, all is held until it was given again.
    pub config_schema: Value,
    #[serde(default)]
    pub secrets: Vec<SecretSpec>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretSpec {
    pub name: String,
    /// What it is, where to make one, and the least rights it needs.
    pub help: String,
    #[serde(default)]
    pub required: bool,
}

/// One line of a check: something that was tried, and what to do when it did not work.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub what: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

impl Check {
    pub fn ok(what: impl Into<String>) -> Self {
        Self { what: what.into(), ok: true, fix: None }
    }

    pub fn failed(what: impl Into<String>, fix: impl Into<String>) -> Self {
        Self { what: what.into(), ok: false, fix: Some(fix.into()) }
    }
}

/// A part of the source that is read on its own, with its own cursor: a repository, a mailbox, a table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stream {
    /// What it is known by for as long as it exists: an id where the source has one.
    pub name: String,
    /// What people call it, when that is not the name: a channel's name, which can change. A rule of the config may use either.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Whether [`Mode::Changes`] reads less than [`Mode::Full`].
    #[serde(default)]
    pub changes: bool,
    /// Nothing new will come, and who may read it stays as it is: a channel that was archived. It is not read, and what is held of it
    /// goes on showing as before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Everything the source holds now. The only read from which a deletion can be told.
    #[default]
    Full,
    /// What changed since the cursor. The host asks for it only when it has one.
    Changes,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReadRequest {
    pub stream: String,
    #[serde(default)]
    pub mode: Mode,
    /// What the adapter last gave to [`Out::checkpoint`], unchanged. The host does not look inside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<Value>,
    /// In a full read that is only made to notice deletions: the last cursor. Things that never change once they are there,
    /// such as mails, need not be fetched again: list them all, call [`Out::seen`] for those the cursor stands behind and
    /// give the rest. An adapter that does not look at it reads everything, which is right too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known: Option<Value>,
}

/// One thing as the source gave it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RawItem {
    /// The source's own id. Stable for as long as the thing exists, and one per thing within a stream.
    pub id: String,
    #[serde(flatten)]
    pub body: Body,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_at: Option<Timestamp>,
    #[serde(default)]
    pub readers: Readers,
}

/// The content, whole. JSON is stored with sorted keys, so the order a server happens to use makes no revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Body {
    Json(Value),
    Text(String),
}

impl Body {
    pub fn bytes(&self) -> Vec<u8> {
        match self {
            Self::Json(value) => {
                // Whether a map sorts its keys by itself hangs on what else is built into the program.
                let mut value = value.clone();
                value.sort_all_objects();
                value.to_string().into_bytes()
            }
            Self::Text(text) => text.clone().into_bytes(),
        }
    }
}

/// Who may read an item, as the source knows it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Readers {
    /// The source has no say, or lets everyone who is in it read this. The config decides.
    #[default]
    AsConfigured,
    /// These people only, by mail address.
    Only(Vec<String>),
    /// These people too, besides those that another copy of the item named: a mail that lies in several mailboxes.
    Also(Vec<String>),
    /// The source has a list and we could not read it. The item is held until we can.
    Unknown,
}

/// Why an adapter says an item is gone. Not being listed is not a reason: that is for the host to work out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoneBy {
    /// The source sent word of a deletion.
    Event,
    /// Asked for by id, the source said it does not exist.
    Lookup,
    /// The item itself is marked deleted.
    Mark,
}

/// An item that could not be read. The run goes on, and the cursor stays before it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemFailure {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub error: AdapterError,
}

/// What a finished read covered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coverage {
    /// Every item the source holds in this stream was given to [`Out::item`] or [`Out::seen`]. Say it only when the
    /// source's own paging ended and nothing was left out: what was not given is taken as deleted.
    pub everything: bool,
}

/// Where a read puts what it finds. Each call can fail with [`crate::ErrorClass::Stopped`]; pass it on with `?`.
pub trait Out {
    fn item(&mut self, item: RawItem) -> Result<(), AdapterError>;

    /// The source still holds this item and it did not change, so it was not fetched.
    fn seen(&mut self, id: &str) -> Result<(), AdapterError>;

    fn gone(&mut self, id: &str, by: GoneBy) -> Result<(), AdapterError>;

    /// Who may read everything of this stream, what was given at earlier reads too. For a source that keeps one list for all of
    /// it, such as a channel: say it at the start of each read, and a list that got shorter counts at once for the old items.
    fn readers(&mut self, readers: &Readers) -> Result<(), AdapterError>;

    fn failed(&mut self, failure: ItemFailure) -> Result<(), AdapterError>;

    /// Everything up to here was given. Saved with those items, and handed back at the next read.
    ///
    /// Take a cursor from before the reading starts, not after: what changes meanwhile is then read twice, not never.
    fn checkpoint(&mut self, cursor: Value) -> Result<(), AdapterError>;
}

pub trait Adapter: Send {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError>;

    fn streams(&mut self) -> Result<Vec<Stream>, AdapterError>;

    fn read(&mut self, ask: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError>;

    /// What one stored item says. The same bytes give the same document: no network, no clock, no config that can change
    /// without the source's name changing with it.
    fn normalize(&mut self, stream: &str, id: &str, raw: &[u8]) -> Result<Document, AdapterError>;
}
