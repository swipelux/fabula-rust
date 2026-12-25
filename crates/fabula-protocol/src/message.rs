//! The operations as JSON lines, for an adapter that is a program of its own.
//!
//! One JSON object a line, told apart by `type`. The host writes a [`ToAdapter`] and reads [`FromAdapter`]s until the one that
//! ends the operation: `info`, `ready`, `checks`, `streams`, `done`, `document` or `error`. Standard output carries messages
//! and nothing else; logs go to standard error.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    AdapterError, AdapterInfo, Check, Coverage, Document, GoneBy, ItemFailure, RawItem, ReadRequest, Readers,
    Stream,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToAdapter {
    /// Asked without a config: what are you.
    Info,
    /// Before any other operation. Secrets come here and nowhere else.
    Start {
        protocol: u32,
        config: Value,
        #[serde(default)]
        secrets: BTreeMap<String, String>,
    },
    Check,
    Streams,
    Read(ReadRequest),
    Normalize {
        stream: String,
        id: String,
        raw: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromAdapter {
    Info(AdapterInfo),
    Ready,
    Checks { checks: Vec<Check> },
    Streams { streams: Vec<Stream> },
    Item(RawItem),
    Seen { id: String },
    Gone { id: String, by: GoneBy },
    Readers { readers: Readers },
    Failed(ItemFailure),
    Checkpoint { cursor: Value },
    Done(Coverage),
    Document { document: Box<Document> },
    Error(AdapterError),
}
