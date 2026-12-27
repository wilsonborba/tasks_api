//! Local relational store adapters and readiness hooks (PostgreSQL / SQLite).

pub mod app_releases;
pub mod attachments;
pub mod collaboration;
pub mod db;
pub mod drafts;
pub mod goals;
pub mod lists;
pub mod plane_export;
pub mod planning_pro;
pub mod reminders;
pub mod roles;
pub mod schemas;
pub mod structured;
pub mod tasks;
pub mod workspaces;

use std::sync::Arc;

use crate::{
    core::settings::Settings,
    dal::local::db::Db,
    domain::models::{HookFuture, StoreCheckOutcome, StoreHook},
};

/// Readiness hook for PostgreSQL / SQLite. Uses a live `Db` pool when wired or validates DSN config.
#[derive(Clone)]
pub struct PostgresHook {
    configured: bool,
    db: Option<Arc<Db>>,
}

impl PostgresHook {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            configured: settings.store_configuration().postgres,
            db: None,
        }
    }

    pub fn with_db(db: Arc<Db>) -> Self {
        Self {
            configured: true,
            db: Some(db),
        }
    }
}

impl StoreHook for PostgresHook {
    fn check(&self) -> HookFuture<'_> {
        let configured = self.configured;
        let db = self.db.clone();
        Box::pin(async move {
            if !configured {
                return StoreCheckOutcome {
                    configured: false,
                    ready: false,
                    status: "not_configured",
                    detail: "DATABASE_URL is missing or invalid.".to_owned(),
                };
            }
            if let Some(db) = db {
                return match db.check_ready().await {
                    Ok(()) => StoreCheckOutcome {
                        configured: true,
                        ready: true,
                        status: "ready",
                        detail: "PostgreSQL/SQLite query probe succeeded.".to_owned(),
                    },
                    Err(err) => StoreCheckOutcome {
                        configured: true,
                        ready: false,
                        status: "unavailable",
                        detail: err.to_string(),
                    },
                };
            }
            StoreCheckOutcome {
                configured: true,
                ready: true,
                status: "ready",
                detail: "PostgreSQL/SQLite DSN configured.".to_owned(),
            }
        })
    }
}
