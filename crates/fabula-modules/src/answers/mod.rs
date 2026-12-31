//! Questions asked in Slack, answered there: to one person with that person's rights, to a channel only with what everyone in it
//! may read. It writes nothing but answers to who asked.

mod follow;
mod socket;

use std::collections::{BTreeMap, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use fabula_core::http::{Http, Request};
use fabula_core::protocol::AdapterError;
use fabula_core::registry::Service;
use fabula_core::{Brain, Config, Error, Manifest, Module, Registry, Result, Setup, Stop, Who};
use serde::Deserialize;
use serde_json::{Value, json};

use self::follow::Followed;
use crate::slack::{accepted, file};
use crate::sources::shape::text_at;

const NAME: &str = "slack_answers";
/// Questions answered at the same time.
const AT_ONCE: usize = 4;
/// Messages of a thread that are given with a question, so that "and when?" is understood.
const BEFORE: usize = 10;
/// A channel with more people is not looked through.
const MOST_MEMBERS: usize = 500;
/// Of the files of a talk no more than this goes to the model with a question.
const MOST_OF_FILES: usize = 60_000;
/// Slack shows a longer message in pieces.
const LONGEST: usize = 11_000;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// `env:` or `file:`, as a source's secrets. The bot's token: xoxb-…
    token: String,
    /// The app's own token, xapp-…, with which it listens.
    app_token: String,
    /// What may be told in a channel: items of these audiences, and of them only what everyone in the channel may read. Without
    /// it, questions are answered in direct messages only.
    #[serde(default)]
    in_channels: Vec<String>,
    /// For so long after it was named in a thread, a reply there needs not name it again. The app then has to get what is said in its channels:
    /// without `message.channels` among its events there is nothing to follow.
    #[serde(default)]
    follow_hours: u64,
    #[serde(default = "address")]
    url: String,
}

fn address() -> String {
    "https://slack.com/api".into()
}

pub struct SlackAnswers;

impl Module for SlackAnswers {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: NAME,
            about: "Answers in Slack who writes to the app, with the rights of whoever asks",
            needs: &["ask"],
            default_on: false,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let settings: Settings = setup.settings()?;
        let known = setup.config.audiences();
        if let Some(audience) = settings.in_channels.iter().find(|one| !known.contains_key(*one)) {
            let what = format!("nobody is in the audience `{audience}`");
            return Err(Error::config(format!("modules.{NAME}.in_channels"), what));
        }
        let secret =
            |name: &str, reference: &str| setup.config.secret(&format!("modules.{NAME}.{name}"), reference);
        let api = |token: String| Api {
            http: Http::new().with_header("authorization", format!("Bearer {token}")),
            url: settings.url.trim_end_matches('/').to_owned(),
        };
        registry.service(Answers {
            bot: api(secret("token", &settings.token)?),
            app: api(secret("app_token", &settings.app_token)?),
            in_channels: settings.in_channels,
            followed: Followed::new(settings.follow_hours),
            people: Mutex::default(),
        });
        Ok(())
    }
}

struct Api {
    http: Http,
    url: String,
}

impl Api {
    fn read(&self, method: &str, form: &[(&str, &str)]) -> Result<Value, AdapterError> {
        accepted(method, self.http.send(&self.request(method, form))?.json()?)
    }

    /// Sent once: a message that was sent twice is worse than one that was not. Slack shows no page beside a link in it, as it would fetch that page.
    fn write(&self, method: &str, form: &[(&str, &str)]) -> Result<Value, AdapterError> {
        let form = [form, &[("unfurl_links", "false"), ("unfurl_media", "false")]].concat();
        accepted(method, self.http.once(&self.request(method, &form))?.json()?)
    }

    fn request(&self, method: &str, form: &[(&str, &str)]) -> Request {
        // Without a field it would be no form, and a GET.
        let form = if form.is_empty() { &[("_", "")] } else { form };
        Request::form(format!("{}/{method}", self.url), form)
    }

    fn all(&self, method: &str, form: &[(&str, &str)], list: &str) -> Result<Vec<Value>, AdapterError> {
        let mut found = Vec::new();
        let mut cursor = String::new();
        loop {
            let mut form = form.to_vec();
            form.extend([("limit", "200"), ("cursor", &cursor)]);
            let answer = self.read(method, &form)?;
            found.extend(answer[list].as_array().into_iter().flatten().cloned());
            match text_at(&answer, "response_metadata.next_cursor") {
                Some(next) if next != cursor && found.len() <= MOST_MEMBERS => cursor = next,
                _ => return Ok(found),
            }
        }
    }
}

