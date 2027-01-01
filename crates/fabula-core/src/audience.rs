//! Who may read an item. Code decides, from the config's rules and the source's own list, and writes why.

use std::collections::{BTreeMap, BTreeSet};

use fabula_protocol::Readers;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::collect::{LEFT_OUT, OWN};
use crate::config::{Gone, When};
use crate::sorted::{self, Sorted};
use crate::{Clock, Config, Error, Result, Who, id, names, steps, store};

/// Writes the config's audiences, and decides again for every item when the config decides otherwise than before.
pub(crate) fn sync(tx: &Transaction<'_>, config: &Config, clock: &Clock) -> Result<()> {
    for (name, members) in config.audiences() {
        tx.execute(
            "insert into audience (name, members) values (?1, ?2)
             on conflict (name) do update set members = excluded.members",
            (&name, serde_json::to_string(&members)?),
        )?;
    }
    // An audience the config no longer names keeps its items and loses its readers.
    let named = serde_json::to_string(&config.audiences().into_keys().collect::<Vec<_>>())?;
    tx.execute(
        "update audience set members = '[]' where from_source = 0 and name not in (select value from json_each(?1))",
        [named],
    )?;
    for (name, person) in &config.people {
        // Whether it is the same person under another name only the operator knows.
        if let Some(email) = &person.email {
            tx.execute(
                "insert into address (email, name) values (?1, ?2)
                 on conflict (email) do update set name = excluded.name, since = ?3 where address.name <> excluded.name",
                [email, name, &clock.stamp()],
            )?;
        }
    }
    store::set(tx, LABELS_KEPT, &serde_json::to_string(&labels_kept(config))?)?;
    let rules = mark(config);
    let same = store::get(tx, "visibility")?.as_deref() == Some(rules);
    store::set(tx, "visibility", rules)?;
    // What waits for labels is decided when they are ready. Until then every start, and so every question on the command line, would go through all of it.
    let ready = store::get(tx, LABELS_READY)?.as_deref() == Some("yes");
    let unsettled = if ready { format!("'{NOT_LABELLED}', '{OLDER}'") } else { format!("'{OLDER}'") };
    let unsettled = format!("select id from item where why in ({unsettled})");
    decide_each(tx, config, clock, if same { &unsettled } else { "select id from item" })
}

/// For each label a rule asks for, whom such rules let read.
pub(crate) const LABELS_KEPT: &str = "labels_kept";

fn labels_kept(config: &Config) -> BTreeMap<&String, BTreeSet<&String>> {
    let mut kept: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    for rule in &config.visibility.rules {
        if let Some(label) = &rule.when.label {
            kept.entry(label).or_default().insert(&rule.audience);
        }
    }
    kept
}

/// How a model's `audiences` names all that a source has a list of readers for: mails, meetings, private channels.
pub const LISTS: &str = "lists";
const LIST: &str = "list";

/// Whether an audience came from a source's list.
pub fn is_list(name: &str) -> bool {
    name.strip_prefix(LIST).is_some_and(|rest| rest.starts_with('_'))
}

/// Held until the steps that put labels on have been where they must.
pub(crate) const NOT_LABELLED: &str = "not labelled yet";
/// Another Fabula has been started on this database with a newer config than ours: what we think of who may read is out of date.
pub(crate) const OLDER: &str = "decided by an older config";
/// How it stands with the sources whose records give labels: `no` until each was read whole and all it gave worked through once,
/// then `yes`, and `again` while records wait that came since.
pub(crate) const LABELS_READY: &str = "labels_ready";

fn decide_each(tx: &Transaction<'_>, config: &Config, clock: &Clock, which: &str) -> Result<()> {
    let mut statement = tx.prepare(which)?;
    let ids = statement.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    for item in ids {
        decide(tx, config, clock, &item)?;
    }
    Ok(())
}

