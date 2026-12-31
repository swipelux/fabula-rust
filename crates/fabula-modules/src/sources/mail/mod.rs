//! Mail, however it is fetched. An item is one message: what never changes once it is sent. The same message in two mailboxes or
//! folders is one item, by its own `Message-ID`.

pub mod gmail;
pub mod imap;
mod quoted;

use std::collections::BTreeSet;

use fabula_core::protocol::{
    AdapterError, Body, Document, DocumentKind, Key, Party, PartyKind, RawItem, Readers, Segment,
    SegmentRole, Timestamp,
};
use mail_parser::{AddressList, Message, MessageParser, MessagePart, PartKind};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::files::{self, FileText};

/// Headers that say how a message travelled: another in each mailbox, and nothing about what was said.
const TRAVEL: &[&str] = &[
    "received",
    "return-path",
    "delivered-to",
    "authentication-results",
    "x-received",
    "x-original-to",
    "x-forwarded",
    "x-gm-",
    "x-google-smtp",
    "x-google-dkim",
    "x-ms-",
    "x-microsoft-",
    "x-forefront",
    "x-spam",
    "x-virus",
    "x-antiabuse",
    "arc-",
    "dkim-",
    "domainkey-",
    "mime-version",
    "content-",
];

/// Who writes with no person behind it, wherever it stands before the @: `cloud-noreply@`.
const NOBODY: &[&str] = &[
    "noreply",
    "no-reply",
    "no_reply",
    "donotreply",
    "do-not-reply",
    "mailer-daemon",
    "postmaster",
    "notifications",
    "notification",
];

/// Words that no person has before the @: alone, or as the last part of it, as in `team.news`.
const PROGRAMS: &[&str] = &[
    "notify",
    "notifier",
    "alert",
    "alerts",
    "bounce",
    "bounces",
    "news",
    "newsletter",
    "newsletters",
    "digest",
    "mailer",
    "robot",
    "automated",
    "updates",
];

/// What the services write into a mail that send for programs, thousands at a time.
const SENT_FOR_PROGRAMS: &[&str] =
    &["feedback-id", "x-ses-outgoing", "x-mailgun-sid", "x-sg-eid", "x-mc-user", "x-campaign-id"];

/// Senders that the company knows no person writes as: an address, `@shop.example` with all under it, or `billing@` at any place.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(transparent)]
struct Automatic(Vec<String>);

impl Automatic {
    fn names(&self, email: &str) -> bool {
        let (name, domain) = email.split_once('@').unwrap_or((email, ""));
        self.0.iter().map(|one| one.trim().to_lowercase()).any(|one| match one.split_once('@') {
            Some(("", at)) => domain == at || domain.strip_suffix(at).is_some_and(|sub| sub.ends_with('.')),
            Some((who, "")) => who == name,
            _ => one == email,
        })
    }

    /// What these say of a source's documents: another list tells what is stored anew.
    fn shapes(&self) -> String {
        json!(self).to_string()
    }
}

fn automatic_schema() -> serde_json::Value {
    json!({ "type": "array", "items": { "type": "string" },
            "description": "Senders no person writes as, beside those that can be told by themselves: \"bot@shop.example\", \
                            \"@shop.example\" or \"billing@\". Their mails are kept and not shown" })
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Address {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    email: String,
}

/// A message as it is kept: everything a person can read in it. Of what is attached the name, and the text where it has one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Letter {
    /// The id it was sent with.
    id: String,
    #[serde(skip)]
    item: String,
    date: Option<Timestamp>,
    subject: Option<String>,
    from: Vec<Address>,
    to: Vec<Address>,
    cc: Vec<Address>,
    /// Every other header, but for those of its travel.
    headers: Vec<(String, String)>,
    text: Option<String>,
    html: Option<String>,
    attachments: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    files: Vec<FileText>,
}

fn addresses(list: Option<AddressList<'_>>) -> Vec<Address> {
    let mailboxes = list.into_iter().flat_map(|list| list.mailboxes().collect::<Vec<_>>());
    let whole = mailboxes.filter_map(|one| {
        let email = one.address().filter(|email| email.contains('@'))?.trim().to_lowercase();
        let name = one.name().map(|name| name.trim().trim_matches(['"', '\'']).to_owned());
        Some(Address { name: name.filter(|name| !name.is_empty() && !name.contains('@')), email })
    });
    whole.collect()
}

fn when(message: &Message<'_>) -> Option<Timestamp> {
    let date = message.date().filter(mail_parser::DateTime::is_valid)?;
    Timestamp::from_second(date.to_timestamp()).ok()
}

