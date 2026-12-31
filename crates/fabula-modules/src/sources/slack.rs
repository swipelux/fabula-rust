//! Slack channels. An item is one day of one channel, with the replies to that day's messages: enough to follow what was said.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use fabula_core::http::{Http, Request};
use fabula_core::protocol::{
    Adapter, AdapterError, AdapterInfo, Body, Check, Coverage, Document, DocumentKind, ErrorClass, GoneBy,
    Key, Mode, Out, Party, PartyKind, RawItem, ReadRequest, Readers, SecretSpec, Segment, SegmentRole,
    Stream, Timestamp,
};
use fabula_core::registry::{AdapterKind, SourceSetup};
use serde::Deserialize;
use serde_json::{Value, json};

use super::shape::text_at;
use crate::files::{self, FileText};
use crate::slack::accepted;

const DAY: i64 = 86_400;
/// What Slack says of a user it will not tell us of.
const STRANGERS: [&str; 2] = [": user_not_found", ": user_not_visible"];

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    /// Names without `#`. Without it, every channel the token is in.
    #[serde(default)]
    channels: Vec<String>,
    /// Private channels are read too.
    #[serde(default)]
    private: bool,
    #[serde(default)]
    read_by: ReadBy,
    /// How many days back a new reply or an edit is still noticed between two full reads.
    #[serde(default = "week")]
    look_back_days: i64,
    /// The first day wanted: `2025-01-31`. Without it, everything.
    since: Option<String>,
    /// The least time between two requests. Slack counts them by app, so another program that uses the same one needs its share.
    #[serde(default)]
    pause_ms: u64,
    /// The text of the files that were put into a channel. It takes the right `files:read`.
    #[serde(default)]
    files: bool,
    #[serde(default = "address")]
    url: String,
}

/// Who may read a private channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReadBy {
    /// Its own members.
    #[default]
    Members,
    /// Everyone in the source's audience, as with a public one: for a company whose channels are open to all of it.
    Audience,
}

const fn week() -> i64 {
    7
}

fn address() -> String {
    "https://slack.com/api".into()
}

pub struct Slack;

impl AdapterKind for Slack {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            kind: "slack".into(),
            title: "Slack".into(),
            summary: "Channels, one item a day, with replies. A private channel shows only to its members, unless you say otherwise. \
                      Direct messages are never read."
                .into(),
            document_version: 2,
            config_schema: json!({
                "type": "object", "additionalProperties": false,
                "properties": {
                    "channels": { "type": "array", "items": { "type": "string" }, "description": "Names without #; without \
                                  it, every channel the token is in" },
                    "private": { "type": "boolean", "default": false, "description": "Whether private channels that the token is in \
                                 are read" },
                    "read_by": { "type": "string", "enum": ["members", "audience"], "default": "members", "decides_readers": true,
                                 "description": "members: a private channel shows to its own members. audience: to all of the \
                                 audience, as a public one does" },
                    "look_back_days": { "type": "integer", "default": 7 },
                    "since": { "type": "string", "description": "The first day wanted: 2025-01-31. Without it, everything" },
                    "pause_ms": { "type": "integer", "default": 0, "description": "The least time between two requests. Slack \
                                  allows about 50 a minute for each app: leave room when another program uses the same one" },
                    "files": { "type": "boolean", "default": false, "description": "Whether the text of files is kept and searched: \
                               PDF, Word, Excel, PowerPoint and plain ones. The token needs files:read" },
                    "url": { "type": "string", "default": address() }
                }
            }),
            secrets: vec![SecretSpec {
                name: "token".into(),
                help: "A bot token (xoxb-) with channels:read, channels:history, users:read and users:read.email; for private \
                       channels also groups:read and groups:history, and for the text of files files:read."
                    .into(),
                required: true,
            }],
        }
    }

    fn build(&self, source: SourceSetup) -> Result<Box<dyn Adapter>, AdapterError> {
        let token = source.secret("token").map(ToOwned::to_owned);
        let config: Config = source.config()?;
        Ok(Box::new(Reader {
            first: config.since.as_deref().map(first_second).transpose()?.unwrap_or_default(),
            http: source
                .http
                .with_header("authorization", format!("Bearer {}", token.as_deref().unwrap_or_default()))
                .with_pause(Duration::from_millis(config.pause_ms)),
            config,
            token: token.map(|_| ()),
            people: BTreeMap::new(),
        }))
    }
}

