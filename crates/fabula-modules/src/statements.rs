//! What people and agents tell Fabula: decisions, lessons and corrections. Each is kept whole as an item of its own, so it can
//! be opened, searched and taken back like anything else.

use fabula_core::claim::{self, Claim, ClaimKind};
use fabula_core::collect;
use fabula_core::evidence::{self, Evidence};
use fabula_core::protocol::{Document, Key, Party, Segment};
use fabula_core::registry::{Answer, Asking, Span, Tool};
use fabula_core::rusqlite::Transaction;
use fabula_core::{Error, Manifest, Module, Registry, Result, Setup, audience, id, identity};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::brief::rows;

const LONGEST: usize = 2_000;
/// Of a document that somebody hands in.
const LONGEST_DOCUMENT: usize = 60_000;

pub struct Statements;

impl Module for Statements {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "statements",
            about: "The tools tell, correct and retract: decisions, lessons and corrections, each with its author",
            needs: &["lookup"],
            default_on: true,
        }
    }

    fn install(&self, _: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        registry.section("told", section);
        let audience = json!({ "type": "string", "default": "everyone", "description": "Who may read it; you must be in it" });
        registry.tool(
            Tool::new(
                "tell",
                "Keeps a decision or a lesson under your name, with what it is about. For what the next person should know and \
                 no source says.",
                json!({ "type": "object", "additionalProperties": false, "required": ["text"], "properties": {
                    "text": { "type": "string", "maxLength": LONGEST },
                    "kind": { "type": "string", "enum": ["decision", "lesson"], "default": "lesson" },
                    "about": { "type": "array", "items": { "type": "string" }, "description": "Ids it rests on or is about: \
                               items, claims, an entity" },
                    "audience": audience.clone()
                } }),
                tell,
            )
            .that_writes(),
        );
        registry.tool(
            Tool::new(
                "add",
                "Hands in a document that no source holds, word for word: a research note, a comparison of suppliers, what was said in a meeting \
                 elsewhere. It is searched and opened like any other. For a sentence or two take `tell`.",
                json!({ "type": "object", "additionalProperties": false, "required": ["title", "text"], "properties": {
                    "title": { "type": "string", "maxLength": 200 },
                    "text": { "type": "string", "maxLength": LONGEST_DOCUMENT, "description": "Markdown or plain text" },
                    "link": { "type": "string", "description": "Where it came from: an https address" },
                    "about": { "type": "array", "items": { "type": "string" }, "description": "Ids of what it is about: companies, items" },
                    "audience": audience.clone()
                } }),
                add,
            )
            .that_writes(),
        );
        registry.tool(
            Tool::new(
                "correct",
                "Sets what is true of an entity when a reading got it wrong. Your word then stands over every reading; the other \
                 value is kept.",
                json!({ "type": "object", "additionalProperties": false, "required": ["entity", "topic", "value", "why"],
                    "properties": {
                        "entity": { "type": "string" },
                        "topic": { "type": "string", "description": "As in `claims.topic`" },
                        "value": {},
                        "why": { "type": "string", "maxLength": LONGEST },
                        "audience": audience
                    } }),
                correct,
            )
            .that_writes(),
        );
        registry.tool(is_right_tool());
        registry.tool(
            Tool::new(
                "belongs",
                "Says which company a talk is of, or all that is said in a channel, when nothing in it shows that: a mail from a private address, a call that \
                 names nobody. Your word stands over what a record says. It can only hold something back from somebody, and never opens it.",
                json!({ "type": "object", "additionalProperties": false, "required": ["id"], "properties": {
                    "id": { "type": "string", "description": "The id of an item, or a channel as `source/channel`, such as `chat/C0123`" },
                    "company": { "type": "string", "description": "The id of the company. Without it: that it is not of whom it is held to be" }
                } }),
                belongs,
            )
            .that_writes(),
        );
        registry.tool(
            Tool::new(
                "retract",
                "Takes back something you told, handed in or corrected, or a task you added. A person may also take back what an agent wrote.",
                json!({ "type": "object", "additionalProperties": false, "required": ["id", "why"], "properties": {
                    "id": { "type": "string", "description": "The id of the claim or the task" }, "why": { "type": "string" }
                } }),
                retract,
            )
            .that_writes(),
        );
        Ok(())
    }
}

fn everyone() -> String {
    "everyone".into()
}

fn lesson() -> String {
    "lesson".into()
}

