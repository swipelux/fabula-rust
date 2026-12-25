//! Google Calendar: one person's calendar, or everyone's in a company. A meeting that several people have is one item.

use std::collections::{BTreeMap, BTreeSet};

use fabula_core::http::Request;
use fabula_core::protocol::{
    Adapter, AdapterError, AdapterInfo, Body, Check, Coverage, Document, ErrorClass, GoneBy, Mode, Out,
    RawItem, ReadRequest, Readers, Stream, Timestamp,
};
use fabula_core::registry::{AdapterKind, SourceSetup};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{DAY, Guest, Meeting, ReadBy, plain, read_by_schema};
use crate::sources::google::{self, Google, Users};
use crate::sources::shape::{date, text_at};

const SCOPE: &str = "https://www.googleapis.com/auth/calendar.readonly";
const STREAM: &str = "meetings";

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    users: Users,
    #[serde(default)]
    since: Option<String>,
    /// How far ahead meetings are read.
    #[serde(default = "two_months")]
    days_ahead: i64,
    #[serde(default)]
    read_by: ReadBy,
    #[serde(default = "address")]
    url: String,
    token_url: Option<String>,
    directory_url: Option<String>,
}

const fn two_months() -> i64 {
    60
}

fn address() -> String {
    "https://www.googleapis.com/calendar/v3".into()
}

pub struct GoogleCalendar;

