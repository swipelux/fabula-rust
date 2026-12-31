//! What to know now: of these days, for all of us or for one of ours. Each module says its part, and a section with nothing to say is left out.

use fabula_core::registry::{Answer, Asking, Ours, Span, Tool};
use fabula_core::rusqlite::ToSql;
use fabula_core::{Error, Manifest, Module, Registry, Result, Setup, identity};
use jiff::SignedDuration;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::lookup::facets;
use crate::meetings::both_come;
use crate::pack::{Pack, Shown};

/// Of a list, for all of us or for one; and for each of us, where all are asked for.
const MOST: usize = 10;
const MOST_EACH: usize = 3;
/// A call that began less long ago is still the next one.
const BEGAN: SignedDuration = SignedDuration::from_mins(30);
const AHEAD: SignedDuration = SignedDuration::from_hours(24);
/// For everyone at once.
const EACH: &str = "each";

pub struct Briefs;

impl Module for Briefs {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "brief",
            about: "What to know now, for all of us or for one of ours, with their next call; the tool brief",
            needs: &["lookup"],
            default_on: true,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        registry.section("talks", talks);
        let pack = Pack::load(&setup.config.root, &setup.config.packs)?;
        for shown in pack.in_brief {
            // Whose a row of it is, the pack cannot say, so it is only told of all of us.
            registry.section(shown.id.clone(), move |asking, span| {
                if span.of.is_some() {
                    Ok(None)
                } else {
                    ours(asking, &shown, &[&span.since, &span.now], span.most)
                }
            });
        }
        for shown in pack.of_company {
            registry.facet(shown.id.clone(), move |asking, entity| {
                let company = "select 1 from entities where id = ?1 and kind = 'organisation'";
                if rows(asking, company, &[&entity], 1)?.is_empty() {
                    return Ok(None);
                }
                ours(asking, &shown, &[&entity], MOST)
            });
        }
        registry.tool(Tool::new(
            "brief",
            "What to know now: who waits, what is due, which calls come, what moved, what was decided. Of all of us, or with `who` of one \
             of ours, with their next call and what to know before it. `each` gives everyone, shortly.",
            json!({ "type": "object", "additionalProperties": false, "properties": {
                "who": { "type": "string", "description": "One of ours, by name; `me`; or `each`" },
                "days": { "type": "integer", "default": 7, "minimum": 1, "maximum": 90 },
                "sections": { "type": "array", "items": { "type": "string" }, "description": "Only these; all are given without it" }
            } }),
            brief,
        ));
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    who: Option<String>,
    #[serde(default = "a_week")]
    days: u32,
    #[serde(default)]
    sections: Vec<String>,
}

const fn a_week() -> u32 {
    7
}

fn brief(asking: &Asking<'_>, ask: Ask) -> Result<Answer> {
    let known = &asking.brain.registry.sections;
    if let Some(unknown) = ask.sections.iter().find(|name| !known.contains_key(name.as_str())) {
        let names = known.keys().cloned().collect::<Vec<_>>().join(", ");
        return Err(Error::refused(format!("no section `{unknown}`; there are {names}")));
    }
    let clock = &asking.brain.store.clock;
    let days = ask.days.clamp(1, 90);
    let span = |of: Option<Ours>, most: usize| Span {
        since: clock.stamp_in(-SignedDuration::from_hours(24 * i64::from(days))),
        now: clock.stamp(),
        days,
        of,
        most,
    };
    let mut answer = Map::from_iter([
        ("since".to_owned(), json!(span(None, 0).since)),
        ("until".to_owned(), json!(span(None, 0).now)),
    ]);
    match ask.who.as_deref().map(str::trim) {
        None | Some("") => answer.extend(sections(asking, &span(None, MOST), &ask.sections)?),
        Some(EACH) => {
            let mut all = Map::new();
            for name in asking.brain.config.people.keys() {
                let of = one_of_ours(asking, name)?;
                all.insert(name.clone(), sections(asking, &span(Some(of), MOST_EACH), &ask.sections)?.into());
            }
            answer.insert("each".into(), all.into());
        }
        Some(name) => {
            let of = one_of_ours(asking, &resolve(asking, name)?)?;
            answer.insert("who".into(), json!({ "name": of.name, "id": of.entity }));
            if ask.sections.is_empty()
                && let Some(next) = next_call(asking, &of)?
            {
                answer.insert("next_call".into(), next);
            }
            answer.extend(sections(asking, &span(Some(of), MOST), &ask.sections)?);
        }
    }
    Ok(Answer::of(answer.into()))
}

