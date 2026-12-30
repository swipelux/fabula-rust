//! Runs an adapter and keeps what it gives. All that is easy to get wrong about a source is here, once.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use fabula_protocol::{
    Adapter, AdapterError, Body, Document, ErrorClass, GoneBy, ItemFailure, Mode, Out, RawItem, ReadRequest,
    Readers, Stream,
};
use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::Value;

use crate::workshop::PROCESS;
use crate::{Clock, Config, Error, Result, Store, audience, clock, config, id, parse, steps, store};

/// Items are written in groups of this many, or at each checkpoint.
const GROUP: usize = 200;
/// An item that fails this many runs in a row no longer holds the cursor back. It stays listed as failed.
const PATIENCE: i64 = 5;

/// The source of what people and agents tell Fabula itself. No source of the config may be called so.
pub const OWN: &str = "fabula";

/// Set when Fabula is told to end. Long work looks at it between pieces.
#[derive(Clone, Debug, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// What one stream's run did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Run {
    pub stream: String,
    pub full: bool,
    pub new: usize,
    pub changed: usize,
    pub same: usize,
    pub gone: usize,
    pub failed: usize,
    /// Items a full listing left out, too many to believe. Nothing was marked: a person looks, and allows it or not.
    pub doubted: usize,
    pub error: Option<AdapterError>,
    /// The adapter told who may read the stream, so the source did not refuse us outright.
    heard: bool,
    /// What people call the stream.
    pub title: Option<String>,
}

/// What to collect, and how.
pub struct Collector<'a> {
    pub store: &'a Store,
    pub config: &'a Config,
    /// The source's name in the config.
    pub name: &'a str,
    pub source: &'a config::Source,
    pub stop: Stop,
    /// List everything again, whatever the cursor says.
    pub full: bool,
    /// Believe a listing that leaves out many items, and a source that no longer names some of its streams.
    pub allow_gone: bool,
    /// What this Fabula was started with: see [`settings_of`].
    pub settings: String,
}

/// Why an item is gone that its source may still have: the config does not ask for it any more. It shows to nobody, whatever the source's
/// `gone` says.
pub(crate) const LEFT_OUT: &str = "not asked for any more";

