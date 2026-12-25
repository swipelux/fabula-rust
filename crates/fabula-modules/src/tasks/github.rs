//! Tasks in step with GitHub issues. An issue with the label is a task here; a task added with `repo` is an issue there. Done here
//! is closed there, and the other way round. GitHub owns the title and the words: nothing else of a task goes there but what was
//! noted when it was done or dropped.

use std::time::Duration;

use fabula_core::http::{Http, Request};
use fabula_core::mask::mask;
use fabula_core::protocol::AdapterError;
use fabula_core::registry::Job;
use fabula_core::rusqlite::{OptionalExtension, Transaction, params};
use fabula_core::{Brain, Error, Reader, Result, Setup, Stop, audience, id, store};
use jiff::SignedDuration;
use serde::Deserialize;
use serde_json::{Value, json};

use super::event;
use crate::sources::shape::text_at;

pub const TABLE: &str = "create table task_issue (
    task_id text primary key references task (id),
    repo text not null,
    -- Null until the issue is made.
    number integer,
    url text,
    -- Whether both sides last agreed that it is open. What differs from this has changed since.
    open integer not null default 1 check (open in (0, 1)),
    unique (repo, number)
) strict;";

const AT: &str = "modules.tasks.github";
/// Who did it, in a task's history, when it came from there.
const BY: &str = "github";

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// `env:` or `file:`. It needs Read and write on Issues of these repositories, and nothing else.
    token: String,
    repos: Vec<String>,
    /// Issues with this label are tasks. An issue made from a task gets it.
    #[serde(default = "label")]
    label: String,
    /// Who sees the tasks that come from there, and the only one whose tasks may go there.
    #[serde(default = "everyone")]
    audience: String,
    /// Whether an agent may make an issue, and comment on one. Else an instruction hidden in a mail could have it write there what it
    /// read here.
    #[serde(default)]
    agents: bool,
    #[serde(default = "five")]
    every_minutes: u64,
    #[serde(default = "address")]
    url: String,
}

impl Settings {
    pub fn repos(&self) -> &[String] {
        &self.repos
    }
}

fn label() -> String {
    "fabula".into()
}
fn everyone() -> String {
    "everyone".into()
}
const fn five() -> u64 {
    5
}
fn address() -> String {
    "https://api.github.com".into()
}

/// Whether a task of this audience may become an issue of this repository.
pub fn may_go_to(settings: Option<&Settings>, repo: &str, audience: &str, is_agent: bool) -> Result<()> {
    let settings = settings.ok_or_else(|| {
        Error::refused("tasks are not in step with GitHub here; whoever looks after Fabula can turn it on")
    })?;
    if !settings.repos.iter().any(|one| one == repo) {
        return Err(Error::refused(format!(
            "no repository `{repo}`; there are {}",
            settings.repos.join(", ")
        )));
    }
    if is_agent && !settings.agents {
        return Err(Error::refused("agents make no issues here; add it without `repo`, or ask a person to"));
    }
    if settings.audience != audience {
        return Err(Error::refused(format!("only tasks for `{}` go to GitHub", settings.audience)));
    }
    Ok(())
}

pub fn wants_issue(tx: &Transaction<'_>, task: &str, repo: &str) -> Result<()> {
    tx.execute("insert into task_issue (task_id, repo) values (?1, ?2)", [task, repo])?;
    Ok(())
}

pub struct Sync {
    settings: Settings,
    http: Http,
}

/// A linked task as it stands here.
struct Linked {
    task: String,
    number: Option<i64>,
    title: String,
    body: String,
    state: String,
    was_open: bool,
    hidden: Option<String>,
}

impl Linked {
    fn is_open(&self) -> bool {
        ["open", "claimed"].contains(&&*self.state)
    }
}

/// An issue as it stands there.
struct Issue {
    number: i64,
    url: String,
    title: String,
    body: String,
    open: bool,
    /// Closed as not planned: dropped, not done.
    dropped: bool,
    updated: String,
    by: String,
    /// The task it was made from, by the mark in its text.
    task: Option<String>,
}

