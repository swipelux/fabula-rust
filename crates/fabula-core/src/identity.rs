//! Who is who: records found by their keys, and records joined to each other.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use fabula_protocol::{Key, Organisation};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::config::Gone;
pub use crate::names::{give, room};
use crate::{Clock, Config, Error, Result, audience, id, names, store};

/// Mail providers anyone can have an address at. Such a domain says nothing about a company.
const SHARED: &[&str] = &[
    "126.com",
    "163.com",
    "aol.com",
    "fastmail.com",
    "gmail.com",
    "gmx.com",
    "gmx.de",
    "gmx.net",
    "googlemail.com",
    "hey.com",
    "hotmail.com",
    "icloud.com",
    "live.com",
    "mac.com",
    "mail.com",
    "mail.ru",
    "me.com",
    "msn.com",
    "outlook.com",
    "pm.me",
    "proton.me",
    "protonmail.com",
    "qq.com",
    "web.de",
    "yahoo.com",
    "yandex.com",
    "yandex.ru",
    "ymail.com",
    "zoho.com",
];

/// Places where many companies have a page or a shop. A record that gives one as its site says nothing of whose it is.
const SITES: &[&str] = &[
    "airbnb.com",
    "behance.net",
    "bigcartel.com",
    "blogspot.com",
    "booking.com",
    "bsky.app",
    "business.site",
    "carrd.co",
    "crunchbase.com",
    "deliveroo.com",
    "doordash.com",
    "eatbu.com",
    "etsy.com",
    "eventbrite.com",
    "facebook.com",
    "fb.com",
    "fiverr.com",
    "github.com",
    "goo.gl",
    "instagram.com",
    "linkedin.com",
    "linktr.ee",
    "medium.com",
    "myshopify.com",
    "notion.site",
    "notion.so",
    "patreon.com",
    "pinterest.com",
    "producthunt.com",
    "squarespace.com",
    "substack.com",
    "t.me",
    "threads.com",
    "threads.net",
    "tiktok.com",
    "tripadvisor.com",
    "trustpilot.com",
    "tumblr.com",
    "twitter.com",
    "ubereats.com",
    "upwork.com",
    "vimeo.com",
    "vk.com",
    "wa.me",
    "webflow.io",
    "weebly.com",
    "wellfound.com",
    "wixsite.com",
    "wolt.com",
    "wordpress.com",
    "x.com",
    "yelp.com",
    "youtube.com",
];

/// Companies one may well do business with, that others have pages at too: `google.com` is Google, `sites.google.com/view/x` is not.
const HOSTS: &[&str] = &["amazon.com", "apple.com", "google.com"];

/// The host of a domain or of the address of a site, in the one form of the letters that every system understands, and whether anything
/// comes after it.
fn host_of(written: &str) -> Option<(String, bool)> {
    let written = written.trim().to_lowercase();
    let bare = written.split_once("://").map_or(written.as_str(), |(_, rest)| rest);
    let (host, rest) = bare.find(['/', '?', '#']).map_or((bare, ""), |place| bare.split_at(place));
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let host = host.split_once(':').map_or(host, |(host, _)| host).trim_end_matches('.');
    Some((idna::domain_to_ascii(host).ok()?, rest.trim_matches('/').len() > 1))
}

/// The part of a domain that someone registered, from a domain or the address of a site. None when it is neither.
fn registered(written: &str) -> Option<String> {
    let (host, _) = host_of(written)?;
    Some(std::str::from_utf8(psl::domain(host.as_bytes())?.as_bytes()).ok()?.to_owned())
}

fn is_shared(config: &Config, domain: &str) -> bool {
    SHARED.contains(&domain)
        || domain.starts_with("yahoo.")
        || domain.starts_with("hotmail.")
        || config.company.shared_domains.iter().any(|one| one == domain)
}

/// The company behind a mail address: the part of its domain that someone registered. None for a shared provider.
pub fn company_domain(config: &Config, email: &str) -> Option<String> {
    let domain = registered(email.rsplit_once('@')?.1)?;
    (!is_shared(config, &domain)).then_some(domain)
}

/// The company behind a domain or a site as a record or a person writes it. None when it is no domain, or one of many companies.
pub fn site_domain(config: &Config, written: &str) -> Option<String> {
    let domain = registered(written)?;
    let (host, has_path) = host_of(written)?;
    let is_page = HOSTS.contains(&&*domain) && (has_path || host.trim_start_matches("www.") != domain);
    (!is_page && !is_shared(config, &domain) && !SITES.contains(&&*domain)).then_some(domain)
}

