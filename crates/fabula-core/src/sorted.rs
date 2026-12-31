//! Which matters that are not for everyone a conversation holds, and that it was looked through for them. The rules of who may read it ask here.

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::{Clock, Config, Result, audience};

/// The step that sorts. A rule that asks for what it finds needs it.
pub const STEP: &str = "sort";
/// In a rule: whichever matter it is.
pub const ANY: &str = "*";
/// Who sorted it when no person did.
pub const BY_US: &str = "fabula";

/// What is known of an item.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Sorted {
    /// Somebody looked at it as it is now.
    pub done: bool,
    pub holds: BTreeSet<String>,
}

/// Keeps what an item holds, and decides anew who may read it.
pub fn keep(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    (item, rev): (&str, i64),
    by: &str,
    holds: &BTreeSet<String>,
) -> Result<()> {
    let said = "select by from item_sorted where item_id = ?1 and by <> ?2 and (rev = ?3 or exists (select 1 from item_matter where item_id = ?1))";
    let by_a_person: Option<String> =
        tx.prepare_cached(said)?.query_row(params![item, BY_US, rev], |row| row.get(0)).optional()?;
    if by == BY_US && by_a_person.is_some() {
        return Ok(());
    }
    tx.prepare_cached(
        "insert into item_sorted (item_id, rev, by, at) values (?1, ?2, ?3, ?4)
         on conflict (item_id) do update set rev = excluded.rev, by = excluded.by, at = excluded.at",
    )?
    .execute(params![item, rev, by, clock.stamp()])?;
    tx.prepare_cached("delete from item_matter where item_id = ?1")?.execute([item])?;
    for matter in holds {
        tx.prepare_cached("insert into item_matter (item_id, matter) values (?1, ?2)")?
            .execute([item, matter])?;
    }
    audience::decide(tx, config, clock, item)
}

/// How an item stands. What a person kept back stays so when the text changes; that it holds nothing is said only of the text that was read.
pub(crate) fn of(connection: &Connection, item: &str) -> Result<Sorted> {
    let sql = "select o.rev = i.rev, o.by <> ?2 from item_sorted o join item i on i.id = o.item_id where o.item_id = ?1";
    let held: Option<(bool, bool)> = connection
        .prepare_cached(sql)?
        .query_row([item, BY_US], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((is_of_now, by_a_person)) = held else { return Ok(Sorted::default()) };
    let mut statement = connection.prepare_cached("select matter from item_matter where item_id = ?1")?;
    let holds: BTreeSet<String> =
        statement.query_map([item], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
    let stands = is_of_now || by_a_person && !holds.is_empty();
    Ok(if stands { Sorted { done: true, holds } } else { Sorted::default() })
}
