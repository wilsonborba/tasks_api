//! LAN-only SSE live log stream endpoint (`GET /logs/stream`).

use std::{convert::Infallible, sync::Arc, time::Duration};

use axum::{
    extract::State,
    response::sse::{Event, KeepAlive, Sse},
};
use futures_util::{Stream, stream};
use tokio::sync::broadcast::error::RecvError;

use crate::presentation::api::AppState;

/// Stream single-line redacted logs over Server-Sent Events with bounded lag handling.
pub async fn stream(
    State(state): State<Arc<AppState>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let receiver = state.logs_tx.subscribe();
    let events = stream::unfold(receiver, |mut receiver| async move {
        match receiver.recv().await {
            Ok(line) => Some((Ok(Event::default().event("log").data(line)), receiver)),
            Err(RecvError::Lagged(count)) => Some((
                Ok(Event::default()
                    .event("gap")
                    .data(format!("{count} log events skipped"))),
                receiver,
            )),
            Err(RecvError::Closed) => None,
        }
    });
    Sse::new(events).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}