/// Whether these keys are of one of our own people.
pub fn is_us(config: &Config, keys: &[Key]) -> bool {
    let own_domain = |email: &str| {
        let host = email.rsplit_once('@').map(|(_, host)| host);
        host.is_some_and(|host| {
            config.company.domains.iter().any(|own| host == own || host.ends_with(&format!(".{own}")))
        })
    };
    keys.iter().map(tidy).any(|key| {
        let listed = config.people.values().any(|person| {
            (key.kind == "email"
                && (person.email.as_deref() == Some(&*key.value) || person.is_also(&key.value)))
                || person.keys.contains(&format!("{}:{}", key.kind, key.value))
        });
        listed || (key.kind == "email" && own_domain(&key.value))
    })
}

/// A key in the one form it is held in.
pub fn tidy(key: &Key) -> Key {
    let value = key.value.trim();
    let value = match key.kind.as_str() {
        "email" => value.to_lowercase(),
        // The same as of a mail address, so that a company is one however it is written. Empty when it is no domain.
        "domain" => registered(value).unwrap_or_default(),
        names::NAME => names::tidy(value),
        _ => value.to_owned(),
    };
    Key { kind: key.kind.clone(), value }
}

/// The record these keys belong to. Each key has a record of its own, made if there is none. Keys one item gives together are one
/// party's, so their records are joined. That stays when the item is gone: a person can tell them apart.
pub fn find_or_make(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    kind: &str,
    keys: &[Key],
    item: &str,
) -> Result<Option<String>> {
    let keys: BTreeSet<Key> = keys.iter().map(tidy).filter(|key| !key.value.is_empty()).collect();
    // One that was deleted before we came to read it says nothing any more.
    let gone = "select gone_at is not null, source from item where id = ?1";
    let gone = tx.prepare_cached(gone)?.query_row([item], |row| Ok((row.get(0)?, row.get(1)?))).optional()?;
    let is_gone = gone.is_some_and(|(gone, source): (bool, String)| {
        gone && config.sources.get(&source).is_none_or(|one| one.gone == Gone::Hide)
    });
    let mut records = BTreeSet::new();
    for key in &keys {
        match holder(tx, key)? {
            Some(entity) if entity_kind(tx, &entity)?.as_deref() == Some(kind) => {
                records.insert(entity);
            }
            Some(_) => {}
            None => {
                records.insert(make(tx, clock, kind, key)?);
            }
        }
    }
    let mut records = records.into_iter();
    let first = records.next();
    if let Some(first) = &first {
        for other in records.filter(|_| !is_gone) {
            if link_state(tx, first, &other)?.as_deref() != Some("joined") {
                let link = Link { rule: "one item gives both keys", by: "fabula", item: Some(item) };
                join(tx, config, clock, first, &other, &link)?;
            }
        }
        let is_domain = |key: &Key| key.kind == "domain";
        if !is_gone && kind == "organisation" && keys.iter().any(is_domain) && !keys.iter().all(is_domain) {
            domain_is_known(tx, config, clock, first)?;
        }
    }
    Ok(first)
}

fn link_state(connection: &Connection, a: &str, b: &str) -> Result<Option<String>> {
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    Ok(connection
        .prepare_cached("select state from entity_link where a = ?1 and b = ?2")?
        .query_row([a, b], |row| row.get(0))
        .optional()?)
}

fn holder(connection: &Connection, key: &Key) -> Result<Option<String>> {
    Ok(connection
        .prepare_cached("select entity_id from entity_key where kind = ?1 and value = ?2")?
        .query_row((&key.kind, &key.value), |row| row.get(0))
        .optional()?)
}

fn entity_kind(connection: &Connection, entity: &str) -> Result<Option<String>> {
    Ok(connection
        .prepare_cached("select kind from entity where id = ?1")?
        .query_row([entity], |row| row.get(0))
        .optional()?)
}

