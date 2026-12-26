//! Application error type mapped to HTTP status codes and Option 2 JSON envelopes.

use axum::{
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::Value;
use thiserror::Error;

use crate::core::{logs, response::json_envelope};

/// Structured backend error mapped to Option 2 JSON responses.
#[derive(Debug, Error)]
pub enum AppError {
    #[error("{text}")]
    BadRequest {
        code: &'static str,
        text: String,
        details: Option<Value>,
    },

    #[error("{0}")]
    Unauthorized(String),

    #[error("{0}")]
    Forbidden(String),

    #[error("{text}")]
    ForbiddenCode {
        code: &'static str,
        text: String,
        details: Option<Value>,
    },

    #[error("{0}")]
    NotFound(String),

    #[error("{text}")]
    Conflict {
        code: &'static str,
        text: String,
        details: Option<Value>,
    },

    #[error("{text}")]
    Validation {
        text: String,
        details: Option<Value>,
    },

    #[error("{text}")]
    Unprocessable {
        code: &'static str,
        text: String,
        details: Option<Value>,
    },

    #[error("{text}")]
    Unavailable {
        text: String,
        details: Option<Value>,
    },

    #[error("Internal error: {0}")]
    Internal(String),
}

impl AppError {
    pub fn bad_request(text: impl Into<String>) -> Self {
        Self::BadRequest {
            code: "bad_request",
            text: text.into(),
            details: None,
        }
    }

    pub fn not_found(text: impl Into<String>) -> Self {
        Self::NotFound(text.into())
    }

    pub fn status(&self) -> StatusCode {
        match self {
            Self::BadRequest { .. } => StatusCode::BAD_REQUEST,
            Self::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            Self::Forbidden(_) | Self::ForbiddenCode { .. } => StatusCode::FORBIDDEN,
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::Conflict { .. } => StatusCode::CONFLICT,
            Self::Validation { .. } | Self::Unprocessable { .. } => {
                StatusCode::UNPROCESSABLE_ENTITY
            }
            Self::Unavailable { .. } => StatusCode::SERVICE_UNAVAILABLE,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::BadRequest { code, .. } => code,
            Self::Unauthorized(_) => "unauthorized",
            Self::Forbidden(_) => "forbidden",
            Self::ForbiddenCode { code, .. } => code,
            Self::NotFound(_) => "not_found",
            Self::Conflict { code, .. } => code,
            Self::Validation { .. } => "validation_failed",
            Self::Unprocessable { code, .. } => code,
            Self::Unavailable { .. } => "service_unavailable",
            Self::Internal(_) => "internal_error",
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = self.status();
        let code = self.code();

        let (text, details) = match self {
            Self::Internal(internal_msg) => {
                logs::error("error", &format!("{code}: {internal_msg}"));
                ("An unexpected server error occurred.".to_owned(), None)
            }
            Self::Unavailable { text, details } => {
                logs::warning("error", &format!("{code}: {text}"));
                (text, details)
            }
            Self::BadRequest { text, details, .. }
            | Self::ForbiddenCode { text, details, .. }
            | Self::Conflict { text, details, .. }
            | Self::Validation { text, details }
            | Self::Unprocessable { text, details, .. } => (text, details),
            Self::Unauthorized(text) | Self::Forbidden(text) | Self::NotFound(text) => (text, None),
        };

        let mut response = json_envelope(status, code, text, details, Value::Null);
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
        response
    }
}

impl From<sqlx::Error> for AppError {
    fn from(err: sqlx::Error) -> Self {
        match err {
            sqlx::Error::PoolTimedOut
            | sqlx::Error::PoolClosed
            | sqlx::Error::Io(_)
            | sqlx::Error::Tls(_) => Self::Unavailable {
                text: "Database storage is temporarily unavailable.".into(),
                details: None,
            },
            other => Self::Internal(format!("Database error: {other}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use serde_json::json;

    #[tokio::test]
    async fn internal_error_hides_raw_message_and_uses_option_2_envelope() {
        let resp =
            AppError::Internal("postgres://secret:pass@host/db failed".into()).into_response();
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "private, no-store"
        );
        let body = to_bytes(resp.into_body(), 16_384).await.unwrap();
        let parsed: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed["message"]["code"], "internal_error");
        assert!(parsed["message"].get("details").is_none());
        assert_eq!(parsed["data"], Value::Null);
        assert!(
            !parsed["message"]["text"]
                .as_str()
                .unwrap()
                .contains("secret")
        );
    }

    #[tokio::test]
    async fn conflict_error_preserves_structured_details() {
        let resp = AppError::Conflict {
            code: "revision_conflict",
            text: "The task changed after you opened it.".into(),
            details: Some(json!({"submitted_revision": 4, "current_revision": 5})),
        }
        .into_response();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let body = to_bytes(resp.into_body(), 16_384).await.unwrap();
        let parsed: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed["message"]["code"], "revision_conflict");
        assert_eq!(parsed["message"]["details"]["current_revision"], 5);
        assert_eq!(parsed["data"], Value::Null);
    }
}
