//! Any calendar that can be had as an iCalendar file: by the secret address most calendars give, or from a file.

use std::collections::BTreeMap;
use std::path::PathBuf;

use fabula_core::http::{Http, Request};
use fabula_core::protocol::{
    Adapter, AdapterError, AdapterInfo, Body, Check, Coverage, Document, ItemFailure, Out, RawItem,
    ReadRequest, SecretSpec, Stream, Timestamp,
};
use fabula_core::registry::{AdapterKind, SourceSetup};
use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use rrule::RRuleSet;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{DAY, Guest, Meeting, ReadBy, call_link, plain, read_by_schema};

const STREAM: &str = "meetings";
/// Times a meeting that repeats is written out. More than this is a mistake in the calendar.
const MOST_TIMES: usize = 5_000;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    file: Option<PathBuf>,
    /// Whose calendar it is. Without it, what has no guest in it shows to nobody.
    owner: Option<String>,
    #[serde(default)]
    since: Option<String>,
    #[serde(default = "two_months")]
    days_ahead: i64,
    #[serde(default)]
    read_by: ReadBy,
}

const fn two_months() -> i64 {
    60
}

pub struct Ics;

impl AdapterKind for Ics {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            kind: "ics".into(),
            title: "A calendar (iCalendar)".into(),
            summary: "Meetings of any calendar that gives a secret iCal address (Google, Outlook, Apple, Fastmail, Calendly), or of \
                      an .ics file. Each shows only to those who were asked to it, unless you say otherwise."
                .into(),
            document_version: 1,
            config_schema: json!({
                "type": "object", "additionalProperties": false,
                "properties": {
                    "file": { "type": "string", "description": "An .ics file, instead of the secret `url`" },
                    "owner": { "type": "string", "decides_readers": true, "description": "The mail address of whose calendar it is" },
                    "since": { "type": "string", "description": "The first day wanted: 2025-01-31. Without it, everything" },
                    "days_ahead": { "type": "integer", "default": 60 },
                    "read_by": read_by_schema()
                }
            }),
            secrets: vec![SecretSpec {
                name: "url".into(),
                help: "The calendar's secret address in iCal format. Whoever has it reads the calendar, so it is a secret."
                    .into(),
                required: false,
            }],
        }
    }

    fn build(&self, source: SourceSetup) -> Result<Box<dyn Adapter>, AdapterError> {
        let config: Config = source.config()?;
        if config.owner.is_none() && config.read_by == ReadBy::Participants {
            return Err(AdapterError::config("say whose calendar it is: `owner` takes their mail address"));
        }
        let from = match (&config.file, source.secrets.get("url")) {
            (Some(file), _) => From::File(source.root.join(file)),
            (None, Some(url)) => From::Address(url.replacen("webcal://", "https://", 1)),
            (None, None) => From::Nowhere,
        };
        Ok(Box::new(Reader { config, from, http: source.http }))
    }
}

enum From {
    File(PathBuf),
    Address(String),
    /// Without its secret, as when only stored items are parsed.
    Nowhere,
}

struct Reader {
    config: Config,
    from: From,
    http: Http,
}

/// A line of a calendar: `ATTENDEE;CN=Vic:mailto:vic@fund.test`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Property {
    name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    parameters: BTreeMap<String, String>,
    value: String,
}

/// A meeting as it is kept: its own lines, and when this time of it takes place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Occasion {
    starts: Timestamp,
    ends: Option<Timestamp>,
    all_day: bool,
    repeats: bool,
    lines: Vec<Property>,
}

#[derive(Clone, Debug, Default)]
struct Event(Vec<Property>);

impl Event {
    fn get(&self, name: &str) -> Option<&Property> {
        self.0.iter().find(|line| line.name == name)
    }

    fn value(&self, name: &str) -> Option<String> {
        self.get(name).map(|line| unescape(&line.value)).filter(|value| !value.trim().is_empty())
    }

    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Property> {
        self.0.iter().filter(move |line| line.name == name)
    }

    fn uid(&self) -> String {
        self.value("UID").unwrap_or_default()
    }
}

/// `\n`, `\,` and `\;` as the characters they stand for.
fn unescape(text: &str) -> String {
    let mut plain = String::new();
    let mut rest = text.chars();
    while let Some(c) = rest.next() {
        match c {
            '\\' => match rest.next() {
                Some('n' | 'N') => plain.push('\n'),
                Some(other) => plain.push(other),
                None => {}
            },
            other => plain.push(other),
        }
    }
    plain
}

