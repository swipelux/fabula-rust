//! Gmail through Google's API: one person's mailbox, or everyone's in a company.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use fabula_core::http::Request;
use fabula_core::protocol::{
    Adapter, AdapterError, AdapterInfo, Check, Coverage, Document, ErrorClass, ItemFailure, Mode, Out,
    ReadRequest, Stream, Timestamp,
};
use fabula_core::registry::{AdapterKind, SourceSetup};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    Automatic, ReadBy, automatic_schema, files_schema, first_day, id_from_headers, item, normalize,
    read_by_schema, sent_with, yes,
};
use crate::sources::google::{self, Google, Users};
use crate::sources::shape::text_at;

const SCOPE: &str = "https://www.googleapis.com/auth/gmail.readonly";
const STREAM: &str = "mail";
/// Everything but what the person threw away or has not sent.
const WANTED: &str = "-in:spam -in:trash -in:drafts -in:chats";
const UNWANTED: &[&str] = &["SPAM", "TRASH", "DRAFT", "CHAT", "SCHEDULED"];
/// A mailbox is listed a quarter of a year at a time, so that a read that is cut off goes on where it was.
const STRETCH: i64 = 91 * 86_400;
/// Gmail began in 2004.
const BEGINNING: i64 = 1_072_915_200;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    users: Users,
    #[serde(default)]
    since: Option<String>,
    /// More words for Gmail's own search: `-category:promotions`.
    #[serde(default)]
    query: String,
    #[serde(default)]
    read_by: ReadBy,
    #[serde(default = "yes")]
    files: bool,
    #[serde(default)]
    automatic: Automatic,
    #[serde(default = "address")]
    url: String,
    token_url: Option<String>,
    directory_url: Option<String>,
}

fn address() -> String {
    "https://gmail.googleapis.com/gmail/v1".into()
}

pub struct Gmail;

impl AdapterKind for Gmail {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            kind: "gmail".into(),
            title: "Gmail".into(),
            summary: "Mails of one person or of a whole company on Google Workspace. Each shows only to those who sent or got it, \
                      unless you say otherwise. A mail that several people have is one item."
                .into(),
            document_version: 3,
            config_schema: json!({
                "type": "object", "required": ["users"], "additionalProperties": false,
                "properties": {
                    "users": google::users_schema(),
                    "since": { "type": "string", "description": "The first day wanted: 2025-01-31. Without it, everything" },
                    "query": { "type": "string", "description": "More words for Gmail's search: -category:promotions" },
                    "read_by": read_by_schema(),
                    "files": files_schema(),
                    "automatic": automatic_schema(),
                    "url": { "type": "string", "default": address() },
                    "token_url": { "type": "string" }, "directory_url": { "type": "string" }
                }
            }),
            secrets: google::secrets(SCOPE),
        }
    }

    fn build(&self, source: SourceSetup) -> Result<Box<dyn Adapter>, AdapterError> {
        let config: Config = source.config()?;
        let google = Google::new(&source, SCOPE, config.token_url.clone(), config.directory_url.clone());
        Ok(Box::new(Reader { since: first_day(config.since.as_deref())?, config, google }))
    }

    fn shapes(&self, source: &SourceSetup) -> Result<String, AdapterError> {
        source.config::<Config>().map(|config| config.automatic.shapes())
    }
}

struct Reader {
    config: Config,
    since: Option<Timestamp>,
    google: Google,
}

/// How far a mailbox was read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Place {
    /// Google's number of the last change, from before the reading began.
    history: String,
    /// While it is being listed: everything before this second was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    listed_to: Option<i64>,
}

type Places = BTreeMap<String, Place>;

/// A read of every mailbox.
struct Round<'a> {
    this: &'a Reader,
    out: &'a mut dyn Out,
    places: Places,
    /// Messages of which nothing changed, named in this read by their own id: once is enough.
    named: BTreeSet<String>,
}

enum Fetched {
    Whole(Vec<u8>),
    /// Not wanted, or gone since it was listed.
    Nothing,
}

impl Reader {
    fn ask(&self, user: &str, what: &str) -> Request {
        Request::get(format!("{}/users/{user}/{what}", self.config.url.trim_end_matches('/')))
    }

    /// Every page of a list. None when the list is not there any more.
    fn pages(
        &self,
        user: &str,
        what: &str,
        query: &[(&str, String)],
        mut take: impl FnMut(&Value),
    ) -> Result<Option<()>, AdapterError> {
        let mut page: Option<String> = None;
        loop {
            let mut request = self.ask(user, what).query("maxResults", 500);
            for (name, value) in query {
                request = request.query(name, value);
            }
            if let Some(page) = &page {
                request = request.query("pageToken", page);
            }
            let Some(answer) = self.google.get(user, &request)? else { return Ok(None) };
            take(&answer);
            match text_at(&answer, "nextPageToken") {
                Some(next) if page.as_ref() != Some(&next) => page = Some(next),
                _ => return Ok(Some(())),
            }
        }
    }

