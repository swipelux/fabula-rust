//! Labels say what an entity is to the company. They come from a list in the config, or from a record that says so, and the
//! visibility rules can ask for them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use fabula_core::rusqlite::{Connection, Transaction};
use fabula_core::status::Trouble;
use fabula_core::{
    Clock, Config, Done, Error, ItemRef, Manifest, Module, Registry, Result, Setup, Step, Store, id, identity,
};
use serde::Deserialize;
use serde_json::Value;

const BY: &str = "config";

/// ```toml
/// [modules.labels]
/// list = { investor = ["domain:fund.example", "email:vic@home.example"] }
///
/// [[modules.labels.rules]]
/// label = "customer"
/// source = "crm"
/// field = "stage"
/// is = ["won", "live"]
/// ```
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(default)]
    list: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    rules: Vec<Rule>,
}

/// The organisations in a record get the label while the record's field has one of these values.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    label: String,
    source: String,
    field: String,
    is: Vec<Value>,
}

impl Rule {
    fn fits(&self, value: &Value) -> bool {
        // A field that takes several: customer and partner at once.
        if let Value::Array(several) = value {
            return several.iter().any(|one| self.fits(one));
        }
        let same = |one: &Value| match (one.as_str(), value.as_str()) {
            // A CRM shows `Investor` and stores `investor`.
            (Some(one), Some(value)) => one.trim().to_lowercase() == value.trim().to_lowercase(),
            _ => one == value,
        };
        self.is.iter().any(same)
    }

    /// Whether the label, which decides who may read, cannot do so: no record has the field, or some have it and give no company, or only
    /// its name, by which no mail finds it.
    fn reaches_nobody(&self, db: &Connection) -> Result<Option<Trouble>> {
        let sql = "select d.fields, exists (select 1 from entity_seen s join entity e on e.id = s.entity_id
                       where s.item_id = i.id and e.kind = 'organisation'
                           and not exists (select 1 from entity_key k where k.entity_id = e.id and k.kind = 'name'))
             from item i join document d on d.item_id = i.id where i.source = ?1 and i.gone_at is null";
        let mut statement = db.prepare(sql)?;
        let mut rows = statement.query([&self.source])?;
        let (mut records, mut with_field, mut unplaced) = (0, 0, 0);
        while let Some(row) = rows.next()? {
            records += 1;
            let fields: Value = serde_json::from_str(&row.get::<_, String>(0)?)?;
            if let Some(value) = fields.get(&self.field) {
                with_field += 1;
                let names_one: bool = row.get(1)?;
                unplaced += i64::from(self.fits(value) && !names_one);
            }
        }
        let Self { label, source, field, .. } = self;
        let what = match (records, with_field, unplaced) {
            (0, ..) => return Ok(None),
            (_, 0, _) => format!(
                "no record of {source} has the field `{field}`, by which the label `{label}` is given: it is on nobody"
            ),
            (_, _, 0) => return Ok(None),
            _ => format!(
                "{unplaced} records of {source} give the label `{label}` and name no company by a domain or an id: what these say shows as if they had none"
            ),
        };
        Ok(Some(Trouble {
            about: format!("label {label} {source}"),
            what,
            detail: None,
            fix: format!("look at the records, and at modules.labels.rules for `{label}`"),
        }))
    }
}

pub struct Labels;

impl Module for Labels {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "labels",
            about: "Labels on people and companies, from a list or from a record's field",
            needs: &[],
            default_on: true,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let settings: Settings = setup.settings()?;
        for (label, keys) in &settings.list {
            if let Some(wrong) = keys.iter().find(|key| !key.contains(':')) {
                let what = format!("`{wrong}` is no key; write domain:{wrong} or email:{wrong}");
                return Err(Error::config(format!("modules.labels.list.{label}"), what));
            }
            let shared = |key: &&String| {
                key.strip_prefix("domain:")
                    .is_some_and(|domain| identity::site_domain(setup.config, domain).is_none())
            };
            if let Some(wrong) = keys.iter().find(shared) {
                let what = format!("`{wrong}` is no domain of one company");
                return Err(Error::config(format!("modules.labels.list.{label}"), what));
            }
        }
        let given = |label: &String| {
            settings.list.contains_key(label) || settings.rules.iter().any(|rule| rule.label == *label)
        };
        let mut asked = setup.config.visibility.rules.iter().filter_map(|rule| rule.when.label.as_ref());
        if let Some(label) = asked.find(|label| !given(label)) {
            let what = format!("nothing gives the label `{label}`; add it to modules.labels");
            return Err(Error::config("visibility.rules", what));
        }
        if let Some(rule) =
            settings.rules.iter().find(|rule| !setup.config.sources.contains_key(&rule.source))
        {
            return Err(Error::config("modules.labels.rules", format!("no source `{}`", rule.source)));
        }
        let asked: BTreeSet<&String> =
            setup.config.visibility.rules.iter().filter_map(|rule| rule.when.label.as_ref()).collect();
        let watched: Vec<Rule> =
            settings.rules.iter().filter(|rule| asked.contains(&rule.label)).cloned().collect();
        registry.lookout(move |db| {
            let found = watched.iter().map(|rule| rule.reaches_nobody(db)).collect::<Result<Vec<_>>>()?;
            Ok(found.into_iter().flatten().collect())
        });
        registry.step(Label { settings, config: Arc::new(setup.config.clone()) });
        Ok(())
    }
}