impl Collector<'_> {
    /// Reads every stream. One that fails does not keep the others from being read.
    pub fn run(&self, adapter: &mut dyn Adapter) -> Result<Vec<Run>> {
        let started = self.store.clock.now();
        if self.store.read(|db| self.is_outdated(db))? {
            let run = Run { error: Some(AdapterError::config(OUTDATED)), ..Run::default() };
            self.log(&run, started)?;
            return Ok(vec![run]);
        }
        self.store.write(|tx| store::set(tx, &format!("settings.{}", self.name), &self.made_with()))?;
        let streams = match adapter.streams() {
            Ok(streams) => streams,
            Err(error) => {
                let run = Run { stream: String::new(), error: Some(error), ..Run::default() };
                self.log(&run, started)?;
                return Ok(vec![run]);
            }
        };
        self.read_anew(&streams)?;
        self.hold_unlisted(&streams)?;
        self.note_streams(&streams)?;
        let open: Vec<&Stream> = streams.iter().filter(|stream| !stream.closed).collect();
        if open.is_empty() {
            // So that it is known to answer, and when it was asked.
            self.log(&Run::default(), started)?;
        }
        let mut runs = Vec::new();
        let mut refusals = 0;
        for stream in &open {
            if self.stop.is_set() {
                break;
            }
            let run = self.stream(adapter, stream)?;
            let refused =
                run.error.as_ref().is_some_and(|error| error.class == ErrorClass::Auth) && !run.heard;
            runs.push(run);
            // One stream that is closed to us says nothing of the others, and what they say of their readers must be heard. Three
            // in a row are a key that no longer works.
            refusals = if refused { refusals + 1 } else { 0 };
            if refusals == 3 {
                break;
            }
        }
        // One that names no stream was not read: its key may see nothing yet.
        if !streams.is_empty() && runs.len() == open.len() && runs.iter().all(|run| run.error.is_none()) {
            let names: BTreeSet<&str> = streams.iter().map(|stream| stream.name.as_str()).collect();
            let whole = serde_json::to_string(&(made_with(self.source), names))?;
            self.store.write(|tx| store::set(tx, &format!("read_whole.{}", self.name), &whole))?;
        }
        Ok(runs)
    }

    /// A stream that was never read to its end makes its source one that was not. Records there may give labels.
    fn read_anew(&self, streams: &[Stream]) -> Result<()> {
        let key = format!("read_whole.{}", self.name);
        self.store.write(|tx| {
            let Some(whole) = store::get(tx, &key)? else { return Ok(()) };
            let (_, names): (String, BTreeSet<String>) = serde_json::from_str(&whole)?;
            if streams.iter().all(|stream| names.contains(&stream.name)) {
                return Ok(());
            }
            tx.execute("delete from meta where key = ?1", [&key])?;
            tx.execute(
                "update meta set value = 'again' where key = 'labels_ready' and value = 'yes' and exists (
                     select 1 from step where decides_audience = 1 and ?1 in (select value from json_each(labels_from)))",
                [self.name],
            )?;
            Ok(())
        })
    }

    /// Whether another Fabula was started since with other settings for this source: what we would take in is by the old ones.
    fn is_outdated(&self, db: &Connection) -> Result<bool> {
        Ok(store::get(db, &format!("readers_by.{}", self.name))?.is_some_and(|held| held != self.settings))
    }

    /// Asked in each transaction, as another may be started while we read.
    fn still_ours(&self, tx: &Transaction<'_>) -> Result<()> {
        if self.is_outdated(tx)? { Err(Error::refused(OUTDATED)) } else { Ok(()) }
    }

    /// A stream the source no longer names may have been closed to those who read it, renamed or removed: nobody says any more
    /// who may read what we hold of it. When it is named again it is read from its start. If it is the config that no longer asks for it,
    /// or the operator says that it is gone, there is nothing to wait for.
    fn hold_unlisted(&self, streams: &[Stream]) -> Result<()> {
        let names: Vec<&str> = streams.iter().map(|stream| stream.name.as_str()).collect();
        let names = serde_json::to_string(&names)?;
        let whole = self.store.read(|db| store::get(db, &format!("read_whole.{}", self.name)))?;
        let whole =
            whole.map(|whole| serde_json::from_str::<(String, BTreeSet<String>)>(&whole)).transpose()?;
        let left_out = whole.is_some_and(|(with, _)| with != self.made_with());
        let held = "select distinct stream from item where source = ?1 and gone_at is null
                    and stream not in (select value from json_each(?2)) and (?4 or readers <> ?3)";
        let unknown = serde_json::to_string(&Readers::Unknown)?;
        let drop_it = left_out || self.allow_gone;
        let gone: Vec<String> = self.store.read(|db| {
            let mut statement = db.prepare(held)?;
            let rows =
                statement.query_map(params![self.name, &names, &unknown, drop_it], |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })?;
        for stream in gone {
            tracing::warn!(
                source = self.name,
                stream,
                "the source no longer names this; what is held of it is not shown"
            );
            self.store.write(|tx| {
                tx.execute("delete from cursor where source = ?1 and stream = ?2", [self.name, &stream])?;
                if !drop_it {
                    return withhold(tx, &self.place(), &stream);
                }
                let by = if left_out { LEFT_OUT } else { "not named" };
                let mut statement = tx.prepare(
                    "select external_id from item where source = ?1 and stream = ?2 and gone_at is null",
                )?;
                let items = statement.query_map([self.name, &stream], |row| row.get(0))?;
                for external in items.collect::<rusqlite::Result<Vec<String>>>()? {
                    mark_gone(tx, &self.place(), &stream, &external, by)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Keeps which streams there are and what people call each. When that changed, a rule may fit otherwise.
    fn note_streams(&self, streams: &[Stream]) -> Result<()> {
        self.store.write(|tx| {
            tx.execute("update stream set listed = 0 where source = ?1", [self.name])?;
            for stream in streams {
                let before = "select title from stream where source = ?1 and name = ?2";
                let before: Option<Option<String>> = tx
                    .prepare_cached(before)?
                    .query_row([self.name, &stream.name], |row| row.get(0))
                    .optional()?;
                tx.prepare_cached(
                    "insert into stream (source, name, title, listed) values (?1, ?2, ?3, ?4)
                     on conflict (source, name) do update set title = excluded.title, listed = excluded.listed",
                )?
                .execute(params![self.name, stream.name, stream.title, !stream.closed])?;
                let changed = before.flatten() != stream.title;
                if changed && self.config.visibility.rules.iter().any(|rule| rule.when.stream.is_some()) {
                    let mut statement =
                        tx.prepare_cached("select id from item where source = ?1 and stream = ?2")?;
                    let items = statement.query_map([self.name, &stream.name], |row| row.get(0))?;
                    let items = items.collect::<rusqlite::Result<Vec<String>>>()?;
                    audience::decide_all(tx, self.config, &self.store.clock, &items)?;
                }
                if stream.closed {
                    self.show_as_before(tx, &stream.name)?;
                }
            }
            Ok(())
        })
    }

    /// A closed stream is not read, so what was held of it while the source did not name it comes back as it was.
    fn show_as_before(&self, tx: &Transaction<'_>, stream: &str) -> Result<()> {
        let unknown = serde_json::to_string(&Readers::Unknown)?;
        let held = "select id from item where source = ?1 and stream = ?2 and (gone_by = ?3 or (readers = ?4 and readers_before is not null))";
        let mut statement = tx.prepare_cached(held)?;
        let items = statement.query_map([self.name, stream, LEFT_OUT, &unknown], |row| row.get(0))?;
        for item in items.collect::<rusqlite::Result<Vec<String>>>()? {
            tx.prepare_cached(
                "update item set gone_at = null, gone_by = null, readers_before = null,
                     readers = case when readers = ?2 then coalesce(readers_before, readers) else readers end where id = ?1",
            )?
            .execute([&item, &unknown])?;
            audience::decide_with_labelled(tx, self.config, &self.store.clock, &item)?;
        }
        Ok(())
    }

    fn stream(&self, adapter: &mut dyn Adapter, stream: &Stream) -> Result<Run> {
        let started = self.store.clock.now();
        let ask = self.ask(stream)?;
        let full = ask.mode == Mode::Full;
        let mut intake = Intake {
            collector: self,
            run: Run { stream: stream.name.clone(), title: stream.title.clone(), full, ..Run::default() },
            held: if full { self.held(&stream.name, false)? } else { BTreeSet::new() },
            withheld: if full { self.held(&stream.name, true)? } else { BTreeSet::new() },
            seen: BTreeSet::new(),
            back: Vec::new(),
            group: Vec::new(),
            frozen: false,
            broken: None,
        };
        let covered = adapter.read(&ask, &mut intake);
        let saved = intake.save(None);
        if let Some(error) = intake.broken.take() {
            return Err(error);
        }
        saved?;
        match covered {
            Ok(coverage) => intake.finish(full && coverage.everything)?,
            Err(error) => intake.run.error = Some(error),
        }
        self.log(&intake.run, started)?;
        Ok(intake.run)
    }

    /// What to ask for: what changed since the cursor, or everything. Everything the first time, when it is due again, and
    /// when the source's config is no longer the one the cursor was made with.
    fn ask(&self, stream: &Stream) -> Result<ReadRequest> {
        let everything =
            ReadRequest { stream: stream.name.clone(), mode: Mode::Full, cursor: None, known: None };
        if self.full || !stream.changes {
            return Ok(everything);
        }
        let held: Option<(String, String, Option<String>)> = self.store.read(|db| {
            Ok(db
                .query_row(
                    "select value, made_with, full_at from cursor where source = ?1 and stream = ?2",
                    [self.name, &stream.name],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?)
        })?;
        let Some((value, made_with, full_at)) = held else { return Ok(everything) };
        if made_with != self.made_with() {
            return Ok(everything);
        }
        let value = serde_json::from_str(&value)?;
        let age = SignedDuration::try_from(self.source.full_every).unwrap_or(SignedDuration::MAX);
        let due = self.store.clock.now().saturating_sub(age).map(clock::stamp).unwrap_or_default();
        // With no full listing finished yet, the cursor is where the first one was cut off: go on from there.
        if full_at.is_none_or(|at| at > due) {
            return Ok(ReadRequest { mode: Mode::Changes, cursor: Some(value), ..everything });
        }
        // An item that failed before may lie behind the cursor, so then nothing is taken as known.
        let known = (!self.has_failures(&stream.name)?).then_some(value);
        Ok(ReadRequest { known, ..everything })
    }

    fn has_failures(&self, stream: &str) -> Result<bool> {
        let sql = "select exists (select 1 from item_failure where source = ?1 and stream = ?2)";
        self.store.read(|db| Ok(db.query_row(sql, [self.name, stream], |row| row.get(0))?))
    }

    fn place(&self) -> Place<'_> {
        Place { config: self.config, clock: &self.store.clock, source: self.name }
    }

    fn made_with(&self) -> String {
        made_with(self.source)
    }

    /// What we hold of a stream before it is listed, so that what is added meanwhile is never taken as gone.
    fn held(&self, stream: &str, withheld: bool) -> Result<BTreeSet<String>> {
        let unknown = serde_json::to_string(&Readers::Unknown)?;
        self.store.read(|db| {
            let mut statement = db.prepare(
                "select external_id from item where source = ?1 and stream = ?2 and gone_at is null
                     and (not ?3 or readers = ?4)",
            )?;
            let ids = statement.query_map(params![self.name, stream, withheld, unknown], |row| row.get(0))?;
            Ok(ids.collect::<rusqlite::Result<_>>()?)
        })
    }

    fn log(&self, run: &Run, started: Timestamp) -> Result<()> {
        let error = run.error.as_ref();
        let state = match error {
            None => "ok",
            Some(error) if error.is_stopped() => "stopped",
            Some(_) => "failed",
        };
        self.store.write(|tx| {
            tx.execute(
                "insert into collect_run (source, stream, mode, started_at, finished_at, state, new, changed, same, gone,
                     failed, doubted, error_class, error)
                 values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    self.name,
                    run.stream,
                    if run.full { "full" } else { "changes" },
                    clock::stamp(started),
                    self.store.clock.stamp(),
                    state,
                    run.new,
                    run.changed,
                    run.same,
                    run.gone,
                    run.failed,
                    run.doubted,
                    error.map(|error| format!("{:?}", error.class).to_lowercase()),
                    error.map(|error| &error.message),
                ],
            )?;
            Ok(())
        })
    }
}

/// The settings of a source by which it says who may read what it gives, as its adapter marks them in its schema.
fn deciding_readers(source: &config::Source, schema: &Value) -> String {
    let settings =
        source.config.get("config").filter(|_| source.adapter == PROCESS).unwrap_or(&source.config);
    let properties = schema["properties"].as_object().into_iter().flatten();
    let marked = properties.filter(|(_, about)| about["decides_readers"] == true);
    let values = marked.map(|(name, about)| {
        let value = settings.get(name).unwrap_or(&about["default"]);
        format!("{name}={value}")
    });
    values.chain([source.adapter.clone()]).collect::<Vec<_>>().join(" ")
}

/// What of a source's settings bears on who reads what it gave: those that say it, those by which it was asked, and its audience.
#[derive(serde::Serialize, serde::Deserialize)]
struct Asked {
    readers: String,
    made_with: String,
    audience: Option<String>,
}

pub(crate) fn settings_of(source: &config::Source, schema: &Value) -> Result<String> {
    let readers = deciding_readers(source, schema);
    Ok(serde_json::to_string(&Asked {
        readers,
        made_with: made_with(source),
        audience: source.audience.clone(),
    })?)
}

const OUTDATED: &str = "another Fabula was started with other settings for this source; start this one again";

/// Holds all of a source when it now says otherwise who may read it, or when it is asked for something else and shown to others at once.
/// Each item shows again when it was given again. Some will not be: they were deleted there, or are not asked for any more.
pub(crate) fn hold_when_read_otherwise(
    store: &Store,
    config: &Config,
    name: &str,
    settings: &str,
) -> Result<()> {
    let key = format!("readers_by.{name}");
    let before = store.read(|db| store::get(db, &key))?;
    if before.as_deref() == Some(settings) {
        return Ok(());
    }
    let now: Asked = serde_json::from_str(settings)?;
    let before = before.map(|before| serde_json::from_str::<Asked>(&before)).transpose()?;
    let hold = before.is_some_and(|before| {
        before.readers != now.readers
            || (before.made_with != now.made_with && before.audience != now.audience)
    });
    store.write(|tx| {
        if hold {
            withhold_all(tx, config, &store.clock, name)?;
        }
        store::set(tx, &key, settings)
    })
}

/// A source that was taken out of the config: if one of its name comes back, it may be another. What the old one gave waits until it is
/// given again.
pub(crate) fn hold_removed(store: &Store, config: &Config) -> Result<()> {
    let known =
        serde_json::to_string(&config.sources.keys().map(String::as_str).chain([OWN]).collect::<Vec<_>>())?;
    let removed: Vec<String> = store.read(|db| {
        let mut statement = db.prepare(
            "select distinct source from item where source not in (select value from json_each(?1))
                 and exists (select 1 from meta where key = 'readers_by.' || source)",
        )?;
        let rows = statement.query_map([&known], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })?;
    for name in removed {
        store.write(|tx| {
            withhold_all(tx, config, &store.clock, &name)?;
            tx.execute("update stream set whole_with = '' where source = ?1", [&name])?;
            tx.execute("delete from meta where key in ('readers_by.' || ?1, 'read_whole.' || ?1)", [&name])?;
            Ok(())
        })?;
    }
    Ok(())
}

/// Shows nothing of a source until it is given again.
fn withhold_all(tx: &Transaction<'_>, config: &Config, clock: &Clock, name: &str) -> Result<()> {
    let place = Place { config, clock, source: name };
    let mut statement = tx.prepare("select distinct stream from item where source = ?1")?;
    let streams = statement.query_map([name], |row| row.get(0))?;
    for stream in streams.collect::<rusqlite::Result<Vec<String>>>()? {
        set_readers(tx, &place, &stream, &Readers::Unknown)?;
    }
    tx.execute("delete from cursor where source = ?1", [name])?;
    Ok(())
}

/// Shows nothing of a stream until its source names it again.
fn withhold(tx: &Transaction<'_>, place: &Place<'_>, stream: &str) -> Result<()> {
    let unknown = serde_json::to_string(&Readers::Unknown)?;
    tx.execute(
        "update item set readers_before = readers where source = ?1 and stream = ?2 and readers <> ?3",
        [place.source, stream, &unknown],
    )?;
    set_readers(tx, place, stream, &Readers::Unknown)
}

/// Whether a source has other settings than when it was last asked.
pub(crate) fn has_new_settings(db: &Connection, name: &str, source: &config::Source) -> Result<bool> {
    let held = store::get(db, &format!("settings.{name}"))?;
    Ok(held.is_some_and(|held| held != made_with(source)))
}

/// What of a source's settings shapes all that it gives.
fn made_with(source: &config::Source) -> String {
    id::hash_parts(&[&source.adapter, &source.config.to_string()])
}

/// Whether every stream of a source was read to its end once, with the settings it has now.
pub(crate) fn was_read_whole(db: &Connection, config: &Config, source: &str) -> Result<bool> {
    let Some(settings) = config.sources.get(source) else { return Ok(false) };
    let Some(whole) = store::get(db, &format!("read_whole.{source}"))? else { return Ok(false) };
    let (with, _): (String, BTreeSet<String>) = serde_json::from_str(&whole)?;
    Ok(with == made_with(settings))
}

struct Intake<'a> {
    collector: &'a Collector<'a>,
    run: Run,
    held: BTreeSet<String>,
    /// Those of them of which nobody says who may read them.
    withheld: BTreeSet<String>,
    seen: BTreeSet<String>,
    /// Said to be there and unchanged, while we hold them as gone or not at all.
    back: Vec<String>,
    group: Vec<RawItem>,
    /// An item failed, so the cursor stays where it is: the next run meets the item again.
    frozen: bool,
    /// Our own error, which must not be taken for the adapter's.
    broken: Option<Error>,
}

impl Intake<'_> {
    /// Writes the waiting items, and the cursor with them.
    fn save(&mut self, cursor: Option<&Value>) -> Result<()> {
        let group = std::mem::take(&mut self.group);
        let cursor = cursor.filter(|_| !self.frozen);
        if group.is_empty() && cursor.is_none() {
            return Ok(());
        }
        let this = self.collector;
        let (mut new, mut changed, mut same) = (0, 0, 0);
        this.store.write(|tx| {
            this.still_ours(tx)?;
            for item in &group {
                match keep(tx, &this.place(), &self.run.stream, item)? {
                    Kept::New => new += 1,
                    Kept::Changed => changed += 1,
                    Kept::Same => same += 1,
                }
            }
            if let Some(cursor) = cursor {
                tx.execute(
                    "insert into cursor (source, stream, value, made_with) values (?1, ?2, ?3, ?4)
                     on conflict (source, stream) do update set value = excluded.value, made_with = excluded.made_with,
                         full_at = case when cursor.made_with = excluded.made_with then cursor.full_at end",
                    params![this.name, self.run.stream, cursor.to_string(), this.made_with()],
                )?;
            }
            Ok(())
        })?;
        self.run.new += new;
        self.run.changed += changed;
        self.run.same += same;
        Ok(())
    }

    /// Our own errors stop the adapter and are given back as they are; it never sees them.
    fn guard(&mut self, done: Result<()>) -> Result<(), AdapterError> {
        if let Err(error) = done {
            self.broken = Some(error);
            return Err(AdapterError::stopped());
        }
        if self.collector.stop.is_set() { Err(AdapterError::stopped()) } else { Ok(()) }
    }

    /// The read ended well. When everything was listed, what we held and did not see is gone, unless that is too much to
    /// believe.
    fn finish(&mut self, everything: bool) -> Result<()> {
        if self.frozen {
            return Ok(());
        }
        let this = self.collector;
        let absent: Vec<&String> =
            if everything { self.held.difference(&self.seen).collect() } else { Vec::new() };
        let with = this.made_with();
        let before = "select whole_with from stream where source = ?1 and name = ?2";
        let before: Option<String> = this.store.read(|db| {
            Ok(db.query_row(before, [this.name, &self.run.stream], |row| row.get(0)).optional()?.flatten())
        })?;
        // The config asks for something else than when it was last listed: what is left out now is so on purpose, however much it is.
        let left_out = before.is_some_and(|before| before != with);
        let believable = left_out || this.allow_gone || absent.len() <= 10.max(self.held.len() / 20);
        let mut lacking = 0;
        this.store.write(|tx| {
            this.still_ours(tx)?;
            for external in absent.iter().filter(|_| believable) {
                let by = if left_out { LEFT_OUT } else { "not listed" };
                mark_gone(tx, &this.place(), &self.run.stream, external, by)?;
            }
            if everything {
                tx.execute(
                    "update stream set whole_with = ?3 where source = ?1 and name = ?2",
                    [this.name, &self.run.stream, &with],
                )?;
            }
            for external in &self.back {
                lacking += usize::from(!bring_back(tx, &this.place(), &self.run.stream, external)?);
            }
            tx.execute(
                "update cursor set full_at = case when ?4 then ?3 else coalesce(full_at, ?3) end
                 where source = ?1 and stream = ?2",
                params![this.name, self.run.stream, this.store.clock.stamp(), everything],
            )?;
            if lacking > 0 {
                // The adapter counts on something we do not hold. The next read starts from nothing.
                tx.execute(
                    "update cursor set made_with = '' where source = ?1 and stream = ?2",
                    [this.name, &self.run.stream],
                )?;
            }
            Ok(())
        })?;
        self.run.failed += lacking;
        if believable {
            self.run.gone += absent.len();
        } else {
            self.run.doubted = absent.len();
        }
        Ok(())
    }

    fn note_failure(&mut self, failure: &ItemFailure) -> Result<()> {
        let this = self.collector;
        self.run.failed += 1;
        let Some(external) = &failure.id else {
            self.frozen = true;
            return Ok(());
        };
        self.seen.insert(external.clone());
        let runs: i64 = this.store.write(|tx| {
            Ok(tx.query_row(
                "insert into item_failure (source, stream, external_id, runs, error, at) values (?1, ?2, ?3, 1, ?4, ?5)
                 on conflict do update set runs = runs + 1, error = excluded.error, at = excluded.at returning runs",
                params![this.name, self.run.stream, external, failure.error.message, this.store.clock.stamp()],
                |row| row.get(0),
            )?)
        })?;
        self.frozen |= runs <= PATIENCE;
        Ok(())
    }
}

impl Out for Intake<'_> {
    fn item(&mut self, item: RawItem) -> Result<(), AdapterError> {
        self.seen.insert(item.id.clone());
        self.group.push(item);
        let done = if self.group.len() >= GROUP { self.save(None) } else { Ok(()) };
        self.guard(done)
    }

    fn seen(&mut self, id: &str) -> Result<(), AdapterError> {
        self.seen.insert(id.to_owned());
        self.run.same += 1;
        if self.run.full && (!self.held.contains(id) || self.withheld.contains(id)) {
            self.back.push(id.to_owned());
        }
        self.guard(Ok(()))
    }

    fn gone(&mut self, id: &str, by: GoneBy) -> Result<(), AdapterError> {
        let by = match by {
            GoneBy::Event => "event",
            GoneBy::Lookup => "lookup",
            GoneBy::Mark => "mark",
        };
        let saved = self.save(None);
        let marked = saved.and_then(|()| {
            self.collector.store.write(|tx| mark_gone(tx, &self.collector.place(), &self.run.stream, id, by))
        });
        self.held.remove(id);
        self.run.gone += usize::from(matches!(marked, Ok(true)));
        self.guard(marked.map(|_| ()))
    }

    fn readers(&mut self, readers: &Readers) -> Result<(), AdapterError> {
        self.run.heard = true;
        let saved = self.save(None);
        let done = saved.and_then(|()| {
            let this = self.collector;
            this.store.write(|tx| {
                this.still_ours(tx)?;
                set_readers(tx, &this.place(), &self.run.stream, readers)
            })
        });
        self.guard(done)
    }

    fn failed(&mut self, failure: ItemFailure) -> Result<(), AdapterError> {
        let done = self.note_failure(&failure);
        self.guard(done)
    }

    fn checkpoint(&mut self, cursor: Value) -> Result<(), AdapterError> {
        let done = self.save(Some(&cursor));
        self.guard(done)
    }
}

/// Gives everything held of a stream the same readers, and decides again for what had others.
fn set_readers(tx: &Transaction<'_>, this: &Place<'_>, stream: &str, readers: &Readers) -> Result<()> {
    let readers = serde_json::to_string(readers)?;
    let mut statement =
        tx.prepare("select id from item where source = ?1 and stream = ?2 and readers <> ?3")?;
    let items = statement.query_map([this.source, stream, &readers], |row| row.get(0))?;
    for item in items.collect::<rusqlite::Result<Vec<String>>>()? {
        tx.prepare_cached("update item set readers = ?2 where id = ?1")?.execute([&item, &readers])?;
        audience::decide_with_labelled(tx, this.config, this.clock, &item)?;
    }
    Ok(())
}

enum Kept {
    New,
    Changed,
    Same,
}

/// The id of an item, from where it comes.
pub fn item_id(source: &str, stream: &str, external: &str) -> String {
    id::make("item", &[source, stream, external])
}

/// Keeps something told to Fabula as an item of its own, parsed at once, and gives its id. `audience` is who may read it.
pub fn tell(
    tx: &Transaction<'_>,
    config: &Config,
    clock: &Clock,
    audience: &str,
    document: &Document,
) -> Result<String> {
    let body = Body::Json(serde_json::to_value(document)?);
    let external = id::hash_parts(&[
        &body.bytes().iter().map(|byte| char::from(*byte)).collect::<String>(),
        &clock.stamp(),
    ]);
    let item = RawItem { id: external, body, changed_at: None, readers: Readers::AsConfigured };
    let place = Place { config, clock, source: OWN };
    keep(tx, &place, audience, &item)?;
    let id = item_id(OWN, audience, &item.id);
    parse::save(tx, config, clock, (&id, 1), document)?;
    Ok(id)
}

/// Hides what someone told, because they took it back. It stays stored.
pub fn untell(tx: &Transaction<'_>, config: &Config, clock: &Clock, item: &str) -> Result<()> {
    let gone = "update item set gone_at = ?2, gone_by = 'taken back' where id = ?1 and source = ?3 and gone_at is null";
    if tx.execute(gone, [item, &clock.stamp(), OWN])? > 0 {
        audience::decide(tx, config, clock, item)?;
    }
    Ok(())
}

/// Where an item is kept.
struct Place<'a> {
    config: &'a Config,
    clock: &'a Clock,
    source: &'a str,
}

