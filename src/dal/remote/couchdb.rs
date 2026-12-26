//! Validated CouchDB document adapter and safe write-before-PG-pointer pipeline.

use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    core::{error::AppError, logs},
    dal::local::{db::Db, schemas},
    domain::services::guardrail::{schema_not_found_422, validate_payload_or_422},
};

pub type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, AppError>> + Send + 'a>>;

/// Envelope stored in CouchDB for schema-validated payloads.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DocumentRecord {
    #[serde(rename = "_id")]
    pub id: String,
    #[serde(rename = "_rev", skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
    #[serde(rename = "type")]
    pub doc_type: String,
    pub scope_id: String,
    pub schema_name: String,
    pub schema_version: i64,
    pub created_at: String,
    pub payload: Value,
}

impl DocumentRecord {
    pub fn new(
        id: impl Into<String>,
        doc_type: impl Into<String>,
        scope_id: impl Into<String>,
        schema_name: impl Into<String>,
        schema_version: i64,
        payload: Value,
    ) -> Self {
        Self {
            id: id.into(),
            rev: None,
            doc_type: doc_type.into(),
            scope_id: scope_id.into(),
            schema_name: schema_name.into(),
            schema_version,
            created_at: chrono::Utc::now().to_rfc3339(),
            payload,
        }
    }
}

/// Abstract document store contract implemented by CouchDB and in-memory test doubles.
pub trait DocumentStore: Send + Sync {
    fn put_doc<'a>(&'a self, doc: &'a DocumentRecord) -> StoreFuture<'a, DocumentRecord>;
    fn get_doc<'a>(&'a self, id: &'a str) -> StoreFuture<'a, Option<DocumentRecord>>;
    fn delete_doc<'a>(&'a self, id: &'a str) -> StoreFuture<'a, bool>;
    fn check_ready(&self) -> StoreFuture<'_, ()>;
}

/// Validate `payload` against the published PostgreSQL schema, write the document to CouchDB,
/// run `persist_pg`, and delete the CouchDB orphan if `persist_pg` fails.
#[allow(clippy::too_many_arguments)]
pub async fn save_validated_document<F, Fut>(
    db: &Db,
    docs: &dyn DocumentStore,
    scope_id: &str,
    schema_name: &str,
    doc_id: &str,
    doc_type: &str,
    payload: Value,
    persist_pg: F,
) -> Result<DocumentRecord, AppError>
where
    F: FnOnce(DocumentRecord) -> Fut,
    Fut: Future<Output = Result<(), AppError>>,
{
    let schema = schemas::get_latest_published(db, scope_id, schema_name)
        .await?
        .ok_or_else(|| schema_not_found_422(scope_id, schema_name, None))?;

    validate_payload_or_422(&schema.fields, &payload)?;

    let candidate = DocumentRecord::new(
        doc_id,
        doc_type,
        scope_id,
        &schema.schema_name,
        schema.version,
        payload,
    );
    let stored = docs.put_doc(&candidate).await?;

    if let Err(err) = persist_pg(stored.clone()).await {
        if let Err(cleanup_err) = docs.delete_doc(&stored.id).await {
            logs::warning(
                "couchdb",
                &format!(
                    "Failed to clean orphan document {}: {}",
                    stored.id, cleanup_err
                ),
            );
        }
        return Err(err);
    }

    Ok(stored)
}

