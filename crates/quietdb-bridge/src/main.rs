//! Development-only HTTP bridge: serves the same command API as the desktop
//! app at `POST /api/<command>` so the UI can run in a regular browser (for
//! fast iteration and browser-driven end-to-end checks). It binds to
//! 127.0.0.1 only and keeps its own data directory and Keychain service, so
//! it never touches the app's saved connections.
//!
//! Usage: quietdb-bridge [port] [data-dir]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::post;
use quietdb_core::App;
use quietdb_core::store::Keychain;
use serde_json::Value;

async fn call(
    State(app): State<Arc<App>>,
    Path(cmd): Path<String>,
    body: Option<Json<Value>>,
) -> (StatusCode, Json<Value>) {
    let args = body.map(|Json(v)| v).unwrap_or(Value::Null);
    let args = if args.is_null() {
        Value::Object(Default::default())
    } else {
        args
    };
    match app.dispatch(&cmd, args).await {
        Ok(v) => (StatusCode::OK, Json(v)),
        Err(e) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::to_value(e).unwrap_or(Value::Null)),
        ),
    }
}

#[tokio::main]
async fn main() {
    let mut argv = std::env::args().skip(1);
    let port: u16 = argv.next().and_then(|p| p.parse().ok()).unwrap_or(1421);
    let dir = argv
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("quietdb-bridge"));
    std::fs::create_dir_all(&dir).expect("create data dir");
    let app = Arc::new(App::new(&dir, Arc::new(Keychain::new("dev.quietdb.bridge"))));
    let router = axum::Router::new().route("/api/{cmd}", post(call)).with_state(app);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr).await.expect("bind");
    eprintln!("quietdb-bridge listening on http://{addr} (data: {})", dir.display());
    axum::serve(listener, router).await.expect("serve");
}