    fn list(&self, user: &str, from: i64, to: i64) -> Result<Vec<String>, AdapterError> {
        let mut ids = Vec::new();
        let words = format!("{WANTED} after:{from} before:{to} {}", self.config.query);
        self.pages(user, "messages", &[("q", words.trim().to_owned())], |answer| {
            let page = answer["messages"].as_array().into_iter().flatten();
            ids.extend(page.filter_map(|message| text_at(message, "id")));
        })?;
        Ok(ids)
    }

    /// What was added since a number. None when Google no longer remembers that far back.
    fn added(&self, user: &str, since: &str) -> Result<Option<Vec<String>>, AdapterError> {
        let mut ids = BTreeSet::new();
        let query = [("startHistoryId", since.to_owned()), ("historyTypes", "messageAdded".to_owned())];
        let found = self.pages(user, "history", &query, |answer| {
            let changes = answer["history"].as_array().into_iter().flatten();
            let added = changes.flat_map(|change| change["messagesAdded"].as_array().into_iter().flatten());
            ids.extend(added.filter_map(|one| text_at(one, "message.id")));
        })?;
        Ok(found.map(|()| ids.into_iter().collect()))
    }

    fn fetch(&self, user: &str, id: &str) -> Result<Fetched, AdapterError> {
        let request = self.ask(user, &format!("messages/{id}")).query("format", "raw");
        let Some(message) = self.google.get(user, &request)? else { return Ok(Fetched::Nothing) };
        if unwanted(&message) {
            return Ok(Fetched::Nothing);
        }
        let raw = text_at(&message, "raw").unwrap_or_default();
        let bytes = URL_SAFE.decode(&raw).or_else(|_| URL_SAFE_NO_PAD.decode(&raw));
        bytes
            .map(Fetched::Whole)
            .map_err(|_| AdapterError::permanent("Google gave a mail that cannot be read"))
    }

    /// The id of a mail's item, without fetching the mail.
    fn own_id(&self, user: &str, id: &str) -> Result<Option<String>, AdapterError> {
        let mut request = self.ask(user, &format!("messages/{id}")).query("format", "metadata");
        for name in ["Message-ID", "Date", "From", "To", "Cc", "Subject"] {
            request = request.query("metadataHeaders", name);
        }
        let message = self.google.get(user, &request)?.filter(|message| !unwanted(message));
        let Some(message) = message else { return Ok(None) };
        let headers = message["payload"]["headers"].as_array().into_iter().flatten();
        let headers = headers.filter_map(|one| Some((text_at(one, "name")?, text_at(one, "value")?)));
        let lines: String = headers.map(|(name, value)| format!("{name}: {value}\r\n")).collect();
        Ok(id_from_headers(format!("{lines}\r\n").as_bytes()))
    }

