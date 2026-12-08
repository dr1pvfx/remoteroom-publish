use crate::{catalog, engine};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use subtle::ConstantTimeEq;

pub fn envelope(result: Result<Value>) -> Value {
    match result {
        Ok(value) => json!({"ok":true,"result":value}),
        Err(e) => json!({"ok":false,"error":format!("{e:#}")}),
    }
}
fn ok(id: &Value, value: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":value})
}
fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
fn reply(request: &Value) -> Option<Value> {
    let id = request.get("id")?;
    let params = &request["params"];
    Some(match request["method"].as_str() {
        Some("initialize") => {
            let version = params["protocolVersion"]
                .as_str()
                .filter(|s| ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"].contains(s))
                .unwrap_or("2025-11-25");
            ok(
                id,
                json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"remoteroom-publish","version":env!("CARGO_PKG_VERSION")},"instructions":"Use inspect, prepare, preflight and publish_prepared for reviewed dailies. Publish only after explicit shot, task or overwrite decisions."}),
            )
        }
        Some("ping") => ok(id, json!({})),
        Some("tools/list") => ok(id, json!({"tools":catalog::tools()})),
        Some("tools/call") => {
            let op = params["name"].as_str().unwrap_or("");
            if !catalog::OPS.iter().any(|(name, ..)| *name == op) {
                return Some(error(id, -32602, "Unknown tool"));
            }
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match engine::run(op, &args) {
                Ok(result) => ok(
                    id,
                    json!({"content":[{"type":"text","text":result.to_string()}],"structuredContent":result}),
                ),
                Err(e) => ok(
                    id,
                    json!({"content":[{"type":"text","text":format!("{e:#}")}],"isError":true}),
                ),
            }
        }
        _ => error(id, -32601, "Method not found"),
    })
}
pub fn mcp() -> Result<()> {
    let output = Arc::new(Mutex::new(std::io::stdout()));
    let active = Arc::new(AtomicUsize::new(0));
    let emit = |out: &Mutex<std::io::Stdout>, msg: Value| {
        if let Ok(mut lock) = out.lock() {
            let _ = writeln!(lock, "{msg}");
            let _ = lock.flush();
        }
    };
    std::thread::scope(|scope| -> Result<()> {
        let mut input = std::io::stdin().lock();
        let mut line = Vec::new();
        loop {
            line.clear();
            if std::io::Read::take(&mut input, 1_048_577).read_until(b'\n', &mut line)? == 0 {
                break;
            }
            ensure!(line.len() <= 1_048_576, "MCP request exceeds 1 MiB");
            let msg: Value = match serde_json::from_slice(&line) {
                Ok(v) => v,
                Err(_) => {
                    emit(&output, error(&Value::Null, -32700, "Invalid JSON"));
                    continue;
                }
            };
            if msg.get("id").is_none() {
                continue;
            }
            if msg["method"] != "tools/call" {
                if let Some(value) = reply(&msg) {
                    emit(&output, value);
                }
                continue;
            }
            if active.load(Ordering::Acquire) >= 8 {
                emit(&output, error(&msg["id"], -32000, "Publisher is busy"));
                continue;
            }
            active.fetch_add(1, Ordering::AcqRel);
            let output = output.clone();
            let active = active.clone();
            scope.spawn(move || {
                if let Some(value) = reply(&msg) {
                    emit(&output, value);
                }
                active.fetch_sub(1, Ordering::AcqRel);
            });
        }
        Ok(())
    })
}

async fn http_call(
    State(secret): State<Arc<String>>,
    Path(op): Path<String>,
    headers: HeaderMap,
    Json(args): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .unwrap_or("");
    if headers.contains_key("origin") || !bool::from(token.as_bytes().ct_eq(secret.as_bytes())) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok":false,"error":"Local API authorization required"})),
        );
    }
    let result = tokio::task::spawn_blocking(move || engine::run(&op, &args))
        .await
        .context("Publisher task ended")
        .and_then(|x| x);
    let status = if result.is_ok() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    (status, Json(envelope(result)))
}

pub fn serve(port: u16) -> Result<()> {
    let secret = std::env::var("RR_LOCAL_API_TOKEN")
        .context("Set RR_LOCAL_API_TOKEN to a random secret of at least 32 characters")?;
    ensure!(
        secret.len() >= 32,
        "RR_LOCAL_API_TOKEN must contain at least 32 characters"
    );
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(8)
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
        eprintln!(
            "Local publish API listening at http://{}",
            listener.local_addr()?
        );
        let app = Router::new()
            .route("/v1/{op}", post(http_call))
            .layer(DefaultBodyLimit::max(1_048_576))
            .with_state(Arc::new(secret));
        axum::serve(listener, app).await?;
        Ok(())
    })
}
