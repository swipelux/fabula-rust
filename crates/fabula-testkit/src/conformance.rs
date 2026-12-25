//! What every adapter must do, whatever it reads. Run it against a source that holds a few items and does not change.

use std::collections::{BTreeMap, BTreeSet};

use fabula_protocol::{
    Adapter, AdapterError, Coverage, GoneBy, ItemFailure, Mode, Out, RawItem, ReadRequest, Readers, Stream,
};
use serde_json::Value;

/// All that is wrong with an adapter, in words its author can act on. None is well.
///
/// `make` gives a fresh one each time, as the host does: what an adapter remembers from an earlier read does not count.
pub fn problems(make: &mut dyn FnMut() -> Box<dyn Adapter>) -> Vec<String> {
    let mut found = Vec::new();
    match make().check() {
        Ok(checks) if checks.is_empty() => found.push("`check` tried nothing".to_owned()),
        Ok(checks) => {
            found.extend(checks.iter().filter(|c| !c.ok).map(|c| format!("`check` failed: {}", c.what)))
        }
        Err(error) => found.push(format!("`check` failed: {error}")),
    }
    let streams = match make().streams() {
        Ok(streams) => streams,
        Err(error) => {
            found.push(format!("`streams` failed: {error}"));
            return found;
        }
    };
    if streams.is_empty() {
        found.push("`streams` gave none".to_owned());
    }
    let names: BTreeSet<&str> = streams.iter().map(|stream| stream.name.as_str()).collect();
    if names.len() != streams.len() {
        found.push("two streams have one name".to_owned());
    }
    for stream in &streams {
        let mut one = Trial { make, stream, found: Vec::new() };
        one.run();
        found.extend(one.found.into_iter().map(|problem| format!("stream {}: {problem}", stream.name)));
    }
    found
}

struct Trial<'a> {
    make: &'a mut dyn FnMut() -> Box<dyn Adapter>,
    stream: &'a Stream,
    found: Vec<String>,
}

impl Trial<'_> {
    fn read(&mut self, mode: Mode, cursor: Option<Value>, stop_after: Option<usize>) -> Tape {
        self.ask(ReadRequest { stream: self.stream.name.clone(), mode, cursor, known: None }, stop_after)
    }

    fn ask(&mut self, ask: ReadRequest, stop_after: Option<usize>) -> Tape {
        let mut tape = Tape { stop_after, ..Tape::default() };
        tape.ended = Some((self.make)().read(&ask, &mut tape));
        tape
    }

    fn say(&mut self, wrong: bool, problem: impl Into<String>) {
        if wrong {
            self.found.push(problem.into());
        }
    }

    fn run(&mut self) {
        let full = self.read(Mode::Full, None, None);
        let everything = match &full.ended {
            Some(Ok(coverage)) => coverage.everything,
            Some(Err(error)) => {
                self.found.push(format!("a full read failed: {error}"));
                return;
            }
            None => false,
        };
        self.say(
            full.items.is_empty(),
            "a full read gave no item; the suite needs a source that holds a few",
        );
        self.say(full.twice, "an id was given twice in one read");
        self.say(full.items.keys().any(|id| id.trim().is_empty()), "an item has an empty id");
        self.say(full.items.values().any(|(_, bytes)| bytes.is_empty()), "an item is empty");
        self.say(
            !everything && full.failures == 0,
            "a full read with no failure did not say it covered everything",
        );
        self.say(full.failures > 0, "an item failed");

        let again = self.read(Mode::Full, None, None);
        self.say(again.bytes() != full.bytes(), "two full reads of an unchanged source gave different items");

        self.stops();
        if self.stream.changes {
            self.resumes(&full);
        }
        self.documents(&full);
    }

    fn stops(&mut self) {
        let cut = self.read(Mode::Full, None, Some(1));
        let passed_on = matches!(&cut.ended, Some(Err(error)) if error.is_stopped());
        self.say(!passed_on, "told to stop, it did not pass the error on");
        self.say(cut.after_stop > 0, "told to stop, it went on giving items");
    }

    /// What was given before a checkpoint and what is read from it on must be everything there is.
    fn resumes(&mut self, full: &Tape) {
        self.say(full.checkpoints.is_empty(), "it says it can read changes and gave no checkpoint");
        let all: BTreeSet<&String> = full.items.keys().collect();
        let mut last = None;
        for (before, cursor) in &full.checkpoints {
            let rest = self.read(Mode::Changes, Some(cursor.clone()), None);
            if let Some(Err(error)) = &rest.ended {
                self.found.push(format!("reading on from a checkpoint failed: {error}"));
                return;
            }
            let missing =
                all.iter().filter(|id| !before.contains(**id) && !rest.items.contains_key(**id)).count();
            self.say(missing > 0, format!("reading on from a checkpoint missed {missing} items"));
            last = Some(rest);
        }
        self.lists_again(full);
        if let Some(rest) = last.filter(|_| full.items.len() > 1) {
            self.say(
                rest.items.len() == full.items.len(),
                "from the last checkpoint it read everything again",
            );
        }
    }

    /// A full read may pass over what the last cursor stands behind, but must name it.
    fn lists_again(&mut self, full: &Tape) {
        let Some((_, last)) = full.checkpoints.last() else { return };
        let stream = self.stream.name.clone();
        let ask = ReadRequest { stream, mode: Mode::Full, cursor: None, known: Some(last.clone()) };
        let again = self.ask(ask, None);
        if let Some(Err(error)) = &again.ended {
            self.found.push(format!("a full read after the first failed: {error}"));
            return;
        }
        let named = |id: &&String| again.items.contains_key(*id) || again.seen.contains(*id);
        let missing = full.items.keys().filter(|id| !named(id)).count();
        self.say(missing > 0, format!("a full read after the first left out {missing} items"));
        let new = again.seen.iter().filter(|id| !full.items.contains_key(*id)).count();
        self.say(new > 0, format!("it called {new} items `seen` that it never gave"));
    }

    fn documents(&mut self, full: &Tape) {
        for (id, (_, bytes)) in &full.items {
            let first = (self.make)().normalize(&self.stream.name, id, bytes);
            let second = (self.make)().normalize(&self.stream.name, id, bytes);
            let document = match (first, second) {
                (Ok(first), Ok(second)) => {
                    self.say(first != second, format!("{id}: one item gave two different documents"));
                    first
                }
                (Err(error), _) | (_, Err(error)) => {
                    self.found.push(format!("{id}: `normalize` failed: {error}"));
                    continue;
                }
            };
            self.say(document.channel.trim().is_empty(), format!("{id}: the document has no channel"));
            let parties = document.parties.len();
            let stray = document
                .segments
                .iter()
                .filter_map(|segment| segment.speaker)
                .any(|speaker| speaker >= parties);
            self.say(stray, format!("{id}: a segment's speaker is not one of the parties"));
            let empty = document.segments.iter().any(|segment| segment.text.trim().is_empty());
            self.say(empty, format!("{id}: a segment has no text"));
            let says_nothing = document.segments.is_empty()
                && document.fields.is_empty()
                && document.title.is_none()
                && document.noise.is_none();
            self.say(says_nothing, format!("{id}: the document has neither a title, text nor fields"));
        }
    }
}

