//! Which records are one company or one person: why Fabula holds them to be one, which may be, and a person's word on it, which can be taken back.

use fabula_core::registry::{Answer, Asking, Tool};
use fabula_core::{Error, Manifest, Module, Registry, Result, Setup, View, identity};
use serde::Deserialize;
use serde_json::{Value, json};

/// ```toml
/// [modules.joins]
/// who = "owners"
/// ```
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// The audience whose people see the joins and may change them. What a company is labelled says who may read what it wrote, so joining two can
    /// open what the one wrote to those who may read the other.
    who: String,
}

pub struct Joins;

impl Module for Joins {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "joins",
            about: "Which records are held to be one company or person, and why; the tool same, by which a person says so or takes it back",
            needs: &["lookup"],
            default_on: false,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let Settings { who } = setup.settings()?;
        if !setup.config.audiences().contains_key(&who) {
            return Err(Error::config("modules.joins.who", format!("nobody is in the audience `{who}`")));
        }
        registry.view(View::new("links", ABOUT, &links(&who)));
        registry.facet("links", facet);
        registry.tool(
            Tool::new(
                "same",
                "Says that two records are one company or one person, or that they are two. It stands over what Fabula works out, until a person says \
                 otherwise. Only a person can say it.",
                json!({ "type": "object", "additionalProperties": false, "required": ["a", "b", "same"], "properties": {
                    "a": { "type": "string", "description": "`record` of the view `links`, or the id of a company or a person" },
                    "b": { "type": "string" },
                    "same": { "type": ["boolean", "null"], "description": "null takes the word back: then it is as it was before" }
                } }),
                move |asking, ask| same(asking, &who, &ask),
            )
            .that_writes(),
        );
        Ok(())
    }
}

const ABOUT: &str = "Two records and how they are held: `joined` is one, `proposed` may be one, `apart` is two by somebody's word. `because` says by what, `by` who \
                     said so or `fabula`. Each pair stands here twice, once from each side. To change it take `same` with `record` and `other_record`.";

/// Both records have to show: that there is another one is told by nothing else.
fn links(who: &str) -> String {
    let named = |record: &str| {
        format!(
            "(select group_concat(word, ', ') from (
                 select distinct case when s.name <> '' then s.name else s.key_value end as word, s.name = '' as is_key from main.entity_seen s
                 join main.item i on i.id = s.item_id where s.entity_id = {record} and {{shown i}} and s.name || s.key_value <> '' order by 2, 1 limit 4))"
        )
    };
    format!(
        "select * from (
             select e.canonical_id as entity_id, e.id as record, {} as name, k.state, k.because, k.by, k.at,
                    f.canonical_id as other_entity_id, f.id as other_record, {} as other_name
             from main.entity e join (
                 select a as one, b as other, state, rule as because, by, at from main.entity_link
                 union all select b, a, state, rule, by, at from main.entity_link) k on k.one = e.id
             join main.entity f on f.id = k.other
             where {{mine (select id from main.audience where name = '{}')}})
         where name is not null and other_name is not null",
        named("e.id"),
        named("f.id"),
        who.replace('\'', "''")
    )
}

/// With a company or a person: what may be the same, and what was taken for one by more than a record that holds the keys of both.
fn facet(asking: &Asking<'_>, id: &str) -> Result<Option<Value>> {
    let sql = "select record, name, state, because, by, other_record, other_name, other_entity_id from links where entity_id = ?1
         and (state = 'proposed' or by <> 'fabula' or because <> 'one item gives both keys')
         -- A pair that is one stands there from both its sides.
         and (other_entity_id <> ?1 or record < other_record)
         order by state = 'proposed' desc, other_name";
    let found = asking.reader.query(sql, &[&id], MOST)?.rows;
    Ok((!found.is_empty()).then(|| found.into_iter().map(Value::Object).collect()))
}

/// Of a company with more, the rest is asked of the view.
const MOST: usize = 30;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Same {
    a: String,
    b: String,
    same: Option<bool>,
}

fn same(asking: &Asking<'_>, allowed: &str, ask: &Same) -> Result<Answer> {
    let (brain, who) = (asking.brain, asking.who);
    if !brain.config.people.contains_key(&who.name) || !who.is_in(&brain.config, allowed) {
        return Err(Error::refused(format!("only a person of the audience `{allowed}` says which are one")));
    }
    for id in [&ask.a, &ask.b] {
        let sees = "select 1 from entity_ids where id = ?1";
        if asking.reader.query(sees, &[id], 1)?.rows.is_empty() {
            return Err(Error::refused(format!("nothing you may read has the id `{id}`")));
        }
    }
    brain.store.write(|tx| {
        identity::say(tx, &brain.config, &brain.store.clock, (&ask.a, &ask.b), ask.same, &who.name)
    })?;
    Ok(Answer::of(json!({ "a": ask.a, "b": ask.b, "same": ask.same })))
}
