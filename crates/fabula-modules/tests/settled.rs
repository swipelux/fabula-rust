//! Whatever happens, in whatever order: who may read an item is what would be decided for it now. Most of what reviews found was
//! something that changed and that nobody decided again for.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::collections::BTreeMap;
use std::fs;

use bench::Bench;
use bench::feed::{Feed, again, with};
use fabula_core::{Error, Stop, audience, identity};
use serde_json::{Value, json};

const HOLDS: &str = "[[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n";
const OPENS: &str =
    "[[visibility.rules]]\nwhen = { label = 'customer', source = 'board' }\naudience = 'everyone'\n";
const HIDES: &str = "[[visibility.rules]]\nwhen = { title_words = ['two'] }\naudience = 'owners'\n";
const REST: &str = "[modules]\ntasks = true\n\
    [sources.crm]\nadapter = 'feed'\naudience = 'owners'\n\
    [sources.chat]\nadapter = 'feed'\naudience = 'everyone'\n\
    [[modules.labels.rules]]\nlabel = 'investor'\nsource = 'crm'\nfield = 'kind'\nis = ['investor']\n\
    [[modules.labels.rules]]\nlabel = 'customer'\nsource = 'crm'\nfield = 'kind'\nis = ['customer']\n";

/// The same numbers for the same seed, on every machine.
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

const COMPANIES: [&str; 3] = ["fund", "lake", "agency"];

struct World {
    bench: Bench,
    feed: Feed,
    records: BTreeMap<&'static str, Value>,
    chats: BTreeMap<&'static str, Value>,
    companies: bool,
    done: Vec<String>,
}

fn key(kind: &str, value: &str) -> Value {
    json!({ "kind": kind, "value": value })
}

impl World {
    /// Something happens. Says what, for whoever has to find out why a seed fails.
    fn happen(mut self, chance: &mut Chance) -> Self {
        let name = chance.of(&COMPANIES);
        let what = match chance.below(14) {
            0 | 1 => {
                let kind = chance.of(&["investor", "customer", "none"]);
                let domain = [key("domain", &format!("{name}.test")), key("crm_company", name)];
                let keys = if chance.below(3) == 0 { &domain[1..] } else { &domain[..] };
                let record = json!({ "kind": "record", "channel": "crm", "title": name, "at": "2025-12-01T00:00:00Z",
                    "parties": [{ "organisation": { "keys": keys } }], "fields": { "kind": kind } });
                self.records.insert(name, record);
                format!("record of {name}: {kind}, {} keys", keys.len())
            }
            2 => {
                self.records.remove(name);
                format!("no record of {name}")
            }
            3 => {
                let company = chance.of(&COMPANIES);
                let contact = json!({ "kind": "record", "channel": "crm", "title": "contact", "at": "2025-12-01T00:00:00Z",
                    "parties": [{ "name": "Jo", "keys": [key("email", &format!("jo@{name}.test"))],
                                  "organisation": { "keys": [key("crm_company", company)] } }] });
                self.records.insert("contact", contact);
                format!("contact of {company} at {name}")
            }
            4 | 5 => {
                let (folder, title) = (chance.of(&["calls", "board"]), chance.of(&["one", "two", "three"]));
                let head = format!(
                    "---\ntitle: {title}\ndate: 2026-01-03\nparticipants: Ben <ben@acme.test>, Vic <vic@{name}.test>\n---\n"
                );
                let words = chance.of(&["Vic: Hello.", "Vic: Hello. It is nine.", "Vic: Good bye."]);
                fs::write(
                    self.bench.folder.path().join(folder).join(format!("{title}.md")),
                    format!("{head}{words}"),
                )
                .unwrap();
                format!("{folder}/{title} with {name}: {words}")
            }
            6 => {
                let (folder, title) = (chance.of(&["calls", "board"]), chance.of(&["one", "two", "three"]));
                let _ = fs::remove_file(self.bench.folder.path().join(folder).join(format!("{title}.md")));
                format!("no {folder}/{title}")
            }
            7 | 11 => {
                // Of one person, or a chat that shows two names to be one's.
                let names = [key("email", "vic@home.test"), key("chat", "owl"), key("forum", "vreed")];
                let from = chance.below(3);
                let to = (from + 1 + chance.below(2)).min(3);
                let title = chance.of(&["chat one", "chat three", "chat four"]);
                let chat = json!({ "kind": "conversation", "channel": "chat", "title": title, "at": "2026-01-03T00:00:00Z",
                    "parties": [{ "name": "X", "keys": &names[from..to] }], "segments": [{ "text": "hello there", "speaker": 0 }] });
                self.chats.insert(title, chat);
                format!("{title} by {:?}", &names[from..to])
            }
            8 => {
                self.companies = !self.companies;
                format!("the CRM names its companies: {}", self.companies)
            }
            9 | 12 => self.a_person(chance),
            10 => self.told(chance),
            _ => {
                let rules = [HOLDS, OPENS, HIDES];
                let from = chance.below(3);
                let rules = [rules[from], rules[(from + 1) % 3]].concat();
                self.bench = again(self.bench, &format!("{REST}{rules}"), &self.feed);
                format!("started again with {rules}")
            }
        };
        self.done.push(what);
        self
    }

