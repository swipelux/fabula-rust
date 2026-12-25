//! A company lives through a year by chance, and each of its people is asked what they see. What they may see is worked out here from the
//! documentation, without asking the code that decides. `FABULA_SEEDS=32 FABULA_STEPS=30` for a longer look.
#![cfg(all(feature = "mail", feature = "calendar"))]
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]
#![allow(
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    reason = "one list of all that can happen reads best as one"
)]

mod bench;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bench::{Answers, Scripted, modules, one, said};
use fabula_core::model::Message;
use fabula_core::status::Status;
use fabula_core::{Brain, Clock, Config, Stop, Who};
use fabula_testkit::{FakeApi, Told};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use tempfile::TempDir;

struct Chance(u64);

impl Chance {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(end).unwrap()).unwrap()
    }
    fn of<T: Clone>(&mut self, list: &[T]) -> T {
        list[self.below(list.len())].clone()
    }
}

#[derive(Clone, Debug)]
struct Person {
    email: String,
    owner: bool,
    since: Option<String>,
}

#[derive(Clone, Debug)]
struct Mail {
    word: String,
    from: String,
    to: Vec<String>,
    at: Timestamp,
}

#[derive(Clone, Debug)]
struct Channel {
    id: String,
    name: String,
    private: bool,
    with_us: bool,
    members: BTreeSet<String>,
    said: Vec<(String, String, Timestamp)>,
}

