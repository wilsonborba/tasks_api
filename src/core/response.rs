//! Standard Option 2 JSON response envelope helpers.

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Application outcome metadata inside the Option 2 response envelope.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MessageEnvelope {
    pub code: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

/// Canonical Option 2 API response wrapper (`{"message": ..., "data": ...}`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ApiResponse<T> {
    pub message: MessageEnvelope,
    pub data: T,
}

impl<T> ApiResponse<T> {
    pub fn new(code: impl Into<String>, text: impl Into<String>, data: T) -> Self {
        Self {
            message: MessageEnvelope {
                code: code.into(),
                text: text.into(),
                details: None,
            },
            data,
        }
    }

    pub fn with_details(
        code: impl Into<String>,
        text: impl Into<String>,
        details: Value,
        data: T,
    ) -> Self {
        Self {
            message: MessageEnvelope {
                code: code.into(),
                text: text.into(),
                details: Some(details),
            },
            data,
        }
    }
}

/// Build an Axum HTTP response with an Option 2 JSON envelope.
pub fn json_envelope<T: Serialize>(
    status: StatusCode,
    code: impl Into<String>,
    text: impl Into<String>,
    details: Option<Value>,
    data: T,
) -> Response {
    let envelope = match details {
        Some(details) => ApiResponse::with_details(code, text, details, data),
        None => ApiResponse::new(code, text, data),
    };
    (status, Json(envelope)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn omits_details_when_none_and_includes_when_some() {
        let simple = serde_json::to_value(ApiResponse::new(
            "version_retrieved",
            "Tasks backend version retrieved.",
            json!({"app_id": "tasks"}),
        ))
        .unwrap();
        assert!(simple["message"].get("details").is_none());
        assert_eq!(simple["message"]["code"], "version_retrieved");
        assert_eq!(simple["data"]["app_id"], "tasks");

        let detailed = serde_json::to_value(ApiResponse::with_details(
            "revision_conflict",
            "Task changed after you opened it.",
            json!({"submitted_revision": 1, "current_revision": 2}),
            Value::Null,
        ))
        .unwrap();
        assert_eq!(detailed["message"]["details"]["current_revision"], 2);
        assert_eq!(detailed["data"], Value::Null);
    }
}