/// Records a read.
#[derive(Default)]
struct Tape {
    items: BTreeMap<String, (RawItem, Vec<u8>)>,
    seen: BTreeSet<String>,
    checkpoints: Vec<(BTreeSet<String>, Value)>,
    failures: usize,
    twice: bool,
    stop_after: Option<usize>,
    after_stop: usize,
    ended: Option<Result<Coverage, AdapterError>>,
}

impl Tape {
    fn bytes(&self) -> BTreeMap<&String, &Vec<u8>> {
        self.items.iter().map(|(id, (_, bytes))| (id, bytes)).collect()
    }

    fn go_on(&self) -> Result<(), AdapterError> {
        if self.stop_after.is_some_and(|most| self.items.len() >= most) {
            Err(AdapterError::stopped())
        } else {
            Ok(())
        }
    }
}

impl Out for Tape {
    fn item(&mut self, item: RawItem) -> Result<(), AdapterError> {
        if self.stop_after.is_some_and(|most| self.items.len() >= most) {
            self.after_stop += 1;
        }
        let bytes = item.body.bytes();
        // A copy that only adds readers is no second item.
        let copy = matches!(item.readers, Readers::Also(_));
        self.twice |= self.items.insert(item.id.clone(), (item, bytes)).is_some() && !copy;
        self.go_on()
    }

    fn seen(&mut self, id: &str) -> Result<(), AdapterError> {
        self.seen.insert(id.to_owned());
        self.go_on()
    }

    fn gone(&mut self, _: &str, _: GoneBy) -> Result<(), AdapterError> {
        self.go_on()
    }

    fn readers(&mut self, _: &Readers) -> Result<(), AdapterError> {
        self.go_on()
    }

    fn failed(&mut self, _: ItemFailure) -> Result<(), AdapterError> {
        self.failures += 1;
        self.go_on()
    }

    fn checkpoint(&mut self, cursor: Value) -> Result<(), AdapterError> {
        self.checkpoints.push((self.items.keys().cloned().collect(), cursor));
        self.go_on()
    }
}