    /// Google's number of the last change in a mailbox. None for an account that has no mailbox: Google answers that it does not take
    /// the request.
    fn history(&self, user: &str) -> Result<Option<String>, AdapterError> {
        match self.google.get(user, &self.ask(user, "profile")) {
            Ok(profile) => Ok(profile.and_then(|profile| text_at(&profile, "historyId"))),
            Err(error) if error.class == ErrorClass::Permanent => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl Round<'_> {
    /// Reads one mailbox: what was added, or all of it.
    fn mailbox(&mut self, user: &str, mode: Mode, known: Option<&Place>) -> Result<(), AdapterError> {
        let held = self.places.get(user).cloned();
        let Some(now) = self.this.history(user)? else {
            // Of one that had a mailbox, nothing is taken as deleted.
            let never = held.as_ref().or(known).is_none();
            return if never && self.this.config.users.may_lack_some() {
                Ok(())
            } else {
                Err(AdapterError::config("it has no Gmail mailbox; take it out of `users`"))
            };
        };
        if let (Mode::Changes, Some(Place { history, listed_to: None })) = (mode, &held)
            && let Some(ids) = self.this.added(user, history)?
        {
            self.give(user, &ids)?;
            return self.reached(user, Place { history: now, listed_to: None });
        }
        // Mails from before the last read are only named, when every one of them is known to be held.
        let new = match known.filter(|place| place.listed_to.is_none()) {
            Some(place) => self.this.added(user, &place.history)?,
            None => None,
        };
        // A listing that was cut off goes on with the number it began with.
        let begun = held.filter(|place| place.listed_to.is_some());
        let history = begun.as_ref().map_or(now, |place| place.history.clone());
        let first = self.this.since.map_or(BEGINNING, Timestamp::as_second);
        let mut from = begun.and_then(|place| place.listed_to).unwrap_or(first);
        let end = Timestamp::now().as_second() + 86_400;
        while from < end {
            let to = from + STRETCH;
            let ids = self.this.list(user, from, to)?;
            let (fetch, name): (Vec<String>, Vec<String>) =
                ids.into_iter().partition(|id| new.as_ref().is_none_or(|new| new.contains(id)));
            self.name(user, &name)?;
            self.give(user, &fetch)?;
            from = to;
            self.reached(
                user,
                Place { history: history.clone(), listed_to: Some(from).filter(|at| *at < end) },
            )?;
        }
        Ok(())
    }

    fn reached(&mut self, user: &str, place: Place) -> Result<(), AdapterError> {
        self.places.insert(user.to_owned(), place);
        self.out.checkpoint(json!(self.places))
    }

    fn name(&mut self, user: &str, ids: &[String]) -> Result<(), AdapterError> {
        for group in ids.chunks(200) {
            for id in self.this.google.for_each(group, |id| self.this.own_id(user, id)) {
                if let Some(id) = id?.filter(|id| self.named.insert(id.clone())) {
                    self.out.seen(&id)?;
                }
            }
        }
        Ok(())
    }

    fn give(&mut self, user: &str, ids: &[String]) -> Result<(), AdapterError> {
        for group in ids.chunks(200) {
            let found = self.this.google.for_each(group, |id| self.this.fetch(user, id));
            for (id, fetched) in group.iter().zip(found) {
                let bytes = match fetched {
                    Ok(Fetched::Whole(bytes)) => bytes,
                    Ok(Fetched::Nothing) => continue,
                    Err(error) if error.class == ErrorClass::Permanent => {
                        self.out.failed(ItemFailure { id: Some(id.clone()), error })?;
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                match item(
                    &bytes,
                    user,
                    self.this.config.read_by,
                    self.this.config.files,
                    &self.this.config.automatic,
                ) {
                    // Each copy is given: it may be read by the one in whose mailbox it lies.
                    Ok(item) => self.out.item(item)?,
                    Err(error) => self.out.failed(ItemFailure { id: Some(id.clone()), error })?,
                }
            }
        }
        Ok(())
    }
}

fn unwanted(message: &Value) -> bool {
    let mut labels = message["labelIds"].as_array().into_iter().flatten().filter_map(Value::as_str);
    labels.any(|label| UNWANTED.contains(&label))
}

fn places(cursor: Option<&Value>) -> Places {
    cursor.and_then(|cursor| serde_json::from_value(cursor.clone()).ok()).unwrap_or_default()
}

impl Adapter for Reader {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError> {
        let users = match self.google.users(&self.config.users) {
            Ok(users) => users,
            Err(error) => return Ok(vec![Check::failed("find the mailboxes", error.message)]),
        };
        let mut checks = vec![Check::ok(format!("find the mailboxes: {}", users.len()))];
        // One is enough to see whether the key works; a mailbox that is missing shows when it is read.
        if let Some(user) = users.first() {
            let what = format!("open the mailbox of {user}");
            checks.push(match self.history(user) {
                Ok(Some(_)) => Check::ok(what),
                Ok(None) => Check::failed(what, "it has no Gmail mailbox"),
                Err(error) => {
                    let fix = format!("{}; the key needs the scope {SCOPE}", error.message);
                    Check::failed(what, fix)
                }
            });
        }
        Ok(checks)
    }

    fn streams(&mut self) -> Result<Vec<Stream>, AdapterError> {
        Ok(vec![Stream { name: STREAM.into(), title: None, changes: true, closed: false }])
    }

    fn read(&mut self, ask: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError> {
        let users = self.google.users(&self.config.users)?;
        let known = places(ask.known.as_ref());
        let mut held = places(ask.cursor.as_ref());
        held.retain(|user, _| users.contains(user));
        let mut round = Round { this: self, out, places: held, named: BTreeSet::new() };
        let mut failed = None;
        for user in &users {
            match round.mailbox(user, ask.mode, known.get(user)) {
                Ok(()) => {}
                Err(error) if error.is_stopped() => return Err(error),
                // One mailbox that cannot be opened does not keep the others from being read.
                Err(error) => {
                    failed.get_or_insert(AdapterError {
                        message: format!("{user}: {}", error.message),
                        ..error
                    });
                }
            }
        }
        match failed {
            Some(error) => Err(error),
            None => Ok(Coverage { everything: ask.mode == Mode::Full }),
        }
    }

    fn normalize(&mut self, _: &str, id: &str, raw: &[u8]) -> Result<Document, AdapterError> {
        let mut document = normalize(raw, &self.config.automatic)?;
        if !id.starts_with("without-id-") {
            document.url = Some(format!(
                "https://mail.google.com/mail/#search/rfc822msgid%3A{}",
                encoded(sent_with(id))
            ));
        }
        Ok(document)
    }
}

/// A `Message-ID` as a part of an address.
fn encoded(id: &str) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte);
    id.bytes()
        .map(|byte| if plain(byte) { char::from(byte).to_string() } else { format!("%{byte:02X}") })
        .collect()
}