/// The answer to a query of a pack. One that is wrong says so in its own place, and does not keep the rest from being told.
fn ours(asking: &Asking<'_>, shown: &Shown, given: &[&dyn ToSql], most: usize) -> Result<Option<Value>> {
    if shown
        .needs
        .as_ref()
        .is_some_and(|need| !asking.brain.registry.views.iter().any(|view| view.name == *need))
    {
        return Ok(None);
    }
    // Each may name fewer than it is given.
    let named =
        (1..=given.len()).rev().find(|at| shown.query.contains(&format!("?{at}"))).unwrap_or_default();
    let sql = shown.query.trim().trim_end_matches(';');
    let mut found = match rows(asking, sql, &given[..named], if shown.one { 1 } else { most }) {
        Ok(found) => found,
        Err(error) => return Ok(Some(json!({ "wrong_in_the_pack": error.to_string() }))),
    };
    // A list that SQL put into a column comes as JSON in a text.
    for value in found.iter_mut().filter_map(Value::as_object_mut).flat_map(Map::values_mut) {
        let list = value
            .as_str()
            .filter(|text| text.starts_with(['[', '{']))
            .and_then(|text| serde_json::from_str(text).ok());
        if let Some(list) = list {
            *value = list;
        }
    }
    if shown.one {
        return Ok(found.pop());
    }
    Ok((!found.is_empty()).then(|| found.into()))
}

fn sections(asking: &Asking<'_>, span: &Span, only: &[String]) -> Result<Map<String, Value>> {
    let mut said = Map::new();
    for (name, say) in &asking.brain.registry.sections {
        if (only.is_empty() || only.iter().any(|one| one == name))
            && let Some(part) = say(asking, span)?
        {
            said.insert((*name).to_owned(), part);
        }
    }
    Ok(said)
}

/// A name as people say it: the config's own, the start of it, or the one they go by in what was collected.
fn resolve(asking: &Asking<'_>, name: &str) -> Result<String> {
    let people = &asking.brain.config.people;
    let low = name.to_lowercase();
    if low == "me" {
        let me = asking
            .who
            .email
            .as_ref()
            .and_then(|email| people.iter().find(|(_, one)| one.email.as_ref() == Some(email)));
        let me = me
            .map(|(name, _)| name.clone())
            .or_else(|| people.contains_key(&asking.who.name).then(|| asking.who.name.clone()));
        return me.ok_or_else(|| Error::refused("you act for nobody of ours; give a name"));
    }
    if let Some(exact) = people.keys().find(|one| one.to_lowercase() == low) {
        return Ok(exact.clone());
    }
    let mut fits = Vec::new();
    for one in people.keys() {
        let known =
            name_of(asking, one_of_ours(asking, one)?.entity.as_deref())?.unwrap_or_default().to_lowercase();
        if one.to_lowercase().starts_with(&low) || known.split(' ').any(|word| word == low) || known == low {
            fits.push(one.clone());
        }
    }
    match fits.as_slice() {
        [one] => Ok(one.clone()),
        [] => {
            let all = people.keys().cloned().collect::<Vec<_>>().join(", ");
            Err(Error::refused(format!(
                "nobody of ours is called `{name}`; there are {all}. `find` looks for others"
            )))
        }
        several => Err(Error::refused(format!("`{name}` may be {}; say which", several.join(" or ")))),
    }
}

fn one_of_ours(asking: &Asking<'_>, name: &str) -> Result<Ours> {
    let Some(person) = asking.brain.config.people.get(name) else {
        return Err(Error::broken(format!("no person `{name}`")));
    };
    let keys = person.email.iter().map(|email| format!("email:{email}")).chain(person.keys.iter().cloned());
    for key in keys {
        let held = asking.brain.store.read(|db| identity::by_written_key(db, &key))?;
        let Some(held) = held else { continue };
        let seen = "select entity_id from entity_ids where id = ?1";
        if let Some(row) = asking.reader.query(seen, &[&held], 1)?.rows.pop() {
            return Ok(Ours {
                name: name.to_owned(),
                entity: row["entity_id"].as_str().map(ToOwned::to_owned),
            });
        }
    }
    Ok(Ours { name: name.to_owned(), entity: None })
}

fn name_of(asking: &Asking<'_>, entity: Option<&str>) -> Result<Option<String>> {
    let Some(entity) = entity else { return Ok(None) };
    let row = asking.reader.query("select name from entities where id = ?1", &[&entity], 1)?.rows.pop();
    Ok(row.and_then(|row| row["name"].as_str().map(ToOwned::to_owned)))
}

/// Rows of a query as a section shows them: a claim's `value` as what it is, and not as JSON in a text.
pub fn rows(asking: &Asking<'_>, sql: &str, given: &[&dyn ToSql], most: usize) -> Result<Vec<Value>> {
    let rows = asking.reader.query(sql, given, most)?.rows.into_iter().map(|mut row| {
        if let Some(value) =
            row.get("value").and_then(Value::as_str).and_then(|value| serde_json::from_str(value).ok())
        {
            row.insert("value".into(), value);
        }
        Value::Object(row)
    });
    Ok(rows.collect())
}

