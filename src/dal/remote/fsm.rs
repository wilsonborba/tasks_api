//! Dedicated `tasks` namespace FSM binary media client and in-memory test double.

use std::{collections::HashMap, future::Future, pin::Pin, sync::RwLock, time::Duration};

use reqwest::{Client, StatusCode, multipart};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::core::error::AppError;

pub type MediaFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, AppError>> + Send + 'a>>;

/// Metadata returned after storing binary content in FSM.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UploadedMedia {
    pub key: String,
    pub size_bytes: usize,
    pub content_type: String,
}

/// Abstract media storage interface for attachment uploads, reads, and deletes.
pub trait MediaStore: Send + Sync {
    fn upload<'a>(
        &'a self,
        album: &'a str,
        filename: &'a str,
        content_type: &'a str,
        bytes: Vec<u8>,
    ) -> MediaFuture<'a, UploadedMedia>;

    fn download<'a>(&'a self, key: &'a str) -> MediaFuture<'a, Option<(Vec<u8>, String)>>;

    fn delete<'a>(&'a self, key: &'a str) -> MediaFuture<'a, bool>;

    fn check_ready(&self) -> MediaFuture<'_, ()>;
}

/// HTTP client talking to FSM using the dedicated `tasks` namespace and private key.
pub struct FsmMediaClient {
    client: Client,
    base_url: String,
    app_name: String,
    app_key: String,
}

impl FsmMediaClient {
    pub fn new(
        base_url: &str,
        app_name: impl Into<String>,
        app_key: impl Into<String>,
    ) -> Result<Self, AppError> {
        let client = Client::builder()
            .timeout(Duration::from_secs(90))
            .build()
            .map_err(|err| AppError::Internal(format!("FSM client init failed: {err}")))?;
        Ok(Self {
            client,
            base_url: base_url.trim_end_matches('/').to_owned(),
            app_name: app_name.into(),
            app_key: app_key.into(),
        })
    }

    fn media_base(&self) -> String {
        format!("{}/{}/media", self.base_url, self.app_name)
    }
}

impl MediaStore for FsmMediaClient {
    fn upload<'a>(
        &'a self,
        album: &'a str,
        filename: &'a str,
        content_type: &'a str,
        bytes: Vec<u8>,
    ) -> MediaFuture<'a, UploadedMedia> {
        Box::pin(async move {
            let size_bytes = bytes.len();
            let part = multipart::Part::bytes(bytes)
                .file_name(filename.to_owned())
                .mime_str(content_type)
                .map_err(|err| AppError::bad_request(format!("Invalid content_type: {err}")))?;
            let form = multipart::Form::new()
                .text("album", album.to_owned())
                .text("force", "false")
                .part("file", part);

            let resp = self
                .client
                .post(self.media_base())
                .bearer_auth(&self.app_key)
                .multipart(form)
                .send()
                .await
                .map_err(|err| AppError::Unavailable {
                    text: format!("FSM upload failed: {err}"),
                    details: None,
                })?;

            if !resp.status().is_success() {
                return Err(AppError::Unavailable {
                    text: format!("FSM upload returned HTTP {}", resp.status()),
                    details: None,
                });
            }

            let body: serde_json::Value =
                resp.json().await.map_err(|err| AppError::Unavailable {
                    text: format!("Invalid FSM upload response: {err}"),
                    details: None,
                })?;
            let key = body["item"]["key"]
                .as_str()
                .filter(|v| !v.is_empty())
                .ok_or_else(|| AppError::Unavailable {
                    text: "FSM response did not return item.key.".into(),
                    details: None,
                })?;

            Ok(UploadedMedia {
                key: key.to_owned(),
                size_bytes,
                content_type: content_type.to_owned(),
            })
        })
    }

    fn download<'a>(&'a self, key: &'a str) -> MediaFuture<'a, Option<(Vec<u8>, String)>> {
        Box::pin(async move {
            let url = format!("{}/{}", self.media_base(), key);
            let resp = self
                .client
                .get(url)
                .bearer_auth(&self.app_key)
                .send()
                .await
                .map_err(|err| AppError::Unavailable {
                    text: format!("FSM download failed: {err}"),
                    details: None,
                })?;
            if resp.status() == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if !resp.status().is_success() {
                return Err(AppError::Unavailable {
                    text: format!("FSM download returned HTTP {}", resp.status()),
                    details: None,
                });
            }
            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("application/octet-stream")
                .to_owned();
            let bytes = resp.bytes().await.map_err(|err| AppError::Unavailable {
                text: format!("FSM body read failed: {err}"),
                details: None,
            })?;
            Ok(Some((bytes.to_vec(), content_type)))
        })
    }

    fn delete<'a>(&'a self, key: &'a str) -> MediaFuture<'a, bool> {
        Box::pin(async move {
            let url = format!("{}/{}", self.media_base(), key);
            let resp = self
                .client
                .delete(url)
                .bearer_auth(&self.app_key)
                .send()
                .await
                .map_err(|err| AppError::Unavailable {
                    text: format!("FSM delete failed: {err}"),
                    details: None,
                })?;
            if resp.status() == StatusCode::NOT_FOUND {
                return Ok(false);
            }
            if !resp.status().is_success() {
                return Err(AppError::Unavailable {
                    text: format!("FSM delete returned HTTP {}", resp.status()),
                    details: None,
                });
            }
            Ok(true)
        })
    }

    fn check_ready(&self) -> MediaFuture<'_, ()> {
        Box::pin(async move {
            let url = format!("{}/health", self.base_url);
            let resp = self
                .client
                .get(url)
                .send()
                .await
                .map_err(|err| AppError::Unavailable {
                    text: format!("FSM readiness probe failed: {err}"),
                    details: None,
                })?;
            if resp.status().is_success() {
                Ok(())
            } else {
                Err(AppError::Unavailable {
                    text: format!("FSM readiness returned HTTP {}", resp.status()),
                    details: None,
                })
            }
        })
    }
}

/// Thread-safe in-memory FSM double for isolated tests.
#[derive(Default)]
pub struct MemoryMediaStore {
    blobs: RwLock<HashMap<String, (Vec<u8>, String)>>,
}

impl MemoryMediaStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.blobs.read().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl MediaStore for MemoryMediaStore {
    fn upload<'a>(
        &'a self,
        album: &'a str,
        filename: &'a str,
        content_type: &'a str,
        bytes: Vec<u8>,
    ) -> MediaFuture<'a, UploadedMedia> {
        Box::pin(async move {
            let size_bytes = bytes.len();
            let key = format!("{album}/{}-{}", Uuid::new_v4(), filename);
            self.blobs
                .write()
                .unwrap()
                .insert(key.clone(), (bytes, content_type.to_owned()));
            Ok(UploadedMedia {
                key,
                size_bytes,
                content_type: content_type.to_owned(),
            })
        })
    }

    fn download<'a>(&'a self, key: &'a str) -> MediaFuture<'a, Option<(Vec<u8>, String)>> {
        Box::pin(async move { Ok(self.blobs.read().unwrap().get(key).cloned()) })
    }

    fn delete<'a>(&'a self, key: &'a str) -> MediaFuture<'a, bool> {
        Box::pin(async move { Ok(self.blobs.write().unwrap().remove(key).is_some()) })
    }

    fn check_ready(&self) -> MediaFuture<'_, ()> {
        Box::pin(async move { Ok(()) })
    }
}
