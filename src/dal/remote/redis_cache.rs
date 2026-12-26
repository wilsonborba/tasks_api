//! Bounded Redis read cache adapter and in-memory test double.
//!
//! Redis is never sole durable state: failures log a warning and degrade cleanly to cache misses.

use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::Mutex,
    time::{Duration, Instant},
};

use redis::{
    AsyncCommands,
    aio::{ConnectionManager, ConnectionManagerConfig},
};

use crate::core::logs;

pub type CacheFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

const RECONNECT_PAUSE: Duration = Duration::from_secs(15);

/// Bounded read cache interface supporting TTL writes and prefix invalidation.
pub trait CacheStore: Send + Sync {
    fn get<'a>(&'a self, key: &'a str) -> CacheFuture<'a, Option<String>>;
    fn set<'a>(&'a self, key: &'a str, value: &'a str, ttl_secs: u64) -> CacheFuture<'a, ()>;
    fn delete<'a>(&'a self, key: &'a str) -> CacheFuture<'a, ()>;
    fn invalidate_prefix<'a>(&'a self, prefix: &'a str) -> CacheFuture<'a, usize>;
    fn check_ready(&self) -> CacheFuture<'_, bool>;
}

/// Production Redis cache client scoped under a fixed key namespace.
pub struct RedisCache {
    client: redis::Client,
    namespace: String,
    connection: tokio::sync::Mutex<Option<ConnectionManager>>,
    last_failure: Mutex<Option<Instant>>,
}

impl RedisCache {
    pub fn new(url: &str, namespace: impl Into<String>) -> Result<Self, redis::RedisError> {
        Ok(Self {
            client: redis::Client::open(url)?,
            namespace: namespace.into(),
            connection: tokio::sync::Mutex::new(None),
            last_failure: Mutex::new(None),
        })
    }

    fn scoped_key(&self, key: &str) -> String {
        format!("{}{}", self.namespace, key)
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
                    "redis",
                    &format!("Redis unavailable, bypassing cache: {err}"),
                );
                *self.last_failure.lock().unwrap() = Some(Instant::now());
                None
            }
        }
    }

    fn mark_failed(&self, op: &str, err: &redis::RedisError) {
        logs::warning("redis", &format!("Redis {op} failed (cache miss): {err}"));
        *self.last_failure.lock().unwrap() = Some(Instant::now());
    }
}

impl CacheStore for RedisCache {
    fn get<'a>(&'a self, key: &'a str) -> CacheFuture<'a, Option<String>> {
        Box::pin(async move {
            let mut conn = self.connection().await?;
            match conn.get::<_, Option<String>>(self.scoped_key(key)).await {
                Ok(val) => val,
                Err(err) => {
                    self.mark_failed("GET", &err);
                    None
                }
            }
        })
    }

    fn set<'a>(&'a self, key: &'a str, value: &'a str, ttl_secs: u64) -> CacheFuture<'a, ()> {
        Box::pin(async move {
            let Some(mut conn) = self.connection().await else {
                return;
            };
            let ttl = ttl_secs.max(1);
            if let Err(err) = conn
                .set_ex::<_, _, ()>(self.scoped_key(key), value, ttl)
                .await
            {
                self.mark_failed("SETEX", &err);
            }
        })
    }

    fn delete<'a>(&'a self, key: &'a str) -> CacheFuture<'a, ()> {
        Box::pin(async move {
            let Some(mut conn) = self.connection().await else {
                return;
            };
            if let Err(err) = conn.del::<_, ()>(self.scoped_key(key)).await {
                self.mark_failed("DEL", &err);
            }
        })
    }

    fn invalidate_prefix<'a>(&'a self, prefix: &'a str) -> CacheFuture<'a, usize> {
        Box::pin(async move {
            let Some(mut conn) = self.connection().await else {
                return 0;
            };
            let pattern = format!("{}*", self.scoped_key(prefix));
            let mut keys: Vec<String> = Vec::new();
            let mut cursor: u64 = 0;
            loop {
                let res: Result<(u64, Vec<String>), _> = redis::cmd("SCAN")
                    .arg(cursor)
                    .arg("MATCH")
                    .arg(&pattern)
                    .arg("COUNT")
                    .arg(100)
                    .query_async(&mut conn)
                    .await;
                match res {
                    Ok((next_cursor, batch)) => {
                        keys.extend(batch);
                        cursor = next_cursor;
                        if cursor == 0 {
                            break;
                        }
                    }
                    Err(err) => {
                        self.mark_failed("SCAN", &err);
                        return 0;
                    }
                }
            }
            if keys.is_empty() {
                return 0;
            }
            let count = keys.len();
            if let Err(err) = conn.del::<_, ()>(keys).await {
                self.mark_failed("DEL", &err);
                return 0;
            }
            count
        })
    }

    fn check_ready(&self) -> CacheFuture<'_, bool> {
        Box::pin(async move {
            let Some(mut conn) = self.connection().await else {
                return false;
            };
            redis::cmd("PING")
                .query_async::<String>(&mut conn)
                .await
                .is_ok()
        })
    }
}

/// Thread-safe in-memory cache double supporting TTL expiry and prefix invalidation.
#[derive(Default)]
pub struct MemoryCache {
    entries: Mutex<HashMap<String, (String, Instant)>>,
}

impl MemoryCache {
    pub fn new() -> Self {
        Self::default()
    }
}

impl CacheStore for MemoryCache {
    fn get<'a>(&'a self, key: &'a str) -> CacheFuture<'a, Option<String>> {
        Box::pin(async move {
            let mut guard = self.entries.lock().unwrap();
            let now = Instant::now();
            match guard.get(key) {
                Some((value, expires_at)) if *expires_at > now => Some(value.clone()),
                Some(_) => {
                    guard.remove(key);
                    None
                }
                None => None,
            }
        })
    }

    fn set<'a>(&'a self, key: &'a str, value: &'a str, ttl_secs: u64) -> CacheFuture<'a, ()> {
        Box::pin(async move {
            let expires_at = Instant::now() + Duration::from_secs(ttl_secs.max(1));
            self.entries
                .lock()
                .unwrap()
                .insert(key.to_owned(), (value.to_owned(), expires_at));
        })
    }

    fn delete<'a>(&'a self, key: &'a str) -> CacheFuture<'a, ()> {
        Box::pin(async move {
            self.entries.lock().unwrap().remove(key);
        })
    }

    fn invalidate_prefix<'a>(&'a self, prefix: &'a str) -> CacheFuture<'a, usize> {
        Box::pin(async move {
            let mut guard = self.entries.lock().unwrap();
            let before = guard.len();
            guard.retain(|k, _| !k.starts_with(prefix));
            before - guard.len()
        })
    }

    fn check_ready(&self) -> CacheFuture<'_, bool> {
        Box::pin(async move { true })
    }
}