/// The names of the companies from outside in the item of a row, as a column.
pub const WITH: &str = "(select group_concat(name, ', ') from (
    select distinct coalesce((select e.name from entities e where e.id = p.organisation_id), p.name) as name
    from parties p where p.item_id = i.id and p.side = 'them' limit 5))";

/// What was spoken with others: how much by which way, and the calls.
fn talks(asking: &Asking<'_>, span: &Span) -> Result<Option<Value>> {
    let entity = span.of.as_ref().map(|of| of.entity.clone().unwrap_or_default());
    let of = "i.at >= ?1 and i.at <= ?2 and i.kind = 'conversation'
              and exists (select 1 from parties p where p.item_id = i.id and p.side = 'them')
              and (?3 is null or exists (select 1 from parties p where p.item_id = i.id and p.person_id = ?3))";
    let given: [&dyn ToSql; 3] = [&span.since, &span.now, &entity];
    let by = rows(
        asking,
        &format!("select i.channel, count(*) as talks from items i where {of} group by 1 order by 2 desc"),
        &given,
        20,
    )?;
    if by.is_empty() {
        return Ok(None);
    }
    let calls = format!(
        "select i.id, substr(i.at, 1, 10) as day, i.title, {WITH} as with_whom from items i
                         where {of} and i.channel = 'call' order by i.at desc, i.id"
    );
    Ok(Some(json!({ "by_channel": by, "calls": rows(asking, &calls, &given, span.most)? })))
}

/// The next call with someone from outside, and what to know before it. Only within a day: then it is what they ask for.
fn next_call(asking: &Asking<'_>, of: &Ours) -> Result<Option<Value>> {
    if of.entity.is_none() || !asking.brain.registry.views.iter().any(|view| view.name == "meetings") {
        return Ok(None);
    }
    let clock = &asking.brain.store.clock;
    let sql = format!(
        "select i.id, i.title, i.starts_at, i.link, cast(round((julianday(i.starts_at) - julianday(?2)) * 1440) as integer) as in_minutes
         from meetings i where i.starts_at > ?1 and i.starts_at <= ?3 and length(i.starts_at) > 10 and {}
         order by i.starts_at, i.id",
        both_come(4)
    );
    let given: [&dyn ToSql; 4] =
        [&clock.stamp_in(-BEGAN), &clock.stamp(), &clock.stamp_in(AHEAD), &of.entity];
    let Some(mut next) = asking.reader.query(&sql, &given, 1)?.rows.pop() else { return Ok(None) };
    let meeting = next["id"].as_str().unwrap_or_default().to_owned();
    let people = "select distinct coalesce(p.name, (select e.name from entities e where e.id = p.person_id and e.name <> 'no name')) as name,
                         p.person_id, p.organisation_id from parties p where p.item_id = ?1 and p.side = 'them' order by p.ord";
    next.insert("with".into(), rows(asking, people, &[&meeting], 20)?.into());
    let companies = "select distinct organisation_id as id from parties where item_id = ?1 and side = 'them' and organisation_id is not null";
    let mut all = Vec::new();
    for one in rows(asking, companies, &[&meeting], 3)? {
        if let Some(id) = one["id"].as_str() {
            all.push(company(asking, id)?);
        }
    }
    next.insert("companies".into(), all.into());
    Ok(Some(next.into()))
}

/// What to know of a company before a call: what each module says of it, its page's first lines, and what they wrote or said last.
fn company(asking: &Asking<'_>, id: &str) -> Result<Value> {
    let sql = "select id, name, substr(last_at, 1, 10) as last_at from entities where id = ?1";
    let mut told = asking.reader.query(sql, &[&id], 1)?.rows.pop().unwrap_or_default();
    told.extend(facets(asking, id)?);
    if asking.brain.registry.views.iter().any(|view| view.name == "page_lines") {
        let page = "select section, text from page_lines where entity_id = ?1 and audience_id = (
                        select audience_id from page_lines where entity_id = ?1 order by made_at desc limit 1) order by section, ord";
        told.insert("page".into(), rows(asking, page, &[&id], MOST)?.into());
    }
    let last = "select i.id, i.channel, substr(i.at, 1, 10) as day, l.speaker, substr(l.text, 1, 600) as text
                from entity_items s join items i on i.id = s.item_id join lines l on l.item_id = i.id
                where s.entity_id = ?1 and i.at <= ?2 and l.side = 'them' and l.role = 'body' order by i.at desc, i.id, l.ord desc";
    told.insert(
        "their_last_words".into(),
        rows(asking, last, &[&id, &asking.brain.store.clock.stamp()], 1)?.into(),
    );
    Ok(told.into())
}