/// When a day of the config begins.
fn first_second(day: &str) -> Result<i64, AdapterError> {
    let begins = format!("{day}T00:00:00Z").parse::<Timestamp>();
    begins
        .map(Timestamp::as_second)
        .map_err(|_| AdapterError::config(format!("`since` is a day such as 2025-01-31, not `{day}`")))
}

struct Reader {
    config: Config,
    /// Nothing before it is read.
    first: i64,
    http: Http,
    token: Result<(), AdapterError>,
    /// Asked once each: who a user id is.
    people: BTreeMap<String, Value>,
}

struct Channel {
    /// The stream's name too: one that is renamed stays the same, and another that takes its name is another.
    id: String,
    name: String,
    private: bool,
    /// It is archived, and the app is not in it. Anyone in the workspace can still read it: what is held of it stays as it is.
    closed: bool,
}

impl Reader {
    fn call(&self, method: &str, query: &[(&str, &str)]) -> Result<Value, AdapterError> {
        self.token.clone()?;
        let mut request = Request::get(format!("{}/{method}", self.config.url.trim_end_matches('/')));
        for (name, value) in query {
            request = request.query(name, value);
        }
        accepted(method, self.http.send(&request)?.json()?)
    }

    /// Every page of a list.
    fn all(&self, method: &str, query: &[(&str, &str)], list: &str) -> Result<Vec<Value>, AdapterError> {
        let mut found = Vec::new();
        let mut cursor = String::new();
        loop {
            let mut query = query.to_vec();
            query.push(("limit", "200"));
            if !cursor.is_empty() {
                query.push(("cursor", &cursor));
            }
            let answer = self.call(method, &query)?;
            let page = answer[list].as_array();
            found.extend(
                page.ok_or_else(|| AdapterError::permanent(format!("{method} gave no {list}")))?
                    .iter()
                    .cloned(),
            );
            match text_at(&answer, "response_metadata.next_cursor") {
                Some(next) if next != cursor => cursor = next,
                _ => return Ok(found),
            }
        }
    }

    /// Without mail addresses nobody can be told from an outsider, and a private channel's members cannot be named. Without the right to
    /// files Slack gives a page to sign in on in place of each.
    fn lacks(&self) -> Result<Vec<Check>, AdapterError> {
        let request = Request::get(format!("{}/auth.test", self.config.url.trim_end_matches('/')));
        let answer = self.http.send(&request)?;
        let lacks = |right: &str| {
            let rights = answer.header("x-oauth-scopes");
            rights.is_some_and(|rights| !rights.split(',').any(|one| one.trim() == right))
        };
        let fix = "give the token users:read.email; without it nobody here is tied to a mail address, whose side they are on is \
                   not known, and private channels stay held";
        let addresses = lacks("users:read.email").then(|| Check::failed("see mail addresses", fix));
        let files = (self.config.files && lacks("files:read"))
            .then(|| Check::failed("read files", "give the token files:read, or say `files = false`"));
        Ok(addresses.into_iter().chain(files).collect())
    }

    fn channels(&self) -> Result<Vec<Channel>, AdapterError> {
        let kinds = if self.config.private { "public_channel,private_channel" } else { "public_channel" };
        let all =
            self.all("conversations.list", &[("types", kinds), ("exclude_archived", "false")], "channels")?;
        let wanted = |channel: &Channel| {
            self.config.channels.is_empty() || self.config.channels.contains(&channel.name)
        };
        let channels = all.iter().filter_map(|channel| {
            let private = channel["is_private"] == true;
            let member = channel["is_member"] == true;
            let closed = channel["is_archived"] == true && !private && !member;
            (member || closed).then_some(())?;
            Some(Channel { id: text_at(channel, "id")?, name: text_at(channel, "name")?, private, closed })
        });
        Ok(channels.filter(wanted).collect())
    }

    /// The members of a private channel, by address. One address we cannot see makes the list unknown, not shorter.
    fn readers(&mut self, channel: &Channel) -> Result<Readers, AdapterError> {
        if !channel.private || self.config.read_by == ReadBy::Audience {
            return Ok(Readers::AsConfigured);
        }
        let mut list = Vec::new();
        for member in self.all("conversations.members", &[("channel", &channel.id)], "members")? {
            let Some(id) = member.as_str() else { return Ok(Readers::Unknown) };
            let person = self.person(id)?;
            match text_at(&person, "email") {
                // By the id too, for someone whose address here is another than in the config.
                Some(email) => list.extend([email, format!("slack:{id}")]),
                None if person["bot"] == true => {}
                None => return Ok(Readers::Unknown),
            }
        }
        Ok(Readers::Only(list))
    }