/// A new record. Its id is made with a secret of this database, so that nobody can work out the id of an address they guess and
/// ask whether it is known.
fn make(tx: &Transaction<'_>, clock: &Clock, kind: &str, key: &Key) -> Result<String> {
    let secret = match store::get(tx, "entity_secret")? {
        Some(secret) => secret,
        None => {
            let secret: String = tx.query_row("select lower(hex(randomblob(16)))", [], |row| row.get(0))?;
            store::set(tx, "entity_secret", &secret)?;
            secret
        }
    };
    let id = id::make("ent", &[&secret, kind, &key.kind, &key.value]);
    tx.prepare_cached("insert into entity (id, kind, canonical_id, made_at) values (?1, ?2, ?1, ?3)")?
        .execute((&id, kind, clock.stamp()))?;
    tx.prepare_cached("insert into entity_key (kind, value, entity_id) values (?1, ?2, ?3)")?
        .execute((&key.kind, &key.value, &id))?;
    Ok(id)
}

/// Why two records are held to be one.
#[derive(Clone, Copy, Debug)]
pub struct Link<'a> {
    pub rule: &'a str,
    pub by: &'a str,
    pub item: Option<&'a str>,
}

/// Joins two records, unless a person said they are apart. Says whether they are now one.
pub fn join(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    a: &str,
    b: &str,
    link: &Link<'_>,
) -> Result<bool> {
    if a == b {
        return Ok(true);
    }
    let kinds = (entity_kind(tx, a)?, entity_kind(tx, b)?);
    if kinds.0.is_none() || kinds.0 != kinds.1 {
        return Err(Error::refused("both must be entities of one kind".to_owned()));
    }
    let mut together = cluster(tx, a)?;
    together.extend(cluster(tx, b)?);
    let by_person = link.by != "fabula";
    if !by_person && told_apart(tx, &together)? {
        set_link(tx, clock, a, b, "proposed", link)?;
        // An item says one thing and a person another: labels then count for both, the narrower way.
        audience::decide_for_entity(tx, config, clock, a)?;
        return Ok(false);
    }
    if by_person {
        for (one, other) in [(a, b), (b, a)] {
            if names::is_anothers(tx, one, &cluster_without(tx, other, names::CALLED)?)? {
                let what = "a name or a channel is of one company, and this one has another by somebody's word; part them first, or the two companies would be one";
                return Err(Error::refused(what));
            }
        }
    }
    set_link(tx, clock, a, b, "joined", link)?;
    settle(tx, a)?;
    if by_person {
        names::settle_these(tx, config, clock, [a, b])?;
    }
    audience::decide_for_entity(tx, config, clock, a)?;
    Ok(true)
}

/// Pairs that may be one, that have not the same labels, and why nobody knows. Without those that only have a name in common: there may be
/// hundreds, and nobody has to say anything of them.
pub fn unsure_pairs(connection: &Connection, most: usize) -> Result<Vec<(String, String, &'static str)>> {
    const LABELS: &str = "(select group_concat(label) from (select distinct l.label from entity e
         join entity same on same.canonical_id = e.canonical_id join entity_label l on l.entity_id = same.id
         where e.id = ? order by 1))";
    let sql = format!(
        "select k.a, k.b, k.rule = ?2 from entity_link k where k.state = 'proposed' and k.rule <> ?3 and {} is not {} limit ?1",
        LABELS.replace('?', "k.a"),
        LABELS.replace('?', "k.b")
    );
    let mut statement = connection.prepare(&sql)?;
    let pairs = statement.query_map(params![most, BY_ADDRESS, names::CALLED], |row| {
        let by_address: bool = row.get(2)?;
        let against = "an item shows it, against what a person said of others";
        Ok((row.get(0)?, row.get(1)?, if by_address { BY_ADDRESS } else { against }))
    })?;
    Ok(pairs.collect::<rusqlite::Result<_>>()?)
}

/// Says two records are not one, and takes back the join between them if there was one. Nothing else moves: each record still
/// has all that it came with. Refused when they are one by way of others too: which of those joins is wrong, only a person knows.
pub fn part(tx: &Transaction<'_>, config: &Config, clock: &Clock, a: &str, b: &str, by: &str) -> Result<()> {
    set_link(tx, clock, a, b, "apart", &Link { rule: "told apart", by, item: None })?;
    let way = way_between(tx, a, b)?;
    if way.len() > 2 {
        let pairs = way.windows(2).map(|pair| format!("{} and {}", pair[0], pair[1]));
        let pairs = pairs.collect::<Vec<_>>().join(", or ");
        return Err(Error::refused(format!(
            "they are also one by way of others; part one of these first: {pairs}"
        )));
    }
    settle_both(tx, config, clock, a, b)
}

