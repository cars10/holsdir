//! A test file server. `GET /file/<size>/<name>` serves `size` deterministic bytes.
//!
//! Query options:
//! - `norange=1`: ignore Range headers (always 200 with the full body)
//! - `drop=N`: the first ranged request per URL sends N bytes, then closes early
//! - `rate=N`: throttle each response to about N bytes/s
//! - `status=N`: always answer with this status code
//! - `page=1`: answer with a web page instead of the file
//! - `once=N`: only the first request per name and N is served, later ones get 410 (1fichier free)

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use bytes::Bytes;
use futures_util::stream;

pub fn byte_at(i: u64) -> u8 {
    (i.wrapping_mul(7) ^ (i >> 8)) as u8
}

pub fn pattern(range: std::ops::Range<u64>) -> Vec<u8> {
    range.map(byte_at).collect()
}

#[derive(Default)]
pub struct Stats {
    pub bytes_served: AtomicU64,
    pub requests: AtomicU64,
    dropped: Mutex<HashMap<String, bool>>,
    served: Mutex<HashMap<String, bool>>,
}

#[allow(dead_code)] // used by the tests, not the example
pub async fn spawn() -> (SocketAddr, Arc<Stats>) {
    spawn_on("127.0.0.1:0".parse().unwrap()).await
}

pub async fn spawn_on(addr: SocketAddr) -> (SocketAddr, Arc<Stats>) {
    let stats = Arc::new(Stats::default());
    let app = Router::new()
        .route("/file/{size}/{name}", get(file))
        .with_state(stats.clone());
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (addr, stats)
}

async fn file(
    State(stats): State<Arc<Stats>>,
    Path((size, name)): Path<(u64, String)>,
    Query(q): Query<HashMap<String, u64>>,
    headers: HeaderMap,
) -> Response {
    stats.requests.fetch_add(1, Ordering::Relaxed);
    if let Some(&code) = q.get("status") {
        return StatusCode::from_u16(code as u16).unwrap().into_response();
    }
    if q.contains_key("page") {
        return axum::response::Html("<p>Too busy</p>").into_response();
    }
    if let Some(once) = q.get("once")
        && stats
            .served
            .lock()
            .unwrap()
            .insert(format!("{name}#{once}"), true)
            .is_some()
    {
        return StatusCode::GONE.into_response();
    }
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("bytes="))
        .and_then(|v| v.split_once('-'))
        .map(|(a, b)| {
            (
                a.parse::<u64>().unwrap(),
                b.parse::<u64>().map(|e| e + 1).unwrap_or(size),
            )
        });
    let disposition = format!("attachment; filename=\"{name}\"");

    let (status, start, end) = match range {
        Some((s, e)) if !q.contains_key("norange") => (StatusCode::PARTIAL_CONTENT, s, e.min(size)),
        _ => (StatusCode::OK, 0, size),
    };
    let mut send_end = end;
    if status == StatusCode::PARTIAL_CONTENT
        && end - start > 1
        && let Some(&drop) = q.get("drop")
        && stats
            .dropped
            .lock()
            .unwrap()
            .insert(name.clone(), true)
            .is_none()
    {
        send_end = (start + drop).min(end);
    }
    let rate = q.get("rate").copied();
    let stats2 = stats.clone();
    let body = stream::unfold(start, move |pos| {
        let stats = stats2.clone();
        async move {
            if pos >= send_end {
                return None;
            }
            let n = (send_end - pos).min(64 * 1024);
            if let Some(rate) = rate {
                tokio::time::sleep(Duration::from_secs_f64(n as f64 / rate as f64)).await;
            }
            stats.bytes_served.fetch_add(n, Ordering::Relaxed);
            Some((
                Ok::<_, std::io::Error>(Bytes::from(pattern(pos..pos + n))),
                pos + n,
            ))
        }
    });

    let mut res = Response::builder()
        .status(status)
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::CONTENT_LENGTH, end - start);
    if status == StatusCode::PARTIAL_CONTENT {
        res = res.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{size}", end - 1),
        );
    }
    res.body(Body::from_stream(body)).unwrap()
}