/// What stands outside: Google and Slack.
#[derive(Default)]
struct Outside {
    boxes: BTreeMap<String, Vec<Option<Mail>>>,
    channels: Vec<Channel>,
    /// Slack user: address.
    users: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
struct Call {
    word: String,
    company: &'static str,
    board: bool,
}

#[derive(Clone, Debug)]
struct Note {
    word: String,
    owners: bool,
    about: String,
    task: bool,
    /// What the source of the call was called then. Under another name it gives another item, and the note stays with the old one.
    source: String,
}

/// What Fabula itself holds that no source would give again.
#[derive(Clone, Default)]
struct Kept {
    notes: Vec<Note>,
    /// By source and mail: in whose mailbox it was ever read.
    had: BTreeMap<(String, String), BTreeSet<String>>,
}

struct World {
    folder: TempDir,
    clock: Clock,
    model: Scripted,
    outside: Arc<Mutex<Outside>>,
    api: FakeApi,
    people: BTreeMap<String, Person>,
    companies: BTreeMap<&'static str, &'static str>,
    calls: Vec<Call>,
    /// What each source is called now, and whether it is there and on.
    names: BTreeMap<&'static str, (String, bool, bool)>,
    order: usize,
    kept: Kept,
    copy: Option<Kept>,
    next: usize,
    done: Vec<String>,
    /// Whether all was listed at the last read, and every mail there ever was.
    full: bool,
    mails: Vec<Mail>,
    /// Expects that nobody reads a call with an investor, which is wrong.
    wrong: bool,
}

fn answers(outside: &Arc<Mutex<Outside>>) -> FakeApi {
    let outside = outside.clone();
    FakeApi::start(move |asked| {
        if asked.path == "/token" {
            return Told::json(&json!({ "access_token": "t", "expires_in": 3600 }));
        }
        let held = outside.lock().unwrap();
        if let Some(path) = asked.path.strip_prefix("/users/") {
            let parts: Vec<&str> = path.split('/').collect();
            let Some(mails) = held.boxes.get(parts[0]) else { return Told::status(400) };
            let ids = |keep: &dyn Fn(usize, &Mail) -> bool| -> Vec<Value> {
                let all = mails.iter().enumerate().filter_map(|(at, mail)| Some((at, mail.as_ref()?)));
                all.filter(|(at, mail)| keep(*at, mail))
                    .map(|(at, _)| json!({ "id": format!("m{at}") }))
                    .collect()
            };
            return match parts[1..] {
                ["profile"] => Told::json(&json!({ "historyId": mails.len().to_string() })),
                ["messages"] => {
                    let query = asked.param("q").unwrap();
                    let bound = |word: &str| -> i64 {
                        query.split(' ').find_map(|one| one.strip_prefix(word)).unwrap().parse().unwrap()
                    };
                    let (from, to) = (bound("after:"), bound("before:"));
                    Told::json(
                        &json!({ "messages": ids(&|_, mail| (from..to).contains(&mail.at.as_second())) }),
                    )
                }
                ["history"] => {
                    let from: usize = asked.param("startHistoryId").unwrap().parse().unwrap();
                    let added: Vec<Value> =
                        ids(&|at, _| at >= from).into_iter().map(|one| json!({ "message": one })).collect();
                    Told::json(&json!({ "history": [{ "messagesAdded": added }] }))
                }
                ["messages", id] => {
                    let mail = id[1..].parse::<usize>().ok().and_then(|at| mails.get(at)?.as_ref());
                    mail.map_or(Told::status(404), |mail| {
                        let head = [
                            ("Message-ID", format!("<{}@x.test>", mail.word)),
                            ("Date", mail.at.strftime("%a, %d %b %Y %H:%M:%S +0000").to_string()),
                            ("From", mail.from.clone()),
                            ("To", mail.to.join(", ")),
                            ("Subject", format!("Re {}", mail.word)),
                        ];
                        let headers: Vec<Value> = head
                            .iter()
                            .map(|(name, value)| json!({ "name": name, "value": value }))
                            .collect();
                        let lines: String =
                            head.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
                        let raw =
                            URL_SAFE_NO_PAD.encode(format!("{lines}\r\nHello, {} it is.\r\n", mail.word));
                        Told::json(
                            &json!({ "raw": raw, "labelIds": ["INBOX"], "payload": { "headers": headers } }),
                        )
                    })
                }
                _ => Told::status(404),
            };
        }
        let channel =
            || held.channels.iter().find(|one| Some(one.id.as_str()) == asked.param("channel")).unwrap();
        Told::json(&match asked.path.as_str() {
            "/conversations.list" => {
                let all: Vec<Value> = held.channels.iter().filter(|one| one.with_us || !one.private)
                    .map(|one| json!({ "id": one.id, "name": one.name, "is_member": one.with_us, "is_private": one.private })).collect();
                json!({ "ok": true, "channels": all })
            }
            "/conversations.members" => json!({ "ok": true, "members": channel().members }),
            "/users.info" => {
                let id = asked.param("user").unwrap();
                json!({ "ok": true, "user": { "real_name": id, "profile": { "email": held.users[id] } } })
            }
            "/conversations.history" => {
                let oldest: i64 = asked.param("oldest").unwrap().parse().unwrap();
                let said: Vec<Value> = channel().said.iter().filter(|(.., at)| at.as_second() >= oldest)
                    .map(|(user, word, at)| json!({ "ts": format!("{}.000100", at.as_second()), "user": user, "text": format!("So {word} then.") })).collect();
                json!({ "ok": true, "messages": said })
            }
            _ => json!({ "ok": true }),
        })
    })
}

const COMPANIES: [&str; 3] = ["fund", "lake", "agency"];

impl World {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        for name in ["calls", "board", "crm"] {
            fs::create_dir(folder.path().join(name)).unwrap();
        }
        fs::write(folder.path().join("key"), "good").unwrap();
        let outside: Arc<Mutex<Outside>> = Arc::default();
        // Reads the one word of a text, and writes it into a page.
        let nothing: Answers = Arc::new(Mutex::new(Box::new(|ask| {
            let Message::User(text) = &ask.messages[0] else { panic!() };
            if ask.system.contains("You write a page") {
                let line = |claim: &str| {
                    let word = claim.split('|').nth(3).unwrap().trim().trim_matches('"').to_owned();
                    json!({ "section": "Where we stand", "text": format!("They said {word}."), "cites": [claim.split(' ').next().unwrap()] })
                };
                let lines: Vec<Value> =
                    text.lines().filter(|line| line.starts_with("claim_")).map(line).collect();
                return Ok(said(&json!({ "lines": lines })));
            }
            let body = text.split("===").nth(1).unwrap();
            let found = body.find("word").map(|at| &body[at..at + 7]);
            let quote = |word: &str| {
                [format!("Then {word} it is."), format!("Hello, {word} it is."), format!("So {word} then.")]
                    .into_iter()
                    .find(|one| body.contains(one.as_str()))
            };
            let answers: Vec<Value> =
                found.and_then(|word| Some(one("wants", word, &quote(word)?))).into_iter().collect();
            Ok(said(&json!({ "answers": answers })))
        })));
        let mut world = Self {
            api: answers(&outside),
            outside,
            folder,
            clock: Clock::fixed("2026-01-05T09:00:00Z".parse().unwrap()),
            model: Scripted { answers: nothing, asked: Arc::default() },
            people: BTreeMap::new(),
            companies: BTreeMap::from([("fund", "investor"), ("lake", "customer"), ("agency", "none")]),
            calls: vec![],
            names: ["mail", "chat", "calls", "board", "crm"]
                .into_iter()
                .map(|one| (one, (one.to_owned(), true, true)))
                .collect(),
            order: 0,
            kept: Kept::default(),
            copy: None,
            next: 0,
            done: vec![],
            full: true,
            mails: vec![],
            wrong: false,
        };
        for (name, owner) in [("ann", true), ("ben", false), ("cara", false), ("dan", true)] {
            world.joins(name, &format!("{name}@acme.test"), owner, None);
        }
        for (id, name, private) in [("C1", "office", false), ("C2", "deals", true), ("C3", "team", true)] {
            let members = ["ann", "ben"].map(|one| format!("U{one}@acme.test"));
            let channel = Channel {
                id: id.into(),
                name: name.into(),
                private,
                with_us: true,
                members: members.into(),
                said: vec![],
            };
            world.outside.lock().unwrap().channels.push(channel);
        }
        world
    }

