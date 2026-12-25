//! What was said, what happened and what was decided.

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::Value;

use crate::evidence::{self, Evidence};
use crate::{Clock, Result, id};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimKind {
    /// A model read it. Every piece of its evidence is a quote that code found.
    Said,
    /// Code made it from a system of record.
    Happened,
    /// A person or an agent stated it.
    Decided,
}

impl ClaimKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Said => "said",
            Self::Happened => "happened",
            Self::Decided => "decided",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Claim {
    pub kind: ClaimKind,
    /// What it answers: a question of a pack, or a word a module owns.
    pub topic: String,
    pub entity: Option<String>,
    pub value: Value,
    pub side: Option<String>,
    pub at: Option<String>,
    pub by: String,
    pub evidence: Vec<Evidence>,
}

/// Writes a claim and gives its id. The same claim from the same evidence is the same row, so a second reading that says the
/// same changes nothing.
pub fn write(tx: &Transaction<'_>, clock: &Clock, claim: &Claim) -> Result<String> {
    let value = claim.value.to_string();
    let first = claim.evidence.first();
    let place = first.map(|one| format!("{}:{:?}", one.item, one.quote.as_ref().map(|quote| &quote.words)));
    let entity = claim.entity.as_deref().unwrap_or_default();
    let id = id::make(
        "claim",
        &[claim.kind.as_str(), &claim.topic, entity, &value, &place.unwrap_or_default(), &claim.by],
    );
    tx.execute(
        "insert into claim (id, kind, topic, entity_id, value, side, at, by, state, made_at)
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'current', ?9)
         on conflict (id) do update set state = 'current', why = null, side = excluded.side, at = excluded.at",
        params![
            id,
            claim.kind.as_str(),
            claim.topic,
            claim.entity,
            value,
            claim.side,
            claim.at,
            claim.by,
            clock.stamp()
        ],
    )?;
    match claim.kind {
        ClaimKind::Said => evidence::rest_model_words_on(tx, &id, &claim.evidence)?,
        ClaimKind::Happened | ClaimKind::Decided => evidence::rest_on(tx, &id, &claim.evidence)?,
    }
    Ok(id)
}

/// Marks as replaced what `by` once made from this item and did not make again.
pub fn replace(
    tx: &Transaction<'_>,
    item: &str,
    by: &str,
    topics: &[String],
    kept: &[String],
) -> Result<usize> {
    Ok(tx.execute(
        "update claim set state = 'replaced', why = 'read again'
         where by = ?2 and state = 'current'
           and topic in (select value from json_each(?3))
           and id not in (select value from json_each(?4))
           and exists (select 1 from evidence e where e.thing_id = claim.id and e.item_id = ?1)",
        params![item, by, serde_json::to_string(topics)?, serde_json::to_string(kept)?],
    )?)
}

/// Takes a claim out of every reader's sight, with why. It stays stored.
pub fn withdraw(tx: &Transaction<'_>, id: &str, why: &str) -> Result<bool> {
    Ok(tx.execute(
        "update claim set state = 'withdrawn', why = ?2 where id = ?1 and state = 'current'",
        [id, why],
    )? > 0)
}

/// Who made a claim.
pub fn author(connection: &Connection, id: &str) -> Result<Option<String>> {
    Ok(connection.query_row("select by from claim where id = ?1", [id], |row| row.get(0)).optional()?)
}
