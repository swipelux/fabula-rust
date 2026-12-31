//! Everything together: the store, the config and the modules that are on.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use fabula_protocol::{Adapter, AdapterError, Check, ErrorClass};
use jiff::SignedDuration;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use crate::collect::{Collector, Run};
use crate::model::Models;
use crate::parse::Parse;
use crate::reader::{self, kernel_views};
use crate::registry::{Answer, Asking, Job, Module, Registry, Service, Setup, Tool};
use crate::steps::{Engine, Lane};
use crate::workshop::Workshop;
use crate::{
    Clock, Config, Error, Reader, Result, Stop, Store, Who, audience, clock, collect, config, id, names,
    sorted, store,
};

/// How long to wait before a service that ended is started again: at first, and at most.
const SERVICE_WAIT: (Duration, Duration) = (Duration::from_secs(1), Duration::from_secs(300));

pub struct Brain {
    pub config: Arc<Config>,
    pub store: Arc<Store>,
    pub registry: Registry,
    pub models: Models,
    workshop: Workshop,
    parse: Arc<Parse>,
    /// The settings of each source as they were when we started.
    settled: Mutex<BTreeMap<String, String>>,
}

/// How a module stands, for `fabula modules`.
#[derive(Clone, Debug)]
pub struct ModuleState {
    pub id: &'static str,
    pub about: &'static str,
    pub needs: &'static [&'static str],
    pub on: bool,
}

impl Brain {
    /// Opens the database, turns on the modules the config wants and brings the queue in line with them.
    pub fn open(config: Config, modules: &[Box<dyn Module>], clock: Clock) -> Result<Self> {
        let states = module_states(&config, modules)?;
        let store = Arc::new(Store::open(&config.database(), clock)?);
        let mut registry = Registry { views: kernel_views(), ..Registry::default() };
        let on = |id: &str| states.iter().any(|state| state.id == id && state.on);
        // Providers come first: other modules are set up with the models they make.
        let (providers, rest): (Vec<_>, Vec<_>) =
            modules.iter().filter(|m| on(m.manifest().id)).partition(|m| m.manifest().id == "providers");
        let config = Arc::new(config);
        let mut models = Models::default();
        for group in [providers, rest] {
            for module in group {
                let id = module.manifest().id;
                for kind in module.adapters() {
                    registry.adapters.insert(kind.info().kind, kind.into());
                }
                let settings = config.modules.get(id).map(config::ModuleSetting::table).unwrap_or_default();
                module.install(
                    &Setup { config: &config, store: &store, models: &models, settings, id },
                    &mut registry,
                )?;
            }
            models = Models::build(&store, &config, &registry.providers)?;
        }
        for (owner, changes) in &registry.tables {
            store.migrate(owner, changes)?;
        }
        reader::settle(&mut registry.views);
        reader::check(&store, &registry.views)?;
        let workshop = Workshop::new(config.clone(), registry.adapters.clone());
        let parse = Arc::new(Parse::new(config.clone(), workshop.clone(), BTreeMap::new(), BTreeMap::new()));
        let mut brain = Self { config, store, registry, models, workshop, parse, settled: Mutex::default() };
        brain.add_parse()?;
        brain.registry.check()?;
        if brain.config.has_label_rules() && !brain.registry.steps.iter().any(|step| step.decides_audience())
        {
            let what =
                "a rule asks for a label, and nothing puts labels on; add `labels = true` under [modules]";
            return Err(Error::config("visibility.rules", what));
        }
        if brain.config.has_sorting_rules()
            && !brain.registry.steps.iter().any(|step| step.name() == sorted::STEP)
        {
            let what = "a rule asks what a conversation holds, and nothing sorts them; turn on `sorting` under [modules]";
            return Err(Error::config("visibility.rules", what));
        }
        // The steps first: who may read rests on whether each item has its labels.
        brain.engine().sync()?;
        brain.store.write(|tx| audience::sync(tx, &brain.config, &brain.store.clock))?;
        brain.store.write(|tx| names::settle_all(tx, &brain.config, &brain.store.clock))?;
        brain.store.write(|tx| crate::identity::join_all_spelled(tx, &brain.config, &brain.store.clock))?;
        collect::hold_removed(&brain.store, &brain.config)?;
        // A program is asked when it is started to read.
        for name in brain.config.sources.keys().filter(|name| !brain.workshop.is_program(name)) {
            brain.settle_settings(name, &brain.workshop.info(name)?.config_schema)?;
        }
        Ok(brain)
    }