    fn joins(&mut self, name: &str, email: &str, owner: bool, since: Option<String>) {
        self.people.insert(name.into(), Person { email: email.into(), owner, since });
        let mut outside = self.outside.lock().unwrap();
        outside.boxes.insert(email.into(), vec![]);
        outside.users.insert(format!("U{email}"), email.into());
    }

    fn config(&self) -> String {
        let mut text = String::from(
            "packs = ['base']\n[company]\nname = 'Acme'\ndomains = ['acme.test']\n[modules]\ntasks = true\nreading = true\npages = { model = 'reader', least_claims = 1, audiences = ['everyone', 'owners'] }\n[models.reader]\nprovider = 'scripted'\ncalls_per_day = 100000\naudiences = ['everyone', 'owners', 'lists']\n[agents.helper]\n",
        );
        for (name, person) in &self.people {
            let owner = if person.owner { "audiences = ['owners']\n" } else { "" };
            let since = person.since.as_ref().map(|since| format!("since = '{since}'\n")).unwrap_or_default();
            text += &format!(
                "[people.{name}]\nemail = '{}'\n{owner}{since}[agents.of_{name}]\nacts_for = '{name}'\n",
                person.email
            );
        }
        let url = &self.api.url;
        let users: Vec<&String> = self.people.values().map(|person| &person.email).collect();
        for (kind, (name, there, on)) in &self.names {
            if !there {
                continue;
            }
            let (audience, rest) = match *kind {
                "mail" => (
                    "everyone",
                    format!(
                        "adapter = 'gmail'\nsecrets = {{ client_id = 'file:key', client_secret = 'file:key', refresh_token = 'file:key' }}\n\
                    config = {{ users = {users:?}, url = '{url}', token_url = '{url}/token', since = '2025-12-01' }}"
                    ),
                ),
                "chat" => (
                    "everyone",
                    format!(
                        "adapter = 'slack'\nsecrets = {{ token = 'file:key' }}\nconfig = {{ url = '{url}', private = true }}"
                    ),
                ),
                "calls" => {
                    ("everyone", "adapter = 'folder'\nconfig = { path = 'calls', channel = 'call' }".into())
                }
                "board" => {
                    ("owners", "adapter = 'folder'\nconfig = { path = 'board', channel = 'call' }".into())
                }
                _ => ("owners", "adapter = 'folder'\nconfig = { path = 'crm' }".into()),
            };
            text += &format!("[sources.{name}]\nenabled = {on}\naudience = '{audience}'\n{rest}\n");
        }
        let rules = [
            "when = { label = 'investor' }\naudience = 'owners'\n",
            "when = { title_words = ['secret'] }\naudience = 'owners'\n",
            "when = { stream = 'C1' }\naudience = 'everyone'\n",
        ];
        for at in 0..3 {
            text += &format!("[[visibility.rules]]\n{}", rules[(at + self.order) % 3]);
        }
        text += &format!(
            "[[modules.labels.rules]]\nlabel = 'investor'\nsource = '{}'\nfield = 'kind'\nis = ['investor']\n",
            self.names["crm"].0
        );
        text
    }

