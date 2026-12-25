//! The contract between Fabula and an adapter.
//!
//! An adapter talks to one outside system. It answers four questions: can we get in ([`Adapter::check`]), what is there to
//! read ([`Adapter::streams`]), what is new ([`Adapter::read`]), and what does one raw item say
//! ([`Adapter::normalize`]). It keeps no state. History, cursors, deletions and retries are the host's work.
//!
//! A built-in adapter implements the trait. Any other program speaks the same operations as JSON lines, see [`message`];
//! [`stdio::serve`] turns an [`Adapter`] into such a program.

mod adapter;
mod document;
mod error;
pub mod message;
pub mod stdio;

pub use adapter::{
    Adapter, AdapterInfo, Body, Check, Coverage, GoneBy, ItemFailure, Mode, Out, RawItem, ReadRequest,
    Readers, SecretSpec, Stream,
};
pub use document::{Document, DocumentKind, Key, Organisation, Party, PartyKind, Segment, SegmentRole};
pub use error::{AdapterError, ErrorClass};
pub use jiff::Timestamp;

/// Raised when a message changes in a way an older adapter would misread. New optional fields do not raise it.
pub const PROTOCOL: u32 = 1;