/// A person's word on whether two records are one. None takes it back: then it is as Fabula held it before.
pub fn say(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    (a, b): (&str, &str),
    one: Option<bool>,
    by: &str,
) -> Result<()> {
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    let Some(one) = one else { return unsay(tx, config, clock, a, b) };
    if a == b || entity_kind(tx, a)?.is_none() || entity_kind(tx, a)? != entity_kind(tx, b)? {
        return Err(Error::refused("give two different ones, both companies or both people"));
    }
    // What a person said before is no longer as Fabula held it.
    tx.execute(
        "insert into link_before (a, b, state, rule, item_id, at)
         select ?1, ?2, k.state, k.rule, k.item_id, k.at from (select 1) left join entity_link k on k.a = ?1 and k.b = ?2
         where k.by is null or k.by = 'fabula' on conflict (a, b) do nothing",
        [a, b],
    )?;
    if one {
        join(tx, config, clock, a, b, &Link { rule: "said so", by, item: None }).map(|_| ())
    } else {
        part(tx, config, clock, a, b, by)
    }
}

fn unsay(tx: &Transaction<'_>, config: &Config, clock: &Clock, a: &str, b: &str) -> Result<()> {
    let known = tx.execute("delete from entity_link where a = ?1 and b = ?2 and by <> 'fabula'", [a, b])?;
    if known == 0 {
        return Err(Error::refused("nobody has said anything of these two"));
    }
    tx.execute(
        "insert into entity_link (a, b, state, rule, by, item_id, at)
         select a, b, state, rule, 'fabula', item_id, at from link_before where a = ?1 and b = ?2 and state is not null",
        [a, b],
    )?;
    tx.execute("delete from link_before where a = ?1 and b = ?2", [a, b])?;
    settle_both(tx, config, clock, a, b)
}

/// After something changed between two. Both are worked out before anything is decided for either, or the first would still be taken for the other.
fn settle_both(tx: &Transaction<'_>, config: &Config, clock: &Clock, a: &str, b: &str) -> Result<()> {
    settle(tx, a)?;
    settle(tx, b)?;
    names::settle_these(tx, config, clock, [a, b])?;
    audience::decide_for_entity(tx, config, clock, a)?;
    audience::decide_for_entity(tx, config, clock, b)
}

/// The records by which two are joined, both ends too. Empty when they are not.
fn way_between(connection: &Connection, a: &str, b: &str) -> Result<Vec<String>> {
    let mut from: BTreeMap<String, String> = BTreeMap::new();
    let mut open = VecDeque::from([a.to_owned()]);
    while let Some(next) = open.pop_front() {
        if next == b {
            let mut way = vec![next];
            while let Some(before) = way.last().and_then(|last| from.get(last)) {
                way.push(before.clone());
            }
            return Ok(way);
        }
        for near in joined_to(connection, &next, "")? {
            if near != a && !from.contains_key(&near) {
                from.insert(near.clone(), next.clone());
                open.push_back(near);
            }
        }
    }
    Ok(Vec::new())
}

pub(crate) fn set_link(
    tx: &Transaction<'_>,
    clock: &Clock,
    a: &str,
    b: &str,
    state: &str,
    link: &Link<'_>,
) -> Result<()> {
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    // What a person said stands until a person says otherwise.
    tx.execute(
        "insert into entity_link (a, b, state, rule, by, item_id, at) values (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         on conflict (a, b) do update set state = excluded.state, rule = excluded.rule, by = excluded.by,
             item_id = excluded.item_id, at = excluded.at
         where entity_link.by = 'fabula' or excluded.by <> 'fabula'",
        params![a, b, state, link.rule, link.by, link.item, clock.stamp()],
    )?;
    if link.by == "fabula" {
        // Under a person's word it is kept for when they take that back.
        tx.execute(
            "update link_before set state = ?3, rule = ?4, item_id = ?5, at = ?6 where a = ?1 and b = ?2",
            params![a, b, state, link.rule, link.item, clock.stamp()],
        )?;
    }
    Ok(())
}