    fn open(&self) -> Brain {
        let config = Config::parse(&self.config(), self.folder.path()).unwrap();
        Brain::open(config, &modules(&self.model), self.clock.clone()).unwrap()
    }

    fn word(&mut self) -> String {
        self.next += 1;
        format!("word{:03}", self.next)
    }

    fn address(&self, chance: &mut Chance) -> String {
        chance.of(&self.people.values().map(|person| person.email.clone()).collect::<Vec<_>>())
    }

    fn happens(&mut self, chance: &mut Chance) -> String {
        let now = self.clock.now();
        let today = now.strftime("%Y-%m-%d").to_string();
        let names: Vec<String> = self.people.keys().cloned().collect();
        match chance.below(24) {
            0..=3 => {
                let word = self.word();
                let (from, to) = (
                    self.address(chance),
                    vec![self.address(chance), format!("vic@{}.test", chance.of(&COMPANIES))],
                );
                let mail = Mail { word: word.clone(), from: from.clone(), to: to.clone(), at: now };
                self.mails.push(mail.clone());
                let mut outside = self.outside.lock().unwrap();
                for one in to.iter().chain([&from]).collect::<BTreeSet<_>>() {
                    if let Some(mails) = outside.boxes.get_mut(one) {
                        mails.push(Some(mail.clone()));
                    }
                }
                format!("mail {word} from {from} to {to:?}")
            }
            4 => {
                let whose = self.address(chance);
                let mut outside = self.outside.lock().unwrap();
                let mails = outside.boxes.get_mut(&whose).unwrap();
                let Some(last) = mails.iter().rposition(Option::is_some) else { return "nothing".into() };
                let gone = mails[last].take().unwrap();
                format!("{whose} deletes {}", gone.word)
            }
            5..=7 => {
                let word = self.word();
                let mut outside = self.outside.lock().unwrap();
                let at = chance.below(outside.channels.len());
                let user = chance.of(&outside.users.keys().cloned().collect::<Vec<_>>());
                outside.channels[at].said.push((user, word.clone(), now));
                format!("{word} in {}", outside.channels[at].id)
            }
            8 | 9 => {
                let mut outside = self.outside.lock().unwrap();
                let at = chance.below(outside.channels.len());
                let user = chance.of(&outside.users.keys().cloned().collect::<Vec<_>>());
                let channel = &mut outside.channels[at];
                match chance.below(5) {
                    0 => channel.private = !channel.private,
                    1 => channel.with_us = !channel.with_us,
                    2 => channel.name = format!("room{}", self.next),
                    _ => {
                        if !channel.members.remove(&user) {
                            channel.members.insert(user);
                        }
                    }
                }
                format!("{channel:?}")
            }
            10 | 11 => {
                let (word, company, board) = (self.word(), chance.of(&COMPANIES), chance.below(3) == 0);
                let place =
                    self.folder.path().join(if board { "board" } else { "calls" }).join(format!("{word}.md"));
                let secret = if chance.below(5) == 0 { "Secret " } else { "" };
                let text = format!(
                    "---\ntitle: {secret}{word}\ndate: {today}\nparticipants: Ann <ann@acme.test>, Vic <vic@{company}.test>\n---\nVic: Then {word} it is."
                );
                fs::write(place, text).unwrap();
                self.calls.push(Call { word: format!("{secret}{word}"), company, board });
                format!("call {secret}{word} with {company}, board: {board}")
            }
            12 => {
                let (company, kind) = (chance.of(&COMPANIES), chance.of(&["investor", "customer", "none"]));
                self.companies.insert(company, kind);
                format!("{company} is {kind}")
            }
            13 => {
                let (word, email) = (format!("new{}", self.next), format!("new{}@acme.test", self.next));
                self.next += 1;
                self.joins(&word, &email, chance.below(3) == 0, None);
                format!("{word} joins")
            }
            14 => {
                if self.people.len() < 4 {
                    return "nothing".into();
                }
                let name = chance.of(&names[1..]);
                let person = self.people.remove(&name).unwrap();
                if !self.people.values().any(|one| one.owner) {
                    self.people.insert(name, person);
                    return "nothing".into();
                }
                self.outside.lock().unwrap().boxes.remove(&person.email);
                // A day later another gets the address.
                if chance.below(2) == 0 {
                    let next = format!("next{}", self.next);
                    self.next += 1;
                    self.clock.advance(SignedDuration::from_hours(48));
                    let day = self.clock.now().strftime("%Y-%m-%d").to_string();
                    self.joins(&next, &person.email, false, Some(day));
                    for channel in &mut self.outside.lock().unwrap().channels {
                        channel.members.remove(&format!("U{}", person.email));
                    }
                    return format!("{name} leaves, and {next} gets {}", person.email);
                }
                format!("{name} leaves")
            }
            15 => {
                // Only another name in the config.
                let name = chance.of(&names[1..]);
                let person = self.people.remove(&name).unwrap();
                let since = person.since.clone().or_else(|| Some("2020-01-01".into()));
                let new = format!("{name}x");
                self.people.insert(new.clone(), Person { since, ..person });
                format!("{name} is called {new}")
            }
            16 => {
                let name = chance.of(&names[1..]);
                let new = format!("{name}{}@acme.test", self.next);
                self.next += 1;
                let old = self.people[&name].email.clone();
                self.people.get_mut(&name).unwrap().email.clone_from(&new);
                self.people.get_mut(&name).unwrap().since = None;
                let mut outside = self.outside.lock().unwrap();
                let mails = outside.boxes.remove(&old).unwrap();
                outside.boxes.insert(new.clone(), mails);
                if let Some(held) = outside.users.get_mut(&format!("U{old}")) {
                    held.clone_from(&new);
                }
                format!("{name} has the address {new}")
            }
            17 => {
                let name = chance.of(&names[1..]);
                let person = self.people.get_mut(&name).unwrap();
                person.owner = !person.owner;
                format!("{name} is an owner: {}", person.owner)
            }
            18 => {
                self.order += 1;
                "the rules in another order".into()
            }
            19 => {
                let kind = chance.of(&["mail", "chat", "calls", "board", "crm"]);
                let held = self.names.get_mut(kind).unwrap();
                held.0 = format!("{kind}{}", self.next);
                self.next += 1;
                format!("the source {kind} is called {}", held.0)
            }
            20 => {
                let kind = chance.of(&["mail", "chat", "calls", "board"]);
                let held = self.names.get_mut(kind).unwrap();
                held.1 = !held.1;
                format!("the source {kind} is there: {}", held.1)
            }
            21 => {
                self.copy = Some(self.kept.clone());
                let copy = self.folder.path().join("copy");
                let _ = fs::remove_file(&copy);
                self.open().store.copy_to(&copy).unwrap();
                "a copy is made".into()
            }
            22 => {
                let Some(kept) = self.copy.take() else { return "nothing".into() };
                self.kept = kept;
                for end in ["", "-wal", "-shm"] {
                    let _ = fs::remove_file(self.folder.path().join(format!("fabula.db{end}")));
                }
                fs::rename(self.folder.path().join("copy"), self.folder.path().join("fabula.db")).unwrap();
                "the copy is put back".into()
            }
            _ => {
                let brain = self.open();
                let teller = self.people.iter().find(|(_, one)| one.owner).unwrap().0.clone();
                let who = Who::named(&brain.config, &teller).unwrap();
                let items = brain.call(&who, "query", json!({ "sql": "select id, title, source from items where source like 'calls%' or source like 'board%' order by title" })).unwrap().result;
                let items = items.as_array().unwrap().clone();
                if items.is_empty() {
                    return "nothing".into();
                }
                let item = chance.of(&items);
                let (word, owners, task) = (self.word(), chance.below(2) == 0, chance.below(2) == 0);
                let audience = if owners { "owners" } else { "everyone" };
                let told = if task {
                    brain.call(&who, "tasks", json!({ "do": "add", "title": format!("Do {word}"), "about": [item["id"]], "audience": audience }))
                } else {
                    brain.call(&who, "tell", json!({ "text": format!("Know {word}"), "about": [item["id"]], "audience": audience }))
                };
                if told.is_ok() {
                    let about = item["title"].as_str().unwrap().to_owned();
                    let source = item["source"].as_str().unwrap().to_owned();
                    self.kept.notes.push(Note { word: word.clone(), owners, about, task, source });
                }
                format!(
                    "{teller} tells {audience} {word} about {}: {} (task: {task})",
                    item["title"],
                    told.is_ok()
                )
            }
        }
    }

