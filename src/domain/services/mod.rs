//! Domain services for system liveness, readiness hooks, schema guardrail, policy, workspaces, tasks, schedules, roles, goals, drafts, structured projects, collaboration, and Plane Slim migration.

pub mod app_releases;
pub mod collaboration;
pub mod drafts;
pub mod goals;
pub mod guardrail;
pub mod plane_migration;
pub mod planning_pro;
pub mod policy;
pub mod roles;
pub mod schedules;
pub mod structured;
pub mod tasks;
pub mod workspaces;

use std::sync::Arc;

use crate::domain::models::{
    APP_ID, HealthData, ReadinessReport, StoreCheckOutcome, StoreChecks, StoreHook, VersionData,
};

/// Bundle of store readiness hooks wired into `SystemService`.
#[derive(Clone)]
pub struct StoreHooks {
    pub postgres: Arc<dyn StoreHook>,
    pub couchdb: Arc<dyn StoreHook>,
    pub redis: Arc<dyn StoreHook>,
    pub fsm: Arc<dyn StoreHook>,
}

/// Domain service handling operational status and metadata queries.
#[derive(Clone)]
pub struct SystemService {
    hooks: StoreHooks,
}

impl SystemService {
    pub fn new(hooks: StoreHooks) -> Self {
        Self { hooks }
    }

    pub fn health(&self) -> HealthData {
        HealthData {
            status: "ok",
            app_id: APP_ID,
            version: env!("CARGO_PKG_VERSION"),
        }
    }

    /// Return static build/package metadata with zero database or store queries.
    pub fn version(&self) -> VersionData {
        VersionData {
            app_id: APP_ID,
            version: env!("CARGO_PKG_VERSION"),
            deployed_at: env!("TASKS_DEPLOYED_AT"),
        }
    }

    /// Probe all store hooks concurrently and evaluate overall readiness.
    pub async fn readiness(&self) -> ReadinessReport {
        let (postgres, couchdb, redis, fsm) = tokio::join!(
            self.hooks.postgres.check(),
            self.hooks.couchdb.check(),
            self.hooks.redis.check(),
            self.hooks.fsm.check(),
        );

        let all_configured_ready = [&postgres, &couchdb, &redis, &fsm]
            .into_iter()
            .all(is_store_ready_if_configured);

        let ready = postgres.configured && postgres.ready && all_configured_ready;

        ReadinessReport {
            status: if ready { "ready" } else { "not_ready" },
            app_id: APP_ID,
            ready,
            checks: StoreChecks {
                postgres,
                couchdb,
                redis,
                fsm,
            },
        }
    }
}

fn is_store_ready_if_configured(outcome: &StoreCheckOutcome) -> bool {
    !outcome.configured || outcome.ready
}
