//! `fabula.toml`: the one file that says what runs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use crate::audience::{self, LISTS};
use crate::{Error, Result};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub company: Company,
    /// Where the database is, from the config's own folder.
    #[serde(default = "default_database")]
    pub database: PathBuf,
    #[serde(default)]
    pub people: BTreeMap<String, Person>,
    #[serde(default)]
    pub agents: BTreeMap<String, Agent>,
    #[serde(default)]
    pub sources: BTreeMap<String, Source>,
    #[serde(default)]
    pub visibility: Visibility,
    #[serde(default)]
    pub models: BTreeMap<String, Model>,
    #[serde(default)]
    pub modules: BTreeMap<String, ModuleSetting>,
    /// Folders of questions, page outlines and stages: built-in ones by name, your own as `packs/<name>` beside the config.
    #[serde(default)]
    pub packs: Vec<String>,
    #[serde(default)]
    pub server: Server,
    /// The folder the file is in. Paths in the config start here.
    #[serde(skip)]
    pub root: PathBuf,
    /// Set by a command that asks nobody outside, as `fabula status`: it runs without the secrets the environment lacks, so that a
    /// monitor needs none of them.
    #[serde(skip)]
    pub asks_nobody: bool,
    /// All that decides who may read an item, as one word. Worked out once.
    #[serde(skip)]
    pub(crate) visibility_mark: OnceLock<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Company {
    pub name: String,
    /// One or two sentences a model reads before every question: what the company does, for whom.
    #[serde(default)]
    pub about: String,
    /// Mail domains of our own people. This is how Fabula tells us from them.
    #[serde(default)]
    pub domains: Vec<String>,
    /// Domains many companies share, besides the well-known mail providers: they never identify a company.
    #[serde(default)]
    pub shared_domains: Vec<String>,
    /// Words that people of your trade write where a company's name belongs and that name none, besides `Freelance` and the like.
    #[serde(default)]
    pub no_company: Vec<String>,
    /// The languages people write in, for word search. ISO 639-1.
    #[serde(default = "default_languages")]
    pub languages: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Person {
    pub email: Option<String>,
    /// The day the address became theirs: `2026-01-31`. Older mails, meetings and private channels that were for the address are not for
    /// them. Needed when someone gets the address of a person who left.
    pub since: Option<String>,
    /// Addresses they had before: what was for these is for them. An empty list says that there were none.
    pub former: Option<Vec<String>>,
    /// Audiences besides `everyone`.
    #[serde(default)]
    pub audiences: Vec<String>,
    /// Who they are elsewhere: `github:ann`, `slack:U0123`.
    #[serde(default)]
    pub keys: Vec<String>,
}

impl Person {
    /// How they stand in the list of an audience that came from a source.
    pub(crate) fn listed_as(&self, name: &str) -> String {
        self.email.clone().unwrap_or_else(|| format!("person:{name}"))
    }

    /// Whether an entry of a source's list means them by something else than the address they have now.
    pub(crate) fn is_also(&self, entry: &str) -> bool {
        let former = self.former.iter().flatten().any(|email| email.trim().eq_ignore_ascii_case(entry));
        former
            || self.keys.iter().any(|key| {
                key == entry
                    || key.strip_prefix("email:").is_some_and(|email| email.eq_ignore_ascii_case(entry))
            })
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    /// Reads what this person may read. Without it, `everyone` and the audiences named here.
    pub acts_for: Option<String>,
    #[serde(default)]
    pub audiences: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub adapter: String,
    /// Not read any more, and shown to whom it was last shown. Take the source out of the config to show it to nobody.
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "hourly", deserialize_with = "duration")]
    pub every: Duration,
    /// How often everything is listed again, which is how a deletion is noticed when the source sends no word of it.
    #[serde(default = "weekly", deserialize_with = "duration")]
    pub full_every: Duration,
    /// Who reads what no rule covers. Without it such items are held.
    pub audience: Option<String>,
    /// What readers see of an item its source deleted.
    #[serde(default)]
    pub gone: Gone,
    #[serde(default)]
    pub config: Value,
    /// `token = "env:GITHUB_TOKEN"` or `"file:secrets/github"`. Never the secret itself.
    #[serde(default)]
    pub secrets: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gone {
    /// Deleted there, hidden here. It stays stored.
    #[default]
    Hide,
    /// Shown still, marked as gone.
    Keep,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Visibility {
    /// Read from the top; the first that fits decides.
    #[serde(default)]
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub when: When,
    /// An audience, or `held`.
    pub audience: String,
}

/// Every field that is given must fit.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct When {
    pub source: Option<String>,
    /// A stream of the source, by its name or by what people call it. A channel's name can change: its id is surer.
    pub stream: Option<String>,
    pub channel: Option<String>,
    /// A person or an organisation with this label took part.
    pub label: Option<String>,
    /// This one of yours took part, by their name under `[people]`: they wrote, got or were copied on it, were asked to it, spoke in it.
    pub person: Option<String>,
    /// One of these stands in the title, as a whole word, in any case.
    #[serde(default)]
    pub title_words: Vec<String>,
    /// It holds this matter, by its name under `[modules.sorting.matters]`, or any of them: `"*"`.
    pub matter: Option<String>,
    /// Nobody has sorted it yet as it is now.
    #[serde(default)]
    pub unsorted: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub provider: String,
    #[serde(default)]
    pub model: String,
    pub url: Option<String>,
    /// `env:` or `file:`, as a source's secrets.
    pub key: Option<String>,
    /// Whose text may be sent to it.
    #[serde(default = "everyone")]
    pub audiences: Vec<String>,
    /// Calls in one UTC day. When they are used up the work waits; nothing fails.
    #[serde(default = "default_calls")]
    pub calls_per_day: u32,
    #[serde(default = "two")]
    pub at_once: usize,
    /// Settings only this provider knows.
    #[serde(default)]
    pub options: BTreeMap<String, Value>,
}

/// `search = true`, or a table with the module's settings, which turns it on unless it says `enabled = false`.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum ModuleSetting {
    Switch(bool),
    Table(toml::Table),
}