    /// Ann says of two whether they are one, or labels one.
    fn a_person(&self, chance: &mut Chance) -> String {
        let written = [
            "domain:fund.test",
            "domain:lake.test",
            "domain:agency.test",
            "crm_company:fund",
            "crm_company:lake",
            "email:vic@home.test",
            "chat:owl",
            "forum:vreed",
        ];
        let how = chance.of(&[0, 1, 2, 2, 3, 4]);
        // Labels mostly go on people: companies get theirs from the CRM.
        let from = if how == 2 || how == 3 { chance.below(6) } else { 0 };
        let (a, b) = (chance.of(&written[from..]), chance.of(&written));
        let (store, config, clock) = (&self.bench.brain.store, &self.bench.brain.config, &self.bench.clock);
        let id = |written: &str| store.read(|db| identity::by_written_key(db, written)).unwrap();
        let (Some(one), Some(other)) = (id(a), id(b)) else { return "nothing".into() };
        // What is refused changes nothing.
        let _ = store.write(|tx| match how {
            0 => identity::say(tx, config, clock, (&one, &other), Some(true), "ann"),
            1 => identity::say(tx, config, clock, (&one, &other), Some(false), "ann"),
            4 => identity::say(tx, config, clock, (&one, &other), None, "ann"),
            2 => identity::label(tx, config, clock, &one, "investor", ("ann", None)),
            _ => identity::unlabel(tx, config, clock, &one, "investor", "ann"),
        });
        format!("ann: {} {a} {b}", ["join", "part", "label", "unlabel", "unsay"][how])
    }

    /// Ann tells something of a company, an item or a task, or adds a task about one.
    fn told(&self, chance: &mut Chance) -> String {
        let sql = "select id from (select id from entities union all select id from items union all select id from tasks) order by id";
        let known = self.bench.rows("ann", sql);
        if known.is_empty() {
            return "nothing".into();
        }
        let about = [chance.of(&known)["id"].clone(), chance.of(&known)["id"].clone()];
        let audience = chance.of(&["everyone", "owners"]);
        let said = if chance.below(3) == 0 {
            let task = json!({ "do": "add", "title": "To do", "about": about, "audience": audience });
            self.bench.run("ann", "tasks", task)
        } else {
            let text = format!("Note {}", self.done.len());
            self.bench.run("ann", "tell", json!({ "text": text, "about": about, "audience": audience }))
        };
        format!("told {audience} about {about:?}: {}", said.is_ok())
    }