    fn person(&mut self, id: &str) -> Result<Value, AdapterError> {
        if let Some(held) = self.people.get(id) {
            return Ok(held.clone());
        }
        let user = match self.call("users.info", &[("user", id)]) {
            Ok(mut answer) => answer["user"].take(),
            // Someone of another workspace, or whom Slack no longer knows. What they wrote stands without a name, and a private
            // channel they are in stays held, as nobody can say who they are.
            Err(error) if STRANGERS.iter().any(|one| error.message.ends_with(one)) => Value::Null,
            Err(error) => return Err(error),
        };
        let name = ["profile.real_name", "real_name", "name"].iter().find_map(|place| text_at(&user, place));
        let person = json!({
            "name": name,
            "email": text_at(&user, "profile.email"),
            "bot": user["is_bot"] == true || id == "USLACKBOT",
        });
        self.people.insert(id.to_owned(), person.clone());
        Ok(person)
    }

    /// A channel's messages from a moment on, each with its replies.
    fn messages(&self, channel: &str, from: i64) -> Result<Vec<Value>, AdapterError> {
        let oldest = from.to_string();
        let mut messages =
            self.all("conversations.history", &[("channel", channel), ("oldest", &oldest)], "messages")?;
        for message in &mut messages {
            if message["reply_count"].as_i64().unwrap_or_default() > 0 {
                let root = text_at(message, "ts").unwrap_or_default();
                let thread =
                    self.all("conversations.replies", &[("channel", channel), ("ts", &root)], "messages")?;
                message["replies"] =
                    thread.into_iter().filter(|reply| reply["ts"] != root.as_str()).collect();
            }
        }
        Ok(messages)
    }

    /// Puts what they say with the files of a message and of its replies.
    fn read_files(&self, message: &mut Value) -> Result<(), AdapterError> {
        for file in message["files"].as_array_mut().into_iter().flatten() {
            if let Some(found) = self.file(file)? {
                file["says"] = json!(found);
            }
        }
        message["replies"].as_array_mut().into_iter().flatten().try_for_each(|reply| self.read_files(reply))
    }

    fn file(&self, file: &Value) -> Result<Option<FileText>, AdapterError> {
        let name = text_at(file, "name").unwrap_or_default();
        let mime = text_at(file, "mimetype").unwrap_or_default();
        // One that lies elsewhere, such as a link to a drive, has an address where our key must not go.
        let address = text_at(file, "url_private_download").filter(|address| self.is_slacks(address));
        let Some((address, ending)) = address.zip(files::ending(&name, &mime)) else { return Ok(None) };
        let answer = match self.http.send(&Request::file(address)) {
            Ok(answer) => answer,
            // One that is closed to us holds up nothing else.
            Err(error) if matches!(error.class, ErrorClass::Permanent | ErrorClass::Auth) => {
                return Ok(Some(refused(name)));
            }
            Err(error) => return Err(error),
        };
        let page = answer.header("content-type").is_some_and(|kind| kind.starts_with("text/html"));
        if answer.is_missing() || page && !ending.starts_with("htm") {
            return Ok(Some(refused(name)));
        }
        Ok(files::read(&name, &mime, &answer.bytes))
    }

    fn is_slacks(&self, address: &str) -> bool {
        let host =
            |address: &str| Some(address.split_once("://")?.1.split(['/', '?', '#']).next()?.to_lowercase());
        let there = host(address);
        there == host(&self.config.url)
            || address.starts_with("https://")
                && there.is_some_and(|host| host.ends_with(".slack.com") && !host.contains('@'))
    }

    fn day(
        &mut self,
        channel: &Channel,
        day: i64,
        mut said: Vec<Value>,
        readers: &Readers,
    ) -> Result<RawItem, AdapterError> {
        said.sort_by_key(|message| text_at(message, "ts"));
        if self.config.files {
            said.iter_mut().try_for_each(|message| self.read_files(message))?;
        }
        let said: Vec<Value> = said.iter().map(essence).collect();
        let ids: BTreeSet<String> = said
            .iter()
            .flat_map(|message| {
                std::iter::once(message).chain(message["replies"].as_array().into_iter().flatten())
            })
            .flat_map(|message| text_at(message, "user").into_iter().chain(mentioned(message)))
            .collect();
        let mut people = serde_json::Map::new();
        for id in ids {
            let person = self.person(&id)?;
            people.insert(id, person);
        }
        let date = date_of(day)?;
        Ok(RawItem {
            id: item_id(channel, day)?,
            body: Body::Json(json!({ "date": date, "people": people, "messages": said })),
            changed_at: None,
            readers: readers.clone(),
        })
    }
}