/// The id a message was sent with. One that has none gets one from what identifies it, the same in every mailbox.
fn id_of(message: &Message<'_>) -> String {
    let given = message.message_id().map(str::trim).filter(|id| !id.is_empty());
    given.map_or_else(
        || {
            let from = addresses(message.from()).into_iter().map(|one| one.email).collect::<String>();
            let date = when(message).map(|at| at.to_string()).unwrap_or_default();
            let parts = [&*date, &*from, message.subject().unwrap_or_default()];
            format!("without-id-{}", fabula_core::id::hash_parts(&parts))
        },
        ToOwned::to_owned,
    )
}

/// A message as an item: the id it was sent with, and what tells it from another that bears the same id. A program may give all its
/// mails one id, and anyone may send a mail with the id of another. Made of what a listing of headers gives too.
fn item_id(message: &Message<'_>) -> String {
    let list = |list: Option<AddressList<'_>>| {
        let mut emails: Vec<String> = addresses(list).into_iter().map(|one| one.email).collect();
        emails.sort_unstable();
        emails.dedup();
        emails.join(" ")
    };
    let date = when(message).map(|at| at.to_string()).unwrap_or_default();
    let parts = [date, list(message.from()), list(message.to()), list(message.cc())];
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    format!("{}/{}", id_of(message), &fabula_core::id::hash_parts(&parts)[..12])
}

/// The id a message was sent with, from that of its item.
fn sent_with(item: &str) -> &str {
    item.rsplit_once('/').map_or(item, |(id, _)| id)
}

/// The id of a message of which only the headers were fetched.
fn id_from_headers(headers: &[u8]) -> Option<String> {
    MessageParser::default().parse(headers).map(|message| item_id(&message))
}

