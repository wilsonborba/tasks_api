//! Background AI draft expiry worker marking stale `pending_review` drafts `expired` and cleaning CouchDB docs.

use std::{sync::Arc, time::Duration};

use chrono::{DateTime, Utc};
use tokio::sync::watch;

use crate::{
    core::{error::AppError, logs},
    dal::{
        local::{db::Db, drafts as drafts_dal},
        remote::couchdb::DocumentStore,
    },
    domain::models::drafts::AiDraftSummary,
};

pub const DEFAULT_EXPIRY_INTERVAL_SECS: u64 = 300;
pub const DEFAULT_EXPIRY_BATCH_SIZE: usize = 100;

/// Mark untouched `pending_review` drafts with `expires_at <= as_of` as `expired`
/// and delete their temporary CouchDB payload documents.
pub async fn expire_stale_drafts(
    db: &Db,
    docs: Option<&dyn DocumentStore>,
    as_of: DateTime<Utc>,
) -> Result<Vec<AiDraftSummary>, AppError> {
    let expired =
        drafts_dal::claim_expired_drafts(db, &as_of.to_rfc3339(), DEFAULT_EXPIRY_BATCH_SIZE)
            .await?;
    for item in &expired {
        if let Some(store) = docs
            && let Err(err) = store.delete_doc(&item.couch_doc_id).await
        {
            logs::warning(
                "draft_expiry",
                &format!(
                    "Failed to delete expired draft document {}: {}",
                    item.couch_doc_id, err
                ),
            );
        }
        logs::info(
            "draft_expiry",
            &format!(
                "Expired AI draft id={} owner_app_id={}",
                item.id, item.owner_app_id
            ),
        );
    }
    Ok(expired)
}

/// Spawn a cancellable background draft expiry worker alongside the reminder dispatcher.
pub fn spawn_draft_expiry_worker(
    db: Arc<Db>,
    docs: Option<Arc<dyn DocumentStore>>,
    mut shutdown: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(DEFAULT_EXPIRY_INTERVAL_SECS));
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    if let Err(err) = expire_stale_drafts(&db, docs.as_deref(), Utc::now()).await {
                        logs::warning("draft_expiry", &format!("Draft expiry sweep failed: {err}"));
                    }
                }
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        break;
                    }
                }
            }
        }
    })
}
