//! Numbers of a website: counts by day, in a list that goes back only so far.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use bench::Bench;
use fabula_core::Stop;
use fabula_testkit::{FakeApi, Told};
use serde_json::json;

/// Numbers by day go back only so far. A day that is older than the list is kept, and one that changed is told anew.
#[test]
fn a_list_that_goes_back_only_so_far_deletes_nothing() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (seen, turn) = (asked.clone(), AtomicUsize::new(0));
    let api = FakeApi::start(move |ask| {
        seen.lock().unwrap().push((ask.path.clone(), ask.body.clone()));
        let first = turn.fetch_add(1, Ordering::SeqCst) == 0;
        let day =
            |day: &str, views: u32| json!([day, "www.acme.test", "$direct", "-", "-", "-", 1, 1, views]);
        let rows = if first {
            [day("2026-01-01", 3), day("2026-01-02", 5)]
        } else {
            [day("2026-01-02", 6), day("2026-01-03", 1)]
        };
        Told::json(&json!({ "columns": ["day"], "results": rows }))
    });
    let bench = Bench::new(&format!(
        "[sources.site]\nadapter = 'http'\naudience = 'everyone'\nsecrets = {{ token = 'env:HOME' }}\n\
         config = {{ recipe = 'posthog', vars = {{ project = '7', host = '{}' }} }}\n",
        api.url
    ));
    for _ in 0..2 {
        bench.brain.collect("site", true, false, &Stop::default()).unwrap();
        bench.brain.work(&Stop::default()).unwrap();
    }
    let rows = bench.rows("ben", "select substr(at, 1, 10) as day, fields ->> 'views' as views from items where source = 'site' and gone_at is null order by 1");
    let day = |day: &str, views: u32| json!({ "day": day, "views": views });
    assert_eq!(rows, [day("2026-01-01", 3), day("2026-01-02", 6), day("2026-01-03", 1)]);
    let (path, body) = asked.lock().unwrap()[0].clone();
    assert_eq!(path, "/api/projects/7/query/");
    assert!(body.contains("HogQLQuery") && !body.contains("{today"), "{body}");
}
