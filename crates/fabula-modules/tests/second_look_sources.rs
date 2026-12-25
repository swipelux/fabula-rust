//! What a second review found in what sources say of their readers, and must not come back.
#![cfg(all(feature = "mail", feature = "calendar"))]
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::sync::{Arc, Mutex};

use bench::Bench;
use fabula_core::Stop;
use fabula_testkit::{FakeApi, Told};
use jiff::SignedDuration;
use serde_json::{Value, json};

// ---- Slack

#[derive(Clone)]
struct Room {
    id: &'static str,
    name: &'static str,
    private: bool,
    members: Vec<&'static str>,
    says: &'static str,
    /// It was said again on each of so many days.
    days: i64,
}

#[derive(Clone, Default)]
struct Space {
    rooms: Vec<Room>,
    /// `conversations.members` answers with this error.
    refuses: Option<&'static str>,
}

fn workspace(space: Arc<Mutex<Space>>) -> FakeApi {
    FakeApi::start(move |asked| {
        let space = space.lock().unwrap().clone();
        let param = |name: &str| asked.param(name).unwrap_or_default().to_owned();
        let room = || space.rooms.iter().find(|room| room.id == param("channel")).unwrap().clone();
        Told::json(&match asked.path.as_str() {
            "/conversations.list" => {
                let all = space
                    .rooms
                    .iter()
                    .filter(|room| !room.private || param("types").contains("private_channel"));
                let all = all.map(|room| json!({ "id": room.id, "name": room.name, "is_member": true, "is_private": room.private }));
                json!({ "ok": true, "channels": all.collect::<Vec<_>>() })
            }
            "/conversations.members" => match space.refuses {
                Some(error) => json!({ "ok": false, "error": error }),
                None => json!({ "ok": true, "members": room().members }),
            },
            "/users.info" => {
                let email = if param("user") == "UANN" { "ann@acme.test" } else { "ben@acme.test" };
                json!({ "ok": true, "user": { "real_name": param("user"), "profile": { "email": email } } })
            }
            "/conversations.history" => {
                let at = 1_767_520_800_i64;
                let oldest: i64 = param("oldest").parse().unwrap_or_default();
                let days = (0..room().days).map(|day| at - day * 86_400).filter(|at| *at >= oldest);
                let said = days
                    .map(|at| json!({ "ts": format!("{at}.000100"), "user": "UANN", "text": room().says }));
                json!({ "ok": true, "messages": said.collect::<Vec<_>>() })
            }
            _ => json!({ "ok": true }),
        })
    })
}

fn slack(space: &Arc<Mutex<Space>>) -> (Bench, FakeApi) {
    let api = workspace(space.clone());
    let config = format!(
        "[sources.chat]\nadapter = 'slack'\naudience = 'everyone'\nsecrets = {{ token = 'file:bot' }}\nconfig = {{ url = '{}', private = true }}\n",
        api.url
    );
    (Bench::with_files(&config, &[("bot", "xoxb")]), api)
}

fn collect(bench: &Bench, source: &str, full: bool) {
    bench.brain.collect(source, full, false, &Stop::default()).unwrap();
    bench.brain.work(&Stop::default()).unwrap();
}

fn hears(bench: &Bench, who: &str) -> String {
    format!(
        "{:?}",
        bench
            .rows(who, "select l.text from items i join lines l on l.item_id = i.id where i.source = 'chat'")
    )
}

const BOARD: Room = Room {
    id: "C1",
    name: "board",
    private: true,
    members: vec![],
    says: "The layoffs are in March.",
    days: 12,
};