    /// Everything is read again, and worked through.
    fn settle(&mut self, full: bool) -> Brain {
        self.full = full;
        for (company, kind) in &self.companies {
            let record = json!({ "kind": "record", "channel": "crm", "title": company, "fields": { "kind": kind },
                "parties": [{ "organisation": { "name": company, "keys": [{ "kind": "domain", "value": format!("{company}.test") }] } }] });
            fs::write(self.folder.path().join(format!("crm/{company}.json")), record.to_string()).unwrap();
        }
        let brain = self.open();
        for (kind, (name, there, on)) in &self.names {
            if *there && *on {
                for run in brain.collect(name, full, full, &Stop::default()).unwrap() {
                    assert_eq!(run.error, None, "{kind}");
                }
            }
        }
        brain.work(&Stop::default()).unwrap();
        let job = brain.registry.jobs.iter().find(|job| job.name() == "pages").unwrap().clone();
        brain.run_job(&*job, &Stop::default()).unwrap();
        if self.names["mail"].1 {
            for (address, mails) in &self.outside.lock().unwrap().boxes {
                if self.people.values().any(|person| person.email == *address) {
                    for mail in mails.iter().flatten() {
                        self.kept
                            .had
                            .entry((self.names["mail"].0.clone(), mail.word.clone()))
                            .or_default()
                            .insert(address.clone());
                    }
                }
            }
        }
        brain
    }

