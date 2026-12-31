//! Companies that an item gives by their name alone, as a profile on LinkedIn does.
//!
//! Such a name has a record of its own, with the key `name:<the name>`. While the records of one company alone, a CRM's or a billing
//! system's, call it so, the two are joined. When a second company goes by the name, or the record is gone, they only may be one. A person
//! can join or part them, as any two records. A name is no proof: what a company is to us holds back by it and opens nothing.
//!
//! A record may also say that a room is a company's: a channel of a chat, by its id. That goes the same way, with a record for the room and
//! the key `room:<source>/<stream>`, and all that is said there is then of that company, also on a day when only we spoke. Whoever speaks
//! there from outside is the better proof: when they are all of others, the room only may be the company's. A single talk of which a person says
//! whose it is has a room of its own, `room:item/<its id>`.

use std::collections::{BTreeMap, BTreeSet};

use fabula_protocol::Key;
use rusqlite::{Connection, OptionalExtension, Transaction};

use crate::identity::{self, Link};
use crate::{Clock, Config, Error, Result, audience, store};

/// The kind of such a key.
pub const NAME: &str = "name";
/// The kind of the key of a room: the value is `source/stream`.
pub const ROOM: &str = "room";
/// In place of a source: the room of one item alone.
const ONE_ITEM: &str = "item";
/// The items of a room, by the two halves of its name.
const SAID_THERE: &str = "(i.source = ?3 and i.stream = ?4 or ?3 = 'item' and i.id = ?4)";
/// Why a name and a company are one, or may be. `audience.rs` has it in its SQL too.
pub(crate) const CALLED: &str = "a record calls it so";

/// The sources in the config when all names were last looked at.
const SOURCES_THEN: &str = "names_sources";

/// What says how a company is set up and not how it is called.
const FORMS: &[&str] = &[
    "ab",
    "ag",
    "as",
    "bv",
    "co",
    "company",
    "corp",
    "corporation",
    "dmcc",
    "doo",
    "eood",
    "fzco",
    "fze",
    "gmbh",
    "inc",
    "incorporated",
    "kft",
    "kg",
    "limited",
    "llc",
    "llp",
    "lp",
    "ltd",
    "ltda",
    "nv",
    "oy",
    "oü",
    "plc",
    "private",
    "pte",
    "pty",
    "pvt",
    "sa",
    "sas",
    "sarl",
    "sl",
    "spa",
    "srl",
    "sro",
    "ug",
    "zoo",
];

/// What people write where a company's name belongs when they work for none, or do not say for which.
const NOBODY: &[&str] = &[
    "confidential",
    "consultant",
    "consulting",
    "freelance",
    "freelancer",
    "independent",
    "independent consultant",
    "my company",
    "n a",
    "none",
    "open to work",
    "personal",
    "private",
    "retired",
    "self",
    "self employed",
    "selfemployed",
    "startup",
    "stealth",
    "stealth mode",
    "stealth mode startup",
    "stealth startup",
    "student",
    "unemployed",
    "various",
];

/// A name in the one form it is compared in: `Acme Pay, Inc.` and `ACME Pay` are one. Empty when nothing is left that names a company.
pub fn tidy(name: &str) -> String {
    let plain: String = name.to_lowercase().chars().filter(|c| !matches!(c, '.' | '\'' | '’')).collect();
    let mut words: Vec<&str> =
        plain.split(|c: char| !c.is_alphanumeric() && c != '&').filter(|word| !word.is_empty()).collect();
    while words.len() > 1 && words.last().is_some_and(|last| FORMS.contains(last)) {
        words.pop();
    }
    let name = words.join(" ");
    let nobody = NOBODY.contains(&name.as_str()) || name.chars().filter(|c| c.is_alphanumeric()).count() < 2;
    if nobody { String::new() } else { name }
}

/// The key of a company that is given by its name alone. None when it is ours, or a word that names nobody.
pub(crate) fn key(config: &Config, name: Option<&str>) -> Option<Key> {
    let name = tidy(name?);
    let ours = name == tidy(&config.company.name);
    let nobody = config.company.no_company.iter().any(|one| tidy(one) == name);
    (!name.is_empty() && !ours && !nobody).then(|| Key::new(NAME, &name))
}

/// A name or a room that a record gives a company: the kind of its key, its value, and the company.
pub(crate) type Called = (String, String, String);

