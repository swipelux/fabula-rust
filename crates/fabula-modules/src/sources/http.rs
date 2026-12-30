//! Any JSON API, driven by a recipe: where the lists are, how they page, and which value is what. No code.

use std::collections::BTreeMap;
use std::path::PathBuf;

use fabula_core::http::{self, Request};
use fabula_core::protocol::{
    Adapter, AdapterError, AdapterInfo, Body, Check, Coverage, Document, Mode, Out, RawItem, ReadRequest,
    Readers, SecretSpec, Stream,
};
use fabula_core::registry::{AdapterKind, SourceSetup};
use serde::Deserialize;
use serde_json::{Value, json};

use super::shape::{self, FieldShape, Shape};

/// More pages than this in one read means the paging goes round in circles.
const MOST_PAGES: usize = 10_000;

/// Recipes that come with Fabula. Each was run against the real service before it was put here.
const BUILT_IN: &[(&str, &str)] = &[
    ("attio", include_str!("../../recipes/attio.toml")),
    ("github-releases", include_str!("../../recipes/github-releases.toml")),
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
    /// Or the recipe itself.
    #[serde(flatten)]
    inline: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipe {
    base: String,
    /// Sent with every request. `{token}` and other secrets of the source are filled in.
    #[serde(default)]
    headers: BTreeMap<String, String>,
    /// The least time between two requests, in milliseconds.
    #[serde(default)]
    pause_ms: u64,
    streams: Vec<StreamRecipe>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StreamRecipe {
    name: String,
    path: String,
    #[serde(default)]
    query: BTreeMap<String, String>,
    /// Sent as JSON with POST, for APIs that list so.
    #[serde(default)]
    body: Option<Value>,
    /// The place of the list in an answer. Empty when the answer is the list.
    #[serde(default)]
    items: String,
    /// A template of the item's id.
    #[serde(default = "id")]
    id: String,
    #[serde(default)]
    paging: Paging,
    /// How to ask for what changed. Without it everything is read each time.
    #[serde(default)]
    changes: Option<Changes>,
    /// Places of an item that change with nothing said. They are not kept, so they make no revision.
    #[serde(default)]
    leave_out: Vec<String>,
    document: Shape,
}

fn id() -> String {
    "{id}".into()
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Paging {
    /// One answer holds everything.
    #[default]
    None,
    /// The answer gives a cursor at `next`; it is sent back as `param`.
    Cursor { next: String, param: String },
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
struct Changes {
    /// The query parameter that takes a time.
    param: String,
    /// What is sent there, when it is more than the time: `updated_at>{since}`.
    #[serde(default = "since")]
    value: String,
    /// The place in an item of the time it changed.
    field: String,
}

fn since() -> String {
    "{since}".into()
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
                    "at": { "type": "object", "description": "Another place for a stream's date: { deals = \"custom.in_stage_since\" }" }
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
            .and_then(|recipe| recipe.with(config.fields, config.at))
            .map_err(wrong)?;
        let pause = std::time::Duration::from_millis(recipe.pause_ms);
        let secrets = json!(source.secrets);
        let mut client = source.http.with_pause(pause);
        let mut missing = None;
        for (name, value) in &recipe.headers {
            match shape::fill(value, &secrets) {
                Some(value) => client = client.with_header(name, value),
                None => {
                    missing =
                        Some(format!("the header {name} needs a secret the source does not have: {value}"))
                }
            }
        }
        Ok(Box::new(Reader { recipe, http: client, missing }))
    }

    fn shapes(&self, source: &SourceSetup) -> Result<String, AdapterError> {
        let config: Config = source.config()?;
        let recipe: Value = match &config.recipe {
            Some(name) => toml::from_str(&text(source, name)?)
                .map_err(|error| AdapterError::config(format!("sources.{}: {error}", source.name)))?,
            None => json!(config.inline),
        };
        let own = |key: &str| source.config.get(key).cloned().unwrap_or_default();
        Ok(json!([shape::documents(&recipe["streams"]), own("vars"), own("fields"), own("at")]).to_string())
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

impl Recipe {
    /// Puts the source's `vars` where the address, a path or a query leaves something open.
    fn filled(mut self, vars: &BTreeMap<String, String>) -> Result<Self, String> {
        let given = json!(vars);
        let fill = |text: &String| {
            shape::fill(text, &given)
                .ok_or_else(|| format!("`{text}` leaves something open that `vars` does not give"))
        };
        self.base = fill(&self.base)?;
        for stream in &mut self.streams {
            stream.path = fill(&stream.path)?;
            for value in stream.query.values_mut() {
                *value = fill(value)?;
            }
            // What else a link leaves open is the item's.
            if let Some(url) = &mut stream.document.url {
                for (name, value) in vars {
                    *url = url.replace(&format!("{{{name}}}"), value);
                }
            }
        }
        Ok(self)
    }

    /// Adds the company's own fields and dates. A field with the name of a recipe's takes its place.
    fn with(
        mut self,
        fields: BTreeMap<String, BTreeMap<String, FieldShape>>,
        dates: BTreeMap<String, String>,
    ) -> Result<Self, String> {
        for (name, fields) in fields {
            self.shape("fields", &name)?.fields.extend(fields);
        }
        for (name, place) in dates {
            self.shape("at", &name)?.at = Some(place);
        }
        Ok(self)
    }

    fn shape(&mut self, word: &str, name: &str) -> Result<&mut Shape, String> {
        let known = self.streams.iter().map(|one| &*one.name).collect::<Vec<_>>().join(", ");
        let found = self.streams.iter_mut().find(|stream| stream.name == name);
        let found = found.ok_or_else(|| format!("`{word}` names no stream `{name}`; there are {known}"))?;
        Ok(&mut found.document)
    }
}

struct Reader {
    recipe: Recipe,
    http: http::Http,
    /// Reading what is stored needs no secret, so a missing one is told only when it is used.
    missing: Option<String>,
}

impl Reader {
    fn stream(&self, name: &str) -> Result<StreamRecipe, AdapterError> {
        let found = self.recipe.streams.iter().find(|stream| stream.name == name).cloned();
        found.ok_or_else(|| AdapterError::config(format!("the recipe has no stream `{name}`")))
    }

    fn get(&self, request: &Request) -> Result<http::Response, AdapterError> {
        if let Some(missing) = &self.missing {
            return Err(AdapterError::config(missing.clone()));
        }
        let answer = self.http.send(request)?;
        if answer.is_missing() {
            return Err(AdapterError::config(format!("the source answered {}; check `path`", answer.status)));
        }
        Ok(answer)
    }

    fn first(&self, stream: &StreamRecipe, since: Option<&str>) -> Request {
        let mut request = Request::get(format!("{}{}", self.recipe.base.trim_end_matches('/'), stream.path));
        request.body.clone_from(&stream.body);
        request.query = stream.query.iter().map(|(name, value)| (name.clone(), value.clone())).collect();
        if let (Some(changes), Some(since)) = (&stream.changes, since) {
            request = request.query(&changes.param, changes.value.replace("{since}", since));
        }
        match &stream.paging {
            Paging::Page { param, first, .. } => with(&request, param, &(*first).into()),
            Paging::Offset { param, .. } => with(&request, param, &0.into()),
            Paging::None | Paging::Cursor { .. } | Paging::Last { .. } | Paging::Link { .. } => request,
        }
    }
}

impl Adapter for Reader {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError> {
        let mut checks = Vec::new();
        for stream in &self.recipe.streams {
            let what = format!("list {}", stream.name);
            let tried = self.get(&self.first(stream, None)).and_then(|answer| page(stream, &answer.json()?));
            checks.push(match tried {
                Ok(items) => Check::ok(format!("{what}: {} on the first page", items.len())),
                Err(error) => Check::failed(what, error.message),
            });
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
        let since = ask.cursor.as_ref().and_then(Value::as_str);
        // The newest change seen. It is saved at the end only: a page may come in any order, and what is on the next one may
        // be older than what is on this one.
        let mut newest = since.map(ToOwned::to_owned);
        let mut next = Some(self.first(&stream, since));
        let mut pages = 0;
        while let Some(request) = next {
            pages += 1;
            if pages > MOST_PAGES {
                return Err(AdapterError::permanent("the pages do not end; check `paging`"));
            }
            let answer = self.get(&request)?;
            let body = answer.json()?;
            let items = page(&stream, &body)?;
            let (count, last) = (items.len(), items.last().cloned());
            for item in items {
                // The times are of one form, so text order is time order.
                newest = newest.max(stream.changes.as_ref().and_then(|c| shape::text_at(&item, &c.field)));
                out.item(raw(&stream, item)?)?;
            }
            next = following(&stream, &request, &answer, &body, (count, last))?;
        }
        if let (Some(newest), true) = (newest, stream.changes.is_some()) {
            out.checkpoint(json!(newest))?;
        }
        Ok(Coverage { everything: ask.mode == Mode::Full })
    }

    fn normalize(&mut self, stream: &str, _: &str, raw: &[u8]) -> Result<Document, AdapterError> {
        let record =
            serde_json::from_slice(raw).map_err(|error| AdapterError::permanent(error.to_string()))?;
        self.stream(stream)?.document.document(&record)
    }
}

fn page(stream: &StreamRecipe, body: &Value) -> Result<Vec<Value>, AdapterError> {
    let list = shape::at(body, &stream.items).and_then(Value::as_array);
    // An answer of another form than the recipe says must not be taken for an empty list: that would delete everything.
    list.cloned().ok_or_else(|| {
        AdapterError::permanent(format!("no list at `items = \"{}\"` in the answer", stream.items))
    })
}

fn raw(stream: &StreamRecipe, mut item: Value) -> Result<RawItem, AdapterError> {
    // Before anything is left out: the time of the change may be what flickers.
    let changed_at =
        stream.changes.as_ref().and_then(|changes| shape::date(shape::at(&item, &changes.field)?));
    for place in &stream.leave_out {
        shape::take_out(&mut item, place);
    }
    let id = shape::fill(&stream.id, &item)
        .ok_or_else(|| AdapterError::permanent(format!("an item has nothing at `id = \"{}\"`", stream.id)))?;
    Ok(RawItem { id, body: Body::Json(item), changed_at, readers: Readers::AsConfigured })
}

/// The same request with a parameter of the paging set: in the body where there is one, else in the address.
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

fn following(
    stream: &StreamRecipe,
    request: &Request,
    answer: &http::Response,
    body: &Value,
    (count, last): (usize, Option<Value>),
) -> Result<Option<Request>, AdapterError> {
    let with = |param: &str, value: Value| with(request, param, &value);
    let sent = |param: &str| match &request.body {
        Some(body) => shape::text_at(body, param),
        None => request.query.iter().find(|(name, _)| name == param).map(|(_, value)| value.clone()),
    };
    let counted = |param: &str| sent(param).and_then(|value| value.parse::<u64>().ok()).unwrap_or_default();
    Ok(match &stream.paging {
        Paging::None => None,
        Paging::Page { param, size, .. } => {
            (count >= *size).then(|| with(param, (counted(param) + 1).into()))
        }
        Paging::Offset { param, size } => {
            (count >= *size).then(|| with(param, (counted(param) + count as u64).into()))
        }
        Paging::Cursor { next, param } => match shape::text_at(body, next) {
            Some(cursor) if sent(param).as_ref() == Some(&cursor) => {
                return Err(AdapterError::permanent("the source gave the same cursor twice; check `paging`"));
            }
            Some(cursor) if cursor != "false" => Some(with(param, cursor.into())),
            _ => None,
        },
        Paging::Last { param, more, id } => {
            let id = last.and_then(|last| shape::text_at(&last, id));
            let more = shape::at(body, more) == Some(&Value::Bool(true));
            id.filter(|id| more && sent(param).as_ref() != Some(id)).map(|id| with(param, id.into()))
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