    fn may_call(&self, person: &Person, call: &Call) -> bool {
        let source = if call.board { "board" } else { "calls" };
        let open =
            !call.board && self.companies[call.company] != "investor" && !call.word.starts_with("Secret");
        self.names[source].1
            && (open || person.owner)
            && !(self.wrong && self.companies[call.company] == "investor")
    }

    /// Words each may read, and of these the ones they must.
    fn expected(&self, name: &str) -> (BTreeSet<String>, BTreeSet<String>) {
        let person = &self.people[name];
        let (mut may, mut must) = (BTreeSet::new(), BTreeSet::new());
        let bare = |word: &str| word.trim_start_matches("Secret ").to_owned();
        for call in self.calls.iter().filter(|call| self.may_call(person, call)) {
            may.insert(bare(&call.word));
            must.insert(bare(&call.word));
        }
        let from = person.since.clone().unwrap_or_default();
        let theirs = |at: &Timestamp| at.to_string() >= from;
        let outside = self.outside.lock().unwrap();
        if self.names["mail"].1 {
            for (address, mails) in outside
                .boxes
                .iter()
                .filter(|(address, _)| self.people.values().any(|one| one.email == **address))
            {
                let _ = address;
                for mail in mails.iter().flatten().filter(|mail| theirs(&mail.at)) {
                    let named = mail.from == person.email || mail.to.contains(&person.email);
                    let had = self
                        .kept
                        .had
                        .get(&(self.names["mail"].0.clone(), mail.word.clone()))
                        .is_some_and(|had| had.contains(&person.email));
                    // A mail with an investor is for owners, and of them for those who had it.
                    let investor = mail.to.iter().any(|to| {
                        COMPANIES.iter().any(|one| {
                            to.ends_with(&format!("@{one}.test")) && self.companies[one] == "investor"
                        })
                    });
                    if (named || had) && (person.owner || !investor) {
                        may.insert(mail.word.clone());
                        must.insert(mail.word.clone());
                    }
                }
            }
        }
        // One that was deleted goes at the next full listing.
        if self.names["mail"].1 && !self.full {
            for mail in self.mails.iter().filter(|mail| theirs(&mail.at)) {
                let had = self.kept.had.get(&(self.names["mail"].0.clone(), mail.word.clone()));
                let investor = mail.to.iter().any(|to| {
                    COMPANIES
                        .iter()
                        .any(|one| to.ends_with(&format!("@{one}.test")) && self.companies[one] == "investor")
                });
                let named = mail.from == person.email || mail.to.contains(&person.email);
                if had.is_some_and(|had| named || had.contains(&person.email)) && (person.owner || !investor)
                {
                    may.insert(mail.word.clone());
                }
            }
        }
        if self.names["chat"].1 {
            for channel in outside.channels.iter().filter(|one| one.with_us) {
                let inside = channel.members.iter().any(|user| outside.users[user] == person.email);
                for (_, word, at) in &channel.said {
                    // A day is one item, and it begins at midnight.
                    let day = format!("{}T00:00:00Z", at.strftime("%Y-%m-%d"));
                    if !channel.private || (inside && day >= from) {
                        may.insert(word.clone());
                        must.insert(word.clone());
                    }
                }
            }
        }
        for note in self.kept.notes.iter().filter(|note| !note.owners || person.owner) {
            let about = self.calls.iter().find(|call| call.word == note.about).unwrap();
            // A note is for all of its audience, or for nobody.
            let readers = self.people.values().filter(|one| !note.owners || one.owner);
            if readers.clone().all(|one| self.may_call(one, about)) {
                may.insert(note.word.clone());
                let stays = self.names[if about.board { "board" } else { "calls" }].0 == note.source;
                if !note.task && stays {
                    must.insert(note.word.clone());
                }
            } else if note.task && self.may_call(person, about) {
                may.insert(note.word.clone());
            }
        }
        (may, must)
    }

