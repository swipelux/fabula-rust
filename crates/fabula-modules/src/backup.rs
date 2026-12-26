//! Encrypted copies of the whole database, each checked before the old ones go, and restored by one command. The files are plain
//! `zstd` inside plain `age`, so they open without Fabula too: `age -d -i key FILE | zstd -d > fabula.db`.

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use age::secrecy::ExposeSecret;
use age::{Decryptor, Encryptor, Identity, Recipient};
use fabula_core::registry::Job;
use fabula_core::rusqlite::Connection;
use fabula_core::{Brain, Error, Manifest, Module, Registry, Result, Setup, Stop, revoke_all_keys, store};
use serde::Deserialize;

use crate::command;

const NAME: &str = "backup";
const AT: &str = "modules.backup";
const ENDING: &str = ".db.zst.age";

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// Where the copies go, from the config's own folder. Another disk is better than this one, another place better still.
    #[serde(default = "backups")]
    folder: PathBuf,
    /// The public key they are made for: `age1pq…`, or `file:` with a file that holds it. `fabula backup-key` makes one.
    key: String,
    /// Copies that are kept. The oldest go first, and only when a new one was made well.
    #[serde(default = "fourteen")]
    keep: usize,
    #[serde(default = "day")]
    every_hours: u64,
    /// `env:` or `file:` with the secret key. Then each copy is really restored and compared after it is made. Without it a copy is
    /// checked before it is encrypted, and it is for you to try one now and then.
    try_with: Option<String>,
    /// A program that takes the copy elsewhere; `{file}` is the copy: `["rclone", "copy", "{file}", "remote:fabula"]`.
    #[serde(default)]
    then: Vec<String>,
}

fn backups() -> PathBuf {
    "backups".into()
}
const fn fourteen() -> usize {
    14
}
const fn day() -> u64 {
    24
}

pub struct Backups;

impl Module for Backups {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: NAME,
            about: "An encrypted copy of everything each day, checked, and taken elsewhere by a program of yours",
            needs: &[],
            default_on: false,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let settings: Settings = setup.settings()?;
        let root = &setup.config.root;
        let key = match settings.key.strip_prefix("file:") {
            Some(_) => setup.config.secret(&format!("{AT}.key"), &settings.key)?,
            None => settings.key.clone(),
        };
        if key.starts_with("AGE-SECRET-KEY") {
            let what = "this is the secret key: whoever reads the config could open every copy. Give the public one, age1…";
            return Err(Error::config(format!("{AT}.key"), what));
        }
        recipient(&key)?;
        if settings.keep == 0 {
            return Err(Error::config(format!("{AT}.keep"), "keep at least one"));
        }
        let try_with = settings.try_with.as_ref();
        let try_with =
            try_with.map(|held| setup.config.secret(&format!("{AT}.try_with"), held)).transpose()?;
        if let Some(secret) = try_with.as_ref().filter(|_| !setup.config.asks_nobody) {
            identity(secret)?;
        }
        registry.job(Copy { folder: root.join(&settings.folder), key, try_with, settings });
        Ok(())
    }
}

/// A new pair: the secret key, and the public one for the config. Post-quantum, as a copy may lie somewhere for long.
pub fn new_key() -> (String, String) {
    let secret = age::pq::Identity::generate();
    (secret.to_string().expose_secret().to_owned(), secret.to_public().to_string())
}

fn recipient(key: &str) -> Result<age::pq::Recipient> {
    key.trim().parse().map_err(|_| {
        let what = "not a post-quantum public key of age (age1pq…); `fabula backup-key` makes one";
        Error::config(format!("{AT}.key"), what)
    })
}

/// The secret key in a key file, among its comments.
fn identity(text: &str) -> Result<age::pq::Identity> {
    let line = text.lines().map(str::trim).find(|line| line.starts_with("AGE-SECRET-KEY"));
    line.and_then(|line| line.parse().ok())
        .ok_or_else(|| Error::refused("no secret key of `fabula backup-key` in it (AGE-SECRET-KEY-PQ-…)"))
}

struct Copy {
    folder: PathBuf,
    key: String,
    try_with: Option<String>,
    settings: Settings,
}

/// A file that must not stay, however we leave.
struct Passing(PathBuf);

impl Drop for Passing {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl Job for Copy {
    fn name(&self) -> &'static str {
        NAME
    }

    fn every(&self) -> Duration {
        Duration::from_secs(self.settings.every_hours * 3_600)
    }