fn date_of(day: i64) -> Result<String, AdapterError> {
    let date =
        Timestamp::from_second(day * DAY).map_err(|error| AdapterError::permanent(error.to_string()))?;
    Ok(date.strftime("%Y-%m-%d").to_string())
}

fn item_id(channel: &Channel, day: i64) -> Result<String, AdapterError> {
    Ok(format!("{}/{}", channel.id, date_of(day)?))
}

/// The ids a message names, as `<@U123>` or `<@U123|ann>`.
fn mentioned(message: &Value) -> Vec<String> {
    let text = text_at(message, "text").unwrap_or_default();
    let marks = text.split("<@").skip(1).filter_map(|rest| rest.split(['>', '|']).next());
    marks.filter(|id| !id.is_empty()).map(ToOwned::to_owned).collect()
}

/// What was said, without what changes with no word said: reactions, counts, who is subscribed.
fn essence(message: &Value) -> Value {
    let mut kept = serde_json::Map::new();
    for name in ["ts", "user", "bot_id", "username", "text", "subtype", "files", "attachments"] {
        if let Some(value) = message.get(name) {
            kept.insert(name.to_owned(), value.clone());
        }
    }
    if let Some(files) = kept.get_mut("files").and_then(Value::as_array_mut) {
        *files = files.iter().map(named).collect();
    }
    if let Some(replies) = message["replies"].as_array() {
        kept.insert("replies".to_owned(), replies.iter().map(essence).collect());
    }
    Value::Object(kept)
}

fn named(file: &Value) -> Value {
    let mut kept = json!({ "name": file["name"], "title": file["title"] });
    if !file["says"].is_null() {
        kept["says"] = file["says"].clone();
    }
    kept
}

fn refused(name: String) -> FileText {
    FileText { name, why: Some("not read: Slack does not give it".into()), parts: Vec::new() }
}

fn second(message: &Value) -> i64 {
    text_at(message, "ts").and_then(|ts| ts.split('.').next()?.parse().ok()).unwrap_or_default()
}

impl Adapter for Reader {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError> {
        let mut checks = Vec::new();
        match self.channels() {
            Ok(found) => {
                checks.push(Check::ok(format!(
                    "list channels: in {}",
                    found.iter().filter(|channel| !channel.closed).count()
                )));
                checks.extend(self.lacks()?);
                let here: BTreeSet<&str> = found.iter().map(|channel| channel.name.as_str()).collect();
                for name in self.config.channels.iter().filter(|name| !here.contains(name.as_str())) {
                    let fix = "invite the app to it, and set `private = true` if it is private";
                    checks.push(Check::failed(format!("read #{name}"), fix));
                }
            }
            Err(error) => checks.push(Check::failed("list channels", error.message)),
        }
        Ok(checks)
    }

    fn streams(&mut self) -> Result<Vec<Stream>, AdapterError> {
        let named = |channel: Channel| Stream {
            name: channel.id,
            title: Some(channel.name),
            changes: true,
            closed: channel.closed,
        };
        Ok(self.channels()?.into_iter().map(named).collect())
    }