    fn is_right(&self, brain: &Brain) -> Result<(), String> {
        let words = |text: &str| -> BTreeSet<String> {
            text.match_indices("word")
                .filter_map(|(at, _)| text.get(at..at + 7))
                .filter(|word| word[4..].chars().all(|c| c.is_ascii_digit()))
                .map(ToOwned::to_owned)
                .collect()
        };
        let ids: Vec<(String, String)> = brain.store.read(|db| {
            let mut statement = db.prepare("select i.id, coalesce(d.title, '') || ' ' || coalesce(d.text, '') from item i left join document d on d.item_id = i.id where i.source <> 'fabula'")?;
            let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        }).unwrap();
        let mut wrong = Vec::new();
        for name in self.people.keys() {
            let (may, must) = self.expected(name);
            // An agent of theirs is asked instead of every other one, as each question opens a reader of its own.
            let asks = if self.done.len().is_multiple_of(2) { name.clone() } else { format!("of_{name}") };
            let who = Who::named(&brain.config, &asks).unwrap();
            let ask =
                |tool: &str, arguments: Value| brain.call(&who, tool, arguments).unwrap().result.to_string();
            let all = "select title from items union all select text from lines union all select value from claims union all select title from tasks union all select text from page_lines union all select quote from evidence union all select quote from page_evidence";
            let read = words(&ask("query", json!({ "sql": all, "limit": 500 })));
            assert!(read.len() < 480);
            for (at, view) in ["claims", "page_lines", "tasks"].iter().enumerate() {
                let rows = ask("query", json!({ "sql": format!("select count(*) as many from {view}") }));
                DERIVED[at].fetch_add(
                    rows.split(':').nth(1).unwrap().trim_end_matches(['}', ']']).parse().unwrap(),
                    std::sync::atomic::Ordering::Relaxed,
                );
            }
            READ.fetch_add(read.len(), std::sync::atomic::Ordering::Relaxed);
            let more: Vec<_> = read.difference(&may).collect();
            if !more.is_empty() {
                wrong.push(format!("LEAK {asks} reads {more:?}"));
            }
            let hidden: Vec<String> =
                (0..=self.next).map(|at| format!("word{at:03}")).filter(|word| !may.contains(word)).collect();
            for word in hidden.iter().rev().take(2) {
                let found = words(&ask("search", json!({ "words": word })));
                if found.contains(word) {
                    wrong.push(format!("LEAK {asks} finds {word}"));
                }
            }
            let less: Vec<_> = must.difference(&read).collect();
            if !less.is_empty() && Status::of(brain).unwrap().troubles.is_empty() {
                let why = brain.store.read(|db| {
                    let sql = format!("select i.source || ' ' || i.why || ' ' || i.readers from item i left join document d on d.item_id = i.id where d.text like '%{}%'", less[0]);
                    let mut statement = db.prepare(&sql)?;
                    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
                    Ok(rows.collect::<Result<Vec<_>, _>>()?)
                }).unwrap();
                wrong.push(format!("GONE {asks} does not read {less:?}, status is silent; {why:?}"));
            }
            let closed = ids.iter().filter(|(_, text)| {
                let held = words(text);
                !held.is_empty() && held.is_disjoint(&may)
            });
            for (id, text) in closed.take(3) {
                if brain.call(&who, "open", json!({ "id": id })).is_ok() {
                    wrong.push(format!("LEAK {asks} opens {id}: {text}"));
                }
            }
        }
        if wrong.is_empty() { Ok(()) } else { Err(wrong.join("\n")) }
    }
}