    /// The kernel's own step. A program's version is the one it last told: asking starts it, which looking something up must not.
    fn add_parse(&mut self) -> Result<()> {
        self.workshop.check()?;
        let (mut versions, mut shapes) = (BTreeMap::new(), BTreeMap::new());
        for name in self.config.sources.keys() {
            let version = if self.workshop.is_program(name) {
                let held = self.store.read(|db| store::get(db, &version_key(name)))?;
                held.and_then(|held| held.parse().ok()).unwrap_or_default()
            } else {
                self.workshop.info(name)?.document_version
            };
            versions.insert(name.clone(), version);
            shapes.insert(name.clone(), self.shapes(name)?);
        }
        self.parse = Arc::new(Parse::new(self.config.clone(), self.workshop.clone(), versions, shapes));
        self.registry.steps.push(self.parse.clone());
        Ok(())
    }

    /// What shapes a source's documents. One whose recipe cannot be read now keeps what it had: its items are as they were.
    fn shapes(&self, name: &str) -> Result<String> {
        let key = format!("shapes.{name}");
        let held = self.store.read(|db| store::get(db, &key))?.unwrap_or_default();
        let now = match self.workshop.shapes(name) {
            Ok(now) if now.is_empty() => now,
            Ok(now) => id::hash_parts(&[&now]),
            Err(_) => return Ok(held),
        };
        if now != held {
            self.store.write(|tx| store::set(tx, &key, &now))?;
        }
        Ok(now)
    }

    /// Once for each source in the life of a Fabula: what it was started with stays so, whatever another is started with later.
    fn settle_settings(&self, name: &str, schema: &Value) -> Result<()> {
        let mut settled = self.settled.lock().unwrap_or_else(PoisonError::into_inner);
        if !settled.contains_key(name) {
            let settings = collect::settings_of(self.workshop.source(name)?, schema)?;
            collect::hold_when_read_otherwise(&self.store, &self.config, name, &settings)?;
            settled.insert(name.to_owned(), settings);
        }
        Ok(())
    }

    /// Asks a program what version it is, now that it is started anyway. A new one has its items parsed again.
    fn note_version(&self, name: &str) -> Result<()> {
        if !self.workshop.is_program(name) {
            return Ok(());
        }
        let info = self.workshop.info(name)?;
        self.settle_settings(name, &info.config_schema)?;
        let version = info.document_version;
        if self.parse.note_version(name, version) {
            self.store.write(|tx| store::set(tx, &version_key(name), &version.to_string()))?;
            self.engine().sync()?;
        }
        Ok(())
    }

    /// A source's adapter, with its secrets.
    pub fn adapter(&self, name: &str) -> Result<Box<dyn Adapter>> {
        self.workshop.with_secrets(name)
    }

    /// Whether a source's adapter starts as it does to parse what is stored: with no secret.
    pub fn starts_to_parse(&self, name: &str) -> Result<()> {
        self.workshop.without_secrets(name).map(|_| ())
    }

