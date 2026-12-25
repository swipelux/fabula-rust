//! Calendars, however they are fetched. An item is one meeting: of a meeting that repeats, one for each time it takes place.

pub mod google;
pub mod ics;

use std::collections::BTreeSet;

use fabula_core::protocol::{Document, DocumentKind, Key, Party, Readers, Segment, Timestamp};
use serde::Deserialize;
use serde_json::{Value, json};

const DAY: i64 = 86_400;

/// Someone asked to a meeting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Guest {
    name: Option<String>,
    email: String,
    host: bool,
    declined: bool,
}

/// A meeting, from whichever calendar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Meeting {
    title: Option<String>,
    about: Option<String>,
    place: Option<String>,
    link: Option<String>,
    starts: Option<Timestamp>,
    ends: Option<Timestamp>,
    all_day: bool,
    repeats: bool,
    guests: Vec<Guest>,
    /// There are more guests than are named.
    others_hidden: bool,
    /// Set when it is no meeting: a birthday, time kept free.
    other: Option<String>,
}

impl Meeting {
    fn document(self) -> Document {
        let mut fields = std::collections::BTreeMap::new();
        let mut set = |name: &str, value: Value| drop(fields.insert(name.to_owned(), value));
        if let Some(ends) = self.ends {
            set("ends_at", json!(ends));
        }
        for (name, value) in [("place", &self.place), ("link", &self.link)] {
            if let Some(value) = value {
                set(name, json!(value));
            }
        }
        for (name, value) in [("all_day", self.all_day), ("repeats", self.repeats)] {
            if value {
                set(name, json!(true));
            }
        }
        let declined: Vec<&str> =
            self.guests.iter().filter(|guest| guest.declined).map(|guest| guest.email.as_str()).collect();
        if !declined.is_empty() {
            set("declined", json!(declined.len()));
        }
        let mut seen = BTreeSet::new();
        let guests = self.guests.iter().filter(|guest| seen.insert(&guest.email));
        let parties: Vec<Party> = guests
            .map(|guest| Party {
                name: guest.name.clone(),
                keys: vec![Key::email(&guest.email)],
                role: Some(
                    if guest.host {
                        "host"
                    } else if guest.declined {
                        "declined"
                    } else {
                        "guest"
                    }
                    .into(),
                ),
                ..Party::default()
            })
            .collect();
        let alone =
            (parties.len() < 2 && !self.others_hidden).then(|| "nobody else was asked to it".to_owned());
        Document {
            kind: DocumentKind::Event,
            channel: "meeting".into(),
            title: Some(self.title.unwrap_or_else(|| "(no title)".into())),
            url: None,
            at: self.starts,
            parties,
            segments: self
                .about
                .filter(|about| !about.trim().is_empty())
                .map(Segment::body)
                .into_iter()
                .collect(),
            fields,
            noise: self.other.or(alone),
        }
    }
}

/// Who may read the meetings of a calendar, as far as the calendar can say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReadBy {
    /// Whoever was asked to it, and whose calendar it is.
    #[default]
    Participants,
    /// Everyone in the source's audience, but for meetings marked as private.
    Audience,
}

impl ReadBy {
    fn readers(
        self,
        private: bool,
        guests: impl IntoIterator<Item = String>,
        owner: Option<&str>,
    ) -> Readers {
        if self == Self::Audience && !private {
            return Readers::AsConfigured;
        }
        let owner = owner.map(str::to_lowercase);
        let all: BTreeSet<String> =
            guests.into_iter().map(|email| email.to_lowercase()).chain(owner).collect();
        Readers::Only(all.into_iter().collect())
    }
}

fn read_by_schema() -> Value {
    json!({ "type": "string", "enum": ["participants", "audience"], "default": "participants", "decides_readers": true,
            "description": "participants: each meeting shows to those of the audience who were asked to it. audience: to all of \
                            it, but for those marked as private" })
}

/// How a description is written: with HTML in it, by some calendars.
fn plain(text: &str) -> String {
    let has_marks = text.contains("</") || text.contains("<br");
    let text = if has_marks {
        html2text::from_read(text.as_bytes(), 10_000).unwrap_or_default()
    } else {
        text.to_owned()
    };
    text.trim().to_owned()
}

/// The first address of a video call in some text.
fn call_link(text: &str) -> Option<String> {
    let hosts = [
        "meet.google.com/",
        "zoom.us/",
        "teams.microsoft.com/",
        "teams.live.com/",
        "webex.com/",
        "whereby.com/",
    ];
    let mut words = text.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | ')' | '('));
    words
        .find(|word| word.starts_with("https://") && hosts.iter().any(|host| word.contains(host)))
        .map(ToOwned::to_owned)
}
