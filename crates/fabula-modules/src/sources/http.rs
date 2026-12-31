//! Any JSON API, driven by a recipe: where the lists are, how they page, and which value is what. No code.

use std::collections::BTreeMap;
use std::path::PathBuf;

use fabula_core::http::{self, Request};
use fabula_core::protocol::{
    Adapter, AdapterError, AdapterInfo, Body, Check, Coverage, Document, ErrorClass, GoneBy, ItemFailure,
    Mode, Out, RawItem, ReadRequest, Readers, SecretSpec, Stream,
};
use fabula_core::registry::{AdapterKind, SourceSetup};
use serde::Deserialize;
use serde_json::{Value, json};

use super::recipe::{Changes, More, Paging, Recipe, StreamRecipe};
use super::shape::{self, FieldShape};
use super::token::Held;
use crate::files::{self, FileText};

/// More pages than this in one read means the paging goes round in circles.
const MOST_PAGES: usize = 10_000;

/// Recipes that come with Fabula. Each was run against the real service before it was put here.
const BUILT_IN: &[(&str, &str)] = &[
    ("attio", include_str!("../../recipes/attio.toml")),
    ("calendly", include_str!("../../recipes/calendly.toml")),
    ("docusign", include_str!("../../recipes/docusign.toml")),
    ("github-releases", include_str!("../../recipes/github-releases.toml")),
    ("google-analytics", include_str!("../../recipes/google-analytics.toml")),
    ("granola", include_str!("../../recipes/granola.toml")),
    ("heyreach", include_str!("../../recipes/heyreach.toml")),
    ("posthog", include_str!("../../recipes/posthog.toml")),
    ("search-console", include_str!("../../recipes/search-console.toml")),
    ("stripe", include_str!("../../recipes/stripe.toml")),
    ("twenty", include_str!("../../recipes/twenty.toml")),
];

/// A wrong word is caught when the recipe is read.
#[derive(Clone, Debug, Deserialize)]
struct Config {
    /// A recipe file, from the config's own folder, or the name of a built-in one.
    recipe: Option<PathBuf>,
    /// What the recipe leaves open: `{repo}` in a path or a query.
    #[serde(default)]
    vars: BTreeMap<String, String>,
    /// Fields of the company's own, by stream, beside those the recipe names.
    #[serde(default)]
    fields: BTreeMap<String, BTreeMap<String, FieldShape>>,
    /// Another place for the date of a stream's documents: a deal's day it came to its stage, where the company keeps one.
    #[serde(default)]
    at: BTreeMap<String, String>,
    /// Where a record names a room of its company, such as a channel of a chat: by stream, the source of that room and the place of its id.
    #[serde(default)]
    rooms: BTreeMap<String, BTreeMap<String, String>>,
    /// More to ask a list with, by stream, beside what the recipe asks.
    #[serde(default)]
    query: BTreeMap<String, BTreeMap<String, String>>,
    /// Or the recipe itself.
    #[serde(flatten)]
    inline: BTreeMap<String, Value>,
}

pub struct Http;

