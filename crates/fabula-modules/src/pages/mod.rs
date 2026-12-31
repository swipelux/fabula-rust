//! A page for each company you talk to: what a colleague should know, every line resting on claims that open.
//!
//! A model writes the lines and names the claims behind each. Code checks that they were given to it, that no number is made
//! up, and renders the page. A line may say more than it cites, so a page rests on all its writer was given: when any of
//! it is taken back, the page is gone until it is written again.

mod write;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use fabula_core::evidence::Evidence;
use fabula_core::model::{Model, wait_after};
use fabula_core::registry::{Answer, Asking, Job, Tool};
use fabula_core::rusqlite::{OptionalExtension, Transaction, params};
use fabula_core::{
    Brain, Error, Manifest, Module, Reader, Registry, Result, Setup, Stop, Store, View, audience, evidence,
    id,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::pack::{Pack, Section};
use write::{Line, Material};

/// Raise it when a page is kept in another way: each is then written again.
const VERSION: &str = "4";

const TABLES: &[&str] = &["create table page (
    id text primary key,
    entity_id text not null references entity (id),
    audience_id integer not null references audience (id),
    -- What it was made from. When that is the same, the page is not written again.
    made_with text not null,
    made_at text not null,
    unique (entity_id, audience_id)
) strict;
create table page_line (
    id text primary key,
    page_id text not null references page (id),
    ord integer not null,
    section text not null,
    text text not null,
    -- Set when code refused the line. It is kept, and shown to nobody.
    refused text
) strict;
create index page_line_page on page_line (page_id, ord);"];

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(default = "writer")]
    model: String,
    /// One page for each of these, from what it may read.
    #[serde(default = "everyone")]
    audiences: Vec<String>,
    #[serde(default = "thirty_minutes")]
    every_minutes: u64,
    /// Pages written in one go.
    #[serde(default = "twenty")]
    at_once: usize,
    /// A company with fewer claims has no page yet.
    #[serde(default = "three")]
    least_claims: usize,
}

fn writer() -> String {
    "writer".into()
}
fn everyone() -> Vec<String> {
    vec!["everyone".into()]
}
const fn thirty_minutes() -> u64 {
    30
}
const fn twenty() -> usize {
    20
}
const fn three() -> usize {
    3
}

pub struct Pages;

impl Module for Pages {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "pages",
            about: "A page per company, written by a model from claims, each line with its evidence; the tool page",
            needs: &["reading"],
            default_on: false,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let settings: Settings = setup.settings()?;
        let model = setup.models.named("modules.pages.model", &settings.model)?;
        for name in &settings.audiences {
            if !setup.config.audiences().contains_key(name) {
                return Err(Error::config(
                    "modules.pages.audiences",
                    format!("nobody is in the audience `{name}`"),
                ));
            }
            // A page is made of what its audience reads, and all of that goes to the model.
            if !model.may_read().contains(name) {
                let what = format!(
                    "the model {} may not read `{name}`; add it to models.{}.audiences",
                    model.name, model.name
                );
                return Err(Error::config("modules.pages.audiences", what));
            }
        }
        let sections = Pack::load(&setup.config.root, &setup.config.packs)?.sections;
        if sections.is_empty() {
            return Err(Error::config(
                "modules.pages",
                "no pack in use has a section; add `packs = [\"base\"]` at the top",
            ));
        }
        registry.tables("pages", TABLES);
        registry.view(View::new(
            "page_lines",
            "A line of a company's page. What it rests on is in `page_evidence`. Not a source: open that.",
            "select l.id, e.canonical_id as entity_id, l.section, l.ord, l.text, p.audience_id, p.made_at
             from main.page_line l join main.page p on p.id = l.page_id join main.entity e on e.id = p.entity_id
             where l.refused is null and {mine p.audience_id} and {backed l.id} and {backed p.id}",
        ));
        registry.view(View::new(
            "page_evidence",
            "What a line of a page rests on: the item, and the words that stand in it.",
            "select l.id as line_id, v.ord, v.item_id, v.quote
             from main.page_line l join main.page p on p.id = l.page_id join main.evidence v on v.thing_id = l.id
             join main.item i on i.id = v.item_id
             where l.refused is null and v.holds = 1 and {shown i} and {mine p.audience_id} and {backed l.id} and {backed p.id}",
        ));
        registry.opener("line", |asking, id| {
            let sql = "select id, entity_id, section, text, made_at from page_lines where id = ?1";
            let Some(mut line) = asking.reader.query(sql, &[&id], 1)?.rows.pop() else { return Ok(None) };
            let sql = "select item_id, quote from page_evidence where line_id = ?1 order by ord";
            let evidence = asking.reader.query(sql, &[&id], 100)?.rows;
            line.insert("evidence".into(), evidence.into_iter().map(Value::Object).collect());
            Ok(Some(Value::Object(line)))
        });
        let company = setup.config.company.clone();
        registry.job(Write {
            settings,
            model,
            sections,
            company: format!("{}. {}", company.name, company.about),
        });
        registry.tool(Tool::new(
            "page",
            "What a colleague should know about a company or a person before talking to them: written lines with the ids they rest \
             on, the claims behind them, and what happened lately.",
            json!({ "type": "object", "additionalProperties": false, "required": ["entity"], "properties": {
                "entity": { "type": "string", "description": "Its id, from `find`" }
            } }),
            page,
        ));
        Ok(())
    }
}