/// What waits for labels, some at a time and in order: those after `last`.
pub(crate) fn waiting(connection: &Connection, last: &str) -> Result<Vec<String>> {
    let mut statement = connection.prepare_cached(
        "select id from item where why in ('not labelled yet', 'decided by an older config') and id > ?1
         order by id limit 1000",
    )?;
    let items = statement.query_map([last], |row| row.get(0))?;
    Ok(items.collect::<rusqlite::Result<_>>()?)
}

fn mark(config: &Config) -> &str {
    config.visibility_mark.get_or_init(|| fingerprint(config))
}

fn fingerprint(config: &Config) -> String {
    let sources: Vec<_> = config.sources.iter().map(|(name, s)| (name, &s.audience, s.gone)).collect();
    id::hash_parts(&[
        &format!("{:?}", config.visibility),
        &format!("{sources:?}"),
        &format!("{:?}", config.audiences()),
        // A source's own lists are held against the addresses people have.
        &format!("{:?} {:?}", config.people, config.agents),
    ])
}

struct Facts {
    source: String,
    stream: String,
    /// What people call the stream.
    stream_title: Option<String>,
    rev: i64,
    readers: Readers,
    gone: bool,
    /// Gone because the config does not ask for it any more.
    left_out: bool,
    parsed_rev: Option<i64>,
    channel: String,
    title: String,
    noise: Option<String>,
    /// Its labels, without those that only a deleted record gave.
    sure: BTreeSet<String>,
    /// Those that only a deleted record gave.
    doubted: BTreeSet<String>,
    /// Those of records that may be the same, which nobody knows.
    others: BTreeSet<String>,
    labelled: Labelled,
    /// Which private matters it holds. Looked up only when a rule asks for one.
    sorted: Sorted,
    /// Who of ours took part, by how they are listed. Looked up only when a rule asks for a person.
    ours: BTreeSet<String>,
    /// The audience it showed to before its text changed, when it names no company that it did not name then.
    stays_for: Option<i64>,
}

/// Whether every label an item should have is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Labelled {
    Yes,
    /// Its own are. A record came since that may give its company another.
    MayChange,
    No,
}

