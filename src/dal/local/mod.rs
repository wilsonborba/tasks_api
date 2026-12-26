//! Local relational store adapters and readiness hooks (PostgreSQL / SQLite).

use crate::{
    core::settings::Settings,
    domain::models::{HookFuture, StoreCheckOutcome, StoreHook},
};

/// Phase 1 configuration readiness hook for the primary relational store.
#[derive(Debug, Clone)]
pub struct PostgresHook {
    configured: bool,
}

impl PostgresHook {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            configured: settings.store_configuration().postgres,
        }
    }
}

impl StoreHook for PostgresHook {
    fn check(&self) -> HookFuture<'_> {
        let configured = self.configured;
        Box::pin(async move {
            if configured {
                StoreCheckOutcome {
                    configured: true,
                    ready: true,
                    status: "ready",
                    detail: "PostgreSQL/SQLite DSN configured.".to_owned(),
                }
            } else {
                StoreCheckOutcome {
                    configured: false,
                    ready: false,
                    status: "not_configured",
                    detail: "DATABASE_URL is missing or invalid.".to_owned(),
                }
            }
        })
    }
}
