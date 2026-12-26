//! What keeps a brain safe for years: copies that can be restored, and a word when something needs a person.
#![cfg(feature = "backup")]
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex};

use bench::Bench;
use fabula_core::{Result, Stop};
use fabula_modules::backup::{new_key, restore};
use fabula_testkit::{FakeApi, Told};
use jiff::SignedDuration;
use serde_json::Value;

fn run(bench: &Bench, name: &str) -> Result<String> {
    let job = bench.brain.registry.jobs.iter().find(|job| job.name() == name).unwrap().clone();
    bench.brain.run_job(&*job, &Stop::default())
}

fn copies(folder: &Path) -> Vec<std::path::PathBuf> {
    let mut found: Vec<_> = fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()).collect();
    found.sort();
    found
}

#[test]
fn a_copy_opens_with_its_key_alone_and_holds_everything() {
    let (secret, public) = new_key();
    let files = [("key.pub", public.as_str()), ("key", &format!("# made today\n{secret}\n"))];
    let on = "[modules.backup]\nkey = 'file:key.pub'\nkeep = 2\ntry_with = 'file:key'\n\
              then = ['cp', '{file}', 'elsewhere']";
    let bench = Bench::with_files(on, &files);
    bench.call("calls", "intro", "Vic: The telescope has to be blue.");
    bench.take();
    for _ in 0..3 {
        assert!(run(&bench, "backup").unwrap().contains("restored to try it"));
        bench.clock.advance(SignedDuration::from_hours(24));
    }
    let folder = bench.folder.path();
    let held = copies(&folder.join("backups"));
    assert_eq!(held.len(), 2, "the oldest went: {held:?}");
    assert_eq!(fs::read(folder.join("elsewhere")).unwrap(), fs::read(&held[1]).unwrap());
    assert!(!fs::read(&held[0]).unwrap().windows(9).any(|part| part == b"telescope"));
    assert!(
        copies(folder).iter().all(|path| !path.to_string_lossy().ends_with("ing")),
        "nothing is left lying"
    );

    let to = folder.join("back.db");
    assert_eq!(restore(&held[0], &folder.join("key"), Some(&to)).unwrap(), (1, 1));
    let bench = {
        fs::rename(folder.join("fabula.db"), folder.join("lost.db")).unwrap();
        for ending in ["wal", "shm"] {
            let _ = fs::remove_file(folder.join(format!("fabula.db-{ending}")));
        }
        fs::rename(&to, folder.join("fabula.db")).unwrap();
        bench.restart("")
    };
    let found = bench.run("ben", "search", serde_json::json!({ "words": "blue" })).unwrap();
    assert_eq!(found["result"][0]["title"], "intro");
}

#[test]
fn a_copy_does_not_open_with_another_key_nor_over_something() {
    let (_, public) = new_key();
    let (other, _) = new_key();
    let bench = Bench::with_files(
        "[modules.backup]\nkey = 'file:key.pub'",
        &[("key.pub", &public), ("other", &other)],
    );
    run(&bench, "backup").unwrap();
    let folder = bench.folder.path();
    let copy = copies(&folder.join("backups")).remove(0);
    let to = folder.join("back.db");
    assert!(restore(&copy, &folder.join("other"), Some(&to)).unwrap_err().to_string().contains("this key"));
    assert!(!to.exists());
    let there =
        restore(&copy, &folder.join("other"), Some(&folder.join("fabula.db"))).unwrap_err().to_string();
    assert!(there.contains("is there already"), "{there}");
}

/// The folder for passing files is everyone's on this machine, and the name there can be guessed.
#[test]
fn a_copy_is_not_opened_into_a_file_that_someone_else_may_read() {
    let (secret, public) = new_key();
    let files = [("key.pub", public.as_str()), ("key", secret.as_str())];
    let bench = Bench::with_files("[modules.backup]\nkey = 'file:key.pub'", &files);
    run(&bench, "backup").unwrap();
    let folder = bench.folder.path();
    let copy = copies(&folder.join("backups")).remove(0);
    let back = folder.join("back.db");
    for to in [None, Some(back.as_path())] {
        let beside = to.map_or_else(|| std::env::temp_dir().join("fabula"), Path::to_owned);
        let part = beside.with_extension(format!("restoring-{}", std::process::id()));
        fs::write(&part, "").unwrap();
        let mut held = fs::File::open(&part).unwrap();
        restore(&copy, &folder.join("key"), to).unwrap();
        let mut seen = Vec::new();
        held.read_to_end(&mut seen).unwrap();
        assert_eq!((seen.len(), part.exists()), (0, false), "{to:?}");
    }
    #[cfg(unix)]
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&back).unwrap().permissions()) & 0o777,
        0o600
    );
}