impl Issue {
    fn read(value: &Value) -> Option<Self> {
        // GitHub lists pull requests among the issues.
        if value["pull_request"].is_object() {
            return None;
        }
        let whole = text_at(value, "body").unwrap_or_default();
        let task = whole.split_once(MARK).and_then(|(_, rest)| Some(rest.split_once(" -->")?.0.to_owned()));
        let body = whole.split_once(MARK).map_or(whole.as_str(), |(body, _)| body).trim().to_owned();
        Some(Self {
            number: value["number"].as_i64()?,
            url: text_at(value, "html_url").unwrap_or_default(),
            title: mask(&text_at(value, "title")?),
            body: mask(&body),
            open: value["state"] == "open",
            dropped: value["state_reason"] == "not_planned",
            updated: text_at(value, "updated_at").unwrap_or_default(),
            by: text_at(value, "user.login").unwrap_or_else(|| BY.into()),
            task,
        })
    }

    fn state(&self) -> &'static str {
        match (self.open, self.dropped) {
            (true, _) => "open",
            (false, true) => "dropped",
            (false, false) => "done",
        }
    }
}

/// Ties an issue to its task even when we stop between making it and writing it down.
const MARK: &str = "<!-- fabula:";

impl Job for Sync {
    fn name(&self) -> &'static str {
        "github_tasks"
    }

    fn every(&self) -> Duration {
        Duration::from_secs(self.settings.every_minutes * 60)
    }

    fn run(&self, brain: &Brain, stop: &Stop) -> Result<String> {
        // Those that came when another audience was set are for this one now.
        brain.store.write(|tx| {
            let audience = audience::named(tx, &self.settings.audience)?;
            let linked = "update task set audience_id = ?1 where audience_id <> ?1 and id in (select task_id from task_issue)";
            tx.execute(linked, [audience])?;
            Ok(())
        })?;
        let (mut came, mut went) = (0, 0);
        for repo in &self.settings.repos {
            if stop.is_set() {
                break;
            }
            // What changed there comes first, so that a push never undoes it.
            came += self.pull(brain, repo)?;
            went += self.push(brain, repo)?;
        }
        Ok(format!("{came} changed from GitHub, {went} changed there"))
    }
}

impl Sync {
    pub fn new(settings: &Settings, setup: &Setup<'_>) -> Result<Self> {
        if !setup.config.audiences().contains_key(&settings.audience) {
            let what = format!("nobody is in the audience `{}`", settings.audience);
            return Err(Error::config(format!("{AT}.audience"), what));
        }
        if let Some(repo) = settings.repos.iter().find(|repo| repo.split('/').count() != 2) {
            return Err(Error::config(format!("{AT}.repos"), format!("`{repo}` is not owner/name")));
        }
        let token = setup.config.secret(&format!("{AT}.token"), &settings.token)?;
        let http = Http::new()
            .with_header("authorization", format!("Bearer {token}"))
            .with_header("accept", "application/vnd.github+json")
            .with_header("x-github-api-version", "2022-11-28");
        Ok(Self { settings: settings.clone(), http })
    }

    fn url(&self, repo: &str, rest: &str) -> String {
        format!("{}/repos/{repo}/issues{rest}", self.settings.url.trim_end_matches('/'))
    }

    /// Issues with the label that changed since the last time, the oldest change first.
    fn changed(&self, repo: &str, since: Option<&str>) -> Result<Vec<Issue>> {
        let mut found = Vec::new();
        for page in 1.. {
            let mut request = Request::get(self.url(repo, ""))
                .query("labels", &self.settings.label)
                .query("state", "all")
                .query("sort", "updated")
                .query("direction", "asc")
                .query("per_page", 100)
                .query("page", page);
            if let Some(since) = since {
                request = request.query("since", since);
            }
            let answer = self.http.send(&request)?;
            if answer.is_missing() {
                return Err(AdapterError::config(format!(
                    "no repository {repo}, or the token may not read it"
                ))
                .into());
            }
            let list = answer.json()?;
            let list =
                list.as_array().ok_or_else(|| AdapterError::permanent("GitHub gave no list of issues"))?;
            found.extend(list.iter().filter_map(Issue::read));
            if list.len() < 100 {
                break;
            }
        }
        Ok(found)
    }

