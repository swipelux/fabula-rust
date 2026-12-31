//! Where modules plug in. This is the whole extension surface: the built-in features use nothing else.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fabula_protocol::{Adapter, AdapterError, AdapterInfo};
use rusqlite::Connection;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::http::Http;
use crate::model::{Models, Provider};
use crate::reader::View;
use crate::status::Trouble;
use crate::{Brain, Config, Error, Reader, Result, Step, Stop, Store, Who};

/// What a module is, for `fabula modules` and for the start.
#[derive(Clone, Copy, Debug)]
pub struct Manifest {
    pub id: &'static str,
    /// One line: what turning it on gives.
    pub about: &'static str,
    /// Modules that must be on too.
    pub needs: &'static [&'static str],
    pub default_on: bool,
}

pub trait Module: Send + Sync {
    fn manifest(&self) -> Manifest;

    /// The adapters the module gives. They are told of before there is a config, by `fabula adapters`.
    fn adapters(&self) -> Vec<Box<dyn AdapterKind>> {
        Vec::new()
    }

    /// Puts what else the module gives into the registry. Called once, only when the module is on.
    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()>;
}

/// What a module is given to set itself up.
pub struct Setup<'a> {
    pub config: &'a Config,
    pub store: &'a Arc<Store>,
    pub models: &'a Models,
    /// The module's own table of the config.
    pub settings: toml::Table,
    pub id: &'static str,
}

impl Setup<'_> {
    /// The module's settings as its own type. A word it does not know is a mistake, not ignored, if the type says so.
    pub fn settings<T: DeserializeOwned>(&self) -> Result<T> {
        let settings = toml::Value::Table(self.settings.clone());
        settings.try_into().map_err(|error| Error::config(format!("modules.{}", self.id), error.to_string()))
    }
}

/// A kind of adapter, before it is given a source.
pub trait AdapterKind: Send + Sync {
    fn info(&self) -> AdapterInfo;

    fn build(&self, source: SourceSetup) -> Result<Box<dyn Adapter>, AdapterError>;

    /// What of a source's settings shapes the documents made of what is stored, such as the fields a recipe names. When it changes they
    /// are made again. Empty when nothing does: then only a new `document_version` has them made again.
    fn shapes(&self, _: &SourceSetup) -> Result<String, AdapterError> {
        Ok(String::new())
    }
}

/// What an adapter is given for one source: its own config and secrets, and nothing of any other's.
#[derive(Clone)]
pub struct SourceSetup {
    pub name: String,
    pub config: Value,
    pub secrets: BTreeMap<String, String>,
    pub http: Http,
    /// Paths in `config` start here.
    pub root: PathBuf,
}

impl SourceSetup {
    pub fn config<T: DeserializeOwned>(&self) -> Result<T, AdapterError> {
        let config = if self.config.is_null() { json!({}) } else { self.config.clone() };
        serde_json::from_value(config)
            .map_err(|error| AdapterError::config(format!("sources.{}.config: {error}", self.name)))
    }

    pub fn secret(&self, name: &str) -> Result<&str, AdapterError> {
        self.secrets.get(name).map(String::as_str).ok_or_else(|| {
            AdapterError::config(format!("sources.{}.secrets needs `{name} = \"env:…\"`", self.name))
        })
    }
}

/// Work that is not about one item: it runs at a rhythm.
pub trait Job: Send + Sync {
    fn name(&self) -> &str;

    fn every(&self) -> Duration;

    /// Does what is due and says in one line what it did.
    fn run(&self, brain: &Brain, stop: &Stop) -> Result<String>;
}

/// Work that goes on for as long as Fabula runs, such as listening to a chat. When it ends with an error it is started again,
/// later each time.
pub trait Service: Send + Sync {
    fn name(&self) -> &str;

    /// Returns when `stop` is set, or when it cannot go on.
    fn run(&self, brain: &Brain, stop: &Stop) -> Result<()>;
}

/// What a tool answers with. The notes come first: they say what the answer leaves out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub notes: Vec<String>,
    pub result: Value,
}

impl Answer {
    pub fn of(result: Value) -> Self {
        Self { notes: Vec::new(), result }
    }

    #[must_use]
    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    pub fn to_json(&self) -> Value {
        if self.notes.is_empty() {
            json!({ "result": self.result })
        } else {
            json!({ "notes": self.notes, "result": self.result })
        }
    }
}

/// Who asks a tool, and what they may see.
pub struct Asking<'a> {
    pub brain: &'a Brain,
    pub who: &'a Who,
    pub reader: &'a Reader,
}