impl AdapterKind for Http {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            kind: "http".into(),
            title: "Any JSON API".into(),
            summary: "Reads any API that lists JSON, by a recipe file: the address, the paging and which value is what. See \
                      docs/recipes.md."
                .into(),
            document_version: 2,
            config_schema: json!({
                "type": "object",
                "properties": {
                    "recipe": { "type": "string", "description": format!("A recipe file, from the config's own folder, or a \
                                built-in one: {}. Or write the recipe here: base, headers, pause_ms, streams",
                                BUILT_IN.iter().map(|(name, _)| *name).collect::<Vec<_>>().join(", ")) },
                    "vars": { "type": "object", "description": "What the recipe leaves open, such as `{repo}` in a path" },
                    "fields": { "type": "object", "description": "Fields of your own, by stream, beside those of the recipe: \
                                { deals = { region = \"custom.region\" } }" },
                    "query": { "type": "object", "description": "More to ask a stream's list with: { deals = { pipeline = \"sales\" } }" },
                    "at": { "type": "object", "description": "Another place for a stream's date: { deals = \"custom.in_stage_since\" }" },
                    "rooms": { "type": "object", "description": "Where a record names a channel of its company, by stream: the source of \
                               the channel and the place of its id: { companies = { chat = \"slackChannelId\" } }. What is said there \
                               is then of that company" }
                }
            }),
            secrets: vec![SecretSpec {
                name: "token".into(),
                help: "Filled in where the recipe says {token}. A recipe may name others.".into(),
                required: false,
            }],
        }
    }

    fn build(&self, source: SourceSetup) -> Result<Box<dyn Adapter>, AdapterError> {
        let config: Config = source.config()?;
        let wrong =
            |error: String| AdapterError::config(format!("sources.{}: the recipe: {error}", source.name));
        let recipe: Recipe = match &config.recipe {
            Some(name) => toml::from_str(&text(&source, name)?).map_err(|e| wrong(e.to_string()))?,
            None => serde_json::from_value(json!(config.inline)).map_err(|e| wrong(e.to_string()))?,
        };
        let recipe = recipe
            .filled(&config.vars)
            .and_then(|recipe| recipe.with(config.fields, config.at, config.query))
            .and_then(|recipe| recipe.with_rooms(config.rooms))
            .map_err(wrong)?;
        let pause = std::time::Duration::from_millis(recipe.pause_ms);
        let secrets = json!(source.secrets);
        let mut client = source.http.clone().with_pause(pause);
        let mut missing = None;
        let mut late = Vec::new();
        for (name, value) in &recipe.headers {
            match shape::fill(value, &secrets) {
                // It waits for the token that signing in gives.
                _ if recipe.sign_in.is_some() && value.contains("{token}") => {
                    late.push((name.clone(), value.clone()))
                }
                Some(value) => client = client.with_header(name, value),
                None => {
                    missing =
                        Some(format!("the header {name} needs a secret the source does not have: {value}"))
                }
            }
        }
        let entrance = Entrance { http: source.http, secrets: source.secrets, late, held: Held::default() };
        Ok(Box::new(Reader { recipe, http: client, missing, told: None, entrance }))
    }

    fn shapes(&self, source: &SourceSetup) -> Result<String, AdapterError> {
        let config: Config = source.config()?;
        let recipe: Value = match &config.recipe {
            Some(name) => toml::from_str(&text(source, name)?)
                .map_err(|error| AdapterError::config(format!("sources.{}: {error}", source.name)))?,
            None => json!(config.inline),
        };
        let own = |key: &str| source.config.get(key).cloned().unwrap_or_default();
        let mut vars = own("vars");
        if let Some(usual) = recipe["vars"].as_object() {
            let mut all = usual.clone();
            all.extend(vars.as_object().cloned().unwrap_or_default());
            vars = all.into();
        }
        let mut shapes = vec![json!(shape::documents(&recipe["streams"])), vars, own("fields"), own("at")];
        // Named only where there are some, so that nothing is made again for who has none.
        shapes.extend(Some(own("rooms")).filter(|rooms| !rooms.is_null()));
        Ok(json!(shapes).to_string())
    }
}

/// A company's own file comes before a built-in recipe of the same name.
fn text(source: &SourceSetup, name: &std::path::Path) -> Result<String, AdapterError> {
    let path = source.root.join(name);
    let built_in = BUILT_IN.iter().find(|(held, _)| name.as_os_str() == *held);
    match (path.is_file(), built_in) {
        (false, Some((_, text))) => Ok((*text).to_owned()),
        _ => std::fs::read_to_string(&path).map_err(|error| {
            let known = BUILT_IN.iter().map(|(name, _)| *name).collect::<Vec<_>>().join(", ");
            let what = format!(
                "sources.{}: no recipe {} ({error}), and built in are {known}",
                source.name,
                path.display()
            );
            AdapterError::config(what)
        }),
    }
}