/// The records that a link joins to this one, but for the links of one rule.
fn joined_to(connection: &Connection, entity: &str, but: &str) -> Result<Vec<String>> {
    let mut statement = connection.prepare_cached(
        "select b from entity_link where a = ?1 and state = 'joined' and rule <> ?2
         union select a from entity_link where b = ?1 and state = 'joined' and rule <> ?2",
    )?;
    let near = statement.query_map([entity, but], |row| row.get(0))?;
    Ok(near.collect::<rusqlite::Result<_>>()?)
}

/// Every record joined to this one, itself too.
fn cluster(connection: &Connection, entity: &str) -> Result<BTreeSet<String>> {
    cluster_without(connection, entity, "")
}

/// The same, as it were without the links of one rule.
pub(crate) fn cluster_without(connection: &Connection, entity: &str, rule: &str) -> Result<BTreeSet<String>> {
    let mut found = BTreeSet::from([entity.to_owned()]);
    let mut open = VecDeque::from([entity.to_owned()]);
    while let Some(next) = open.pop_front() {
        let near = joined_to(connection, &next, rule)?;
        open.extend(near.into_iter().filter(|one| found.insert(one.clone())));
    }
    Ok(found)
}

/// Takes back a link that nobody but Fabula made. Afterwards work out which record stands for each, and decide for both.
pub(crate) fn unlink(tx: &Transaction<'_>, a: &str, b: &str) -> Result<()> {
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    tx.execute("delete from entity_link where a = ?1 and b = ?2 and by = 'fabula'", [a, b])?;
    tx.execute("update link_before set state = null where a = ?1 and b = ?2", [a, b])?;
    Ok(())
}

/// Whether a person said of any two of these that they are not one.
pub(crate) fn told_apart(connection: &Connection, cluster: &BTreeSet<String>) -> Result<bool> {
    let list = serde_json::to_string(cluster)?;
    Ok(connection.query_row(
        "select exists (select 1 from entity_link where state = 'apart'
             and a in (select value from json_each(?1)) and b in (select value from json_each(?1)))",
        [list],
        |row| row.get(0),
    )?)
}

/// Works out again which record stands for a cluster: the one made first. One that is only a name or a room may go to another company one day, so
/// it stands for a company only when there is nothing else.
pub(crate) fn settle(tx: &Transaction<'_>, entity: &str) -> Result<()> {
    tx.execute(
        "with cluster as (select value as id from json_each(?1))
         update entity set canonical_id =
             (select e.id from entity e join cluster on cluster.id = e.id
              order by exists (select 1 from entity_key k where k.entity_id = e.id and k.kind in ('name', 'room')), e.made_at, e.id limit 1)
         where id in (select id from cluster)",
        [serde_json::to_string(&cluster(tx, entity)?)?],
    )?;
    Ok(())
}

/// Puts a label on an entity, or keeps it there. `by` is who says so, with the item that says it if one does.
pub fn label(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    entity: &str,
    label: &str,
    by: (&str, Option<&str>),
) -> Result<()> {
    // A record may have been deleted before it was worked through.
    let sure = by.1.map_or(Ok(true), |item| audience::gives_sure_labels(tx, item))?;
    let new = tx.execute(
        "insert into entity_label (entity_id, label, by, item_id, at, sure) values (?1, ?2, ?3, ?4, ?5, ?6)
         on conflict do update set sure = excluded.sure where sure <> excluded.sure",
        params![entity, label, by.0, by.1, clock.stamp(), sure],
    )?;
    if new > 0 {
        audience::decide_for_entity(tx, config, clock, entity)?;
    }
    Ok(())
}

/// Takes a label off that `by` put on.
pub fn unlabel(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    entity: &str,
    label: &str,
    by: &str,
) -> Result<()> {
    let gone = tx.execute(
        "delete from entity_label where entity_id = ?1 and label = ?2 and by = ?3",
        [entity, label, by],
    )?;
    if gone > 0 {
        audience::decide_for_entity(tx, config, clock, entity)?;
    }
    Ok(())
}

struct StoredParty {
    ord: i64,
    kind: String,
    name: Option<String>,
    keys: Vec<Key>,
    organisation: Option<Organisation>,
}

