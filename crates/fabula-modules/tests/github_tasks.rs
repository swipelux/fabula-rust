//! Tasks in step with GitHub issues. GitHub is stood in for by a small one that keeps issues in memory.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::sync::{Arc, Mutex};

use bench::Bench;
use fabula_core::Stop;
use fabula_testkit::{Asked, FakeApi, Told};
use jiff::SignedDuration;
use serde_json::{Value, json};

#[derive(Clone, Default)]
struct Hub {
    issues: Arc<Mutex<Vec<Value>>>,
    /// Requests that changed something.
    writes: Arc<Mutex<Vec<String>>>,
    /// The next issue that is made is made, but we are not told.
    drops: Arc<Mutex<bool>>,
}

impl Hub {
    fn tick(&self) -> String {
        format!(
            "2026-01-05T09:00:{:02}Z",
            self.writes.lock().unwrap().len() + self.issues.lock().unwrap().len()
        )
    }

    fn put(&self, title: &str, body: &str) -> usize {
        let now = self.tick();
        let mut issues = self.issues.lock().unwrap();
        let number = issues.len() + 1;
        issues.push(
            json!({ "number": number, "title": title, "body": body, "state": "open", "updated_at": now,
                            "html_url": format!("https://hub.test/{number}"), "user": { "login": "vic" } }),
        );
        number
    }

    fn change(&self, number: usize, change: &Value) {
        self.writes.lock().unwrap().push(format!("{number} {change}"));
        let now = self.tick();
        let issue = &mut self.issues.lock().unwrap()[number - 1];
        issue.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
        issue["updated_at"] = json!(now);
    }

    fn answer(&self, asked: &Asked) -> Told {
        let rest = asked.path.strip_prefix("/repos/acme/app/issues").unwrap();
        let body: Value = serde_json::from_str(&asked.body).unwrap_or_default();
        let number = rest.split('/').nth(1).and_then(|number| number.parse::<usize>().ok());
        match (number, rest.ends_with("/comments"), body.is_object()) {
            (Some(number), true, _) => {
                self.writes.lock().unwrap().push(format!("{number} said {}", body["body"]))
            }
            (Some(number), false, _) => self.change(number, &body),
            (None, _, true) => {
                assert_eq!(body["labels"], json!(["fabula"]));
                let number = self.put(body["title"].as_str().unwrap(), body["body"].as_str().unwrap());
                self.writes.lock().unwrap().push(format!("{number} made"));
                if std::mem::take(&mut *self.drops.lock().unwrap()) {
                    return Told::status(500);
                }
                return Told::json(&self.issues.lock().unwrap()[number - 1]);
            }
            (None, ..) => {
                assert_eq!(asked.param("labels"), Some("fabula"));
                let since = asked.param("since").unwrap_or_default();
                let issues = self.issues.lock().unwrap();
                let found = issues.iter().filter(|issue| issue["updated_at"].as_str().unwrap() >= since);
                return Told::json(&found.cloned().collect());
            }
        }
        Told::json(&json!({}))
    }
}

struct Pair {
    hub: Hub,
    bench: Bench,
    _api: FakeApi,
}

fn pair() -> Pair {
    let hub = Hub::default();
    let answers = hub.clone();
    let api = FakeApi::start(move |asked| answers.answer(asked));
    let settings =
        format!("[modules.tasks.github]\ntoken = 'file:key'\nrepos = ['acme/app']\nurl = '{}'\n", api.url);
    Pair { hub, bench: Bench::with_files(&settings, &[("key", "k")]), _api: api }
}

impl Pair {
    fn sync(&self) -> fabula_core::Result<String> {
        let job =
            self.bench.brain.registry.jobs.iter().find(|job| job.name() == "github_tasks").unwrap().clone();
        self.bench.clock.advance(SignedDuration::from_mins(6));
        self.bench.brain.run_job(&*job, &Stop::default())
    }

    fn tasks(&self) -> Vec<Value> {
        self.bench.rows("ben", "select id, title, state, made_by, url from tasks order by made_at, id")
    }

