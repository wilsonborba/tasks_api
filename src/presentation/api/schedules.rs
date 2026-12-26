//! HTTP handlers for flexible task schedules, occurrence completion, and reminders/alarms.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
    response::Response,
};
use serde::Deserialize;

use crate::{
    core::{error::AppError, response::json_envelope},
    domain::services::schedules::{self as svc, ScheduleSpec},
    presentation::api::{AppState, auth::AuthContext},
};

#[derive(Debug, Deserialize)]
pub struct CompleteOccurrenceRequest {
    pub completed_at: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateReminderRequest {
    pub remind_at: String,
    pub kind: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateReminderRequest {
    pub remind_at: Option<String>,
    pub status: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DueRemindersQuery {
    pub as_of: Option<String>,
}

pub async fn set_schedule(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
    Json(body): Json<ScheduleSpec>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let result =
        svc::set_task_schedule(db, docs, state.cache_store(), &ctx, &task_id, body).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "schedule_updated",
        "Task schedule updated.",
        None,
        result,
    ))
}

pub async fn get_schedule(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let result = svc::get_task_schedule(db, docs, &ctx, &task_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "schedule_retrieved",
        "Task schedule retrieved.",
        None,
        result,
    ))
}

pub async fn complete_occurrence(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
    body: Option<Json<CompleteOccurrenceRequest>>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let completed_at = body.and_then(|Json(b)| b.completed_at);
    let result =
        svc::complete_occurrence(db, docs, state.cache_store(), &ctx, &task_id, completed_at)
            .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "occurrence_completed",
        "Task occurrence completed.",
        None,
        result,
    ))
}

pub async fn create_reminder(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
    Json(body): Json<CreateReminderRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let reminder = svc::create_reminder(db, &ctx, &task_id, &body.remind_at, body.kind).await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "reminder_created",
        "Reminder created.",
        None,
        serde_json::json!({ "reminder": reminder }),
    ))
}

pub async fn list_task_reminders(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let reminders = svc::list_task_reminders(db, &ctx, &task_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "reminders_listed",
        "Task reminders retrieved.",
        None,
        serde_json::json!({ "reminders": reminders }),
    ))
}

pub async fn update_reminder(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(reminder_id): Path<String>,
    Json(body): Json<UpdateReminderRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let reminder =
        svc::update_reminder(db, &ctx, &reminder_id, body.remind_at, body.status).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "reminder_updated",
        "Reminder updated.",
        None,
        serde_json::json!({ "reminder": reminder }),
    ))
}

pub async fn delete_reminder(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(reminder_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::delete_reminder(db, &ctx, &reminder_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "reminder_deleted",
        "Reminder deleted.",
        None,
        serde_json::json!({ "reminder_id": reminder_id }),
    ))
}

pub async fn list_due_reminders(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Query(query): Query<DueRemindersQuery>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let reminders = svc::list_due_reminders(db, &ctx, query.as_of).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "due_reminders_listed",
        "Due reminders retrieved.",
        None,
        serde_json::json!({ "reminders": reminders }),
    ))
}