    /// Brings some or all of it in, and works through it or not.
    fn bring_in(&self, chance: &mut Chance) -> &'static str {
        let list = |map: &BTreeMap<&'static str, Value>, contacts: bool| -> Vec<(&str, Value)> {
            map.iter()
                .filter(|(name, _)| (**name == "contact") == contacts)
                .map(|(name, one)| (*name, one.clone()))
                .collect()
        };
        self.feed.table("contacts", &list(&self.records, true));
        if self.companies {
            self.feed.table("companies", &list(&self.records, false));
        } else {
            self.feed.drop_table("companies");
        }
        self.feed.table("chats", &list(&self.chats, false));
        for source in ["crm", "chat", "calls", "board"].iter().filter(|_| chance.below(4) > 0) {
            // A deleted half of so little is believed here.
            self.bench.brain.collect(source, true, true, &Stop::default()).unwrap();
        }
        if chance.below(4) == 0 {
            return "brought in";
        }
        self.bench.brain.work(&Stop::default()).unwrap();
        "worked through"
    }

    /// Decides for every item again, and takes that back. What comes out must be what stood there.
    fn is_settled(&self) -> Result<(), String> {
        let (store, config, clock) = (&self.bench.brain.store, &self.bench.brain.config, &self.bench.clock);
        let sql = "select i.id, i.source || ' ' || coalesce(d.title, '?') || ' for ' || case i.shown when 1 then a.name else 'nobody' end, i.why
             from item i left join document d on d.item_id = i.id left join audience a on a.id = i.audience_id order by i.id";
        let mut differs = Vec::new();
        let taken_back = store.write(|tx| -> Result<(), Error> {
            let all = || -> Result<Vec<(String, String, String)>, Error> {
                let mut statement = tx.prepare(sql)?;
                let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
                Ok(rows.collect::<Result<_, _>>()?)
            };
            let before = all()?;
            for (id, ..) in &before {
                audience::decide(tx, config, clock, id)?;
            }
            for ((_, was, why), (_, is, now)) in before.iter().zip(all()?) {
                if *was != is {
                    differs.push(format!("{was} ({why})  =>  {is} ({now})"));
                }
            }
            Err(Error::refused("only a look"))
        });
        assert!(taken_back.is_err());
        if differs.is_empty() { Ok(()) } else { Err(differs.join("\n")) }
    }
}

/// What everyone reads of a company whose label is for owners. Asked of the tables, not of the code that decides.
const INVESTORS_WORDS: &str = "select d.title from item i join audience a on a.id = i.audience_id join document d on d.item_id = i.id
     where i.shown = 1 and a.name = 'everyone' and i.source in ('calls', 'chat') and exists (
         select 1 from entity_seen s join entity e on e.id = s.entity_id join entity same on same.canonical_id = e.canonical_id
         join entity_label l on l.entity_id = same.id and l.label = 'investor' left join item given on given.id = l.item_id
         where s.item_id = i.id and given.gone_at is null)";

/// What everyone reads about a company or a person whom nothing else that they read names.
const NOTES_OF_THE_UNKNOWN: &str = "select d.title from item i join audience a on a.id = i.audience_id join document d on d.item_id = i.id
     join about b on b.thing_id = i.id join entity e on e.id = b.entity_id
     where i.shown = 1 and a.name = 'everyone' and not exists (
         select 1 from entity same join entity_seen s on s.entity_id = same.id join item other on other.id = s.item_id
         join audience theirs on theirs.id = other.audience_id
         where same.canonical_id = e.canonical_id and other.id <> i.id and other.shown = 1 and theirs.name = 'everyone')";

/// What everyone reads of what is for owners, with no record there that says it is a customer's.
const OPENED_BY_NOTHING: &str = "select d.title from item i join audience a on a.id = i.audience_id join document d on d.item_id = i.id
     where i.shown = 1 and a.name = 'everyone' and i.source = 'board' and not exists (
         select 1 from entity_seen s join entity e on e.id = s.entity_id join entity same on same.canonical_id = e.canonical_id
         join entity_label l on l.entity_id = same.id and l.label = 'customer' join item given on given.id = l.item_id
         where s.item_id = i.id and given.gone_at is null and given.readers <> '\"unknown\"')";