    pub fn engine(&self) -> Engine<'_> {
        Engine { store: &self.store, config: &self.config, steps: &self.registry.steps }
    }

    /// Tries whether a source can be read.
    pub fn check_source(&self, name: &str) -> Vec<Check> {
        let tried = self.adapter(name).and_then(|mut adapter| Ok(adapter.check()?));
        tried.unwrap_or_else(|error| vec![Check::failed("start the adapter", error.to_string())])
    }

    /// Collects one source now.
    pub fn collect(&self, name: &str, full: bool, allow_gone: bool, stop: &Stop) -> Result<Vec<Run>> {
        let source = self.workshop.source(name)?;
        self.note_version(name)?;
        let mut adapter = self.adapter(name)?;
        let settings = self.settled.lock().unwrap_or_else(PoisonError::into_inner).get(name).cloned();
        let collector = Collector {
            settings: settings.unwrap_or_default(),
            store: &self.store,
            config: &self.config,
            name,
            source,
            stop: stop.clone(),
            full,
            allow_gone,
        };
        collector.run(&mut *adapter)
    }

    /// Runs every step that is due, until nothing is.
    pub fn work(&self, stop: &Stop) -> Result<usize> {
        let done = self.engine().drain(Lane::Machine, stop)?;
        if done > 0 {
            self.store.tidy()?;
        }
        Ok(done + self.engine().drain(Lane::Model, stop)?)
    }

    pub fn reader(&self, who: &Who) -> Result<Reader> {
        Reader::open(&self.store, who, &self.registry.views)
    }

    /// A reader for SQL that they wrote themselves.
    pub fn reader_for_sql(&self, who: &Who) -> Result<Reader> {
        self.reader(who)?.fenced(&self.store, &self.registry.views)
    }

    pub fn tool(&self, name: &str) -> Option<&Tool> {
        self.registry.tools.iter().find(|tool| tool.name == name)
    }

    /// Calls a tool as someone. Every way in ends here.
    pub fn call(&self, who: &Who, name: &str, arguments: Value) -> Result<Answer> {
        let tool = self.tool(name).ok_or_else(|| {
            let known: Vec<&str> = self.registry.tools.iter().map(|tool| tool.name).collect();
            Error::refused(format!("no tool `{name}`; there are {}", known.join(", ")))
        })?;
        let reader = self.reader(who)?;
        tool.call(&Asking { brain: self, who, reader: &reader }, arguments)
    }

    /// Runs a job and records how it went.
    pub fn run_job(&self, job: &dyn Job, stop: &Stop) -> Result<String> {
        self.store.write(|tx| {
            tx.execute(
                "insert into job_state (name, started_at) values (?1, ?2)
                 on conflict (name) do update set started_at = excluded.started_at",
                [job.name(), &self.store.clock.stamp()],
            )?;
            Ok(())
        })?;
        let done = job.run(self, stop);
        self.log_job(job.name(), &done)?;
        done
    }

    fn log_job(&self, name: &str, done: &Result<String>) -> Result<()> {
        let (said, error) = (done.as_ref().ok(), done.as_ref().err().map(ToString::to_string));
        self.store.write(|tx| {
            let now = self.store.clock.stamp();
            tx.execute(
                "insert into job_state (name, started_at, finished_at, ok_at, said, error)
                 values (?1, ?2, ?2, case when ?4 is null then ?2 end, ?3, ?4)
                 on conflict (name) do update set finished_at = ?2, ok_at = coalesce(excluded.ok_at, ok_at), said = ?3,
                     error = ?4",
                params![name, now, said, error],
            )?;
            Ok(())
        })
    }

    /// Keeps a service going until told to stop, and records how it stands like a job, so that `fabula status` tells.
    fn keep_up(&self, service: &dyn Service, stop: &Stop) {
        let (least, most) = SERVICE_WAIT;
        let mut wait = least;
        while !stop.is_set() {
            let begun = Instant::now();
            self.note_end(service.name(), service.run(self, stop));
            // One that ran for a while was well: what ended it is new.
            wait = if begun.elapsed() > most { least } else { (wait * 2).min(most) };
            let until = Instant::now() + wait;
            while !stop.is_set() && Instant::now() < until {
                thread::sleep(Duration::from_millis(200));
            }
        }
    }

    fn note_end(&self, service: &str, done: Result<()>) {
        if let Err(error) = &done {
            tracing::error!(service, %error, "a service ended; it is started again");
        }
        if let Err(error) = self.log_job(service, &done.map(|()| "ended".to_owned())) {
            tracing::error!(service, %error, "how a service stands could not be recorded");
        }
    }

    /// Records that a service is at work: it is connected and listens.
    pub fn service_is_up(&self, name: &str) -> Result<()> {
        self.log_job(name, &Ok("listening".to_owned()))
    }

    /// Jobs whose time has come.
    pub fn due_jobs(&self) -> Result<Vec<Arc<dyn Job>>> {
        let mut due = Vec::new();
        for job in &self.registry.jobs {
            let last = self.last("select started_at from job_state where name = ?1", job.name())?;
            if self.is_due(last.as_deref(), job.every()) {
                due.push(job.clone());
            }
        }
        Ok(due)
    }

    /// Sources whose time has come. One that failed for a passing reason is tried again sooner.
    pub fn due_sources(&self) -> Result<Vec<String>> {
        let mut due = Vec::new();
        for (name, source) in self.config.sources.iter().filter(|(_, source)| source.enabled) {
            let last = self.last("select max(started_at) from collect_run where source = ?1", name)?;
            let changed = self.store.read(|db| collect::has_new_settings(db, name, source))?;
            if changed || self.is_due(last.as_deref(), self.rests(name, source.every)?) {
                due.push(name.clone());
            }
        }
        Ok(due)
    }

    /// How long a source rests after it was read. What was cut off when Fabula stopped goes on at once. When one of its streams failed
    /// for a passing reason, it is tried again after ten minutes, and later each time.
    fn rests(&self, name: &str, every: Duration) -> Result<Duration> {
        let sql = "with newest (id) as (select id from collect_run where source = ?1 order by id desc limit 1),
                 latest (id) as (select id from newest union
                     select (select max(id) from collect_run where source = ?1 and stream = s.name)
                     from stream s where s.source = ?1 and s.listed = 1)
             select r.error_class, (select count(*) from collect_run f where f.source = ?1 and f.stream = r.stream and f.state = 'failed' and f.id > coalesce(
                        (select max(id) from collect_run where source = ?1 and stream = r.stream and state = 'ok'), 0))
             from collect_run r where r.id in latest and r.state <> 'ok'
             union all
             -- It ended with no word in the middle of its streams.
             select 'transient', 1 from newest join collect_run r on r.id = newest.id
             where r.state = 'ok' and exists (select 1 from latest where id is null)";
        let failed: Vec<(Option<String>, u32)> = self.store.read(|db| {
            let mut statement = db.prepare_cached(sql)?;
            let rows = statement.query_map([name], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })?;
        let class = |class: ErrorClass| Some(format!("{class:?}").to_lowercase());
        let sooner = failed.iter().filter_map(|(why, times)| match why {
            why if *why == class(ErrorClass::Stopped) => Some(Duration::ZERO),
            why if *why == class(ErrorClass::Transient) || *why == class(ErrorClass::RateLimited) => {
                Some(Duration::from_secs(600) * 2_u32.pow(times.saturating_sub(1).min(10)))
            }
            _ => None,
        });
        Ok(sooner.min().map_or(every, |sooner| sooner.min(every)))
    }

    fn last(&self, sql: &str, name: &str) -> Result<Option<String>> {
        self.store.read(|db| {
            Ok(db.query_row(sql, [name], |row| row.get::<_, Option<String>>(0)).optional()?.flatten())
        })
    }

    fn is_due(&self, last: Option<&str>, every: Duration) -> bool {
        let every = SignedDuration::try_from(every).unwrap_or(SignedDuration::MAX);
        let since = self.store.clock.now().saturating_sub(every).map(clock::stamp).unwrap_or_default();
        last.is_none_or(|last| *last <= *since)
    }

    /// Collects, works and runs jobs until told to stop. Each kind of work has its own thread, so that a slow source or a slow
    /// model holds up nothing else.
    pub fn run(&self, stop: &Stop) {
        if let Err(error) = self.engine().end_rests() {
            tracing::error!(%error, "what rests could not be taken up again");
        }
        thread::scope(|scope| {
            scope.spawn(|| self.collect_as_due(stop));
            scope.spawn(|| self.repeat(stop, "steps", || self.work_on_the_machine(stop)));
            scope.spawn(|| self.repeat(stop, "reading", || self.engine().drain(Lane::Model, stop)));
            scope.spawn(|| self.repeat(stop, "jobs", || self.run_due_jobs(stop)));
            for service in &self.registry.services {
                scope.spawn(|| self.keep_up(&**service, stop));
            }
        });
    }

    fn work_on_the_machine(&self, stop: &Stop) -> Result<usize> {
        let done = self.engine().drain(Lane::Machine, stop)?;
        // After much new work only; it reads a sample of each table that grew.
        if done > 1_000 {
            self.store.tidy()?;
        }
        Ok(done)
    }

    fn repeat(&self, stop: &Stop, what: &str, work: impl Fn() -> Result<usize>) {
        while !stop.is_set() {
            if let Err(error) = work() {
                tracing::error!(what, %error, "work failed; it is tried again");
            }
            for _ in 0..10 {
                if stop.is_set() {
                    return;
                }
                thread::sleep(Duration::from_millis(200));
            }
        }
    }

    /// Each source is read on a thread of its own, and the others do not wait for it: the first read of one can take a day.
    fn collect_as_due(&self, stop: &Stop) {
        let being_read = Mutex::new(BTreeSet::new());
        thread::scope(|scope| {
            self.repeat(stop, "collecting", || {
                let due = self.due_sources()?;
                for name in &due {
                    let Some(turn) = Turn::take(&being_read, name) else { continue };
                    scope.spawn(move || match self.collect(&turn.name, false, false, stop) {
                        Ok(runs) => log_runs(&turn.name, &runs),
                        Err(error) => self.log_unstarted(&turn.name, &error),
                    });
                }
                Ok(due.len())
            });
        });
    }

    /// A source that could not even be started is recorded like a run, so that it is seen and waits its turn.
    pub fn log_unstarted(&self, name: &str, error: &Error) {
        tracing::error!(source = name, %error, "the source could not be read");
        let class = match error {
            Error::Adapter(AdapterError { class, .. }) => *class,
            _ => ErrorClass::Config,
        };
        let now = self.store.clock.stamp();
        let logged = self.store.write(|tx| {
            tx.execute(
                "insert into collect_run (source, stream, mode, started_at, finished_at, state, new, changed, same, gone,
                     failed, error_class, error) values (?1, '', 'full', ?2, ?2, 'failed', 0, 0, 0, 0, 0, ?3, ?4)",
                params![name, now, format!("{class:?}").to_lowercase(), error.to_string()],
            )?;
            Ok(())
        });
        if let Err(error) = logged {
            tracing::error!(source = name, %error, "the failure could not be recorded");
        }
    }

    fn run_due_jobs(&self, stop: &Stop) -> Result<usize> {
        let due = self.due_jobs()?;
        for job in &due {
            match self.run_job(&**job, stop) {
                Ok(said) => tracing::info!(job = job.name(), said, "job done"),
                Err(error) => tracing::error!(job = job.name(), %error, "job failed"),
            }
        }
        Ok(due.len())
    }

    /// The folder of the config.
    pub fn root(&self) -> PathBuf {
        self.config.root.clone()
    }
}