struct Label {
    settings: Settings,
    config: Arc<Config>,
}

/// What an entity should be labelled, and who says so.
type Wanted = BTreeSet<(String, String)>;

impl Label {
    fn told_by_record(&self, db: &Connection, item: &ItemRef) -> Result<Wanted> {
        let sql = "select fields from document where item_id = ?1";
        let fields: String = db.query_row(sql, [&item.id], |row| row.get(0))?;
        let fields: Value = serde_json::from_str(&fields)?;
        let fits = |rule: &&Rule| {
            rule.source == item.source && fields.get(&rule.field).is_some_and(|value| rule.fits(value))
        };
        let labels: BTreeSet<&str> =
            self.settings.rules.iter().filter(fits).map(|rule| rule.label.as_str()).collect();
        let mut wanted = Wanted::new();
        // On each record of theirs, not only on the one that stands for all: it stays with each when they are told apart.
        for entity in identity::organisations_in(db, &item.id)? {
            wanted.extend(labels.iter().map(|label| (entity.clone(), (*label).to_owned())));
        }
        Ok(wanted)
    }

    /// The entities of the item that the config lists by one of their keys.
    fn told_by_list(&self, db: &Connection, item: &ItemRef) -> Result<(BTreeSet<String>, Wanted)> {
        let mut statement =
            db.prepare_cached("select distinct entity_id from entity_seen where item_id = ?1")?;
        let here = statement.query_map([&item.id], |row| row.get(0))?;
        let here: BTreeSet<String> = here.collect::<fabula_core::rusqlite::Result<_>>()?;
        let mut wanted = Wanted::new();
        for (label, keys) in &self.settings.list {
            for key in keys {
                let found = identity::by_written_key(db, key)?;
                wanted.extend(
                    found.filter(|entity| here.contains(entity)).map(|entity| (entity, label.clone())),
                );
            }
        }
        Ok((here, wanted))
    }
}

impl Step for Label {
    fn name(&self) -> &'static str {
        "label"
    }

    fn made_with(&self, _: &str) -> String {
        id::hash_parts(&["2", &format!("{:?}", self.settings)])
    }

    /// Labels decide who reads an item, not the other way round.
    fn minds_audience(&self) -> bool {
        false
    }

    fn decides_audience(&self) -> bool {
        true
    }

    /// Of the labels that a visibility rule asks for.
    fn labels_from(&self) -> Vec<String> {
        let asked = |label: &String| {
            self.config.visibility.rules.iter().any(|rule| rule.when.label.as_ref() == Some(label))
        };
        let sources: BTreeSet<&String> =
            self.settings.rules.iter().filter(|rule| asked(&rule.label)).map(|rule| &rule.source).collect();
        sources.into_iter().cloned().collect()
    }

    fn run(&self, store: &Store, item: &ItemRef) -> Result<Done> {
        let (said, (here, listed)) =
            store.read(|db| Ok((self.told_by_record(db, item)?, self.told_by_list(db, item)?)))?;
        let (config, clock, item) = (self.config.clone(), store.clock.clone(), item.id.clone());
        Ok(Done::write(move |tx| {
            let work = Work { tx, config: &config, clock: &clock };
            // One that is not sure is said once more, and then is.
            let sure = work.held("item_id = ?1 and sure = 1", &item)?;
            let doubtful = work.held("item_id = ?1 and sure = 0", &item)?;
            work.settle(&sure, &said, (&item, Some(&item)))?;
            work.settle(&doubtful, &doubtful.intersection(&said).cloned().collect(), (&item, Some(&item)))?;
            for entity in here {
                let held = work.held("entity_id = ?1 and by = 'config'", &entity)?;
                let wanted = listed.iter().filter(|(one, _)| *one == entity).cloned().collect();
                work.settle(&held, &wanted, (BY, None))?;
            }
            Ok(())
        }))
    }
}

struct Work<'a> {
    tx: &'a Transaction<'a>,
    config: &'a Config,
    clock: &'a Clock,
}

impl Work<'_> {
    fn held(&self, which: &str, value: &str) -> Result<Wanted> {
        let mut statement =
            self.tx.prepare(&format!("select entity_id, label from entity_label where {which}"))?;
        let rows = statement.query_map([value], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<fabula_core::rusqlite::Result<_>>()?)
    }

    fn settle(&self, held: &Wanted, wanted: &Wanted, by: (&str, Option<&str>)) -> Result<()> {
        for (entity, label) in wanted.difference(held) {
            identity::label(self.tx, self.config, self.clock, entity, label, by)?;
        }
        for (entity, label) in held.difference(wanted) {
            identity::unlabel(self.tx, self.config, self.clock, entity, label, by.0)?;
        }
        Ok(())
    }
}