/// Ties an item's parties to people and organisations, and says whose side each is on.
pub(crate) fn tie(tx: &Transaction<'_>, config: &Config, clock: &Clock, item: &str) -> Result<()> {
    tx.execute("delete from entity_seen where item_id = ?1", [item])?;
    let is_record: bool = tx
        .prepare_cached("select exists (select 1 from document where item_id = ?1 and kind = 'record')")?
        .query_row([item], |row| row.get(0))?;
    let mut called = BTreeSet::new();
    for party in parties(tx, item)? {
        let us = is_us(config, &party.keys);
        // A handle alone does not say where someone works: a colleague may not be listed with it.
        let placed = party.organisation.is_some() || party.keys.iter().any(|key| key.kind == "email");
        let side = match (party.kind.as_str(), us, placed) {
            ("bot", ..) => "bot",
            (_, true, _) => "us",
            (_, false, true) => "them",
            (_, false, false) => "unknown",
        };
        let (mut person, mut organisation) = (None, None);
        if party.kind == "person" {
            person = find_or_make(tx, config, clock, "person", &party.keys, item)?;
            see(tx, item, person.as_deref(), party.name.as_deref(), &party.keys)?;
            organisation = organisation_of(tx, config, clock, item, &party, us)?;
            if is_record && let Some(organisation) = &organisation {
                called.extend(called_by(&party, organisation));
            }
        }
        tx.execute(
            "update party set side = ?3, person_id = ?4, organisation_id = ?5 where item_id = ?1 and ord = ?2",
            params![item, party.ord, side, person, organisation],
        )?;
    }
    names::told(tx, config, clock, item, &called)?;
    names::said_in(tx, config, clock, item)
}

/// What a record calls the company of a party that it gives by more than the name, and the rooms it says are that company's.
fn called_by(party: &StoredParty, organisation: &str) -> Vec<names::Called> {
    let Some(stated) = &party.organisation else { return Vec::new() };
    let of = |kind: &str, value: String| (kind.to_owned(), value, organisation.to_owned());
    let rooms = stated.keys.iter().filter(|key| key.kind == names::ROOM).map(tidy);
    let mut called: Vec<names::Called> =
        rooms.filter(|key| !key.value.is_empty()).map(|key| of(names::ROOM, key.value)).collect();
    let name = stated.name.as_deref().map(names::tidy).unwrap_or_default();
    if !name.is_empty() && stated.keys.iter().any(|key| key.kind != names::ROOM) {
        called.push(of(names::NAME, name));
    }
    called
}

fn organisation_of(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    item: &str,
    party: &StoredParty,
    us: bool,
) -> Result<Option<String>> {
    if us {
        return Ok(None);
    }
    let mut stated = party.organisation.clone().unwrap_or_default();
    // A room is a record's word of a company, and no key it goes by: `names::told` has it.
    stated.keys.retain(|key| {
        key.kind != names::ROOM && (key.kind != "domain" || site_domain(config, &key.value).is_some())
    });
    let emails = party.keys.iter().filter(|key| key.kind == "email");
    let domains = emails.filter_map(|key| company_domain(config, &key.value)).map(Key::domain);
    if stated.keys.is_empty() {
        let mut keys: Vec<Key> = domains.collect();
        let by_name = names::key(config, stated.name.as_deref()).filter(|_| keys.is_empty());
        keys.extend(by_name.clone());
        let found = find_or_make(tx, config, clock, "organisation", &keys, item)?;
        see(tx, item, found.as_deref(), stated.name.as_deref(), &keys)?;
        if let Some(name) = by_name {
            names::settle(tx, config, clock, names::NAME, &name.value)?;
        }
        return Ok(found);
    }
    // The item says which company it is. That someone of it has an address elsewhere, as an adviser has, does not make the two one.
    let found = find_or_make(tx, config, clock, "organisation", &stated.keys, item)?;
    see(tx, item, found.as_deref(), stated.name.as_deref(), &stated.keys)?;
    if let Some(company) = &found {
        let known: Vec<Key> = stated.keys.iter().map(tidy).collect();
        for domain in domains.filter(|domain| !known.contains(domain)) {
            propose_domain(tx, config, clock, company, &domain, item)?;
        }
        join_spelled(tx, config, clock, company)?;
    }
    Ok(found)
}

/// Why a company and a domain may be one: so far only an address of someone of that company says it.
const BY_ADDRESS: &str = "someone of the one has an address of the other";

