use crate::engine::multi::MultiEngine;
use crate::engine::search::{SearchOptions, SearchResponse};
use anyhow::{Context, Result};
use axum::{
    Json, Router,
    extract::{Path as AxPath, Query, State},
    http::StatusCode,
    response::Html,
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;

#[derive(Clone)]
struct AppState {
    engine: Arc<RwLock<Arc<MultiEngine>>>,
    sources: PathBuf,
    index: PathBuf,
}

#[derive(Deserialize)]
struct SearchParams {
    q: String,
    limit: Option<usize>,
    records: Option<bool>,
}

type ApiError = (StatusCode, String);

fn err(e: impl std::fmt::Display) -> ApiError {
    (StatusCode::BAD_REQUEST, e.to_string())
}

pub async fn serve(index: PathBuf, sources: PathBuf, bind: &str) -> Result<()> {
    let engine =
        MultiEngine::open(&index).with_context(|| format!("open index {}", index.display()))?;
    let state = AppState {
        engine: Arc::new(RwLock::new(Arc::new(engine))),
        sources,
        index,
    };
    let app = Router::new()
        .route("/", get(ui))
        .route("/ui", get(ui))
        .route("/health", get(health))
        .route("/search", get(search))
        .route("/record/{id}", get(record))
        .route("/stats", get(stats))
        .route("/schema", get(schema_handler))
        .route("/benchmark", get(benchmark))
        .route("/sources", get(sources_handler))
        .route("/reload", axum::routing::post(reload))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .with_context(|| format!("bind {bind}"))?;
    eprintln!("catchword API on http://{bind}");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn ui() -> Html<&'static str> {
    Html(include_str!("../ui/index.html"))
}

async fn schema_handler(State(s): State<AppState>) -> Json<Value> {
    let engine = s.engine.read().await;
    let schema = engine
        .segments
        .first()
        .map(|segment| &segment.engine.manifest.schema);
    Json(json!({
        "schema": schema,
        "doc_count": engine.total_docs(),
    }))
}

async fn benchmark() -> Result<Json<Value>, ApiError> {
    let value: Value = serde_json::from_str(include_str!("../ui/benchmark.json")).map_err(err)?;
    Ok(Json(value))
}

async fn health(State(s): State<AppState>) -> Json<Value> {
    let engine = s.engine.read().await;
    Json(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "doc_count": engine.total_docs(),
        "segments": engine.segments.len(),
    }))
}

async fn search(
    State(s): State<AppState>,
    Query(p): Query<SearchParams>,
) -> Result<Json<SearchResponse>, ApiError> {
    let limit = p.limit.unwrap_or(20).clamp(1, 1000);
    let with_records = p.records.unwrap_or(true);
    let engine = s.engine.read().await.clone();
    let q = p.q.clone();
    let resp = tokio::task::spawn_blocking(move || {
        engine.search(
            &q,
            &SearchOptions {
                limit,
                with_records,
            },
        )
    })
    .await
    .map_err(err)?
    .map_err(err)?;
    Ok(Json(resp))
}

async fn record(
    State(s): State<AppState>,
    AxPath(id): AxPath<u64>,
) -> Result<Json<Value>, ApiError> {
    let engine = s.engine.read().await.clone();
    let rec = tokio::task::spawn_blocking(move || engine.record(id))
        .await
        .map_err(err)?
        .map_err(err)?;
    Ok(Json(rec))
}

async fn stats(State(s): State<AppState>) -> Result<Json<Value>, ApiError> {
    let engine = s.engine.read().await;
    Ok(Json(json!({
        "doc_count": engine.total_docs(),
        "segments": engine.segments.len(),
        "collection": engine.collection,
        "schema": engine.segments.first().map(|s| &s.engine.manifest.schema.index.name),
    })))
}

async fn reload(State(s): State<AppState>) -> Result<Json<Value>, ApiError> {
    let index = s.index.clone();
    let engine = tokio::task::spawn_blocking(move || MultiEngine::open(&index))
        .await
        .map_err(err)?
        .map_err(err)?;
    let n = engine.total_docs();
    let segments = engine.segments.len();
    *s.engine.write().await = Arc::new(engine);
    Ok(Json(
        json!({"status":"reloaded","doc_count":n,"segments":segments}),
    ))
}

async fn sources_handler(State(s): State<AppState>) -> Result<Json<Value>, ApiError> {
    fn walk(
        root: &std::path::Path,
        dir: &std::path::Path,
        out: &mut Vec<Value>,
    ) -> Result<(), ApiError> {
        for entry in std::fs::read_dir(dir).map_err(err)? {
            let entry = entry.map_err(err)?;
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out)?;
            } else if path.is_file() {
                out.push(json!({
                    "name": path.strip_prefix(root).unwrap_or(&path).to_string_lossy(),
                    "size": entry.metadata().map(|m| m.len()).unwrap_or(0),
                }));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(&s.sources, &s.sources, &mut out)?;
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(Json(json!({"sources": out})))
}