    fn run(&self, brain: &Brain, _: &Stop) -> Result<String> {
        fs::create_dir_all(&self.folder)?;
        // Not encrypted yet, so it stays beside the database, where it is as safe as that is.
        let plain = Passing(brain.store.path().with_extension("copying"));
        let _ = fs::remove_file(&plain.0);
        brain.store.copy_to(&plain.0)?;
        sound(&plain.0)?;
        let holds = store::size(&plain.0)?;

        let day = brain.store.clock.stamp().replace(':', "");
        let made = self.folder.join(format!("fabula-{day}{ENDING}"));
        let part = Passing(made.with_extension("part"));
        encrypt(&plain.0, &part.0, &self.key)?;
        if let Some(secret) = &self.try_with {
            let tried = Passing(brain.store.path().with_extension("trying"));
            decrypt(&part.0, &tried.0, secret)?;
            if store::size(&tried.0)? != holds {
                return Err(Error::broken("the copy, restored, holds something else than what was copied"));
            }
        }
        fs::rename(&part.0, &made)?;
        let size = fs::metadata(&made)?.len() / 1_000_000;
        if !self.settings.then.is_empty() {
            let file = made.to_string_lossy();
            let then: Vec<String> =
                self.settings.then.iter().map(|word| word.replace("{file}", &file)).collect();
            command::run(&brain.root(), &then, "", Duration::from_secs(3_600))?;
        }
        let gone = self.drop_oldest()?;
        let tried = if self.try_with.is_some() { "restored to try it" } else { "checked" };
        Ok(format!("{} items in {size} MB, {tried}; {gone} old ones removed", holds.0))
    }
}

impl Copy {
    /// Removes the oldest copies of our own naming beyond those that are kept.
    fn drop_oldest(&self) -> Result<usize> {
        let mut ours: Vec<PathBuf> = Vec::new();
        for entry in fs::read_dir(&self.folder)? {
            let path = entry?.path();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            // The day is in the name, so the order of names is that of time.
            if name.starts_with("fabula-") && name.ends_with(ENDING) {
                ours.push(path);
            }
        }
        ours.sort();
        let gone = ours.len().saturating_sub(self.settings.keep);
        for path in &ours[..gone] {
            fs::remove_file(path)?;
        }
        Ok(gone)
    }
}

fn sound(path: &Path) -> Result<()> {
    let problems = store::problems(path)?;
    if problems.is_empty() {
        return Ok(());
    }
    Err(Error::broken(format!("the database is damaged: {}", problems.join("; "))))
}

fn encrypt(from: &Path, to: &Path, key: &str) -> Result<()> {
    let recipient = recipient(key)?;
    let wrong = |error: age::EncryptError| Error::broken(format!("the copy could not be encrypted: {error}"));
    let encryptor =
        Encryptor::with_recipients(std::iter::once(&recipient as &dyn Recipient)).map_err(wrong)?;
    let file = store::create(to)?;
    let sealed = encryptor.wrap_output(BufWriter::new(file))?;
    let mut packed = zstd::Encoder::new(sealed, 6)?;
    io::copy(&mut BufReader::new(File::open(from)?), &mut packed)?;
    let mut file = packed.finish()?.finish()?;
    file.flush()?;
    file.get_ref().sync_all()?;
    Ok(())
}

fn decrypt(from: &Path, to: &Path, secret: &str) -> Result<()> {
    let identity = identity(secret)?;
    let wrong = |error: age::DecryptError| {
        Error::refused(format!("{} cannot be opened with this key: {error}", from.display()))
    };
    let sealed = Decryptor::new_buffered(BufReader::new(File::open(from)?)).map_err(wrong)?;
    let opened = sealed.decrypt(std::iter::once(&identity as &dyn Identity)).map_err(wrong)?;
    // Left by a run that was killed, or put there by someone who waits for what we write.
    let _ = fs::remove_file(to);
    let mut file = store::create(to)?;
    zstd::stream::copy_decode(opened, &mut file)?;
    file.sync_all()?;
    Ok(())
}

/// Opens a copy with the secret key in `key` and puts the database at `to`, where nothing may be yet. Says how many items and
/// revisions it holds. Without `to` it only shows that the copy is whole.
pub fn restore(file: &Path, key: &Path, to: Option<&Path>) -> Result<(i64, i64)> {
    let secret = fs::read_to_string(key)
        .map_err(|error| Error::refused(format!("{} cannot be read: {error}", key.display())))?;
    if let Some(to) = to.filter(|to| to.exists()) {
        return Err(Error::refused(format!("{} is there already; move it away first", to.display())));
    }
    // They are of the database that was there before, and would be taken for this one's.
    if let Some(left) = to.map(store::beside).into_iter().flatten().find(|left| left.exists()) {
        let what = format!("{} is left of another database; move it away with that one", left.display());
        return Err(Error::refused(what));
    }
    let beside = to.map_or_else(|| std::env::temp_dir().join("fabula"), Path::to_owned);
    let part = Passing(beside.with_extension(format!("restoring-{}", std::process::id())));
    decrypt(file, &part.0, &secret)?;
    sound(&part.0)?;
    let holds = store::size(&part.0)?;
    if let Some(to) = to {
        // One that was taken back after the copy was made would open again.
        revoke_all_keys(&Connection::open(&part.0)?)?;
        fs::rename(&part.0, to)?;
    }
    Ok(holds)
}