/// The private channel is renamed, and a new public one takes its name. All that is held under the name gets the new one's readers.
#[test]
fn a_channel_that_takes_the_name_of_a_private_one_does_not_open_it() {
    let mut read = Vec::new();
    for full in [false, true] {
        let old = Room { members: vec!["UANN"], ..BOARD };
        let space = Arc::new(Mutex::new(Space { rooms: vec![old.clone()], refuses: None }));
        let (bench, _api) = slack(&space);
        collect(&bench, "chat", false);
        assert!(hears(&bench, "ann").contains("layoffs") && !hears(&bench, "ben").contains("layoffs"));
        let new = Room {
            id: "C2",
            name: "board",
            private: false,
            members: vec!["UANN", "UBEN"],
            says: "Which board shall we buy?",
            days: 1,
        };
        space.lock().unwrap().rooms = vec![Room { name: "board-2025", ..old }, new];
        bench.clock.advance(SignedDuration::from_hours(1));
        collect(&bench, "chat", full);
        assert!(hears(&bench, "ben").contains("shall we buy"));
        read.push((full, hears(&bench, "ben").contains("layoffs")));
    }
    assert_eq!(
        read,
        [(false, false), (true, false)],
        "whether ben reads it after a read of changes, and after a full one, of twelve days"
    );
}

/// The same with the old one archived away or the app no longer in it: only the new one is listed.
#[test]
fn a_public_channel_with_the_name_of_a_private_one_that_is_gone_does_not_open_it() {
    let old = Room { members: vec!["UANN"], ..BOARD };
    let space = Arc::new(Mutex::new(Space { rooms: vec![old], refuses: None }));
    let (bench, _api) = slack(&space);
    collect(&bench, "chat", false);
    let new = Room {
        id: "C2",
        name: "board",
        private: false,
        members: vec!["UBEN"],
        says: "Which board shall we buy?",
        days: 1,
    };
    space.lock().unwrap().rooms = vec![new];
    bench.clock.advance(SignedDuration::from_hours(1));
    collect(&bench, "chat", false);
    assert!(!hears(&bench, "ben").contains("layoffs"), "ben reads {}", hears(&bench, "ben"));
}

/// Slack says that the channel is private now and will not say who is in it.
#[test]
fn a_channel_made_private_whose_members_are_not_told_is_held() {
    let mut read = Vec::new();
    for error in ["missing_scope", "fetch_members_failed"] {
        let open = Room { private: false, members: vec!["UANN", "UBEN"], ..BOARD };
        let space = Arc::new(Mutex::new(Space { rooms: vec![open.clone()], refuses: None }));
        let (bench, _api) = slack(&space);
        collect(&bench, "chat", false);
        assert!(hears(&bench, "ben").contains("layoffs"));
        *space.lock().unwrap() = Space { rooms: vec![Room { private: true, ..open }], refuses: Some(error) };
        bench.clock.advance(SignedDuration::from_hours(1));
        collect(&bench, "chat", false);
        read.push((error, hears(&bench, "ben").contains("layoffs")));
    }
    assert_eq!(
        read,
        [("missing_scope", false), ("fetch_members_failed", false)],
        "whether ben still reads it"
    );
}

// ---- Google Calendar

fn calendars(events: impl Fn(&str) -> Vec<Value> + Send + Sync + 'static) -> FakeApi {
    FakeApi::start(move |asked| {
        if asked.path == "/token" {
            return Told::json(&json!({ "access_token": "t", "expires_in": 3600 }));
        }
        let user = asked.path.split('/').nth(2).unwrap().to_owned();
        let since = asked.param("updatedMin").unwrap_or_default().to_owned();
        let found: Vec<Value> =
            events(&user).into_iter().filter(|event| event["updated"].as_str().unwrap() >= &*since).collect();
        Told::json(&json!({ "updated": "2026-01-03T00:00:00Z", "items": found }))
    })
}

fn meeting(more: &Value) -> Value {
    let mut event = json!({ "id": "m1", "status": "confirmed", "updated": "2026-01-02T00:00:00Z", "summary": "Interview",
        "start": { "dateTime": "2026-01-07T10:00:00Z" }, "end": { "dateTime": "2026-01-07T10:30:00Z" },
        "organizer": { "email": "ann@acme.test" },
        "attendees": [{ "email": "ann@acme.test" }, { "email": "ben@acme.test" },
                      { "email": "eve@rival.test", "displayName": "Eve Moon" }] });
    event.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    event
}

