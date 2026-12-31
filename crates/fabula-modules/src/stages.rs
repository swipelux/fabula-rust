//! How far each company got, by the ladder of a pack. It is worked out as it is read, from what the reader may see: so it needs no
//! job, is never late, and a call that is taken back takes the stage it showed with it.

use std::fmt::Write as _;

use fabula_core::registry::{Asking, Span};
use fabula_core::{Error, Manifest, Module, Registry, Result, Setup, View};
use serde_json::{Value, json};

use crate::brief::rows;
use crate::pack::{ClaimSign, LabelSign, Pack, RecordSign, Sign, Stage, TalkSign};

/// Which companies came to a new stage in these days, the furthest first.
fn section(asking: &Asking<'_>, span: &Span) -> Result<Option<Value>> {
    // Whose company it is no source says in one way, so it is only told of all of us.
    if span.of.is_some() {
        return Ok(None);
    }
    let by = rows(
        asking,
        "select title as stage, count(*) as companies from stage_steps where reached_at >= ?1 group by stage, title, rank order by rank desc",
        &[&span.since],
        30,
    )?;
    let furthest = "select s.entity_id, (select e.name from entities e where e.id = s.entity_id) as name, s.title as stage, substr(s.reached_at, 1, 10) as day, s.rests_on
                    from stage_steps s where s.reached_at >= ?1 order by s.rank desc, s.reached_at desc, s.entity_id";
    Ok((!by.is_empty())
        .then_some(json!({ "by_stage": by, "furthest": rows(asking, furthest, &[&span.since], span.most)? })))
}

/// The view that tasks look into to see whether what they wait for came.
pub const SIGNS: &str = "stage_signs";

pub struct Stages;

impl Module for Stages {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "stages",
            about: "How far each company got, by your packs' ladder, each step with what shows it; the views stages and stage_steps",
            needs: &["lookup"],
            default_on: false,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let stages = Pack::load(&setup.config.root, &setup.config.packs)?.stages;
        if stages.is_empty() {
            return Err(Error::config("modules.stages", "no pack in use has a stage; `sales` has some"));
        }
        for sign in stages.iter().flat_map(|stage| &stage.when) {
            if let Sign::Record(record) = sign
                && !setup.config.sources.contains_key(&record.source)
            {
                let what = format!(
                    "a stage asks for the source `{}`, which the config does not have",
                    record.source
                );
                return Err(Error::config("modules.stages", what));
            }
        }
        let steps = steps(&stages)?;
        let names = stages.iter().map(|stage| stage.id.as_str()).collect::<Vec<_>>().join(", ");
        registry.view(View::new(
            "stage_steps",
            &format!(
                "Every stage a company reached, when, and the item or claim that shows it. In order: {names}."
            ),
            &steps,
        ));
        registry.view(View::new(
            SIGNS,
            &format!(
                "Everything that shows a stage of a company, and when: also what came after the first, such as a second signature. \
                 In order: {names}."
            ),
            &signs(&stages)?,
        ));
        registry.view(View::new(
            "stages",
            &format!("How far each company is now: the last stage it reached. In order: {names}. `rank` counts them from 0, `rests_on` shows it."),
            &format!(
                "select entity_id, stage, title, rank, reached_at, rests_on from (
                     select *, row_number() over (partition by entity_id order by (ends and {}) desc, ends, rank desc) as place
                     from (select *, {} as climbed from ({steps})))
                 where place = 1",
                holds(&stages),
                climbed(&stages)?,
            ),
        ));
        registry.section("moves", section);
        registry.facet("stage", |asking, entity| {
            let sql = "select stage, title, rank, reached_at, rests_on from stages where entity_id = ?1";
            Ok(asking.reader.query(sql, &[&entity], 1)?.rows.pop().map(Value::Object))
        });
        Ok(())
    }
}

/// Whether an ending stage still holds: nobody climbed after it, or it holds now whatever came after.
fn holds(stages: &[Stage]) -> String {
    let now: Vec<String> =
        stages.iter().enumerate().filter(|(_, stage)| stage.now).map(|(rank, _)| rank.to_string()).collect();
    format!("(rank in ({}) or reached_at >= coalesce(climbed, ''))", now.join(", "))
}