impl ModuleSetting {
    pub fn is_on(&self) -> bool {
        match self {
            Self::Switch(on) => *on,
            Self::Table(table) => table.get("enabled").and_then(toml::Value::as_bool).unwrap_or(true),
        }
    }

    /// The module's own settings.
    pub fn table(&self) -> toml::Table {
        match self {
            Self::Switch(_) => toml::Table::new(),
            Self::Table(table) => {
                let mut table = table.clone();
                table.remove("enabled");
                table
            }
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    /// This machine only, unless you say otherwise. On any other address use HTTPS in front: keys are sent with each request.
    #[serde(default = "default_listen")]
    pub listen: String,
    /// The names it is reached by, when not on this machine only: `brain.acme.example`.
    #[serde(default)]
    pub hosts: Vec<String>,
    /// Lets people open the page with the account they have at work, and not with a key.
    pub sign_in: Option<SignIn>,
}

impl Default for Server {
    fn default() -> Self {
        Self { listen: default_listen(), hosts: Vec::new(), sign_in: None }
    }
}

/// Whoever tells us who somebody is, by OpenID Connect: Google, Okta, Keycloak and others.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignIn {
    /// `https://accounts.google.com`
    pub issuer: String,
    pub client_id: String,
    /// `env:` or `file:`
    pub client_secret: String,
    /// Where people open the page: `https://brain.acme.example`. They come back to `/signed-in` there.
    pub address: String,
    /// So long it stays open in a browser.
    #[serde(default = "thirty")]
    pub days: u32,
}

const fn thirty() -> u32 {
    30
}

impl SignIn {
    /// Who somebody is must not be read or changed on its way. Within this machine nobody is on the way.
    pub(crate) fn check(&self) -> Result<()> {
        for (name, address) in [("issuer", &self.issuer), ("address", &self.address)] {
            if !is_safe(address) {
                return Err(Error::config(format!("server.sign_in.{name}"), "it must begin with https://"));
            }
        }
        Ok(())
    }
}

/// Whether nobody between here and that address can listen in.
pub fn is_safe(address: &str) -> bool {
    let Ok(address) = url::Url::parse(address) else { return false };
    let here = ["127.0.0.1", "localhost", "[::1]"];
    address.scheme() == "https"
        || address.scheme() == "http" && address.host_str().is_some_and(|host| here.contains(&host))
}

impl Config {
    /// The value behind `env:NAME` or `file:path`. A secret written into the config itself is refused.
    pub fn secret(&self, at: &str, reference: &str) -> Result<String> {
        if let Some(name) = reference.strip_prefix("env:") {
            return match std::env::var(name) {
                Err(_) if self.asks_nobody => Ok(String::new()),
                found => found.map_err(|_| Error::config(at, format!("the environment has no {name}"))),
            };
        }
        if let Some(path) = reference.strip_prefix("file:") {
            let path = self.root.join(path);
            let text = std::fs::read_to_string(&path)
                .map_err(|error| Error::config(at, format!("{} cannot be read: {error}", path.display())))?;
            return Ok(text.trim().to_owned());
        }
        Err(Error::config(at, "write `env:NAME` or `file:path`, never the secret itself"))
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| Error::config(path.display().to_string(), format!("cannot be read: {error}")))?;
        let root = path.parent().filter(|root| !root.as_os_str().is_empty()).unwrap_or(Path::new("."));
        Self::parse(&text, root).map_err(|error| match error {
            Error::Config { at, what } if at.is_empty() => Error::config(path.display().to_string(), what),
            other => other,
        })
    }

