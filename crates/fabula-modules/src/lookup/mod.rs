//! The tools every reader starts with: what there is, a name to its entity, an id to its thing, and one SELECT.

mod companies;
mod hint;

use fabula_core::reader::describe;
use fabula_core::registry::{Answer, Asking, Tool};
use fabula_core::rusqlite::ToSql;
use fabula_core::{Error, Manifest, Module, Registry, Result, Setup, View, id};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::pack::Pack;

/// Lines of a conversation or a document in one answer, unless asked otherwise, and at most.
const LINES: usize = 60;
const MOST_LINES: usize = 500;
/// The latest items of a company or a person in one answer.
const LATEST: usize = 20;
/// Rows of any other list in what is opened.
const ROWS: usize = 500;
/// Characters of one answer. A larger one is refused, never cut.
const MOST: usize = 200_000;

pub struct Lookup;

impl Module for Lookup {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "lookup",
            about: "The tools about, find, companies, open and query",
            needs: &[],
            default_on: true,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        for view in Pack::load(&setup.config.root, &setup.config.packs)?.views {
            registry.view(View::over_views(&view.id, &view.about, &view.query, view.needs));
        }
        registry.tool(Tool::new(
            "about",
            "What is known here: the sources and how fresh they are, the views `query` can read, and the topics of claims. Start \
             here when you do not know where to look.",
            json!({ "type": "object", "additionalProperties": false, "properties": {
                "view": { "type": "string", "description": "Only this view, with its columns" }
            } }),
            about,
        ));
        registry.tool(Tool::new(
            "find",
            "Finds a person, a company or an item by name, domain, handle, title or number. Gives ids for `open`. Or, with `items` \
             instead of a name, the companies from outside that took part in those.",
            json!({ "type": "object", "additionalProperties": false, "properties": {
                "name": { "type": "string" },
                "items": { "type": "array", "items": { "type": "string" }, "description": "Ids of items, as `search` gives them" },
                "limit": { "type": "integer", "default": 10, "maximum": 50 }
            } }),
            find,
        ));
        registry.tool(companies::tool());
        registry.tool(Tool::new(
            "open",
            "Opens any id: an item's text with who said what, an entity with its claims and latest items, a claim with the words \
             it rests on.",
            json!({ "type": "object", "additionalProperties": false, "required": ["id"], "properties": {
                "id": { "type": "string" },
                "from": { "type": "integer", "default": 0, "description": "The first line to show of a long text; of a company or a person, how \
                          many of the latest items to pass over" },
                "lines": { "type": "integer", "default": LINES, "maximum": MOST_LINES, "description": "How many lines to show" }
            } }),
            open,
        ));
        registry.tool(Tool::new(
            "query",
            "Runs one SELECT (SQLite) over the views that `about` lists. For counts, lists and joins.",
            json!({ "type": "object", "additionalProperties": false, "required": ["sql"], "properties": {
                "sql": { "type": "string" },
                "limit": { "type": "integer", "default": 50, "maximum": 500 }
            } }),
            query,
        ));
        registry.opener("item", open_item);
        registry.opener("ent", open_entity);
        registry.opener("claim", open_claim);
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct About {
    view: Option<String>,
}

fn about(asking: &Asking<'_>, ask: About) -> Result<Answer> {
    let mut views = describe(asking.reader, &asking.brain.registry.views)?;
    if let Some(name) = ask.view {
        let known = views.keys().cloned().collect::<Vec<_>>().join(", ");
        let (about, columns) = views
            .remove(&name)
            .ok_or_else(|| Error::refused(format!("no view `{name}`; there are {known}")))?;
        return Ok(Answer::of(json!({ "view": name, "about": about, "columns": columns })));
    }
    let sources = asking.reader.query("select * from sources order by source", &[], 100)?.rows;
    let topics = "select kind, topic, count(*) as claims from claims group by 1, 2 order by 3 desc";
    let topics = asking.reader.query(topics, &[], 100)?.rows;
    let views: Map<String, Value> = views
        .into_iter()
        .map(|(name, (about, columns))| (name, json!({ "about": about, "columns": columns.join(", ") })))
        .collect();
    let company = &asking.brain.config.company;
    let answer = json!({
        "company": { "name": company.name, "about": company.about }, "you": asking.who.name,
        "sources": sources, "topics": topics, "views": views,
    });
    Ok(Answer::of(answer))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Find {
    #[serde(default)]
    name: String,
    #[serde(default)]
    items: Vec<String>,
    #[serde(default = "ten")]
    limit: usize,
}

const fn ten() -> usize {
    10
}

/// What is told of each entity that is found.
const FOUND: &str = "e.id, e.kind, e.name, e.items, e.last_at";

fn find(asking: &Asking<'_>, ask: Find) -> Result<Answer> {
    let name = ask.name.trim().to_lowercase();
    let limit = ask.limit.clamp(1, 50);
    if !ask.items.is_empty() && name.is_empty() {
        return took_part(asking, &ask.items, limit);
    }
    if name.is_empty() {
        return Err(Error::refused("give a name"));
    }
    // An address leads to its domain. It is not said whether the address itself is known.
    let name = name.rsplit_once('@').map_or(name.as_str(), |(_, domain)| domain).to_owned();
    let sql = format!(
        "with hits as (
             select entity_id, min(case
                 when lower(value) = ?1 then 0
                 when lower(value) like ?1 || '%' then 1
                 when ' ' || lower(value) like '% ' || ?1 || '%' then 2 else 3 end) as far,
                 min(value) as matched
             from names_seen where instr(lower(value), ?1) > 0 group by entity_id)
         select {FOUND}, hits.matched
         from hits cross join entities e on e.id = hits.entity_id order by hits.far, e.items desc, e.id"
    );
    let entities = asking.reader.query(&sql, &[&name], limit)?;
    let items = asking.reader.query(
        "select id, channel, title, source, at from items
         where instr(lower(title), ?1) > 0 or lower(external_id) = ?1 or lower(external_id) like '%' || ?1
         order by lower(external_id) = ?1 desc, lower(title) = ?1 desc, at desc, id",
        &[&name],
        limit,
    )?;
    let nothing = entities.rows.is_empty() && items.rows.is_empty();
    let mut answer =
        Answer::of(json!({ "entities": with_labels(asking, entities.rows)?, "items": items.rows }));
    if entities.more || items.more {
        answer = answer.note(format!("more than {limit} fit; give a longer name or a higher limit"));
    }
    if nothing {
        answer = answer.note("nothing you may read goes by this name; `search` looks inside texts");
    }
    Ok(answer)
}

/// The companies from outside in these items, those that are in most of them first.
fn took_part(asking: &Asking<'_>, items: &[String], limit: usize) -> Result<Answer> {
    let sql = format!(
        "with hits as (
             select organisation_id as entity_id, count(distinct item_id) as fits from parties
             where item_id in (select value from json_each(?1)) and side = 'them' and organisation_id is not null group by 1)
         select {FOUND} from hits cross join entities e on e.id = hits.entity_id order by hits.fits desc, e.items desc, e.id"
    );
    let found = asking.reader.query(&sql, &[&serde_json::to_string(items)?], limit)?;
    let answer = Answer::of(json!({ "entities": with_labels(asking, found.rows)?, "items": [] }));
    Ok(if found.more { answer.note(format!("more than {limit} fit; give a higher limit")) } else { answer })
}

