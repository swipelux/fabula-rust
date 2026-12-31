//! Companies that an item gives by their name alone, as a profile on LinkedIn does.
//!
//! Such a name has a record of its own, with the key `name:<the name>`. While the records of one company alone, a CRM's or a billing
//! system's, call it so, the two are joined. When a second company goes by the name, or the record is gone, they only may be one. A person
//! can join or part them, as any two records. A name is no proof: what a company is to us holds back by it and opens nothing.

use std::collections::{BTreeMap, BTreeSet};

use fabula_protocol::Key;
use rusqlite::{Connection, Transaction};

use crate::identity::{self, Link};
use crate::{Clock, Config, Result, audience, store};

/// The kind of such a key.
pub const NAME: &str = "name";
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

/// Notes what a record calls its companies, and looks again whose names those are, and those it gave before.
pub(crate) fn told(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    item: &str,
    called: &BTreeSet<(String, String)>,
) -> Result<()> {
    let before = {
        let mut statement =
            tx.prepare_cached("select name, entity_id from company_name where item_id = ?1")?;
        let rows = statement.query_map([item], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<rusqlite::Result<BTreeSet<(String, String)>>>()?
    };
    for (name, entity) in before.difference(called) {
        tx.prepare_cached("delete from company_name where name = ?1 and entity_id = ?2 and item_id = ?3")?
            .execute([name, entity, item])?;
    }
    for (name, entity) in called.difference(&before) {
        tx.prepare_cached("insert into company_name (name, entity_id, item_id) values (?1, ?2, ?3)")?
            .execute([name, entity, item])?;
    }
    // Those it gave before too, though nothing changed: the record may have been gone in between.
    let names: BTreeSet<&String> = before.union(called).map(|(name, _)| name).collect();
    for name in names {
        settle(tx, config, clock, name)?;
    }
    Ok(())
}

/// Looks again whose the names are that a record gives, as it went or came back.
pub(crate) fn settle_of(tx: &Transaction<'_>, config: &Config, clock: &Clock, item: &str) -> Result<()> {
    let names = {
        let mut statement = tx.prepare_cached("select distinct name from company_name where item_id = ?1")?;
        let rows = statement.query_map([item], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<Vec<String>>>()?
    };
    for name in &names {
        settle(tx, config, clock, name)?;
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
        let mut statement =
            tx.prepare_cached("select value from entity_key where kind = ?1 and entity_id in (?2, ?3)")?;
        let rows = statement.query_map([NAME, both[0], both[1]], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<Vec<String>>>()?
    };
    for name in &names {
        settle(tx, config, clock, name)?;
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
        let mut statement = tx.prepare("select value from entity_key where kind = ?1")?;
        let rows = statement.query_map([NAME], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<Vec<String>>>()?
    };
    for name in &names {
        settle(tx, config, clock, name)?;
    }
    Ok(())
}

/// What a name is linked to. By each end on its own: asked for both at once SQLite would go through all links there are.
const HELD: &str = "select b, state from entity_link where a = ?1 and rule = ?2 and by = 'fabula'
     union all select a, state from entity_link where b = ?1 and rule = ?2 and by = 'fabula'";

/// Joins a name to the one company that goes by it. With each of several, and with one whose record is gone, it only may be one.
pub(crate) fn settle(tx: &Transaction<'_>, config: &Config, clock: &Clock, name: &str) -> Result<()> {
    let Some(alone) = identity::by_written_key(tx, &format!("{NAME}:{name}"))? else { return Ok(()) };
    let wanted = whose(tx, config, name, &alone)?;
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
        return Ok(());
    }
    // All of them are worked out before anything is decided for one, or it would be decided by what no longer holds.
    changed.insert(&alone);
    for one in &changed {
        identity::settle(tx, one)?;
    }
    for one in &changed {
        audience::decide_for_entity(tx, config, clock, one)?;
    }
    Ok(())
}

/// Each company that records call so, how it stands to the name, and a record that says it. None once a person said whose the name is, and
/// never one of which a person said that it is not.
fn whose<'a>(
    connection: &Connection,
    config: &Config,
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
         from company_name n join item i on i.id = n.item_id where n.name = ?1 order by 3 desc, 1, 2",
    )?;
    let rows = statement.query_map([name, &sources], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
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
