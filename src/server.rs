//! Local dashboard: JSON API + the web UI embedded in the binary. 127.0.0.1 only.

use std::sync::Arc;

use anyhow::Result;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use rust_embed::Embed;
use serde::Deserialize;
use serde_json::json;

use crate::app::{App, Settings};

#[derive(Embed)]
#[folder = "web/"]
struct WebAssets;

#[derive(Clone)]
struct Ctx {
    app: Arc<App>,
    allowed_hosts: Arc<[String]>,
}

fn detail(status: StatusCode, msg: impl ToString) -> Response {
    (status, Json(json!({ "detail": msg.to_string() }))).into_response()
}

/// Run blocking app calls (file reads, locks, the Ollama check) off the async workers.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f)
        .await
        .expect("blocking task panicked")
}

async fn guard(State(ctx): State<Ctx>, headers: HeaderMap, req: Request, next: Next) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    // Block DNS rebinding: a web page must not be able to read transcripts.
    if !ctx.allowed_hosts.iter().any(|h| h == host) {
        return detail(StatusCode::FORBIDDEN, "forbidden host");
    }
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|o| o.to_str().ok())
        && !ctx
            .allowed_hosts
            .iter()
            .any(|h| origin == format!("http://{h}"))
    {
        return detail(StatusCode::FORBIDDEN, "forbidden origin");
    }
    // Writes must be JSON, which forces a CORS preflight we never approve.
    // (DELETE always needs a preflight, so it needs no body check.)
    if matches!(*req.method(), Method::POST | Method::PUT) {
        let ct = headers
            .get(header::CONTENT_TYPE)
            .and_then(|c| c.to_str().ok())
            .unwrap_or("");
        if !ct.starts_with("application/json") {
            return detail(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "expected application/json",
            );
        }
    }
    next.run(req).await
}

#[derive(Deserialize)]
struct StatsQuery {
    days: Option<usize>,
}

#[derive(Deserialize)]
struct HistoryQuery {
    #[serde(default)]
    q: String,
    limit: Option<usize>,
    #[serde(default)]
    offset: usize,
}

#[derive(Deserialize, serde::Serialize)]
struct Vocabulary {
    words: Vec<String>,
}

async fn status(State(ctx): State<Ctx>) -> Response {
    Json(blocking(move || ctx.app.status()).await).into_response()
}

async fn stats(State(ctx): State<Ctx>, Query(q): Query<StatsQuery>) -> Response {
    let days = q.days.unwrap_or(30).clamp(1, 365);
    Json(blocking(move || ctx.app.history.stats(days)).await).into_response()
}

async fn history(State(ctx): State<Ctx>, Query(q): Query<HistoryQuery>) -> Response {
    let out = blocking(move || {
        let mut entries = ctx.app.history.entries();
        entries.reverse();
        if !q.q.is_empty() {
            let ql = q.q.to_lowercase();
            entries.retain(|e| {
                e.text.to_lowercase().contains(&ql) || e.raw.to_lowercase().contains(&ql)
            });
        }
        let total = entries.len();
        let limit = q.limit.unwrap_or(50).clamp(1, 500);
        let page: Vec<_> = entries.into_iter().skip(q.offset).take(limit).collect();
        json!({ "total": total, "entries": page })
    })
    .await;
    Json(out).into_response()
}

async fn delete_entry(State(ctx): State<Ctx>, Path(id): Path<usize>) -> Response {
    match blocking(move || ctx.app.history.delete(id)).await {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => detail(StatusCode::NOT_FOUND, "no such entry"),
        Err(e) => detail(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn get_settings(State(ctx): State<Ctx>) -> Response {
    Json(ctx.app.settings()).into_response()
}

async fn put_settings(State(ctx): State<Ctx>, Json(s): Json<Settings>) -> Response {
    let app = ctx.app.clone();
    match blocking(move || app.apply_settings(s)).await {
        Ok(()) => Json(ctx.app.settings()).into_response(),
        Err(e) => detail(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")),
    }
}

async fn get_vocab(State(ctx): State<Ctx>) -> Response {
    Json(Vocabulary {
        words: ctx.app.vocabulary(),
    })
    .into_response()
}

async fn put_vocab(State(ctx): State<Ctx>, Json(v): Json<Vocabulary>) -> Response {
    match blocking(move || ctx.app.set_vocabulary(v.words)).await {
        Ok(words) => Json(Vocabulary { words }).into_response(),
        Err(e) => detail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

async fn check_update(State(ctx): State<Ctx>) -> Response {
    let app = ctx.app.clone();
    match blocking(move || app.updater.check()).await {
        Ok(_) => Json(ctx.app.updater.status()).into_response(),
        Err(e) => detail(StatusCode::BAD_GATEWAY, format!("{e:#}")),
    }
}

/// Start installing the update. On success the program restarts, so the page
/// learns the outcome from `/api/status` (a new version, or `update.error`).
async fn install_update(State(ctx): State<Ctx>) -> Response {
    let status = ctx.app.updater.status();
    if status.available.is_none() {
        return detail(StatusCode::CONFLICT, "no update available");
    }
    if ctx.app.state_name() != "idle" {
        return detail(
            StatusCode::CONFLICT,
            "wait until the dictation in progress is done",
        );
    }
    let app = ctx.app.clone();
    std::thread::spawn(move || {
        if let Err(e) = app.install_update() {
            tracing::error!("{e:#}");
        }
    });
    (StatusCode::ACCEPTED, Json(json!({ "ok": true }))).into_response()
}

/// The app icon, from the same source as the Linux and macOS apps.
async fn icon() -> Response {
    (
        [(header::CONTENT_TYPE, "image/svg+xml")],
        include_bytes!("../assets/icons/app.svg").as_slice(),
    )
        .into_response()
}

async fn static_file(uri: axum::http::Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    match WebAssets::get(path) {
        Some(file) => {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            ([(header::CONTENT_TYPE, mime.as_ref())], file.data).into_response()
        }
        None => detail(StatusCode::NOT_FOUND, "not found"),
    }
}

pub fn router(app: Arc<App>, port: u16) -> Router {
    let ctx = Ctx {
        app,
        allowed_hosts: vec![format!("127.0.0.1:{port}"), format!("localhost:{port}")].into(),
    };
    Router::new()
        .route("/api/status", get(status))
        .route("/api/stats", get(stats))
        .route("/api/history", get(history))
        .route("/api/history/{id}", delete(delete_entry))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/vocabulary", get(get_vocab).put(put_vocab))
        .route("/icon.svg", get(icon))
        .route("/api/update/check", post(check_update))
        .route("/api/update/install", post(install_update))
        .fallback(static_file)
        .layer(middleware::from_fn_with_state(ctx.clone(), guard))
        .with_state(ctx)
}

/// Serve the dashboard on a background thread.
pub fn spawn(app: Arc<App>, port: u16) -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let listener = rt.block_on(tokio::net::TcpListener::bind(("127.0.0.1", port)))?;
    tracing::info!("dashboard: http://127.0.0.1:{port}");
    std::thread::Builder::new()
        .name("dashboard".into())
        .spawn(move || {
            rt.block_on(async move {
                if let Err(e) = axum::serve(listener, router(app, port)).await {
                    tracing::error!("dashboard server stopped: {e}");
                }
            })
        })?;
    Ok(())
}