struct Reader {
    recipe: Recipe,
    http: http::Http,
    /// Reading what is stored needs no secret, so a missing one is told only when it is used.
    missing: Option<String>,
    /// What the recipe's `first` questions answered, once they were asked.
    told: Option<Value>,
    entrance: Entrance,
}

/// What signing in takes, and the token it gave.
struct Entrance {
    /// Without the headers of the recipe: they are not for the server that gives tokens.
    http: http::Http,
    secrets: BTreeMap<String, String>,
    /// Headers that hold the token.
    late: Vec<(String, String)>,
    held: Held,
}

const LACKS: &str = "a part of it is not there; check `more.path`";

/// One answer of a list, and all that follow it.
struct Pages<'a> {
    items: &'a str,
    paging: &'a Paging,
}

impl Reader {
    fn stream(&self, name: &str) -> Result<StreamRecipe, AdapterError> {
        let found = self.recipe.streams.iter().find(|stream| stream.name == name).cloned();
        found.ok_or_else(|| AdapterError::config(format!("the recipe has no stream `{name}`")))
    }

    /// None when what is asked for is not there.
    fn ask(&self, request: &Request) -> Result<Option<http::Response>, AdapterError> {
        if let Some(missing) = &self.missing {
            return Err(AdapterError::config(missing.clone()));
        }
        let mut request = request.clone();
        if let Some(how) = &self.recipe.sign_in {
            let token = self.entrance.held.token(&self.entrance.http, how, &self.entrance.secrets)?;
            for (name, value) in &self.entrance.late {
                request = request.header(name, value.replace("{token}", &token));
            }
        }
        Ok(Some(self.http.send(&request)?).filter(|answer| !answer.is_missing()))
    }

    fn get(&self, request: &Request) -> Result<http::Response, AdapterError> {
        self.ask(request)?.ok_or_else(|| AdapterError::config("the source has nothing there; check `path`"))
    }

    fn at(&self, path: &str) -> Request {
        Request::get(format!("{}{path}", self.recipe.base.trim_end_matches('/')))
    }

    /// Asks what the recipe wants to know before anything is listed. Once for as long as this adapter lives.
    fn told(&mut self) -> Result<Value, AdapterError> {
        if let Some(told) = &self.told {
            return Ok(told.clone());
        }
        let mut told = serde_json::Map::new();
        for (name, first) in &self.recipe.first {
            told.insert(name.clone(), self.get(&self.at(&first.path))?.json()?);
        }
        let told = Value::Object(told);
        self.told = Some(told.clone());
        Ok(told)
    }

    fn first(&mut self, stream: &StreamRecipe, since: Option<&str>) -> Result<Request, AdapterError> {
        let told = self.told()?;
        let fill = |text: &str| {
            shape::fill(text, &told).ok_or_else(|| {
                AdapterError::config(format!("the answers to `first` hold nothing for `{text}`"))
            })
        };
        let mut request = self.at(&fill(&stream.path)?);
        request.body.clone_from(&stream.body);
        for (name, value) in &stream.query {
            request = request.query(name, fill(value)?);
        }
        if let (Some(changes), Some(since)) = (&stream.changes, since) {
            // The recipe's own first day stands: looking back does not go behind it.
            let own = sent(&request, &changes.param).and_then(|own| shape::date(&own.into()));
            if own.is_none_or(|own| shape::date(&since.into()).is_none_or(|since| since > own)) {
                request = with(&request, &changes.param, &changes.value.replace("{since}", since).into());
            }
        }
        Ok(opened(request, &stream.paging))
    }

    /// Every page from this request on.
    fn pages(
        &self,
        first: Request,
        list: &Pages<'_>,
        each: &mut dyn FnMut(Vec<Value>) -> Result<(), AdapterError>,
    ) -> Result<(), AdapterError> {
        let mut next = Some(first);
        let mut pages = 0;
        while let Some(request) = next {
            pages += 1;
            if pages > MOST_PAGES {
                return Err(AdapterError::permanent("the pages do not end; check `paging`"));
            }
            let answer = self.get(&request)?;
            let body = answer.json()?;
            let items = page(list.items, &body)?;
            let end = (items.len(), items.last().cloned());
            each(items)?;
            next = following(list.paging, &request, &answer, &body, end)?;
        }
        Ok(())
    }

