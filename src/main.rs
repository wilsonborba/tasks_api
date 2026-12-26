use std::sync::Arc;

use tasks_api::core::{logs, settings::Settings};
use tasks_api::dal::{
    default_store_hooks,
    local::{PostgresHook, collaboration::DbAgentAuthenticator, db::Db},
    remote::{
        CouchDbHook, FsmHook, RedisHook,
        couchdb::{CouchDocumentStore, DocumentStore},
        events::{EventDispatcher, EventPublisher, NoopEventPublisher, RedisEventPublisher},
        fsm::{FsmMediaClient, MediaStore},
        redis_cache::{CacheStore, RedisCache},
    },
};
use tasks_api::domain::{
    models::auth::{AgentAuthenticator, DisabledAgentAuthenticator, ServiceKeyRing},
    services::SystemService,
    tasks::{draft_expiry::spawn_draft_expiry_worker, reminders::spawn_reminder_dispatcher},
};
use tasks_api::presentation::api::{AppState, router};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let settings = Settings::load();
    let logs_tx = logs::init(&settings);
    let bind_addr = settings.bind_addr();
    let cfg = settings.store_configuration();

    let mut hooks = default_store_hooks(&settings);
    let db = if cfg.postgres {
        match Db::connect(&settings.database_url) {
            Ok(db) => {
                let db = Arc::new(db);
                hooks.postgres = Arc::new(PostgresHook::with_db(db.clone()));
                Some(db)
            }
            Err(err) => {
                logs::warning("main", &format!("Database pool skipped at startup: {err}"));
                None
            }
        }
    } else {
        None
    };

    let docs: Option<Arc<dyn DocumentStore>> = if cfg.couchdb {
        match CouchDocumentStore::new(
            &settings.couchdb_url,
            &settings.couchdb_database,
            settings.couchdb_user.clone(),
            settings.couchdb_password.clone(),
        ) {
            Ok(store) => {
                let store: Arc<dyn DocumentStore> = Arc::new(store);
                hooks.couchdb = Arc::new(CouchDbHook::with_store(store.clone()));
                Some(store)
            }
            Err(err) => {
                logs::warning("main", &format!("CouchDB client skipped at startup: {err}"));
                None
            }
        }
    } else {
        None
    };

    let cache: Option<Arc<dyn CacheStore>> = if cfg.redis {
        match RedisCache::new(&settings.redis_url, "tasks:") {
            Ok(c) => {
                let c: Arc<dyn CacheStore> = Arc::new(c);
                hooks.redis = Arc::new(RedisHook::with_cache(c.clone()));
                Some(c)
            }
            Err(err) => {
                logs::warning("main", &format!("Redis client skipped at startup: {err}"));
                None
            }
        }
    } else {
        None
    };

    let media: Option<Arc<dyn MediaStore>> = if cfg.fsm {
        if let Some(app_key) = settings.fsm_app_key.as_deref() {
            match FsmMediaClient::new(&settings.fsm_url, &settings.fsm_app_name, app_key) {
                Ok(m) => {
                    let m: Arc<dyn MediaStore> = Arc::new(m);
                    hooks.fsm = Arc::new(FsmHook::with_media(m.clone()));
                    Some(m)
                }
                Err(err) => {
                    logs::warning("main", &format!("FSM client skipped at startup: {err}"));
                    None
                }
            }
        } else {
            None
        }
    } else {
        None
    };

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let dispatcher_handle = db
        .as_ref()
        .map(|pool| spawn_reminder_dispatcher(pool.clone(), shutdown_rx.clone()));
    let draft_expiry_handle = db
        .as_ref()
        .map(|pool| spawn_draft_expiry_worker(pool.clone(), docs.clone(), shutdown_rx));

    let agent_auth: Arc<dyn AgentAuthenticator> = match &db {
        Some(pool) => Arc::new(DbAgentAuthenticator::new(pool.clone())),
        None => Arc::new(DisabledAgentAuthenticator),
    };
    let publisher: Arc<dyn EventPublisher> = if cfg.redis {
        match RedisEventPublisher::new(&settings.redis_url) {
            Ok(p) => Arc::new(p),
            Err(err) => {
                logs::warning(
                    "main",
                    &format!("Redis event publisher skipped at startup: {err}"),
                );
                Arc::new(NoopEventPublisher)
            }
        }
    } else {
        Arc::new(NoopEventPublisher)
    };
    let events = Arc::new(EventDispatcher::new(publisher));

    let state = Arc::new(AppState {
        service_keys: ServiceKeyRing::new(&settings.service_app_keys),
        settings,
        logs_tx,
        system: Arc::new(SystemService::new(hooks)),
        agent_auth,
        db,
        docs,
        cache,
        media,
        events,
    });

    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
    logs::info("main", &format!("Tasks API listening on {bind_addr}"));

    axum::serve(listener, router(state))
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            let _ = shutdown_tx.send(true);
        })
        .await?;

    if let Some(handle) = dispatcher_handle {
        let _ = handle.await;
    }
    if let Some(handle) = draft_expiry_handle {
        let _ = handle.await;
    }

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sigterm) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sigterm.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    logs::info("main", "Shutdown signal received");
}
