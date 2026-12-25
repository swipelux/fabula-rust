//! Tasks that people and agents claim, hand over and finish. A claim runs out, so work a stopped agent held is free again.

mod github;

use fabula_core::audience;
use fabula_core::evidence::{self, Evidence};
use fabula_core::mask::mask;
use fabula_core::registry::{Answer, Asking, Tool};
use fabula_core::rusqlite::{Connection, OptionalExtension, Transaction, params};
use fabula_core::{Error, Manifest, Module, Registry, Result, Setup, View, id};
use serde::Deserialize;
use serde_json::{Value, json};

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
        registry.tables("tasks", TABLES);
        registry.view(View::new(
            "tasks",
            "A piece of work. `state` is open, claimed, done or dropped; a claim past `claimed_until` no longer holds. `ready` is \
             1 when nothing it waits for is still to be done.",
            &format!(
                "select t.id, t.title, t.body, t.state, t.goal, t.due, t.about,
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
        registry.tool(
            Tool::new(
                "tasks",
                "The company's work. `list` what is ready, `add` a task, `claim` one before you start, `note` progress (which also \
                 keeps your claim), `hand_over` with a note for the next one, `done` or `drop` with why: \
                 of a task that is a GitHub issue too, that goes there as a comment. `retract` takes back one you added.",
                json!({ "type": "object", "additionalProperties": false, "required": ["do"], "properties": {
                    "do": { "type": "string", "enum": ["list", "add", "claim", "note", "hand_over", "done", "drop"] },
                    "id": { "type": "string", "description": "The task; for all but list and add" },
                    "note": { "type": "string", "description": "For note, hand_over, done and drop" },
                    "title": { "type": "string" }, "body": { "type": "string" },
                    "goal": { "type": "string", "description": "What it serves; `list` can ask for one goal" },
                    "due": { "type": "string", "description": "A day: 2026-01-31" },
                    "after": { "type": "array", "items": { "type": "string" }, "description": "Tasks that must be done first" },
                    "about": { "type": "array", "items": { "type": "string" }, "description": "Ids of items or entities" },
                    "audience": { "type": "string", "default": "everyone" },
                    "repo": { "type": "string", "description": "`add` it as an issue there too: owner/name. Whoever reads the \
                              repository then reads the task" },
                    "all": { "type": "boolean", "default": false, "description": "`list` also what waits, is claimed or over" }
                } }),
                move |asking, ask: Ask| run(&settings, asking, &ask),
            )
            .that_writes(),
        );
        Ok(())
    }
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
    Done,
    Drop,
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
    #[serde(default)]
    after: Vec<String>,
    #[serde(default)]
    about: Vec<String>,
    audience: Option<String>,
    repo: Option<String>,
    #[serde(default)]
    all: bool,
}

fn run(settings: &Settings, asking: &Asking<'_>, ask: &Ask) -> Result<Answer> {
    match ask.r#do {
        Do::List => list(asking, ask),
        Do::Add => add(settings, asking, ask),
        _ => change(settings, asking, ask),
    }
}

fn list(asking: &Asking<'_>, ask: &Ask) -> Result<Answer> {
    let now = asking.brain.store.clock.stamp();
    let found = asking.reader.query(
        "select id, title, state, ready, goal, due, claimed_by, claimed_until from tasks
         where (?1 is null or goal = ?1)
           and (?2 or (ready and (state = 'open' or (state = 'claimed' and claimed_until < ?3))))
         order by state in ('done', 'dropped'), due is null, due, made_at",
        &[&ask.goal, &ask.all, &now],
        100,
    )?;
    let answer = Answer::of(found.rows.into_iter().map(Value::Object).collect());
    Ok(if found.more { answer.note("only the first 100; name a goal") } else { answer })
}

fn add(settings: &Settings, asking: &Asking<'_>, ask: &Ask) -> Result<Answer> {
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
    let named: Vec<String> = ask.after.iter().chain(&ask.about).cloned().collect();
    asking.all_may_open(audience, &named)?;
    let (about, entities) =
        store.read(|db| Ok((behind(db, &ask.about)?, evidence::entities_of(db, &ask.about)?)))?;
    let now = store.clock.stamp();
    let id = store.write(|tx| {
        let chance: String = tx.query_row("select lower(hex(randomblob(16)))", [], |row| row.get(0))?;
        let id = id::make("task", &[&chance]);
        tx.execute(
            "insert into task (id, title, body, state, audience_id, goal, due, after, about, made_by, made_at, changed_at)
             values (?1, ?2, ?3, 'open', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
            params![
                id,
                mask(ask.title.trim()),
                mask(&ask.body),
                audience::named(tx, audience)?,
                ask.goal,
                ask.due,
                serde_json::to_string(&ask.after)?,
                serde_json::to_string(&ask.about)?,
                asking.who.name,
                now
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

fn change(settings: &Settings, asking: &Asking<'_>, ask: &Ask) -> Result<Answer> {
    let id = ask.id.as_deref().ok_or_else(|| Error::refused("give the task's id"))?;
    let opened = asking.brain.call(asking.who, "open", json!({ "id": id }))?.result;
    // As far as they can know: that it waits for something hidden is not told.
    let ready = opened["ready"] == 1;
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
        tx.execute(
            "update task set state = ?2, claimed_by = ?3, claimed_until = ?4, changed_at = ?5 where id = ?1",
            params![id, state, claimed_by, claimed_until, now],
        )?;
        event(tx, id, &now, who, what, &ask.note)
    })?;
    Ok(Answer::of(json!({ "id": id, "claimed_until": (ask.r#do == Do::Claim).then_some(until) })))
}

type Next<'a> = (&'a str, Option<&'a str>, Option<&'a str>, &'a str);

/// What a task becomes, or why it cannot.
fn next<'a>(ask: &Ask, held: &'a Held, who: &'a str, until: &'a str) -> Result<Next<'a>> {
    if ["done", "dropped"].contains(&&*held.state) {
        return Err(Error::refused(format!("the task is {} already", held.state)));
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
        Do::HandOver => Ok(("open", None, None, "handed over")),
        Do::Done => Ok(("done", None, None, "done")),
        Do::Drop => Ok(("dropped", None, None, "dropped")),
        Do::List | Do::Add => Err(Error::broken("handled before")),
    }
}
