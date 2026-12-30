//! A record's field that holds several values at once: each of them gives its label and its stage.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;

use bench::Bench;
use fabula_core::Stop;
use fabula_testkit::{FakeApi, Told};
use serde_json::{Value, json};

const RULES: &str = "
[[visibility.rules]]
when = { source = 'crm' }
audience = 'everyone'
[[visibility.rules]]
when = { label = 'investor' }
audience = 'owners'
[[visibility.rules]]
when = { source = 'calls' }
audience = 'everyone'
[[modules.labels.rules]]
label = 'investor'
source = 'crm'
field = 'kinds'
is = ['investor']
";

const LADDER: &str = "
[[stages]]
id = 'known'
title = 'Known'
when = [{ source = 'crm', field = 'kinds', is = ['CUSTOMER', 'INVESTOR'] }]
[[stages]]
id = 'friend'
title = 'Friend'
when = [{ source = 'crm', field = 'kinds', is = ['FRIEND'] }]
";

fn bench(kinds: &'static str) -> Bench {
    let api = FakeApi::start(move |_| {
        let kinds: Value = serde_json::from_str(kinds).unwrap();
        Told::json(&json!([{ "id": 1, "name": "Fund", "site": "fund.test", "kinds": kinds }]))
    });
    let recipe = format!(
        "base = '{}'\n[[streams]]\nname = 'companies'\npath = '/companies'\n[streams.document]\nchannel = 'crm'\ntitle = '{{name}}'\n\
         fields = {{ kinds = 'kinds' }}\n[[streams.document.parties]]\norganisation = 'name'\ndomain = 'site'\n",
        api.url
    );
    let config = format!("[sources.crm]\nadapter = 'http'\nconfig = {{ recipe = 'ours.toml' }}\n{RULES}");
    let bench = Bench::with_files(&config, &[("ours.toml", &recipe)]);
    fs::create_dir_all(bench.folder.path().join("packs/base")).unwrap();
    fs::write(bench.folder.path().join("packs/base/pack.toml"), LADDER).unwrap();
    let bench = bench.restart(&format!("{config}[modules]\nstages = true\n"));
    bench.brain.collect("crm", false, false, &Stop::default()).unwrap();
    bench.call("calls", "Terms", "Vic Reed: Our terms.");
    bench.take();
    bench
}

#[test]
fn one_of_several_values_gives_the_label_and_closes_what_it_closes() {
    for (kinds, seen) in [
        (r#"["CUSTOMER", "INVESTOR"]"#, 0),
        (r#""investor""#, 0),
        (r#"["CUSTOMER"]"#, 1),
        ("[]", 1),
        ("null", 1),
    ] {
        let bench = bench(kinds);
        let calls = |who: &str| bench.rows(who, "select id from items where source = 'calls'").len();
        assert_eq!((calls("ann"), calls("ben")), (1, seen), "{kinds}");
    }
}

#[test]
fn one_of_several_values_shows_a_stage() {
    let stages = |kinds: &'static str| bench(kinds).rows("ann", "select stage from stage_steps");
    let known = [json!({ "stage": "known" })];
    assert_eq!(stages(r#"["PARTNER", "CUSTOMER", "INVESTOR"]"#), known, "once");
    assert_eq!(stages(r#""CUSTOMER""#), known);
    assert_eq!(stages(r#"["PARTNER"]"#), [Value::Null; 0]);
}