    /// The item with all that its stream asks for beside the list. None when the source, asked for it by its id, has it no more.
    fn whole(&self, stream: &StreamRecipe, mut item: Value) -> Result<Option<Value>, AdapterError> {
        for more in &stream.more {
            if let Some(list) = &more.each {
                self.each(more, list, &mut item)?;
                continue;
            }
            match (self.more(more, &item)?, &more.into) {
                (Some(found), Some(place)) => shape::put_in(&mut item, place, found),
                (Some(found), None) => item = found,
                (None, None) => return Ok(None),
                (None, Some(_)) => return Err(AdapterError::permanent(LACKS)),
            }
        }
        Ok(Some(item))
    }

    /// Asks for more about every one of a list in the item.
    fn each(&self, more: &More, list: &str, item: &mut Value) -> Result<(), AdapterError> {
        let mut about = item.clone();
        let all = shape::each_at(item, list).into_iter().cloned().collect::<Vec<_>>();
        for (place, one) in all.into_iter().enumerate().filter(|(_, one)| more.is_for(one)) {
            about["each"] = one;
            let found = self.more(more, &about)?.ok_or_else(|| AdapterError::permanent(LACKS))?;
            if let Some((held, into)) = shape::here(item, &format!("{list}.{place}")).zip(more.into.as_ref())
            {
                shape::put_in(held, into, found);
            }
        }
        Ok(())
    }

    /// The answer to one more question. None when nothing is there.
    fn more(&self, more: &More, item: &Value) -> Result<Option<Value>, AdapterError> {
        let request = self.about(more, item)?;
        if let Some(name) = &more.file {
            let name = shape::fill(name, item).unwrap_or_else(|| "a file with no name".into());
            return self.file(Request { file: true, ..request }, name).map(|file| Some(json!(file)));
        }
        let Some(items) = &more.items else {
            return self.ask(&request)?.map(|answer| answer.json()).transpose();
        };
        let mut all = Vec::new();
        self.pages(request, &Pages { items, paging: &more.paging }, &mut |page| {
            all.extend(page);
            Ok(())
        })?;
        Ok(Some(Value::Array(all)))
    }

    /// What a file says. One that is not given says so in its place, and holds up nothing else.
    fn file(&self, request: Request, name: String) -> Result<FileText, AdapterError> {
        let none = |why: &str| FileText { name: name.clone(), why: Some(why.into()), ..FileText::default() };
        let answer = match self.ask(&request) {
            Ok(Some(answer)) => answer,
            Ok(None) => return Ok(none("not read: the source has it no more")),
            Err(error) if error.class == ErrorClass::Permanent => {
                return Ok(none("not read: the source does not give it"));
            }
            Err(error) => return Err(error),
        };
        // By what the source gives, not by its name: some keep the name of what they made a PDF of.
        let ending = files::ending("", answer.header("content-type").unwrap_or_default());
        Ok(match ending.or_else(|| files::ending(&name, "")) {
            Some(ending) => files::read_as(&name, ending, &answer.bytes),
            None => none("not read: such a file has no text"),
        })
    }

    /// The question about one item.
    fn about(&self, more: &More, item: &Value) -> Result<Request, AdapterError> {
        let fill = |text: &str| {
            shape::fill(text, item)
                .ok_or_else(|| AdapterError::permanent(format!("an item has nothing for `{text}`")))
        };
        let path = fill(&more.path)?;
        // An address that the item gives gets the key only where the recipe sends it anyway.
        let mut request = if path.starts_with("http") { self.at("").at(&path)? } else { self.at(&path) };
        for (name, value) in &more.query {
            request = request.query(name, fill(value)?);
        }
        Ok(opened(request, &more.paging))
    }