/// Validate `payload` against the published schema, upsert a deterministic CouchDB document
/// preserving `_rev`, run `persist_pg`, and restore or delete on PG failure.
#[allow(clippy::too_many_arguments)]
pub async fn upsert_validated_document<F, Fut>(
    db: &Db,
    docs: &dyn DocumentStore,
    scope_id: &str,
    schema_name: &str,
    doc_id: &str,
    doc_type: &str,
    payload: Value,
    persist_pg: F,
) -> Result<DocumentRecord, AppError>
where
    F: FnOnce(DocumentRecord) -> Fut,
    Fut: Future<Output = Result<(), AppError>>,
{
    let schema = schemas::get_latest_published(db, scope_id, schema_name)
        .await?
        .ok_or_else(|| schema_not_found_422(scope_id, schema_name, None))?;

    validate_payload_or_422(&schema.fields, &payload)?;

    let previous = docs.get_doc(doc_id).await?;
    let mut candidate = DocumentRecord::new(
        doc_id,
        doc_type,
        scope_id,
        &schema.schema_name,
        schema.version,
        payload,
    );
    candidate.rev = previous.as_ref().and_then(|d| d.rev.clone());
    let stored = docs.put_doc(&candidate).await?;

    if let Err(err) = persist_pg(stored.clone()).await {
        match previous {
            Some(mut prev) => {
                prev.rev = stored.rev.clone();
                if let Err(restore_err) = docs.put_doc(&prev).await {
                    logs::warning(
                        "couchdb",
                        &format!("Failed to restore document {}: {}", doc_id, restore_err),
                    );
                }
            }
            None => {
                if let Err(cleanup_err) = docs.delete_doc(&stored.id).await {
                    logs::warning(
                        "couchdb",
                        &format!(
                            "Failed to clean orphan document {}: {}",
                            stored.id, cleanup_err
                        ),
                    );
                }
            }
        }
        return Err(err);
    }

    Ok(stored)
}

/// Production CouchDB HTTP client.
pub struct CouchDocumentStore {
    client: Client,
    base_url: String,
    database: String,
    user: Option<String>,
    password: Option<String>,
}

impl CouchDocumentStore {
    pub fn new(
        base_url: &str,
        database: &str,
        user: Option<String>,
        password: Option<String>,
    ) -> Result<Self, AppError> {
        let client = Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|err| AppError::Internal(format!("CouchDB client init failed: {err}")))?;
        Ok(Self {
            client,
            base_url: base_url.trim_end_matches('/').to_owned(),
            database: database.to_owned(),
            user,
            password,
        })
    }

    fn doc_url(&self, id: &str) -> String {
        format!("{}/{}/{}", self.base_url, self.database, id)
    }

    fn with_auth(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.user {
            Some(user) => req.basic_auth(user, self.password.as_deref()),
            None => req,
        }
    }
}

#[derive(Deserialize)]
struct CouchPutResponse {
    id: String,
    rev: String,
}

impl DocumentStore for CouchDocumentStore {
    fn put_doc<'a>(&'a self, doc: &'a DocumentRecord) -> StoreFuture<'a, DocumentRecord> {
        Box::pin(async move {
            let resp = self
                .with_auth(self.client.put(self.doc_url(&doc.id)))
                .json(doc)
                .send()
                .await
                .map_err(|err| AppError::Unavailable {
                    text: format!("CouchDB write failed: {err}"),
                    details: None,
                })?;

            if resp.status() == StatusCode::CONFLICT {
                return Err(AppError::Conflict {
                    code: "document_conflict",
                    text: "CouchDB document revision conflict.".into(),
                    details: None,
                });
            }
            if !resp.status().is_success() {
                return Err(AppError::Unavailable {
                    text: format!("CouchDB returned HTTP {}", resp.status()),
                    details: None,
                });
            }

            let meta: CouchPutResponse =
                resp.json().await.map_err(|err| AppError::Unavailable {
                    text: format!("Invalid CouchDB response: {err}"),
                    details: None,
                })?;
            let mut stored = doc.clone();
            stored.id = meta.id;
            stored.rev = Some(meta.rev);
            Ok(stored)
        })
    }