impl World {
    fn is_right(&self) -> Result<(), String> {
        let found = |sql: &str| {
            let titles = self.bench.brain.store.read(|db| {
                let mut statement = db.prepare(sql)?;
                let rows = statement.query_map([], |row| row.get(0))?;
                Ok(rows.collect::<Result<Vec<String>, _>>()?)
            });
            titles.unwrap()
        };
        let holds = self
            .bench
            .brain
            .config
            .visibility
            .rules
            .iter()
            .any(|rule| rule.when.label.as_deref() == Some("investor"));
        let all = [
            ("an investor's words", INVESTORS_WORDS),
            ("a note of someone unknown", NOTES_OF_THE_UNKNOWN),
            ("what only a customer's label opens", OPENED_BY_NOTHING),
        ];
        for (what, sql) in all {
            let titles = if holds || sql != INVESTORS_WORDS { found(sql) } else { Vec::new() };
            if !titles.is_empty() {
                return Err(format!("everyone reads {what}: {titles:?}"));
            }
        }
        Ok(())
    }
}

fn live(seed: u64, steps: usize) -> Result<(), String> {
    let mut chance = Chance(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let (bench, feed) = with(&format!("{REST}{HOLDS}{OPENS}"));
    let mut world = World {
        bench,
        feed,
        records: BTreeMap::new(),
        chats: BTreeMap::new(),
        companies: true,
        done: Vec::new(),
    };
    for _ in 0..steps {
        world = world.happen(&mut chance);
        let how = world.bring_in(&mut chance);
        world.done.push(how.into());
        if let Err(differs) = world.is_settled().and_then(|()| world.is_right()) {
            return Err(format!("seed {seed}:\n{}\nthen\n{differs}", world.done.join("\n")));
        }
    }
    Ok(())
}

#[test]
fn who_may_read_an_item_is_what_would_be_decided_now() {
    if let Some(seed) = std::env::var("FABULA_SEED").ok().and_then(|seed| seed.parse().ok()) {
        live(seed, 40).unwrap_or_else(|told| panic!("{told}"));
        return;
    }
    let seeds = std::env::var("FABULA_SEEDS").ok().and_then(|seeds| seeds.parse().ok()).unwrap_or(24_u64);
    let failed: Vec<String> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4)
            .map(|worker| {
                scope.spawn(move || {
                    (worker..seeds).step_by(4).filter_map(|seed| live(seed, 40).err()).collect::<Vec<_>>()
                })
            })
            .collect();
        workers.into_iter().flat_map(|worker| worker.join().unwrap()).collect()
    });
    let shortest = failed.iter().min_by_key(|told| told.lines().count());
    assert!(failed.is_empty(), "{} of {seeds} failed; the shortest: {}", failed.len(), shortest.unwrap());
}

/// Found by the test above, in one of three hundred lives.
#[test]
fn a_task_about_a_note_and_something_private_hides_no_note() {
    let bench = Bench::new("[modules]\ntasks = true\n");
    bench.call("board", "secret", "Vic: We sell Acme.");
    bench.take();
    let told = bench.run("ann", "tell", json!({ "text": "They buy in May." })).unwrap();
    let note = bench.run("ann", "open", json!({ "id": told["result"]["id"] })).unwrap()["result"]["evidence"]
        [0]["item_id"]
        .clone();
    let secret = bench.rows("ann", "select id from items where title = 'secret'")[0]["id"].clone();
    let task = json!({ "do": "add", "title": "Ask them", "about": [note, secret], "audience": "owners" });
    bench.run("ann", "tasks", task).unwrap();
    let (store, config, clock) = (&bench.brain.store, &bench.brain.config, &bench.clock);
    store.write(|tx| audience::decide(tx, config, clock, note.as_str().unwrap())).unwrap();
    let sees = format!("select id from items where id = '{}'", note.as_str().unwrap());
    assert_eq!(bench.rows("ben", &sees).len(), 1);
}