/// Decides one item's audience and whether it shows. Call it in the transaction that changed anything it rests on, so that
/// there is no moment at which the old answer still stands.
pub fn decide(tx: &Transaction<'_>, config: &Config, clock: &Clock, item: &str) -> Result<()> {
    let facts = facts(tx, config, item)?;
    let now: (Option<i64>, bool) = tx
        .prepare_cached("select audience_id, shown from item where id = ?1")?
        .query_row([item], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let choice = if store::get(tx, "visibility")?.as_deref() == Some(mark(config)) {
        choose(config, &facts)
    } else {
        Choice::Held(OLDER.to_owned())
    };
    let (audience, why) = match choice {
        Choice::Held(why) => (None, why),
        Choice::To(members, why) => (Some(resolve(tx, config, &members)?), why),
    };
    let (audience, why) = match audience {
        // What someone told goes with what it is about.
        Some(audience) if facts.source == OWN && !all_open(tx, config, item, audience)? => {
            (None, "something it is about is not open to its readers".to_owned())
        }
        // Shown as it was, it may stay so while a new record of its company is worked through: nothing is known against it. Shown to
        // others than before, or for the first time, it waits.
        Some(audience)
            if facts.labelled == Labelled::MayChange
                && now != (Some(audience), true)
                && facts.stays_for != Some(audience) =>
        {
            (None, NOT_LABELLED.to_owned())
        }
        audience => (audience, why),
    };
    let hidden_as_gone = facts.left_out
        || facts.gone && config.sources.get(&facts.source).is_none_or(|source| source.gone == Gone::Hide);
    let (shown, why) = match (audience, &facts.noise) {
        _ if facts.parsed_rev != Some(facts.rev) => (false, "not parsed yet".to_owned()),
        _ if hidden_as_gone => (false, "gone at its source".to_owned()),
        (_, Some(noise)) => (false, format!("noise: {noise}")),
        (audience, None) => (audience.is_some(), why),
    };
    if facts.stays_for.is_some() && (shown || facts.labelled == Labelled::Yes) {
        no_longer_stays(tx, item)?;
    }
    if now != (audience, shown) {
        tx.prepare_cached("update item set audience_id = ?2, shown = ?3, why = ?4 where id = ?1")?
            .execute(params![item, audience, shown, why])?;
        steps::wake_for_audience(tx, clock, item)?;
        return decide_all(tx, config, clock, &notes_about(tx, item)?);
    }
    tx.prepare_cached("update item set why = ?2 where id = ?1 and why <> ?2")?.execute([item, &why])?;
    Ok(())
}

/// Forgets to whom an item showed before its text changed.
pub(crate) fn no_longer_stays(tx: &Transaction<'_>, item: &str) -> Result<()> {
    let sql = "update item set stays_for = null where id = ?1 and stays_for is not null";
    tx.prepare_cached(sql)?.execute([item])?;
    Ok(())
}

pub(crate) fn decide_all(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    items: &[String],
) -> Result<()> {
    for item in items {
        decide(tx, config, clock, item)?;
    }
    Ok(())
}

const NOTES_ABOUT: &str = "with thing (id) as (
         select first.item_id from evidence cited cross join evidence first on first.thing_id = cited.thing_id and first.ord = 0
             cross join claim told on told.id = first.thing_id and told.kind = 'decided'
             where cited.item_id = ?1 and cited.ord > 0
         union select a.thing_id from entity_seen s join entity e on e.id = s.entity_id
             join entity same on same.canonical_id = e.canonical_id
             join about a on a.entity_id = same.id where s.item_id = ?1)
     select note.id from thing cross join item note on note.id = thing.id and note.source = ?2 where note.id <> ?1";

/// The notes about an item, and those about a company or a person it names.
pub(crate) fn notes_about(connection: &Connection, item: &str) -> Result<Vec<String>> {
    let mut statement = connection.prepare_cached(NOTES_ABOUT)?;
    let notes = statement.query_map([item, OWN], |row| row.get(0))?;
    Ok(notes.collect::<rusqlite::Result<_>>()?)
}

/// Whether all that a note is about is open to all of an audience, and still says what it said: the items it cites, and each company
/// and person, whom they must know of by something else. What somebody told rests on its note first. A task may name a note first and something private
/// beside it, which says nothing of the note.
fn all_open(tx: &Transaction<'_>, config: &Config, note: &str, audience: i64) -> Result<bool> {
    let theirs = serde_json::to_string(&open_to_all_of(tx, config, audience)?)?;
    Ok(tx
        .prepare_cached(
            "select not exists (
                 select 1 from evidence first
                 join claim told on told.id = first.thing_id and told.kind = 'decided'
                 join evidence other on other.thing_id = first.thing_id and other.ord > 0
                 join item i on i.id = other.item_id where first.item_id = ?1 and first.ord = 0
                     and (other.holds = 0 or i.shown = 0 or i.audience_id not in (select value from json_each(?2))))
             and not exists (
                 select 1 from about a join entity e on e.id = a.entity_id
                 where a.thing_id = ?1 and not exists (
                     select 1 from entity same join entity_seen s on s.entity_id = same.id
                     join item i on i.id = s.item_id where same.canonical_id = e.canonical_id and i.id <> ?1
                         and i.shown = 1 and i.audience_id in (select value from json_each(?2))))",
        )?
        .query_row([note, &theirs], |row| row.get(0))?)
}

/// The audiences that everyone in this one is in as well: what all of it may read.
pub fn open_to_all_of(connection: &Connection, config: &Config, audience: i64) -> Result<Vec<i64>> {
    let name = name_of(connection, audience)?;
    let members = config.audiences().remove(&name).unwrap_or_default();
    let members = members.iter().map(|name| Who::named(config, name)).collect::<Result<Vec<_>>>()?;
    match members.split_first() {
        Some((first, others)) => first.beside(others).audiences(connection),
        None => Ok(vec![audience]),
    }
}