    fn run(&self, arguments: Value) -> fabula_core::Result<Value> {
        self.bench.run("ben", "tasks", arguments)
    }
}

#[test]
fn an_issue_is_a_task_and_done_here_is_closed_there() {
    let pair = pair();
    pair.hub.put("Fix the dome", "It leaks.");
    pair.sync().unwrap();
    let tasks = pair.tasks();
    assert_eq!((&tasks[0]["title"], &tasks[0]["made_by"]), (&json!("Fix the dome"), &json!("github:vic")));
    let id = tasks[0]["id"].clone();
    pair.run(json!({ "do": "claim", "id": id })).unwrap();
    pair.run(json!({ "do": "done", "id": id, "note": "New seal." })).unwrap();
    pair.sync().unwrap();
    let issue = pair.hub.issues.lock().unwrap()[0].clone();
    assert_eq!((&issue["state"], &issue["state_reason"]), (&json!("closed"), &json!("completed")));
    assert!(pair.hub.writes.lock().unwrap().iter().any(|write| write.contains("New seal.")));
    let writes = pair.hub.writes.lock().unwrap().len();
    pair.sync().unwrap();
    pair.sync().unwrap();
    assert_eq!(pair.hub.writes.lock().unwrap().len(), writes, "nothing goes round in circles");
    assert_eq!(pair.tasks()[0]["state"], "done");
}

#[test]
fn what_changes_there_changes_here_and_the_later_word_stands() {
    let pair = pair();
    let number = pair.hub.put("Fix the dome", "It leaks.");
    pair.sync().unwrap();
    pair.hub.change(
        number,
        &json!({ "title": "Fix the big dome", "state": "closed", "state_reason": "not_planned" }),
    );
    pair.sync().unwrap();
    assert_eq!(
        (&pair.tasks()[0]["title"], &pair.tasks()[0]["state"]),
        (&json!("Fix the big dome"), &json!("dropped"))
    );
    pair.hub.change(number, &json!({ "state": "open" }));
    pair.sync().unwrap();
    assert_eq!(pair.tasks()[0]["state"], "open");
    // Closed there while someone here still holds it: over is over.
    pair.run(json!({ "do": "claim", "id": pair.tasks()[0]["id"] })).unwrap();
    pair.hub.change(number, &json!({ "state": "closed", "state_reason": "completed" }));
    pair.sync().unwrap();
    assert_eq!(pair.tasks()[0]["state"], "done");
}

#[test]
fn a_task_goes_there_only_when_it_is_told_to_and_only_once() {
    let pair = pair();
    pair.run(json!({ "do": "add", "title": "Ours alone" })).unwrap();
    pair.run(json!({ "do": "add", "title": "For both", "body": "Words.", "repo": "acme/app" })).unwrap();
    // It is made there, and the answer is lost on its way.
    *pair.hub.drops.lock().unwrap() = true;
    assert!(pair.sync().is_err());
    pair.sync().unwrap();
    pair.sync().unwrap();
    let issues = pair.hub.issues.lock().unwrap().clone();
    assert_eq!((issues.len(), &issues[0]["title"]), (1, &json!("For both")));
    let tasks = pair.tasks();
    assert_eq!(tasks.len(), 2, "{tasks:?}");
    assert_eq!(tasks.iter().filter(|task| task["url"].is_string()).count(), 1);
}

#[test]
fn a_task_for_few_does_not_go_where_more_people_read() {
    let pair = pair();
    let private = json!({ "do": "add", "title": "Sell", "repo": "acme/app", "audience": "owners" });
    let refused = pair.bench.run("ann", "tasks", private).unwrap_err().to_string();
    assert!(refused.contains("only tasks for `everyone`"), "{refused}");
    let elsewhere =
        pair.run(json!({ "do": "add", "title": "x", "repo": "acme/other" })).unwrap_err().to_string();
    assert!(elsewhere.contains("no repository"), "{elsewhere}");
}
