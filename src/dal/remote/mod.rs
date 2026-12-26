//! Remote store adapters and readiness hooks (CouchDB, Redis, FSM).

use crate::{
    core::settings::Settings,
    domain::models::{HookFuture, StoreCheckOutcome, StoreHook},
};

/// Phase 1 configuration readiness hook for CouchDB.
#[derive(Debug, Clone)]
pub struct CouchDbHook {
    configured: bool,
}

impl CouchDbHook {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            configured: settings.store_configuration().couchdb,
        }
    }
}

impl StoreHook for CouchDbHook {
    fn check(&self) -> HookFuture<'_> {
        let configured = self.configured;
        Box::pin(async move {
            configured_outcome(configured, "CouchDB", "COUCHDB_URL or COUCHDB_DATABASE")
        })
    }
}

/// Phase 1 configuration readiness hook for Redis.
#[derive(Debug, Clone)]
pub struct RedisHook {
    configured: bool,
}

impl RedisHook {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            configured: settings.store_configuration().redis,
        }
    }
}

impl StoreHook for RedisHook {
    fn check(&self) -> HookFuture<'_> {
        let configured = self.configured;
        Box::pin(async move { configured_outcome(configured, "Redis", "REDIS_URL") })
    }
}

/// Phase 1 configuration readiness hook for FSM attachment storage.
#[derive(Debug, Clone)]
pub struct FsmHook {
    configured: bool,
}

impl FsmHook {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            configured: settings.store_configuration().fsm,
        }
    }
}

impl StoreHook for FsmHook {
    fn check(&self) -> HookFuture<'_> {
        let configured = self.configured;
        Box::pin(async move { configured_outcome(configured, "FSM", "FSM_URL or FSM_APP_NAME") })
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
