//! Nothing is lost, nothing is skipped, and a bad run cannot empty a source.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod common;

use common::{Bench, note};
use fabula_core::Stop;
use fabula_core::protocol::{AdapterError, Mode};
use jiff::SignedDuration;

fn revisions(bench: &Bench) -> i64 {
    bench.count("select count(*) from revision")
}

#[test]
fn an_edit_adds_a_revision_and_the_first_one_stays() {
    let bench = Bench::new(&["docs"], "");
    bench.source("docs").put("a", note("Plan", "first words"));
    assert_eq!(bench.take("docs").new, 1);
    bench.source("docs").put("a", note("Plan", "second words"));
    assert_eq!(bench.take("docs").changed, 1);
    assert_eq!(revisions(&bench), 2);
    assert_eq!(bench.count("select count(*) from raw"), 2);
    assert_eq!(bench.count("select count(*) from document where text = 'second words'"), 1);
}

#[test]
fn the_same_content_again_is_no_revision() {
    let bench = Bench::new(&["docs"], "");
    bench.source("docs").put("a", note("Plan", "words"));
    bench.take("docs");
    assert_eq!(bench.take_all("docs").same, 1);
    assert_eq!(revisions(&bench), 1);
}

#[test]
fn a_failed_item_holds_the_cursor_until_it_can_be_read() {
    let bench = Bench::new(&["docs"], "");
    bench.source("docs").put("a", note("A", "words a")).put("b", note("B", "words b")).break_item("a", true);
    assert_eq!(bench.take("docs").failed, 1);
    assert_eq!(bench.titles("ann"), ["B"]);
    bench.source("docs").break_item("a", false);
    bench.take("docs");
    assert_eq!(bench.titles("ann"), ["A", "B"]);
}

#[test]
fn an_item_that_never_reads_does_not_hold_the_rest_back_for_good() {
    let bench = Bench::new(&["docs"], "");
    bench.source("docs").put("a", note("A", "words a")).put("b", note("B", "words b")).break_item("a", true);
    for _ in 0..7 {
        bench.take("docs");
    }
    assert_eq!(bench.source("docs").reads().last(), Some(&Mode::Changes));
    assert_eq!(bench.count("select count(*) from item_failure"), 1, "it stays listed as failed");
}

#[test]
fn a_run_that_breaks_off_keeps_what_it_read_and_goes_on_from_there() {
    let bench = Bench::new(&["docs"], "");
    bench.source("docs").put("a", note("A", "words a")).put("b", note("B", "words b"));
    bench.source("docs").break_off_with(AdapterError::transient("the line dropped"));
    assert!(bench.take("docs").error.is_some());
    assert_eq!(bench.titles("ann"), ["A"]);
    bench.take("docs");
    assert_eq!(bench.titles("ann"), ["A", "B"]);
}

#[test]
fn what_a_full_listing_leaves_out_is_gone_and_stays_stored() {
    let bench = Bench::new(&["docs"], "");
    bench.source("docs").put("a", note("A", "words a")).put("b", note("B", "words b"));
    bench.take("docs");
    bench.source("docs").lose("a");
    assert_eq!(bench.take("docs").gone, 0, "a read of changes cannot tell");
    assert_eq!(bench.take_all("docs").gone, 1);
    assert_eq!(bench.titles("ann"), ["B"]);
    assert_eq!(bench.count("select count(*) from raw"), 2);
}

#[test]
fn a_listing_that_is_not_whole_deletes_nothing() {
    let bench = Bench::new(&["docs"], "");
    bench.source("docs").put("a", note("A", "words a")).put("b", note("B", "words b"));
    bench.take("docs");
    bench.source("docs").lose("a").list_partly(true);
    assert_eq!(bench.take_all("docs").gone, 0);
}

#[test]
fn a_run_cannot_empty_a_source() {
    let bench = Bench::new(&["docs"], "");
    for place in 0..40 {
        bench.source("docs").put(&format!("d{place}"), note(&format!("D{place:02}"), "some words"));
    }
    bench.take("docs");
    for place in 0..40 {
        bench.source("docs").lose(&format!("d{place}"));
    }
    let run = bench.take_all("docs");
    assert_eq!((run.gone, run.doubted), (0, 40));
    assert_eq!(bench.titles("ann").len(), 40);
    let allowed = bench.brain.collect("docs", true, true, &Stop::default()).unwrap();
    assert_eq!(allowed[0].gone, 40);
    assert!(bench.titles("ann").is_empty());
}

#[test]
fn a_deletion_the_source_tells_of_counts_at_once() {
    let bench = Bench::new(&["docs"], "");
    bench.source("docs").put("a", note("A", "words a"));
    bench.take("docs");
    bench.source("docs").delete("a");
    assert_eq!(bench.take("docs").gone, 1);
    assert!(bench.titles("ann").is_empty());
}

#[test]
fn an_item_that_comes_back_shows_again() {
    let bench = Bench::new(&["docs"], "");
    bench.source("docs").put("a", note("A", "words a"));
    bench.take("docs");
    bench.source("docs").delete("a");
    bench.take("docs");
    bench.source("docs").put("a", note("A", "words a"));
    bench.take("docs");
    assert_eq!(bench.titles("ann"), ["A"]);
    assert_eq!(revisions(&bench), 2);
}

