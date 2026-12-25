//! A newer Fabula opens what an older one wrote.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

use fabula_core::{Clock, Store, store};
use rusqlite::Connection;

/// A database as the first version left it, with one item that waits and one that is done.
fn first_version(path: &std::path::Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(include_str!("../src/schema.sql")).unwrap();
    db.execute_batch(
        "create table meta (key text primary key, value text not null) strict, without rowid;
         insert into meta values ('schema.kernel', '1');
         insert into raw values ('h', 1, x'00');
         insert into item (id, source, stream, external_id, rev, readers, first_seen_at, changed_at)
             values ('item_a', 's', 'x', 'a', 1, '\"as_configured\"', '2026-01-01T00:00:00Z', '2026-01-03T00:00:00Z'),
                    ('item_b', 's', 'x', 'b', 1, '\"as_configured\"', '2026-01-01T00:00:00Z', '2026-01-02T00:00:00Z');
         insert into revision values ('item_a', 1, 'h', null, '2026-01-01T00:00:00Z'), ('item_b', 1, 'h', null, '2026-01-01T00:00:00Z');
         insert into step_state (step, item_id, rev, made_with, state, due_at, at)
             values ('parse', 'item_a', 1, '', 'waiting', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
                    ('parse', 'item_b', 1, 'v', 'done', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');",
    )
    .unwrap();
}

#[test]
fn an_old_database_is_copied_first_and_then_goes_on() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("fabula.db");
    first_version(&path);
    let held = Store::open(&path, Clock::default()).unwrap();
    let sql = "select newest from step_state where item_id = 'item_a'";
    let newest: String = held.read(|db| Ok(db.query_row(sql, [], |row| row.get(0))?)).unwrap();
    assert_eq!(newest, "2026-01-03T00:00:00Z");
    drop(held);
    assert_eq!(store::size(&path).unwrap(), (2, 2));

    let copies = || {
        let files = std::fs::read_dir(folder.path()).unwrap().map(|entry| entry.unwrap().path());
        files.filter(|path| path.to_string_lossy().contains(".before-kernel-")).collect::<Vec<_>>()
    };
    assert_eq!(copies().len(), 1);
    assert_eq!(store::size(&copies()[0]).unwrap(), (2, 2));
    let old = Connection::open(&copies()[0]).unwrap();
    assert!(old.prepare(sql).is_err(), "the copy is as it was before");
    Store::open(&path, Clock::default()).unwrap();
    assert_eq!(copies().len(), 1, "a start that changes nothing copies nothing");
}

#[test]
fn a_new_database_is_not_copied() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("fabula.db");
    drop(Store::open(&path, Clock::default()).unwrap());
    drop(Store::open(&path, Clock::default()).unwrap());
    let names = std::fs::read_dir(folder.path()).unwrap().map(|entry| entry.unwrap().file_name());
    assert!(names.into_iter().all(|name| !name.to_string_lossy().contains("before")));
}

#[test]
fn the_file_beside_the_database_shrinks_again_after_a_long_question() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("fabula.db");
    let held = Store::open(&path, Clock::default()).unwrap();
    let write = |name: &str, megabytes: u32| {
        let sql = "insert or replace into raw (hash, size, zstd) values (?1, 1, zeroblob(?2 * 1048576))";
        held.write(|tx| Ok(tx.execute(sql, (name, megabytes))?)).unwrap();
    };
    let [beside, _] = store::beside(&path);
    let megabytes = || std::fs::metadata(&beside).unwrap().len() >> 20;

    let question = Connection::open(&path).unwrap();
    question.execute_batch("begin; select count(*) from raw;").unwrap();
    for part in 0..5 {
        write(&format!("part {part}"), 30);
    }
    assert!(megabytes() >= 150, "{} MB", megabytes());
    question.execute_batch("commit").unwrap();
    for name in ["a", "b", "c"] {
        write(name, 0);
    }
    assert!(megabytes() <= 64, "{} MB", megabytes());
}