    fn give(&self, stream: &StreamRecipe, item: Value, out: &mut dyn Out) -> Result<(), AdapterError> {
        let id = stream.id_of(&item)?;
        if stream.is_deleted(&item) {
            return out.gone(&id, GoneBy::Mark);
        }
        match self.whole(stream, item) {
            Ok(None) => out.gone(&id, GoneBy::Lookup),
            Ok(Some(whole)) if stream.is_deleted(&whole) => out.gone(&id, GoneBy::Mark),
            Ok(Some(whole)) => out.item(raw(stream, id, whole)),
            // One that cannot be read holds up no other.
            Err(error) if error.class == ErrorClass::Permanent => {
                out.failed(ItemFailure { id: Some(id), error })
            }
            Err(error) => Err(error),
        }
    }

    /// Asks for one of a stream's items as a read would.
    fn try_one(&self, stream: &StreamRecipe, item: Option<Value>) -> Option<Check> {
        let item = item.filter(|_| !stream.more.is_empty())?;
        let what = format!("ask for one of {}", stream.name);
        Some(match self.whole(stream, item) {
            Ok(_) => Check::ok(what),
            Err(error) => Check::failed(what, error.message),
        })
    }
}

impl Adapter for Reader {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError> {
        let mut checks = Vec::new();
        for stream in &self.recipe.streams.clone() {
            let what = format!("list {}", stream.name);
            let tried = self
                .first(stream, None)
                .and_then(|request| self.get(&request))
                .and_then(|answer| page(&stream.items, &answer.json()?));
            match tried {
                Ok(items) => {
                    checks.push(Check::ok(format!("{what}: {} on the first page", items.len())));
                    checks.extend(self.try_one(stream, items.into_iter().next()));
                }
                Err(error) => checks.push(Check::failed(what, error.message)),
            }
        }
        Ok(checks)
    }

    fn streams(&mut self) -> Result<Vec<Stream>, AdapterError> {
        let streams = self.recipe.streams.iter();
        Ok(streams
            .map(|stream| Stream {
                name: stream.name.clone(),
                title: None,
                changes: stream.changes.is_some(),
                closed: false,
            })
            .collect())
    }