/// Of a company that no domain is known of, the domain of its people is likely its own. A person can say so, or the domain itself does.
fn propose_domain(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    company: &str,
    domain: &Key,
    item: &str,
) -> Result<()> {
    let known = cluster(tx, company)?;
    let has_domain = "select exists (select 1 from entity_key where kind = 'domain'
         and entity_id in (select value from json_each(?1)))";
    if tx.prepare_cached(has_domain)?.query_row([serde_json::to_string(&known)?], |row| row.get(0))? {
        return Ok(());
    }
    let link = Link { rule: BY_ADDRESS, by: "fabula", item: Some(item) };
    let other = match holder(tx, &tidy(domain))? {
        Some(entity) => entity,
        None => make(tx, clock, "organisation", &tidy(domain))?,
    };
    if entity_kind(tx, &other)?.as_deref() == Some("organisation")
        && link_state(tx, company, &other)?.is_none()
    {
        set_link(tx, clock, company, &other, "proposed", &link)?;
        audience::decide_for_entity(tx, config, clock, company)?;
    }
    Ok(())
}

/// Why a company and a domain are one, though no record gives the company that domain.
const SPELLED: &str = "its people have addresses at a domain that spells its name";
/// A shorter name is spelled by chance.
const LEAST_SPELLED: usize = 4;

/// Whether a domain is a company's name written in one word: `lakepay.io` or `lake-pay.com` of Lake Pay, Inc.
fn spells(name: &str, domain: &str) -> bool {
    let plain = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let name = plain(&names::tidy(name));
    let host = domain.split('.').next().unwrap_or_default();
    name.chars().count() >= LEAST_SPELLED && (name == plain(host) || name == plain(domain))
}

/// Joins a company with the domain that its people write from, when that spells the company's name in a record. Two things show it then, each on its
/// own, and nobody has to say so.
fn join_spelled(tx: &Transaction<'_>, config: &Config, clock: &Clock, company: &str) -> Result<()> {
    let known = serde_json::to_string(&cluster(tx, company)?)?;
    let proposed = {
        let mut statement = tx.prepare_cached(
            "select k.entity_id, k.value, l.item_id from entity_link l
             join entity_key k on k.entity_id = case when l.a in (select value from json_each(?1)) then l.b else l.a end and k.kind = 'domain'
             where l.state = 'proposed' and l.rule = ?2
                 and (l.a in (select value from json_each(?1)) or l.b in (select value from json_each(?1))) order by k.value",
        )?;
        let rows =
            statement.query_map([&known, BY_ADDRESS], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect::<rusqlite::Result<Vec<(String, String, Option<String>)>>>()?
    };
    if proposed.is_empty() {
        return Ok(());
    }
    let called = {
        let mut statement = tx.prepare_cached(
            "select distinct s.name from entity_seen s join document d on d.item_id = s.item_id
             where s.entity_id in (select value from json_each(?1)) and s.name <> '' and d.kind = 'record'",
        )?;
        let rows = statement.query_map([&known], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<Vec<String>>>()?
    };
    let own = proposed.into_iter().find(|(_, domain, _)| called.iter().any(|name| spells(name, domain)));
    let Some((other, _, item)) = own else { return Ok(()) };
    let link = Link { rule: SPELLED, by: "fabula", item: item.as_deref() };
    if join(tx, config, clock, company, &other, &link)? {
        domain_is_known(tx, config, clock, company)
    } else {
        Ok(())
    }
}

/// Looks once at the companies whose domain an older version only proposed.
pub(crate) fn join_all_spelled(tx: &Transaction<'_>, config: &Config, clock: &Clock) -> Result<()> {
    const DONE: &str = "domains_spelled";
    if store::get(tx, DONE)?.is_some() {
        return Ok(());
    }
    let companies = {
        let mut statement = tx.prepare(
            "select distinct e.id from entity_link l join entity e on e.id in (l.a, l.b)
             where l.state = 'proposed' and l.rule = ?1 and not exists (select 1 from entity_key k where k.entity_id = e.id and k.kind = 'domain')",
        )?;
        let rows = statement.query_map([BY_ADDRESS], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<Vec<String>>>()?
    };
    for company in &companies {
        join_spelled(tx, config, clock, company)?;
    }
    store::set(tx, DONE, "1")
}

/// Drops what was proposed by an address for a company whose own domain is known now.
fn domain_is_known(tx: &Transaction<'_>, config: &Config, clock: &Clock, company: &str) -> Result<()> {
    let known = serde_json::to_string(&cluster(tx, company)?)?;
    let others = "select case when a in (select value from json_each(?1)) then b else a end from entity_link
         where state = 'proposed' and rule = ?2
             and (a in (select value from json_each(?1)) or b in (select value from json_each(?1)))
             and not exists (select 1 from entity_key k where k.kind = 'domain'
                 and k.entity_id in (entity_link.a, entity_link.b) and k.entity_id in (select value from json_each(?1)))";
    let mut statement = tx.prepare_cached(others)?;
    let others = statement.query_map([&known, BY_ADDRESS], |row| row.get(0))?;
    let others = others.collect::<rusqlite::Result<Vec<String>>>()?;
    for other in &others {
        tx.execute(
            "delete from entity_link where state = 'proposed' and rule = ?2 and (
                 (a = ?3 and b in (select value from json_each(?1))) or (b = ?3 and a in (select value from json_each(?1))))",
            [&known, BY_ADDRESS, other],
        )?;
    }
    for other in &others {
        audience::decide_for_entity(tx, config, clock, other)?;
    }
    if others.is_empty() { Ok(()) } else { audience::decide_for_entity(tx, config, clock, company) }
}

fn parties(connection: &Connection, item: &str) -> Result<Vec<StoredParty>> {
    let mut statement = connection.prepare_cached(
        "select ord, kind, name, keys, organisation from party where item_id = ?1 order by ord",
    )?;
    let rows = statement.query_map([item], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<String>>(4)?,
        ))
    })?;
    let mut found = Vec::new();
    for row in rows {
        let (ord, kind, name, keys, organisation) = row?;
        let organisation = organisation.as_deref().map(serde_json::from_str).transpose()?;
        found.push(StoredParty { ord, kind, name, keys: serde_json::from_str(&keys)?, organisation });
    }
    Ok(found)
}