/// The app itself, and the workspace it is in.
struct Me {
    user: String,
    team: String,
}

/// Something someone asked.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Question {
    channel: String,
    /// Between this person and the app only.
    direct: bool,
    user: String,
    ts: String,
    /// The message the thread hangs on, when it was asked in one.
    thread: Option<String>,
    text: String,
    files: Vec<Value>,
    /// Whether it was said to us: in a channel, whether it names us.
    names_us: bool,
}

impl Question {
    /// The thread it is in, or begins.
    fn place(&self) -> &str {
        self.thread.as_ref().unwrap_or(&self.ts)
    }
}

struct Answers {
    bot: Api,
    app: Api,
    in_channels: Vec<String>,
    followed: Followed,
    /// Who each Slack user is, asked once: a mail address, or none when they are not of this workspace.
    people: Mutex<BTreeMap<String, Option<Person>>>,
}

#[derive(Clone, Debug)]
struct Person {
    email: Option<String>,
    bot: bool,
}

impl Service for Answers {
    fn name(&self) -> &str {
        NAME
    }

    fn run(&self, brain: &Brain, stop: &Stop) -> Result<()> {
        let who = self.bot.read("auth.test", &[])?;
        let me = Me {
            user: text_at(&who, "user_id").unwrap_or_default(),
            team: text_at(&who, "team_id").unwrap_or_default(),
        };
        let (send, receive) = channel();
        let receive = Mutex::new(receive);
        thread::scope(|scope| {
            for _ in 0..AT_ONCE {
                scope.spawn(|| self.work(brain, &me, &receive));
            }
            // The workers end when there is nobody left to send them a question.
            self.listen(brain, stop, &me, send)
        })
    }
}

impl Answers {
    fn listen(&self, brain: &Brain, stop: &Stop, me: &Me, send: Sender<Question>) -> Result<()> {
        let mut seen: VecDeque<(String, String)> = VecDeque::new();
        while !stop.is_set() {
            let opened = self.app.read("apps.connections.open", &[])?;
            let url = text_at(&opened, "url")
                .ok_or_else(|| AdapterError::permanent("Slack gave no address to listen at"))?;
            let up = || brain.service_is_up(NAME);
            // Slack ends each connection after some hours; then it is opened anew.
            socket::listen(&url, stop, up, |event| {
                let Some(question) = question(event, &me.user) else { return };
                if question.names_us && !question.direct {
                    self.followed.named(&question.channel, question.place(), Instant::now());
                }
                if !question.names_us
                    && !self.followed.is(&question.channel, question.place(), Instant::now())
                {
                    return;
                }
                let key = (question.channel.clone(), question.ts.clone());
                // Slack sends again what it is not sure we got.
                if !seen.contains(&key) {
                    seen.push_back(key);
                    if seen.len() > 1_000 {
                        seen.pop_front();
                    }
                    let _ = send.send(question);
                }
            })?;
        }
        Ok(())
    }

    fn work(&self, brain: &Brain, me: &Me, receive: &Mutex<Receiver<Question>>) {
        loop {
            let next = receive.lock().unwrap_or_else(PoisonError::into_inner).recv();
            let Ok(question) = next else { return };
            if let Err(error) = self.answer(brain, me, &question) {
                tracing::error!(%error, "a question asked in Slack could not be answered");
            }
        }
    }