    fn pull(&self, brain: &Brain, repo: &str) -> Result<usize> {
        let key = format!("tasks.github.{repo}");
        let since = brain.store.read(|db| store::get(db, &key))?;
        // Once a day all of them, as GitHub sends no word of one that is deleted, moved away or loses the label.
        let whole = format!("{key} whole");
        let day_ago = brain.store.clock.stamp_in(-SignedDuration::from_hours(23));
        let all = brain.store.read(|db| store::get(db, &whole))?.is_none_or(|last| last <= day_ago);
        let mut changed = 0;
        let issues = self.changed(repo, since.as_deref().filter(|_| !all))?;
        let there: Vec<i64> = issues.iter().map(|issue| issue.number).collect();
        for issue in issues {
            let now = brain.store.clock.stamp();
            brain.store.write(|tx| {
                changed += usize::from(self.take(tx, repo, &issue, &now)?);
                store::set(tx, &key, &issue.updated)
            })?;
        }
        if all {
            brain.store.write(|tx| {
                // One that was added here is ours, whatever became of its issue.
                changed += tx.execute(
                    "update task set hidden = 'gone' where hidden is null and made_by like 'github:%' and id in (
                         select task_id from task_issue where repo = ?1 and number is not null
                             and number not in (select value from json_each(?2)))",
                    [repo, &serde_json::to_string(&there)?],
                )?;
                store::set(tx, &whole, &brain.store.clock.stamp())
            })?;
        }
        Ok(changed)
    }

    /// Brings a task in line with its issue, or makes one. Says whether anything changed.
    fn take(&self, tx: &Transaction<'_>, repo: &str, issue: &Issue, now: &str) -> Result<bool> {
        if let Some(task) = &issue.task {
            // Made from a task of ours, whose link was not written down in time.
            tx.execute(
                "update task_issue set number = ?3, url = ?4 where task_id = ?1 and repo = ?2 and number is null",
                params![task, repo, issue.number, issue.url],
            )?;
        }
        let Some(held) = linked(tx, repo, Some(issue.number))?.pop() else {
            // One that was over before we came to it is no work.
            return if issue.open { self.make(tx, repo, issue, now).map(|()| true) } else { Ok(false) };
        };
        if held.hidden.as_deref() == Some("retracted") {
            return Ok(false);
        }
        let back =
            tx.execute("update task set hidden = null where id = ?1 and hidden = 'gone'", [&held.task])? > 0;
        let reworded = tx.execute(
            "update task set title = ?2, body = ?3, changed_at = ?4 where id = ?1 and (title <> ?2 or body <> ?3)",
            params![held.task, issue.title, issue.body, now],
        )? > 0;
        let mut changed = back || reworded;
        if issue.open != held.was_open && issue.open != held.is_open() {
            tx.execute(
                "update task set state = ?2, claimed_by = null, claimed_until = null, changed_at = ?3 where id = ?1",
                [&held.task, issue.state(), now],
            )?;
            let what = if issue.open { "opened again" } else { issue.state() };
            event(tx, &held.task, now, BY, what, "")?;
            changed = true;
        }
        if issue.open != held.was_open {
            agree(tx, &held.task, issue.open)?;
        }
        Ok(changed)
    }

    fn make(&self, tx: &Transaction<'_>, repo: &str, issue: &Issue, now: &str) -> Result<()> {
        let task = id::make("task", &[repo, &issue.number.to_string()]);
        tx.execute(
            "insert into task (id, title, body, state, audience_id, goal, due, after, about, made_by, made_at, changed_at)
             values (?1, ?2, ?3, 'open', ?4, null, null, '[]', '[]', ?5, ?6, ?6)",
            params![
                task,
                issue.title,
                issue.body,
                audience::named(tx, &self.settings.audience)?,
                format!("{BY}:{}", issue.by),
                now
            ],
        )?;
        tx.execute(
            "insert into task_issue (task_id, repo, number, url) values (?1, ?2, ?3, ?4)",
            params![task, repo, issue.number, issue.url],
        )?;
        event(tx, &task, now, BY, "added", "")
    }

    fn push(&self, brain: &Brain, repo: &str) -> Result<usize> {
        let audience = brain.store.read(|db| {
            audience::open_to_all_of(db, &brain.config, audience::named(db, &self.settings.audience)?)
        })?;
        let reader = Reader::with_audiences(&brain.store, audience, &brain.registry.views)?;
        let mut went = 0;
        for held in brain.store.read(|db| linked(db, repo, None))? {
            // What it is about may have been hidden from those who read the repository since it was made.
            let sql = "select id from tasks where id = ?1";
            if reader.query(sql, &[&held.task], 1)?.rows.is_empty() {
                continue;
            }
            match held.number {
                None if held.is_open() => {
                    let made = self.create(repo, &held)?;
                    brain.store.write(|tx| {
                        tx.execute(
                            "update task_issue set number = ?2, url = ?3 where task_id = ?1",
                            params![held.task, made.number, made.url],
                        )?;
                        Ok(())
                    })?;
                    went += 1;
                }
                Some(number) if held.is_open() != held.was_open => {
                    self.settle(brain, repo, number, &held)?;
                    brain.store.write(|tx| agree(tx, &held.task, held.is_open()))?;
                    went += 1;
                }
                _ => {}
            }
        }
        Ok(went)
    }

    fn create(&self, repo: &str, held: &Linked) -> Result<Issue> {
        let body = format!("{}\n\n{MARK}{} -->", held.body, held.task);
        let new = json!({ "title": held.title, "body": body.trim_start(), "labels": [self.settings.label] });
        let answer = self.http.send_once(&Request::post(self.url(repo, ""), new))?.json()?;
        Issue::read(&answer).ok_or_else(|| AdapterError::permanent("GitHub gave no issue back").into())
    }

    /// Closes the issue, or opens it again, and says what was noted here.
    fn settle(&self, brain: &Brain, repo: &str, number: i64, held: &Linked) -> Result<()> {
        let sql = "select who, note from task_event where task_id = ?1 and what in ('done', 'dropped') order by ord desc limit 1";
        let noted: Option<(String, String)> = brain.store.read(|db| {
            Ok(db.query_row(sql, [&held.task], |row| Ok((row.get(0)?, row.get(1)?))).optional()?)
        })?;
        let may_say = |who: &str| self.settings.agents || !brain.config.agents.contains_key(who);
        if let Some((who, note)) =
            noted.filter(|(who, note)| !held.is_open() && !note.is_empty() && may_say(who))
        {
            let said = json!({ "body": format!("{note}\n\n({who}, in Fabula)") });
            self.http.send_once(&Request::post(self.url(repo, &format!("/{number}/comments")), said))?;
        }
        let state = match held.state.as_str() {
            "done" => json!({ "state": "closed", "state_reason": "completed" }),
            "dropped" => json!({ "state": "closed", "state_reason": "not_planned" }),
            _ => json!({ "state": "open" }),
        };
        self.http.send_once(&Request::patch(self.url(repo, &format!("/{number}")), state))?;
        Ok(())
    }
}

fn agree(tx: &Transaction<'_>, task: &str, open: bool) -> Result<()> {
    tx.execute("update task_issue set open = ?2 where task_id = ?1", params![task, open])?;
    Ok(())
}

/// The tasks tied to a repository, or the one tied to an issue of it.
fn linked(db: &fabula_core::rusqlite::Connection, repo: &str, number: Option<i64>) -> Result<Vec<Linked>> {
    let mut statement = db.prepare(
        "select t.id, g.number, t.title, t.body, t.state, g.open, t.hidden from task_issue g join task t on t.id = g.task_id
         where g.repo = ?1 and (?2 is null or g.number = ?2) order by t.made_at, t.id",
    )?;
    let rows = statement.query_map(params![repo, number], |row| {
        Ok(Linked {
            task: row.get(0)?,
            number: row.get(1)?,
            title: row.get(2)?,
            body: row.get(3)?,
            state: row.get(4)?,
            was_open: row.get(5)?,
            hidden: row.get(6)?,
        })
    })?;
    Ok(rows.collect::<fabula_core::rusqlite::Result<_>>()?)
}
