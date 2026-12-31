//! Where two places say different things of one company, as a question to a person. Nothing is decided here: `correct` settles it,
//! and until then both stand.

use fabula_core::registry::{Answer, Asking, Tool};
use fabula_core::{Error, Manifest, Module, Registry, Result, Setup, View};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::pack::{Pack, Same};
use crate::stages::text;

pub struct Conflicts;

impl Module for Conflicts {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "conflicts",
            about: "Where two sources disagree of one company, or a later text of what a person decided; the tool conflicts",
            needs: &["lookup"],
            default_on: false,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let pack = Pack::load(&setup.config.root, &setup.config.packs)?;
        // A topic with several answers cannot disagree with itself.
        let single = pack
            .questions
            .iter()
            .filter(|question| !question.many && question.parts.is_empty())
            .map(|question| question.id.as_str());
        let single = single.map(text).collect::<Result<Vec<_>>>()?;
        let mut all: Vec<String> =
            pack.same.iter().map(|same| places(same, setup)).collect::<Result<Vec<_>>>()?;
        all.push(against_a_person(&single));
        registry.view(View::new(
            "conflicts",
            "Two places that say different things of one company. `ask` is the question for a person; `correct` with this `topic` \
             settles it. Each side has its value, where and when it was said, and the item or claim it rests on.",
            &all.join(" union all "),
        ));
        registry.section("conflicts", |asking, span| {
            if span.of.is_some() {
                return Ok(None);
            }
            let asks = crate::brief::rows(asking, "select ask from conflicts", &[], span.most)?;
            Ok((!asks.is_empty()).then(|| asks.into()))
        });
        registry.facet("conflicts", |asking, entity| {
            let sql =
                "select topic, ask, value_a, source_a, value_b, source_b from conflicts where entity_id = ?1";
            let found = asking.reader.query(sql, &[&entity], 20)?.rows;
            Ok((!found.is_empty()).then(|| found.into_iter().map(Value::Object).collect()))
        });
        registry.tool(Tool::new(
            "conflicts",
            "Where two sources disagree of one company, newest first. Ask someone who knows, then settle it with `correct`: the \
             same `entity` and `topic`, and the value that is right.",
            json!({ "type": "object", "additionalProperties": false, "properties": {
                "entity": { "type": "string", "description": "Only this company" },
                "limit": { "type": "integer", "default": 20, "maximum": 200 }
            } }),
            list,
        ));
        Ok(())
    }
}

/// Records of several sources, and claims, that should hold one value.
fn places(same: &Same, setup: &Setup<'_>) -> Result<String> {
    let mut rows = Vec::new();
    for place in &same.places {
        let wrong = |what: &str| Error::config("packs", format!("`{place}` in `same` {what}"));
        let (source, field) = place.split_once('.').ok_or_else(|| wrong("is not `source.field`"))?;
        if !setup.config.sources.contains_key(source) {
            return Err(wrong("names a source the config does not have"));
        }
        let field = text(&format!("$.\"{}\"", field.replace('"', "")))?;
        rows.push(format!(
            "select e.canonical_id as entity_id, d.fields ->> {field} as value, {} as source,
                    coalesce(d.at, i.first_seen_at) as at, i.id as rests_on
             from main.party p join main.entity e on e.id = p.organisation_id
             join main.item i on i.id = p.item_id join main.document d on d.item_id = i.id
             where i.source = {} and {{shown i}} and d.fields ->> {field} is not null",
            text(place)?,
            text(source)?,
        ));
    }
    let topic = text(&same.id)?;
    rows.push(format!(
        "select e.canonical_id, c.value ->> '$', 'said', coalesce(c.at, c.made_at), c.id
         from main.claim c join main.entity e on e.id = c.entity_id
         where c.state = 'current' and c.kind = 'said' and c.topic = {topic} and {{backed c.id}}"
    ));
    // The last word of each place, two at a time, unless a person has spoken since.
    let last = format!(
        "select *, lower(trim(value)) as plain from (
             select *, row_number() over (partition by entity_id, source order by at desc, rests_on) as place from ({}))
         where place = 1",
        rows.join(" union all ")
    );
    Ok(format!(
        "select a.entity_id, {topic} as topic, {} as ask, a.value as value_a, a.source as source_a, a.at as at_a,
                a.rests_on as rests_on_a, b.value as value_b, b.source as source_b, b.at as at_b, b.rests_on as rests_on_b
         from ({last}) a join ({last}) b on b.entity_id = a.entity_id and b.source > a.source and b.plain <> a.plain
         where not exists (
             select 1 from main.claim c join main.entity e on e.id = c.entity_id
             where e.canonical_id = a.entity_id and c.topic = {topic} and c.kind = 'decided' and c.state = 'current'
                 and c.made_at >= max(a.at, b.at) and {{backed c.id}})",
        text(&same.ask)?
    ))
}

/// What a person decided, and a text from after it that says otherwise. A person's word stands; it may be out of date.
fn against_a_person(single: &[String]) -> String {
    let newest = |kind: &str| {
        format!(
            "select * from (
                 select e.canonical_id as entity_id, c.topic, c.value ->> '$' as value, c.by, coalesce(c.at, c.made_at) as at, c.id,
                        row_number() over (partition by e.canonical_id, c.topic order by coalesce(c.at, c.made_at) desc, c.id) as place
                 from main.claim c join main.entity e on e.id = c.entity_id
                 where c.state = 'current' and c.kind = '{kind}' and c.topic in ({}) and {{backed c.id}})
             where place = 1",
            single.join(", ")
        )
    };
    format!(
        "select a.entity_id, a.topic, 'A later text says otherwise. Is it still so?' as ask, a.value as value_a,
                a.by as source_a, a.at as at_a, a.id as rests_on_a, b.value as value_b, 'said' as source_b, b.at as at_b,
                b.id as rests_on_b
         from ({}) a join ({}) b on b.entity_id = a.entity_id and b.topic = a.topic and b.at > a.at
             and lower(trim(b.value)) <> lower(trim(a.value))",
        newest("decided"),
        newest("said")
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    entity: Option<String>,
    #[serde(default = "twenty")]
    limit: usize,
}

const fn twenty() -> usize {
    20
}

fn list(asking: &Asking<'_>, ask: Ask) -> Result<Answer> {
    let limit = ask.limit.clamp(1, 200);
    let found = asking.reader.query(
        "select c.*, e.name from conflicts c join entities e on e.id = c.entity_id where ?1 is null or c.entity_id = ?1
         order by max(c.at_a, c.at_b) desc, c.entity_id, c.topic",
        &[&ask.entity],
        limit,
    )?;
    let side = |row: &serde_json::Map<String, Value>, side: char| {
        json!({ "value": row[&format!("value_{side}")], "source": row[&format!("source_{side}")],
                "at": row[&format!("at_{side}")], "rests_on": row[&format!("rests_on_{side}")] })
    };
    let rows = found.rows.iter().map(|row| {
        json!({ "entity": row["entity_id"], "name": row["name"], "topic": row["topic"], "ask": row["ask"],
                "says": [side(row, 'a'), side(row, 'b')] })
    });
    let answer = Answer::of(rows.collect());
    Ok(if found.more { answer.note(format!("only the newest {limit}")) } else { answer })
}
