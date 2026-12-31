//! Tasks that people and agents claim, hand over and finish. A claim runs out, so work a stopped agent held is free again.
//!
//! A next step with a company is a task about it: with an owner, a day, and what it waits for.

mod github;
mod settle;

use fabula_core::audience;
use fabula_core::evidence::{self, Evidence};
use fabula_core::mask::mask;
use fabula_core::registry::{Answer, Asking, Span, Tool};
use fabula_core::rusqlite::{Connection, OptionalExtension, Transaction, params};
use fabula_core::{Error, Manifest, Module, Registry, Result, Setup, View, Who, id};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::brief::rows;
use crate::pack::Pack;
use crate::stages::SIGNS;
use crate::statements::may_take_back;

const TABLES: &[&str] = &[
    "create table task (
    id text primary key,
    title text not null,
    body text not null,
    state text not null check (state in ('open', 'claimed', 'done', 'dropped')),
    audience_id integer not null references audience (id),
    goal text,
    due text,
    -- JSON lists of ids: tasks that must be done first, and what it is about.
    after text not null,
    about text not null,
    claimed_by text,
    claimed_until text,
    made_by text not null,
    made_at text not null,
    changed_at text not null
) strict;
create index task_state on task (state);
create table task_event (
    task_id text not null references task (id),
    ord integer not null,
    at text not null,
    who text not null,
    what text not null,
    note text not null,
    primary key (task_id, ord)
) strict, without rowid;",
    github::TABLE,
    // `retracted`: its author took it back. `gone`: the issue it came from is not there any more. It stays stored and shows to nobody.
    "alter table task add column hidden text check (hidden in ('retracted', 'gone'));",
    // Who answers for it, and the stage of the ladder that it waits for, since when.
    "alter table task add column owner text; alter table task add column until text; alter table task add column waits_since text;",
];

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// How long a claim holds without a word from who claimed it.
    #[serde(default = "two")]
    claim_hours: i64,
    /// Tasks in step with the issues of GitHub repositories.
    github: Option<github::Settings>,
}

const fn two() -> i64 {
    2
}

pub struct Tasks;

impl Module for Tasks {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "tasks",
            about: "Tasks and goals that people and agents claim, hand over and finish; the tool tasks",
            needs: &["lookup"],
            default_on: false,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let settings: Settings = setup.settings()?;
        if let Some(github) = &settings.github {
            registry.job(github::Sync::new(github, setup)?);
        }
        let repos: Vec<String> = settings.github.iter().flat_map(github::Settings::repos).cloned().collect();
        let seen = |task: &str| seen(task, &repos);
        let ladder: Vec<String> = Pack::load(&setup.config.root, &setup.config.packs)?
            .stages
            .into_iter()
            .map(|stage| stage.id)
            .collect();
        registry.tables("tasks", TABLES);
        registry.job(settle::Settle);
        registry.view(View::new(
            "tasks",
            "A piece of work, such as the next step with a company. `owner` answers for it, `due` is its day. `state` is open, claimed, \
             done or dropped; a claim past `claimed_until` no longer holds. `ready` is 1 when nothing it waits for is still to be done. \
             `until` is the stage that makes it done when a company it is about comes to it.",
            &format!(
                "select t.id, t.title, t.body, t.state, t.owner, t.goal, t.due, t.until, t.about,
                        (select json_group_array(w.value) from json_each(t.after) w join main.task other on other.id = w.value
                         where {other}) as after,
                        t.claimed_by, t.claimed_until, t.made_by, t.made_at, t.changed_at,
                        (select g.repo from main.task_issue g where g.task_id = t.id) as repo,
                        (select g.url from main.task_issue g where g.task_id = t.id) as url,
                        not exists (select 1 from json_each(t.after) w join main.task other on other.id = w.value
                                    where other.state in ('open', 'claimed') and {other}) as ready
                 from main.task t where {own}",
                other = seen("other"),
                own = seen("t"),
            ),
        ));
        registry.view(View::new(
            "task_events",
            "What happened to a task, in order.",
            &format!(
                "select e.task_id, e.ord, e.at, e.who, e.what, e.note from main.task_event e
                 join main.task t on t.id = e.task_id where {}",
                seen("t")
            ),
        ));
        registry.opener("task", |asking, id| {
            let Some(mut task) =
                asking.reader.query("select * from tasks where id = ?1", &[&id], 1)?.rows.pop()
            else {
                return Ok(None);
            };
            let events = "select at, who, what, note from task_events where task_id = ?1 order by ord";
            let events = asking.reader.query(events, &[&id], 500)?.rows;
            task.insert("events".into(), events.into_iter().map(Value::Object).collect());
            Ok(Some(Value::Object(task)))
        });
        registry.retracter("task", retract);
        registry.facet("tasks", |asking, entity| {
            let sql = "select id, title, owner, due, until, state from tasks t where state in ('open', 'claimed') and exists (
                           select 1 from json_each(t.about) a join entity_ids n on n.id = a.value where n.entity_id = ?1)
                       order by due is null, due, made_at";
            let found = asking.reader.query(sql, &[&entity], 10)?.rows;
            Ok((!found.is_empty()).then(|| found.into_iter().map(Value::Object).collect()))
        });
        registry.section("tasks", section);
        registry.tool(tool(settings, ladder));
        Ok(())
    }
}