/// When a company last came to a stage that brings it back from the ending one of the row.
fn climbed(stages: &[Stage]) -> Result<String> {
    let last = |from: usize| {
        format!(
            "max(case when not ends and rank >= {from} then reached_at end) over (partition by entity_id)"
        )
    };
    let mut cases = String::new();
    for (rank, stage) in stages.iter().enumerate() {
        if !stage.ends && (stage.now || stage.back_at.is_some()) {
            let what = format!(
                "the stage `{}` does not end anything, so `now` and `back_at` say nothing of it",
                stage.id
            );
            return Err(Error::config("modules.stages", what));
        }
        let Some(back) = &stage.back_at else { continue };
        let from = stages.iter().position(|one| one.id == *back && !one.ends);
        let from = from.ok_or_else(|| {
            let what = format!(
                "the stage `{}` names `{back}` in `back_at`, which is no stage to climb to",
                stage.id
            );
            Error::config("modules.stages", what)
        })?;
        write!(cases, " when {rank} then {}", last(from))
            .map_err(|error| Error::broken(error.to_string()))?;
    }
    Ok(if cases.is_empty() { last(0) } else { format!("case rank{cases} else {} end", last(0)) })
}

fn signs_of(stage: &Stage) -> Result<String> {
    if stage.when.is_empty() {
        let what = format!("the stage `{}` has nothing in `when`", stage.id);
        return Err(Error::config("modules.stages", what));
    }
    Ok(stage.when.iter().map(sign).collect::<Result<Vec<_>>>()?.join(" union all "))
}

fn signs(stages: &[Stage]) -> Result<String> {
    let one = |stage: &Stage| -> Result<String> {
        let (id, title) = (text(&stage.id)?, text(&stage.title)?);
        Ok(format!(
            "select {id} as stage, {title} as title, entity_id, at, rests_on from ({})",
            signs_of(stage)?
        ))
    };
    Ok(stages.iter().map(one).collect::<Result<Vec<_>>>()?.join(" union all "))
}

/// Each stage once: a ladder is climbed at the first sign, and a company leaves it at the last. By a window and not by groups: SQLite takes
/// a question for one company through the one to the tables, and works out the other for all of them first.
fn steps(stages: &[Stage]) -> Result<String> {
    let mut all = Vec::new();
    for (rank, stage) in stages.iter().enumerate() {
        all.push(format!(
            "select {} as stage, {} as title, {rank} as rank, {} as ends, entity_id, at, rests_on from ({})",
            text(&stage.id)?,
            text(&stage.title)?,
            i32::from(stage.ends),
            signs_of(stage)?,
        ));
    }
    Ok(format!(
        "select stage, title, rank, ends, entity_id, at as reached_at, rests_on from (
             select *, row_number() over (
                 partition by entity_id, rank order by case when ends then '' else at end, case when ends then at end desc, rests_on) as place
             from ({}))
         where place = 1",
        all.join(" union all ")
    ))
}

