//! Telegram, by a bot that people connect to their own account. Telegram lets a person choose there which chats the bot gets, and take it back; we read
//! only what comes of accounts that the config names, and send nothing.
//!
//! Telegram gives each message once, for a day, and has no way to ask for an older one. So what was said of a day is carried in the cursor for as long as
//! something of it may still change.

use std::collections::{BTreeMap, BTreeSet};

use fabula_core::http::{Http, Request};
use fabula_core::protocol::{
    Adapter, AdapterError, AdapterInfo, Body, Check, Coverage, Document, DocumentKind, GoneBy, Key, Out,
    Party, PartyKind, RawItem, ReadRequest, Readers, SecretSpec, Segment, SegmentRole, Stream, Timestamp,
};
use fabula_core::registry::{AdapterKind, SourceSetup};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::shape::text_at;

const DAY: i64 = 86_400;
/// So long after a message its edits and its deletion are followed.
const CARRIED_DAYS: i64 = 3;
/// At once, which is Telegram's own limit.
const MOST: i64 = 100;
/// The chat in which Telegram itself writes, login codes among it.
const TELEGRAM_ITSELF: i64 = 777_000;
const WANTED: [&str; 4] =
    ["business_connection", "business_message", "edited_business_message", "deleted_business_messages"];
/// What a message without words is, by the field that holds it.
const WORDLESS: [&str; 12] = [
    "photo",
    "voice",
    "video_note",
    "video",
    "audio",
    "animation",
    "document",
    "sticker",
    "contact",
    "location",
    "venue",
    "poll",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ReadBy {
    /// A chat shows to whoever had it.
    #[default]
    Person,
    Audience,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    /// The ids of the accounts that are read. Anyone in the world can connect a bot; of others nothing is kept.
    accounts: BTreeSet<String>,
    #[serde(default)]
    read_by: ReadBy,
    #[serde(default = "address")]
    url: String,
}

fn address() -> String {
    "https://api.telegram.org".into()
}

pub struct Telegram;

impl AdapterKind for Telegram {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            kind: "telegram".into(),
            title: "Telegram".into(),
            summary: "The chats that people give to a bot in their own Telegram, one item a day for each chat. Groups are not read, and nothing from \
                      before the bot was connected."
                .into(),
            document_version: 1,
            config_schema: json!({
                "type": "object", "required": ["accounts"], "additionalProperties": false,
                "properties": {
                    "accounts": { "type": "array", "items": { "type": "string" },
                                  "description": "The ids of the accounts that are read, each also under `keys` of its person: telegram:123456789. \
                                                  `fabula check` tells who connected the bot" },
                    "read_by": { "type": "string", "enum": ["person", "audience"], "default": "person", "decides_readers": true,
                                 "description": "person: a chat shows to the one of yours who had it. audience: to all of the audience" },
                    "url": { "type": "string", "default": address() }
                }
            }),
            secrets: vec![SecretSpec {
                name: "token".into(),
                help: "The token that @BotFather gives for a bot with Business Mode turned on. Use the bot for nothing else.".into(),
                required: true,
            }],
        }
    }

    fn build(&self, source: SourceSetup) -> Result<Box<dyn Adapter>, AdapterError> {
        let token = source.secret("token").map(ToOwned::to_owned);
        Ok(Box::new(Reader { config: source.config()?, token, http: source.http }))
    }
}

struct Reader {
    config: Config,
    token: Result<String, AdapterError>,
    http: Http,
}

/// What is carried from one read to the next.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Carried {
    /// The last update that was kept. The next question tells Telegram that it may forget it.
    after: Option<i64>,
    /// Whose account each connection is to. None for one of nobody here, or that was ended.
    connections: BTreeMap<String, Option<String>>,
    /// By the id of the item.
    days: BTreeMap<String, Talk>,
}

/// What was said in one chat on one day.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Talk {
    account: String,
    day: i64,
    chat: i64,
    name: Option<String>,
    username: Option<String>,
    /// By Telegram's number, which goes up with time.
    messages: BTreeMap<i64, Said>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Said {
    at: i64,
    ours: bool,
    text: String,
}

impl Reader {
    /// Only the two methods that read are ever asked for.
    fn call(&self, method: &str, body: &Value) -> Result<Value, AdapterError> {
        let token = self.token.as_ref().map_err(Clone::clone)?;
        // It stands in the address, so anything else in it could lead elsewhere.
        if !token.chars().all(|c| c.is_ascii_alphanumeric() || ":_-".contains(c)) {
            return Err(AdapterError::config("the token is none that @BotFather gives"));
        }
        let address = format!("{}/bot{token}/{method}", self.config.url.trim_end_matches('/'));
        let mut answer = self.http.send(&Request::post(address, body.clone()))?.json()?;
        if answer["ok"] != true {
            let why = text_at(&answer, "description").unwrap_or_else(|| "no reason given".into());
            return Err(AdapterError::permanent(format!("Telegram refused {method}: {why}")));
        }
        Ok(answer["result"].take())
    }