impl AdapterKind for GoogleCalendar {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            kind: "google_calendar".into(),
            title: "Google Calendar".into(),
            summary: "Meetings of one person or of a whole company on Google Workspace, past and ahead. Each shows only to those \
                      who were asked to it, unless you say otherwise."
                .into(),
            document_version: 2,
            config_schema: json!({
                "type": "object", "required": ["users"], "additionalProperties": false,
                "properties": {
                    "users": google::users_schema(),
                    "since": { "type": "string", "description": "The first day wanted: 2025-01-31. Without it, everything" },
                    "days_ahead": { "type": "integer", "default": 60 },
                    "read_by": read_by_schema(),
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
        Ok(Box::new(Reader { config, google }))
    }
}

struct Reader {
    config: Config,
    google: Google,
}

/// When each calendar last changed, as Google said before it was read.
type Places = BTreeMap<String, String>;

/// A calendar's meetings, and when it last changed.
struct Listing {
    events: Vec<Value>,
    changed: String,
}

impl Reader {
    fn list(&self, user: &str, changed_since: Option<&str>) -> Result<Option<Listing>, AdapterError> {
        let ahead = Timestamp::from_second(Timestamp::now().as_second() + self.config.days_ahead * DAY);
        let ahead = ahead.map_err(|error| AdapterError::config(error.to_string()))?;
        let mut base =
            Request::get(format!("{}/calendars/{user}/events", self.config.url.trim_end_matches('/')))
                .query("singleEvents", "true")
                .query("maxResults", 2_500)
                .query("timeMax", ahead);
        if let Some(since) = &self.config.since {
            base = base.query("timeMin", format!("{since}T00:00:00Z"));
        }
        if let Some(changed) = changed_since {
            base = base.query("updatedMin", changed).query("showDeleted", "true");
        }
        let mut listing = Listing { events: Vec::new(), changed: String::new() };
        let mut page: Option<String> = None;
        loop {
            let request = page.iter().fold(base.clone(), |request, page| request.query("pageToken", page));
            // Not there: Google no longer knows what changed since then. Anything else that is missing is an error below.
            let Some(answer) = self.google.get(user, &request)? else { return Ok(None) };
            if listing.changed.is_empty() {
                listing.changed = text_at(&answer, "updated").unwrap_or_default();
            }
            listing.events.extend(answer["items"].as_array().into_iter().flatten().cloned());
            page = text_at(&answer, "nextPageToken");
            if page.is_none() {
                return Ok(Some(listing));
            }
        }
    }

    /// What is in someone's calendar, or what changed in it. None for an account that has no calendar.
    fn calendar(&self, user: &str, changed_since: Option<&str>) -> Result<Option<Listing>, AdapterError> {
        if let Some(changed) = changed_since
            && let Some(listing) = self.list(user, Some(changed))?
        {
            return Ok(Some(listing));
        }
        match self.list(user, None) {
            // Google's word for an account that never opened its calendar.
            Err(error) if error.message.contains("notACalendarUser") => Ok(None),
            listing => listing,
        }
    }

    fn copy(&self, user: &str, id: &str) -> Result<Option<Value>, AdapterError> {
        let url = format!("{}/calendars/{user}/events/{id}", self.config.url.trim_end_matches('/'));
        Ok(self.google.get(user, &Request::get(url))?.filter(|found| found["id"] == id))
    }

    /// When only a guest's copy changed, the host's is asked for: it alone says whether the meeting is private.
    fn hosts_copy(
        &self,
        (user, event): (String, Value),
        id: &str,
        users: &[String],
    ) -> Result<(String, Value, HostSays), AdapterError> {
        let ours = |host: &String| *host != user && is_ours(host, users);
        let host = text_at(&event, "organizer.email").map(|host| host.to_lowercase()).filter(ours);
        let Some(host) = host else { return Ok((user, event, HostSays::This)) };
        if !users.contains(&host) {
            return Ok((user, event, HostSays::Nothing));
        }
        match self.copy(&host, id) {
            Ok(Some(found)) => Ok((host, found, HostSays::This)),
            Ok(None) => Ok((user, event, HostSays::Nothing)),
            Err(error) if error.is_stopped() => Err(error),
            // One calendar that cannot be opened does not keep the news of the others out.
            Err(error) if error.class == ErrorClass::Transient => Ok((user, event, HostSays::NotNow)),
            Err(_) => Ok((user, event, HostSays::Nothing)),
        }
    }

    /// Asks for our other copies of a meeting where one copy does not say enough: when it does not name everyone who has it, or when
    /// it is a guest's, who may have written into it or marked it as private. `listed`: those whose whole calendar was read just now.
    fn others_copies(
        &self,
        id: &str,
        (user, event): (&str, &Value),
        copies: &mut BTreeMap<String, Value>,
        users: &[String],
        listed: &BTreeSet<String>,
    ) -> Result<HostSays, AdapterError> {
        let from_host = is_host(event, user);
        let guests: BTreeSet<String> = asked(event).map(|email| email.to_lowercase()).collect();
        // A group stands for people it does not name.
        let group = |email: &&String| is_ours(email, users) && !users.contains(email);
        let hidden = event["guestsCanSeeOtherGuests"] == false || guests.iter().any(|email| group(&email));
        let marks = self.config.read_by == ReadBy::Audience && !from_host;
        let wanted = |one: &&String| {
            (hidden || (!from_host && guests.contains(*one)))
                && !copies.contains_key(*one)
                && !listed.contains(*one)
        };
        let wanted: Vec<String> = users.iter().filter(wanted).cloned().collect();
        let mut says = HostSays::This;
        for (one, found) in wanted.iter().zip(self.google.for_each(&wanted, |one| self.copy(one, id))) {
            match found {
                Ok(Some(found)) => drop(copies.insert(one.clone(), found)),
                Ok(None) => {}
                Err(error) if error.is_stopped() => return Err(error),
                Err(error) if error.class == ErrorClass::Transient => says = HostSays::NotNow,
                Err(_) if marks && says == HostSays::This => says = HostSays::Nothing,
                Err(_) => {}
            }
        }
        Ok(says)
    }

    /// Who may read a meeting, by all copies of it that we have. `sure`: that no copy we do not have could make it private.
    fn readers(
        &self,
        (user, event): (&str, &Value),
        copies: &BTreeMap<String, Value>,
        sure: bool,
    ) -> Readers {
        let from_host = is_host(event, user);
        // The host's own copy names all guests. Where the host hid them from each other, it is the host's alone.
        if event["guestsCanSeeOtherGuests"] == false && from_host {
            return Readers::Only(vec![user.to_lowercase()]);
        }
        let marked = |copy: &Value| matches!(copy["visibility"].as_str(), Some("private" | "confidential"));
        let standing = || copies.iter().filter(|(_, copy)| stands(copy));
        let private = !sure || marked(event) || (!from_host && standing().any(|(_, copy)| marked(copy)));
        // A guest's copy may hold what is not for the others. It is for those whose own copies say the same: see `told_to_all`.
        let guests = asked(event).filter(|_| from_host);
        let have_it = standing().map(|(one, _)| one.clone());
        self.config.read_by.readers(private, guests.chain(have_it), Some(user))
    }
}

/// What every copy of a meeting has in common, starting from one of them. The host's is taken as it is. A guest can change any copy but
/// the host's for herself alone: another title, a note.
fn told_to_all(user: &str, event: &Value, copies: &BTreeMap<String, Value>) -> Value {
    /// These are the host's in every copy, or say how the guest whose copy it is stands to it.
    const NOT_COMPARED: &[&str] = &[
        "id",
        "iCalUID",
        "status",
        "start",
        "end",
        "organizer",
        "attendees",
        "recurringEventId",
        "originalStartTime",
        "visibility",
        "eventType",
    ];
    let mut kept = essence(event);
    if is_host(event, user) {
        return kept;
    }
    let others: Vec<Value> = copies
        .iter()
        .filter(|(one, copy)| *one != user && stands(copy))
        .map(|(_, copy)| essence(copy))
        .collect();
    let Some(map) = kept.as_object_mut() else { return kept };
    map.retain(|name, value| {
        NOT_COMPARED.contains(&name.as_str()) || others.iter().all(|other| other.get(name) == Some(value))
    });
    if event["guestsCanSeeOtherGuests"] == false {
        let host = text_at(event, "organizer.email");
        if let Some(guests) =
            map.get_mut("attendees").and_then(Value::as_array_mut).filter(|_| !others.is_empty())
        {
            guests.retain(|guest| text_at(guest, "email") == host);
        }
        map.insert(HIDDEN.to_owned(), json!(true));
    }
    kept
}

/// Ours, in a meeting as it is kept: the host does not tell the guests of each other.
const HIDDEN: &str = "guestsAreHidden";

fn stands(event: &Value) -> bool {
    event["status"] != "cancelled"
}

fn is_host(event: &Value, user: &str) -> bool {
    text_at(event, "organizer.email").is_some_and(|host| host.eq_ignore_ascii_case(user))
}

/// Whether an address is of the company of those whose calendars are read.
fn is_ours(email: &str, users: &[String]) -> bool {
    let domain = |one: &str| one.rsplit_once('@').map(|(_, domain)| domain.to_lowercase());
    users.iter().any(|one| domain(one) == domain(email))
}

/// What we know of the host's own copy of an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostSays {
    /// This is it, or the host is nobody of ours.
    This,
    /// It cannot be had: the event may be private there.
    Nothing,
    /// The same, for now: it is asked for again at the next read.
    NotNow,
}

/// Everyone a copy of an event names: its guests and its host.
fn asked(event: &Value) -> impl Iterator<Item = String> {
    let guests = event["attendees"].as_array().into_iter().flatten();
    guests.filter_map(|guest| text_at(guest, "email")).chain(text_at(event, "organizer.email"))
}

/// An event without what differs from one guest's calendar to another's, or changes with nothing said.
fn essence(event: &Value) -> Value {
    let mut kept = event.clone();
    let Some(map) = kept.as_object_mut() else { return kept };
    let own = [
        "etag",
        "updated",
        "sequence",
        "htmlLink",
        "reminders",
        "colorId",
        "kind",
        "transparency",
        "guestsCanModify",
        "guestsCanInviteOthers",
        "guestsCanSeeOtherGuests",
        "extendedProperties",
        "privateCopy",
        "locked",
        "creator",
    ];
    for name in own {
        map.remove(name);
    }
    for list in ["attendees"] {
        for guest in map.get_mut(list).and_then(Value::as_array_mut).into_iter().flatten() {
            drop_self(guest);
        }
    }
    if let Some(host) = map.get_mut("organizer") {
        drop_self(host);
    }
    kept
}

fn drop_self(person: &mut Value) {
    if let Some(map) = person.as_object_mut() {
        map.remove("self");
        map.remove("id");
    }
}

fn places(cursor: Option<&Value>) -> Places {
    cursor.and_then(|cursor| serde_json::from_value(cursor.clone()).ok()).unwrap_or_default()
}

/// Each event, with the copies of those in whose calendars it is.
#[derive(Default)]
struct Copies(BTreeMap<String, BTreeMap<String, Value>>);

impl Copies {
    fn add(&mut self, user: &str, event: Value) {
        let Some(id) = text_at(&event, "id") else { return };
        self.0.entry(id).or_default().insert(user.to_owned(), event);
    }
}

/// Of several people's copies of one event the host's own is the one that counts, else one that was not cancelled.
fn chosen(copies: &BTreeMap<String, Value>) -> Option<(String, Value)> {
    let host = copies.iter().find(|(user, event)| is_host(event, user));
    let standing = || copies.iter().find(|(_, event)| stands(event));
    host.or_else(standing).or_else(|| copies.iter().next()).map(|(user, event)| (user.clone(), event.clone()))
}

impl Adapter for Reader {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError> {
        let users = match self.google.users(&self.config.users) {
            Ok(users) => users,
            Err(error) => return Ok(vec![Check::failed("find the calendars", error.message)]),
        };
        let mut checks = vec![Check::ok(format!("find the calendars: {}", users.len()))];
        if let Some(user) = users.first() {
            let what = format!("open the calendar of {user}");
            let now = Timestamp::now().to_string();
            checks.push(match self.calendar(user, Some(&now)) {
                Ok(Some(_)) => Check::ok(what),
                Ok(None) => Check::failed(what, "it has no Google calendar"),
                Err(error) => {
                    Check::failed(what, format!("{}; the key needs the scope {SCOPE}", error.message))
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
        let mut held = places(ask.cursor.as_ref());
        held.retain(|user, _| users.contains(user));
        let before = held.clone();
        let mut listed: BTreeSet<String> =
            users.iter().filter(|user| !before.contains_key(*user)).cloned().collect();
        let (mut copies, mut failed, mut again) = (Copies::default(), None, BTreeSet::new());
        for (user, listing) in users
            .iter()
            .zip(self.google.for_each(&users, |user| self.calendar(user, held.get(user).map(String::as_str))))
        {
            match listing {
                Ok(None) if !held.contains_key(user) && self.config.users.may_lack_some() => {}
                Ok(None) => {
                    let what = format!("{user} has no Google calendar; take it out of `users`");
                    failed.get_or_insert(AdapterError::config(what));
                }
                Ok(Some(listing)) => {
                    held.insert(user.clone(), listing.changed);
                    listing.events.into_iter().for_each(|event| copies.add(user, event));
                }
                Err(error) => {
                    listed.remove(user);
                    failed.get_or_insert(AdapterError {
                        message: format!("{user}: {}", error.message),
                        ..error
                    });
                }
            }
        }
        for (id, mut copies) in copies.0 {
            let Some(copy) = chosen(&copies) else { continue };
            let (user, event, mut says) = self.hosts_copy(copy, &id, &users)?;
            if stands(&event) {
                let others = self.others_copies(&id, (&user, &event), &mut copies, &users, &listed)?;
                says = if says == HostSays::This { others } else { says };
                // With all copies there, always the same one is kept, whoever's changed.
                let (user, event) = match chosen(&copies) {
                    Some((one, copy)) if stands(&copy) && !is_host(&event, &user) => (one, copy),
                    _ => (user, event),
                };
                let readers = self.readers((&user, &event), &copies, says == HostSays::This);
                out.item(RawItem {
                    id,
                    body: Body::Json(told_to_all(&user, &event, &copies)),
                    changed_at: None,
                    readers,
                })?;
            } else if users.len() == 1 || is_host(&event, &user) {
                out.gone(&id, GoneBy::Mark)?;
            }
            // A guest's own copy that is gone says nothing of the meeting. The next full read tells.
            if says == HostSays::NotNow {
                again.extend(copies.into_keys());
            }
        }
        // From where the last read ended, so that they are listed once more.
        for user in again {
            match before.get(&user) {
                Some(changed) => held.insert(user, changed.clone()),
                None => held.remove(&user),
            };
        }
        out.checkpoint(json!(held))?;
        match failed {
            Some(error) if error.class != ErrorClass::Stopped => Err(error),
            _ => Ok(Coverage { everything: ask.mode == Mode::Full }),
        }
    }

    fn normalize(&mut self, _: &str, _: &str, raw: &[u8]) -> Result<Document, AdapterError> {
        let event: Value =
            serde_json::from_slice(raw).map_err(|error| AdapterError::permanent(error.to_string()))?;
        Ok(meeting(&event).document())
    }
}

fn meeting(event: &Value) -> Meeting {
    let time = |name: &str| date(&event[name]["dateTime"]).or_else(|| date(&event[name]["date"]));
    let host = text_at(event, "organizer.email").unwrap_or_default().to_lowercase();
    let guests = event["attendees"].as_array().into_iter().flatten();
    let guests = guests.filter(|guest| guest["resource"] != true).filter_map(|guest| {
        let email = text_at(guest, "email")?.to_lowercase();
        let declined = guest["responseStatus"] == "declined";
        Some(Guest { name: text_at(guest, "displayName"), host: email == host, email, declined })
    });
    let kind = text_at(event, "eventType").filter(|kind| !["default", "fromGmail"].contains(&&**kind));
    let video = text_at(event, "hangoutLink").or_else(|| {
        let points = event["conferenceData"]["entryPoints"].as_array().into_iter().flatten();
        points.filter(|point| point["entryPointType"] == "video").find_map(|point| text_at(point, "uri"))
    });
    Meeting {
        title: text_at(event, "summary"),
        about: text_at(event, "description").map(|about| plain(&about)),
        place: text_at(event, "location"),
        link: video,
        starts: time("start"),
        ends: time("end"),
        all_day: event["start"]["date"].is_string(),
        repeats: event["recurringEventId"].is_string(),
        guests: guests.collect(),
        others_hidden: event[HIDDEN] == true,
        other: kind.map(|kind| format!("no meeting but {kind}")),
    }
}