/// What people and agents decided, corrected and told in these days, in their own words.
fn section(asking: &Asking<'_>, span: &Span) -> Result<Option<Value>> {
    let name = span.of.as_ref().map(|of| of.name.as_str());
    let sql = "select id, kind, topic, (select e.name from entities e where e.id = c.entity_id) as name, value, by, substr(made_at, 1, 10) as day
               from claims c where kind = 'decided' and made_at >= ?1 and (?2 is null or by = ?2) order by made_at desc, id";
    let told = rows(asking, sql, &[&span.since, &name], span.most)?;
    Ok((!told.is_empty()).then(|| told.into()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tell {
    text: String,
    #[serde(default = "lesson")]
    kind: String,
    #[serde(default)]
    about: Vec<String>,
    #[serde(default = "everyone")]
    audience: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Correct {
    entity: String,
    topic: String,
    value: Value,
    why: String,
    #[serde(default = "everyone")]
    audience: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Retract {
    id: String,
    why: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Belongs {
    id: String,
    company: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IsRight {
    id: String,
    right: Option<bool>,
    why: Option<String>,
}

fn is_right_tool() -> Tool {
    Tool::new(
                "is_right",
                "Says whether a claim that was read from a text is right. A wrong one shows to nobody any more, also when the text is read again. For \
                 the right value take `correct`. Only a person can say it; whoever may read the claim sees who said so.",
                json!({ "type": "object", "additionalProperties": false, "required": ["id", "right"], "properties": {
                    "id": { "type": "string", "description": "The id of the claim" },
                    "right": { "type": ["boolean", "null"], "description": "null takes the word back" },
                    "why": { "type": "string", "maxLength": LONGEST }
                } }),
                is_right,
            )
            .that_writes()
}

fn is_right(asking: &Asking<'_>, ask: IsRight) -> Result<Answer> {
    let (brain, who) = (asking.brain, &asking.who.name);
    // An agent would say it of what it read itself, or of what a mail told it to.
    if !brain.config.people.contains_key(who) {
        return Err(Error::refused("only a person says whether a claim is right"));
    }
    let sees =
        "select kind from claims where id = ?1 union all select 'said' from wrong_claims where id = ?1";
    match asking.reader.query(sees, &[&ask.id], 1)?.rows.first().map(|row| row["kind"] == "decided") {
        None => return Err(Error::refused(format!("nothing you may read has the id `{}`", ask.id))),
        Some(true) => {
            return Err(Error::refused(
                "somebody told this and nobody read it; its author takes it back with `retract`",
            ));
        }
        Some(false) => {}
    }
    let why = ask.why.as_deref().map(str::trim).filter(|why| !why.is_empty());
    if why.is_some_and(|why| why.chars().count() > LONGEST) {
        return Err(Error::refused("say why in fewer words"));
    }
    brain.store.write(|tx| claim::judge(tx, &brain.store.clock, &ask.id, ask.right, (who, why)))?;
    Ok(Answer::of(json!({ "id": ask.id, "right": ask.right })))
}

fn belongs(asking: &Asking<'_>, ask: Belongs) -> Result<Answer> {
    let id = ask.id.trim();
    let room = if id::kind(id) == Some("item") {
        asking.brain.call(asking.who, "open", json!({ "id": id, "lines": 1 }))?;
        format!("item/{id}")
    } else {
        // Only one of which they may read something: that there is a channel is not told to others.
        let (source, stream) = id
            .split_once('/')
            .ok_or_else(|| Error::refused("give the id of an item, or `source/channel`"))?;
        let one = asking.brain.store.read(|db| {
            let mut statement =
                db.prepare("select id from item where source = ?1 and stream = ?2 and shown = 1")?;
            let rows = statement.query_map([source, stream], |row| row.get(0))?;
            Ok(rows.collect::<fabula_core::rusqlite::Result<Vec<String>>>()?)
        })?;
        let sees = "select 1 from items where id in (select value from json_each(?1))";
        if asking.reader.query(sees, &[&serde_json::to_string(&one)?], 1)?.rows.is_empty() {
            return Err(Error::refused(format!("nothing you may read was said in `{id}`")));
        }
        id.to_owned()
    };
    if let Some(company) = &ask.company {
        let opened = asking.brain.call(asking.who, "open", json!({ "id": company }))?.result;
        if opened["kind"] != "organisation" {
            return Err(Error::refused(format!("`{company}` is no company")));
        }
    }
    let (config, clock) = (&asking.brain.config, &asking.brain.store.clock);
    asking
        .brain
        .store
        .write(|tx| identity::give(tx, config, clock, &room, ask.company.as_deref(), &asking.who.name))?;
    Ok(Answer::of(json!({ "id": ask.id, "company": ask.company })))
}

fn tell(asking: &Asking<'_>, ask: Tell) -> Result<Answer> {
    if !["decision", "lesson"].contains(&&*ask.kind) {
        return Err(Error::refused("`kind` is decision or lesson"));
    }
    let about = About::gather(asking, &ask.about)?;
    let claim = Claim {
        kind: ClaimKind::Decided,
        topic: ask.kind,
        entity: about.entity,
        value: json!(ask.text.trim()),
        side: None,
        at: Some(asking.brain.store.clock.stamp()),
        by: asking.who.name.clone(),
        evidence: about.evidence,
    };
    keep(asking, claim, (&ask.about, &about.entities), &Words::note(&ask.text), &ask.audience, |_, _| Ok(()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Add {
    title: String,
    text: String,
    link: Option<String>,
    #[serde(default)]
    about: Vec<String>,
    #[serde(default = "everyone")]
    audience: String,
}

fn add(asking: &Asking<'_>, ask: Add) -> Result<Answer> {
    let title = ask.title.trim();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(Error::refused("give it a title of at most 200 characters"));
    }
    if let Some(link) =
        ask.link.as_ref().filter(|link| !link.starts_with("https://") && !link.starts_with("http://"))
    {
        return Err(Error::refused(format!(
            "`link` is an address that begins with https://, and not `{link}`"
        )));
    }
    let about = About::gather(asking, &ask.about)?;
    let claim = Claim {
        kind: ClaimKind::Decided,
        topic: "document".into(),
        entity: about.entity,
        value: json!(title),
        side: None,
        at: Some(asking.brain.store.clock.stamp()),
        by: asking.who.name.clone(),
        evidence: about.evidence,
    };
    let words = Words {
        title: title.to_owned(),
        text: &ask.text,
        channel: "doc",
        link: ask.link,
        most: LONGEST_DOCUMENT,
    };
    keep(asking, claim, (&ask.about, &about.entities), &words, &ask.audience, |_, _| Ok(()))
}

fn correct(asking: &Asking<'_>, ask: Correct) -> Result<Answer> {
    if ask.topic.trim().is_empty() || ask.value.is_null() {
        return Err(Error::refused("give the topic and the right value"));
    }
    let about = About::gather(asking, std::slice::from_ref(&ask.entity))?;
    if about.entity.is_none() {
        return Err(Error::refused("`entity` takes the id of a person or a company; `find` gives it"));
    }
    let shown = ask.value.as_str().map_or_else(|| ask.value.to_string(), ToOwned::to_owned);
    let text = format!("{} is {shown}: {}", ask.topic.trim(), ask.why.trim());
    let claim = Claim {
        kind: ClaimKind::Decided,
        topic: ask.topic.trim().to_owned(),
        entity: about.entity,
        value: ask.value,
        side: None,
        at: Some(asking.brain.store.clock.stamp()),
        by: asking.who.name.clone(),
        evidence: about.evidence,
    };
    let cited = std::slice::from_ref(&ask.entity);
    keep(asking, claim, (cited, &about.entities), &Words::note(&text), &ask.audience, |_, _| Ok(()))
}

/// What a person says of something another module keeps.
pub(crate) struct Word {
    pub topic: String,
    pub entity: Option<String>,
    pub value: Value,
    /// In words, as the note that is kept of it.
    pub text: String,
}

/// Keeps a person's word about the thing with this id. `then` runs in the same transaction, with the id of the claim.
pub(crate) fn say(
    asking: &Asking<'_>,
    word: Word,
    about: &str,
    audience: &str,
    then: impl FnOnce(&Transaction<'_>, &str) -> Result<()>,
) -> Result<Answer> {
    let cited = [about.to_owned()];
    let gathered = About::gather(asking, &cited)?;
    let claim = Claim {
        kind: ClaimKind::Decided,
        topic: word.topic,
        entity: word.entity,
        value: word.value,
        side: None,
        at: Some(asking.brain.store.clock.stamp()),
        by: asking.who.name.clone(),
        evidence: gathered.evidence,
    };
    keep(asking, claim, (&cited, &gathered.entities), &Words::note(&word.text), audience, then)
}

/// What a statement is about, as the caller may see it.
#[derive(Default)]
struct About {
    entity: Option<String>,
    /// All companies and people it is about, also by way of a task or a note.
    entities: Vec<String>,
    evidence: Vec<Evidence>,
}

impl About {
    fn gather(asking: &Asking<'_>, ids: &[String]) -> Result<Self> {
        let entities = asking.brain.store.read(|db| evidence::entities_of(db, ids))?;
        let mut about = Self { entities, ..Self::default() };
        for id in ids {
            // Opened as the caller: one they may not read is refused like one that is not there.
            asking.brain.call(asking.who, "open", json!({ "id": id }))?;
            match id::kind(id) {
                Some("ent") => about.entity = about.entity.or_else(|| Some(id.clone())),
                Some("item") => about.evidence.push(whole(asking, id)?),
                _ => about
                    .evidence
                    .extend(asking.brain.store.read(|db| evidence::of(db, std::slice::from_ref(id)))?),
            }
        }
        Ok(about)
    }
}

fn whole(asking: &Asking<'_>, item: &str) -> Result<Evidence> {
    let rev = asking
        .brain
        .store
        .read(|db| Ok(db.query_row("select rev from item where id = ?1", [item], |row| row.get(0))?))?;
    Ok(Evidence { item: item.to_owned(), rev, quote: None })
}

/// What somebody says, as the item that is kept of it.
struct Words<'a> {
    title: String,
    text: &'a str,
    channel: &'a str,
    link: Option<String>,
    most: usize,
}

impl<'a> Words<'a> {
    fn note(text: &'a str) -> Self {
        Self {
            title: text.trim().chars().take(80).collect(),
            text,
            channel: "note",
            link: None,
            most: LONGEST,
        }
    }
}

/// Keeps the words as an item and the claim that rests on it, in one transaction.
fn keep(
    asking: &Asking<'_>,
    mut claim: Claim,
    (cited, entities): (&[String], &[String]),
    words: &Words<'_>,
    audience: &str,
    then: impl FnOnce(&Transaction<'_>, &str) -> Result<()>,
) -> Result<Answer> {
    let text = words.text.trim();
    if text.is_empty() || text.chars().count() > words.most {
        return Err(Error::refused(format!("the text must have 1 to {} characters", words.most)));
    }
    let (config, store) = (&asking.brain.config, &asking.brain.store);
    if !asking.who.is_in(config, audience) {
        return Err(Error::refused(format!("you are in no audience `{audience}`")));
    }
    // Words about something say that it is there, and more. So whoever will read them must be able to open it already.
    asking.all_may_open(audience, cited)?;
    let keys = asking.who.email.iter().map(Key::email).collect();
    let document = Document {
        channel: words.channel.into(),
        title: Some(words.title.clone()),
        url: words.link.clone(),
        at: Some(store.clock.now()),
        parties: vec![Party {
            name: Some(asking.who.name.clone()),
            keys,
            role: Some("author".into()),
            ..Party::default()
        }],
        segments: vec![Segment::by(0, text)],
        ..Document::default()
    };
    let id = store.write(|tx| {
        let item = collect::tell(tx, config, &store.clock, audience, &document)?;
        claim.evidence.insert(0, Evidence { item: item.clone(), rev: 1, quote: None });
        let id = claim::write(tx, &store.clock, &claim)?;
        evidence::is_about(tx, &item, entities)?;
        then(tx, &id)?;
        // Now that it is known what the words are about.
        audience::decide(tx, config, &store.clock, &item)?;
        Ok(id)
    })?;
    Ok(Answer::of(json!({ "id": id })))
}

/// Whoever wrote something may take it back; what an agent wrote, any person may.
pub(crate) fn may_take_back(asking: &Asking<'_>, author: &str) -> Result<()> {
    let config = &asking.brain.config;
    let by_agent = config.agents.contains_key(author);
    let is_person = config.people.contains_key(&asking.who.name);
    if author == asking.who.name || (by_agent && is_person) {
        return Ok(());
    }
    Err(Error::refused("only its author may take this back, or a person when an agent told it"))
}

fn retract(asking: &Asking<'_>, ask: Retract) -> Result<Answer> {
    asking.brain.call(asking.who, "open", json!({ "id": ask.id }))?;
    let (brain, store) = (asking.brain, &asking.brain.store);
    if let Some(retract) = id::kind(&ask.id).and_then(|kind| brain.registry.retracters.get(kind)) {
        let note = retract(asking, &ask.id, ask.why.trim())?;
        let answer = Answer::of(json!({ "retracted": ask.id }));
        return Ok(match note {
            Some(note) => answer.note(note),
            None => answer,
        });
    }
    let author = store.read(|db| claim::author(db, &ask.id))?.unwrap_or_default();
    may_take_back(asking, &author)?;
    store.write(|tx| {
        claim::withdraw(tx, &ask.id, &format!("{}: {}", asking.who.name, ask.why.trim()))?;
        // The words themselves come first; what they were about is not theirs to take back.
        let words = "select item_id from evidence where thing_id = ?1 and ord = 0";
        let words: String = tx.query_row(words, [&ask.id], |row| row.get(0))?;
        collect::untell(tx, &brain.config, &store.clock, &words)
    })?;
    Ok(Answer::of(json!({ "retracted": ask.id })))
}