impl Letter {
    fn read(bytes: &[u8], with_files: bool, known: &Automatic) -> Result<Self, AdapterError> {
        let message = MessageParser::default()
            .parse(bytes)
            .ok_or_else(|| AdapterError::permanent("not a mail message"))?;
        let named = ["message-id", "date", "subject", "from", "to", "cc", "bcc"];
        let headers = message.headers().iter().filter_map(|header| {
            let name = header.raw_name().trim().to_lowercase();
            let travel = TRAVEL.iter().any(|start| name.starts_with(start));
            let value = String::from_utf8_lossy(header.raw_value());
            let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
            (!travel && !named.contains(&&*name)).then_some((name, value))
        });
        let own = |html: bool| {
            let parts =
                if html { message.html_body().collect::<Vec<_>>() } else { message.text_body().collect() };
            let fits = |kind: PartKind<'_>| {
                if html { matches!(kind, PartKind::Html) } else { matches!(kind, PartKind::Text) }
            };
            let place = parts.iter().position(|part| fits(part.kind()))?;
            let text = if html { message.body_html(place) } else { message.body_text(place) };
            text.map(|text| text.replace("\r\n", "\n").trim().to_owned()).filter(|text| !text.is_empty())
        };
        let attachments = message.attachments().map(|part| {
            part.attachment_name().map_or_else(|| "a file with no name".to_owned(), ToOwned::to_owned)
        });
        let mut letter = Self {
            id: id_of(&message),
            item: item_id(&message),
            date: when(&message),
            subject: message.subject().map(|subject| subject.trim().to_owned()),
            from: addresses(message.from()),
            to: addresses(message.to()),
            cc: addresses(message.cc()),
            headers: headers.collect(),
            text: own(false),
            html: own(true),
            attachments: attachments.collect(),
            files: Vec::new(),
        };
        // What no person wrote is shown to nobody, and neither is what came with it.
        if with_files && letter.automatic(known).is_none() {
            letter.files = message.attachments().filter_map(|part| file(&part)).collect();
        }
        Ok(letter)
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(held, _)| held == name).map(|(_, value)| value.as_str())
    }

    /// Why no person wrote it, if none did.
    fn automatic(&self, known: &Automatic) -> Option<&'static str> {
        let email = self.from.first().map(|one| one.email.as_str());
        let sender = email.map(|email| email.split('@').next().unwrap_or_default());
        let program =
            |name: &str| PROGRAMS.contains(&name.rsplit(['.', '_', '+', '-']).next().unwrap_or(name));
        // A help desk sends through the same services, and there a person answers.
        let sent_for = SENT_FOR_PROGRAMS.iter().any(|name| self.header(name).is_some())
            && self.header("in-reply-to").is_none();
        let answered = self.header("auto-submitted").is_some_and(|value| !value.starts_with("no"));
        let precedence = self.header("precedence").map(str::to_lowercase).unwrap_or_default();
        // A group of colleagues sends as a list, and people write in it.
        let group = self.header("x-google-group-id").is_some();
        let list = self.header("list-unsubscribe").is_some() || self.header("list-id").is_some();
        // The meeting itself is in the calendar. A mail that says so again would only bury what people wrote.
        let calendar = self.header("x-google-calendar-notification").is_some()
            || self.header("content-class").is_some_and(|class| class.ends_with("calendarmessage"));
        match sender {
            None => Some("no sender"),
            _ if calendar => Some("a notice of a calendar"),
            Some(name) if NOBODY.iter().any(|nobody| name.contains(nobody)) || program(name) => {
                Some("automatic mail")
            }
            _ if answered || self.header("x-autoreply").is_some() => Some("automatic mail"),
            _ if email.is_some_and(|email| known.names(email)) || (sent_for && !group) => {
                Some("automatic mail")
            }
            _ if ["bulk", "junk"].contains(&&*precedence) || (list && !group) => {
                Some("a newsletter or a mailing list")
            }
            _ => None,
        }
    }

    /// The conversation it belongs to: the first message of it.
    fn thread(&self) -> String {
        let first = |name: &str| {
            let ids = self.header(name)?.split_whitespace().next()?;
            Some(ids.trim_matches(['<', '>', ',']).to_owned()).filter(|id| !id.is_empty())
        };
        first("references").or_else(|| first("in-reply-to")).unwrap_or_else(|| self.id.clone())
    }

    fn words(&self) -> String {
        let plain = |html: &String| html2text::from_read(html.as_bytes(), 10_000).unwrap_or_default();
        // Some programs put their HTML into the part that is for plain text.
        let marks = |text: &&String| text.matches("</").count() > 10;
        match (&self.text, &self.html) {
            (Some(text), html) if marks(&text) => plain(html.as_ref().unwrap_or(text)),
            (Some(text), _) => text.clone(),
            (None, Some(html)) => plain(html),
            (None, None) => String::new(),
        }
    }

    fn document(&self, known: &Automatic) -> Document {
        let mut parties: Vec<Party> = Vec::new();
        let bot = self.automatic(known).is_some();
        for (role, list) in [("author", &self.from), ("to", &self.to), ("cc", &self.cc)] {
            for one in list {
                let key = Key::email(&one.email);
                if parties.iter().any(|party| party.keys.contains(&key)) {
                    continue;
                }
                let kind = if bot && role == "author" { PartyKind::Bot } else { PartyKind::Person };
                let (name, role) = (one.name.clone(), Some(role.to_owned()));
                parties.push(Party { kind, name, keys: vec![key], role, organisation: None });
            }
        }
        let author = (!self.from.is_empty()).then_some(0);
        let segments = quoted::split(&self.words()).into_iter().map(|(role, text)| Segment {
            text,
            speaker: author.filter(|_| role == SegmentRole::Body),
            at: None,
            role,
        });
        let segments: Vec<Segment> = segments.chain(self.files.iter().flat_map(FileText::segments)).collect();
        let mut fields = [("thread".to_owned(), json!(self.thread()))]
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>();
        if !self.attachments.is_empty() {
            fields.insert("attachments".into(), json!(self.attachments));
        }
        let empty = !segments.iter().any(|segment| segment.role == SegmentRole::Body);
        let noise = self
            .automatic(known)
            .or_else(|| (empty && self.attachments.is_empty()).then_some("an empty mail"));
        Document {
            kind: DocumentKind::Conversation,
            channel: "mail".into(),
            title: Some(self.subject.clone().unwrap_or_else(|| "(no subject)".into())),
            url: None,
            at: self.date,
            parties,
            segments,
            fields,
            noise: noise.map(ToOwned::to_owned),
        }
    }
}

/// What a file says that came with a mail. None for a picture and whatever else has no text.
fn file(part: &MessagePart<'_>) -> Option<FileText> {
    let kind = part.content_type();
    let mime = kind.map(|kind| format!("{}/{}", kind.ctype(), kind.subtype().unwrap_or_default()));
    // A text comes in the letters its sender uses, which the mail tells and the file does not.
    let data = part.text().map_or_else(|| part.decoded().into_owned(), |text| text.into_owned().into_bytes());
    files::read(part.attachment_name()?, &mime.unwrap_or_default(), &data)
}