// `cross join` says which comes first: SQLite would else go through all there is.
const ITEMS_OF: &str = "with recursive near (id) as (
         select ?1
         union select k.b from near cross join entity_link k on k.a = near.id where k.state in ('joined', 'proposed')
         union select k.a from near cross join entity_link k on k.b = near.id where k.state in ('joined', 'proposed'))
     select s.item_id from near cross join entity_seen s on s.entity_id = near.id
     union select note.id from near cross join about a on a.entity_id = near.id cross join item note on note.id = a.thing_id";

/// Decides again for every item an entity takes part in, and every note about it: its label changed, or whom it is joined to. Those of
/// records that may be the same count too.
pub fn decide_for_entity(tx: &Transaction<'_>, config: &Config, clock: &Clock, entity: &str) -> Result<()> {
    let mut statement = tx.prepare_cached(ITEMS_OF)?;
    let items =
        statement.query_map([entity], |row| row.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    decide_all(tx, config, clock, &items)
}

const LABELLED_BY: &str = "select distinct entity_id from entity_label where item_id = ?1 and sure <> ?2";

/// Whether a record is there and its source says who may read it.
pub(crate) fn gives_sure_labels(connection: &Connection, item: &str) -> Result<bool> {
    let unknown = serde_json::to_string(&Readers::Unknown)?;
    Ok(connection
        .prepare_cached("select gone_at is null and readers <> ?2 from item where id = ?1")?
        .query_row([item, &unknown], |row| row.get(0))?)
}

/// Decides for an item that went, came back or got other readers, and for all to whom it gave a label. A label counts wholly only while
/// its record is there and its source says who may read it.
pub(crate) fn decide_with_labelled(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    item: &str,
) -> Result<()> {
    let sure = gives_sure_labels(tx, item)?;
    let mut statement = tx.prepare_cached(LABELLED_BY)?;
    let labelled = statement
        .query_map(params![item, sure], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    if !labelled.is_empty() {
        tx.execute("update entity_label set sure = ?2 where item_id = ?1", params![item, sure])?;
    }
    for entity in labelled {
        decide_for_entity(tx, config, clock, &entity)?;
    }
    names::settle_of(tx, config, clock, item)?;
    decide(tx, config, clock, item)
}

/// The labels of the records an item names, and of those these are joined to.
const LABELS: &str = "select distinct l.label from entity_seen s
     join entity e on e.id = s.entity_id
     join entity same on same.canonical_id = e.canonical_id
     join entity_label l on l.entity_id = same.id
     where s.item_id = ?1";

/// Those among them that something still says: the config, a person, or a record that is there. A company that the item gives by its name
/// alone may be another of that name, and whoever may write into a record could put any room there: such labels are not sure.
const SURE: &str = "select distinct l.label from entity_seen s
     join entity e on e.id = s.entity_id
     join entity same on same.canonical_id = e.canonical_id
     join entity_label l on l.entity_id = same.id
     where s.item_id = ?1 and l.sure = 1
         and not exists (select 1 from entity_key k where k.entity_id = e.id and k.kind in ('name', 'room'))";

/// Those of all records that may be the same: some item shows it, against what a person said of others; or a company of which no
/// domain is known has someone with an address there; or the item gives a name that several go by. That goes from the name to the companies
/// only: two that are called the same have no more to do with each other.
const WIDE: &str = "with recursive near (id) as (
         select entity_id from entity_seen where item_id = ?1
         union select k.b from near cross join entity_link k on k.a = near.id where k.state in ('joined', 'proposed')
             and (k.rule <> 'a record calls it so' or exists (select 1 from entity_key n where n.entity_id = near.id and n.kind in ('name', 'room')))
         union select k.a from near cross join entity_link k on k.b = near.id where k.state in ('joined', 'proposed')
             and (k.rule <> 'a record calls it so' or exists (select 1 from entity_key n where n.entity_id = near.id and n.kind in ('name', 'room'))))
     select distinct l.label from near cross join entity_label l on l.entity_id = near.id";

/// Whether the steps that put labels on have been through the item as it is now.
const OWN_LABELS_ON: &str =
    "select not exists (select 1 from step where decides_audience = 1 and not exists (
         select 1 from step_state s join item i on i.id = s.item_id and i.rev = s.rev
         where s.step = step.name and s.item_id = ?1 and s.state in ('done', 'skipped')))";

