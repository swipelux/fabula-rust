use std::collections::BTreeMap;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What an item is, as far as anything after `parse` cares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentKind {
    /// People talked: a call, a mail, a day of a channel, an issue with its comments.
    Conversation,
    /// Someone wrote it to be read: a page, a file, a decision record.
    #[default]
    Text,
    /// A row a system keeps: a deal, an invoice, a customer. Its worth is in `fields`.
    Record,
    /// Something that happened at one moment: a payment, a deploy, a booking.
    Event,
}

/// One item in the one shape everything downstream reads.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    #[serde(default)]
    pub kind: DocumentKind,
    /// Where it was said, in one word a reader would use: `call`, `mail`, `chat`, `issue`, `doc`, `crm`.
    pub channel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Where a person can open it at the source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// When it was said or happened. Not when it was collected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parties: Vec<Party>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub segments: Vec<Segment>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, Value>,
    /// Set when no one should read it, with why: `automatic mail`, `bots only`. It is kept, and neither shown nor read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noise: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartyKind {
    #[default]
    Person,
    /// A program. Its words are never a quote for a claim.
    Bot,
}

/// Someone who took part. The host decides whose side they are on, from the company's own domains and people.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Party {
    #[serde(default)]
    pub kind: PartyKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<Key>,
    /// What they did here: `author`, `host`, `attendee`, `to`, `cc`, `owner`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Only what the source itself states. The host works out the rest from a mail domain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organisation: Option<Organisation>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Organisation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<Key>,
}

/// What identifies a person or an organisation in some system: `email`, `domain`, `github`, `crm_company`.
///
/// Two records with one key are one record, so a key is never a name or anything two people could share.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub kind: String,
    pub value: String,
}

impl Key {
    pub fn new(kind: impl Into<String>, value: impl Into<String>) -> Self {
        Self { kind: kind.into(), value: value.into() }
    }

    pub fn email(value: impl Into<String>) -> Self {
        Self::new("email", value)
    }

    pub fn domain(value: impl Into<String>) -> Self {
        Self::new("domain", value)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SegmentRole {
    /// Words of the item itself.
    #[default]
    Body,
    /// Copied from somewhere else: a quoted mail, a forwarded message. Read by people, never quoted as said here.
    Quoted,
    /// Written by the system: "Ann joined the channel".
    System,
    /// What a file says that came with it. Searched and shown, never quoted as said here: who wrote the file is not known.
    File,
}

/// A stretch of text by one speaker. In order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub text: String,
    /// The place of the speaker in `parties`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Timestamp>,
    #[serde(default)]
    pub role: SegmentRole,
}

impl Segment {
    pub fn body(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Self::default() }
    }

    pub fn by(speaker: usize, text: impl Into<String>) -> Self {
        Self { text: text.into(), speaker: Some(speaker), ..Self::default() }
    }
}
