//! Live updates. The server sends a `snapshot` event first, then every engine event as JSON.
//! A client that falls behind gets a fresh snapshot instead of the missed events.

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use holsdir_core::events::Event;
use tokio::sync::broadcast::error::RecvError;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::state::AppState;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(ws))
}

/// WebSocket stream of `Event`s (JSON text frames).
#[utoipa::path(get, path = "/ws", tag = "events",
    responses((status = 101, description = "Switching to WebSocket; frames are Event objects", body = Event)))]
async fn ws(
    State(state): State<AppState>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    // Browsers always send Origin; refuse pages from other sites (cross-site WebSocket hijacking).
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        let host = headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let origin_host = origin.split_once("://").map(|(_, h)| h).unwrap_or(origin);
        if origin_host != host {
            return (StatusCode::FORBIDDEN, "cross-origin WebSocket refused").into_response();
        }
    }
    upgrade.on_upgrade(move |socket| client(socket, state))
}

async fn client(mut socket: WebSocket, state: AppState) {
    let mut events = state.engine.bus().subscribe();
    if !send_snapshot(&mut socket, &state).await {
        return;
    }
    loop {
        tokio::select! {
            _ = state.shutdown.cancelled() => {
                let _ = socket.send(Message::Close(None)).await;
                return;
            }
            ev = events.recv() => {
                let ok = match ev {
                    Ok(ev) => send(&mut socket, &ev).await,
                    Err(RecvError::Lagged(_)) => send_snapshot(&mut socket, &state).await,
                    Err(RecvError::Closed) => false,
                };
                if !ok {
                    return;
                }
            }
            msg = socket.recv() => match msg {
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return,
                // Pings are answered by axum; clients don't send commands over the socket.
                Some(Ok(_)) => {}
            },
        }
    }
}

async fn send_snapshot(socket: &mut WebSocket, state: &AppState) -> bool {
    match state.engine.snapshot().await {
        Ok(snap) => send(socket, &snap).await,
        Err(e) => {
            tracing::error!("snapshot: {e}");
            false
        }
    }
}

async fn send(socket: &mut WebSocket, ev: &Event) -> bool {
    match serde_json::to_string(ev) {
        Ok(json) => socket.send(Message::Text(json.into())).await.is_ok(),
        Err(_) => true,
    }
}
