//! HTTP handlers for FSM task attachments.

use std::sync::Arc;

use axum::{
    extract::{Multipart, Path, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};

use crate::{
    core::{error::AppError, response::json_envelope},
    domain::services::tasks as svc,
    presentation::api::{AppState, auth::AuthContext},
};

pub async fn upload_attachment(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
    mut multipart: Multipart,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let media = state.require_media()?;

    let mut filename = String::from("attachment.bin");
    let mut content_type = String::from("application/octet-stream");
    let mut file_bytes: Option<Vec<u8>> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|err| AppError::bad_request(format!("Invalid multipart payload: {err}")))?
    {
        if field.name() == Some("file") {
            if let Some(name) = field.file_name() {
                filename = name.to_owned();
            }
            if let Some(ct) = field.content_type() {
                content_type = ct.to_owned();
            }
            let bytes = field
                .bytes()
                .await
                .map_err(|err| AppError::bad_request(format!("Failed reading upload: {err}")))?;
            file_bytes = Some(bytes.to_vec());
            break;
        }
    }

    let bytes = file_bytes.ok_or_else(|| AppError::Validation {
        text: "Multipart field 'file' is required.".into(),
        details: Some(serde_json::json!({ "field": "file" })),
    })?;

    let attachment =
        svc::upload_attachment(db, media, &ctx, &task_id, &filename, &content_type, bytes).await?;

    Ok(json_envelope(
        StatusCode::CREATED,
        "attachment_uploaded",
        "Attachment uploaded.",
        None,
        serde_json::json!({ "attachment": attachment }),
    ))
}

pub async fn list_attachments(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let attachments = svc::list_attachments(db, &ctx, &task_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "attachments_listed",
        "Attachments retrieved.",
        None,
        serde_json::json!({ "attachments": attachments }),
    ))
}

pub async fn download_attachment(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(attachment_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let media = state.require_media()?;
    let (att, bytes, content_type) =
        svc::download_attachment(db, media, &ctx, &attachment_id).await?;

    let mut response = (StatusCode::OK, bytes).into_response();
    if let Ok(ct) = HeaderValue::from_str(&content_type) {
        response.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    let clean_name = att.filename.replace(['"', '\r', '\n'], "_");
    if let Ok(disp) = HeaderValue::from_str(&format!("inline; filename=\"{clean_name}\"")) {
        response
            .headers_mut()
            .insert(header::CONTENT_DISPOSITION, disp);
    }
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}

pub async fn delete_attachment(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(attachment_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let media = state.require_media()?;
    svc::delete_attachment(db, media, &ctx, &attachment_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "attachment_deleted",
        "Attachment deleted.",
        None,
        serde_json::json!({ "attachment_id": attachment_id }),
    ))
}