struct Write {
    settings: Settings,
    model: Arc<Model>,
    sections: Vec<Section>,
    company: String,
}

impl Job for Write {
    fn name(&self) -> &'static str {
        "pages"
    }

    fn every(&self) -> Duration {
        Duration::from_secs(self.settings.every_minutes * 60)
    }

    fn run(&self, brain: &Brain, stop: &Stop) -> Result<String> {
        let (mut written, mut same, mut failed) = (0, 0, 0);
        for name in &self.settings.audiences {
            let audience = brain.store.read(|db| audience::named(db, name))?;
            let theirs = brain.store.read(|db| audience::open_to_all_of(db, &brain.config, audience))?;
            let reader = Reader::with_audiences(&brain.store, theirs, &brain.registry.views)?;
            for entity in self.candidates(&reader)? {
                if stop.is_set() || written + failed >= self.settings.at_once {
                    break;
                }
                match self.write_one(brain, &reader, audience, &entity) {
                    Ok(Wrote::Page) => written += 1,
                    Ok(Wrote::Same) => same += 1,
                    Ok(Wrote::Later(why)) => return Ok(format!("{written} written; stopped: {why}")),
                    // One page that cannot be written does not keep the others from being so.
                    Err(error) => {
                        tracing::warn!(entity, %error, "a page could not be written");
                        failed += 1;
                    }
                }
            }
        }
        Ok(format!("{written} written, {same} unchanged, {failed} failed"))
    }
}

enum Wrote {
    Page,
    Same,
    Later(String),
}

impl Write {
    /// Companies and people with enough claims, those that were last heard of first.
    fn candidates(&self, reader: &Reader) -> Result<Vec<String>> {
        let sql = "select entity_id from claims where entity_id is not null and by <> 'pages'
                   group by entity_id having count(*) >= ?1 order by max(coalesce(at, made_at)) desc";
        let found = reader.query(sql, &[&self.settings.least_claims], 500)?;
        Ok(found.rows.iter().filter_map(|row| Some(row["entity_id"].as_str()?.to_owned())).collect())
    }

    fn write_one(&self, brain: &Brain, reader: &Reader, audience: i64, entity: &str) -> Result<Wrote> {
        let matters = brain.registry.views.iter().any(|view| view.name == "matters");
        let Some(material) = Material::gather(&brain.store, reader, entity, matters)? else {
            return Ok(Wrote::Same);
        };
        let sections = serde_json::to_string(&self.sections)?;
        let made_with = id::hash_parts(&[
            VERSION,
            write::SYSTEM,
            &sections,
            &self.company,
            &self.model.identity(),
            &material.fingerprint(),
        ]);
        let page = id::make("page", &[entity, &audience.to_string()]);
        let sql = "select made_with from page where id = ?1";
        let held: Option<String> =
            brain.store.read(|db| Ok(db.query_row(sql, [&page], |row| row.get(0)).optional()?))?;
        if held.as_ref() == Some(&made_with) && stands(&brain.store, reader, &page)? {
            return Ok(Wrote::Same);
        }
        let ask = write::ask(&self.company, &self.sections, &material);
        let reply = match self.model.ask(&ask, "pages", None) {
            Ok(reply) => reply,
            Err(error) if wait_after(&error).is_some() => return Ok(Wrote::Later(error.to_string())),
            Err(error) => return Err(Error::broken(error.to_string())),
        };
        let lines = write::lines(&reply, &self.sections, &material)?;
        let given = material.claims();
        // Something it was given may have been hidden or taken out of its text while the model wrote.
        let still = |_: &Transaction<'_>| material.is_open_to(reader);
        let kept = Kept {
            page: &page,
            entity,
            audience,
            made_with: &made_with,
            lines: &lines,
            given: &given,
            named_by: material.named_by(),
        };
        // Nobody else writes while we do, so what the reader sees now is how it is.
        brain.store.write(|tx| {
            if !still(tx)? {
                return Ok(Wrote::Same);
            }
            kept.save(tx, &brain.store.clock.stamp())?;
            Ok(Wrote::Page)
        })
    }
}

struct Kept<'a> {
    page: &'a str,
    entity: &'a str,
    audience: i64,
    made_with: &'a str,
    lines: &'a [Line],
    /// Every claim the writer saw. A line may say more than it cites, so the page rests on all of them: when one goes, the page
    /// is not shown until it is written again.
    given: &'a [String],
    /// An item that gives the name the writer was told.
    named_by: Option<Evidence>,
}

