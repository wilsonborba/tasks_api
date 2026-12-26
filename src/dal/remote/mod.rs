//! Remote store adapters and readiness hooks (CouchDB, Redis, FSM).

pub mod couchdb;
pub mod events;
pub mod fsm;
pub mod redis_cache;

use std::sync::Arc;

use crate::{
    core::settings::Settings,
    dal::remote::{couchdb::DocumentStore, fsm::MediaStore, redis_cache::CacheStore},
    domain::models::{HookFuture, StoreCheckOutcome, StoreHook},
};

/// Readiness hook for CouchDB (live probe when store wired, or config verification).
#[derive(Clone)]
pub struct CouchDbHook {
    configured: bool,
    store: Option<Arc<dyn DocumentStore>>,
}

impl CouchDbHook {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            configured: settings.store_configuration().couchdb,
            store: None,
        }
    }

    pub fn with_store(store: Arc<dyn DocumentStore>) -> Self {
        Self {
            configured: true,
            store: Some(store),
        }
    }
}

impl StoreHook for CouchDbHook {
    fn check(&self) -> HookFuture<'_> {
        let configured = self.configured;
        let store = self.store.clone();
        Box::pin(async move {
            if !configured {
                return StoreCheckOutcome {
                    configured: false,
                    ready: false,
                    status: "not_configured",
                    detail: "COUCHDB_URL or COUCHDB_DATABASE not configured.".to_owned(),
                };
            }
            if let Some(store) = store {
                return match store.check_ready().await {
                    Ok(()) => StoreCheckOutcome {
                        configured: true,
                        ready: true,
                        status: "ready",
                        detail: "CouchDB store probe succeeded.".to_owned(),
                    },
                    Err(err) => StoreCheckOutcome {
                        configured: true,
                        ready: false,
                        status: "unavailable",
                        detail: err.to_string(),
                    },
                };
            }
            configured_outcome(true, "CouchDB", "COUCHDB_URL or COUCHDB_DATABASE")
        })
    }
}

/// Readiness hook for Redis (live ping when cache wired, or config verification).
#[derive(Clone)]
pub struct RedisHook {
    configured: bool,
    cache: Option<Arc<dyn CacheStore>>,
}

impl RedisHook {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            configured: settings.store_configuration().redis,
            cache: None,
        }
    }

    pub fn with_cache(cache: Arc<dyn CacheStore>) -> Self {
        Self {
            configured: true,
            cache: Some(cache),
        }
    }
}

impl StoreHook for RedisHook {
    fn check(&self) -> HookFuture<'_> {
        let configured = self.configured;
        let cache = self.cache.clone();
        Box::pin(async move {
            if !configured {
                return StoreCheckOutcome {
                    configured: false,
                    ready: false,
                    status: "not_configured",
                    detail: "REDIS_URL not configured.".to_owned(),
                };
            }
            if let Some(cache) = cache {
                return if cache.check_ready().await {
                    StoreCheckOutcome {
                        configured: true,
                        ready: true,
                        status: "ready",
                        detail: "Redis ping succeeded.".to_owned(),
                    }
                } else {
                    StoreCheckOutcome {
                        configured: true,
                        ready: false,
                        status: "unavailable",
                        detail: "Redis ping failed.".to_owned(),
                    }
                };
            }
            configured_outcome(true, "Redis", "REDIS_URL")
        })
    }
}

/// Readiness hook for FSM attachment storage.
#[derive(Clone)]
pub struct FsmHook {
    configured: bool,
    media: Option<Arc<dyn MediaStore>>,
}

impl FsmHook {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            configured: settings.store_configuration().fsm,
            media: None,
        }
    }

    pub fn with_media(media: Arc<dyn MediaStore>) -> Self {
        Self {
            configured: true,
            media: Some(media),
        }
    }
}

impl StoreHook for FsmHook {
    fn check(&self) -> HookFuture<'_> {
        let configured = self.configured;
        let media = self.media.clone();
        Box::pin(async move {
            if !configured {
                return StoreCheckOutcome {
                    configured: false,
                    ready: false,
                    status: "not_configured",
                    detail: "FSM_URL or FSM_APP_NAME not configured.".to_owned(),
                };
            }
            if let Some(media) = media {
                return match media.check_ready().await {
                    Ok(()) => StoreCheckOutcome {
                        configured: true,
                        ready: true,
                        status: "ready",
                        detail: "FSM media probe succeeded.".to_owned(),
                    },
                    Err(err) => StoreCheckOutcome {
                        configured: true,
                        ready: false,
                        status: "unavailable",
                        detail: err.to_string(),
                    },
                };
            }
            configured_outcome(true, "FSM", "FSM_URL or FSM_APP_NAME")
        })
    }
}

fn configured_outcome(configured: bool, label: &str, env_hint: &str) -> StoreCheckOutcome {
    if configured {
        StoreCheckOutcome {
            configured: true,
            ready: true,
            status: "ready",
            detail: format!("{label} store hook configured."),
        }
    } else {
        StoreCheckOutcome {
            configured: false,
            ready: false,
            status: "not_configured",
            detail: format!("{env_hint} not configured."),
        }
    }
}