/// Records what an item says of an entity: its name and its keys.
fn see(
    tx: &Transaction<'_>,
    item: &str,
    entity: Option<&str>,
    name: Option<&str>,
    keys: &[Key],
) -> Result<()> {
    let Some(entity) = entity else { return Ok(()) };
    let mut insert = tx.prepare_cached(
        "insert into entity_seen (item_id, entity_id, name, key_kind, key_value) values (?1, ?2, ?3, ?4, ?5)
         on conflict do nothing",
    )?;
    insert.execute((item, entity, name.unwrap_or_default().trim(), "", ""))?;
    for key in keys.iter().map(tidy).filter(|key| !key.value.is_empty() && key.kind != names::NAME) {
        // On the key's own record, which may be told apart from this one later.
        let own = holder(tx, &key)?;
        insert.execute((item, own.as_deref().unwrap_or(entity), "", key.kind, key.value))?;
    }
    Ok(())
}

/// A record by its id, if there is one.
pub fn by_id(connection: &Connection, id: &str) -> Result<Option<String>> {
    Ok(connection.query_row("select id from entity where id = ?1", [id], |row| row.get(0)).optional()?)
}

/// Entities for keys written `kind:value`, as a config or a person gives them.
pub fn by_written_key(connection: &Connection, written: &str) -> Result<Option<String>> {
    let Some((kind, value)) = written.split_once(':') else { return Ok(None) };
    holder(connection, &tidy(&Key::new(kind, value)))
}

/// Every record of an organisation that an item names. Our own is never one.
pub fn organisations_in(connection: &Connection, item: &str) -> Result<Vec<String>> {
    let mut statement = connection.prepare_cached(
        "select distinct s.entity_id from entity_seen s join entity e on e.id = s.entity_id
         where s.item_id = ?1 and e.kind = 'organisation'",
    )?;
    let rows = statement.query_map([item], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The companies an item names, each by the record that stands for it.
pub(crate) fn companies_of(connection: &Connection, item: &str) -> Result<BTreeSet<String>> {
    let mut statement = connection.prepare_cached(
        "select e.canonical_id from entity_seen s join entity e on e.id = s.entity_id
         where s.item_id = ?1 and e.kind = 'organisation'",
    )?;
    let rows = statement.query_map([item], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The organisations outside our own that took part in an item, by their canonical ids, with how many parties each has.
pub fn others(connection: &Connection, item: &str) -> Result<BTreeMap<String, usize>> {
    let mut statement = connection.prepare_cached(
        "select e.canonical_id, count(*) from party p join entity e on e.id = p.organisation_id
         where p.item_id = ?1 and p.side <> 'us' group by 1",
    )?;
    let rows = statement.query_map([item], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