/// Whether everything a page rests on is still open to its audience.
fn stands(store: &Store, reader: &Reader, page: &str) -> Result<bool> {
    let sql = "select exists (select 1 from evidence where thing_id = ?1) and not exists (
                   select 1 from evidence v join item i on i.id = v.item_id
                   where v.thing_id = ?1 and (v.holds = 0 or i.shown = 0
                       or i.audience_id not in (select value from json_each(?2))))";
    let audiences = serde_json::to_string(reader.audiences())?;
    store.read(|db| Ok(db.query_row(sql, [page, &audiences], |row| row.get(0))?))
}

impl Kept<'_> {
    fn save(&self, tx: &Transaction<'_>, now: &str) -> Result<()> {
        let old = "select id from page_line where page_id = ?1";
        tx.execute(&format!("delete from evidence where thing_id in ({old})"), [self.page])?;
        tx.execute("delete from evidence where thing_id = ?1", [self.page])?;
        tx.execute("delete from page_line where page_id = ?1", [self.page])?;
        tx.execute(
            "insert into page (id, entity_id, audience_id, made_with, made_at) values (?1, ?2, ?3, ?4, ?5)
             on conflict (id) do update set made_with = excluded.made_with, made_at = excluded.made_at",
            params![self.page, self.entity, self.audience, self.made_with, now],
        )?;
        let mut behind = evidence::of(tx, self.given)?;
        behind.extend(self.named_by.clone());
        evidence::rest_model_words_on(tx, self.page, &behind)?;
        for (ord, line) in self.lines.iter().enumerate() {
            let id = id::make("line", &[self.page, &ord.to_string(), &line.text]);
            tx.execute(
                "insert into page_line (id, page_id, ord, section, text, refused) values (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, self.page, ord, line.section, line.text, line.refused],
            )?;
            if line.refused.is_none() {
                evidence::rest_model_words_on(tx, &id, &evidence::of(tx, &line.cites)?)?;
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    entity: String,
}

fn page(asking: &Asking<'_>, ask: Ask) -> Result<Answer> {
    let opened = asking.brain.call(asking.who, "open", json!({ "id": ask.entity }))?.result;
    let entity = opened["id"].as_str().unwrap_or_default().to_owned();
    let lines = asking.reader.query(
        "select l.id, l.section, l.text, l.audience_id, l.made_at,
                (select json_group_array(distinct v.item_id) from page_evidence v where v.line_id = l.id) as items
         from page_lines l where l.entity_id = ?1 order by l.audience_id, l.ord",
        &[&entity],
        500,
    )?;
    // Every answer, but for what a person has set right.
    let claims = asking.reader.query(
        "select id, topic, value, kind, side, at from claims c where entity_id = ?1 and topic not like '%.end' and not (kind = 'said' and exists (
             select 1 from claims d where d.entity_id = c.entity_id and d.topic = c.topic and d.kind = 'decided'))
         order by topic, at desc",
        &[&entity],
        200,
    )?;
    let (sections, made_at) = fullest(lines.rows);
    // All that is said of it elsewhere stands here too, but for the claims, which are chosen above.
    let mut answer = Answer::of(opened);
    let mut newer = 0;
    match &made_at {
        None => answer = answer.note("no page is written yet; below is what is held"),
        Some(made_at) => {
            let sql = "select count(*) as newer from entity_items t join items i on i.id = t.item_id
                       where t.entity_id = ?1 and i.first_seen_at > ?2 and i.kind <> 'record'";
            let found = asking.reader.query(sql, &[&entity, made_at], 1)?.rows;
            newer = found.first().and_then(|row| row["newer"].as_i64()).unwrap_or_default();
            if newer > 0 {
                answer =
                    answer.note(format!("{newer} items came in after it was written; see `latest_items`"));
            }
        }
    }
    answer.result["written_at"] = json!(made_at);
    answer.result["newer"] = json!(newer);
    answer.result["sections"] = json!(sections);
    answer.result["claims"] = claims.rows.into_iter().map(Value::Object).collect();
    Ok(answer)
}

/// Of the pages a reader may see, the one with the most lines, by its sections.
fn fullest(rows: Vec<Map<String, Value>>) -> (Vec<Value>, Option<String>) {
    let mut pages: BTreeMap<i64, Vec<Map<String, Value>>> = BTreeMap::new();
    for row in rows {
        pages.entry(row["audience_id"].as_i64().unwrap_or_default()).or_default().push(row);
    }
    let Some(lines) = pages.into_values().max_by_key(Vec::len) else { return (Vec::new(), None) };
    let made_at = lines[0]["made_at"].as_str().map(ToOwned::to_owned);
    let mut sections: Vec<(Value, Vec<Value>)> = Vec::new();
    for line in lines {
        let items: Value =
            line["items"].as_str().and_then(|items| serde_json::from_str(items).ok()).unwrap_or_default();
        let one = json!({ "id": line["id"], "text": line["text"], "rests_on": items });
        match sections.last_mut() {
            Some((title, held)) if *title == line["section"] => held.push(one),
            _ => sections.push((line["section"].clone(), vec![one])),
        }
    }
    let sections =
        sections.into_iter().map(|(title, lines)| json!({ "title": title, "lines": lines })).collect();
    (sections, made_at)
}
