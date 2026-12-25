//! Turns an [`Adapter`] into a program that speaks [`crate::message`].

use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};

use serde_json::Value;

use crate::message::{FromAdapter, ToAdapter};
use crate::{Adapter, AdapterError, AdapterInfo, GoneBy, ItemFailure, Out, PROTOCOL, RawItem, Readers};

/// Answers the host until it closes our input.
///
/// `build` gets the source's config and secrets. Nothing else in the program may write to `output`.
pub fn serve<A, B>(info: &AdapterInfo, build: B, input: impl BufRead, output: impl Write) -> io::Result<()>
where
    A: Adapter,
    B: Fn(Value, BTreeMap<String, String>) -> Result<A, AdapterError>,
{
    let mut lines = Lines { output, broken: None };
    let mut adapter = None;
    for line in input.lines() {
        let answer = match serde_json::from_str(&line?) {
            Ok(ask) => answer(info, &build, &mut adapter, ask, &mut lines),
            Err(error) => Err(AdapterError::permanent(format!("not a message of this protocol: {error}"))),
        };
        lines.write(&answer.unwrap_or_else(FromAdapter::Error))?;
    }
    Ok(())
}

fn answer<A, B>(
    info: &AdapterInfo,
    build: &B,
    adapter: &mut Option<A>,
    ask: ToAdapter,
    out: &mut dyn Out,
) -> Result<FromAdapter, AdapterError>
where
    A: Adapter,
    B: Fn(Value, BTreeMap<String, String>) -> Result<A, AdapterError>,
{
    if let ToAdapter::Start { protocol, config, secrets } = ask {
        if protocol != PROTOCOL {
            return Err(AdapterError::config(format!(
                "the host speaks protocol {protocol}, this adapter {PROTOCOL}"
            )));
        }
        *adapter = Some(build(config, secrets)?);
        return Ok(FromAdapter::Ready);
    }
    if ask == ToAdapter::Info {
        return Ok(FromAdapter::Info(info.clone()));
    }
    let adapter = adapter.as_mut().ok_or_else(|| AdapterError::permanent("asked before `start`"))?;
    match ask {
        ToAdapter::Check => adapter.check().map(|checks| FromAdapter::Checks { checks }),
        ToAdapter::Streams => adapter.streams().map(|streams| FromAdapter::Streams { streams }),
        ToAdapter::Read(request) => adapter.read(&request, out).map(FromAdapter::Done),
        ToAdapter::Normalize { stream, id, raw } => adapter
            .normalize(&stream, &id, raw.as_bytes())
            .map(|document| FromAdapter::Document { document: Box::new(document) }),
        ToAdapter::Info | ToAdapter::Start { .. } => Err(AdapterError::permanent("answered above")),
    }
}

struct Lines<W: Write> {
    output: W,
    broken: Option<io::Error>,
}

impl<W: Write> Lines<W> {
    fn write(&mut self, message: &FromAdapter) -> io::Result<()> {
        if let Some(error) = self.broken.take() {
            return Err(error);
        }
        let line = serde_json::to_string(message)?;
        writeln!(self.output, "{line}")?;
        self.output.flush()
    }

    /// The host closed the pipe: the adapter is told to stop, and `serve` ends with the error.
    fn send(&mut self, message: &FromAdapter) -> Result<(), AdapterError> {
        self.write(message).map_err(|error| {
            self.broken = Some(error);
            AdapterError::stopped()
        })
    }
}

impl<W: Write> Out for Lines<W> {
    fn item(&mut self, item: RawItem) -> Result<(), AdapterError> {
        self.send(&FromAdapter::Item(item))
    }

    fn seen(&mut self, id: &str) -> Result<(), AdapterError> {
        self.send(&FromAdapter::Seen { id: id.to_owned() })
    }

    fn gone(&mut self, id: &str, by: GoneBy) -> Result<(), AdapterError> {
        self.send(&FromAdapter::Gone { id: id.to_owned(), by })
    }

    fn readers(&mut self, readers: &Readers) -> Result<(), AdapterError> {
        self.send(&FromAdapter::Readers { readers: readers.clone() })
    }

    fn failed(&mut self, failure: ItemFailure) -> Result<(), AdapterError> {
        self.send(&FromAdapter::Failed(failure))
    }

    fn checkpoint(&mut self, cursor: Value) -> Result<(), AdapterError> {
        self.send(&FromAdapter::Checkpoint { cursor })
    }
}