/// The companies a sign holds for: `entity_id`, `at`, `rests_on`.
fn sign(sign: &Sign) -> Result<String> {
    // What a calendar holds for tomorrow has not happened.
    let by_item =
        "select e.canonical_id as entity_id, coalesce(d.at, i.first_seen_at) as at, i.id as rests_on
                   from main.party p join main.entity e on e.id = p.organisation_id
                   join main.item i on i.id = p.item_id join main.document d on d.item_id = i.id
                   where {shown i} and p.side <> 'us'
                       and coalesce(d.at, i.first_seen_at) <= strftime('%Y-%m-%dT%H:%M:%SZ', 'now')";
    Ok(match sign {
        Sign::Claim(ClaimSign { topic, is }) => {
            let wanted = if is.is_empty() { String::new() } else { format!(" and c.value in ({})", list(is, true)?) };
            format!(
                "select e.canonical_id as entity_id, coalesce(c.at, c.made_at) as at, c.id as rests_on
                 from main.claim c join main.entity e on e.id = c.entity_id
                 where c.state = 'current' and c.topic = {}{wanted} and {{backed c.id}}",
                text(topic)?
            )
        }
        Sign::Record(RecordSign { source, field, is, titled, not_titled }) => {
            let has = |words: &[String]| words.iter().map(|word| in_title(word)).collect::<Result<Vec<_>>>();
            let titled = if titled.is_empty() { String::new() } else { format!(" and ({})", has(titled)?.join(" or ")) };
            let not = has(not_titled)?.iter().map(|one| format!(" and not {one}")).collect::<String>();
            format!(
                "{by_item} and i.source = {} and exists (select 1 from json_each(d.fields, {}) held where held.value in ({})){titled}{not}",
                text(source)?,
                text(&format!("$.\"{}\"", field.replace('"', "")))?,
                list(is, false)?
            )
        }
        // From the labels to the companies: there are few of the one and many of the other, and SQLite would begin with the many.
        Sign::Label(LabelSign { label }) => format!(
            "select e.canonical_id as entity_id,
                    coalesce((select d.at from main.document d where d.item_id = l.item_id), l.at) as at,
                    l.item_id as rests_on
             from main.entity_label l
             cross join main.entity e on e.id = l.entity_id left join main.item i on i.id = l.item_id
             where e.kind = 'organisation' and l.label = {} and {{told l}} and (l.item_id is null or {{shown i}}) and exists (
                 select 1 from main.entity_seen s join main.entity same on same.id = s.entity_id
                 join main.item i on i.id = s.item_id where same.canonical_id = e.canonical_id and {{shown i}})",
            text(label)?
        ),
        Sign::Talk(TalkSign { channels, spoke }) => {
            let channels = channels.iter().map(|one| text(one)).collect::<Result<Vec<_>>>()?.join(", ");
            let spoke = if *spoke {
                " and exists (select 1 from main.segment s where s.item_id = i.id and s.speaker = p.ord and s.role = 'body')"
            } else {
                ""
            };
            format!("{by_item} and d.channel in ({channels}){spoke}")
        }
    })
}

/// What stands between two words of a title, besides a space.
const BETWEEN: &str = "_-.,:;/\\()[]<>&+|\"'";

/// Whether the title of `d` has these words, whole and in this order, however they are written: `Master services agreement` stands in
/// `Lake_Master-Services Agreement (2).pdf`, and `nda` does not in `Mandarin`.
fn in_title(words: &str) -> Result<String> {
    let plain: String =
        words.to_lowercase().chars().map(|c| if BETWEEN.contains(c) { ' ' } else { c }).collect();
    let words = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.is_empty() {
        return Err(Error::config("packs", "`titled` and `not_titled` take words"));
    }
    let title = BETWEEN
        .chars()
        .map(|c| text(&c.to_string()))
        .try_fold("lower(coalesce(d.title, ''))".to_owned(), |title, c| {
            Ok::<_, Error>(format!("replace({title}, {}, ' ')", c?))
        })?;
    // Two spaces beside each other are one: three times over makes one of up to eight.
    let title = (0..3).fold(title, |title, _| format!("replace({title}, '  ', ' ')"));
    Ok(format!("instr(' ' || {title} || ' ', {}) > 0", text(&format!(" {words} "))?))
}

/// A word of a pack as SQL. Braces are the marks of a view, so no word may hold one.
pub fn text(word: &str) -> Result<String> {
    if word.contains(['{', '}']) {
        return Err(Error::config("packs", format!("`{word}` may not hold a brace")));
    }
    Ok(format!("'{}'", word.replace('\'', "''")))
}

/// Values as SQL: as a claim holds them, in JSON, or as a record's field gives them.
fn list(values: &[Value], as_json: bool) -> Result<String> {
    let one = |value: &Value| match value {
        _ if as_json => text(&value.to_string()),
        Value::String(word) => text(word),
        Value::Bool(yes) => Ok(i32::from(*yes).to_string()),
        Value::Number(number) => Ok(number.to_string()),
        _ => Err(Error::config("packs", format!("`is` takes words, numbers and true or false, not {value}"))),
    };
    Ok(values.iter().map(one).collect::<Result<Vec<_>>>()?.join(", "))
}