fn with_labels(asking: &Asking<'_>, mut rows: Vec<Map<String, Value>>) -> Result<Vec<Map<String, Value>>> {
    for row in &mut rows {
        let id = row["id"].as_str().unwrap_or_default().to_owned();
        row.insert("labels".to_owned(), labels(asking, &id)?);
        row.insert("domains".to_owned(), domains(asking, &id)?);
        if row["kind"] == "person" {
            row.insert("organisation".to_owned(), organisation(asking, &id)?);
        }
    }
    Ok(rows)
}

/// Where someone works, by what was last heard of them: it tells two of one name apart.
fn organisation(asking: &Asking<'_>, person: &str) -> Result<Value> {
    let found = asking.reader.query(&others("person_id", "organisation_id"), &[&person], 1)?.rows.pop();
    Ok(found.map(|mut row| row["name"].take()).unwrap_or_default())
}

/// What tells two of one name apart.
fn domains(asking: &Asking<'_>, entity: &str) -> Result<Value> {
    let sql = "select value from entity_names where entity_id = ?1 and kind = 'domain' order by value";
    let found = asking.reader.query(sql, &[&entity], 5)?.rows;
    Ok(found.into_iter().map(|mut row| row["value"].take()).collect())
}

/// Asked for one at a time: SQLite then looks up this one, where it would first work out the labels of all for a list of them.
fn labels(asking: &Asking<'_>, entity: &str) -> Result<Value> {
    let sql = "select label from labels where entity_id = ?1 order by label";
    let found = asking.reader.query(sql, &[&entity], 50)?.rows;
    Ok(found.into_iter().map(|mut row| row["label"].take()).collect())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    id: String,
    #[serde(default)]
    from: usize,
    #[serde(default = "sixty")]
    lines: usize,
}