/// Notes what a record calls its companies and which rooms are theirs, and looks again whose those are, and those it gave before.
pub(crate) fn told(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    item: &str,
    called: &BTreeSet<Called>,
) -> Result<()> {
    let before = {
        let mut statement =
            tx.prepare_cached("select kind, name, entity_id from company_name where item_id = ?1")?;
        let rows = statement.query_map([item], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect::<rusqlite::Result<BTreeSet<Called>>>()?
    };
    for (_, name, entity) in before.difference(called) {
        tx.prepare_cached("delete from company_name where name = ?1 and entity_id = ?2 and item_id = ?3")?
            .execute([name, entity, item])?;
    }
    for (kind, name, entity) in called.difference(&before) {
        tx.prepare_cached(
            "insert into company_name (name, entity_id, item_id, kind) values (?1, ?2, ?3, ?4)",
        )?
        .execute([name, entity, item, kind])?;
        if kind == ROOM {
            identity::find_or_make(tx, config, clock, "organisation", &[Key::new(ROOM, name)], item)?;
        }
    }
    // Those it gave before too, though nothing changed: the record may have been gone in between.
    let names: BTreeSet<(&String, &String)> =
        before.union(called).map(|(kind, name, _)| (kind, name)).collect();
    for (kind, name) in names {
        settle(tx, config, clock, kind, name)?;
    }
    Ok(())
}

/// Looks again whose the names are that a record gives, as it went or came back.
pub(crate) fn settle_of(tx: &Transaction<'_>, config: &Config, clock: &Clock, item: &str) -> Result<()> {
    let names = {
        let mut statement =
            tx.prepare_cached("select distinct kind, name from company_name where item_id = ?1")?;
        let rows = statement.query_map([item], pair)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (kind, name) in &names {
        settle(tx, config, clock, kind, name)?;
    }
    Ok(())
}

/// Looks again at those of two records that are names: a person said something of them.
pub(crate) fn settle_these(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    both: [&str; 2],
) -> Result<()> {
    let names = {
        let mut statement = tx.prepare_cached(
            "select kind, value from entity_key where kind in (?1, ?2) and entity_id in (?3, ?4)",
        )?;
        let rows = statement.query_map([NAME, ROOM, both[0], both[1]], pair)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (kind, name) in &names {
        settle(tx, config, clock, kind, name)?;
    }
    Ok(())
}

/// Looks whose name it is now, for all names that talks gave. When the config names other sources than before, their records count no more.
///
/// Only then: the program starts for each question on the command line, and there may be thousands of names.
pub(crate) fn settle_all(tx: &Transaction<'_>, config: &Config, clock: &Clock) -> Result<()> {
    let sources = serde_json::to_string(&config.sources.keys().collect::<Vec<_>>())?;
    if store::get(tx, SOURCES_THEN)?.as_ref() == Some(&sources) {
        return Ok(());
    }
    store::set(tx, SOURCES_THEN, &sources)?;
    let names = {
        let mut statement = tx.prepare("select kind, value from entity_key where kind in (?1, ?2)")?;
        let rows = statement.query_map([NAME, ROOM], pair)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (kind, name) in &names {
        settle(tx, config, clock, kind, name)?;
    }
    Ok(())
}

fn pair(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, String)> {
    Ok((row.get(0)?, row.get(1)?))
}

/// What a name is linked to. By each end on its own: asked for both at once SQLite would go through all links there are.
const HELD: &str = "select b, state from entity_link where a = ?1 and rule = ?2 and by = 'fabula'
     union all select a, state from entity_link where b = ?1 and rule = ?2 and by = 'fabula'";

/// Joins a name to the one company that goes by it. With each of several, and with one whose record is gone, it only may be one.
pub(crate) fn settle(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    kind: &str,
    name: &str,
) -> Result<()> {
    let Some(alone) = identity::by_written_key(tx, &format!("{kind}:{name}"))? else { return Ok(()) };
    let mut wanted = whose(tx, config, kind, name, &alone)?;
    let mut moved = Vec::new();
    if kind == ROOM {
        if others_speak(tx, name, &wanted)? {
            wanted.values_mut().for_each(|(state, _)| *state = "proposed");
        }
        let by_a_person = identity::cluster_without(tx, &alone, CALLED)?.len() > 1;
        moved = seat(tx, name, &alone, by_a_person || !wanted.is_empty())?;
    }
    let held: BTreeMap<String, String> = {
        let mut statement = tx.prepare_cached(HELD)?;
        let rows = statement.query_map([&alone, CALLED], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut changed: BTreeSet<&String> = BTreeSet::new();
    for company in held.keys().filter(|company| !wanted.contains_key(*company)) {
        identity::unlink(tx, &alone, company)?;
        changed.insert(company);
    }
    for (company, (state, item)) in &wanted {
        if held.get(company).map(String::as_str) != Some(*state) {
            let link = Link { rule: CALLED, by: "fabula", item: Some(item) };
            identity::set_link(tx, clock, &alone, company, state, &link)?;
            changed.insert(company);
        }
    }
    if changed.is_empty() {
        return audience::decide_all(tx, config, clock, &moved);
    }
    // All of them are worked out before anything is decided for one, or it would be decided by what no longer holds.
    changed.insert(&alone);
    for one in &changed {
        identity::settle(tx, one)?;
    }
    for one in &changed {
        audience::decide_for_entity(tx, config, clock, one)?;
    }
    audience::decide_all(tx, config, clock, &moved)
}

/// Whether people from outside speak in a room, and none of them is of a company that is said to have it.
fn others_speak(
    connection: &Connection,
    room: &str,
    wanted: &BTreeMap<String, (&str, String)>,
) -> Result<bool> {
    let Some((source, stream)) = room.split_once('/') else { return Ok(false) };
    let there = {
        let mut statement = connection.prepare_cached(
            "select distinct p.organisation_id from item i cross join party p on p.item_id = i.id
             where i.source = ?1 and i.stream = ?2 and i.gone_at is null and p.side = 'them' and p.organisation_id is not null",
        )?;
        let rows = statement.query_map([source, stream], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<BTreeSet<String>>>()?
    };
    let mut theirs = BTreeSet::new();
    for company in wanted.keys() {
        theirs.extend(identity::cluster_without(connection, company, CALLED)?);
    }
    Ok(!there.is_empty() && !theirs.is_empty() && there.is_disjoint(&theirs))
}

/// Puts a room's record on all that was said there, or takes it off again. Gives the items it moved.
fn seat(tx: &Transaction<'_>, room: &str, alone: &str, on: bool) -> Result<Vec<String>> {
    let Some((source, stream)) = room.split_once('/') else { return Ok(Vec::new()) };
    let sql = if on {
        format!(
            "insert into entity_seen (item_id, entity_id, name, key_kind, key_value)
             select i.id, ?1, '', 'room', ?2 from item i join document d on d.item_id = i.id where {SAID_THERE}
             on conflict do nothing returning item_id"
        )
    } else {
        format!(
            "delete from entity_seen where entity_id = ?1 and key_kind = 'room' and key_value = ?2
                 and item_id in (select i.id from item i where {SAID_THERE}) returning item_id"
        )
    };
    let mut statement = tx.prepare_cached(&sql)?;
    let rows = statement.query_map([alone, room, source, stream], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The record of a room that a person says something of. None when nothing we hold was said there.
pub fn room(tx: &Transaction<'_>, config: &Config, clock: &Clock, written: &str) -> Result<Option<String>> {
    let Some((source, stream)) = written.split_once('/') else { return Ok(None) };
    let item = "select id from item where source = ?1 and stream = ?2 or ?1 = 'item' and id = ?2 limit 1";
    let item: Option<String> = tx.query_row(item, [source, stream], |row| row.get(0)).optional()?;
    let Some(item) = item else { return Ok(None) };
    identity::find_or_make(tx, config, clock, "organisation", &[Key::new(ROOM, written)], &item)
}

/// Puts an item into the room it was said in, when a record says whose that is.
pub(crate) fn said_in(tx: &Transaction<'_>, config: &Config, clock: &Clock, item: &str) -> Result<()> {
    let room = "select source || '/' || stream from item where id = ?1";
    let room: String = tx.prepare_cached(room)?.query_row([item], |row| row.get(0))?;
    settle(tx, config, clock, ROOM, &room)?;
    settle(tx, config, clock, ROOM, &format!("{ONE_ITEM}/{item}"))
}

/// Gives a room to a company on somebody's word, in place of whomever it was given to before; or, with no company, says that it is not that of those
/// who have it. Their word stands against every record.
pub fn give(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    written: &str,
    company: Option<&str>,
    by: &str,
) -> Result<()> {
    let nothing = || Error::refused("nothing that is held was said there");
    let room = room(tx, config, clock, written)?.ok_or_else(nothing)?;
    let theirs = company
        .map(|company| identity::cluster_without(tx, company, CALLED))
        .transpose()?
        .unwrap_or_default();
    let held = {
        let mut statement = tx.prepare_cached(
            "select b from entity_link where a = ?1 and state = 'joined' union select a from entity_link where b = ?1 and state = 'joined'",
        )?;
        let rows = statement.query_map([&room], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<Vec<String>>>()?
    };
    for other in held.iter().filter(|other| !theirs.contains(*other)) {
        identity::part(tx, config, clock, &room, other, by)?;
    }
    let Some(company) = company else { return Ok(()) };
    let link = Link { rule: "told whose it is", by, item: None };
    identity::join(tx, config, clock, &room, company, &link).map(|_| ())
}

/// Whether a record stands for one company only, by its name or its room, and has one already that is not among these. To join it to a second would
/// make the two companies one.
pub(crate) fn is_anothers(connection: &Connection, record: &str, these: &BTreeSet<String>) -> Result<bool> {
    let alone = "select exists (select 1 from entity_key where entity_id = ?1 and kind in (?2, ?3))";
    if !connection.prepare_cached(alone)?.query_row([record, NAME, ROOM], |row| row.get::<_, bool>(0))? {
        return Ok(false);
    }
    let has = identity::cluster_without(connection, record, CALLED)?;
    Ok(has.iter().any(|one| one != record && !these.contains(one)))
}

/// Each company that records call so, how it stands to the name, and a record that says it. None once a person said whose the name is, and
/// never one of which a person said that it is not.
fn whose<'a>(
    connection: &Connection,
    config: &Config,
    kind: &str,
    name: &str,
    alone: &str,
) -> Result<BTreeMap<String, (&'a str, String)>> {
    let by_a_person = identity::cluster_without(connection, alone, CALLED)?;
    if by_a_person.len() > 1 {
        return Ok(BTreeMap::new());
    }
    let sources = serde_json::to_string(&config.sources.keys().collect::<Vec<_>>())?;
    let mut statement = connection.prepare_cached(
        "select n.entity_id, n.item_id, i.gone_at is null and i.source in (select value from json_each(?2))
         from company_name n join item i on i.id = n.item_id where n.name = ?1 and n.kind = ?3 order by 3 desc, 1, 2",
    )?;
    let rows =
        statement.query_map([name, &sources, kind], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    // One for each company, however many records it has: the name itself makes no two of them one.
    let mut companies: Vec<(BTreeSet<String>, String, String, bool)> = Vec::new();
    for row in rows {
        let (entity, item, there): (String, String, bool) = row?;
        if companies.iter().any(|(together, ..)| together.contains(&entity)) {
            continue;
        }
        let together = identity::cluster_without(connection, &entity, CALLED)?;
        if !identity::told_apart(connection, &together.iter().chain([&alone.to_owned()]).cloned().collect())?
        {
            companies.push((together, entity, item, there));
        }
    }
    let only = companies.iter().filter(|(.., there)| *there).count() == 1;
    let state = |there: bool| if there && only { "joined" } else { "proposed" };
    Ok(companies.into_iter().map(|(_, entity, item, there)| (entity, (state(there), item))).collect())
}

#[cfg(test)]
mod tests {
    use super::{HELD, tidy};
    use crate::{Clock, Store};

    /// A CRM brings a hundred thousand links, and each name is looked up among them.
    #[test]
    fn a_name_is_looked_up_by_an_index() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(&folder.path().join("fabula.db"), Clock::default()).unwrap();
        let plan = store.read(|db| {
            let mut statement = db.prepare(&format!("explain query plan {HELD}"))?;
            let lines = statement.query_map(["x", "y"], |row| row.get::<_, String>(3))?;
            Ok(lines.collect::<rusqlite::Result<Vec<_>>>()?)
        });
        let plan = plan.unwrap();
        assert_eq!(plan.iter().filter(|line| line.contains("USING")).count(), 2, "{plan:?}");
        assert!(!plan.iter().any(|line| line.starts_with("SCAN")), "{plan:?}");
    }

    #[test]
    fn a_name_is_one_however_it_is_written() {
        for same in ["Acme Pay", "ACME PAY, Inc.", "acme-pay", " Acme  Pay Pvt. Ltd. ", "Acme Pay S.A."] {
            assert_eq!(tidy(same), "acme pay", "{same}");
        }
        assert_eq!(tidy("Lake & Co"), "lake &");
        assert_eq!(tidy("Limited"), "limited", "a name of one word stays");
        for nobody in ["Self-employed", "Stealth Startup", "N/A", "-", "", "Freelance"] {
            assert_eq!(tidy(nobody), "", "{nobody}");
        }
    }
}