    fn answer(&self, brain: &Brain, me: &Me, question: &Question) -> Result<()> {
        let who = match self.may_read(&brain.config, me, question)? {
            Ok(who) => who,
            // Nobody asked us: what we may not answer passes without a word.
            Err(_) if !question.names_us => return Ok(()),
            Err(why) => {
                self.followed.forget(&question.channel, question.place());
                return self.tell_only_them(question, why);
            }
        };
        if !question.names_us {
            return self.answer_if_meant(brain, me, question, &who);
        }
        let form = [
            ("channel", question.channel.as_str()),
            ("thread_ts", question.place()),
            ("text", "Looking it up …"),
        ];
        let posted = self.bot.write("chat.postMessage", &form)?;
        let asked = self.asked(me, question);
        let text = match brain.call(&who, "ask", asked) {
            Ok(answer) => written(&answer.result, &answer.notes),
            Err(Error::Refused(why)) => escape(&format!("I could not look that up: {why}")),
            Err(error) => {
                tracing::error!(%error, "a question asked in Slack failed");
                "Something went wrong on my side. Ask me again in a few minutes.".to_owned()
            }
        };
        let ts = text_at(&posted, "ts").unwrap_or_default();
        let form = [("channel", question.channel.as_str()), ("ts", &ts), ("text", &text)];
        self.bot.write("chat.update", &form)?;
        Ok(())
    }

    /// A reply in a thread we follow. It may be meant for somebody else there, and then nobody sees that we read it.
    fn answer_if_meant(&self, brain: &Brain, me: &Me, question: &Question, who: &Who) -> Result<()> {
        let mut asked = self.asked(me, question);
        asked["unnamed"] = json!(true);
        let answer = brain.call(who, "ask", asked)?;
        if answer.result["silent"] == true {
            self.followed.was_silent(&question.channel, question.place());
            return Ok(());
        }
        self.followed.answered(&question.channel, question.place());
        let text = written(&answer.result, &answer.notes);
        let form = [("channel", question.channel.as_str()), ("thread_ts", question.place()), ("text", &text)];
        self.bot.write("chat.postMessage", &form)?;
        Ok(())
    }

