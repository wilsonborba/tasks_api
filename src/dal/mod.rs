//! Data access layer root: local stores, remote stores, and seed data.

pub mod data;
pub mod local;
pub mod remote;

use std::sync::Arc;

use crate::{
    core::settings::Settings,
    dal::{
        local::PostgresHook,
        remote::{CouchDbHook, FsmHook, RedisHook},
    },
    domain::services::StoreHooks,
};

/// Build default store readiness hooks from runtime settings.
pub fn default_store_hooks(settings: &Settings) -> StoreHooks {
    StoreHooks {
        postgres: Arc::new(PostgresHook::from_settings(settings)),
        couchdb: Arc::new(CouchDbHook::from_settings(settings)),
        redis: Arc::new(RedisHook::from_settings(settings)),
        fsm: Arc::new(FsmHook::from_settings(settings)),
    }
}
