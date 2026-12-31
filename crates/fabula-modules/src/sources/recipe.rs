//! What a recipe says: where the lists of a JSON API are, how they page, what else each item needs, and which value is what.

use std::collections::BTreeMap;

use fabula_core::config::parse_duration;
use fabula_core::protocol::{AdapterError, Timestamp};
use jiff::SignedDuration;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use super::shape::{self, FieldShape, OneOf, Shape};
use super::token::SignIn;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub base: String,
    /// Sent with every request. `{token}` and other secrets of the source are filled in.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// The least time between two requests, in milliseconds.
    #[serde(default)]
    pub pause_ms: u64,
    /// What the recipe leaves open is this, unless the source's own `vars` say otherwise.
    #[serde(default)]
    vars: BTreeMap<String, String>,
    /// How to get `{token}`, where the source's key is not what is sent with a request.
    #[serde(default)]
    pub sign_in: Option<SignIn>,
    /// Asked once before anything is listed. What each answers fills `{name.place}` in a path or a query.
    #[serde(default)]
    pub first: BTreeMap<String, First>,
    pub streams: Vec<StreamRecipe>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct First {
    pub path: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamRecipe {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub query: BTreeMap<String, String>,
    /// Sent as JSON with POST, for APIs that list so.
    #[serde(default)]
    pub body: Option<Value>,
    /// The place of the list in an answer. Empty when the answer is the list.
    #[serde(default)]
    pub items: String,
    /// A template of the item's id.
    #[serde(default = "id")]
    pub id: String,
    #[serde(default)]
    pub paging: Paging,
    /// How to ask for what changed. Without it everything is read each time.
    #[serde(default)]
    pub changes: Option<Changes>,
    /// What the list does not give of an item, asked for each.
    #[serde(default)]
    pub more: Vec<More>,
    /// An item that holds anything at this place is marked as deleted.
    #[serde(default)]
    pub deleted: Option<String>,
    /// The list goes back only so far, as one of numbers by day does. What is older and stands in it no more is kept, and not taken for deleted.
    #[serde(default)]
    pub only_of_late: bool,
    /// Places of an item that change with nothing said. They are not kept, so they make no revision.
    #[serde(default)]
    pub leave_out: Vec<String>,
    pub document: Shape,
}

fn id() -> String {
    "{id}".into()
}

/// One more question for each item.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct More {
    /// The place of a list in the item. It is asked for each of them, which the templates know as `{each.name}`, and `into` is a place in it.
    #[serde(default)]
    pub each: Option<String>,
    /// Only for those of the list that say so.
    #[serde(default)]
    pub only: Option<Only>,
    /// A template of the item, or an address that the item itself gives, at the same host as `base`.
    pub path: String,
    #[serde(default)]
    pub query: BTreeMap<String, String>,
    /// The place of a list in the answer, of which every page is read. Without it the whole answer is meant.
    #[serde(default)]
    pub items: Option<String>,
    #[serde(default)]
    pub paging: Paging,
    /// Where in the item the answer is put. Without it the answer takes the place of the item: it is the item, asked for by its id.
    #[serde(default)]
    pub into: Option<String>,
    /// The answer is a file, and this a template of its name. What it says is put into the item: `parts`, its pages, or `why` there are none.
    #[serde(default)]
    pub file: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Only {
    at: String,
    is: Vec<String>,
}

impl More {
    pub fn is_for(&self, one: &Value) -> bool {
        let told = |only: &Only| shape::text_at(one, &only.at).is_some_and(|told| only.is.contains(&told));
        self.only.as_ref().is_none_or(told)
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Paging {
    /// One answer holds everything.
    #[default]
    None,
    /// The answer gives a cursor at `next`; it is sent back as `param`. Where the last answer gives one too, `more` is the place that
    /// says whether anything follows.
    Cursor {
        next: String,
        param: String,
        #[serde(default)]
        more: Option<String>,
    },
    /// Pages are counted. A page with fewer than `size` items is the last.
    Page {
        param: String,
        #[serde(default = "one")]
        first: u64,
        size: usize,
    },
    /// Items are counted.
    Offset { param: String, size: usize },
    /// The id of the last item is sent back as `param`, while the answer says at `more` that there is more.
    Last {
        param: String,
        #[serde(default = "has_more")]
        more: String,
        #[serde(default = "plain_id")]
        id: String,
    },
    /// The answer gives the address of the next page, at `next` or in the `Link` header.
    Link { next: Option<String> },
}

const fn one() -> u64 {
    1
}

fn has_more() -> String {
    "has_more".into()
}

fn plain_id() -> String {
    "id".into()
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Changes {
    /// The parameter that takes a time.
    pub param: String,
    /// What is sent there, when it is more than the time: `updated_at>{since}`.
    #[serde(default = "since")]
    pub value: String,
    /// The place in an item of the time that `param` goes by.
    pub field: String,
    /// How far before the last read the next one begins: `2d`.
    #[serde(default, deserialize_with = "span")]
    back: SignedDuration,
    /// `field` says when a thing takes place, not when it changed. The next read then begins at the time of this one, not at the
    /// newest that was seen: a booking for next month would hide those for next week.
    #[serde(default)]
    pub ahead: bool,
}

fn since() -> String {
    "{since}".into()
}

fn span<'de, D: Deserializer<'de>>(from: D) -> Result<SignedDuration, D::Error> {
    let text = String::deserialize(from)?;
    let span = parse_duration(&text).and_then(|span| SignedDuration::try_from(span).ok());
    span.ok_or_else(|| serde::de::Error::custom(format!("`{text}` is not like 15m, 6h or 7d")))
}

impl Changes {
    /// The time to ask from, by what the last read left.
    pub fn since(&self, cursor: &str) -> String {
        if self.back.is_zero() {
            return cursor.to_owned();
        }
        let time = shape::date(&cursor.into()).and_then(|time| time.checked_sub(self.back).ok());
        time.map_or_else(|| cursor.to_owned(), |time| time.to_string())
    }

    /// Whether an item lies before what is asked for: it was given when it last changed, and is held as it is.
    pub fn is_before(&self, item: &Value, since: &str) -> bool {
        let time = shape::at(item, &self.field).and_then(shape::date);
        time.zip(shape::date(&since.into())).is_some_and(|(time, since): (Timestamp, _)| time < since)
    }
}

impl StreamRecipe {
    pub fn id_of(&self, item: &Value) -> Result<String, AdapterError> {
        let id = shape::fill(&self.id, item);
        id.ok_or_else(|| AdapterError::permanent(format!("an item has nothing at `id = \"{}\"`", self.id)))
    }

    pub fn is_deleted(&self, item: &Value) -> bool {
        self.deleted.as_ref().is_some_and(|place| shape::holds(item, place))
    }
}

/// Puts what is known into a template and leaves the rest open.
fn put(text: &mut String, vars: &BTreeMap<String, String>) {
    put_days(text, jiff::Timestamp::now());
    for (name, value) in vars.iter().filter(|(_, value)| !value.trim().is_empty()) {
        *text = text.replace(&format!("{{{name}}}"), value.trim());
    }
}

/// Puts days where a text leaves them open, for services that take no other word for one: `{today}`, and `{today-90}` for so many before it.
fn put_days(text: &mut String, now: jiff::Timestamp) {
    let mut done = String::new();
    let mut rest = text.as_str();
    while let Some((before, after)) = rest.split_once("{today") {
        done.push_str(before);
        let back = after.split_once('}').and_then(|(back, after)| {
            let days = if back.is_empty() { 0 } else { back.strip_prefix('-')?.parse::<u16>().ok()? };
            let day = now.checked_sub(jiff::SignedDuration::from_hours(24 * i64::from(days))).ok()?;
            Some((day.strftime("%Y-%m-%d").to_string(), after))
        });
        match back {
            Some((day, after)) => {
                done.push_str(&day);
                rest = after;
            }
            None => {
                done.push_str("{today");
                rest = after;
            }
        }
    }
    done.push_str(rest);
    *text = done;
}

/// The same in every text of a body.
fn put_all(body: &mut Value, vars: &BTreeMap<String, String>) {
    match body {
        Value::String(text) => put(text, vars),
        Value::Array(list) => list.iter_mut().for_each(|one| put_all(one, vars)),
        Value::Object(map) => map.values_mut().for_each(|one| put_all(one, vars)),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

impl Recipe {
    /// Puts the source's `vars` where the address, a path, a query or a body leaves something open.
    pub fn filled(mut self, given: &BTreeMap<String, String>) -> Result<Self, String> {
        let mut vars = std::mem::take(&mut self.vars);
        vars.extend(given.clone());
        let first = &self.first;
        let whole = |text: &mut String, also: &[&String]| {
            put(text, &vars);
            let mut open = text.split('{').skip(1).filter_map(|rest| rest.split('}').next());
            let left = open.find(|place| {
                let name = place.split('.').next().unwrap_or_default();
                !also.iter().any(|one| *one == name)
            });
            left.map_or(Ok(()), |_| Err(format!("`{text}` leaves something open that `vars` does not give")))
        };
        whole(&mut self.base, &[])?;
        if let Some(sign_in) = &mut self.sign_in {
            whole(&mut sign_in.url, &[])?;
            sign_in.jwt.values_mut().try_for_each(|claim| whole(claim, &[]))?;
            // What else these leave open are secrets.
            sign_in.form.values_mut().for_each(|value| put(value, &vars));
        }
        let told: Vec<&String> = first.keys().collect();
        for stream in &mut self.streams {
            whole(&mut stream.path, &told)?;
            stream.query.values_mut().try_for_each(|value| whole(value, &told))?;
            if let Some(body) = &mut stream.body {
                put_all(body, &vars);
            }
            // What else these leave open is the item's.
            for more in &mut stream.more {
                if more.each.is_some() && more.into.is_none() {
                    return Err(format!("`more` with `each` needs `into`, in {}", stream.name));
                }
                put(&mut more.path, &vars);
                more.query.values_mut().for_each(|value| put(value, &vars));
            }
            if let Some(url) = &mut stream.document.url {
                put(url, &vars);
            }
        }
        for first in self.first.values_mut() {
            whole(&mut first.path, &[])?;
        }
        Ok(self)
    }

    /// Adds the company's own fields and dates, and what else it wants to ask with. What has the name of a recipe's takes its place.
    pub fn with(
        mut self,
        fields: BTreeMap<String, BTreeMap<String, FieldShape>>,
        dates: BTreeMap<String, String>,
        query: BTreeMap<String, BTreeMap<String, String>>,
    ) -> Result<Self, String> {
        for (name, query) in query {
            self.stream("query", &name)?.query.extend(query);
        }
        for (name, fields) in fields {
            self.stream("fields", &name)?.document.fields.extend(fields);
        }
        for (name, place) in dates {
            self.stream("at", &name)?.document.at = Some(OneOf::One(place));
        }
        Ok(self)
    }

    /// Says where the records of a stream name a room of their company.
    pub fn with_rooms(mut self, rooms: BTreeMap<String, BTreeMap<String, String>>) -> Result<Self, String> {
        for (name, rooms) in rooms {
            let parties = &mut self.stream("rooms", &name)?.document.parties;
            let company = parties
                .iter_mut()
                .find(|party| party.organisation.is_some() || !party.organisation_keys.is_empty());
            let company =
                company.ok_or_else(|| format!("`rooms`: the records of `{name}` name no company"))?;
            company.rooms.extend(rooms);
        }
        Ok(self)
    }

    fn stream(&mut self, word: &str, name: &str) -> Result<&mut StreamRecipe, String> {
        let known = self.streams.iter().map(|one| &*one.name).collect::<Vec<_>>().join(", ");
        let found = self.streams.iter_mut().find(|stream| stream.name == name);
        found.ok_or_else(|| format!("`{word}` names no stream `{name}`; there are {known}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_is_put_where_a_text_leaves_it_open() {
        let now = "2026-03-01T01:00:00Z".parse().unwrap();
        for (open, filled) in [
            ("from {today-90} to {today}", "from 2025-12-01 to 2026-03-01"),
            ("{today-1}{today-1}", "2026-02-282026-02-28"),
            ("{today+1} {today-x} {todays} {site} {today", "{today+1} {today-x} {todays} {site} {today"),
        ] {
            let mut text = open.to_owned();
            put_days(&mut text, now);
            assert_eq!(text, filled);
        }
    }
}
