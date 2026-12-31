//! Reading: a model answers the packs' questions about each conversation, and code keeps only what it can prove.

pub(crate) mod prompt;

use std::collections::BTreeSet;
use std::sync::Arc;

use fabula_core::claim::{self, Claim, ClaimKind};
use fabula_core::document::{Stretch, Text};
use fabula_core::evidence::{Evidence, Quote, locate};
use fabula_core::model::{Model, ModelError, wait_after};
use fabula_core::rusqlite::{Connection, OptionalExtension, Transaction, params};
use fabula_core::steps::{Lane, OnChange};
use fabula_core::{
    Clock, Done, Error, ItemRef, Manifest, Module, Registry, Result, Setup, Step, Store, View, audience, id,
    identity,
};
use serde::Deserialize;
use serde_json::Value;

use crate::pack::{Pack, Question};
use prompt::{About, Answers, OneAnswer, OnePart};
pub use prompt::{form, parts};

const BY: &str = "reading";
/// Raise it when code reads an answer in another way.
const VERSION: &str = "1";

const TABLES: &[&str] = &["create table reading (
    item_id text not null references item (id),
    question text not null,
    -- answered, not_said, or refused with why
    state text not null check (state in ('answered', 'not_said', 'refused')),
    why text,
    at text not null,
    primary key (item_id, question)
) strict, without rowid;"];

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// A model of the config.
    #[serde(default = "reader")]
    model: String,
    /// What to do with what was read when a question, the prompt or the model changes: `rerun`, or `keep` until it is asked
    /// for with `fabula steps rerun read`.
    #[serde(default)]
    on_change: OnChange,
    /// A longer text is read in parts.
    #[serde(default = "part")]
    most_chars: usize,
    /// Channels in which a conversation is read only once someone from outside has written in it. Outreach is mostly the same words sent to
    /// thousands who never answer, and each reading costs.
    #[serde(default = "outreach")]
    answered_only: Vec<String>,
}

fn outreach() -> Vec<String> {
    vec!["linkedin".into()]
}

fn reader() -> String {
    "reader".into()
}

const fn part() -> usize {
    100_000
}

pub struct Reading;

impl Module for Reading {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "reading",
            about: "A model answers your packs' questions about each conversation; code keeps only answers with a real quote",
            needs: &["lookup"],
            default_on: false,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let settings: Settings = setup.settings()?;
        let model = setup.models.named("modules.reading.model", &settings.model)?;
        let questions = Pack::load(&setup.config.root, &setup.config.packs)?.questions;
        if questions.is_empty() {
            return Err(Error::config(
                "modules.reading",
                "no pack in use has a question; add `packs = [\"base\"]` at the top",
            ));
        }
        registry.tables("reading", TABLES);
        registry.view(View::new(
            "readings",
            "What became of each question for each item: `answered`, `not_said`, or `refused` when the model's answer had no real \
             quote. An item with no row was not read yet.",
            "select r.item_id, r.question, r.state, r.why, r.at from main.reading r join main.item i on i.id = r.item_id
             where {shown i}",
        ));
        let about =
            About { company: setup.config.company.name.clone(), what: setup.config.company.about.clone() };
        registry.step(Read { settings, model, questions, about });
        Ok(())
    }
}

struct Read {
    settings: Settings,
    model: Arc<Model>,
    questions: Vec<Question>,
    about: About,
}

struct Item {
    kind: String,
    channel: String,
    title: Option<String>,
    at: Option<String>,
}

/// What became of one question.
struct Outcome {
    question: String,
    state: &'static str,
    why: Option<String>,
}

impl Read {
    fn asked(&self, kind: &str, channel: &str) -> Vec<&Question> {
        let fits = |question: &&Question| match question.channels.as_slice() {
            [] => kind == "conversation",
            channels => channels.iter().any(|one| one == channel),
        };
        self.questions.iter().filter(fits).collect()
    }

    fn claims(
        &self,
        text: &Text,
        item: &ItemRef,
        subject: Option<&str>,
        at: Option<&str>,
        answers: &Answers,
    ) -> Kept {
        let mut kept = Kept::default();
        for answer in &answers.answers {
            let Some(question) = self.questions.iter().find(|question| question.id == answer.question) else {
                continue;
            };
            match prove(question, text, answer) {
                Ok((value, quotes)) => {
                    let side = quotes[0].side.clone();
                    let evidence = quotes.into_iter().map(|quote| Evidence {
                        item: item.id.clone(),
                        rev: item.rev,
                        quote: Some(quote),
                    });
                    kept.claims.push(Claim {
                        kind: ClaimKind::Said,
                        topic: question.id.clone(),
                        entity: subject.map(ToOwned::to_owned),
                        value,
                        side: Some(side),
                        at: at.map(ToOwned::to_owned),
                        by: BY.into(),
                        evidence: evidence.collect(),
                    });
                }
                Err(why) => kept.refused.push((question.id.clone(), why)),
            }
        }
        kept
    }
}