/// A source's turn to be read. It ends when it goes out of scope, however the reading ended.
struct Turn<'a> {
    name: String,
    taken: &'a Mutex<BTreeSet<String>>,
}

impl<'a> Turn<'a> {
    /// None while it is being read.
    fn take(taken: &'a Mutex<BTreeSet<String>>, name: &str) -> Option<Self> {
        let mut names = taken.lock().unwrap_or_else(PoisonError::into_inner);
        names.insert(name.to_owned()).then(|| Self { name: name.to_owned(), taken })
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.taken.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.name);
    }
}

fn log_runs(name: &str, runs: &[Run]) {
    for run in runs {
        match &run.error {
            Some(error) => {
                tracing::warn!(source = name, stream = run.stream, %error, "a stream was not read to its end")
            }
            None => tracing::info!(
                source = name,
                stream = run.stream,
                new = run.new,
                changed = run.changed,
                gone = run.gone,
                "collected"
            ),
        }
    }
}

fn version_key(source: &str) -> String {
    format!("adapter_version.{source}")
}

/// Which modules are on. A name the config spells wrong, and a module whose needs are off, are mistakes.
pub fn module_states(config: &Config, modules: &[Box<dyn Module>]) -> Result<Vec<ModuleState>> {
    let states: Vec<ModuleState> = modules
        .iter()
        .map(|module| {
            let manifest = module.manifest();
            let on =
                config.modules.get(manifest.id).map_or(manifest.default_on, config::ModuleSetting::is_on);
            ModuleState { id: manifest.id, about: manifest.about, needs: manifest.needs, on }
        })
        .collect();
    let mut seen = BTreeSet::new();
    if let Some(twice) = states.iter().find(|state| !seen.insert(state.id)) {
        return Err(Error::broken(format!("two modules are called `{}`", twice.id)));
    }
    if let Some(name) = config.modules.keys().find(|name| states.iter().all(|state| state.id != **name)) {
        let known: Vec<&str> = states.iter().map(|state| state.id).collect();
        return Err(Error::config(
            format!("modules.{name}"),
            format!("no such module; there are {}", known.join(", ")),
        ));
    }
    let off = |need: &&&str| states.iter().any(|other| other.id == **need && !other.on);
    let lacking = |state: &&ModuleState| state.on && state.needs.iter().any(|need| off(&need));
    let all: Vec<&ModuleState> = states.iter().filter(lacking).collect();
    if let Some(first) = all.first() {
        let need = first.needs.iter().find(off).copied().unwrap_or_default();
        let also: Vec<&str> =
            all[1..].iter().filter(|state| state.needs.contains(&need)).map(|state| state.id).collect();
        let also = if also.is_empty() { String::new() } else { format!("; so do {}", also.join(", ")) };
        return Err(Error::config(
            format!("modules.{}", first.id),
            format!("needs `{need} = true` under [modules]{also}"),
        ));
    }
    Ok(states)
}