    fn updates(&self, after: Option<i64>) -> Result<Vec<Value>, AdapterError> {
        let mut body = json!({ "limit": MOST, "timeout": 0, "allowed_updates": WANTED });
        if let Some(after) = after {
            body["offset"] = json!(after + 1);
        }
        Ok(self.call("getUpdates", &body)?.as_array().cloned().unwrap_or_default())
    }

    /// Whose account a connection is to, if it is one that is read.
    fn account(&self, carried: &mut Carried, connection: &str) -> Result<Option<String>, AdapterError> {
        if let Some(known) = carried.connections.get(connection) {
            return Ok(known.clone());
        }
        let found = self.call("getBusinessConnection", &json!({ "business_connection_id": connection }))?;
        let account = self.of(&found);
        carried.connections.insert(connection.to_owned(), account.clone());
        Ok(account)
    }

    fn of(&self, connection: &Value) -> Option<String> {
        let account = connection["user"]["id"].as_i64()?.to_string();
        (connection["is_enabled"] == true && self.config.accounts.contains(&account)).then_some(account)
    }

    /// Takes an update in, and says which days it changed.
    fn take(&self, carried: &mut Carried, update: &Value) -> Result<Vec<String>, AdapterError> {
        let connection = &update["business_connection"];
        if let Some(id) = text_at(connection, "id") {
            let account = self.of(connection);
            carried.connections.insert(id, account);
            return Ok(Vec::new());
        }
        let deleted = &update["deleted_business_messages"];
        let message = [&update["business_message"], &update["edited_business_message"]]
            .into_iter()
            .find(|one| one.is_object());
        let Some(id) = text_at(message.unwrap_or(deleted), "business_connection_id") else {
            return Ok(Vec::new());
        };
        let Some(account) = self.account(carried, &id)? else { return Ok(Vec::new()) };
        Ok(match message {
            Some(message) => said(carried, &account, message, update["edited_business_message"].is_object())
                .into_iter()
                .collect(),
            None => gone(carried, &account, deleted),
        })
    }

    fn give(&self, carried: &Carried, id: &str, out: &mut dyn Out) -> Result<(), AdapterError> {
        let Some(talk) = carried.days.get(id).filter(|talk| !talk.messages.is_empty()) else {
            return out.gone(id, GoneBy::Event);
        };
        let readers = match self.config.read_by {
            ReadBy::Person => Readers::Only(vec![format!("telegram:{}", talk.account)]),
            ReadBy::Audience => Readers::AsConfigured,
        };
        let body = serde_json::to_value(talk).map_err(|error| AdapterError::permanent(error.to_string()))?;
        out.item(RawItem { id: id.to_owned(), body: Body::Json(body), changed_at: None, readers })
    }
}

/// A new message, or one that was written anew. One that changes long after it was said is left as it was.
fn said(carried: &mut Carried, account: &str, message: &Value, edited: bool) -> Option<String> {
    let (chat, number, at) = (&message["chat"], message["message_id"].as_i64()?, message["date"].as_i64()?);
    let other = chat["id"].as_i64()?;
    if chat["type"] != "private" || other == TELEGRAM_ITSELF || message["from"]["is_bot"] == true {
        return None;
    }
    let words = text_at(message, "text").or_else(|| text_at(message, "caption"));
    let held = WORDLESS
        .iter()
        .find(|one| !message[**one].is_null())
        .map(|one| format!("[{}]", one.replace('_', " ")));
    let text = [held, words].into_iter().flatten().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return None;
    }
    let day = at / DAY;
    let open = carried
        .days
        .iter()
        .find(|(_, talk)| talk.account == account && talk.chat == other && talk.day == day);
    let id = match open {
        Some((id, _)) => id.clone(),
        None if edited => return None,
        // By its first message too: should the cursor ever be lost, the rest of the day is then an item of its own and does not take this one's place.
        None => format!("{account}/{other}/{number}"),
    };
    let name = ["first_name", "last_name"]
        .into_iter()
        .filter_map(|part| text_at(chat, part))
        .collect::<Vec<_>>()
        .join(" ");
    let talk = carried.days.entry(id.clone()).or_insert_with(|| Talk {
        account: account.to_owned(),
        day,
        chat: other,
        name: None,
        username: None,
        messages: BTreeMap::new(),
    });
    talk.name = Some(name).filter(|name| !name.is_empty());
    talk.username = text_at(chat, "username");
    let ours = message["from"]["id"].as_i64().is_some_and(|from| from.to_string() == account);
    talk.messages.insert(number, Said { at, ours, text });
    Some(id)
}

