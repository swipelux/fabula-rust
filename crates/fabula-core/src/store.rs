//! The one database file. One connection writes; reads run beside it.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use rusqlite::functions::{Context, FunctionFlags};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior};

use crate::{Clock, Error, Result};

const KERNEL: &[&str] = &[
    include_str!("schema.sql"),
    include_str!("schema_2.sql"),
    include_str!("schema_3.sql"),
    include_str!("schema_4.sql"),
    include_str!("schema_5.sql"),
    include_str!("schema_6.sql"),
    include_str!("schema_7.sql"),
    include_str!("schema_8.sql"),
];

/// Everything Fabula holds. What it gives is not filtered: a reader gets a [`crate::Reader`] instead.
pub struct Store {
    path: PathBuf,
    /// Set once the file was copied because its tables are about to change.
    copied: Mutex<bool>,
    writer: Mutex<Connection>,
    idle: Mutex<Vec<Connection>>,
    pub clock: Clock,
}

impl Drop for Store {
    /// The writer goes last: then SQLite brings all that lies in its journal into the one file and removes the journal. A reader that is
    /// still open would keep it from doing so, and the file alone would hold next to nothing.
    fn drop(&mut self) {
        self.idle.get_mut().unwrap_or_else(PoisonError::into_inner).clear();
    }
}

/// What SQLite keeps beside a database while it is open, or after it was not closed.
pub fn beside(path: &Path) -> [PathBuf; 2] {
    ["-wal", "-shm"].map(|end| {
        let mut name = path.as_os_str().to_owned();
        name.push(end);
        name.into()
    })
}

/// What the file beside the database comes back to once nothing reads the old state any more.
const LARGEST_WAL: i64 = 64 * 1024 * 1024;

/// SQLite's own `lower` and `upper` change only the letters A to Z, so a name in another script would be found by nobody who writes it
/// in small letters. These change the letters of every script, as `str::to_lowercase` does to what is looked for.
fn any_script(connection: &Connection) -> rusqlite::Result<()> {
    let flags =
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC | FunctionFlags::SQLITE_INNOCUOUS;
    connection
        .create_scalar_function("lower", 1, flags, |given| Ok(text(given)?.map(|it| it.to_lowercase())))?;
    connection.create_scalar_function("upper", 1, flags, |given| Ok(text(given)?.map(|it| it.to_uppercase())))
}

/// The first argument as text, as SQLite's own functions take it.
fn text(given: &Context<'_>) -> rusqlite::Result<Option<String>> {
    Ok(match given.get_raw(0) {
        ValueRef::Null => None,
        ValueRef::Integer(number) => Some(number.to_string()),
        ValueRef::Real(number) => Some(format!("{number:?}")),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
    })
}

impl Store {
    pub fn open(path: &Path, clock: Clock) -> Result<Self> {
        // A new one is made here and not by SQLite, which lets everyone open it. Most times it is there.
        let _ = create(path);
        let writer = Connection::open(path)?;
        restrict(path)?;
        writer.busy_timeout(Duration::from_secs(10))?;
        writer.pragma_update(None, "journal_mode", "wal")?;
        writer.pragma_update(None, "synchronous", "normal")?;
        writer.pragma_update(None, "foreign_keys", true)?;
        writer.pragma_update(None, "temp_store", "memory")?;
        // Kibibytes: the indexes of a hundred thousand items stay in memory while they are written.
        writer.pragma_update(None, "cache_size", -64_000)?;
        // Pages: ids are spread over the whole file, so writing back rarely saves writing the same page many times.
        writer.pragma_update(None, "wal_autocheckpoint", 16_000)?;
        // Bytes. A long question keeps the file beside the database from being taken up again, so it grows meanwhile, and SQLite would
        // leave it as large as it once was.
        writer.pragma_update(None, "journal_size_limit", LARGEST_WAL)?;
        let store = Self {
            path: path.to_owned(),
            copied: Mutex::new(false),
            writer: Mutex::new(writer),
            idle: Mutex::default(),
            clock,
        };
        store.write(|tx| {
            Ok(tx.execute_batch(
                "create table if not exists meta (key text primary key, value text not null) strict, without rowid",
            )?)
        })?;
        store.migrate("kernel", KERNEL)?;
        Ok(store)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Runs `work` in one transaction: all of it is kept, or none.
    pub fn write<T>(&self, work: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let made = work(&tx)?;
        tx.commit()?;
        Ok(made)
    }

    /// Lets SQLite count its tables again where they have grown, so that it goes on choosing the right index.
    pub fn tidy(&self) -> Result<()> {
        let writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(writer.execute_batch("pragma analysis_limit = 1000; pragma optimize = 0x10002")?)
    }

    /// Reads without waiting for the writer. Unfiltered: for the pipeline and the operator, never for a reader's answer.
    pub fn read<T>(&self, work: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner).pop();
        let connection = match idle {
            Some(connection) => connection,
            None => self.connect()?,
        };
        let made = work(&connection);
        self.idle.lock().unwrap_or_else(PoisonError::into_inner).push(connection);
        made
    }