/// Whether a record that could give the item's company a label could not be worked through.
const RECORD_FAILED: &str = "select exists (
     select 1 from step
     cross join step_state f on f.step in (step.name, 'parse') and f.state in ('failed', 'stuck')
     cross join item i on i.id = f.item_id and i.gone_at is null and i.source in (select value from json_each(step.labels_from))
     cross join entity_seen o on o.item_id = i.id join entity theirs on theirs.id = o.entity_id
     where step.decides_audience = 1 and theirs.kind = 'organisation' and theirs.canonical_id in (
         select e.canonical_id from entity_seen s join entity e on e.id = s.entity_id where s.item_id = ?1))";

const NAMES_A_COMPANY: &str = "select exists (select 1 from entity_seen s join entity e on e.id = s.entity_id
     where s.item_id = ?1 and e.kind = 'organisation')";

fn facts(connection: &Connection, config: &Config, item: &str) -> Result<Facts> {
    let labels = |sql: &str| -> Result<BTreeSet<String>> {
        let mut statement = connection.prepare_cached(sql)?;
        let labels = statement.query_map([item], |row| row.get(0))?;
        Ok(labels.collect::<rusqlite::Result<_>>()?)
    };
    let is = |sql: &str| -> Result<bool> {
        Ok(connection.prepare_cached(sql)?.query_row([item], |row| row.get(0))?)
    };
    let labelled = || -> Result<Labelled> {
        if !is(OWN_LABELS_ON)? {
            return Ok(Labelled::No);
        }
        // Records give labels to companies only.
        if !is(NAMES_A_COMPANY)? {
            return Ok(Labelled::Yes);
        }
        if is(RECORD_FAILED)? {
            return Ok(Labelled::MayChange);
        }
        Ok(match store::get(connection, LABELS_READY)?.as_deref() {
            Some("no") => Labelled::No,
            Some("again") => Labelled::MayChange,
            _ => Labelled::Yes,
        })
    };
    let none = BTreeSet::new;
    let (sure, doubted, others, labelled) = if config.has_label_rules() {
        let (sure, all) = (labels(SURE)?, labels(LABELS)?);
        let doubted = all.difference(&sure).cloned().collect();
        (sure, doubted, labels(WIDE)?.difference(&all).cloned().collect(), labelled()?)
    } else {
        (none(), none(), none(), Labelled::Yes)
    };
    let found = connection
        .prepare_cached(
            "select i.source, i.stream, i.rev, i.readers, i.gone_at is not null, d.rev, d.channel, d.title, d.noise, t.title, i.stays_for, coalesce(i.gone_by = ?2, 0)
             from item i left join document d on d.item_id = i.id
             left join stream t on t.source = i.source and t.name = i.stream where i.id = ?1",
        )?
        .query_row([item, LEFT_OUT], |row| {
            Ok((
                Facts {
                    source: row.get(0)?,
                    stream: row.get(1)?,
                    stream_title: row.get(9)?,
                    rev: row.get(2)?,
                    readers: Readers::Unknown,
                    gone: row.get(4)?,
                    left_out: row.get(11)?,
                    parsed_rev: row.get(5)?,
                    channel: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
                    title: row.get::<_, Option<String>>(7)?.unwrap_or_default(),
                    noise: row.get(8)?,
                    sure,
                    doubted,
                    others,
                    labelled,
                    sorted: Sorted::default(),
                    ours: BTreeSet::new(),
                    stays_for: row.get(10)?,
                },
                row.get::<_, String>(3)?,
            ))
        })
        .optional()?;
    let (facts, readers) = found.ok_or_else(|| Error::broken(format!("no item {item}")))?;
    let readers = match serde_json::from_str(&readers)? {
        Readers::Only(list) | Readers::Also(list) => {
            Readers::Only(whose_then(connection, config, item, &list)?.into_iter().collect())
        }
        other => other,
    };
    let ours = if config.has_person_rules() { ours_in(connection, config, item)? } else { BTreeSet::new() };
    let sorted = if config.has_sorting_rules() { sorted::of(connection, item)? } else { Sorted::default() };
    Ok(Facts { readers, ours, sorted, ..facts })
}