const fn sixty() -> usize {
    LINES
}

fn open(asking: &Asking<'_>, ask: Open) -> Result<Answer> {
    let id = ask.id.trim();
    let opener = id::kind(id).and_then(|kind| asking.brain.registry.openers.get(kind));
    let found = opener.map(|opener| opener(asking, id)).transpose()?.flatten();
    // The same words for an id that does not exist and for one its reader may not know of.
    let mut found = found.ok_or_else(|| Error::refused(format!("nothing you may read has the id `{id}`")))?;
    let mut answer = Answer::default();
    if let Some(cut) = found.as_object_mut().and_then(|found| found.remove("cut")) {
        for name in cut.as_array().into_iter().flatten().filter_map(Value::as_str) {
            answer = answer.note(format!("only the first of `{name}`; `query` has the rest"));
        }
    }
    let long = match id::kind(id) {
        Some("item") => Some(lines(asking, id, ask.from, ask.lines.clamp(1, MOST_LINES))?),
        Some("ent") => {
            let canonical = found["id"].as_str().unwrap_or(id);
            Some(latest(asking, canonical, ask.from)?)
        }
        _ => None,
    };
    if let Some(Long { name, rows, all }) = long {
        let shown = ask.from + rows.len();
        if shown < all && !rows.is_empty() {
            answer =
                answer.note(format!("{name} {} to {shown} of {all}; go on with from = {shown}", ask.from));
        }
        found[name] = rows.into();
        found[format!("{name}_held")] = all.into();
    }
    let size = found.to_string().len();
    if size > MOST {
        return Err(Error::refused(format!(
            "`{id}` is too long to show at once ({size} characters); ask for fewer `lines`, or use `search` inside it"
        )));
    }
    answer.result = found;
    Ok(answer)
}

/// A list that is shown a part at a time.
struct Long {
    name: &'static str,
    rows: Vec<Value>,
    all: usize,
}

fn lines(asking: &Asking<'_>, id: &str, from: usize, most: usize) -> Result<Long> {
    let sql = format!(
        "select ord as line, speaker, side, role, at, text from lines where item_id = ?1 order by ord limit {most} offset {from}"
    );
    let rows = asking.reader.query(&sql, &[&id], most)?.rows;
    let all = count(asking, "select count(*) as held from lines where item_id = ?1", &[&id])?;
    Ok(Long { name: "lines", rows: rows.into_iter().map(Value::Object).collect(), all })
}

fn latest(asking: &Asking<'_>, id: &str, from: usize) -> Result<Long> {
    let now = asking.brain.store.clock.stamp();
    let sql = format!("select count(*) as held from ({})", items_of(ITEMS_LATEST));
    let all = count(asking, &sql, &[&id, &now])?;
    Ok(Long { name: "latest_items", rows: listed(asking, id, ITEMS_LATEST, LATEST, from)?, all })
}

fn count(asking: &Asking<'_>, sql: &str, given: &[&dyn ToSql]) -> Result<usize> {
    let held = asking.reader.query(sql, given, 1)?.rows;
    Ok(held
        .first()
        .and_then(|row| row["held"].as_u64())
        .and_then(|held| held.try_into().ok())
        .unwrap_or_default())
}