#[test]
fn a_copy_that_could_not_be_taken_elsewhere_is_told_and_no_old_one_goes() {
    let (_, public) = new_key();
    let on =
        "[modules.backup]\nkey = 'file:key.pub'\nkeep = 1\nthen = ['sh', '-c', 'echo no way >&2; exit 3']";
    let bench = Bench::with_files(on, &[("key.pub", &public)]);
    for _ in 0..2 {
        assert!(run(&bench, "backup").unwrap_err().to_string().contains("no way"));
        bench.clock.advance(SignedDuration::from_hours(24));
    }
    assert_eq!(copies(&bench.folder.path().join("backups")).len(), 2);
}

#[test]
fn a_secret_key_in_the_config_is_refused() {
    let (secret, _) = new_key();
    let folder = tempfile::tempdir().unwrap();
    let text = format!("company.name = 'A'\n[modules.backup]\nkey = '{secret}'");
    let config = fabula_core::Config::parse(&text, folder.path()).unwrap();
    let error = fabula_core::Brain::open(config, &fabula_modules::all(), fabula_core::Clock::default());
    let error = error.err().unwrap().to_string();
    assert!(error.contains("secret key") && !error.contains("AGE-SECRET"), "{error}");
}

#[test]
fn a_trouble_that_lasts_is_told_once_and_so_is_its_end() {
    let told: Arc<Mutex<Vec<String>>> = Arc::default();
    let down = Arc::new(Mutex::new(false));
    let (heard, is_down) = (told.clone(), down.clone());
    let api = FakeApi::start(move |asked| {
        if asked.path == "/alive" {
            return Told::status(200);
        }
        if *is_down.lock().unwrap() {
            return Told::status(503);
        }
        let text: Value = serde_json::from_str(&asked.body).unwrap();
        heard.lock().unwrap().push(text["text"].as_str().unwrap().to_owned());
        Told::status(200)
    });
    let files = [("hook", format!("{}/hook", api.url)), ("alive", format!("{}/alive", api.url))];
    let files: Vec<(&str, &str)> = files.iter().map(|(name, text)| (*name, text.as_str())).collect();
    let on = "[modules.alerts]\nwebhook = 'file:hook'\nalive = 'file:alive'\nafter_minutes = 10";
    let bench = Bench::with_files(on, &files);
    let calls = bench.folder.path().join("calls");
    let collect = || drop(bench.brain.collect("calls", false, false, &Stop::default()));
    let tick = |minutes: i64| {
        bench.clock.advance(SignedDuration::from_mins(minutes));
        run(&bench, "alerts")
    };
    let count = || told.lock().unwrap().len();

    fs::rename(&calls, calls.with_extension("away")).unwrap();
    collect();
    tick(1).unwrap();
    assert_eq!(count(), 0, "too fresh to tell");
    *down.lock().unwrap() = true;
    assert!(tick(11).is_err());
    *down.lock().unwrap() = false;
    tick(1).unwrap();
    tick(5).unwrap();
    assert_eq!(count(), 1, "told once, also after the webhook was down");
    assert!(
        told.lock().unwrap()[0].contains("calls/files was not read")
            && told.lock().unwrap()[0].contains("fabula check calls")
    );
    tick(24 * 60).unwrap();
    assert_eq!(count(), 2, "it lasts a day");

    fs::rename(calls.with_extension("away"), &calls).unwrap();
    collect();
    tick(1).unwrap();
    tick(5).unwrap();
    assert_eq!(count(), 3);
    assert!(told.lock().unwrap()[2].contains("Over: calls/files"));
    assert!(api.asked().iter().filter(|asked| asked.path == "/alive").count() >= 6);
}