/// What is to be done, the late first, and what was finished in these days.
fn section(asking: &Asking<'_>, span: &Span) -> Result<Option<Value>> {
    let name = span.of.as_ref().map(|of| of.name.as_str());
    let of = "(?1 is null or t.owner = ?1 or t.claimed_by = ?1)";
    let count = format!(
        "select count(*) filter (where state in ('open', 'claimed')) as open, count(*) filter (where state in ('open', 'claimed') and due < substr(?2, 1, 10)) as late,
                count(*) filter (where state = 'done' and changed_at >= ?3) as done from tasks t where {of}"
    );
    let Some(mut told) = asking.reader.query(&count, &[&name, &span.now, &span.since], 1)?.rows.pop() else {
        return Ok(None);
    };
    if told.values().all(|count| count.as_i64() == Some(0)) {
        return Ok(None);
    }
    let next = format!(
        "select t.id, t.title, t.owner, t.due, t.state from tasks t where t.state in ('open', 'claimed') and t.ready = 1 and {of}
         order by t.due is null, t.due, t.made_at"
    );
    told.insert("next".into(), rows(asking, &next, &[&name], span.most)?.into());
    Ok(Some(told.into()))
}

fn tool(settings: Settings, ladder: Vec<String>) -> Tool {
    Tool::new(
                "tasks",
                "The company's work. `list` what is ready, `add` a task, `claim` one before you start, `note` progress (which also \
                 keeps your claim), `hand_over` with a note for the next one, `done` or `drop` with why: \
                 of a task that is a GitHub issue too, that goes there as a comment. `change` sets its owner, day, goal or what it waits \
                 for, `reopen` takes `done` or `drop` back, `retract` takes back one you added. \
                 The next step with a company is a task `about` it, with an `owner` and a `due` day.",
                json!({ "type": "object", "additionalProperties": false, "required": ["do"], "properties": {
                    "do": { "type": "string", "enum": ["list", "add", "claim", "note", "hand_over", "change", "done", "drop", "reopen"] },
                    "id": { "type": "string", "description": "The task; for all but list and add" },
                    "note": { "type": "string", "description": "For note, hand_over, done, drop and reopen" },
                    "title": { "type": "string" }, "body": { "type": "string" },
                    "goal": { "type": "string", "description": "What it serves; `list` can ask for one goal" },
                    "due": { "type": "string", "description": "A day: 2026-01-31. `change` takes an empty word to clear it, and the others" },
                    "owner": { "type": "string", "description": "Who answers for it: a person or an agent of the config. `list` gives \
                               only theirs" },
                    "until": { "type": "string", "description": "A stage of the ladder. When a company it is `about` comes to it, or shows \
                               it again, the task is done by itself" },
                    "after": { "type": "array", "items": { "type": "string" }, "description": "Tasks that must be done first" },
                    "about": { "type": "array", "items": { "type": "string" }, "description": "Ids of items, companies or people. \
                               `list` can ask for one" },
                    "audience": { "type": "string", "default": "everyone" },
                    "repo": { "type": "string", "description": "`add` it as an issue there too: owner/name. Whoever reads the \
                              repository then reads the task" },
                    "all": { "type": "boolean", "default": false, "description": "`list` also what waits, is claimed or over" }
                } }),
                move |asking, ask: Ask| run(&settings, &ladder, asking, &ask),
            )
            .that_writes()
}

