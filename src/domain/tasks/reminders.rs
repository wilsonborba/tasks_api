//! Background reminder and alarm dispatcher polling indexed PostgreSQL rows.

use std::{sync::Arc, time::Duration};

use chrono::{DateTime, Utc};
use tokio::sync::watch;

use crate::{
    core::{error::AppError, logs},
    dal::local::{db::Db, reminders as rem_dal},
    domain::models::tasks::TaskReminder,
};

pub const DEFAULT_DISPATCH_INTERVAL_SECS: u64 = 30;
pub const DEFAULT_DISPATCH_BATCH_SIZE: usize = 100;

/// Poll indexed due `pending` and `snoozed` reminders without scanning CouchDB,
/// transition them to `fired`, and invoke `on_fire` for each claimed item.
pub async fn dispatch_due_reminders<F>(
    db: &Db,
    as_of: DateTime<Utc>,
    mut on_fire: F,
) -> Result<Vec<TaskReminder>, AppError>
where
    F: FnMut(&TaskReminder),
{
    let fired =
        rem_dal::claim_due_reminders(db, &as_of.to_rfc3339(), DEFAULT_DISPATCH_BATCH_SIZE).await?;
    for item in &fired {
        logs::info(
            "reminders",
            &format!(
                "Dispatched reminder id={} task_id={} kind={}",
                item.id, item.task_id, item.kind
            ),
        );
        on_fire(item);
    }
    Ok(fired)
}

/// Spawn a cancellable background reminder dispatcher task.
pub fn spawn_reminder_dispatcher(
    db: Arc<Db>,
    mut shutdown: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(DEFAULT_DISPATCH_INTERVAL_SECS));
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    if let Err(err) = dispatch_due_reminders(&db, Utc::now(), |_| {}).await {
                        logs::warning("reminders", &format!("Reminder dispatcher poll failed: {err}"));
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
