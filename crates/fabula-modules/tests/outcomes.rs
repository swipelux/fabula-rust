//! What became of a promise: read from later talks, proven by a quote, taken back with it, and set right by a person.
#![allow(clippy::unwrap_used, clippy::panic, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;

use bench::{Bench, one, said};
use fabula_core::Stop;
use fabula_core::model::{Ask, Message, ModelError};
use jiff::SignedDuration;
use serde_json::{Value, json};

const ON: &str = "[modules]\nreading = true\noutcomes = true\n";

/// A call of Vic at Fund with Ben, on a day of January.
fn call(bench: &Bench, folder: &str, day: u8, talk: &str) {
    let head = format!(
        "---\ntitle: day {day}\ndate: 2026-01-{day:02}\nparticipants: Ben Low <ben@acme.test>, Vic Reed <vic@fund.test>\n---\n"
    );
    fs::write(bench.folder.path().join(folder).join(format!("{folder}-{day}.md")), format!("{head}{talk}"))
        .unwrap();
}

fn words(ask: &Ask) -> &str {
    let Message::User(text) = &ask.messages[0] else { panic!() };
    text
}

fn is_look(ask: &Ask) -> bool {
    ask.system.contains("what is open")
}

/// A model that finds the promise of the contract, and says that it ended wherever it reads one of these words.
fn finds(bench: &Bench, ends: &'static [(&'static str, &'static str)]) {
    bench.answer(move |ask| {
        let text = words(ask);
        if !is_look(ask) {
            let promised = text.contains("I will send the contract");
            let found =
                promised.then(|| one("next_step", "Ben sends the contract", "I will send the contract"));
            return Ok(said(&json!({ "answers": found.into_iter().collect::<Vec<_>>() })));
        }
        let ended = ends.iter().filter(|(quote, _)| text.contains(quote)).map(|(quote, end)| {
            // The number of the talk is the last one before the words.
            let before = &text[..text.find(quote).unwrap()];
            let talk = before.rsplit("\nTalk ").next().unwrap().split(',').next().unwrap();
            json!({ "matter": 1, "end": end, "talk": talk.parse::<usize>().unwrap(), "quotes": [quote] })
        });
        Ok(said(&json!({ "ended": ended.collect::<Vec<_>>() })))
    });
}

fn look(bench: &Bench) -> String {
    let job = bench.brain.registry.jobs.iter().find(|job| job.name() == "outcomes").unwrap().clone();
    bench.brain.run_job(&*job, &Stop::default()).unwrap()
}

fn matters(bench: &Bench, who: &str, state: &str) -> Vec<Value> {
    bench.run(who, "matters", json!({ "state": state })).unwrap()["result"].as_array().unwrap().clone()
}