/// Who of ours took part in an item, each known by an address or another key of theirs.
fn ours_in(connection: &Connection, config: &Config, item: &str) -> Result<BTreeSet<String>> {
    let sql = "select key.value ->> 'kind', key.value ->> 'value' from party p, json_each(p.keys) key where p.item_id = ?1";
    let mut statement = connection.prepare_cached(sql)?;
    let keys = statement.query_map([item], |row| {
        let (kind, value): (String, String) = (row.get(0)?, row.get(1)?);
        Ok(if kind == "email" { value } else { format!("{kind}:{value}") })
    })?;
    whose_then(connection, config, item, &keys.collect::<rusqlite::Result<Vec<String>>>()?)
}

/// Whom of ours a source's list means. An address counts for whoever had it at the item's time: a mail to Sam Hill is not for the Sam who
/// has the address now.
fn whose_then(
    connection: &Connection,
    config: &Config,
    item: &str,
    list: &[String],
) -> Result<BTreeSet<String>> {
    let mut statement = connection.prepare_cached("select email, name, since from address")?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))?;
    let mut last = rows.collect::<rusqlite::Result<BTreeMap<String, (String, Option<String>)>>>()?;
    let said = config.people.iter().filter_map(|(name, person)| {
        Some((person.email.clone()?, (name.clone(), Some(person.since.clone()?))))
    });
    last.extend(said);
    // A meeting may be made long before it takes place.
    let sql = "select min(coalesce(d.at, i.first_seen_at), i.first_seen_at) from item i
         left join document d on d.item_id = i.id where i.id = ?1";
    let at: String = connection.prepare_cached(sql)?.query_row([item], |row| row.get(0))?;
    let meant = |entry: &String| {
        let last = last.get(&entry.trim().to_lowercase());
        let last = last.map(|(name, since)| (name.as_str(), since.as_ref().is_some_and(|since| at < *since)));
        config.meant_by(entry, last)
    };
    Ok(list.iter().filter_map(meant).collect())
}

enum Choice {
    Held(String),
    To(Members, String),
}

enum Members {
    Named(String),
    /// The source's own list, less those a rule leaves out.
    Listed {
        list: Vec<String>,
        within: String,
    },
}

impl Choice {
    /// The people and agents it lets read, by name.
    fn readers(&self, config: &Config) -> BTreeSet<String> {
        let members = |audience: &String| config.audiences().remove(audience).unwrap_or_default();
        match self {
            Self::Held(_) => BTreeSet::new(),
            Self::To(Members::Named(audience), _) => members(audience).into_iter().collect(),
            Self::To(Members::Listed { list, within }, _) => {
                let listed = |name: &String| {
                    config.people.get(name).is_some_and(|person| list.contains(&person.listed_as(name)))
                };
                members(within).into_iter().filter(listed).collect()
            }
        }
    }
}

