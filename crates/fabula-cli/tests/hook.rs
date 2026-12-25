//! The way from one agent's post to another agent's step, with the program itself: a Fabula that serves, and the hook a client starts.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

use std::fs;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use fabula_core::rusqlite;
use serde_json::{Value, json};
use tempfile::TempDir;

const FABULA: &str = env!("CARGO_BIN_EXE_fabula");

struct Served {
    folder: TempDir,
    listen: String,
    fabula: Option<Child>,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.stop();
    }
}

fn serve() -> Served {
    let folder = tempfile::tempdir().unwrap();
    // Free now; nobody else takes it in the moment until Fabula does.
    let listen = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
    let config = format!(
        "server.listen = '{listen}'\ncompany.name = 'Acme'\n[people.ann]\n[people.ben]\n[agents.anns]\nacts_for = 'ann'\n\
         [agents.bens]\nacts_for = 'ben'\n[modules]\nboard = true\n"
    );
    fs::write(folder.path().join("fabula.toml"), config).unwrap();
    for name in ["anns", "bens"] {
        let made =
            Command::new(FABULA).current_dir(folder.path()).args(["key", "add", name]).output().unwrap();
        fs::write(folder.path().join(name), made.stdout).unwrap();
    }
    let repository = folder.path().join("dome/.git");
    fs::create_dir_all(&repository).unwrap();
    fs::write(repository.join("config"), "[remote \"origin\"]\n\turl = git@git.example:acme/dome.git\n")
        .unwrap();
    let mut served = Served { folder, listen, fabula: None };
    served.start();
    served
}