    fn get_doc<'a>(&'a self, id: &'a str) -> StoreFuture<'a, Option<DocumentRecord>> {
        Box::pin(async move {
            let resp = self
                .with_auth(self.client.get(self.doc_url(id)))
                .send()
                .await
                .map_err(|err| AppError::Unavailable {
                    text: format!("CouchDB read failed: {err}"),
                    details: None,
                })?;

            if resp.status() == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if !resp.status().is_success() {
                return Err(AppError::Unavailable {
                    text: format!("CouchDB returned HTTP {}", resp.status()),
                    details: None,
                });
            }
            let doc = resp
                .json::<DocumentRecord>()
                .await
                .map_err(|err| AppError::Unavailable {
                    text: format!("Invalid CouchDB document JSON: {err}"),
                    details: None,
                })?;
            Ok(Some(doc))
        })
    }

    fn delete_doc<'a>(&'a self, id: &'a str) -> StoreFuture<'a, bool> {
        Box::pin(async move {
            let Some(existing) = self.get_doc(id).await? else {
                return Ok(false);
            };
            let Some(rev) = existing.rev else {
                return Ok(false);
            };
            let resp = self
                .with_auth(self.client.delete(self.doc_url(id)))
                .query(&[("rev", rev)])
                .send()
                .await
                .map_err(|err| AppError::Unavailable {
                    text: format!("CouchDB delete failed: {err}"),
                    details: None,
                })?;
            if resp.status() == StatusCode::NOT_FOUND {
                return Ok(false);
            }
            if !resp.status().is_success() {
                return Err(AppError::Unavailable {
                    text: format!("CouchDB delete returned HTTP {}", resp.status()),
                    details: None,
                });
            }
            Ok(true)
        })
    }

    fn check_ready(&self) -> StoreFuture<'_, ()> {
        Box::pin(async move {
            let url = format!("{}/{}", self.base_url, self.database);
            let resp = self
                .with_auth(self.client.get(url))
                .send()
                .await
                .map_err(|err| AppError::Unavailable {
                    text: format!("CouchDB readiness probe failed: {err}"),
                    details: None,
                })?;
            if resp.status().is_success() {
                Ok(())
            } else {
                Err(AppError::Unavailable {
                    text: format!("CouchDB readiness returned HTTP {}", resp.status()),
                    details: None,
                })
            }
        })
    }
}

/// Thread-safe in-memory CouchDB double for isolated tests.
#[derive(Default)]
pub struct MemoryDocumentStore {
    docs: RwLock<HashMap<String, DocumentRecord>>,
    fail_puts: AtomicBool,
}

impl MemoryDocumentStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_fail_puts(&self, fail: bool) {
        self.fail_puts.store(fail, Ordering::SeqCst);
    }

    pub fn len(&self) -> usize {
        self.docs.read().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl DocumentStore for MemoryDocumentStore {
    fn put_doc<'a>(&'a self, doc: &'a DocumentRecord) -> StoreFuture<'a, DocumentRecord> {
        Box::pin(async move {
            if self.fail_puts.load(Ordering::SeqCst) {
                return Err(AppError::Unavailable {
                    text: "Simulated CouchDB write failure.".into(),
                    details: None,
                });
            }
            let mut stored = doc.clone();
            stored.rev = Some("1-memory".to_owned());
            self.docs
                .write()
                .unwrap()
                .insert(stored.id.clone(), stored.clone());
            Ok(stored)
        })
    }

    fn get_doc<'a>(&'a self, id: &'a str) -> StoreFuture<'a, Option<DocumentRecord>> {
        Box::pin(async move { Ok(self.docs.read().unwrap().get(id).cloned()) })
    }

    fn delete_doc<'a>(&'a self, id: &'a str) -> StoreFuture<'a, bool> {
        Box::pin(async move { Ok(self.docs.write().unwrap().remove(id).is_some()) })
    }

    fn check_ready(&self) -> StoreFuture<'_, ()> {
        Box::pin(async move {
            if self.fail_puts.load(Ordering::SeqCst) {
                Err(AppError::Unavailable {
                    text: "Simulated CouchDB unavailability.".into(),
                    details: None,
                })
            } else {
                Ok(())
            }
        })
    }
}