fn property(line: &str) -> Option<Property> {
    // A colon or semicolon inside quotes is a part of the value beside it.
    let mut quoted = false;
    let mut marks = Vec::new();
    for (place, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => marks.push(place),
            ':' if !quoted => {
                marks.push(place);
                break;
            }
            _ => {}
        }
    }
    let end = *marks.last().filter(|end| line[**end..].starts_with(':'))?;
    let name = line[..marks[0]].trim().to_uppercase();
    let parameters = marks.windows(2).filter_map(|pair| line[pair[0] + 1..pair[1]].split_once('='));
    let parameters =
        parameters.map(|(name, value)| (name.to_uppercase(), value.trim_matches('"').to_owned())).collect();
    Some(Property { name, parameters, value: line[end + 1..].to_owned() })
}

/// A calendar's events, and the offset of each time zone it describes itself.
struct Calendar {
    events: Vec<Event>,
    zones: BTreeMap<String, String>,
}

fn parse(text: &str) -> Result<Calendar, AdapterError> {
    if !text.trim_start_matches('\u{feff}').trim_start().starts_with("BEGIN:VCALENDAR") {
        return Err(AdapterError::config(
            "the address or the file holds no calendar; copy the one in iCal format",
        ));
    }
    let whole = text.replace("\r\n", "\n").replace("\n ", "").replace("\n\t", "");
    let (mut events, mut zones, mut open) = (Vec::new(), BTreeMap::new(), Vec::<String>::new());
    let (mut event, mut zone) = (Event::default(), String::new());
    for line in whole.lines().filter_map(property) {
        match (line.name.as_str(), open.last().map(String::as_str)) {
            ("BEGIN", _) => open.push(line.value.trim().to_uppercase()),
            ("END", Some("VEVENT")) => {
                events.push(std::mem::take(&mut event));
                open.pop();
            }
            ("END", _) => drop(open.pop()),
            ("DTSTAMP" | "LAST-MODIFIED" | "SEQUENCE" | "CREATED", Some("VEVENT")) => {}
            (_, Some("VEVENT")) => event.0.push(line),
            ("TZID", Some("VTIMEZONE")) => zone = line.value,
            ("TZOFFSETTO", Some("STANDARD")) => drop(zones.insert(zone.clone(), line.value)),
            _ => {}
        }
    }
    if !open.is_empty() {
        // Half a file must not look like a calendar that lost half its meetings.
        return Err(AdapterError::transient("the calendar broke off before its end"));
    }
    Ok(Calendar { events, zones })
}

/// A moment of a calendar, and whether it is a whole day.
fn moment(line: &Property, zones: &BTreeMap<String, String>) -> Option<(Timestamp, bool)> {
    let text = line.value.trim();
    if text.len() == 8 {
        let day = Date::strptime("%Y%m%d", text).ok()?;
        return Some((TimeZone::UTC.to_timestamp(day.at(0, 0, 0, 0)).ok()?, true));
    }
    let time = DateTime::strptime("%Y%m%dT%H%M%S", text.trim_end_matches('Z')).ok()?;
    let zone = if text.ends_with('Z') { TimeZone::UTC } else { zone(line.parameters.get("TZID"), zones)? };
    Some((zone.to_timestamp(time).ok()?, false))
}

/// How often it repeats, with the last day as a moment, which some calendars leave as a day or without its zone.
fn rule(text: &str) -> String {
    let parts = text.trim().split(';').map(|part| match part.strip_prefix("UNTIL=") {
        Some(day) if day.len() == 8 => format!("UNTIL={day}T235959Z"),
        Some(time) if !time.ends_with('Z') => format!("UNTIL={time}Z"),
        _ => part.to_owned(),
    });
    parts.collect::<Vec<_>>().join(";")
}

