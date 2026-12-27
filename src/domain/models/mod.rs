//! Core domain models and store readiness hook contracts.

pub mod app_releases;
pub mod auth;
pub mod collaboration;
pub mod drafts;
pub mod planning;
pub mod planning_pro;
pub mod structured;
pub mod tasks;
pub mod workspaces;

use std::{future::Future, pin::Pin};

use serde::Serialize;

pub const APP_ID: &str = "tasks";

/// Liveness payload returned by `GET /health`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HealthData {
    pub status: &'static str,
    pub app_id: &'static str,
    pub version: &'static str,
}

/// Version metadata payload returned by `GET /version`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct VersionData {
    pub app_id: &'static str,
    pub version: &'static str,
    pub deployed_at: &'static str,
}

/// Outcome of probing one configured store hook.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct StoreCheckOutcome {
    pub configured: bool,
    pub ready: bool,
    pub status: &'static str,
    pub detail: String,
}

/// Per-store readiness outcomes for `/ready`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct StoreChecks {
    pub postgres: StoreCheckOutcome,
    pub couchdb: StoreCheckOutcome,
    pub redis: StoreCheckOutcome,
    pub fsm: StoreCheckOutcome,
}

/// Aggregate readiness report returned by `GET /ready`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ReadinessReport {
    pub status: &'static str,
    pub app_id: &'static str,
    pub ready: bool,
    pub checks: StoreChecks,
}

/// Boxed future alias for async readiness hooks.
pub type HookFuture<'a> = Pin<Box<dyn Future<Output = StoreCheckOutcome> + Send + 'a>>;

/// Pluggable readiness hook for a backing store.
pub trait StoreHook: Send + Sync {
    fn check(&self) -> HookFuture<'_>;
}