    fn read(&mut self, ask: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError> {
        let channel = self.channels()?.into_iter().find(|channel| channel.id == ask.stream);
        let channel = channel.ok_or_else(|| {
            AdapterError::config(format!("the token is no longer in the channel {}", ask.stream))
        })?;
        let readers = match self.readers(&channel) {
            Ok(readers) => readers,
            Err(error) => {
                // It is private, and nobody can say for whom. What was open when it was public must not stay so.
                out.readers(&Readers::Unknown)?;
                return Err(error);
            }
        };
        out.readers(&readers)?;
        let read_to = ask.cursor.as_ref().and_then(Value::as_i64);
        // Whole days, so that an item is never made from half of one.
        let from =
            read_to.map_or(0, |at| (at / DAY - self.config.look_back_days).max(0) * DAY).max(self.first);
        let messages = self.messages(&channel.id, from)?;
        let newest = messages.iter().map(second).max().max(read_to);
        let mut days: BTreeMap<i64, Vec<Value>> = BTreeMap::new();
        for message in messages {
            days.entry(second(&message) / DAY).or_default().push(message);
        }
        // Of a day whose only messages were deleted nothing is listed.
        if let Some(read_to) = read_to {
            for day in (from / DAY..=read_to / DAY).filter(|day| !days.contains_key(day)) {
                out.gone(&item_id(&channel, day)?, GoneBy::Lookup)?;
            }
        }
        for (day, said) in days {
            let item = self.day(&channel, day, said, &readers)?;
            out.item(item)?;
        }
        if let Some(newest) = newest {
            out.checkpoint(json!(newest))?;
        }
        Ok(Coverage { everything: ask.mode == Mode::Full })
    }

    fn normalize(&mut self, _: &str, _: &str, raw: &[u8]) -> Result<Document, AdapterError> {
        let raw: Value =
            serde_json::from_slice(raw).map_err(|error| AdapterError::permanent(error.to_string()))?;
        let date = text_at(&raw, "date").unwrap_or_default();
        let mut document = Document {
            kind: DocumentKind::Conversation,
            channel: "chat".into(),
            // Without a title: Fabula gives it the channel's name and the day. A channel that gets another name says nothing new.
            at: format!("{date}T00:00:00Z").parse().ok(),
            ..Document::default()
        };
        let mut talk = Talk { people: &raw["people"], places: BTreeMap::new(), document: &mut document };
        for message in raw["messages"].as_array().into_iter().flatten() {
            talk.add(message);
            for reply in message["replies"].as_array().into_iter().flatten() {
                talk.add(reply);
            }
        }
        let person_spoke = document.segments.iter().any(|segment| {
            let kind = segment.speaker.map(|speaker| document.parties[speaker].kind);
            segment.role == SegmentRole::Body && kind == Some(PartyKind::Person)
        });
        if !person_spoke {
            document.noise = Some("no person wrote that day".into());
        }
        Ok(document)
    }
}

struct Talk<'a> {
    people: &'a Value,
    places: BTreeMap<String, usize>,
    document: &'a mut Document,
}

impl Talk<'_> {
    fn add(&mut self, message: &Value) {
        let mut text = self.readable(&text_at(message, "text").unwrap_or_default());
        for file in message["files"].as_array().into_iter().flatten() {
            let name = text_at(file, "title").or_else(|| text_at(file, "name")).unwrap_or_default();
            text.push_str(&format!("\n[file: {name}]"));
        }
        if text.trim().is_empty() {
            return;
        }
        let system =
            matches!(message["subtype"].as_str(), Some("channel_join" | "channel_leave" | "channel_topic"));
        let segment = Segment {
            speaker: self.speaker(message),
            at: Timestamp::from_second(second(message)).ok(),
            role: if system { SegmentRole::System } else { SegmentRole::Body },
            text: text.trim().to_owned(),
        };
        self.document.segments.push(segment);
        let says = message["files"].as_array().into_iter().flatten();
        let says = says.filter_map(|file| serde_json::from_value::<FileText>(file["says"].clone()).ok());
        self.document.segments.extend(says.flat_map(|file| file.segments()));
    }

    fn speaker(&mut self, message: &Value) -> Option<usize> {
        let id = text_at(message, "user").or_else(|| text_at(message, "bot_id"))?;
        if let Some(place) = self.places.get(&id) {
            return Some(*place);
        }
        let person = &self.people[&id];
        let is_bot = person["bot"] == true || message["bot_id"].is_string();
        let mut keys = vec![Key::new("slack", id.clone())];
        keys.extend(text_at(person, "email").map(Key::email));
        self.document.parties.push(Party {
            kind: if is_bot { PartyKind::Bot } else { PartyKind::Person },
            name: text_at(person, "name").or_else(|| text_at(message, "username")),
            keys,
            ..Party::default()
        });
        let place = self.document.parties.len() - 1;
        self.places.insert(id, place);
        Some(place)
    }

    /// Slack's own marks as a person reads them: `<@U1>` as a name, `<url|label>` as the label with its address.
    fn readable(&self, text: &str) -> String {
        let mut plain = String::new();
        let mut rest = text;
        while let Some((before, after)) = rest.split_once('<') {
            let Some((mark, after)) = after.split_once('>') else { break };
            plain.push_str(before);
            let (target, label) =
                mark.split_once('|').map_or((mark, None), |(target, label)| (target, Some(label)));
            match (target.strip_prefix('@'), label) {
                (Some(id), label) => {
                    let name = label.map(ToOwned::to_owned).or_else(|| text_at(&self.people[id], "name"));
                    plain.push('@');
                    plain.push_str(name.as_deref().unwrap_or(id));
                }
                (None, Some(label)) if target.starts_with('#') => plain.push_str(&format!("#{label}")),
                (None, Some(label)) if label != target => plain.push_str(&format!("{label} ({target})")),
                (None, _) => plain.push_str(target.trim_start_matches('!')),
            }
            rest = after;
        }
        plain.push_str(rest);
        plain.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
    }
}