/// A time zone by its name in the world's list, by Windows' name for it, or by what the calendar says of it. None when nobody
/// knows it: a wrong time is worse than none.
fn zone(name: Option<&String>, zones: &BTreeMap<String, String>) -> Option<TimeZone> {
    let Some(name) = name else { return Some(TimeZone::UTC) };
    let known = TimeZone::get(name).ok().or_else(|| {
        let (_, usual) = WINDOWS.iter().find(|(windows, _)| windows == name)?;
        TimeZone::get(usual).ok()
    });
    let described = || {
        let (sign, digits) = zones.get(name)?.trim().split_at_checked(1)?;
        let number = |range| digits.get(range).and_then(|text: &str| text.parse::<i32>().ok());
        let seconds = number(0..2)? * 3_600 + number(2..4)? * 60;
        jiff::tz::Offset::from_seconds(if sign == "-" { -seconds } else { seconds }).ok().map(TimeZone::fixed)
    };
    known.or_else(described)
}

/// Outlook's names for the zones most people are in.
const WINDOWS: &[(&str, &str)] = &[
    ("AUS Eastern Standard Time", "Australia/Sydney"),
    ("Arabian Standard Time", "Asia/Dubai"),
    ("Argentina Standard Time", "America/Buenos_Aires"),
    ("Atlantic Standard Time", "America/Halifax"),
    ("Central America Standard Time", "America/Guatemala"),
    ("Central Europe Standard Time", "Europe/Budapest"),
    ("Central European Standard Time", "Europe/Warsaw"),
    ("Central Standard Time", "America/Chicago"),
    ("Central Standard Time (Mexico)", "America/Mexico_City"),
    ("China Standard Time", "Asia/Shanghai"),
    ("E. Africa Standard Time", "Africa/Nairobi"),
    ("E. South America Standard Time", "America/Sao_Paulo"),
    ("Eastern Standard Time", "America/New_York"),
    ("Egypt Standard Time", "Africa/Cairo"),
    ("FLE Standard Time", "Europe/Kiev"),
    ("GMT Standard Time", "Europe/London"),
    ("GTB Standard Time", "Europe/Bucharest"),
    ("Greenwich Standard Time", "Atlantic/Reykjavik"),
    ("India Standard Time", "Asia/Calcutta"),
    ("Israel Standard Time", "Asia/Jerusalem"),
    ("Korea Standard Time", "Asia/Seoul"),
    ("Mountain Standard Time", "America/Denver"),
    ("New Zealand Standard Time", "Pacific/Auckland"),
    ("Pacific Standard Time", "America/Los_Angeles"),
    ("Romance Standard Time", "Europe/Paris"),
    ("Russian Standard Time", "Europe/Moscow"),
    ("SA Pacific Standard Time", "America/Bogota"),
    ("SE Asia Standard Time", "Asia/Bangkok"),
    ("Singapore Standard Time", "Asia/Singapore"),
    ("South Africa Standard Time", "Africa/Johannesburg"),
    ("Tokyo Standard Time", "Asia/Tokyo"),
    ("Turkey Standard Time", "Europe/Istanbul"),
    ("US Mountain Standard Time", "America/Phoenix"),
    ("W. Australia Standard Time", "Australia/Perth"),
    ("W. Central Africa Standard Time", "Africa/Lagos"),
    ("W. Europe Standard Time", "Europe/Berlin"),
    ("West Asia Standard Time", "Asia/Tashkent"),
];

impl Calendar {
    /// Every meeting that starts before `until`, one for each time it takes place, with its id.
    fn occasions(&self, until: Timestamp) -> Vec<(String, Result<Occasion, AdapterError>)> {
        let mut found = Vec::new();
        for event in self.events.iter().filter(|event| event.value("STATUS").as_deref() != Some("CANCELLED"))
        {
            let uid = event.uid();
            let Some((starts, all_day)) = event.get("DTSTART").and_then(|line| moment(line, &self.zones))
            else {
                found.push((uid, Err(AdapterError::permanent("a meeting has no start that can be read"))));
                continue;
            };
            let changed = event.get("RECURRENCE-ID").and_then(|line| moment(line, &self.zones));
            let made = |starts: Timestamp, repeats: bool| Occasion {
                starts,
                ends: self.end(event, starts),
                all_day,
                repeats,
                lines: event.0.clone(),
            };
            match (changed, event.get("RRULE").is_some() || event.get("RDATE").is_some()) {
                (Some((instead_of, _)), _) => {
                    found.push((format!("{uid}/{instead_of}"), Ok(made(starts, true))))
                }
                (None, false) => found.push((uid, Ok(made(starts, false)))),
                (None, true) => match self.times(event, starts, until) {
                    Ok(times) => {
                        let moved = self.moved(&uid);
                        let times = times.into_iter().filter(|time| !moved.contains(time));
                        found.extend(times.map(|time| (format!("{uid}/{time}"), Ok(made(time, true)))));
                    }
                    Err(error) => found.push((uid, Err(error))),
                },
            }
        }
        found.retain(|(_, one)| one.as_ref().is_ok_and(|one| one.starts <= until) || one.is_err());
        found
    }