    pub fn parse(text: &str, root: &Path) -> Result<Self> {
        let mut config: Self = toml::from_str(text).map_err(|error| Error::config("", error.to_string()))?;
        root.clone_into(&mut config.root);
        config.lower();
        config.check()?;
        Ok(config)
    }

    pub fn database(&self) -> PathBuf {
        self.root.join(&self.database)
    }

    /// Every audience the config names, with who is in it. `everyone` is all people and agents.
    pub fn audiences(&self) -> BTreeMap<String, Vec<String>> {
        let mut audiences =
            BTreeMap::from([("everyone".to_owned(), self.names().cloned().collect::<Vec<_>>())]);
        let people = self.people.iter().map(|(name, person)| (name, &person.audiences));
        let agents = self.agents.iter().map(|(name, agent)| (name, &agent.audiences));
        for (name, listed) in people.chain(agents) {
            for audience in listed.iter().filter(|audience| *audience != "everyone") {
                audiences.entry(audience.clone()).or_default().push(name.clone());
            }
        }
        audiences
    }

    /// Whom an entry of a source's list of readers means, by how they are listed. `last` is who has or had the address last, and whether
    /// the item is from before that: then it is for whoever had it before them.
    pub(crate) fn meant_by(&self, entry: &str, last: Option<(&str, bool)>) -> Option<String> {
        let (entry, email) = (entry.trim(), entry.trim().to_lowercase());
        let older = last.is_some_and(|(_, older)| older);
        let is_meant = |(name, person): &(&String, &Person)| {
            if person.email.as_ref() == Some(&email) {
                return !older;
            }
            person.is_also(entry) && last.is_none_or(|(last, older)| (last == *name) != older)
        };
        self.people.iter().find(is_meant).map(|(name, person)| person.listed_as(name))
    }

    /// Whether who may read an item can depend on a label.
    pub fn has_label_rules(&self) -> bool {
        self.visibility.rules.iter().any(|rule| rule.when.label.is_some())
    }

    pub(crate) fn has_sorting_rules(&self) -> bool {
        self.visibility.rules.iter().any(|rule| rule.when.unsorted || rule.when.matter.is_some())
    }

    pub(crate) fn has_person_rules(&self) -> bool {
        self.visibility.rules.iter().any(|rule| rule.when.person.is_some())
    }

    fn names(&self) -> impl Iterator<Item = &String> {
        self.people.keys().chain(self.agents.keys())
    }

    fn lower(&mut self) {
        for domain in self.company.domains.iter_mut().chain(&mut self.company.shared_domains) {
            *domain = domain.trim().to_lowercase();
        }
        for person in self.people.values_mut() {
            person.email = person.email.as_ref().map(|email| email.trim().to_lowercase());
        }
    }

    fn check(&self) -> Result<()> {
        self.server.sign_in.as_ref().map_or(Ok(()), SignIn::check)?;
        let audiences = self.audiences();
        if audiences.contains_key("held") {
            return Err(Error::config(
                "people.*.audiences",
                "`held` means that nobody reads it; give the audience another name",
            ));
        }
        if let Some(name) = audiences.keys().find(|name| *name == LISTS || audience::is_list(name)) {
            let what = format!("`{name}` is how Fabula names what a source has a list of readers for");
            return Err(Error::config("people.*.audiences", what));
        }
        let known = |at: String, audience: &str| {
            if audience == "held" || audiences.contains_key(audience) {
                return Ok(());
            }
            Err(Error::config(
                at,
                format!("nobody is in the audience `{audience}`; add it to a person's `audiences`"),
            ))
        };
        if self.sources.contains_key(crate::collect::OWN) {
            return Err(Error::config(
                format!("sources.{}", crate::collect::OWN),
                "the name is taken by Fabula itself",
            ));
        }
        for (name, source) in &self.sources {
            if let Some(audience) = &source.audience {
                known(format!("sources.{name}.audience"), audience)?;
            }
        }
        for (place, rule) in self.visibility.rules.iter().enumerate() {
            let at = format!("visibility.rules[{place}]");
            known(at.clone(), &rule.audience)?;
            self.check_rule(&at, &rule.when)?;
        }
        for (name, person) in &self.people {
            if let Some(since) = person.since.as_ref().filter(|since| !is_day(since)) {
                let what = format!("write a day like 2026-01-31, not `{since}`");
                return Err(Error::config(format!("people.{name}.since"), what));
            }
        }
        for (name, model) in &self.models {
            for audience in model.audiences.iter().filter(|audience| *audience != LISTS) {
                known(format!("models.{name}.audiences"), audience)?;
            }
        }
        for (name, agent) in &self.agents {
            if self.people.contains_key(name) {
                return Err(Error::config(format!("agents.{name}"), "a person has this name"));
            }
            let person = agent.acts_for.as_ref();
            if let Some(person) = person.filter(|person| !self.people.contains_key(*person)) {
                return Err(Error::config(
                    format!("agents.{name}.acts_for"),
                    format!("no person `{person}`"),
                ));
            }
        }
        Ok(())
    }

