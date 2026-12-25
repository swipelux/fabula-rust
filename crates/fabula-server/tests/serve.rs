//! The tools as a client meets them, over HTTP and MCP.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

use std::fs;
use std::sync::Arc;

use fabula_core::{Brain, Clock, Config, Stop, Who, make_key};
use serde_json::{Value, json};
use tokio::sync::oneshot;

const CONFIG: &str = r#"
[company]
name = "Acme"
domains = ["acme.test"]
[people.ann]
email = "ann@acme.test"
audiences = ["owners"]
[people.ben]
email = "ben@acme.test"
[sources.open]
adapter = "folder"
audience = "everyone"
config = { path = "open" }
[sources.board]
adapter = "folder"
audience = "owners"
config = { path = "board" }
"#;

struct Served {
    url: String,
    ann: String,
    ben: String,
    _stop: oneshot::Sender<()>,
    runtime: Option<tokio::runtime::Runtime>,
    _folder: tempfile::TempDir,
}

impl Drop for Served {
    /// Without waiting for questions that are still worked on.
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

fn serve() -> Served {
    serve_with("")
}

fn serve_with(more: &str) -> Served {
    let folder = tempfile::tempdir().unwrap();
    for (place, text) in
        [("open/a.md", "# Lunch\n\nSoup on Monday."), ("board/b.md", "# Sale\n\nWe sell on Monday.")]
    {
        fs::create_dir_all(folder.path().join(place).parent().unwrap()).unwrap();
        fs::write(folder.path().join(place), text).unwrap();
    }
    let config = Config::parse(&format!("{CONFIG}{more}"), folder.path()).unwrap();
    let brain = Arc::new(Brain::open(config, &fabula_modules::all(), Clock::default()).unwrap());
    for source in ["open", "board"] {
        brain.collect(source, false, false, &Stop::default()).unwrap();
    }
    brain.work(&Stop::default()).unwrap();
    let key = |name: &str| {
        let who = Who::named(&brain.config, name).unwrap();
        brain.store.write(|tx| make_key(tx, &brain.store.clock, &who)).unwrap()
    };
    let (ann, ben) = (key("ann"), key("ben"));
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (stop, stopped) = oneshot::channel();
    runtime.spawn(fabula_server::serve(brain, listener, async {
        let _ = stopped.await;
    }));
    Served { url, ann, ben, _stop: stop, runtime: Some(runtime), _folder: folder }
}

fn post(url: &str, key: Option<&str>, headers: &[(&str, &str)], body: &Value) -> (u16, String) {
    let agent = ureq::Agent::config_builder().http_status_as_error(false).build().new_agent();
    let mut call = agent.post(url);
    if let Some(key) = key {
        call = call.header("authorization", format!("Bearer {key}"));
    }
    for (name, value) in headers {
        call = call.header(*name, *value);
    }
    let mut answer = call.send_json(body).unwrap();
    (answer.status().as_u16(), answer.body_mut().read_to_string().unwrap())
}

#[test]
fn a_key_opens_what_its_holder_may_read_and_no_key_opens_nothing() {
    let served = serve();
    let search = format!("{}/tools/search", served.url);
    let words = json!({ "words": "monday" });
    let titles = |key: &str| {
        let (status, body) = post(&search, Some(key), &[], &words);
        assert_eq!(status, 200, "{body}");
        serde_json::from_str::<Value>(&body).unwrap()["result"].as_array().unwrap().len()
    };
    assert_eq!((titles(&served.ann), titles(&served.ben)), (2, 1));
    for key in [None, Some("fab_wrong"), Some("")] {
        assert_eq!(post(&search, key, &[], &words).0, 401);
    }
    let query = format!("{}/tools/query", served.url);
    let (status, body) = post(&query, Some(&served.ben), &[], &json!({ "sql": "select * from raw" }));
    assert_eq!(status, 400);
    assert!(body.contains("only the views"), "{body}");
}

const MCP: &[(&str, &str)] = &[("accept", "application/json, text/event-stream")];

#[test]
fn an_mcp_client_lists_the_tools_and_calls_one_as_itself() {
    let served = serve();
    let url = format!("{}/mcp", served.url);
    let start = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } } });
    let (status, body) = post(&url, Some(&served.ben), MCP, &start);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("What the company knows"), "{body}");
    let mut headers = MCP.to_vec();
    headers.push(("mcp-protocol-version", "2025-06-18"));
    let list = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
    let (_, body) = post(&url, Some(&served.ben), &headers, &list);
    let listed: Value = serde_json::from_str(&body).unwrap();
    let tools = listed["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools.iter().map(|tool| tool["name"].clone()).collect();
    assert!(names.contains(&json!("search")) && !names.contains(&json!("tasks")), "{names:?}");
    let call = json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                       "params": { "name": "search", "arguments": { "words": "monday" } } });
    let (_, body) = post(&url, Some(&served.ben), &headers, &call);
    assert!(body.contains("Soup") && !body.contains("We sell"), "{body}");
    assert_eq!(post(&url, None, &headers, &call).0, 401);
}