    /// The times of a repeating meeting that have an event of their own, or were called off.
    fn moved(&self, uid: &str) -> Vec<Timestamp> {
        let same = self.events.iter().filter(|event| event.uid() == uid);
        same.filter_map(|event| Some(moment(event.get("RECURRENCE-ID")?, &self.zones)?.0)).collect()
    }

    fn end(&self, event: &Event, starts: Timestamp) -> Option<Timestamp> {
        let first = moment(event.get("DTSTART")?, &self.zones)?.0;
        let last = moment(event.get("DTEND")?, &self.zones)?.0;
        starts.checked_add(first.until(last).ok()?).ok()
    }

    fn times(
        &self,
        event: &Event,
        starts: Timestamp,
        until: Timestamp,
    ) -> Result<Vec<Timestamp>, AdapterError> {
        let wrong =
            |_: rrule::RRuleError| AdapterError::permanent("how often a meeting repeats cannot be read");
        let first = event.get("DTSTART").map(|line| line.value.trim().to_owned()).unwrap_or_default();
        let name = event.get("DTSTART").and_then(|line| line.parameters.get("TZID"));
        let zone = zone(name, &self.zones).unwrap_or(TimeZone::UTC);
        // A rule is counted in the meeting's own time zone, so that nine o'clock stays nine o'clock all year.
        let start = match zone.iana_name() {
            Some(zone) if first.len() == 15 => format!("DTSTART;TZID={zone}:{first}"),
            _ => format!("DTSTART:{}", starts.strftime("%Y%m%dT%H%M%SZ")),
        };
        let rules =
            event.all("RRULE").map(|line| format!("\nRRULE:{}", rule(&line.value))).collect::<String>();
        let mut times: Vec<Timestamp> = if rules.is_empty() {
            vec![starts]
        } else {
            let set: RRuleSet = format!("{start}{rules}").parse().map_err(wrong)?;
            let times = set.into_iter().filter_map(|date| Timestamp::from_second(date.timestamp()).ok());
            times.take_while(|time| *time <= until).take(MOST_TIMES).collect()
        };
        times.extend(self.listed(event, "RDATE"));
        let left_out = self.listed(event, "EXDATE");
        times.retain(|time| !left_out.contains(time));
        times.sort_unstable();
        times.dedup();
        Ok(times)
    }

    /// The moments of a line that holds several: `EXDATE:20260105T090000Z,20260112T090000Z`.
    fn listed(&self, event: &Event, name: &str) -> Vec<Timestamp> {
        let lines = event.all(name);
        let one = |line: &Property| {
            let many =
                line.value.split(',').map(|value| Property { value: value.to_owned(), ..line.clone() });
            many.filter_map(|line| Some(moment(&line, &self.zones)?.0)).collect::<Vec<_>>()
        };
        lines.flat_map(one).collect()
    }
}

impl Reader {
    fn calendar(&self) -> Result<Calendar, AdapterError> {
        let text = match &self.from {
            From::Nowhere => return Err(AdapterError::config("give the secret `url`, or `file`")),
            From::File(path) => std::fs::read_to_string(path).map_err(|error| {
                AdapterError::config(format!("{} cannot be read: {error}", path.display()))
            })?,
            From::Address(url) => {
                let answer = self.http.send(&Request::get(url))?;
                if answer.is_missing() {
                    return Err(AdapterError::auth(
                        "the calendar's address does not work any more; copy it again",
                    ));
                }
                answer.text
            }
        };
        parse(&text)
    }
}

impl Adapter for Reader {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError> {
        Ok(vec![match self.calendar() {
            Ok(calendar) => Check::ok(format!("read the calendar: {} events", calendar.events.len())),
            Err(error) => Check::failed("read the calendar", error.message),
        }])
    }

    fn streams(&mut self) -> Result<Vec<Stream>, AdapterError> {
        Ok(vec![Stream { name: STREAM.into(), title: None, changes: false, closed: false }])
    }