fn open_item(asking: &Asking<'_>, id: &str) -> Result<Option<Value>> {
    let sql = "select id, source, kind, channel, title, url, at, fields, gone_at from items where id = ?1";
    let Some(mut item) = asking.reader.query(sql, &[&id], 1)?.rows.pop() else { return Ok(None) };
    if let Some(fields) = item.get("fields").and_then(Value::as_str) {
        let fields = serde_json::from_str(fields)?;
        item.insert("fields".into(), fields);
    }
    // An invitation names only addresses. Who they are is known from elsewhere.
    let parties = "select coalesce(p.name, (select e.name from entities e where e.id = p.person_id and e.name <> 'no name')) as name,
                          p.role, p.side, p.person_id, p.organisation_id,
                          (select e.name from entities e where e.id = p.organisation_id) as organisation
                   from parties p where p.item_id = ?1 order by p.ord";
    if item["kind"] == "event" && asking.brain.registry.views.iter().any(|view| view.name == "meetings") {
        let call = "select call_id from meetings where id = ?1";
        let call = asking.reader.query(call, &[&id], 1)?.rows.pop().and_then(|mut row| row.remove("call_id"));
        item.insert("call_id".into(), call.unwrap_or_default());
    }
    let mut lists = Lists::default();
    lists.add(asking, "parties", parties, id)?;
    Ok(Some(lists.into(item)))
}

/// Lists of what is opened, and the names of those that are longer than what is shown.
#[derive(Default)]
struct Lists {
    held: Vec<(&'static str, Value)>,
    cut: Vec<&'static str>,
}

impl Lists {
    fn add(&mut self, asking: &Asking<'_>, name: &'static str, sql: &str, id: &str) -> Result<()> {
        let found = asking.reader.query(sql, &[&id], ROWS)?;
        if found.more {
            self.cut.push(name);
        }
        self.held.push((name, found.rows.into_iter().map(Value::Object).collect()));
        Ok(())
    }