/// What was deleted in a chat, for both or by one of them.
fn gone(carried: &mut Carried, account: &str, deleted: &Value) -> Vec<String> {
    let chat = deleted["chat"]["id"].as_i64();
    let numbers: Vec<i64> =
        deleted["message_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
    let of_it =
        carried.days.iter_mut().filter(|(_, talk)| talk.account == account && Some(talk.chat) == chat);
    let mut changed = Vec::new();
    for (id, talk) in of_it {
        let before = talk.messages.len();
        talk.messages.retain(|number, _| !numbers.contains(number));
        if talk.messages.len() < before {
            changed.push(id.clone());
        }
    }
    changed
}

impl Adapter for Reader {
    /// Looks at what waits without taking it: that is asked for with no number.
    fn check(&mut self) -> Result<Vec<Check>, AdapterError> {
        let waiting = match self.updates(None) {
            Ok(waiting) => waiting,
            Err(error) => return Ok(vec![Check::failed("ask Telegram", error.message)]),
        };
        let mut checks = vec![Check::ok("ask Telegram")];
        let users = waiting.iter().map(|update| &update["business_connection"]["user"]);
        let strangers: BTreeMap<String, String> = users
            .filter_map(|user| {
                Some((user["id"].as_i64()?.to_string(), text_at(user, "first_name").unwrap_or_default()))
            })
            .filter(|(id, _)| !self.config.accounts.contains(id))
            .collect();
        checks.extend(strangers.iter().map(|(id, name)| {
            let fix = format!("{name} connected the bot; if this is one of yours, put \"{id}\" into `accounts` and \"telegram:{id}\" into the `keys` of the person");
            Check::failed(format!("read the account {id}"), fix)
        }));
        Ok(checks)
    }

    fn streams(&mut self) -> Result<Vec<Stream>, AdapterError> {
        Ok(vec![Stream { name: "chats".into(), title: None, changes: true, closed: false }])
    }

    fn read(&mut self, ask: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError> {
        let carried = ask.cursor.as_ref().or(ask.known.as_ref());
        let carried: Option<Carried> =
            carried.and_then(|carried| serde_json::from_value(carried.clone()).ok());
        let mut carried = carried.unwrap_or_default();
        // Who is read may have been changed in the config since.
        carried
            .connections
            .retain(|_, account| account.as_ref().is_some_and(|one| self.config.accounts.contains(one)));
        carried.days.retain(|_, talk| self.config.accounts.contains(&talk.account));
        loop {
            // Asking on tells Telegram to forget what came before, which was saved with the last checkpoint.
            let updates = self.updates(carried.after)?;
            let Some(last) = updates.iter().filter_map(|update| update["update_id"].as_i64()).max() else {
                break;
            };
            let mut changed = BTreeSet::new();
            for update in &updates {
                changed.extend(self.take(&mut carried, update)?);
            }
            for id in &changed {
                self.give(&carried, id, out)?;
            }
            carried.after = Some(last);
            let newest = carried.days.values().map(|talk| talk.day).max().unwrap_or_default();
            carried.days.retain(|_, talk| talk.day > newest - CARRIED_DAYS && !talk.messages.is_empty());
            let cursor =
                serde_json::to_value(&carried).map_err(|error| AdapterError::permanent(error.to_string()))?;
            out.checkpoint(cursor)?;
        }
        // What is not given again is not gone: there is no way to ask for it.
        Ok(Coverage { everything: false })
    }

    fn normalize(&mut self, _: &str, _: &str, raw: &[u8]) -> Result<Document, AdapterError> {
        let talk: Talk =
            serde_json::from_slice(raw).map_err(|error| AdapterError::permanent(error.to_string()))?;
        let mut keys = vec![Key::new("telegram", talk.chat.to_string())];
        keys.extend(talk.username.as_ref().map(|name| Key::new("telegram_name", name.to_lowercase())));
        let party =
            |name: Option<String>, keys| Party { kind: PartyKind::Person, name, keys, ..Party::default() };
        let parties = vec![
            party(None, vec![Key::new("telegram", talk.account.clone())]),
            party(talk.name.clone(), keys),
        ];
        let at = |second| Timestamp::from_second(second).ok();
        let segments = talk.messages.values().map(|said| Segment {
            speaker: Some(usize::from(!said.ours)),
            at: at(said.at),
            role: SegmentRole::Body,
            text: said.text.clone(),
        });
        let with = talk.name.or(talk.username).unwrap_or_else(|| "someone without a name".into());
        Ok(Document {
            kind: DocumentKind::Conversation,
            channel: "telegram".into(),
            title: Some(format!("Telegram with {with}")),
            at: talk.messages.values().next().and_then(|first| at(first.at)),
            segments: segments.collect(),
            parties,
            ..Document::default()
        })
    }
}