fn files_schema() -> serde_json::Value {
    json!({ "type": "boolean", "default": true,
            "description": "Whether the text of what is attached is kept and searched: PDF, Word, Excel, PowerPoint and plain files" })
}

const fn yes() -> bool {
    true
}

/// Who may read the mails of a mailbox, as far as the mailbox can say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadBy {
    /// Whoever sent it or got it, and whose mailbox it is. No one is shown a colleague's mail.
    #[default]
    Participants,
    /// Everyone in the source's audience: for a mailbox a team shares.
    Audience,
}

fn read_by_schema() -> serde_json::Value {
    json!({ "type": "string", "enum": ["participants", "audience"], "default": "participants", "decides_readers": true,
            "description": "participants: each mail shows to those of the audience who sent or got it. audience: to all of it, \
                            for a mailbox a team shares" })
}

/// A message as an item, from the mailbox of `owner`.
fn item(
    bytes: &[u8],
    owner: &str,
    read_by: ReadBy,
    with_files: bool,
    known: &Automatic,
) -> Result<RawItem, AdapterError> {
    let letter = Letter::read(bytes, with_files, known)?;
    let readers = match read_by {
        ReadBy::Audience => Readers::AsConfigured,
        ReadBy::Participants => {
            let named = letter.from.iter().chain(&letter.to).chain(&letter.cc).map(|one| one.email.clone());
            let all: BTreeSet<String> = named.chain([owner.to_lowercase()]).collect();
            // Whom a group stands for, its mailboxes tell: each adds its owner.
            Readers::Also(all.into_iter().collect())
        }
    };
    let body = serde_json::to_value(&letter).map_err(|error| AdapterError::permanent(error.to_string()))?;
    Ok(RawItem { id: letter.item, body: Body::Json(body), changed_at: letter.date, readers })
}

fn normalize(raw: &[u8], known: &Automatic) -> Result<Document, AdapterError> {
    let letter: Letter =
        serde_json::from_slice(raw).map_err(|error| AdapterError::permanent(error.to_string()))?;
    Ok(letter.document(known))
}