#[test]
fn a_promise_is_open_until_a_later_talk_shows_that_it_was_kept() {
    let bench = Bench::new(ON);
    finds(&bench, &[("the contract is in your inbox", "done")]);
    call(&bench, "calls", 1, "Ben: I will send the contract on Friday.\nVic: Good.");
    bench.take();
    look(&bench);
    let open = matters(&bench, "ben", "open");
    assert_eq!((open.len(), &open[0]["value"]), (1, &json!("\"Ben sends the contract\"")));
    assert_eq!(
        bench.run("ben", "open", json!({ "id": bench.fund() })).unwrap()["result"]["open_matters"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    call(&bench, "calls", 3, "Ben: As promised, the contract is in your inbox.\nVic: Thanks.");
    bench.take();
    assert!(look(&bench).starts_with("1 ended"));
    assert!(matters(&bench, "ben", "open").is_empty());
    let done = matters(&bench, "ben", "done");
    assert_eq!(done[0]["ended_on"], "2026-01-03");
    let end = bench.run("ben", "open", json!({ "id": done[0]["end_id"] })).unwrap();
    assert!(end.to_string().contains("the contract is in your inbox"));
    // The talk that shows it goes, and the promise is open again.
    fs::remove_file(bench.folder.path().join("calls/calls-3.md")).unwrap();
    bench.brain.collect("calls", true, false, &Stop::default()).unwrap();
    assert_eq!(matters(&bench, "ben", "open").len(), 1);
}

/// History is read newest first. So a company is looked at once nothing of it waits to be read, and no talk is sent twice.
#[test]
fn each_talk_is_read_once_for_what_was_open_before_it() {
    let bench = Bench::new(ON);
    finds(&bench, &[]);
    call(&bench, "calls", 1, "Ben: I will send the contract on Friday.");
    call(&bench, "calls", 2, "Vic: Any news of the price list?");
    bench.brain.collect("calls", false, false, &Stop::default()).unwrap();
    assert!(look(&bench).contains(" 0 asked"), "nothing is read yet");
    bench.take();
    let looks = || bench.model.asked.lock().unwrap().iter().filter(|ask| is_look(ask)).count();
    look(&bench);
    look(&bench);
    assert_eq!(looks(), 1);
    let asked = bench
        .model
        .asked
        .lock()
        .unwrap()
        .iter()
        .find(|ask| is_look(ask))
        .map(|ask| words(ask).to_owned())
        .unwrap();
    assert!(asked.contains("Any news of the price list?") && !asked.contains("Talk 2"), "{asked}");
    call(&bench, "calls", 3, "Vic: We are still waiting for it.");
    // The model is down while the new talk should be read.
    bench.answer(|_| Err(ModelError::Down("no answer".into())));
    bench.take();
    finds(&bench, &[]);
    assert!(look(&bench).contains(" 0 asked"), "the new talk waits to be read");
    bench.clock.advance(SignedDuration::from_hours(2));
    bench.take();
    look(&bench);
    assert_eq!(looks(), 2);
    let last = bench
        .model
        .asked
        .lock()
        .unwrap()
        .iter()
        .rfind(|ask| is_look(ask))
        .map(|ask| words(ask).to_owned())
        .unwrap();
    assert!(last.contains("still waiting") && !last.contains("price list?"), "{last}");
}

#[test]
fn an_end_that_nobody_can_prove_is_none() {
    let wrong: &[(&str, Value)] = &[
        (
            "words that do not stand there",
            json!({ "matter": 1, "end": "done", "talk": 1, "quotes": ["the contract was signed yesterday"] }),
        ),
        ("no quote", json!({ "matter": 1, "end": "done", "talk": 1, "quotes": [] })),
        (
            "no such end",
            json!({ "matter": 1, "end": "answered", "talk": 1, "quotes": ["the contract is in your inbox"] }),
        ),
        (
            "no such matter",
            json!({ "matter": 2, "end": "done", "talk": 1, "quotes": ["the contract is in your inbox"] }),
        ),
        (
            "no such talk",
            json!({ "matter": 1, "end": "done", "talk": 0, "quotes": ["the contract is in your inbox"] }),
        ),
    ];
    for (what, ended) in wrong {
        let bench = Bench::new(ON);
        let ended = ended.clone();
        bench.answer(move |ask| {
            let promised = words(ask).contains("I will send the contract");
            let found =
                promised.then(|| one("next_step", "Ben sends the contract", "I will send the contract"));
            let answer = if is_look(ask) {
                json!({ "ended": [ended] })
            } else {
                json!({ "answers": found.into_iter().collect::<Vec<_>>() })
            };
            Ok(said(&answer))
        });
        call(&bench, "calls", 1, "Ben: I will send the contract on Friday.");
        call(&bench, "calls", 2, "Ben: See, the contract is in your inbox.");
        bench.take();
        assert!(look(&bench).starts_with("0 ended, 1 asked"), "{what}");
        assert_eq!(matters(&bench, "ben", "open").len(), 1, "{what}");
    }
}

/// The model may read what everyone may, and is not sent what only the owners may.
#[test]
fn a_talk_the_model_may_not_read_is_not_sent_for_what_it_ended() {
    let bench = Bench::new(ON);
    finds(&bench, &[("the contract is in your inbox", "done")]);
    call(&bench, "calls", 1, "Ben: I will send the contract on Friday.");
    call(&bench, "board", 3, "Ben: As promised, the contract is in your inbox.");
    bench.take();
    look(&bench);
    assert!(bench.model.asked.lock().unwrap().iter().all(|ask| !words(ask).contains("in your inbox")));
    assert_eq!((matters(&bench, "ann", "open").len(), matters(&bench, "ben", "open").len()), (1, 1));
}

/// For Ben the promise is open, and nothing tells him that there is more.
#[test]
fn who_may_not_read_the_talk_that_ended_it_does_not_learn_that_it_ended() {
    let bench = Bench::new(ON);
    finds(&bench, &[("the contract is in your inbox", "done")]);
    call(&bench, "calls", 1, "Ben: I will send the contract on Friday.");
    call(&bench, "calls", 3, "Ben: As promised, the contract is in your inbox.");
    bench.take();
    look(&bench);
    let how =
        |bench: &Bench, who: &str| (matters(bench, who, "open").len(), matters(bench, who, "done").len());
    assert_eq!((how(&bench, "ann"), how(&bench, "ben")), ((0, 1), (0, 1)));
    let rule = "[[visibility.rules]]\nwhen = { title_words = ['day 3'] }\naudience = 'owners'\n";
    let bench = bench.restart(&format!("{ON}{rule}"));
    assert_eq!((how(&bench, "ann"), how(&bench, "ben")), ((0, 1), (1, 0)));
    assert!(bench.rows("ben", "select * from claims where topic like '%.end'").is_empty());
}

/// What was kept is nothing to write of any more.
#[test]
fn a_page_is_written_from_what_is_open() {
    let more = "pages = { model = 'reader', least_claims = 1 }\n";
    let bench = Bench::new(&format!("{ON}{more}"));
    finds(&bench, &[("the contract is in your inbox", "done")]);
    call(&bench, "calls", 1, "Ben: I will send the contract on Friday.");
    bench.take();
    let write = |bench: &Bench| {
        let job = bench.brain.registry.jobs.iter().find(|job| job.name() == "pages").unwrap().clone();
        let before = bench.asked();
        let _ = bench.brain.run_job(&*job, &Stop::default());
        bench.model.asked.lock().unwrap()[before..]
            .iter()
            .map(|ask| words(ask).to_owned())
            .collect::<Vec<_>>()
    };
    assert!(write(&bench)[0].contains("Ben sends the contract"));
    call(&bench, "calls", 3, "Ben: As promised, the contract is in your inbox.");
    bench.take();
    look(&bench);
    assert!(write(&bench).iter().all(|asked| !asked.contains("Ben sends the contract")));
}

#[test]
fn a_persons_word_stands_against_what_is_read_until_it_is_taken_back() {
    let bench = Bench::new(ON);
    finds(&bench, &[("the contract is in your inbox", "done")]);
    call(&bench, "calls", 1, "Ben: I will send the contract on Friday.");
    // Dated after what Ben will say, so that not the day decides but who says it.
    call(&bench, "calls", 8, "Ben: As promised, the contract is in your inbox.");
    bench.take();
    look(&bench);
    let id = matters(&bench, "ben", "done")[0]["id"].clone();
    let settle = |state: &str| {
        bench.run("ben", "settle", json!({ "id": id, "state": state, "why": "It was the old one." }))
    };
    assert!(settle("answered").unwrap_err().to_string().contains("does not end as"));
    let word = settle("open").unwrap()["result"]["id"].clone();
    assert_eq!((matters(&bench, "ann", "open").len(), matters(&bench, "ann", "done").len()), (1, 0));
    // A later talk that says the same changes nothing: Ben knows better.
    call(&bench, "calls", 9, "Vic: Yes, the contract is in your inbox.");
    bench.take();
    look(&bench);
    assert_eq!(matters(&bench, "ann", "open").len(), 1);
    bench.run("ben", "retract", json!({ "id": word, "why": "I was wrong" })).unwrap();
    assert_eq!(matters(&bench, "ann", "done").len(), 1);
    assert!(bench.run("ben", "settle", json!({ "id": "claim_none", "state": "done", "why": "x" })).is_err());
}

#[test]
fn it_takes_a_question_that_can_end() {
    let folder = tempfile::tempdir().unwrap();
    let own = folder.path().join("packs/ours");
    fs::create_dir_all(&own).unwrap();
    for (pack, wanted) in
        [("", "says how its answers end"), ("[questions.ends]\nopen = 'never'\n", "cannot end as `open`")]
    {
        fs::write(own.join("a.toml"), format!("[[questions]]\nid = 'mood'\nask = 'How?'\n{pack}")).unwrap();
        let config = bench::CONFIG.replace("packs = [\"base\"]", "packs = [\"ours\"]");
        for name in ["calls", "board"] {
            fs::create_dir_all(folder.path().join(name)).unwrap();
        }
        let config = fabula_core::Config::parse(&format!("{config}\n{ON}"), folder.path()).unwrap();
        let model = Bench::new("").model;
        let clock = fabula_core::Clock::fixed("2026-01-05T09:00:00Z".parse().unwrap());
        let wrong =
            fabula_core::Brain::open(config, &bench::modules(&model), clock).err().unwrap().to_string();
        assert!(wrong.contains(wanted), "{wrong}");
    }
}
