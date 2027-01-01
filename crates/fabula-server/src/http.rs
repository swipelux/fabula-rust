use std::future::Future;
use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::http::{Method, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use fabula_core::{Brain, SIGNED_IN, Who, by_key};
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde_json::{Value, json};
use tokio::net::TcpListener;

use crate::mcp::Mcp;
use crate::sign_in::{self, SignIn};
use crate::{Desk, NoAnswer};

/// What a browser may do with the page: run and show only what came from here, send nothing elsewhere, and turn no text into HTML.
/// So words from a mail that got past the page itself could still neither run nor take the reader's key away.
const RULES: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src data:; \
     base-uri 'none'; form-action 'none'; frame-ancestors 'none'; require-trusted-types-for 'script'; trusted-types 'none'";

/// Serves the tools at `/mcp` for MCP clients and at `/tools` as plain JSON, until `until` ends. Every such request carries a key:
/// `Authorization: Bearer fab_…`, or comes from the page in a browser in which somebody signed in. `/health`, the files of the page and the ways to sign in
/// need none, as they hold nothing.
pub async fn serve(
    brain: Arc<Brain>,
    listener: TcpListener,
    until: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let hosts = brain.config.server.hosts.clone();
    let sign_in = SignIn::new(&brain).map_err(std::io::Error::other)?;
    let desk = Desk { sign_in: Arc::new(sign_in), ..Desk::new(brain) };
    let mut config =
        StreamableHttpServerConfig::default().with_legacy_session_mode(false).with_json_response(true);
    if !hosts.is_empty() {
        config = config.with_allowed_hosts(hosts);
    }
    let for_mcp = desk.clone();
    let mcp = StreamableHttpService::new(
        move || Ok(Mcp::new(for_mcp.clone(), None)),
        Arc::new(NeverSessionManager::default()),
        config,
    );
    let app = Router::new()
        .route_service("/mcp", mcp)
        .route("/tools", get(tools))
        .route("/tools/{name}", post(call))
        .layer(middleware::from_fn_with_state(desk.clone(), identify))
        .route("/health", get(|| async { "ok" }))
        .route("/ways", get(sign_in::ways))
        .route("/sign-in", get(sign_in::begin))
        .route("/signed-in", get(sign_in::end))
        .route("/sign-out", post(sign_in::out))
        .fallback(file)
        .with_state(desk);
    axum::serve(listener, app).with_graceful_shutdown(until).await
}

/// Finds out who asks. A key nobody holds gets no further, and is not told apart from none.
async fn identify(State(desk): State<Desk>, mut request: Request, next: Next) -> Response {
    let key = request.headers().get(header::AUTHORIZATION).and_then(|value| value.to_str().ok());
    let key = key.and_then(|value| value.strip_prefix("Bearer ")).map(|key| key.trim().to_owned());
    // A browser's own key comes as its cookie, and only from our page.
    let key = key.filter(|key| !key.starts_with(SIGNED_IN));
    let key = key.or_else(|| (*desk.sign_in).as_ref()?.key(request.headers()));
    let brain = desk.brain.clone();
    let found = tokio::task::spawn_blocking(move || {
        let key = key?;
        brain.store.read(|db| by_key(db, &brain.config, &brain.store.clock, &key)).ok()?
    });
    match found.await {
        Ok(Some(who)) => {
            request.extensions_mut().insert::<Who>(who);
            next.run(request).await
        }
        _ => told(StatusCode::UNAUTHORIZED, "send a key: Authorization: Bearer fab_…"),
    }
}

/// The page and what belongs to it, if a module gives one.
async fn file(State(desk): State<Desk>, method: Method, address: Uri) -> Response {
    let found = desk.brain.registry.web_files.iter().find(|file| file.path == address.path());
    let Some(file) = found.filter(|_| matches!(method, Method::GET | Method::HEAD)) else {
        return told(StatusCode::NOT_FOUND, "nothing is here; the tools are at /mcp and /tools");
    };
    let headers = [
        (header::CONTENT_TYPE, file.kind),
        (header::CONTENT_SECURITY_POLICY, RULES),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        // After an upgrade the old page would ask the new tools.
        (header::CACHE_CONTROL, "no-cache"),
    ];
    (headers, file.text).into_response()
}

fn told(status: StatusCode, words: &str) -> Response {
    (status, Json(json!({ "error": words }))).into_response()
}

async fn tools(State(desk): State<Desk>) -> Json<Value> {
    let tools = desk.brain.registry.tools.iter();
    let tools = tools.map(|tool| {
        json!({ "name": tool.name, "about": tool.about, "arguments": tool.arguments, "writes": tool.writes })
    });
    Json(tools.collect())
}

async fn call(
    State(desk): State<Desk>,
    Extension(who): Extension<Who>,
    Path(name): Path<String>,
    body: Option<Json<Value>>,
) -> Response {
    match desk.call(who, name, body.map_or(Value::Null, |Json(body)| body)).await {
        Ok(answer) => Json(answer).into_response(),
        Err(why @ NoAnswer::Refused(_)) => told(StatusCode::BAD_REQUEST, why.words()),
        Err(why @ NoAnswer::Broken) => told(StatusCode::INTERNAL_SERVER_ERROR, why.words()),
    }
}