/// The first day mails are wanted from, as `2025-01-31`.
fn first_day(since: Option<&str>) -> Result<Option<Timestamp>, AdapterError> {
    let day = |text: &str| {
        let day = super::shape::date(&json!(text)).filter(|_| text.len() == 10);
        day.ok_or_else(|| AdapterError::config(format!("`since` is a day like 2025-01-31, not `{text}`")))
    };
    since.map(day).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Automatic = Automatic(Vec::new());

    const MAIL: &str = "Message-ID: <a1@fund.test>\r\nDate: Mon, 5 Jan 2026 10:00:00 +0100\r\n\
        From: \"Reed, Vic\" <Vic@Fund.test>\r\nTo: Ann Lee <ann@acme.test>\r\nCc: ann@acme.test, ben@acme.test\r\n\
        Subject: =?utf-8?q?Invoices_in_=E2=82=AC?=\r\nReceived: from x by y\r\nReferences: <a0@acme.test> <a00@acme.test>\r\n\
        Content-Type: text/plain; charset=utf-8\r\n\r\nWe need them in euros.\r\n\r\nOn 2 Jan 2026, Ann Lee wrote:\r\n\
        > In dollars?\r\n";

    fn letter(change: &[(&str, &str)]) -> Letter {
        let text = change.iter().fold(MAIL.to_owned(), |text, (old, new)| {
            assert!(text.contains(old), "{old}");
            text.replace(old, new)
        });
        Letter::read(text.as_bytes(), true, &NONE).unwrap()
    }

    #[test]
    fn a_mail_has_its_people_its_words_and_its_thread() {
        let document = letter(&[]).document(&NONE);
        assert_eq!(document.title.as_deref(), Some("Invoices in €"));
        assert_eq!(document.at.unwrap().to_string(), "2026-01-05T09:00:00Z");
        let people: Vec<_> =
            document.parties.iter().map(|one| (&*one.keys[0].value, one.role.as_deref().unwrap())).collect();
        assert_eq!(people, [("vic@fund.test", "author"), ("ann@acme.test", "to"), ("ben@acme.test", "cc")]);
        assert_eq!(document.segments[0].text, "We need them in euros.");
        assert_eq!(document.segments[1].role, SegmentRole::Quoted);
        assert_eq!(document.fields["thread"], "a0@acme.test");
        assert_eq!(document.noise, None);
    }

    #[test]
    fn how_it_travelled_makes_no_other_item() {
        let there = letter(&[("Received: from x by y", "Received: from z by q\r\nX-Gm-Message-State: 1")]);
        assert_eq!(letter(&[]), there);
    }

    #[test]
    fn what_no_person_wrote_is_noise() {
        let noise = |old: &str, new: &str| letter(&[(old, new)]).document(&NONE).noise;
        assert!(noise("Vic@Fund.test", "no-reply@fund.test").is_some());
        assert!(noise("Subject:", "List-Unsubscribe: <https://x>\r\nSubject:").is_some());
        assert!(noise("Subject:", "Auto-Submitted: auto-replied\r\nSubject:").is_some());
        assert!(noise("Subject:", "Auto-Submitted: no\r\nSubject:").is_none());
        // Colleagues writing in a group of their own.
        let group = "List-ID: <team.acme.test>\r\nX-Google-Group-Id: 7\r\nPrecedence: list\r\nSubject:";
        assert!(noise("Subject:", group).is_none());
    }

    #[test]
    fn a_mail_without_an_id_has_the_same_one_everywhere() {
        let bare = MAIL.replace("Message-ID: <a1@fund.test>\r\n", "");
        let whole = Letter::read(bare.as_bytes(), true, &NONE).unwrap().item;
        let headers = bare.split("\r\n\r\n").next().unwrap();
        assert_eq!(id_from_headers(format!("{headers}\r\n\r\n").as_bytes()), Some(whole.clone()));
        assert!(whole.starts_with("without-id-"));
    }

    #[test]
    fn its_readers_are_those_who_had_it() {
        let readers = |read_by| item(MAIL.as_bytes(), "Eve@acme.test", read_by, true, &NONE).unwrap().readers;
        let all = ["ann@acme.test", "ben@acme.test", "eve@acme.test", "vic@fund.test"];
        assert_eq!(readers(ReadBy::Participants), Readers::Also(all.map(String::from).to_vec()));
        assert_eq!(readers(ReadBy::Audience), Readers::AsConfigured);
    }

    #[test]
    fn a_mail_in_html_only_is_read_too() {
        let html = letter(&[
            ("text/plain", "text/html"),
            ("We need them in euros.", "<p>We need them in <b>euros</b>.</p>"),
            ("> In dollars?", "<blockquote>In dollars?</blockquote>"),
        ]);
        assert_eq!(html.text, None);
        let document = html.document(&NONE);
        assert!(document.segments[0].text.contains("euros"), "{document:?}");
        assert!(document.segments.iter().any(|one| one.role == SegmentRole::Quoted), "{document:?}");
    }

    #[test]
    fn what_a_program_sends_is_told_by_its_sender_or_by_who_sent_it_for_it() {
        let from = |email: &str, more: &str, known: &Automatic| {
            let changed = [
                ("Vic@Fund.test", email),
                ("Received: from x by y", more),
                ("\r\nReferences: <a0@acme.test> <a00@acme.test>", ""),
            ];
            letter(&changed).document(known).noise
        };
        let plain = |email: &str| from(email, "X-Mailer: y", &NONE).is_some();
        for program in [
            "alerts@bank.test",
            "cloud-noreply@code.test",
            "team.news@shop.test",
            "x-bounces@shop.test",
            "notifications@code.test",
        ] {
            assert!(plain(program), "{program}");
        }
        for person in
            ["vic@fund.test", "jnews@fund.test", "hello@fund.test", "billing@fund.test", "news.vic@fund.test"]
        {
            assert!(!plain(person), "{person}");
        }
        assert!(from("vic@fund.test", "Feedback-ID: 1:2:3", &NONE).is_some());
        // A person at a help desk answers through the same service, and a group passes on what a person wrote.
        assert_eq!(from("vic@fund.test", "Feedback-ID: 1:2:3\r\nIn-Reply-To: <q@acme.test>", &NONE), None);
        assert_eq!(from("vic@fund.test", "Feedback-ID: 1:2:3\r\nX-Google-Group-Id: 7", &NONE), None);

        let known = Automatic(vec!["billing@".into(), "@Shop.test".into(), "bot@fund.test".into()]);
        let told = |email: &str| from(email, "X-Mailer: y", &known).is_some();
        for program in ["billing@fund.test", "ann@shop.test", "ann@mail.shop.test", "bot@fund.test"] {
            assert!(told(program), "{program}");
        }
        assert!(!told("ann@workshop.test") && !told("vic@fund.test"));
    }
}
