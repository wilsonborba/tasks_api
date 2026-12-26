//! Realtime workspace event publishing (Redis PubSub) and HMAC-signed webhook delivery.

use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use redis::aio::{ConnectionManager, ConnectionManagerConfig};
use reqwest::Client;
use sha2::{Digest, Sha256};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::{
    core::logs,
    dal::local::{
        db::Db,
        planning_pro::{self as dal, NewWebhookDeliveryRow},
    },
    domain::models::planning_pro::{WebhookTarget, WorkspaceEvent},
};

pub type EventFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

const RECONNECT_PAUSE: Duration = Duration::from_secs(15);
pub const MAX_WEBHOOK_ATTEMPTS: usize = 3;

/// Formats the Redis PubSub channel name for a workspace.
pub fn workspace_events_channel(workspace_id: &str) -> String {
    format!("tasks:events:{workspace_id}")
}

/// Abstract workspace event publisher implemented by Redis PubSub, memory test double, and no-op.
pub trait EventPublisher: Send + Sync {
    fn publish<'a>(&'a self, event: &'a WorkspaceEvent) -> EventFuture<'a, ()>;
}

/// No-op event publisher when Redis event streaming is not configured.
#[derive(Default)]
pub struct NoopEventPublisher;

impl EventPublisher for NoopEventPublisher {
    fn publish<'a>(&'a self, _event: &'a WorkspaceEvent) -> EventFuture<'a, ()> {
        Box::pin(async move {})
    }
}

/// Thread-safe in-memory event publisher for automated tests.
#[derive(Default)]
pub struct MemoryEventPublisher {
    events: Mutex<Vec<(String, WorkspaceEvent)>>,
}

impl MemoryEventPublisher {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn recorded(&self) -> Vec<(String, WorkspaceEvent)> {
        self.events.lock().unwrap().clone()
    }
}

impl EventPublisher for MemoryEventPublisher {
    fn publish<'a>(&'a self, event: &'a WorkspaceEvent) -> EventFuture<'a, ()> {
        Box::pin(async move {
            let channel = workspace_events_channel(&event.workspace_id);
            self.events.lock().unwrap().push((channel, event.clone()));
        })
    }
}

/// Production Redis PubSub publisher targeting `tasks:events:{workspace_id}`.
pub struct RedisEventPublisher {
    client: redis::Client,
    connection: tokio::sync::Mutex<Option<ConnectionManager>>,
    last_failure: Mutex<Option<Instant>>,
}

impl RedisEventPublisher {
    pub fn new(url: &str) -> Result<Self, redis::RedisError> {
        Ok(Self {
            client: redis::Client::open(url)?,
            connection: tokio::sync::Mutex::new(None),
            last_failure: Mutex::new(None),
        })
    }

    async fn connection(&self) -> Option<ConnectionManager> {
        let mut guard = self.connection.lock().await;
        if let Some(conn) = guard.as_ref() {
            return Some(conn.clone());
        }
        if let Some(failed_at) = *self.last_failure.lock().unwrap()
            && failed_at.elapsed() < RECONNECT_PAUSE
        {
            return None;
        }
        let config = ConnectionManagerConfig::new()
            .set_connection_timeout(Duration::from_secs(2))
            .set_response_timeout(Duration::from_secs(2))
            .set_number_of_retries(1);

        match self.client.get_connection_manager_with_config(config).await {
            Ok(conn) => {
                *guard = Some(conn.clone());
                *self.last_failure.lock().unwrap() = None;
                Some(conn)
            }
            Err(err) => {
                logs::warning(
                    "events",
                    &format!("Redis PubSub unavailable, skipping event publish: {err}"),
                );
                *self.last_failure.lock().unwrap() = Some(Instant::now());
                None
            }
        }
    }
}

impl EventPublisher for RedisEventPublisher {
    fn publish<'a>(&'a self, event: &'a WorkspaceEvent) -> EventFuture<'a, ()> {
        Box::pin(async move {
            let Some(mut conn) = self.connection().await else {
                return;
            };
            let channel = workspace_events_channel(&event.workspace_id);
            let Ok(payload) = serde_json::to_string(event) else {
                return;
            };
            if let Err(err) = redis::cmd("PUBLISH")
                .arg(&channel)
                .arg(&payload)
                .query_async::<i64>(&mut conn)
                .await
            {
                logs::warning("events", &format!("Redis PUBLISH failed: {err}"));
                *self.last_failure.lock().unwrap() = Some(Instant::now());
            }
        })
    }
}