fn calendar(api: &FakeApi, users: &str, read_by: &str) -> Bench {
    let config = format!(
        "[sources.cal]\nadapter = 'google_calendar'\naudience = 'everyone'\n\
         secrets = {{ client_id = 'file:key', client_secret = 'file:key', refresh_token = 'file:key' }}\n\
         config = {{ users = [{users}], url = '{0}', token_url = '{0}/token', read_by = '{read_by}' }}\n",
        api.url
    );
    Bench::with_files(&config, &[("key", "good")])
}

/// The host hid the guests from each other. Ben, a guest, sees no more in Google than that he is asked.
#[test]
fn guests_that_the_host_hid_from_each_other_stay_hidden() {
    let api = calendars(|_| vec![meeting(&json!({ "guestsCanSeeOtherGuests": false }))]);
    let bench = calendar(&api, "'ann@acme.test'", "participants");
    collect(&bench, "cal", false);
    assert_eq!(bench.rows("ann", "select title from items where source = 'cal'").len(), 1);
    let seen = format!("{:?}", bench.rows("ben", "select name from parties"));
    assert!(!seen.contains("Eve Moon"), "ben reads {seen}");
}

/// The host marked it as private. Later only the copy of a guest changed, which bears no such mark.
#[test]
fn a_private_meeting_stays_so_when_only_a_guests_copy_changed() {
    let later = Arc::new(Mutex::new(false));
    let changed = later.clone();
    let api = calendars(move |user| {
        let guest = user == "ben@acme.test";
        match (guest, *changed.lock().unwrap()) {
            (false, _) => vec![meeting(&json!({ "visibility": "private" }))],
            (true, false) => vec![meeting(&json!({}))],
            (true, true) => {
                vec![meeting(&json!({ "updated": "2026-01-04T00:00:00Z", "location": "Room 2" }))]
            }
        }
    });
    let bench = calendar(&api, "'ann@acme.test', 'ben@acme.test'", "audience");
    collect(&bench, "cal", false);
    let helper = |bench: &Bench| bench.rows("helper", "select title from items where source = 'cal'").len();
    assert_eq!(helper(&bench), 0);
    *later.lock().unwrap() = true;
    collect(&bench, "cal", false);
    assert_eq!(helper(&bench), 0, "one who was not asked to it reads it");
}

// ---- Tasks from GitHub

/// The operator gives the repository's tasks to owners only. Those that came before keep being shown to all, with every later change.
#[test]
fn tasks_of_a_repository_follow_the_audience_it_is_given() {
    let issue = Arc::new(Mutex::new(
        json!({ "number": 1, "title": "Fix the dome", "body": "It leaks.", "state": "open",
        "updated_at": "2026-01-05T09:00:00Z", "html_url": "https://hub.test/1", "user": { "login": "vic" } }),
    ));
    let held = issue.clone();
    let api = FakeApi::start(move |_| Told::json(&json!([held.lock().unwrap().clone()])));
    let settings = |audience: &str| {
        format!(
            "[modules.tasks.github]\ntoken = 'file:key'\nrepos = ['acme/app']\naudience = '{audience}'\nurl = '{}'\n",
            api.url
        )
    };
    let sync = |bench: &Bench| {
        let job = bench.brain.registry.jobs.iter().find(|job| job.name() == "github_tasks").unwrap().clone();
        bench.brain.run_job(&*job, &Stop::default()).unwrap();
    };
    let bench = Bench::with_files(&settings("everyone"), &[("key", "k")]);
    sync(&bench);
    assert_eq!(bench.rows("ben", "select title from tasks").len(), 1);
    let bench = bench.restart(&settings("owners"));
    *issue.lock().unwrap() = json!({ "number": 1, "title": "Fix the dome", "body": "The client wants to sue us.", "state": "open",
        "updated_at": "2026-01-05T10:00:00Z", "html_url": "https://hub.test/1", "user": { "login": "vic" } });
    sync(&bench);
    let seen = format!("{:?}", bench.rows("ben", "select title, body from tasks"));
    assert!(!seen.contains("sue us"), "ben reads {seen}");
}
