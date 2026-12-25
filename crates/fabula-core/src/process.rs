//! An adapter that is a program of its own: JSON lines on its standard input and output.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::Duration;

use fabula_protocol::message::{FromAdapter, ToAdapter};
use fabula_protocol::{
    Adapter, AdapterError, AdapterInfo, Check, Coverage, Document, Out, PROTOCOL, ReadRequest, Stream,
};
use serde_json::Value;

/// A program that says nothing for this long is taken as hung.
const SILENCE: Duration = Duration::from_secs(300);
/// What it gets of our environment. Anything else, and any secret in it, stays with us.
const PASSED: &[&str] = &["PATH", "HOME", "LANG", "LC_ALL", "TMPDIR", "SYSTEMROOT"];

pub struct ProcessAdapter {
    child: Child,
    input: ChildStdin,
    lines: Receiver<String>,
    silence: Duration,
    /// A read was left in the middle: what the program still sends would be taken for the answer to the next question.
    adrift: bool,
}

impl ProcessAdapter {
    /// Starts the program and gives it the source's config and secrets.
    pub fn start(
        command: &[String],
        root: &Path,
        config: Value,
        secrets: BTreeMap<String, String>,
    ) -> Result<Self, AdapterError> {
        let mut adapter = Self::spawn(command, root)?;
        match adapter.ask(&ToAdapter::Start { protocol: PROTOCOL, config, secrets })? {
            FromAdapter::Ready => Ok(adapter),
            other => Err(unexpected(&other)),
        }
    }

    /// Asks a program what it is.
    pub fn info(command: &[String], root: &Path) -> Result<AdapterInfo, AdapterError> {
        match Self::spawn(command, root)?.ask(&ToAdapter::Info)? {
            FromAdapter::Info(info) => Ok(info),
            other => Err(unexpected(&other)),
        }
    }

    #[must_use]
    pub const fn with_silence(mut self, silence: Duration) -> Self {
        self.silence = silence;
        self
    }

    fn spawn(command: &[String], root: &Path) -> Result<Self, AdapterError> {
        let (program, arguments) =
            command.split_first().ok_or_else(|| AdapterError::config("`command` names no program"))?;
        let passed = PASSED.iter().filter_map(|name| Some((*name, std::env::var_os(name)?)));
        let mut child = Command::new(program)
            .args(arguments)
            .current_dir(root)
            .env_clear()
            .envs(passed)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| AdapterError::config(format!("`{program}` could not be started: {error}")))?;
        let (Some(input), Some(output), Some(log)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(AdapterError::permanent("the program's pipes could not be opened"));
        };
        let (send, lines) = channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        let program = program.clone();
        thread::spawn(move || {
            for line in BufReader::new(log).lines().map_while(Result::ok) {
                tracing::info!(target: "adapter", "{program}: {line}");
            }
        });
        Ok(Self { child, input, lines, silence: SILENCE, adrift: false })
    }

    fn ask(&mut self, ask: &ToAdapter) -> Result<FromAdapter, AdapterError> {
        self.send(ask)?;
        match self.line()? {
            FromAdapter::Error(error) => Err(error),
            message => Ok(message),
        }
    }

    fn send(&mut self, ask: &ToAdapter) -> Result<(), AdapterError> {
        if self.adrift {
            return Err(AdapterError::transient(
                "the program was left in the middle of a read; start it again",
            ));
        }
        let line = serde_json::to_string(ask).map_err(|error| AdapterError::permanent(error.to_string()))?;
        writeln!(self.input, "{line}").and_then(|()| self.input.flush()).map_err(|_| ended())
    }

    fn line(&self) -> Result<FromAdapter, AdapterError> {
        let line = self.lines.recv_timeout(self.silence).map_err(|error| match error {
            RecvTimeoutError::Timeout => AdapterError::transient(format!(
                "the program said nothing for {} seconds",
                self.silence.as_secs()
            )),
            RecvTimeoutError::Disconnected => ended(),
        })?;
        // The line itself may hold an item's text, so only the fault is told.
        serde_json::from_str(&line).map_err(|error| {
            AdapterError::permanent(format!(
                "a line on standard output is no message ({error}); a program must log to standard error"
            ))
        })
    }
}

fn ended() -> AdapterError {
    AdapterError::transient("the program ended before it answered")
}

fn unexpected(message: &FromAdapter) -> AdapterError {
    let kind =
        serde_json::to_value(message).ok().and_then(|value| Some(value.get("type")?.as_str()?.to_owned()));
    AdapterError::permanent(format!("the program answered with `{}`", kind.unwrap_or_default()))
}

impl Adapter for ProcessAdapter {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError> {
        match self.ask(&ToAdapter::Check)? {
            FromAdapter::Checks { checks } => Ok(checks),
            other => Err(unexpected(&other)),
        }
    }

    fn streams(&mut self) -> Result<Vec<Stream>, AdapterError> {
        match self.ask(&ToAdapter::Streams)? {
            FromAdapter::Streams { streams } => Ok(streams),
            other => Err(unexpected(&other)),
        }
    }

    fn read(&mut self, ask: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError> {
        self.send(&ToAdapter::Read(ask.clone()))?;
        self.adrift = true;
        let done = self.pass_on(out);
        // An error the program sent ends its answer just as `done` does.
        self.adrift = done.is_err() && !matches!(&done, Err((_, true)));
        done.map_err(|(error, _)| error)
    }

    fn normalize(&mut self, stream: &str, id: &str, raw: &[u8]) -> Result<Document, AdapterError> {
        let raw = String::from_utf8(raw.to_vec())
            .map_err(|_| AdapterError::permanent("the stored item is not text"))?;
        match self.ask(&ToAdapter::Normalize { stream: stream.to_owned(), id: id.to_owned(), raw })? {
            FromAdapter::Document { document } => Ok(*document),
            other => Err(unexpected(&other)),
        }
    }
}

impl ProcessAdapter {
    /// Passes a read's messages on. An error says whether the program itself sent it.
    fn pass_on(&self, out: &mut dyn Out) -> Result<Coverage, (AdapterError, bool)> {
        loop {
            let message = match self.line().map_err(|error| (error, false))? {
                FromAdapter::Error(error) => return Err((error, true)),
                message => message,
            };
            let passed = match message {
                FromAdapter::Item(item) => out.item(item),
                FromAdapter::Seen { id } => out.seen(&id),
                FromAdapter::Gone { id, by } => out.gone(&id, by),
                FromAdapter::Readers { readers } => out.readers(&readers),
                FromAdapter::Failed(failure) => out.failed(failure),
                FromAdapter::Checkpoint { cursor } => out.checkpoint(cursor),
                FromAdapter::Done(coverage) => return Ok(coverage),
                other => Err(unexpected(&other)),
            };
            passed.map_err(|error| (error, false))?;
        }
    }
}

impl Drop for ProcessAdapter {
    fn drop(&mut self) {
        // It may be in the middle of a read nobody wants any more.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