    /// A new read-only connection.
    pub(crate) fn connect(&self) -> Result<Connection> {
        let connection = Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(Duration::from_secs(10))?;
        // A reader is new for each question and has no pages of its own yet: it reads those the system holds, uncopied.
        connection.pragma_update(None, "mmap_size", 1_i64 << 32)?;
        any_script(&connection)?;
        Ok(connection)
    }

    /// Applies what `owner` has added to its list since the last time. A list only grows: an applied entry never changes.
    pub fn migrate(&self, owner: &str, list: &[&str]) -> Result<()> {
        self.copy_before_change(owner, list)?;
        self.write(|tx| {
            let key = format!("schema.{owner}");
            let done = get(tx, &key)?.map_or(Ok(0), |held| held.parse::<usize>());
            let done = done.map_err(|_| Error::broken(format!("meta {key} is not a number")))?;
            if done > list.len() {
                return Err(Error::broken(format!(
                    "this database was written by a newer Fabula ({owner}: {done} changes, this one knows {})",
                    list.len()
                )));
            }
            for sql in &list[done..] {
                tx.execute_batch(sql)?;
            }
            set(tx, &key, &list.len().to_string())
        })
    }

    /// Before tables that hold something are changed, the whole file is copied beside itself, once.
    fn copy_before_change(&self, owner: &str, list: &[&str]) -> Result<()> {
        let held = self.read(|db| get(db, &format!("schema.{owner}")))?;
        let done = held.and_then(|held| held.parse::<usize>().ok()).unwrap_or_default();
        let mut copied = self.copied.lock().unwrap_or_else(PoisonError::into_inner);
        if done == 0 || done >= list.len() || *copied {
            return Ok(());
        }
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let copy = self.path.with_file_name(format!("{name}.before-{owner}-{}", list.len()));
        // One that is there is from a start that did not get to its end: it is the older, and so the better.
        if !copy.exists() {
            tracing::info!(copy = %copy.display(), "the tables change with this version; the database is copied first");
            self.copy_to(&copy)?;
        }
        *copied = true;
        Ok(())
    }

    /// Writes a whole copy of the database into a new file, while everything else goes on.
    pub fn copy_to(&self, path: &Path) -> Result<()> {
        let part = path.with_extension("part");
        if part.exists() {
            std::fs::remove_file(&part)?;
        }
        create(&part)?;
        self.connect()?.execute("vacuum into ?1", [part.to_string_lossy()])?;
        std::fs::rename(&part, path)?;
        Ok(())
    }
}

/// What is wrong inside a database file. Nothing is well.
pub fn problems(path: &Path) -> Result<Vec<String>> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut statement = connection.prepare("pragma integrity_check(5)")?;
    let found = statement.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    let mut found: Vec<String> = found.into_iter().filter(|line| line != "ok").collect();
    let mut statement = connection.prepare("select count(*) from pragma_foreign_key_check")?;
    let stray: i64 = statement.query_row([], |row| row.get(0))?;
    if stray > 0 {
        found.push(format!("{stray} rows name something that is not there"));
    }
    Ok(found)
}

/// Items and revisions in a database file: what a copy must hold as well.
pub fn size(path: &Path) -> Result<(i64, i64)> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let sql = "select (select count(*) from item), (select count(*) from revision)";
    Ok(connection.query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?)))?)
}

/// Reads a small setting that has no table of its own.
pub fn get(connection: &Connection, key: &str) -> Result<Option<String>> {
    Ok(connection.query_row("select value from meta where key = ?1", [key], |row| row.get(0)).optional()?)
}

pub fn set(tx: &Transaction<'_>, key: &str, value: &str) -> Result<()> {
    tx.execute(
        "insert into meta (key, value) values (?1, ?2) on conflict (key) do update set value = excluded.value",
        [key, value],
    )?;
    Ok(())
}

/// Makes a new, empty file that only its owner may open. It is so from the first moment: whoever opens a file before it is closed to
/// them reads on afterwards. Nothing may be there yet, as someone may hold that open too.
pub fn create(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    Ok(options.open(path)?)
}

/// The file holds the company's mail: only its owner may open it.
#[cfg(unix)]
pub fn restrict(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(not(unix))]
pub fn restrict(_: &Path) -> Result<()> {
    Ok(())
}
