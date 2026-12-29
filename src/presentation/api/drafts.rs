//! HTTP handlers for synchronized `ai_task_drafts` review, edit, apply, and discard flows.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
    response::Response,
};
use serde::{Deserialize, Deserializer};

use crate::{
    core::{error::AppError, response::json_envelope},
    domain::{
        models::drafts::DraftTaskItem,
        services::drafts::{self as svc, ApplyDraftInput, CreateDraftInput, UpdateDraftInput},
    },
    presentation::api::{AppState, auth::AuthContext},
};

#[derive(Debug, Deserialize)]
pub struct CreateDraftRequest {
    pub draft_kind: Option<String>,
    #[serde(alias = "source_resource_id")]
    pub source_note_id: Option<String>,
    pub model_id: String,
    pub source_excerpt: Option<String>,
    pub items: Option<Vec<DraftTaskItem>>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub suggested_start_date: Option<String>,
    pub suggested_due_date: Option<String>,
    pub confidence: Option<f64>,
    pub priority: Option<i32>,
    pub is_important: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateDraftRequest {
    pub draft_kind: Option<String>,
    pub model_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub source_excerpt: Option<Option<String>>,
    pub items: Option<Vec<DraftTaskItem>>,
}

#[derive(Debug, Deserialize)]
pub struct ListDraftsQuery {
    pub status: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct ApplyDraftRequest {
    pub workspace_id: Option<String>,
    pub list_id: Option<String>,
    pub selected_indices: Option<Vec<usize>>,
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

pub async fn create_draft(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Json(body): Json<CreateDraftRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let items = match body.items {
        Some(items) => items,
        None => match body.title {
            Some(title) => vec![DraftTaskItem {
                title,
                description: body.description,
                suggested_start_date: body.suggested_start_date,
                suggested_due_date: body.suggested_due_date,
                source_excerpt: body.source_excerpt.clone(),
                confidence: body.confidence,
                priority: body.priority,
                is_important: body.is_important,
                subtasks: Vec::new(),
                target_workspace_id: None,
                target_project_id: None,
                target_list_id: None,
                target_list_group_id: None,
                target_parent_task_id: None,
                role_ids: Vec::new(),
                goal_ids: Vec::new(),
                link_confidence: None,
                link_reason: None,
                link_candidates: Vec::new(),
            }],
            None => Vec::new(),
        },
    };
    let draft = svc::create_draft(
        db,
        docs,
        &state.settings,
        &ctx,
        CreateDraftInput {
            draft_kind: body.draft_kind,
            source_note_id: body.source_note_id,
            model_id: body.model_id,
            source_excerpt: body.source_excerpt,
            items,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "draft_created",
        "AI task draft created.",
        None,
        serde_json::json!({ "draft": draft }),
    ))
}

pub async fn list_drafts(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Query(query): Query<ListDraftsQuery>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let drafts = svc::list_drafts(db, &ctx, query.status).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "drafts_listed",
        "AI task drafts retrieved.",
        None,
        serde_json::json!({ "drafts": drafts }),
    ))
}

pub async fn get_draft(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(draft_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let draft = svc::get_draft_detail(db, docs, &ctx, &draft_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "draft_retrieved",
        "AI task draft retrieved.",
        None,
        serde_json::json!({ "draft": draft }),
    ))
}

pub async fn update_draft(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(draft_id): Path<String>,
    Json(body): Json<UpdateDraftRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let draft = svc::update_draft(
        db,
        docs,
        &state.settings,
        &ctx,
        &draft_id,
        UpdateDraftInput {
            draft_kind: body.draft_kind,
            model_id: body.model_id,
            source_excerpt: body.source_excerpt,
            items: body.items,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "draft_updated",
        "AI task draft updated.",
        None,
        serde_json::json!({ "draft": draft }),
    ))
}

pub async fn apply_draft(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(draft_id): Path<String>,
    body: Option<Json<ApplyDraftRequest>>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let req = body.map(|Json(b)| b).unwrap_or_default();
    let result = svc::apply_draft(
        db,
        docs,
        state.cache_store(),
        &ctx,
        &draft_id,
        ApplyDraftInput {
            workspace_id: req.workspace_id,
            list_id: req.list_id,
            selected_indices: req.selected_indices,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "draft_applied",
        "AI task draft applied.",
        None,
        result,
    ))
}

pub async fn discard_draft(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(draft_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let draft = svc::discard_draft(db, &ctx, &draft_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "draft_discarded",
        "AI task draft discarded.",
        None,
        serde_json::json!({ "draft": draft }),
    ))
}

pub async fn get_ai_catalog(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let catalog = svc::get_ai_catalog(db, &ctx).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "ai_catalog_retrieved",
        "Closed AI catalog retrieved.",
        None,
        catalog,
    ))
}