#[test]
fn a_page_of_another_site_cannot_reach_it_by_a_name_of_its_own() {
    let served = serve();
    let mut headers = MCP.to_vec();
    headers.push(("host", "evil.example"));
    let list = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
    assert_eq!(post(&format!("{}/mcp", served.url), Some(&served.ben), &headers, &list).0, 403);
}

struct Got {
    status: u16,
    headers: ureq::http::HeaderMap,
    text: String,
}

fn get(url: &str) -> Got {
    let agent = ureq::Agent::config_builder().http_status_as_error(false).build().new_agent();
    let mut answer = agent.get(url).call().unwrap();
    let text = answer.body_mut().read_to_string().unwrap();
    Got { status: answer.status().as_u16(), headers: answer.headers().clone(), text }
}

const PAGE: [&str; 4] = ["/", "/page.css", "/page.js", "/words.js"];

#[test]
fn the_page_comes_without_a_key_and_holds_nothing_and_may_do_nothing_but_ask_here() {
    let served = serve();
    for path in PAGE {
        let got = get(&format!("{}{path}", served.url));
        assert_eq!(got.status, 200, "{path}");
        for held in ["Acme", "ann", "Lunch", "Monday"] {
            assert!(
                !got.text.split(|c: char| !c.is_alphanumeric()).any(|word| word == held),
                "{path}: {held}"
            );
        }
        let rules = got.headers["content-security-policy"].to_str().unwrap();
        for rule in
            ["default-src 'none'", "script-src 'self'", "connect-src 'self'", "frame-ancestors 'none'"]
        {
            assert!(rules.contains(rule), "{path}: {rules}");
        }
        assert!(!rules.contains("unsafe") && got.headers["x-content-type-options"] == "nosniff", "{path}");
    }
    assert_eq!(get(&format!("{}/tools", served.url)).status, 401);
    assert_eq!(get(&format!("{}/fabula.db", served.url)).status, 404);
    assert_eq!(post(&served.url, None, &[], &json!({})).0, 404);
}

#[test]
fn the_page_puts_nothing_in_as_html_and_loads_nothing_from_elsewhere() {
    let served = serve();
    for path in PAGE {
        let text = get(&format!("{}{path}", served.url)).text;
        for way in [
            "innerHTML",
            "outerHTML",
            "insertAdjacentHTML",
            "document.write",
            "eval(",
            "Function(",
            "srcdoc",
            "src=\"http",
            "href=\"http",
            "from \"http",
            "import(",
            "@import",
            "url(",
        ] {
            assert!(!text.contains(way), "{path} has {way}");
        }
    }
}

#[test]
fn a_page_that_is_off_is_not_there() {
    let served = serve_with("[modules]\nweb = false\n");
    for path in PAGE {
        assert_eq!(get(&format!("{}{path}", served.url)).status, 404);
    }
    assert_eq!(post(&format!("{}/tools/about", served.url), Some(&served.ben), &[], &Value::Null).0, 200);
    // On by default, it must not keep Fabula from starting when what it uses is off.
    let served = serve_with("[modules]\nsearch = false\n");
    assert_eq!(get(&served.url).status, 200);
}

#[test]
fn whoever_reads_is_told_as_whom() {
    let served = serve();
    let (_, body) = post(&format!("{}/tools/about", served.url), Some(&served.ben), &[], &json!({}));
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["result"]["you"], "ben");
}

#[test]
fn who_asks_for_too_much_waits_alone() {
    let served = serve();
    // Each of these runs until it is stopped, half a minute later. There are places for sixteen.
    let endless =
        "with recursive n (i) as (select 1 union all select i + 1 from n) select count(*) as many from n";
    let url = format!("{}/tools/query", served.url);
    std::thread::scope(|scope| {
        for _ in 0..16 {
            scope.spawn(|| {
                let agent = ureq::Agent::config_builder()
                    .timeout_global(Some(std::time::Duration::from_secs(4)))
                    .build()
                    .new_agent();
                let key = format!("Bearer {}", served.ben);
                let _ = agent.post(&url).header("authorization", key).send_json(json!({ "sql": endless }));
            });
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        let began = std::time::Instant::now();
        let (status, _) = post(
            &format!("{}/tools/search", served.url),
            Some(&served.ann),
            &[],
            &json!({ "words": "monday" }),
        );
        assert_eq!(status, 200);
        assert!(began.elapsed().as_secs() < 3, "{:?}", began.elapsed());
    });
}