/// Why the text of an item may not go to a model, if it may not. Asked first, and again as the last thing before each request.
pub fn may_send(model: &Model, store: &Store, item: &ItemRef) -> Result<Option<String>> {
    let found: Option<(i64, bool, Option<i64>)> = store.read(|db| {
        let sql = "select rev, shown, audience_id from item where id = ?1";
        Ok(db.query_row(sql, [&item.id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).optional()?)
    })?;
    let Some((rev, true, Some(id))) = found else { return Ok(Some("it is not shown to anyone".into())) };
    if rev != item.rev {
        return Ok(Some("it changed meanwhile".into()));
    }
    let name = store.read(|db| audience::name_of(db, id))?;
    if model.may_read_audience(&name) {
        return Ok(None);
    }
    let what = if audience::is_list(&name) { "what a source has a list of readers for" } else { &name };
    Ok(Some(format!("the model {} may not read {what}: see models.{0}.audiences", model.name)))
}

#[derive(Default)]
struct Kept {
    claims: Vec<Claim>,
    refused: Vec<(String, String)>,
}

/// Holds an answer against its question and its text. Every quote must stand there; one that does not makes the answer
/// worthless, as nobody can say which part of it rests on what.
fn prove(question: &Question, text: &Text, answer: &OneAnswer) -> Result<(Value, Vec<Quote>), String> {
    let value = question.parts.is_empty().then(|| whole(question, &answer.value)).transpose()?;
    if answer.quotes.is_empty() {
        return Err("the answer has no quote".into());
    }
    let found: Result<Vec<_>, _> = answer.quotes.iter().map(|quote| locate(text, quote)).collect();
    let found = found.map_err(|why| why.why().to_owned())?;
    // Words of an unknown speaker may be theirs; words of the other side are not.
    let wrong = question
        .said_by
        .is_some_and(|side| found.iter().any(|quote| quote.side != side.as_str() && quote.side != "unknown"));
    if wrong {
        return Err("the quote is the other side's".into());
    }
    let value = value.map_or_else(|| in_parts(question, &answer.parts, &found), Ok)?;
    Ok((value, found))
}

fn whole(question: &Question, value: &str) -> Result<Value, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err("the answer is empty".into());
    }
    if !question.values.is_empty() && !question.values.iter().any(|allowed| allowed == value) {
        return Err("the answer is none of the question's values".into());
    }
    Ok(value.into())
}

/// An answer of several parts. One part that cannot be so makes the whole of it doubtful.
fn in_parts(question: &Question, told: &[OnePart], quotes: &[Quote]) -> Result<Value, String> {
    let mut value = serde_json::Map::new();
    let plain = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let quotes: Vec<String> = quotes.iter().map(|quote| plain(&quote.words)).collect();
    for (name, part) in &question.parts {
        let mut given = told.iter().filter(|one| one.name == *name).map(|one| one.value.trim());
        let Some(given) = given.find(|one| !one.is_empty()) else {
            if part.needed {
                return Err(format!("the answer lacks `{name}`"));
            }
            continue;
        };
        if !part.values.is_empty() && !part.values.iter().any(|allowed| allowed == given) {
            return Err(format!("`{name}` is none of its values"));
        }
        if part.quoted && !quotes.iter().any(|quote| quote.contains(&plain(given))) {
            return Err(format!("`{name}` does not stand in the quote"));
        }
        value.insert(name.clone(), given.into());
    }
    if value.is_empty() { Err("the answer is empty".into()) } else { Ok(value.into()) }
}

/// Whether anyone but us wrote in it. A speaker nobody knows counts: they may be from outside.
fn is_answered(text: &Text) -> bool {
    let says = |one: &Stretch| text.text.get(one.start..one.stop).is_some_and(|said| !said.trim().is_empty());
    text.stretches.iter().any(|one| one.role == "body" && one.side != "us" && one.side != "bot" && says(one))
}

fn describe(db: &Connection, id: &str) -> Result<Item> {
    Ok(db.query_row("select kind, channel, title, at from document where item_id = ?1", [id], |row| {
        Ok(Item { kind: row.get(0)?, channel: row.get(1)?, title: row.get(2)?, at: row.get(3)? })
    })?)
}

/// Whom the answers are about: the one organisation from outside, else the one person from outside. Code decides, never the
/// model. With several, the answers stand with no subject.
fn subject(db: &Connection, item: &str) -> Result<Subject> {
    let organisations = identity::others(db, item)?;
    if let (1, Some(one)) = (organisations.len(), organisations.keys().next()) {
        // The record that this item came with, not the one that stands for it now: so the answers go with it when two are parted.
        let own = "select min(p.organisation_id) from party p join entity e on e.id = p.organisation_id
             where p.item_id = ?1 and p.side <> 'us' and e.canonical_id = ?2";
        return Ok(Subject::One(db.query_row(own, [item, one], |row| row.get(0))?));
    }
    if organisations.len() > 1 {
        return Ok(Subject::Several);
    }
    let mut statement = db.prepare_cached(
        "select min(p.person_id) from party p join entity e on e.id = p.person_id where p.item_id = ?1 and p.side = 'them'
         group by e.canonical_id",
    )?;
    let people = statement
        .query_map([item], |row| row.get(0))?
        .collect::<fabula_core::rusqlite::Result<Vec<String>>>()?;
    Ok(match people.as_slice() {
        [] => Subject::Nobody,
        [one] => Subject::One(one.clone()),
        _ => Subject::Several,
    })
}