/// Compute RFC 2104 HMAC-SHA256 signature formatted as `sha256=<lowercase hex>`.
pub fn sign_payload_hmac_sha256(secret: &str, body: &[u8]) -> String {
    const BLOCK_SIZE: usize = 64;
    let key_bytes = secret.as_bytes();
    let mut key_block = [0u8; BLOCK_SIZE];
    if key_bytes.len() > BLOCK_SIZE {
        let hashed = Sha256::digest(key_bytes);
        key_block[..hashed.len()].copy_from_slice(&hashed);
    } else {
        key_block[..key_bytes.len()].copy_from_slice(key_bytes);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(body);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let mac = outer.finalize();

    let mut hex = String::with_capacity(7 + 64);
    hex.push_str("sha256=");
    for b in mac {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Dispatches workspace events to Redis PubSub and active workspace webhooks with bounded retries.
pub struct EventDispatcher {
    publisher: Arc<dyn EventPublisher>,
    client: Client,
    retry_delays_ms: Vec<u64>,
    in_flight: Mutex<Vec<JoinHandle<()>>>,
}

impl Default for EventDispatcher {
    fn default() -> Self {
        Self::new(Arc::new(NoopEventPublisher))
    }
}

impl EventDispatcher {
    pub fn new(publisher: Arc<dyn EventPublisher>) -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            publisher,
            client,
            retry_delays_ms: vec![25, 75],
            in_flight: Mutex::new(Vec::new()),
        }
    }

    pub fn dispatch(&self, db: Arc<Db>, event: WorkspaceEvent) {
        let publisher = self.publisher.clone();
        let client = self.client.clone();
        let retry_delays_ms = self.retry_delays_ms.clone();

        let handle = tokio::spawn(async move {
            publisher.publish(&event).await;
            deliver_matching_webhooks(&db, &client, &retry_delays_ms, &event).await;
        });

        let mut guard = self.in_flight.lock().unwrap();
        guard.retain(|h| !h.is_finished());
        guard.push(handle);
    }

    pub fn publish_only(&self, event: WorkspaceEvent) {
        let publisher = self.publisher.clone();
        let handle = tokio::spawn(async move {
            publisher.publish(&event).await;
        });
        let mut guard = self.in_flight.lock().unwrap();
        guard.retain(|h| !h.is_finished());
        guard.push(handle);
    }

    /// Wait for all currently queued background dispatches and webhook retries to finish.
    pub async fn flush(&self) {
        loop {
            let batch: Vec<JoinHandle<()>> = {
                let mut guard = self.in_flight.lock().unwrap();
                std::mem::take(&mut *guard)
            };
            if batch.is_empty() {
                break;
            }
            for handle in batch {
                let _ = handle.await;
            }
        }
    }
}

async fn deliver_matching_webhooks(
    db: &Db,
    client: &Client,
    retry_delays_ms: &[u64],
    event: &WorkspaceEvent,
) {
    let targets = match dal::find_matching_webhook_targets(
        db,
        &event.workspace_id,
        &event.event_type,
    )
    .await
    {
        Ok(list) => list,
        Err(err) => {
            logs::warning(
                "webhooks",
                &format!("Failed to load workspace webhook targets: {err}"),
            );
            return;
        }
    };
    if targets.is_empty() {
        return;
    }

    let Ok(body_bytes) = serde_json::to_vec(event) else {
        return;
    };

    for target in targets {
        deliver_one_webhook(db, client, retry_delays_ms, &target, event, &body_bytes).await;
    }
}

pub async fn deliver_one_webhook(
    db: &Db,
    client: &Client,
    retry_delays_ms: &[u64],
    target: &WebhookTarget,
    event: &WorkspaceEvent,
    body_bytes: &[u8],
) {
    let delivery_id = Uuid::new_v4().hyphenated().to_string();
    let signature = sign_payload_hmac_sha256(&target.signing_secret, body_bytes);
    let max_attempts = MAX_WEBHOOK_ATTEMPTS.max(1);
    let mut last_status: Option<i64> = None;
    let mut last_error: Option<String> = None;
    let mut attempts_run: i64 = 0;
    let mut succeeded = false;

    for attempt in 1..=max_attempts {
        attempts_run = attempt as i64;
        let res = client
            .post(&target.url)
            .header("Content-Type", "application/json")
            .header("X-Tasks-Signature", &signature)
            .header("X-Tasks-Event", &event.event_type)
            .header("X-Tasks-Delivery", &delivery_id)
            .body(body_bytes.to_vec())
            .send()
            .await;

        match res {
            Ok(resp) => {
                let code = resp.status();
                last_status = Some(i64::from(code.as_u16()));
                if code.is_success() {
                    succeeded = true;
                    last_error = None;
                    break;
                }
                last_error = Some(format!("HTTP {}", code.as_u16()));
                let should_retry = code.as_u16() == 429 || code.is_server_error();
                if !should_retry || attempt == max_attempts {
                    break;
                }
            }
            Err(err) => {
                last_status = None;
                last_error = Some(format!("Transport error: {err}"));
                if attempt == max_attempts {
                    break;
                }
            }
        }

        let delay_ms = retry_delays_ms
            .get(attempt - 1)
            .copied()
            .unwrap_or_else(|| *retry_delays_ms.last().unwrap_or(&25));
        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
    }

    let status_str = if succeeded { "delivered" } else { "failed" };
    if succeeded {
        logs::info(
            "webhooks",
            &format!(
                "Delivered webhook {} for event {} in {} attempt(s)",
                target.id, event.event_type, attempts_run
            ),
        );
    } else {
        logs::warning(
            "webhooks",
            &format!(
                "Webhook {} delivery failed for event {} after {} attempt(s)",
                target.id, event.event_type, attempts_run
            ),
        );
    }

    if let Err(err) = dal::record_webhook_delivery(
        db,
        &NewWebhookDeliveryRow {
            id: delivery_id,
            webhook_id: target.id.clone(),
            workspace_id: target.workspace_id.clone(),
            event_id: event.event_id.clone(),
            event_type: event.event_type.clone(),
            attempt_count: attempts_run,
            status: status_str.to_owned(),
            response_status: last_status,
            error_message: last_error,
        },
    )
    .await
    {
        logs::warning(
            "webhooks",
            &format!(
                "Failed to persist delivery log for webhook {}: {err}",
                target.id
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_sha256_matches_rfc4231_vector_2() {
        // RFC 4231 Test Case 2: key = "Jefe", data = "what do ya want for nothing?"
        let sig = sign_payload_hmac_sha256("Jefe", b"what do ya want for nothing?");
        assert_eq!(
            sig,
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