    /// Whose eyes the answer is for, or why there is none.
    fn may_read(&self, config: &Config, me: &Me, question: &Question) -> Result<Result<Who, &'static str>> {
        let Some(who) = self.who(config, me, &question.user)? else {
            return Ok(Err(STRANGER));
        };
        if question.direct {
            return Ok(Ok(who));
        }
        if self.in_channels.is_empty() {
            return Ok(Err(DIRECT_ONLY));
        }
        let about = self.bot.read("conversations.info", &[("channel", &question.channel)])?;
        let shared = ["is_ext_shared", "is_pending_ext_shared", "is_org_shared"];
        if shared.iter().any(|name| about["channel"][name] == true) {
            return Ok(Err(SHARED));
        }
        let members = self.bot.all("conversations.members", &[("channel", &question.channel)], "members")?;
        if members.len() > MOST_MEMBERS {
            return Ok(Err(TOO_MANY));
        }
        let mut others = Vec::new();
        for member in members.iter().filter_map(Value::as_str).filter(|member| *member != me.user) {
            if self.person(me, member)?.is_some_and(|person| person.bot) {
                continue;
            }
            // One we do not know may be a guest, or someone who left the config: they read nothing, so nor does the channel.
            let Some(other) = self.who(config, me, member)? else { return Ok(Err(UNKNOWN_READER)) };
            others.push(other);
        }
        let who = who.within(&self.in_channels).beside(&others);
        // Anyone in the workspace can open a public channel, whoever is in it now.
        let public = about["channel"]["is_private"] != true;
        Ok(Ok(if public { who.within(&["everyone".to_owned()]) } else { who }))
    }

    /// The person of the config a Slack user is. Someone of another workspace is nobody, whatever address they show.
    fn who(&self, config: &Config, me: &Me, user: &str) -> Result<Option<Who>> {
        let person = self.person(me, user)?;
        Ok(person
            .filter(|person| !person.bot)
            .and_then(|person| Who::of_keys(config, person.email.as_deref(), &format!("slack:{user}"))))
    }

    fn person(&self, me: &Me, user: &str) -> Result<Option<Person>> {
        if let Some(held) = self.people.lock().unwrap_or_else(PoisonError::into_inner).get(user) {
            return Ok(held.clone());
        }
        let found = self.bot.read("users.info", &[("user", user)])?["user"].take();
        let ours = text_at(&found, "team_id").as_ref() == Some(&me.team)
            && found["is_stranger"] != true
            && found["deleted"] != true;
        let person = ours.then(|| Person {
            email: text_at(&found, "profile.email"),
            bot: found["is_bot"] == true || user == "USLACKBOT",
        });
        self.people.lock().unwrap_or_else(PoisonError::into_inner).insert(user.to_owned(), person.clone());
        Ok(person)
    }

    /// The question, with what the two said in this thread before and what the files say that they put there: the one who asks, and we. What others
    /// wrote there is not ours to send to a model. Without the right to read the thread, the question alone.
    fn asked(&self, me: &Me, question: &Question) -> Value {
        let mut said = Vec::new();
        if let Some(thread) = &question.thread {
            let form = [("channel", question.channel.as_str()), ("ts", thread)];
            said = self.bot.all("conversations.replies", &form, "messages").unwrap_or_default();
            said.retain(|message| message["ts"] != question.ts.as_str());
        }
        let lines: Vec<String> = said
            .iter()
            .filter_map(|message| {
                let whose = match message["user"].as_str()? {
                    user if user == me.user => "You",
                    user if user == question.user => "They",
                    _ => return None,
                };
                Some(format!("{whose}: {}", unescape(&text_at(message, "text")?)))
            })
            .collect();
        let mut before = lines[lines.len().saturating_sub(BEFORE)..].join("\n");
        // The newest first: of what is too much, the oldest is left out.
        let theirs = said.iter().rev().filter(|message| message["user"] == question.user.as_str());
        let files = theirs.flat_map(|message| message["files"].as_array().into_iter().flatten());
        let mut left = MOST_OF_FILES;
        for one in question.files.iter().chain(files) {
            before.push_str(&self.says(one, &mut left));
        }
        json!({ "question": question.text, "before": before })
    }

    /// What a file says, as far as there is room for it. One that cannot be read is named, so that nobody takes it for read.
    fn says(&self, one: &Value, left: &mut usize) -> String {
        let name = text_at(one, "name").unwrap_or_else(|| "a file".into());
        let found = file(&self.bot.http, &self.bot.url, one).unwrap_or_else(|error| {
            tracing::warn!(%error, "a file in Slack could not be read");
            None
        });
        let Some(found) = found.filter(|found| !found.parts.is_empty()) else {
            return format!(
                "\n\nThey sent the file \"{name}\", which you cannot read. Say so if it matters."
            );
        };
        let mut text = found.parts.join("\n");
        let cut = text.len() > *left;
        text.truncate(text.floor_char_boundary(*left));
        *left -= text.len();
        let rest =
            if cut || found.why.is_some() { " It goes on, and you do not see the rest: say so." } else { "" };
        format!("\n\nThey sent the file \"{name}\".{rest} It says:\n{text}")
    }

    /// Shown to who asked and to nobody else, also in a channel.
    fn tell_only_them(&self, question: &Question, text: &str) -> Result<()> {
        let mut form = vec![("channel", question.channel.as_str()), ("text", text)];
        if question.direct {
            self.bot.write("chat.postMessage", &form)?;
            return Ok(());
        }
        form.push(("user", &question.user));
        form.extend(question.thread.as_ref().map(|thread| ("thread_ts", thread.as_str())));
        self.bot.write("chat.postEphemeral", &form)?;
        Ok(())
    }
}

const STRANGER: &str = "I do not know you yet. Ask whoever looks after Fabula to add you to its config, with the mail address you \
                        have here.";
const DIRECT_ONLY: &str = "I answer in direct messages only. Write to me there.";
const SHARED: &str =
    "This channel is shared with another company, so I say nothing here. Write to me directly.";
const TOO_MANY: &str =
    "There are too many people here for me to tell what all of them may read. Write to me directly.";
const UNKNOWN_READER: &str = "Someone in this channel is not known to me, so I cannot tell what may be said here. Write to me \
                              directly.";

/// What an event asks, if it asks anything: a message to the app, one that names it, or a reply in a thread that may go on from an answer.
fn question(event: &Value, me: &str) -> Option<Question> {
    let direct = event["channel_type"] == "im";
    let is_message = event["type"] == "message";
    let names_us = event["type"] == "app_mention" || is_message && direct;
    // What a program wrote, an edit, someone who joined: none is a question.
    let subtype = event["subtype"].as_str();
    let by_a_person = event["bot_id"].is_null()
        && matches!(subtype, None | Some("file_share" | "thread_broadcast"))
        && event["user"] != me;
    if !(names_us || is_message) || !by_a_person {
        return None;
    }
    let written = text_at(event, "text").unwrap_or_default();
    let ts = text_at(event, "ts")?;
    let thread = text_at(event, "thread_ts").filter(|thread| *thread != ts);
    // One that names us comes a second time, as that. One that opens with somebody's name is for them.
    let is_for_another = written.contains(&format!("<@{me}")) || written.trim_start().starts_with("<@");
    if !names_us && (thread.is_none() || is_for_another) {
        return None;
    }
    let text = unescape(&written.replace(&format!("<@{me}>"), " "));
    let mut text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let files = event["files"].as_array().cloned().unwrap_or_default();
    if text.is_empty() && names_us && !files.is_empty() {
        "What does this file say?".clone_into(&mut text);
    }
    Some(Question {
        channel: text_at(event, "channel")?,
        direct,
        user: text_at(event, "user")?,
        ts,
        thread,
        text,
        files,
        names_us,
    })
    .filter(|question| !question.text.is_empty())
}

