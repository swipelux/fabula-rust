//! The program asking a Fabula that runs elsewhere: a server with its config and database, and a folder that has neither.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

use std::fs;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use fabula_testkit::{FakeApi, Told};
use serde_json::{Value, json};
use tempfile::TempDir;

const FABULA: &str = env!("CARGO_BIN_EXE_fabula");

struct Served {
    folder: TempDir,
    /// Of whoever asks: no config, no database.
    away: TempDir,
    at: String,
    fabula: Child,
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.fabula.kill();
        let _ = self.fabula.wait();
    }
}

fn fabula(folder: &TempDir) -> Command {
    let mut fabula = Command::new(FABULA);
    fabula
        .current_dir(folder.path())
        .env_remove("FABULA_AT")
        .env_remove("FABULA_KEY_FILE")
        .env_remove("FABULA_AS");
    fabula.env("HOME", folder.path());
    fabula
}

/// A note for everyone and one for the owners, of whom ann is one.
fn serve() -> Served {
    let (folder, away) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    // Free now; nobody else takes it in the moment until Fabula does.
    let listen = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
    let source = |name: &str, audience: &str| {
        fs::create_dir(folder.path().join(name)).unwrap();
        fs::write(
            folder.path().join(name).join(format!("{name}.md")),
            format!("# {name}\n\nThe telescope costs 900."),
        )
        .unwrap();
        format!(
            "[sources.{name}]\nadapter = 'folder'\naudience = '{audience}'\nconfig = {{ path = '{name}' }}\n"
        )
    };
    let config = format!(
        "server.listen = '{listen}'\ncompany.name = 'Acme'\n[people.ann]\naudiences = ['owners']\n[people.ben]\n{}{}",
        source("offer", "everyone"),
        source("margin", "owners")
    );
    fs::write(folder.path().join("fabula.toml"), config).unwrap();
    assert!(fabula(&folder).arg("collect").output().unwrap().status.success());
    for name in ["ann", "ben"] {
        let made = fabula(&folder).args(["key", "add", name]).output().unwrap();
        fs::write(away.path().join(name), made.stdout).unwrap();
    }
    fs::write(away.path().join("wrong"), "fab_nobody\n").unwrap();
    let fabula = fabula(&folder).args(["run", "--only-serve"]).stdout(Stdio::null()).spawn().unwrap();
    let at = format!("http://{listen}");
    let begun = Instant::now();
    while ureq::get(format!("{at}/health")).call().is_err() {
        assert!(begun.elapsed() < Duration::from_secs(20), "it does not come up");
        std::thread::sleep(Duration::from_millis(20));
    }
    Served { folder, away, at, fabula }
}

/// Whether it went well, and what was printed: the answer, or what is wrong.
fn run(command: &mut Command) -> (bool, String) {
    let ran = command.output().unwrap();
    let text = if ran.status.success() { ran.stdout } else { ran.stderr };
    (ran.status.success(), String::from_utf8(text).unwrap())
}

impl Served {
    fn key(&self, who: &str) -> PathBuf {
        self.away.path().join(who)
    }

    fn ask(&self, who: &str, words: &[&str]) -> (bool, String) {
        run(fabula(&self.away).args(["--at", &self.at, "--key-file"]).arg(self.key(who)).args(words))
    }
}

#[test]
fn each_reads_from_elsewhere_what_their_key_may_read() {
    let served = serve();
    let titles = |who: &str| {
        let (well, answer) = served.ask(who, &["search", "telescope", "--limit", "5"]);
        assert!(well, "{answer}");
        let found: Value = serde_json::from_str(&answer[answer.find(['[', '{']).unwrap()..]).unwrap();
        ["offer", "margin"].map(|title| found.to_string().contains(title))
    };
    assert_eq!((titles("ann"), titles("ben")), ([true, true], [true, false]));
    // The same words as beside the database, from the environment too.
    let here = run(fabula(&served.folder).args(["search", "telescope", "--as", "ben"]));
    let mut there = fabula(&served.away);
    there.env("FABULA_AT", format!("{}/", served.at)).env("FABULA_KEY_FILE", served.key("ben"));
    assert_eq!(run(there.args(["search", "telescope"])), here);
    fs::create_dir_all(served.away.path().join(".config/fabula")).unwrap();
    fs::copy(served.key("ben"), served.away.path().join(".config/fabula/key")).unwrap();
    assert_eq!(run(fabula(&served.away).args(["--at", &served.at, "search", "telescope"])), here);
    let tools = run(fabula(&served.folder).arg("tools"));
    assert_eq!(served.ask("ben", &["tools"]), tools);
}

#[test]
fn what_is_kept_from_elsewhere_is_kept_once_under_the_name_of_the_key() {
    let served = serve();
    let (well, answer) = served.ask("ben", &["tell", "We", "sell", "no", "tripods"]);
    assert!(well, "{answer}");
    let (_, told) =
        run(fabula(&served.folder).args(["query", "select \"by\", value from claims", "--as", "ann"]));
    assert_eq!((told.matches("no tripods").count(), told.matches("ben").count()), (1, 1), "{told}");
}

#[test]
fn what_is_wrong_is_told_in_words_that_help() {
    let served = serve();
    let says = |who: &str, words: &[&str], part: &str| {
        let (well, said) = served.ask(who, words);
        assert!(!well && said.contains(part), "{words:?}: {said}");
        assert!(
            !said.contains(fs::read_to_string(served.key("ben")).unwrap().trim()),
            "never the key: {said}"
        );
    };
    says("wrong", &["search", "x"], "does not know the key in");
    says("nobody", &["search", "x"], "`fabula key add` makes one there");
    says("ben", &["serch", "x"], "no tool `serch`");
    says("ben", &["search", "x", "--as", "ann"], "leave out --as");
    says("ben", &["search", "x", "--at", "y"], "goes before the tool");
    says("ben", &["query", "select * from document"], "only the views");
    says("ben", &["status"], "beside the database");
    let away = |at: &str| {
        run(fabula(&served.away)
            .args(["--at", at, "--key-file"])
            .arg(served.key("ben"))
            .args(["search", "x"]))
    };
    assert!(away("http://127.0.0.1:9").1.contains("http://127.0.0.1:9 does not answer"));
    let other = FakeApi::start(|_| Told::json(&json!({ "hello": "there" })));
    assert!(away(&other.url).1.contains("is no Fabula"));
    // With the address in the environment what belongs beside the database still runs there.
    let mut status = fabula(&served.folder);
    assert!(run(status.env("FABULA_AT", "http://127.0.0.1:9").arg("status")).0);
}