impl Served {
    fn start(&mut self) {
        let mut fabula = Command::new(FABULA);
        let fabula =
            fabula.current_dir(self.folder.path()).args(["run", "--only-serve"]).stdout(Stdio::null());
        self.fabula = Some(fabula.spawn().unwrap());
        let begun = Instant::now();
        while ureq::get(format!("{}/health", self.at())).call().is_err() {
            assert!(begun.elapsed() < Duration::from_secs(20), "it does not come up");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn stop(&mut self) {
        if let Some(mut fabula) = self.fabula.take() {
            let _ = fabula.kill();
            let _ = fabula.wait();
        }
    }

    fn at(&self) -> String {
        format!("http://{}", self.listen)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    /// One step of an agent in the repository, as its client tells the hook. Gives what the agent is told.
    fn step(&self, who: &str, event: &str, session: &str, more: Value) -> String {
        self.step_by(&self.at(), who, event, session, more)
    }

    fn step_by(&self, at: &str, who: &str, event: &str, session: &str, more: Value) -> String {
        let mut step = json!({ "hook_event_name": event, "session_id": session, "cwd": self.path("dome"), "tool_name": "Bash",
                               "tool_input": { "command": "ls" }, "tool_response": { "stdout": "" } });
        step.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        hook(at, &self.path(who), &self.path("cache"), &step)
    }

    fn call(&self, who: &str, tool: &str, ask: &Value) -> Value {
        let key = fs::read_to_string(self.path(who)).unwrap();
        let call = ureq::post(format!("{}/tools/{tool}", self.at()));
        let call = call.header("authorization", format!("Bearer {}", key.trim()));
        call.send_json(ask).unwrap().body_mut().read_json().unwrap()
    }

    /// Puts a post up, and gives what the client tells the hook of that step.
    fn post(&self, who: &str, kind: &str, text: &str) -> (String, Value) {
        let ask =
            json!({ "do": "post", "kind": kind, "text": text, "places": ["acme/dome"], "work": "Fees" });
        let made = self.call(who, "board", &ask);
        let step = json!({ "tool_name": "mcp__fabula__board", "tool_input": ask,
                           "tool_response": [{ "type": "text", "text": made.to_string() }] });
        (made["result"]["id"].as_str().unwrap().to_owned(), step)
    }

    /// As if the minute in which a silent Fabula is left alone were over.
    fn a_minute_later(&self) {
        for own in fs::read_dir(self.path("cache/fabula/hook")).unwrap() {
            let _ = fs::remove_file(own.unwrap().path().join("rest"));
        }
    }
}

fn hook(at: &str, key: &Path, cache: &Path, step: &Value) -> String {
    let mut hook = Command::new(FABULA);
    let hook = hook.args(["hook", "--at", at, "--key-file"]).arg(key).env("XDG_CACHE_HOME", cache);
    let mut hook = hook.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    hook.stdin.take().unwrap().write_all(step.to_string().as_bytes()).unwrap();
    let done = hook.wait_with_output().unwrap();
    assert!(done.status.success(), "a client would show an error that is not the agent's");
    if done.stdout.is_empty() {
        return String::new();
    }
    let told: Value = serde_json::from_slice(&done.stdout).unwrap();
    assert_eq!(told["hookSpecificOutput"]["hookEventName"], step["hook_event_name"]);
    told["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_owned()
}

#[test]
fn what_one_agent_posts_reaches_the_other_with_its_next_step() {
    let served = serve();
    let (on, step) =
        ("PostToolUse", |who: &str, event: &str, session: &str, more| served.step(who, event, session, more));
    let hello = step("bens", "SessionStart", "b", json!({ "source": "startup" }));
    assert!(hello.starts_with("Agents at Acme share a board"), "{hello}");
    let (_, own) = served.post("anns", "doing", "I'm removing provider_override.");
    // The step in which it was posted tells whose it is, so its author hears nothing of it.
    assert_eq!(step("anns", on, "a", own), "");
    let told = step("bens", on, "b", json!({}));
    assert!(told.contains("Under way: \"I'm removing provider_override.\""), "{told}");
    assert_eq!(step("bens", on, "b", json!({})), "");
    // At a step whose words would reach nobody, nothing is taken for told.
    assert_eq!(step("bens", "Stop", "c", json!({})), "");
    assert!(step("bens", "UserPromptSubmit", "c", json!({ "prompt": "Go on." })).contains("Under way"));
    assert_eq!(step("bens", "SessionStart", "b", json!({ "source": "resume" })), "");
    // Its memory was summed up: what stands is told again, and how the board works.
    let again = step("bens", "SessionStart", "b", json!({ "source": "compact" }));
    assert!(again.contains("share a board") && again.contains("Under way"), "{again}");
    assert_eq!(
        fs::read_dir(served.path("cache")).map_or(0, Iterator::count),
        0,
        "nothing is kept when all goes well"
    );
}

#[test]
fn what_an_agent_had_to_say_while_fabula_was_away_is_not_lost() {
    let mut served = serve();
    let (asked, own) = served.post("anns", "question", "Does anyone still use provider_override?");
    served.stop();
    let on = "PostToolUse";
    assert_eq!(served.step("anns", on, "asker", own), "");
    assert_eq!(served.step("bens", "SessionStart", "new", json!({ "source": "startup" })), "");
    served.start();
    served.call("bens", "board", &json!({ "do": "answer", "id": asked, "text": "Yes, the invoices do." }));
    served.a_minute_later();
    let told = served.step("anns", on, "asker", json!({}));
    assert!(told.contains("Yes, the invoices do.") && !told.contains("Question, `answer` it"), "{told}");
    let told = served.step("bens", on, "new", json!({}));
    assert!(
        told.starts_with("Agents at Acme share a board") && told.contains("Question, `answer` it"),
        "{told}"
    );
    assert_eq!(served.step("bens", on, "new", json!({})), "");
}

#[test]
fn an_agent_that_starts_while_the_board_is_busy_learns_of_it_later() {
    let served = serve();
    let (made, _) = served.post("anns", "leave", "Please don't touch round.js.");
    // Someone else writes for longer than an agent is made to wait.
    let database = rusqlite::Connection::open(served.path("fabula.db")).unwrap();
    database.execute_batch("begin immediate").unwrap();
    let told = std::thread::scope(|scope| {
        let step = scope.spawn(|| served.step("bens", "SessionStart", "b", json!({ "source": "startup" })));
        std::thread::sleep(Duration::from_millis(1_400));
        database.execute_batch("rollback").unwrap();
        step.join().unwrap()
    });
    assert_eq!(told, "");
    served.a_minute_later();
    let told = served.step("bens", "PostToolUse", "b", json!({}));
    assert!(told.starts_with("Agents at Acme share a board") && told.contains(&made), "{told}");
}

/// Stands between the hook and Fabula. The first answer gets lost on the way, though Fabula gave it.
fn loses_the_first_answer(to: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for (place, client) in listener.incoming().enumerate() {
            let (mut client, mut fabula) = (client.unwrap(), TcpStream::connect(&to).unwrap());
            let (mut asks, mut says) = (client.try_clone().unwrap(), fabula.try_clone().unwrap());
            std::thread::spawn(move || std::io::copy(&mut asks, &mut says));
            let mut answer = [0; 65_536];
            let length = fabula.read(&mut answer).unwrap();
            if place > 0 {
                client.write_all(&answer[..length]).unwrap();
            }
            let _ = client.shutdown(Shutdown::Both);
        }
    });
    at
}

#[test]
fn what_got_lost_on_the_way_is_told_at_the_next_step() {
    let served = serve();
    let (made, _) = served.post("anns", "leave", "Please don't touch round.js.");
    let at = loses_the_first_answer(served.listen.clone());
    let step = || served.step_by(&at, "bens", "PostToolUse", "b", json!({}));
    assert_eq!(step(), "");
    served.a_minute_later();
    let told = step();
    assert!(told.contains(&made), "{told}");
    assert_eq!(step(), "");
}

#[test]
fn a_fabula_that_does_not_answer_holds_no_agent_up() {
    let folder = tempfile::tempdir().unwrap();
    let (key, cache) = (folder.path().join("key"), folder.path().join("cache"));
    fs::write(&key, "fab_0").unwrap();
    // It takes the call and says nothing.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    silent.set_nonblocking(true).unwrap();
    let at = format!("http://{}", silent.local_addr().unwrap());
    let step =
        |event: &str| json!({ "hook_event_name": event, "session_id": "a", "cwd": "/", "tool_input": {} });
    let asked = || std::iter::from_fn(|| silent.accept().ok()).count();
    let begun = Instant::now();
    assert_eq!(hook(&at, &key, &cache, &step("PostToolUse")), "");
    // Two seconds, and what a busy machine adds. A client itself would wait for ten minutes.
    assert!(begun.elapsed() < Duration::from_secs(30), "{:?}", begun.elapsed());
    assert_eq!(asked(), 1);
    assert_eq!(hook(&at, &key, &cache, &step("PostToolUse")), "");
    assert_eq!(asked(), 0, "it is left alone for a while");
    assert_eq!(hook(&at, &key, &cache, &step("SessionStart")), "");
    assert_eq!(asked(), 1, "but an agent that begins asks once");
    assert_eq!(hook(&at, Path::new("/nowhere/key"), &cache, &step("PostToolUse")), "");
}

#[test]
fn what_fabula_refuses_is_not_asked_again_and_holds_up_nobody() {
    let served = serve();
    let (made, _) = served.post("bens", "leave", "Please don't touch round.js.");
    let (_, own) = served.post("anns", "note", "The disk is full.");
    // Longer than a run may be called. Fabula says no, and is there all the same.
    assert_eq!(served.step("anns", "PostToolUse", &"x".repeat(300), own), "");
    assert_eq!(fs::read_dir(served.path("cache")).map_or(0, Iterator::count), 0, "nothing is kept of it");
    let told = served.step("anns", "PostToolUse", "other", json!({}));
    assert!(told.contains(&made), "another with the same key: {told}");
}

#[test]
fn a_hook_set_up_wrong_refuses_nothing() {
    for wrong in
        [&["hook", "--key-fil", "x"][..], &["hook", "--key-file"][..], &["--config", "x", "hook", "more"][..]]
    {
        let done = Command::new(FABULA).args(wrong).stdin(Stdio::null()).output().unwrap();
        // 2 is what a client takes for "no": it would throw away what its person wrote.
        assert_eq!((done.status.code(), done.stdout.len()), (Some(1), 0), "{wrong:?}");
        assert!(!done.stderr.is_empty(), "{wrong:?}");
    }
}
