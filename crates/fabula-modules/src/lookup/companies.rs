//! The companies one talks with. A CRM may hold many that nobody ever met; these are the others.

use fabula_core::Result;
use fabula_core::registry::{Answer, Asking, Tool};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{domains, labels};

pub fn tool() -> Tool {
    Tool::new(
        "companies",
        "The companies from outside that we talk with, the last talk first: how often, when and about what, and what is ahead. A \
         company counts when one of us wrote to it or met it, on LinkedIn when it answered. To look one up by its name, use `find`.",
        json!({ "type": "object", "additionalProperties": false, "properties": {
            "order": { "type": "string", "enum": ["latest", "most", "name"], "default": "latest" },
            "label": { "type": "string", "description": "Only those with this label: customer, investor, ..." },
            "from": { "type": "integer", "default": 0, "description": "How many to pass over, to go on with a long list" },
            "limit": { "type": "integer", "default": 25, "maximum": 100 }
        } }),
        companies,
    )
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Order {
    #[default]
    Latest,
    Most,
    Name,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    #[serde(default)]
    order: Order,
    label: Option<String>,
    #[serde(default)]
    from: usize,
    #[serde(default = "twenty_five")]
    limit: usize,
}

const fn twenty_five() -> usize {
    25
}

/// Who only got a mail did not talk. Whoever wrote it, spoke, or was asked to a meeting and did not decline did. On LinkedIn one writes to
/// hundreds who never answer: there it takes a word of theirs.
const TALKS: &str = "with ours as (
         select i.id, i.at, i.channel, i.title from items i
         where i.kind in ('conversation', 'event') and exists (
             select 1 from parties u where u.item_id = i.id and u.side = 'us'
                 and coalesce(u.role, '') not in ('to', 'cc', 'bcc', 'declined'))
             and (i.channel <> 'linkedin' or exists (select 1 from lines l where l.item_id = i.id and l.side = 'them'))),
     met as (
         select distinct p.organisation_id as entity_id, o.* from ours o join parties p on p.item_id = o.id
         where p.side = 'them' and p.organisation_id is not null),
     past as (
         select entity_id, count(*) as talks, max(coalesce(at, '')) as last_at, id as last_id, channel, title from met
         where coalesce(at, '') <= ?1 group by entity_id),
     ahead as (select entity_id, min(at) as next_at from met where at > ?1 group by entity_id),
     all_of_them as (select entity_id from past union select entity_id from ahead)
     select a.entity_id as id, {name} as name, coalesce(p.talks, 0) as talks, p.last_at, p.last_id, p.channel as last_channel,
            p.title as last_title, n.next_at, count(*) over () as held
     from all_of_them a left join past p on p.entity_id = a.entity_id left join ahead n on n.entity_id = a.entity_id
     where ?2 is null or exists (select 1 from labels l where l.entity_id = a.entity_id and l.label = ?2)";

fn companies(asking: &Asking<'_>, ask: Ask) -> Result<Answer> {
    let name = "(select e.name from entities e where e.id = a.entity_id)";
    let (name_now, order) = match ask.order {
        Order::Latest => ("null", "coalesce(p.last_at, n.next_at) desc"),
        Order::Most => ("null", "3 desc, p.last_at desc"),
        Order::Name => (name, "lower(2)"),
    };
    let order = order.replace("lower(2)", &format!("lower({name})"));
    let sql = format!(
        "{} order by {order}, a.entity_id limit -1 offset {}",
        TALKS.replace("{name}", name_now),
        ask.from
    );
    let limit = ask.limit.clamp(1, 100);
    let now = asking.brain.store.clock.stamp();
    let found = asking.reader.query(&sql, &[&now, &ask.label], limit)?;
    let held = found.rows.first().and_then(|row| row["held"].as_u64()).unwrap_or_default();
    let mut rows = found.rows.into_iter().map(|row| told(asking, row)).collect::<Result<Vec<Value>>>()?;
    stages(asking, &mut rows)?;
    let shown = ask.from + rows.len();
    let nobody = rows.is_empty() && ask.from == 0;
    let mut answer = Answer::of(json!({ "companies": rows, "of": held }));
    if found.more {
        answer = answer.note(format!("{shown} of {held}; go on with from = {shown}"));
    }
    if nobody {
        answer = answer.note(
            "no company you may know of was written to or met yet; `find` looks among all that are held",
        );
    }
    Ok(answer)
}

/// One company of the list, with what is asked for each on its own.
fn told(asking: &Asking<'_>, mut row: Map<String, Value>) -> Result<Value> {
    let id = row["id"].as_str().unwrap_or_default().to_owned();
    if row["name"].is_null() {
        let sql = "select name from entities where id = ?1";
        let name = asking.reader.query(sql, &[&id], 1)?.rows.pop().map(|mut row| row["name"].take());
        row.insert("name".into(), name.unwrap_or_default());
    }
    row.remove("held");
    row.insert("labels".into(), labels(asking, &id)?);
    row.insert("domains".into(), domains(asking, &id)?);
    Ok(Value::Object(row))
}

/// How far each of these got, when the pack has a ladder. Asked for all at once, as the ladder is worked out for all either way. The
/// first step is left out: that they talked with us is said by their being here.
fn stages(asking: &Asking<'_>, rows: &mut [Value]) -> Result<()> {
    if !asking.brain.registry.views.iter().any(|view| view.name == "stages") {
        return Ok(());
    }
    let ids: Vec<&Value> = rows.iter().map(|row| &row["id"]).collect();
    let sql = "select entity_id, title from stages where rank > 0 and entity_id in (select value from json_each(?1))";
    let found = asking.reader.query(sql, &[&serde_json::to_string(&ids)?], 100)?.rows;
    for stage in found {
        if let Some(row) = rows.iter_mut().find(|row| row["id"] == stage["entity_id"]) {
            row["stage"] = stage["title"].clone();
        }
    }
    Ok(())
}