    fn into(self, mut thing: Map<String, Value>) -> Value {
        thing.extend(self.held.into_iter().map(|(name, list)| (name.to_owned(), list)));
        if !self.cut.is_empty() {
            thing.insert("cut".into(), json!(self.cut));
        }
        Value::Object(thing)
    }
}

fn open_entity(asking: &Asking<'_>, id: &str) -> Result<Option<Value>> {
    let Some(canonical) = canonical(asking, id)? else { return Ok(None) };
    let sql = "select id, kind, name, items, last_at from entities where id = ?1";
    let Some(mut entity) = asking.reader.query(sql, &[&canonical], 1)?.rows.pop() else { return Ok(None) };
    let id = canonical.as_str();
    let names = "select kind, value from entity_names where entity_id = ?1 order by kind, value";
    let claims =
        "select id, kind, topic, value, side, at from claims where entity_id = ?1 order by at desc, id";
    entity.insert("labels".into(), labels(asking, id)?);
    for (name, which) in [("coming_up", ITEMS_AHEAD), ("records", ITEMS_RECORDS)] {
        entity.insert(name.into(), listed(asking, id, which, LATEST, 0)?.into());
    }
    entity.extend(facets(asking, id)?);
    let mut lists = Lists::default();
    lists.add(asking, "names", names, id)?;
    lists.add(asking, "people", &others("organisation_id", "person_id"), id)?;
    lists.add(asking, "organisations", &others("person_id", "organisation_id"), id)?;
    lists.add(asking, "claims", claims, id)?;
    Ok(Some(lists.into(entity)))
}

/// What each module says of a company or a person.
pub fn facets(asking: &Asking<'_>, id: &str) -> Result<Map<String, Value>> {
    let mut told = Map::new();
    for (name, say) in &asking.brain.registry.facets {
        if let Some(said) = say(asking, id)? {
            told.insert(name.clone(), said);
        }
    }
    Ok(told)
}

/// The people of a company, or the companies of a person: those who were last heard of first, the nameless at the end.
fn others(of: &str, which: &str) -> String {
    format!(
        "select e.id, e.name, count(distinct p.item_id) as items, max(i.at) as last_at
         from entity_items t cross join parties p on p.item_id = t.item_id join items i on i.id = t.item_id
         join entities e on e.id = p.{which}
         where t.entity_id = ?1 and p.{of} = ?1 group by e.id order by e.name = 'no name', 4 desc, e.id"
    )
}

// An entity's items, in three lists: what was said and written, what is ahead, and what systems hold of it.
const ITEMS_LATEST: &str = "i.kind <> 'record' and coalesce(i.at, '') <= ?2";
const ITEMS_AHEAD: &str = "i.kind = 'event' and i.at > ?2";
/// One with no title is of someone nobody named, and says nothing.
const ITEMS_RECORDS: &str = "i.kind = 'record' and i.title is not null and ?2 is not null";

/// The mails of one conversation are one row: its newest, and how many there are.
fn items_of(which: &str) -> String {
    let (newest, order) = if which == ITEMS_AHEAD { ("min", "asc") } else { ("max", "desc") };
    format!(
        "select i.id, i.channel, i.title, {newest}(coalesce(i.at, '')) as at, count(*) as together
         from entity_items t cross join items i on i.id = t.item_id
         where t.entity_id = ?1 and {which} group by coalesce(i.fields ->> 'thread', i.id) order by 4 {order}, i.id"
    )
}

fn listed(asking: &Asking<'_>, id: &str, which: &str, most: usize, from: usize) -> Result<Vec<Value>> {
    let sql = format!("{} limit {most} offset {from}", items_of(which));
    let found = asking.reader.query(&sql, &[&id, &asking.brain.store.clock.stamp()], most)?.rows;
    let tidy = |mut row: Map<String, Value>| {
        if row["at"] == "" {
            row["at"] = Value::Null;
        }
        Value::Object(row)
    };
    Ok(found.into_iter().map(tidy).collect())
}

/// The record that stands for this one, for who may read an item that names it. An id from before a join still opens.
fn canonical(asking: &Asking<'_>, id: &str) -> Result<Option<String>> {
    let found = asking.reader.query("select entity_id from entity_ids where id = ?1", &[&id], 1)?.rows.pop();
    Ok(found.and_then(|row| Some(row["entity_id"].as_str()?.to_owned())))
}

fn open_claim(asking: &Asking<'_>, id: &str) -> Result<Option<Value>> {
    let sql = "select id, kind, topic, entity_id, (select name from entities e where e.id = c.entity_id) as entity, value, side, at,
                      by, right_by, made_at from claims c where id = ?1";
    let Some(claim) = asking.reader.query(sql, &[&id], 1)?.rows.pop() else { return Ok(None) };
    let evidence = "select v.item_id, i.title, i.channel, i.at, i.url, v.quote from evidence v
                    join items i on i.id = v.item_id where v.thing_id = ?1 order by v.ord";
    let mut lists = Lists::default();
    lists.add(asking, "evidence", evidence, id)?;
    Ok(Some(lists.into(claim)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    sql: String,
    #[serde(default = "fifty")]
    limit: usize,
}

const fn fifty() -> usize {
    50
}

fn query(asking: &Asking<'_>, ask: Query) -> Result<Answer> {
    let limit = ask.limit.clamp(1, 500);
    // Their own words: never on the reader that our tools use.
    let reader = asking.reader.fenced(&asking.brain.store, &asking.brain.registry.views)?;
    let found = reader.query(ask.sql.trim().trim_end_matches(';'), &[], limit);
    let found = found.or_else(|error| Err(hint::helped(asking, &ask.sql, error)?))?;
    let rows: Value = found.rows.into_iter().map(Value::Object).collect();
    let size = rows.to_string().len();
    if size > MOST {
        return Err(Error::refused(format!(
            "the answer is too large ({size} characters); name fewer columns or rows"
        )));
    }
    let answer = Answer::of(rows);
    Ok(if found.more { answer.note(format!("only the first {limit} rows; there are more")) } else { answer })
}