    fn read(&mut self, _: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError> {
        let calendar = self.calendar()?;
        let until = Timestamp::from_second(Timestamp::now().as_second() + self.config.days_ahead * DAY);
        let until = until.map_err(|error| AdapterError::config(error.to_string()))?;
        let since = match &self.config.since {
            None => None,
            Some(day) => Some(super::super::shape::date(&json!(day)).ok_or_else(|| {
                AdapterError::config(format!("`since` is a day like 2025-01-31, not `{day}`"))
            })?),
        };
        let mut given = std::collections::BTreeSet::new();
        for (id, occasion) in calendar.occasions(until) {
            let occasion = match occasion {
                Ok(occasion) if since.is_some_and(|since| occasion.starts < since) => continue,
                Ok(occasion) => occasion,
                Err(error) => {
                    out.failed(ItemFailure { id: Some(id), error })?;
                    continue;
                }
            };
            if !given.insert(id.clone()) {
                continue;
            }
            let event = Event(occasion.lines.clone());
            let owner = self.config.owner.as_deref();
            let all = guests(&event);
            // A class one does not know is private: RFC 5545, 3.8.1.3.
            let private =
                event.value("CLASS").is_some_and(|class| !class.trim().eq_ignore_ascii_case("PUBLIC"));
            // A guest may have written into her own copy what is not for the others. With no host it is of the calendar's owner.
            let host = all.iter().find(|guest| guest.host).map(|guest| guest.email.as_str());
            let hosts = host.is_none()
                || owner.is_some_and(|owner| host == Some(owner.trim().to_lowercase().as_str()));
            let guests = all.iter().filter(|_| hosts).map(|guest| guest.email.clone());
            let readers = self.config.read_by.readers(private, guests, owner);
            let body = serde_json::to_value(&occasion).map_err(|e| AdapterError::permanent(e.to_string()))?;
            out.item(RawItem { id, body: Body::Json(body), changed_at: None, readers })?;
        }
        Ok(Coverage { everything: true })
    }

    fn normalize(&mut self, _: &str, _: &str, raw: &[u8]) -> Result<Document, AdapterError> {
        let occasion: Occasion =
            serde_json::from_slice(raw).map_err(|error| AdapterError::permanent(error.to_string()))?;
        let event = Event(occasion.lines);
        let about = event.value("DESCRIPTION").map(|about| plain(&about));
        let place = event.value("LOCATION");
        let link = ["X-GOOGLE-CONFERENCE", "X-MICROSOFT-SKYPETEAMSMEETINGURL", "URL"]
            .iter()
            .find_map(|name| call_link(&event.value(name)?));
        let link = link.or_else(|| call_link(place.as_deref()?)).or_else(|| call_link(about.as_deref()?));
        let free = event.value("TRANSP").as_deref() == Some("TRANSPARENT") && guests(&event).len() < 2;
        let meeting = Meeting {
            title: event.value("SUMMARY"),
            guests: guests(&event),
            about,
            place,
            link,
            starts: Some(occasion.starts),
            ends: occasion.ends,
            all_day: occasion.all_day,
            repeats: occasion.repeats,
            others_hidden: false,
            other: free.then(|| "a note in the calendar, not a meeting".to_owned()),
        };
        Ok(meeting.document())
    }
}

fn guests(event: &Event) -> Vec<Guest> {
    let person = |line: &Property, host: bool| {
        let value = line.value.trim();
        let email =
            value.get(..7).filter(|start| start.eq_ignore_ascii_case("mailto:")).map(|_| &value[7..])?;
        let is = |name: &str, wanted: &str| {
            line.parameters.get(name).is_some_and(|held| held.eq_ignore_ascii_case(wanted))
        };
        if is("CUTYPE", "ROOM") || is("CUTYPE", "RESOURCE") {
            return None;
        }
        let name = line.parameters.get("CN").filter(|name| !name.contains('@') && !name.is_empty()).cloned();
        Some(Guest { name, email: email.trim().to_lowercase(), host, declined: is("PARTSTAT", "DECLINED") })
    };
    let host = event.get("ORGANIZER").and_then(|line| person(line, true));
    let mut all: Vec<Guest> = host.into_iter().collect();
    for guest in event.all("ATTENDEE").filter_map(|line| person(line, false)) {
        match all.iter_mut().find(|held| held.email == guest.email) {
            Some(held) => {
                held.name = held.name.take().or(guest.name);
                held.declined |= guest.declined;
            }
            None => all.push(guest),
        }
    }
    all
}