    /// A rule that can fit nothing is a mistake: one would think that it keeps something back.
    fn check_rule(&self, at: &str, when: &When) -> Result<()> {
        let nothing = |what: String| Err(Error::config(at, format!("{what}, so the rule would fit nothing")));
        let there = |one: &&String| *one == crate::collect::OWN || self.sources.contains_key(*one);
        if let Some(source) = when.source.as_ref().filter(|one| !there(one)) {
            return nothing(format!("no source `{source}`"));
        }
        if let Some(person) = when.person.as_ref().filter(|one| !self.people.contains_key(*one)) {
            return nothing(format!("no person `{person}` under [people]"));
        }
        if let Some(word) = when.title_words.iter().find(|word| !word.chars().any(char::is_alphanumeric)) {
            return nothing(format!("`{word}` holds no word"));
        }
        Ok(())
    }
}

fn is_day(text: &str) -> bool {
    text.len() == 10 && format!("{text}T00:00:00Z").parse::<jiff::Timestamp>().is_ok()
}

/// `90s`, `15m`, `6h`, `7d`.
pub fn parse_duration(text: &str) -> Option<Duration> {
    let unit = text.chars().last()?;
    let count: u64 = text[..text.len() - unit.len_utf8()].parse().ok()?;
    let seconds = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3_600,
        'd' => 86_400,
        _ => return None,
    };
    Some(Duration::from_secs(count.checked_mul(seconds)?))
}

fn duration<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Duration, D::Error> {
    let text = String::deserialize(from)?;
    parse_duration(&text)
        .ok_or_else(|| serde::de::Error::custom(format!("`{text}` is not like 15m, 6h or 7d")))
}

fn default_database() -> PathBuf {
    "fabula.db".into()
}
fn default_languages() -> Vec<String> {
    vec!["en".into()]
}
fn default_listen() -> String {
    "127.0.0.1:7117".into()
}
fn everyone() -> Vec<String> {
    vec!["everyone".into()]
}
const fn yes() -> bool {
    true
}
const fn two() -> usize {
    2
}
const fn default_calls() -> u32 {
    500
}
const fn hourly() -> Duration {
    Duration::from_secs(3_600)
}
const fn weekly() -> Duration {
    Duration::from_secs(7 * 86_400)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Config> {
        Config::parse(text, Path::new("."))
    }

    #[test]
    fn an_audience_nobody_is_in_is_a_mistake() {
        let error =
            parse("company.name = 'A'\n[sources.a]\nadapter = 'folder'\naudience = 'ownrs'").unwrap_err();
        assert!(error.to_string().contains("nobody is in the audience `ownrs`"), "{error}");
    }

    #[test]
    fn a_word_the_config_does_not_know_is_a_mistake() {
        assert!(parse("company.name = 'A'\ncompany.domain = 'a.com'").is_err());
    }

    #[test]
    fn a_secret_is_never_written_in_the_file() {
        let mut config = parse("company.name = 'A'").unwrap();
        for asks_nobody in [false, true] {
            config.asks_nobody = asks_nobody;
            assert!(config.secret("sources.a", "ghp_abc").is_err());
        }
    }

    #[test]
    fn a_module_is_on_by_a_switch_or_by_its_settings() {
        let config =
            parse("company.name = 'A'\n[modules]\na = true\nb = { x = 1 }\nc = { x = 1, enabled = false }")
                .unwrap();
        let on: Vec<_> =
            config.modules.iter().filter(|(_, setting)| setting.is_on()).map(|(id, _)| id).collect();
        assert_eq!(on, ["a", "b"]);
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("15m"), Some(Duration::from_secs(900)));
        assert_eq!(parse_duration("15"), None);
        assert_eq!(parse_duration(""), None);
    }
}