/// Takes back a task that its author, or an agent, added. Gives a note when it is on GitHub too.
fn retract(asking: &Asking<'_>, id: &str, why: &str) -> Result<Option<String>> {
    let store = &asking.brain.store;
    let (author, url): (String, Option<String>) = store.read(|db| {
        let sql =
            "select t.made_by, g.url from task t left join task_issue g on g.task_id = t.id where t.id = ?1";
        Ok(db.query_row(sql, [id], |row| Ok((row.get(0)?, row.get(1)?)))?)
    })?;
    may_take_back(asking, &author)?;
    store.write(|tx| {
        tx.execute("update task set hidden = 'retracted' where id = ?1", [id])?;
        event(tx, id, &store.clock.stamp(), &asking.who.name, "retracted", why)
    })?;
    Ok(url.map(|url| format!("its issue stays on GitHub: {url}")))
}

/// Who sees a task: its audience, and of that who may read what it is about, and knows of the company or person it names.
/// One that came from an issue shows for as long as its repository is among `repos`.
fn seen(task: &str, repos: &[String]) -> String {
    let repos: Vec<String> =
        repos.iter().map(|repo| format!("'{}'", repo.replace(['\'', '{', '}'], ""))).collect();
    let repos = repos.join(", ");
    format!(
        "{task}.hidden is null
         and not ({task}.made_by like 'github:%' and exists (
             select 1 from main.task_issue g where g.task_id = {task}.id and g.repo not in ({repos})))
         and {{mine {task}.audience_id}}
         and (not exists (select 1 from main.evidence v where v.thing_id = {task}.id) or {{backed {task}.id}})
         and not exists (
             select 1 from main.about named join main.entity e on e.id = named.entity_id
             where named.thing_id = {task}.id and not exists (
                 select 1 from main.entity same join main.entity_seen s on s.entity_id = same.id
                 join main.item i on i.id = s.item_id where same.canonical_id = e.canonical_id and {{shown i}}))"
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Do {
    List,
    Add,
    Claim,
    Note,
    HandOver,
    Change,
    Done,
    Drop,
    Reopen,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    r#do: Do,
    id: Option<String>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
    goal: Option<String>,
    due: Option<String>,
    owner: Option<String>,
    until: Option<String>,
    #[serde(default)]
    after: Vec<String>,
    #[serde(default)]
    about: Vec<String>,
    audience: Option<String>,
    repo: Option<String>,
    #[serde(default)]
    all: bool,
}

fn run(settings: &Settings, ladder: &[String], asking: &Asking<'_>, ask: &Ask) -> Result<Answer> {
    match ask.r#do {
        Do::List => list(asking, ask),
        Do::Add => add(settings, ladder, asking, ask),
        _ => change(settings, ladder, asking, ask),
    }
}

/// What someone wrote for a field: nothing, or a word. An empty one clears it.
fn given(word: Option<&String>) -> Option<&str> {
    word.map(|word| word.trim()).filter(|word| !word.is_empty())
}

/// Refuses a day that is none, an owner who would not see it, and a stage it could wait for in vain.
fn fits(asking: &Asking<'_>, ladder: &[String], ask: &Ask, audience: &str, about: &[String]) -> Result<()> {
    if let Some(due) = given(ask.due.as_ref())
        && due.parse::<jiff::civil::Date>().is_err()
    {
        return Err(Error::refused(format!("`due` is a day, such as 2026-01-31, and not `{due}`")));
    }
    if let Some(owner) = given(ask.owner.as_ref())
        && !Who::named(&asking.brain.config, owner)?.is_in(&asking.brain.config, audience)
    {
        return Err(Error::refused(format!(
            "{owner} is not in the audience `{audience}` and would not see it"
        )));
    }
    let Some(until) = given(ask.until.as_ref()) else { return Ok(()) };
    if !asking.brain.registry.views.iter().any(|view| view.name == SIGNS) {
        return Err(Error::refused("the module `stages` is off here, so there is nothing to wait for"));
    }
    if !ladder.iter().any(|stage| stage == until) {
        return Err(Error::refused(format!("no stage `{until}`; there are {}", ladder.join(", "))));
    }
    let company = "select 1 from json_each(?1) a join entity_ids n on n.id = a.value join entities e on e.id = n.entity_id
                   where e.kind = 'organisation'";
    if asking.reader.query(company, &[&serde_json::to_string(about)?], 1)?.rows.is_empty() {
        return Err(Error::refused("name the company in `about`: it is its stage that the task waits for"));
    }
    Ok(())
}

fn list(asking: &Asking<'_>, ask: &Ask) -> Result<Answer> {
    let now = asking.brain.store.clock.stamp();
    let found = asking.reader.query(
        "select id, title, state, ready, owner, goal, due, until, about, claimed_by, claimed_until from tasks t
         where (?1 is null or goal = ?1) and (?4 is null or owner = ?4)
           and (?5 is null or exists (
               select 1 from json_each(t.about) a where a.value = ?5 or exists (
                   select 1 from entity_ids one join entity_ids other on other.entity_id = one.entity_id
                   where one.id = a.value and other.id = ?5)))
           and (?2 or (ready and (state = 'open' or (state = 'claimed' and claimed_until < ?3))))
         order by state in ('done', 'dropped'), due is null, due, made_at",
        &[&ask.goal, &ask.all, &now, &ask.owner, &ask.about.first()],
        100,
    )?;
    let rows = found.rows.into_iter().map(|mut row| {
        let about = row["about"].as_str().and_then(|ids| serde_json::from_str(ids).ok());
        row.insert("about".into(), about.unwrap_or_default());
        Value::Object(row)
    });
    let answer = Answer::of(rows.collect());
    Ok(if found.more { answer.note("only the first 100; name a goal or an owner") } else { answer })
}

fn add(settings: &Settings, ladder: &[String], asking: &Asking<'_>, ask: &Ask) -> Result<Answer> {
    let (config, store) = (&asking.brain.config, &asking.brain.store);
    let audience = ask.audience.as_deref().unwrap_or("everyone");
    if let Some(repo) = &ask.repo {
        let is_agent = config.agents.contains_key(&asking.who.name);
        github::may_go_to(settings.github.as_ref(), repo, audience, is_agent)?;
    }
    if ask.title.trim().is_empty() {
        return Err(Error::refused("give the task a title"));
    }
    if !asking.who.is_in(config, audience) {
        return Err(Error::refused(format!("you are in no audience `{audience}`")));
    }
    // Opened as the caller, so that a task cannot show that a hidden thing is there.
    for id in ask.after.iter().chain(&ask.about) {
        asking.brain.call(asking.who, "open", json!({ "id": id }))?;
    }
    fits(asking, ladder, ask, audience, &ask.about)?;
    let named: Vec<String> = ask.after.iter().chain(&ask.about).cloned().collect();
    asking.all_may_open(audience, &named)?;
    let (about, entities) =
        store.read(|db| Ok((behind(db, &ask.about)?, evidence::entities_of(db, &ask.about)?)))?;
    let now = store.clock.stamp();
    let id = store.write(|tx| {
        let chance: String = tx.query_row("select lower(hex(randomblob(16)))", [], |row| row.get(0))?;
        let id = id::make("task", &[&chance]);
        tx.execute(
            "insert into task (id, title, body, state, audience_id, goal, due, after, about, made_by, made_at, changed_at, owner, until, waits_since)
             values (?1, ?2, ?3, 'open', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11, ?12, ?10)",
            params![
                id,
                mask(ask.title.trim()),
                mask(&ask.body),
                audience::named(tx, audience)?,
                given(ask.goal.as_ref()),
                given(ask.due.as_ref()),
                serde_json::to_string(&ask.after)?,
                serde_json::to_string(&ask.about)?,
                asking.who.name,
                now,
                given(ask.owner.as_ref()),
                given(ask.until.as_ref()),
            ],
        )?;
        event(tx, &id, &now, &asking.who.name, "added", "")?;
        // It goes from sight with what it is about.
        if !about.is_empty() {
            evidence::rest_on(tx, &id, &about)?;
        }
        evidence::is_about(tx, &id, &entities)?;
        if let Some(repo) = &ask.repo {
            github::wants_issue(tx, &id, repo)?;
        }
        Ok(id)
    })?;
    Ok(Answer::of(json!({ "id": id })))
}

/// The items behind what a task is about: items themselves, and those that claims and the like rest on.
fn behind(db: &Connection, ids: &[String]) -> Result<Vec<Evidence>> {
    let mut found = evidence::of(db, ids)?;
    for id in ids.iter().filter(|id| id::kind(id) == Some("item")) {
        let rev = db.query_row("select rev from item where id = ?1", [id], |row| row.get(0))?;
        found.push(Evidence { item: id.clone(), rev, quote: None });
    }
    for one in &mut found {
        one.quote = None;
    }
    Ok(found)
}

fn event(tx: &Transaction<'_>, task: &str, at: &str, who: &str, what: &str, note: &str) -> Result<()> {
    tx.execute(
        "insert into task_event (task_id, ord, at, who, what, note)
         values (?1, (select count(*) from task_event where task_id = ?1), ?2, ?3, ?4, ?5)",
        [task, at, who, what, &mask(note.trim())],
    )?;
    Ok(())
}

struct Held {
    state: String,
    by: Option<String>,
    ready: bool,
}

fn change(settings: &Settings, ladder: &[String], asking: &Asking<'_>, ask: &Ask) -> Result<Answer> {
    let id = ask.id.as_deref().ok_or_else(|| Error::refused("give the task's id"))?;
    let opened = asking.brain.call(asking.who, "open", json!({ "id": id }))?.result;
    // As far as they can know: that it waits for something hidden is not told.
    let ready = opened["ready"] == 1;
    let set = if ask.r#do == Do::Change { set(asking, ladder, ask, id)? } else { String::new() };
    let (store, who) = (&asking.brain.store, asking.who.name.as_str());
    let now = store.clock.stamp();
    let until = store.clock.stamp_in(jiff::SignedDuration::from_hours(settings.claim_hours));
    store.write(|tx| {
        let held = tx
            .query_row(
                "select state, case when claimed_until >= ?2 then claimed_by end from task where id = ?1",
                [id, &now],
                |row| Ok(Held { state: row.get(0)?, by: row.get(1)?, ready }),
            )
            .optional()?
            .ok_or_else(|| Error::refused(format!("nothing you may read has the id `{id}`")))?;
        let (state, claimed_by, claimed_until, what) = next(ask, &held, who, &until)?;
        // Each keeps what is not given.
        tx.execute(
            "update task set due = case when ?2 is null then due else nullif(?2, '') end,
                 owner = case when ?3 is null then owner else nullif(?3, '') end,
                 goal = case when ?4 is null then goal else nullif(?4, '') end,
                 until = case when ?5 then null when ?6 is null then until else nullif(?6, '') end,
                 waits_since = case when ?6 is null then waits_since else ?8 end
             where id = ?1 and ?7",
            params![
                id,
                ask.due,
                ask.owner,
                ask.goal,
                ask.r#do == Do::Reopen,
                ask.until,
                matches!(ask.r#do, Do::Change | Do::Reopen),
                now
            ],
        )?;
        tx.execute(
            "update task set state = ?2, claimed_by = ?3, claimed_until = ?4, changed_at = ?5 where id = ?1",
            params![id, state, claimed_by, claimed_until, now],
        )?;
        let note = [set.as_str(), ask.note.trim()]
            .iter()
            .filter(|one| !one.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(". ");
        event(tx, id, &now, who, what, &note)
    })?;
    Ok(Answer::of(json!({ "id": id, "claimed_until": (ask.r#do == Do::Claim).then_some(until) })))
}

/// What `change` sets, in words for the task's history, or why it cannot.
fn set(asking: &Asking<'_>, ladder: &[String], ask: &Ask, id: &str) -> Result<String> {
    let sql = "select a.name as audience, t.about from task t join audience a on a.id = t.audience_id where t.id = ?1";
    let (audience, about): (String, String) =
        asking.brain.store.read(|db| Ok(db.query_row(sql, [id], |row| Ok((row.get(0)?, row.get(1)?)))?))?;
    let about: Vec<String> = serde_json::from_str(&about)?;
    fits(asking, ladder, ask, &audience, &about)?;
    let fields = [("owner", &ask.owner), ("due", &ask.due), ("goal", &ask.goal), ("until", &ask.until)];
    let words = fields.iter().filter_map(|(name, word)| {
        word.as_ref().map(|word| {
            if word.trim().is_empty() { format!("no {name}") } else { format!("{name}: {}", word.trim()) }
        })
    });
    let words = words.collect::<Vec<_>>().join(", ");
    if words.is_empty() {
        return Err(Error::refused("say what to change: owner, due, goal or until"));
    }
    Ok(words)
}

type Next<'a> = (&'a str, Option<&'a str>, Option<&'a str>, &'a str);

/// What a task becomes, or why it cannot.
fn next<'a>(ask: &Ask, held: &'a Held, who: &'a str, until: &'a str) -> Result<Next<'a>> {
    let over = ["done", "dropped"].contains(&&*held.state);
    match ask.r#do {
        Do::Reopen if over => return Ok(("open", None, None, "opened again")),
        Do::Reopen => return Err(Error::refused("the task is not over")),
        _ if over => return Err(Error::refused(format!("the task is {} already", held.state))),
        _ => {}
    }
    if let Some(by) = held.by.as_deref().filter(|by| *by != who) {
        return Err(Error::refused(format!("{by} holds it; ask them, or wait until their claim runs out")));
    }
    let needs_words = matches!(ask.r#do, Do::Note | Do::HandOver | Do::Drop);
    if needs_words && ask.note.trim().is_empty() {
        return Err(Error::refused("say it in `note`"));
    }
    let mine = held.by.is_some();
    match ask.r#do {
        Do::Claim if !held.ready => Err(Error::refused("it waits for another task; open it to see which")),
        Do::Claim => Ok(("claimed", Some(who), Some(until), "claimed")),
        Do::Note if mine => Ok(("claimed", Some(who), Some(until), "noted")),
        Do::Note => Ok(("open", None, None, "noted")),
        Do::Change if mine => Ok(("claimed", Some(who), Some(until), "changed")),
        Do::Change => Ok(("open", None, None, "changed")),
        Do::HandOver => Ok(("open", None, None, "handed over")),
        Do::Done => Ok(("done", None, None, "done")),
        Do::Drop => Ok(("dropped", None, None, "dropped")),
        Do::List | Do::Add | Do::Reopen => Err(Error::broken("handled before")),
    }
}
