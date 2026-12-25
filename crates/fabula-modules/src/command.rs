//! Running a command of the config: to take a file elsewhere, or to pass a message on.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use fabula_core::{Error, Result};

/// Runs a program in the folder of the config, with the rights and the environment of Fabula itself, gives it `input` and waits. What it says when it fails is
/// passed on.
pub fn run(root: &Path, command: &[String], input: &str, patience: Duration) -> Result<()> {
    let (program, arguments) =
        command.split_first().ok_or_else(|| Error::broken("a command names no program"))?;
    let failed = |what: String| Error::broken(format!("`{program}` {what}"));
    let started = Command::new(program)
        .args(arguments)
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = started.map_err(|error| failed(format!("could not be started: {error}")))?;
    if let Some(mut pipe) = child.stdin.take() {
        // One that does not read what it is given has closed its end: that is its own affair.
        let _ = pipe.write_all(input.as_bytes());
    }
    let begun = Instant::now();
    while child.try_wait()?.is_none() {
        if begun.elapsed() > patience {
            child.kill()?;
            child.wait()?;
            return Err(failed(format!("ran longer than {} seconds and was stopped", patience.as_secs())));
        }
        thread::sleep(Duration::from_millis(50));
    }
    let done = child.wait_with_output()?;
    if done.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&done.stderr);
    let said: String = said.trim().chars().take(300).collect();
    Err(failed(format!("ended with {}: {said}", done.status)))
}