/// Words that were read, so that a test in which nobody reads anything does not pass.
static READ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

static DERIVED: [std::sync::atomic::AtomicUsize; 3] = [const { std::sync::atomic::AtomicUsize::new(0) }; 3];

fn live(seed: u64, steps: usize, wrong: bool) -> Result<(), String> {
    let mut chance = Chance(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut world = World::new();
    world.wrong = wrong;
    drop(world.settle(true));
    for _ in 0..steps {
        for _ in 0..1 + chance.below(3) {
            let what = world.happens(&mut chance);
            world.done.push(what);
        }
        let hours = 20 + i64::try_from(chance.below(200)).unwrap();
        let full = chance.below(3) == 0;
        let brain = world.settle(full);
        world.done.push(format!("settled, all listed: {full}"));
        if let Err(wrong) = world.is_right(&brain) {
            return Err(format!(
                "seed {seed}, {} things:\n{}\nthen\n{wrong}\npeople {:?}",
                world.done.len(),
                world.done.join("\n"),
                world.people
            ));
        }
        drop(brain);
        world.clock.advance(SignedDuration::from_hours(hours));
    }
    Ok(())
}

#[test]
fn everyone_reads_what_they_may_and_nothing_else_all_year() {
    let of = |name: &str, usual: usize| {
        std::env::var(name).ok().and_then(|held| held.parse().ok()).unwrap_or(usual)
    };
    let (first, seeds, steps) = (of("FABULA_FIRST", 0), of("FABULA_SEEDS", 4), of("FABULA_STEPS", 15));
    let failed: Vec<String> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4)
            .map(|worker| {
                scope.spawn(move || {
                    (first + worker..first + seeds)
                        .step_by(4)
                        .filter_map(|seed| live(seed as u64, steps, false).err())
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers.into_iter().flat_map(|worker| worker.join().unwrap()).collect()
    });
    let read = READ.load(std::sync::atomic::Ordering::Relaxed);
    println!("{read} words were read; claims, lines of pages and tasks: {DERIVED:?}");
    assert!(read > seeds * steps, "hardly anyone reads anything: {read}");
    let shortest = failed.iter().min_by_key(|told| told.lines().count());
    let kinds: Vec<&str> = failed
        .iter()
        .flat_map(|told| {
            told.lines().filter(|line| line.starts_with("LEAK") || line.starts_with("GONE")).take(1)
        })
        .collect();
    assert!(
        failed.is_empty(),
        "{} of {seeds} failed: {kinds:#?}\nthe shortest: {}",
        failed.len(),
        shortest.unwrap()
    );
}

#[test]
fn a_wrong_expectation_is_noticed() {
    let failed = (0..4).find_map(|seed| live(seed, 12, true).err()).unwrap_or_default();
    assert!(failed.contains("LEAK"), "{failed}");
}