/// An answer as Slack shows it: each id as a number, and what the numbers stand for below.
fn written(answer: &Value, notes: &[String]) -> String {
    let mut text = escape(answer["answer"].as_str().unwrap_or_default()).replace("**", "*");
    let mut below = String::new();
    for (place, source) in answer["sources"].as_array().into_iter().flatten().enumerate() {
        let number = place + 1;
        let id = source["id"].as_str().unwrap_or_default();
        text = text.replace(id, &number.to_string());
        let title = escape(source["title"].as_str().unwrap_or(id)).replace('|', " ");
        let title = match source["url"].as_str().filter(|url| url.starts_with("http")) {
            Some(url) => format!("<{}|{title}>", url.replace(['<', '>', '|'], "")),
            None => title,
        };
        let day = source["at"].as_str().and_then(|at| at.get(..10)).map(|day| format!(", {day}"));
        below.push_str(&format!("\n{number}. {title}{}", day.unwrap_or_default()));
    }
    for note in notes {
        below.push_str(&format!("\n_{}_", escape(note)));
    }
    if text.len() + below.len() > LONGEST {
        let end = text.floor_char_boundary(LONGEST.saturating_sub(below.len()));
        text.truncate(end);
        text.push_str(" … (cut: ask for less)");
    }
    if below.is_empty() { text } else { format!("{text}\n{below}") }
}

/// Nothing in an answer may call the whole channel or name someone.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// How long one read of the connection waits before it looks whether to stop.
const TICK: Duration = Duration::from_secs(1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_person_who_writes_to_us_asks() {
        let event = |more: Value| {
            let mut event = json!({ "type": "message", "channel_type": "im", "channel": "D1", "user": "U1", "ts": "1.1",
                                    "text": "<@UME>  what &amp; when?" });
            event.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            question(&event, "UME")
        };
        assert_eq!(event(json!({})).unwrap().text, "what & when?");
        assert!(
            event(json!({ "type": "app_mention", "channel_type": "channel" })).is_some_and(|q| !q.direct)
        );
        for no in [
            json!({ "bot_id": "B1" }),
            json!({ "subtype": "message_changed" }),
            json!({ "user": "UME" }),
            json!({ "channel_type": "channel" }),
            json!({ "text": "<@UME>" }),
            json!({ "channel_type": "channel", "thread_ts": "1.0" }),
            json!({ "channel_type": "channel", "thread_ts": "1.0", "text": "<@UBEN> and when?" }),
        ] {
            assert_eq!(event(no.clone()), None, "{no}");
        }
        let reply =
            event(json!({ "channel_type": "channel", "thread_ts": "1.0", "text": "and when?" })).unwrap();
        assert!(!reply.names_us && !reply.direct);
        let file = json!({ "subtype": "file_share", "text": "", "files": [{ "name": "terms.pdf" }] });
        assert_eq!(event(file).unwrap().text, "What does this file say?");
    }

    #[test]
    fn an_answer_calls_nobody_and_numbers_its_sources() {
        let id = "item_0123456789abcdef01234567";
        let answer = json!({ "answer": format!("**Two** domes <!channel> [{id}]."), "sources": [
            { "id": id, "title": "Call | intro", "url": "https://x.test/1", "at": "2026-01-02T00:00:00Z" }] });
        let text = written(&answer, &["a note".into()]);
        assert_eq!(
            text,
            "*Two* domes &lt;!channel&gt; [1].\n\n1. <https://x.test/1|Call   intro>, 2026-01-02\n_a note_"
        );
    }
}
