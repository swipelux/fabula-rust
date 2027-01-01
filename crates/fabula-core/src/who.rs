//! Who is asking, and what they may read.

use jiff::SignedDuration;
use rusqlite::{Connection, OptionalExtension, Transaction};

use crate::{Clock, Config, Error, Result, id};

/// A person or an agent of the config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    pub name: String,
    /// The mail address source lists are held against: a person's own, or that of whom an agent acts for.
    pub email: Option<String>,
    /// Names whose audiences they read: their own, or that of whom an agent acts for.
    pub(crate) as_name: String,
    /// Reads no more than these audiences, whatever else they are in.
    only: Option<Vec<String>>,
    /// Those who will see the answer too.
    beside: Vec<Self>,
}

impl Who {
    pub fn named(config: &Config, name: &str) -> Result<Self> {
        let as_name = match config.agents.get(name) {
            Some(agent) => agent.acts_for.clone().unwrap_or_else(|| name.to_owned()),
            None => name.to_owned(),
        };
        let person = config.people.get(&as_name);
        if person.is_none() && !config.agents.contains_key(name) {
            return Err(Error::refused(format!("nobody is called `{name}` in the config")));
        }
        Ok(Self {
            name: name.to_owned(),
            email: person.and_then(|person| person.email.clone()),
            as_name,
            only: None,
            beside: Vec::new(),
        })
    }

    /// The person of the config whom these keys are of: a mail address, or an id in another system such as `slack:U0123`.
    pub fn of_keys(config: &Config, email: Option<&str>, key: &str) -> Option<Self> {
        let email = email.map(|email| email.trim().to_lowercase());
        let is = |person: &crate::config::Person| {
            person.keys.iter().any(|held| held == key) || (email.is_some() && person.email == email)
        };
        let (name, _) = config.people.iter().find(|(_, person)| is(person))?;
        Self::named(config, name).ok()
    }

    /// The same one, reading only what each of the others may read as well: for an answer they will all see.
    #[must_use]
    pub fn beside(&self, others: &[Self]) -> Self {
        Self { beside: [&self.beside, others].concat(), ..self.clone() }
    }

    /// The same one, reading only what these audiences may: for a model that looks things up for them and may not see it all.
    #[must_use]
    pub fn within(&self, audiences: &[String]) -> Self {
        // Said twice, it narrows twice: it never gives back what was taken before.
        let still = |audience: &&String| self.only.as_ref().is_none_or(|only| only.contains(audience));
        let only = audiences.iter().filter(still).cloned().collect();
        Self { only: Some(only), ..self.clone() }
    }

    /// Whom a key of theirs reads as. Another person who gets the name, and an agent that is given to another, are others.
    fn holder(&self) -> String {
        format!("{} {}", self.as_name, self.email.as_deref().unwrap_or("-"))
    }

    /// Whether they are in an audience of the config.
    pub fn is_in(&self, config: &Config, audience: &str) -> bool {
        config.audiences().get(audience).is_some_and(|members| members.contains(&self.as_name))
    }

    /// The audiences they are in.
    pub fn audiences(&self, connection: &Connection) -> Result<Vec<i64>> {
        let sql = "select id from audience where exists (
                       select 1 from json_each(audience.members)
                       where value = case when from_source = 1 then ?1 else ?2 end)
                   and (?3 is null or case when from_source = 1 then 'lists' else name end in (select value from json_each(?3)))";
        let only = self.only.as_ref().map(serde_json::to_string).transpose()?;
        let listed_as = self.email.clone().unwrap_or_else(|| format!("person:{}", self.as_name));
        let mut statement = connection.prepare_cached(sql)?;
        let found = statement.query_map((&listed_as, &self.as_name, only), |row| row.get(0))?;
        let mut found = found.collect::<rusqlite::Result<Vec<i64>>>()?;
        for other in &self.beside {
            let theirs = other.audiences(connection)?;
            found.retain(|audience| theirs.contains(audience));
        }
        Ok(found)
    }
}

/// Makes a key for someone. It is told once; the database keeps its hash.
pub fn make_key(tx: &Transaction<'_>, clock: &Clock, who: &Who) -> Result<String> {
    let secret: String = tx.query_row("select lower(hex(randomblob(24)))", [], |row| row.get(0))?;
    let key = format!("fab_{secret}");
    tx.execute(
        "insert into access_key (hash, who, made_at, holder) values (?1, ?2, ?3, ?4)",
        (id::hash_bytes(key.as_bytes()), &who.name, clock.stamp(), who.holder()),
    )?;
    Ok(key)
}

/// What a browser in which somebody signed in begins its key with. No program sends one, so it opens nothing but the page.
pub const SIGNED_IN: &str = "ses_";

/// Makes a key for the browser in which someone signed in. It ends by itself after these days, and with all keys of theirs.
pub fn make_session(tx: &Transaction<'_>, clock: &Clock, who: &Who, days: u32) -> Result<String> {
    tx.execute("delete from access_key where ends_at <= ?1", [clock.stamp()])?;
    let secret: String = tx.query_row("select lower(hex(randomblob(32)))", [], |row| row.get(0))?;
    let key = format!("{SIGNED_IN}{secret}");
    let ends = clock.stamp_in(SignedDuration::from_hours(i64::from(days) * 24));
    tx.execute(
        "insert into access_key (hash, who, made_at, holder, ends_at) values (?1, ?2, ?3, ?4, ?5)",
        (id::hash_bytes(key.as_bytes()), &who.name, clock.stamp(), who.holder(), ends),
    )?;
    Ok(key)
}

/// Ends this one key.
pub fn end_key(tx: &Transaction<'_>, key: &str) -> Result<usize> {
    Ok(tx.execute("delete from access_key where hash = ?1", [id::hash_bytes(key.as_bytes())])?)
}

/// Whose keys there are, and when each was made. What a key is, only its hash is kept of.
pub fn keys(connection: &Connection) -> Result<Vec<(String, String)>> {
    let mut statement = connection.prepare("select who, made_at from access_key order by who, made_at")?;
    let keys = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(keys.collect::<rusqlite::Result<_>>()?)
}

/// Takes back every key of a name. Says how many.
pub fn revoke_keys(tx: &Transaction<'_>, name: &str) -> Result<usize> {
    Ok(tx.execute("delete from access_key where who = ?1", [name])?)
}

/// Takes back every key there is: in a copy that is had back, one that was taken back since would open again.
pub fn revoke_all_keys(connection: &Connection) -> Result<usize> {
    Ok(connection.execute("delete from access_key", [])?)
}

/// Whose key this is. None for a key nobody holds or that has ended, of someone no longer in the config, or made for another than the name is of now.
pub fn by_key(connection: &Connection, config: &Config, clock: &Clock, key: &str) -> Result<Option<Who>> {
    let hash = id::hash_bytes(key.as_bytes());
    let found: Option<(String, Option<String>)> = connection
        .query_row(
            "select who, holder from access_key where hash = ?1 and (ends_at is null or ends_at > ?2)",
            [hash, clock.stamp()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((name, holder)) = found else { return Ok(None) };
    Ok(Who::named(config, &name).ok().filter(|who| holder == Some(who.holder())))
}