fn keep(tx: &Transaction<'_>, this: &Place<'_>, stream: &str, item: &RawItem) -> Result<Kept> {
    let id = item_id(this.source, stream, &item.id);
    let bytes = item.body.bytes();
    let hash = id::hash_bytes(&bytes);
    let now = this.clock.stamp();
    tx.prepare_cached("delete from item_failure where source = ?1 and stream = ?2 and external_id = ?3")?
        .execute([this.source, stream, &item.id])?;
    let held: Option<(i64, String, String, bool)> = tx
        .prepare_cached(
            "select i.rev, r.raw_hash, i.readers, i.gone_at is not null from item i
             join revision r on r.item_id = i.id and r.rev = i.rev where i.id = ?1",
        )?
        .query_row([&id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
        .optional()?;
    let held = match held {
        Some((rev, before, readers, gone))
            if before != hash && differs_in_order_only(tx, &before, &item.body)? =>
        {
            Some((rev, hash.clone(), readers, gone))
        }
        held => held,
    };
    // Two things that bear one id are two: who had the one says nothing of who may read the other.
    let same = held.as_ref().filter(|held| held.1 == hash);
    let readers = with_other_copies(&item.readers, same.map(|held| held.2.as_str()))?;
    let (rev, kept) = match held {
        Some((_, held_hash, held_readers, gone)) if held_hash == hash && !gone => {
            if held_readers != readers {
                tx.execute("update item set readers = ?2 where id = ?1", [&id, &readers])?;
                audience::decide_with_labelled(tx, this.config, this.clock, &id)?;
            }
            return Ok(Kept::Same);
        }
        Some((rev, ..)) => (rev + 1, Kept::Changed),
        None => (1, Kept::New),
    };
    tx.prepare_cached("insert into raw (hash, size, zstd) values (?1, ?2, ?3) on conflict do nothing")?
        .execute(params![hash, bytes.len(), zstd::encode_all(&bytes[..], 3)?])?;
    tx.prepare_cached(
        "insert into item (id, source, stream, external_id, rev, readers, first_seen_at, changed_at)
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
         on conflict (id) do update set rev = excluded.rev, readers = excluded.readers, changed_at = excluded.changed_at,
             gone_at = null, gone_by = null, shown = 0, why = 'not parsed yet',
             stays_for = case when item.shown = 1 then item.audience_id else item.stays_for end",
    )?
    .execute(params![id, this.source, stream, item.id, rev, readers, now])?;
    tx.prepare_cached(
        "insert into revision (item_id, rev, raw_hash, source_changed_at, collected_at) values (?1, ?2, ?3, ?4, ?5)",
    )?
    .execute(params![id, rev, hash, item.changed_at.map(clock::stamp), now])?;
    steps::wake(tx, this.clock, steps::PARSE, &id, rev)?;
    audience::decide_all(tx, this.config, this.clock, &audience::notes_about(tx, &id)?)?;
    Ok(kept)
}

/// Up to 0.1.1 JSON was stored with its keys as the server sent them. The same in another order is no change.
fn differs_in_order_only(tx: &Transaction<'_>, held: &str, body: &Body) -> Result<bool> {
    let Body::Json(now) = body else { return Ok(false) };
    let packed: Vec<u8> =
        tx.prepare_cached("select zstd from raw where hash = ?1")?.query_row([held], |row| row.get(0))?;
    let held = serde_json::from_slice::<Value>(&zstd::decode_all(&packed[..])?);
    Ok(held.is_ok_and(|held| held == *now))
}

/// Who may read an item, as it is stored. One that lies in several places is for everyone who has it. `held`: whom it is for so far,
/// when it is the same to the letter.
fn with_other_copies(readers: &Readers, held: Option<&str>) -> Result<String> {
    let Readers::Also(new) = readers else { return Ok(serde_json::to_string(readers)?) };
    let mut all: BTreeSet<String> = new.iter().map(|one| one.trim().to_lowercase()).collect();
    if let Some(Readers::Only(before)) = held.map(serde_json::from_str).transpose()? {
        all.extend(before);
    }
    Ok(serde_json::to_string(&Readers::Only(all.into_iter().collect()))?)
}

fn mark_gone(tx: &Transaction<'_>, this: &Place<'_>, stream: &str, external: &str, by: &str) -> Result<bool> {
    let id = item_id(this.source, stream, external);
    let now = this.clock.stamp();
    let marked = tx.execute(
        "update item set gone_at = ?2, gone_by = ?3, changed_at = ?2 where id = ?1 and gone_at is null",
        [&id, &now, by],
    )?;
    if marked > 0 {
        audience::decide_with_labelled(tx, this.config, this.clock, &id)?;
    }
    Ok(marked > 0)
}

/// Shows again what was held as gone. False when nothing of that name is held.
fn bring_back(tx: &Transaction<'_>, this: &Place<'_>, stream: &str, external: &str) -> Result<bool> {
    let id = item_id(this.source, stream, external);
    let back = tx.execute(
        "update item set gone_at = null, gone_by = null, changed_at = ?2 where id = ?1 and gone_at is not null",
        [&id, &this.clock.stamp()],
    )?;
    if back > 0 {
        audience::decide_with_labelled(tx, this.config, this.clock, &id)?;
        return Ok(true);
    }
    // One of which nobody says who may read it is as good as not held: it must be given again.
    let sql = "select exists (select 1 from item where id = ?1 and readers <> ?2)";
    Ok(tx.query_row(sql, [&id, &serde_json::to_string(&Readers::Unknown)?], |row| row.get(0))?)
}

/// An item's bytes as its source gave them, at its newest revision.
pub fn raw(store: &Store, item: &str) -> Result<Vec<u8>> {
    let packed: Vec<u8> = store.read(|db| {
        Ok(db.query_row(
            "select raw.zstd from item i join revision r on r.item_id = i.id and r.rev = i.rev
             join raw on raw.hash = r.raw_hash where i.id = ?1",
            [item],
            |row| row.get(0),
        )?)
    })?;
    Ok(zstd::decode_all(&packed[..])?)
}