/// Chooses by the item's labels. Some are not sure: a record that is deleted gave them, or they are of someone who may be the same. Each
/// of them may be right or not. The way that the fewest read counts, so that a doubt never shows anything to anyone.
fn choose(config: &Config, facts: &Facts) -> Choice {
    // A rule asks for one label, and the first that fits counts: so with several of them it is as with one of them.
    let with = |one: &String| facts.sure.iter().chain([one]).cloned().collect();
    let beside = facts.doubted.iter().map(with);
    // If it is of someone else, it may be wrong to take them for who they are taken for now.
    let instead = facts.others.iter().map(|one| BTreeSet::from([one.clone()]));
    let doubtful = beside.chain(instead).map(|labels| choose_by(config, facts, &labels));
    let mut ways: Vec<_> = std::iter::once(choose_by(config, facts, &facts.sure))
        .chain(doubtful)
        .map(|choice| (choice.readers(config), choice))
        .collect();
    let fewest =
        ways.iter().position(|(readers, _)| ways.iter().all(|(others, _)| readers.is_subset(others)));
    match fewest {
        Some(place) => ways.swap_remove(place).1,
        None => Choice::Held("its labels are not sure, and each way others would read it".to_owned()),
    }
}

fn choose_by(config: &Config, facts: &Facts, labels: &BTreeSet<String>) -> Choice {
    let own = facts.source == OWN;
    // Until its labels are on, a rule that asks for one could only guess.
    if facts.labelled == Labelled::No && !own {
        return Choice::Held(NOT_LABELLED.to_owned());
    }
    let mut rules = config.visibility.rules.iter().enumerate();
    // Whoever told something to Fabula said who may read it. A rule can hold it back; it cannot give it to others.
    let rule =
        rules.find(|(_, rule)| (!own || rule.audience == "held") && fits(config, &rule.when, facts, labels));
    let source = match config.sources.get(&facts.source) {
        Some(source) => source.audience.clone(),
        // What was told to Fabula itself names its audience as its stream.
        None if own => Some(facts.stream.clone()).filter(|name| config.audiences().contains_key(name)),
        // Nobody keeps true any more what it said of who may read.
        None => return Choice::Held("its source is not in the config".to_owned()),
    };
    let (audience, why) = match (rule, source) {
        (Some((place, rule)), _) => (rule.audience.clone(), format!("rule {}", place + 1)),
        (None, Some(audience)) => (audience, format!("source {}", facts.source)),
        (None, None) => return Choice::Held("no rule covers it".to_owned()),
    };
    if audience == "held" {
        return Choice::Held(why);
    }
    match &facts.readers {
        Readers::AsConfigured => Choice::To(Members::Named(audience), why),
        Readers::Only(list) | Readers::Also(list) => Choice::To(
            Members::Listed { list: list.clone(), within: audience },
            format!("{why}, and the source's list"),
        ),
        Readers::Unknown => Choice::Held("its source does not say who may read it".to_owned()),
    }
}

fn fits(config: &Config, when: &When, facts: &Facts, labels: &BTreeSet<String>) -> bool {
    let is = |wanted: &Option<String>, held: &str| wanted.as_ref().is_none_or(|wanted| wanted == held);
    let words = |text: &str| -> Vec<String> {
        let lower = text.to_lowercase();
        lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(ToOwned::to_owned)
            .collect()
    };
    // "term sheet" and "M&A" are several words, one after the other.
    let title = words(&facts.title);
    let stands = |wanted: &String| {
        let wanted = words(wanted);
        !wanted.is_empty() && title.windows(wanted.len()).any(|here| here == wanted)
    };
    is(&when.source, &facts.source)
        && (is(&when.stream, &facts.stream) || when.stream == facts.stream_title)
        && is(&when.channel, &facts.channel)
        && when.label.as_ref().is_none_or(|label| labels.contains(label))
        && when.person.as_ref().is_none_or(|name| {
            config.people.get(name).is_some_and(|person| facts.ours.contains(&person.listed_as(name)))
        })
        && (when.title_words.is_empty() || when.title_words.iter().any(stands))
        && when.matter.as_ref().is_none_or(|matter| {
            if matter == sorted::ANY {
                !facts.sorted.holds.is_empty()
            } else {
                facts.sorted.holds.contains(matter)
            }
        })
        && (!when.unsorted || !facts.sorted.done)
}