impl Asking<'_> {
    /// Says that something was asked for by a word that nothing here has: a `term`, a `view` or a `column`.
    pub fn missed(&self, kind: &str, word: &str) -> Result<()> {
        self.brain.registry.misses.iter().try_for_each(|note| note(self, kind, word))
    }

    /// Refuses what an audience may not read: for something that names these ids and that all of it will see.
    pub fn all_may_open(&self, audience: &str, ids: &[String]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let store = &self.brain.store;
        let id = store.read(|db| crate::audience::named(db, audience))?;
        let theirs = store.read(|db| crate::audience::open_to_all_of(db, &self.brain.config, id))?;
        let theirs = Reader::with_audiences(store, theirs, &self.brain.registry.views)?;
        let asking = Asking { brain: self.brain, who: self.who, reader: &theirs };
        for id in ids {
            let opener = crate::id::kind(id).and_then(|kind| self.brain.registry.openers.get(kind));
            if opener.map(|open| open(&asking, id)).transpose()?.flatten().is_none() {
                let what = format!("`{audience}` may not read {id}; name an `audience` that may");
                return Err(Error::refused(what));
            }
        }
        Ok(())
    }
}

type Run = Arc<dyn Fn(&Asking<'_>, Value) -> Result<Answer> + Send + Sync>;

/// Something a reader can call: over MCP, HTTP and the command line alike.
#[derive(Clone)]
pub struct Tool {
    pub name: &'static str,
    pub about: String,
    /// JSON Schema of the arguments.
    pub arguments: Value,
    /// It keeps something. A client may ask its person first.
    pub writes: bool,
    run: Run,
}

impl Tool {
    pub fn new<A: DeserializeOwned>(
        name: &'static str,
        about: impl Into<String>,
        arguments: Value,
        run: impl Fn(&Asking<'_>, A) -> Result<Answer> + Send + Sync + 'static,
    ) -> Self {
        let run = move |asking: &Asking<'_>, value: Value| {
            let value = if value.is_null() { json!({}) } else { value };
            let arguments =
                serde_json::from_value(value).map_err(|error| Error::refused(format!("{name}: {error}")))?;
            run(asking, arguments)
        };
        Self { name, about: about.into(), arguments, writes: false, run: Arc::new(run) }
    }

    #[must_use]
    pub fn that_writes(mut self) -> Self {
        self.writes = true;
        self
    }

    pub fn call(&self, asking: &Asking<'_>, arguments: Value) -> Result<Answer> {
        (self.run)(asking, arguments)
    }
}

/// Looks up what an id stands for. A module registers one for each kind of id it makes.
pub type Opener = Arc<dyn Fn(&Asking<'_>, &str) -> Result<Option<Value>> + Send + Sync>;

/// Takes back what someone wrote. `retract` calls it with the id and why.
pub type Retracter = Arc<dyn Fn(&Asking<'_>, &str, &str) -> Result<Option<String>> + Send + Sync>;

/// Something more to say of an entity wherever it is shown: its stage, its open tasks. A module registers it under its own word.
pub type Facet = Arc<dyn Fn(&Asking<'_>, &str) -> Result<Option<Value>> + Send + Sync>;

/// What a brief is asked for.
#[derive(Clone, Debug)]
pub struct Span {
    /// From this moment on.
    pub since: String,
    /// The moment it is asked.
    pub now: String,
    pub days: u32,
    /// Only what is of this one of ours; none is all of us.
    pub of: Option<Ours>,
    /// How many of a list to show. A count goes with a longer one.
    pub most: usize,
}

/// One of ours, as a section of a brief looks for them.
#[derive(Clone, Debug)]
pub struct Ours {
    /// As the config calls them.
    pub name: String,
    /// The person they are in what was collected, when they took part in any of it.
    pub entity: Option<String>,
}

/// Is told what was asked for in vain: of which kind, and the word.
pub type Miss = Arc<dyn Fn(&Asking<'_>, &str, &str) -> Result<()> + Send + Sync>;

/// What a module says in a brief of these days. Nothing when there is nothing to say.
pub type Section = Arc<dyn Fn(&Asking<'_>, &Span) -> Result<Option<Value>> + Send + Sync>;

/// Something that must always hold, asked of the real data. Gives what is wrong; nothing is well.
pub trait Checkup: Send + Sync {
    fn name(&self) -> &str;

    fn run(&self, brain: &Brain) -> Result<Vec<String>>;
}

/// A file that a browser gets from the server without a key: the page itself. So it holds nothing of the company. What the page shows, it
/// asks of the tools with its reader's key.
#[derive(Clone, Copy, Debug)]
pub struct WebFile {
    /// `/page.css`
    pub path: &'static str,
    /// Its content type.
    pub kind: &'static str,
    pub text: &'static str,
}

/// Looks for what a person must do something about, for `fabula status` and the alerts.
pub type Lookout = Arc<dyn Fn(&Connection) -> Result<Vec<Trouble>> + Send + Sync>;

/// All that the modules that are on have put in.
#[derive(Default)]
pub struct Registry {
    pub adapters: BTreeMap<String, Arc<dyn AdapterKind>>,
    pub providers: BTreeMap<String, Provider>,
    pub steps: Vec<Arc<dyn Step>>,
    pub jobs: Vec<Arc<dyn Job>>,
    pub services: Vec<Arc<dyn Service>>,
    pub tools: Vec<Tool>,
    pub views: Vec<View>,
    pub openers: BTreeMap<&'static str, Opener>,
    /// How each kind of thing that people and agents write is taken back, but for claims.
    pub retracters: BTreeMap<&'static str, Retracter>,
    pub facets: BTreeMap<String, Facet>,
    /// What each module says in a brief, by the section's name.
    pub sections: BTreeMap<String, Section>,
    pub misses: Vec<Miss>,
    pub checkups: Vec<Arc<dyn Checkup>>,
    /// What each module finds that a person must look at.
    pub lookouts: Vec<Lookout>,
    /// What a browser gets from the server without a key.
    pub web_files: Vec<WebFile>,
    pub(crate) tables: Vec<(&'static str, &'static [&'static str])>,
}

impl Registry {
    pub fn adapter(&mut self, kind: impl AdapterKind + 'static) {
        self.adapters.insert(kind.info().kind, Arc::new(kind));
    }

    pub fn provider(&mut self, name: &str, provider: Provider) {
        self.providers.insert(name.to_owned(), provider);
    }

    /// The module's own tables, as a list of changes that only grows.
    pub fn tables(&mut self, module: &'static str, changes: &'static [&'static str]) {
        self.tables.push((module, changes));
    }

    pub fn step(&mut self, step: impl Step + 'static) {
        self.steps.push(Arc::new(step));
    }

    pub fn job(&mut self, job: impl Job + 'static) {
        self.jobs.push(Arc::new(job));
    }

    pub fn service(&mut self, service: impl Service + 'static) {
        self.services.push(Arc::new(service));
    }

    pub fn tool(&mut self, tool: Tool) {
        self.tools.push(tool);
    }

    pub fn view(&mut self, view: View) {
        self.views.push(view);
    }

    pub fn opener(
        &mut self,
        kind: &'static str,
        open: impl Fn(&Asking<'_>, &str) -> Result<Option<Value>> + Send + Sync + 'static,
    ) {
        self.openers.insert(kind, Arc::new(open));
    }

    /// `retract` gets the thing's id and why, and gives a note for whoever asked, if there is something they should know.
    pub fn retracter(
        &mut self,
        kind: &'static str,
        retract: impl Fn(&Asking<'_>, &str, &str) -> Result<Option<String>> + Send + Sync + 'static,
    ) {
        self.retracters.insert(kind, Arc::new(retract));
    }

    pub fn facet(
        &mut self,
        name: impl Into<String>,
        say: impl Fn(&Asking<'_>, &str) -> Result<Option<Value>> + Send + Sync + 'static,
    ) {
        self.facets.insert(name.into(), Arc::new(say));
    }

    pub fn section(
        &mut self,
        name: impl Into<String>,
        say: impl Fn(&Asking<'_>, &Span) -> Result<Option<Value>> + Send + Sync + 'static,
    ) {
        self.sections.insert(name.into(), Arc::new(say));
    }

    pub fn on_miss(&mut self, note: impl Fn(&Asking<'_>, &str, &str) -> Result<()> + Send + Sync + 'static) {
        self.misses.push(Arc::new(note));
    }

    pub fn lookout(&mut self, look: impl Fn(&Connection) -> Result<Vec<Trouble>> + Send + Sync + 'static) {
        self.lookouts.push(Arc::new(look));
    }

    pub fn checkup(&mut self, checkup: impl Checkup + 'static) {
        self.checkups.push(Arc::new(checkup));
    }

    pub fn web_file(&mut self, file: WebFile) {
        self.web_files.push(file);
    }

    /// Two modules that give one name would hide each other.
    pub(crate) fn check(&self) -> Result<()> {
        let mut seen = BTreeSet::new();
        let steps = self.steps.iter().map(|step| format!("step {}", step.name()));
        let tools = self.tools.iter().map(|tool| format!("tool {}", tool.name));
        let views = self.views.iter().map(|view| format!("view {}", view.name));
        // Both are recorded under their name in one table.
        let services = self.services.iter().map(|service| service.name());
        let jobs = self.jobs.iter().map(|job| job.name()).chain(services).map(|name| format!("job {name}"));
        let files = self.web_files.iter().map(|file| format!("file {}", file.path));
        for name in steps.chain(tools).chain(views).chain(jobs).chain(files) {
            if !seen.insert(name.clone()) {
                return Err(Error::broken(format!("two modules give the {name}")));
            }
        }
        let steps: BTreeSet<&str> = self.steps.iter().map(|step| step.name()).collect();
        match self.steps.iter().find(|step| !steps.contains(step.after())) {
            Some(step) => Err(Error::broken(format!(
                "the step {} waits for {}, which is not on",
                step.name(),
                step.after()
            ))),
            None => Ok(()),
        }
    }
}