enum Subject {
    One(String),
    Several,
    Nobody,
}

impl Step for Read {
    fn name(&self) -> &'static str {
        "read"
    }

    fn lane(&self) -> Lane {
        Lane::Model
    }

    fn made_with(&self, _: &str) -> String {
        let questions = serde_json::to_string(&self.questions).unwrap_or_default();
        let about = format!("{:?}", self.about);
        id::hash_parts(&[VERSION, prompt::SYSTEM, &about, &questions, &self.model.identity()])
    }

    fn passes_over(&self) -> String {
        let channels: Vec<String> =
            self.questions.iter().map(|question| question.channels.join(",")).collect();
        format!(
            "{} {} {}",
            self.model.may_read().join(" "),
            self.settings.answered_only.join(" "),
            channels.join(" ")
        )
    }

    fn on_change(&self) -> OnChange {
        self.settings.on_change
    }

    fn concerns(&self, _: &str, kind: &str, channel: &str) -> bool {
        !self.asked(kind, channel).is_empty()
    }

    fn run(&self, store: &Store, item: &ItemRef) -> Result<Done> {
        if let Some(why) = may_send(&self.model, store, item)? {
            return Ok(Done::Skip(why));
        }
        let (about, text, subject) = store.read(|db| {
            Ok((
                describe(db, &item.id)?,
                Text::load(db, &item.id)?.unwrap_or_default(),
                subject(db, &item.id)?,
            ))
        })?;
        let asked = self.asked(&about.kind, &about.channel);
        if asked.is_empty() {
            return Ok(Done::Skip("no question is for this kind of text".into()));
        }
        if self.settings.answered_only.contains(&about.channel) && !is_answered(&text) {
            return Ok(Done::Skip("nobody from outside has answered yet".into()));
        }
        let subject = match subject {
            Subject::Nobody => return Ok(Done::Skip("nobody from outside took part".into())),
            Subject::Several => None,
            Subject::One(entity) => Some(entity),
        };
        let mut kept = Kept::default();
        for part in prompt::parts(&text, self.settings.most_chars) {
            let ask = prompt::ask(
                &self.about,
                &asked,
                &prompt::Heading {
                    title: about.title.as_deref(),
                    at: about.at.as_deref(),
                    channel: &about.channel,
                },
                &part,
            );
            // The last thing before the request: what was read above may have been hidden since.
            let still = || matches!(may_send(&self.model, store, item), Ok(None));
            let reply = match self.model.ask_if(&ask, BY, Some(&item.id), still) {
                Ok(reply) => reply,
                Err(error @ ModelError::NoLonger) => return Ok(Done::Skip(error.to_string())),
                Err(error) => {
                    let wait = wait_after(&error).ok_or_else(|| Error::broken(error.to_string()))?;
                    return Ok(Done::Rest { why: error.to_string(), wait });
                }
            };
            let answers = prompt::answers(&reply)?;
            let found = self.claims(&text, item, subject.as_deref(), about.at.as_deref(), &answers);
            kept.claims.extend(found.claims);
            kept.refused.extend(found.refused);
        }
        let outcomes = outcomes(&asked, &kept);
        let topics: Vec<String> = self.questions.iter().map(|question| question.id.clone()).collect();
        let (clock, item) = (store.clock.clone(), item.id.clone());
        Ok(Done::write(move |tx| save(tx, &clock, &item, &topics, &kept.claims, &outcomes)))
    }
}

fn outcomes(asked: &[&Question], kept: &Kept) -> Vec<Outcome> {
    let answered: BTreeSet<&str> = kept.claims.iter().map(|claim| claim.topic.as_str()).collect();
    let outcome = |question: &&Question| {
        let refused = kept.refused.iter().find(|(id, _)| *id == question.id);
        let (state, why) = match (answered.contains(question.id.as_str()), refused) {
            (true, _) => ("answered", None),
            (false, Some((_, why))) => ("refused", Some(why.clone())),
            (false, None) => ("not_said", None),
        };
        Outcome { question: question.id.clone(), state, why }
    };
    asked.iter().map(outcome).collect()
}

fn save(
    tx: &Transaction<'_>,
    clock: &Clock,
    item: &str,
    topics: &[String],
    claims: &[Claim],
    outcomes: &[Outcome],
) -> Result<()> {
    let kept = claims.iter().map(|claim| claim::write(tx, clock, claim)).collect::<Result<Vec<_>>>()?;
    claim::replace(tx, item, BY, topics, &kept)?;
    tx.execute("delete from reading where item_id = ?1", [item])?;
    for outcome in outcomes {
        tx.execute(
            "insert into reading (item_id, question, state, why, at) values (?1, ?2, ?3, ?4, ?5)",
            params![item, outcome.question, outcome.state, outcome.why, clock.stamp()],
        )?;
    }
    Ok(())
}