fn resolve(tx: &Transaction<'_>, config: &Config, members: &Members) -> Result<i64> {
    let (name, list) = match members {
        Members::Named(name) => return Ok(audience_id(tx, name)?),
        Members::Listed { list, within } => {
            let within = listed(config, within);
            let list: Vec<String> = list.iter().filter(|one| within.contains(*one)).cloned().collect();
            (id::make(LIST, &list.iter().map(String::as_str).collect::<Vec<_>>()), list)
        }
    };
    tx.execute(
        "insert into audience (name, members, from_source) values (?1, ?2, 1) on conflict (name) do nothing",
        (&name, serde_json::to_string(&list)?),
    )?;
    Ok(audience_id(tx, &name)?)
}

/// The id of an audience the config names.
pub fn named(connection: &Connection, name: &str) -> Result<i64> {
    use rusqlite::Error::QueryReturnedNoRows;
    audience_id(connection, name).map_err(|error| match error {
        QueryReturnedNoRows => Error::refused(format!("no audience `{name}`")),
        other => other.into(),
    })
}

/// The name of an audience. One that came from a source has a made-up one.
pub fn name_of(connection: &Connection, id: i64) -> Result<String> {
    Ok(connection
        .prepare_cached("select name from audience where id = ?1")?
        .query_row([id], |row| row.get(0))?)
}

fn audience_id(connection: &Connection, name: &str) -> rusqlite::Result<i64> {
    connection.prepare_cached("select id from audience where name = ?1")?.query_row([name], |row| row.get(0))
}

/// The people of an audience, as they stand in a source's list.
fn listed(config: &Config, audience: &str) -> BTreeSet<String> {
    let audiences: BTreeMap<String, Vec<String>> = config.audiences();
    let members = audiences.get(audience).map(Vec::as_slice).unwrap_or_default();
    members.iter().filter_map(|name| Some(config.people.get(name)?.listed_as(name))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is asked for each item goes by an index. If it went through a table, a large company would never be done.
    #[test]
    fn deciding_for_one_item_goes_through_no_table() {
        let folder = tempfile::tempdir().unwrap();
        let store = crate::Store::open(&folder.path().join("fabula.db"), Clock::default()).unwrap();
        // As SQLite finds it when there is much of everything.
        let much =
            "insert into sqlite_stat1 (tbl, idx, stat) select tbl_name, name, '500000 2 1' from sqlite_master
             where type = 'index' and tbl_name not like 'sqlite%'";
        store.write(|tx| Ok(tx.execute_batch(&format!("analyze; {much}; analyze sqlite_master"))?)).unwrap();
        let asked = [
            NOTES_ABOUT,
            ITEMS_OF,
            LABELLED_BY,
            LABELS,
            SURE,
            WIDE,
            OWN_LABELS_ON,
            RECORD_FAILED,
            NAMES_A_COMPANY,
        ];
        for sql in asked {
            let plan = store.read(|db| {
                let mut statement = db.prepare(&format!("explain query plan {sql}"))?;
                let given = vec!["x"; statement.parameter_count()];
                let lines = statement.query_map(rusqlite::params_from_iter(given), |row| row.get(3))?;
                Ok(lines.collect::<rusqlite::Result<Vec<String>>>()?)
            });
            for line in plan.unwrap().iter().filter(|line| line.starts_with("SCAN")) {
                let small = ["near", "thing", "step", "CONSTANT", "json_each"];
                assert!(small.iter().any(|one| line.contains(one)), "{line}\n{sql}");
            }
        }
    }
}