#[test]
fn everything_is_listed_again_when_it_is_due_and_when_the_source_is_configured_anew() {
    let bench = Bench::new(&["docs"], "");
    bench.source("docs").put("a", note("A", "words a"));
    bench.take("docs");
    bench.take("docs");
    bench.clock.advance(SignedDuration::from_hours(24 * 8));
    bench.take("docs");
    let bench = bench
        .restart(|config| config.replace("adapter = 'script'", "adapter = 'script'\nconfig = { x = 1 }"));
    bench.take("docs");
    assert_eq!(bench.source("docs").reads(), [Mode::Full, Mode::Changes, Mode::Full, Mode::Full]);
}

#[test]
fn the_scripted_source_keeps_the_contract_itself() {
    let script = fabula_testkit::Script::default();
    script.put("a", note("A", "words a")).put("b", note("B", "words b"));
    let found = fabula_testkit::conformance::problems(&mut || Box::new(script.clone()));
    assert!(found.is_empty(), "{found:?}");
}

/// A week on, when everything is listed again.
fn next_week(bench: &Bench) -> fabula_core::collect::Run {
    bench.clock.advance(SignedDuration::from_hours(8 * 24));
    bench.take("docs")
}

#[test]
fn a_source_that_never_changes_is_listed_again_and_not_fetched() {
    let bench = Bench::new(&["docs"], "");
    let docs = bench.source("docs").name_known();
    docs.put("a", note("A", "words a")).put("b", note("B", "words b"));
    bench.take("docs");
    docs.lose("a");
    let run = next_week(&bench);
    assert_eq!((run.full, run.new, run.changed, run.same, run.gone), (true, 0, 0, 1, 1));
    assert_eq!(bench.titles("ann"), ["B"]);
}

#[test]
fn what_was_gone_and_is_named_again_is_back() {
    let bench = Bench::new(&["docs"], "");
    let docs = bench.source("docs").name_known();
    docs.put("a", note("A", "words a"));
    bench.take("docs");
    bench.brain.store.write(|tx| Ok(tx.execute("update item set gone_at = 'x', shown = 0", [])?)).unwrap();
    assert!(bench.titles("ann").is_empty());
    next_week(&bench);
    assert_eq!(bench.titles("ann"), ["A"]);
}

#[test]
fn what_an_adapter_wrongly_takes_as_known_is_fetched_the_next_time() {
    let bench = Bench::new(&["docs"], "");
    bench.source("docs").name_known().put("a", note("A", "words a"));
    bench.take("docs");
    let forget = "delete from step_state; delete from segment; delete from document; delete from revision; delete from item";
    bench.brain.store.write(|tx| Ok(tx.execute_batch(forget)?)).unwrap();
    assert_eq!(next_week(&bench).failed, 1);
    assert_eq!(bench.take("docs").new, 1);
    assert_eq!(bench.titles("ann"), ["A"]);
}

#[test]
fn a_slow_source_does_not_keep_the_others_waiting() {
    // `big` comes first by its name.
    let config = "[sources.quick]\nadapter = 'script'\naudience = 'everyone'\nevery = '1m'\n";
    let bench = Bench::new(&["big", "quick"], config);
    let stop = Stop::default();
    let read_times = |times: usize| {
        for _ in 0..200 {
            if bench.source("quick").reads().len() >= times {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        false
    };
    std::thread::scope(|scope| {
        let slow = bench.source("big").keep_waiting();
        scope.spawn(|| bench.brain.run(&stop));
        let first = read_times(1);
        bench.clock.advance(SignedDuration::from_mins(2));
        let second = read_times(2);
        drop(slow);
        stop.stop();
        assert!(first && second, "{first} {second}");
    });
}

/// What the end of a run says of when the source is read again.
#[test]
fn what_was_cut_off_goes_on_at_once_and_what_failed_is_tried_again_later_each_time() {
    let bench =
        Bench::new(&["docs"], "[sources.docs]\nadapter = 'script'\naudience = 'everyone'\nevery = '12h'\n");
    bench.take("docs");
    let ran = |stream: &str, state: &str, class: Option<&str>| {
        let now = bench.clock.stamp();
        let sql = "insert into collect_run (source, stream, mode, started_at, finished_at, state, new, changed, same, gone, failed,
                       error_class) values ('docs', ?1, 'full', ?2, ?2, ?3, 0, 0, 0, 0, 0, ?4)";
        bench.brain.store.write(|tx| Ok(tx.execute(sql, (stream, now, state, class))?)).unwrap();
    };
    let list = "insert into stream (source, name) values ('docs', ?1)";
    let due_after = |minutes: i64| {
        let before = !bench.brain.due_sources().unwrap().is_empty();
        bench.clock.advance(SignedDuration::from_mins(minutes));
        (before, !bench.brain.due_sources().unwrap().is_empty())
    };
    assert_eq!(due_after(60), (false, false), "it was read to its end");
    ran("all", "stopped", Some("stopped"));
    assert!(due_after(0).0, "it was cut off");

    // The one that failed is not the last of its streams.
    bench.brain.store.write(|tx| Ok(tx.execute(list, ["more"])?)).unwrap();
    ran("all", "failed", Some("transient"));
    ran("more", "ok", None);
    assert_eq!(due_after(11), (false, true));
    ran("all", "failed", Some("transient"));
    ran("more", "ok", None);
    assert_eq!(due_after(11), (false, false), "it waits longer the second time");
    assert!(due_after(10).1);
    ran("all", "ok", None);
    ran("more", "failed", Some("auth"));
    assert_eq!(due_after(60), (false, false), "a wrong key is not right ten minutes later");

    // Fabula was killed between two streams: one was never read.
    ran("more", "ok", None);
    bench.brain.store.write(|tx| Ok(tx.execute(list, ["third"])?)).unwrap();
    ran("all", "ok", None);
    assert_eq!(due_after(11), (false, true));
}