    fn read(&mut self, ask: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError> {
        let stream = self.stream(&ask.stream)?;
        let begun = jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
        let changes = stream.changes.as_ref();
        let time = |cursor: &Option<Value>| Some(changes?.since(cursor.as_ref().and_then(Value::as_str)?));
        let since = time(&ask.cursor);
        // What was given before and lies too far back to have changed is listed, and not asked for again.
        let held = time(&ask.known).filter(|_| !stream.more.is_empty());
        // The newest change seen. It is saved at the end only: a page may come in any order, and what is on the next one may
        // be older than what is on this one.
        let mut newest = ask.cursor.as_ref().and_then(Value::as_str).map(ToOwned::to_owned);
        let first = self.first(&stream, since.as_deref())?;
        self.pages(first, &Pages { items: &stream.items, paging: &stream.paging }, &mut |items| {
            for item in items {
                // The times are of one form, so text order is time order.
                newest = newest.take().max(changes.and_then(|changes| shape::text_at(&item, &changes.field)));
                let is_held =
                    |changes: &Changes| held.as_ref().is_some_and(|held| changes.is_before(&item, held));
                if changes.is_some_and(is_held) && !stream.is_deleted(&item) {
                    out.seen(&stream.id_of(&item)?)?;
                } else {
                    self.give(&stream, item, out)?;
                }
            }
            Ok(())
        })?;
        let ahead = changes.is_some_and(|changes| changes.ahead);
        if let (Some(cursor), true) = (if ahead { Some(begun) } else { newest }, stream.changes.is_some()) {
            out.checkpoint(json!(cursor))?;
        }
        Ok(Coverage { everything: ask.mode == Mode::Full && !stream.only_of_late })
    }

    fn normalize(&mut self, stream: &str, _: &str, raw: &[u8]) -> Result<Document, AdapterError> {
        let record =
            serde_json::from_slice(raw).map_err(|error| AdapterError::permanent(error.to_string()))?;
        self.stream(stream)?.document.document(&record)
    }
}

fn page(items: &str, body: &Value) -> Result<Vec<Value>, AdapterError> {
    let list = shape::at(body, items).and_then(Value::as_array);
    // An answer of another form than the recipe says must not be taken for an empty list: that would delete everything.
    list.cloned()
        .ok_or_else(|| AdapterError::permanent(format!("no list at `items = \"{items}\"` in the answer")))
}

fn raw(stream: &StreamRecipe, id: String, mut item: Value) -> RawItem {
    // Before anything is left out: the time of the change may be what flickers.
    let changes = stream.changes.as_ref().filter(|changes| !changes.ahead);
    let changed_at = changes.and_then(|changes| shape::date(shape::at(&item, &changes.field)?));
    for place in &stream.leave_out {
        shape::take_out(&mut item, place);
    }
    RawItem { id, body: Body::Json(item), changed_at, readers: Readers::AsConfigured }
}

/// The first request of a list whose pages or items are counted says where it begins.
fn opened(request: Request, paging: &Paging) -> Request {
    match paging {
        Paging::Page { param, first, .. } => with(&request, param, &(*first).into()),
        Paging::Offset { param, .. } => with(&request, param, &0.into()),
        Paging::None | Paging::Cursor { .. } | Paging::Last { .. } | Paging::Link { .. } => request,
    }
}

/// The same request with a parameter set: in the body where there is one, else in the address.
fn with(request: &Request, param: &str, value: &Value) -> Request {
    let mut next = request.clone();
    if let Some(body) = next.body.as_mut().and_then(Value::as_object_mut) {
        body.insert(param.to_owned(), value.clone());
        return next;
    }
    next.query.retain(|(name, _)| name != param);
    let value = value.as_str().map_or_else(|| value.to_string(), ToOwned::to_owned);
    next.query.push((param.to_owned(), value));
    next
}

/// What a request gives as a parameter.
fn sent(request: &Request, param: &str) -> Option<String> {
    match &request.body {
        Some(body) => shape::text_at(body, param),
        None => request.query.iter().find(|(name, _)| name == param).map(|(_, value)| value.clone()),
    }
}

fn following(
    paging: &Paging,
    request: &Request,
    answer: &http::Response,
    body: &Value,
    (count, last): (usize, Option<Value>),
) -> Result<Option<Request>, AdapterError> {
    let with = |param: &str, value: Value| with(request, param, &value);
    let sent = |param: &str| sent(request, param);
    let counted = |param: &str| sent(param).and_then(|value| value.parse::<u64>().ok()).unwrap_or_default();
    let says = |place: &str| shape::at(body, place) == Some(&Value::Bool(true));
    Ok(match paging {
        Paging::None => None,
        Paging::Page { param, size, .. } => {
            (count >= *size).then(|| with(param, (counted(param) + 1).into()))
        }
        Paging::Offset { param, size } => {
            (count >= *size).then(|| with(param, (counted(param) + count as u64).into()))
        }
        Paging::Cursor { more: Some(more), .. } if !says(more) => None,
        Paging::Cursor { next, param, .. } => match shape::text_at(body, next) {
            Some(cursor) if sent(param).as_ref() == Some(&cursor) => {
                return Err(AdapterError::permanent("the source gave the same cursor twice; check `paging`"));
            }
            Some(cursor) if cursor != "false" => Some(with(param, cursor.into())),
            _ => None,
        },
        Paging::Last { param, more, id } => {
            let id = last.and_then(|last| shape::text_at(&last, id));
            id.filter(|id| says(more) && sent(param).as_ref() != Some(id)).map(|id| with(param, id.into()))
        }
        Paging::Link { next } => {
            let address = match next {
                Some(place) => shape::text_at(body, place),
                None => answer.header("link").and_then(next_link),
            };
            address.map(|address| request.at(&address)).transpose()?
        }
    })
}

/// The address marked `rel="next"` in a `Link` header.
pub fn next_link(header: &str) -> Option<String> {
    let next = header.split(',').find(|part| part.contains("rel=\"next\""))?;
    Some(next.split_once('<')?.1.split_once('>')?.0.to_owned())
}
