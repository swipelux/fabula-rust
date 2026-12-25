//! Listening to Slack without an address of our own: Slack's Socket Mode, over a WebSocket we open.

use std::io::ErrorKind;
use std::time::{Duration, Instant};

use fabula_core::protocol::AdapterError;
use fabula_core::{Result, Stop};
use serde_json::{Value, json};
use tungstenite::http::Uri;
use tungstenite::{Message, WebSocket};

use super::TICK;
use crate::net::{self, Patience, Wire};

/// Slack sends a sign of life every few seconds. After this long without one the connection is dead.
const SILENCE: Duration = Duration::from_secs(120);

fn broken(error: &tungstenite::Error) -> AdapterError {
    // The address holds a ticket, so it is not told.
    AdapterError::transient(format!("the connection to Slack broke: {error}"))
}

/// Gives every event to `take` until Slack asks us to connect anew, or `stop` is set. `up` is called once it listens.
pub fn listen(
    url: &str,
    stop: &Stop,
    up: impl Fn() -> Result<()>,
    mut take: impl FnMut(&Value),
) -> Result<()> {
    let (mut socket, patience) = open(url)?;
    patience.set(TICK)?;
    let mut heard = Instant::now();
    while !stop.is_set() {
        let message = match socket.read() {
            Ok(message) => message,
            // Nothing was said within a tick.
            Err(tungstenite::Error::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                if heard.elapsed() > SILENCE {
                    return Err(AdapterError::transient("Slack has been silent; connecting anew").into());
                }
                continue;
            }
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => return Ok(()),
            Err(error) => return Err(broken(&error).into()),
        };
        heard = Instant::now();
        let Message::Text(text) = message else { continue };
        let said: Value = serde_json::from_str(&text).unwrap_or_default();
        match said["type"].as_str() {
            Some("hello") => up()?,
            Some("disconnect") => return Ok(()),
            _ => {}
        }
        if let Some(envelope) = said["envelope_id"].as_str() {
            // Told at once that we have it, else Slack sends it again while it is being answered.
            let got = Message::text(json!({ "envelope_id": envelope }).to_string());
            socket.send(got).map_err(|error| broken(&error))?;
            if said["type"] == "events_api" {
                take(&said["payload"]["event"]);
            }
        }
    }
    let _ = socket.close(None);
    Ok(())
}

fn open(url: &str) -> Result<(WebSocket<Box<dyn Wire>>, Patience)> {
    let wrong = || AdapterError::permanent("Slack gave an address that cannot be read");
    let uri: Uri = url.parse().map_err(|_| wrong())?;
    let host = uri.host().ok_or_else(wrong)?;
    let plain = uri.scheme_str() == Some("ws");
    let port = uri.port_u16().unwrap_or(if plain { 80 } else { 443 });
    let (wire, patience) = net::connect(host, port, plain, Duration::from_secs(30))?;
    let opened = tungstenite::client::client(url, wire);
    let (socket, _) = opened
        .map_err(|error| AdapterError::transient(format!("Slack did not take the connection: {error}")))?;
    Ok((socket, patience))
}
