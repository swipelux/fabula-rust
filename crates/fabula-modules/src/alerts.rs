//! Tells the operator when something needs them, once, and when it is over. It tells what `fabula status` does: names of sources and
//! counts, never a text of the company.

use std::collections::BTreeMap;
use std::time::Duration;

use fabula_core::http::{Http, Request};
use fabula_core::protocol::AdapterError;
use fabula_core::registry::Job;
use fabula_core::rusqlite::params;
use fabula_core::status::{Status, Trouble};
use fabula_core::{Brain, Error, Manifest, Module, Registry, Result, Setup, Stop};
use jiff::SignedDuration;
use serde::Deserialize;
use serde_json::json;

use crate::command;

const TABLES: &[&str] = &["create table alert (
    about text primary key,
    what text not null,
    since text not null,
    -- Null while it is too fresh to tell.
    told_at text
) strict, without rowid;"];

const AT: &str = "modules.alerts";
const NAME: &str = "alerts";

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// `env:` or `file:`. An address that takes `{"text": …}`: an incoming webhook of Slack, Mattermost or Google Chat.
    webhook: Option<String>,
    /// Or a program, which gets the text on its standard input.
    #[serde(default)]
    command: Vec<String>,
    /// What is over sooner than this is not told.
    #[serde(default = "thirty")]
    after_minutes: i64,
    /// Told again when it still lasts after so many hours.
    #[serde(default = "day")]
    again_hours: i64,
    /// `env:` or `file:`. An address that is asked every few minutes for as long as Fabula works, for a watcher elsewhere that tells
    /// when the asking stops: healthchecks.io, Uptime Kuma.
    alive: Option<String>,
}

const fn thirty() -> i64 {
    30
}
const fn day() -> i64 {
    24
}

pub struct Alerts;

impl Module for Alerts {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: NAME,
            about: "Tells you when something needs you and when it is over: to a webhook or a program of yours",
            needs: &[],
            default_on: false,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let settings: Settings = setup.settings()?;
        if settings.webhook.is_none() && settings.command.is_empty() && settings.alive.is_none() {
            return Err(Error::config(AT, "say where to tell it: `webhook`, `command` or `alive`"));
        }
        let secret = |name: &str, held: &Option<String>| {
            let read = |one: &String| setup.config.secret(&format!("{AT}.{name}"), one);
            held.as_ref().map(read).transpose()
        };
        let company = setup.config.company.name.clone();
        let (webhook, alive) = (secret("webhook", &settings.webhook)?, secret("alive", &settings.alive)?);
        registry.tables(NAME, TABLES);
        registry.job(Tell {
            settings,
            webhook,
            alive,
            company,
            http: Http::with_timeout(Duration::from_secs(30)),
        });
        Ok(())
    }
}

struct Tell {
    settings: Settings,
    webhook: Option<String>,
    alive: Option<String>,
    company: String,
    http: Http,
}

struct Held {
    what: String,
    since: String,
    told_at: Option<String>,
}

/// What to tell now, and what to write down when it was told.
#[derive(Default)]
struct News {
    lines: Vec<String>,
    told: Vec<String>,
    over: Vec<String>,
}

impl Job for Tell {
    fn name(&self) -> &'static str {
        NAME
    }

    fn every(&self) -> Duration {
        Duration::from_secs(300)
    }

    fn run(&self, brain: &Brain, _: &Stop) -> Result<String> {
        // This job's own failure cannot be told by itself: `fabula status` and the watcher elsewhere tell it.
        let troubles: Vec<Trouble> = Status::of(brain)?
            .troubles
            .into_iter()
            .filter(|one| one.about != format!("job {NAME}"))
            .collect();
        let news = self.news(brain, &troubles)?;
        if !news.lines.is_empty() {
            self.tell(brain, &format!("Fabula of {}\n{}", self.company, news.lines.join("\n")))?;
            let now = brain.store.clock.stamp();
            brain.store.write(|tx| {
                for about in &news.told {
                    tx.execute("update alert set told_at = ?2 where about = ?1", [about, &now])?;
                }
                for about in &news.over {
                    tx.execute("delete from alert where about = ?1", [about])?;
                }
                Ok(())
            })?;
        }
        if let Some(alive) = &self.alive {
            let asked = self.http.once(&Request::get(alive))?;
            if asked.status >= 300 {
                let what = format!("the watcher elsewhere answered {}", asked.status);
                return Err(AdapterError::transient(what).into());
            }
        }
        Ok(format!("{} things need you, {} told", troubles.len(), news.lines.len()))
    }
}

impl Tell {
    fn news(&self, brain: &Brain, troubles: &[Trouble]) -> Result<News> {
        let clock = &brain.store.clock;
        let now = clock.stamp();
        let ripe = clock.stamp_in(-SignedDuration::from_mins(self.settings.after_minutes));
        let again = clock.stamp_in(-SignedDuration::from_hours(self.settings.again_hours));
        let held = brain.store.write(|tx| {
            for one in troubles {
                tx.execute(
                    "insert into alert (about, what, since) values (?1, ?2, ?3)
                     on conflict (about) do update set what = excluded.what",
                    params![one.about, one.what, now],
                )?;
            }
            // What was over before anyone was told is forgotten.
            let abouts: Vec<&str> = troubles.iter().map(|one| one.about.as_str()).collect();
            tx.execute(
                "delete from alert where told_at is null and about not in (select value from json_each(?1))",
                [serde_json::to_string(&abouts)?],
            )?;
            let mut statement = tx.prepare("select about, what, since, told_at from alert")?;
            let rows = statement.query_map([], |row| {
                Ok((row.get(0)?, Held { what: row.get(1)?, since: row.get(2)?, told_at: row.get(3)? }))
            })?;
            Ok(rows.collect::<fabula_core::rusqlite::Result<BTreeMap<String, Held>>>()?)
        })?;
        let mut news = News::default();
        for (about, held) in held {
            let Some(trouble) = troubles.iter().find(|one| one.about == about) else {
                news.lines.push(format!("Over: {}", held.what));
                news.over.push(about);
                continue;
            };
            let due = match &held.told_at {
                None => held.since <= ripe,
                Some(told_at) => *told_at <= again,
            };
            if due {
                let since = held.since.get(..16).unwrap_or_default().replace('T', " ");
                news.lines.push(format!("Needs you since {since} UTC: {}\n  {}", trouble.what, trouble.fix));
                news.told.push(about);
            }
        }
        Ok(news)
    }

    fn tell(&self, brain: &Brain, text: &str) -> Result<()> {
        if let Some(webhook) = &self.webhook {
            let answer = self.http.once(&Request::post(webhook, json!({ "text": text })))?;
            if answer.status >= 300 {
                return Err(AdapterError::transient(format!("the webhook answered {}", answer.status)).into());
            }
        }
        if !self.settings.command.is_empty() {
            command::run(&brain.root(), &self.settings.command, text, Duration::from_secs(60))?;
        }
        Ok(())
    }
}
