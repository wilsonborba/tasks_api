//! HTTP handlers for separate optional Goals (`goals`, `goal_links`) and automatic progress rollup.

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
        models::planning::GoalMilestone,
        services::goals::{self as svc, CreateGoalInput, UpdateGoalInput},
    },
    presentation::api::{AppState, auth::AuthContext},
};

#[derive(Debug, Deserialize)]
pub struct CreateGoalRequest {
    pub workspace_id: Option<String>,
    pub parent_goal_id: Option<String>,
    pub user_role_id: Option<String>,
    pub title: String,
    pub horizon: Option<String>,
    pub horizon_key: Option<String>,
    pub target_value: Option<f64>,
    pub current_value: Option<f64>,
    pub unit: Option<String>,
    pub vision: Option<String>,
    pub success_criteria: Option<String>,
    pub milestones: Option<Vec<GoalMilestone>>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateGoalRequest {
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub parent_goal_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub user_role_id: Option<Option<String>>,
    pub title: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub horizon: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub horizon_key: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub target_value: Option<Option<f64>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub current_value: Option<Option<f64>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub unit: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub vision: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub success_criteria: Option<Option<String>>,
    pub milestones: Option<Vec<GoalMilestone>>,
}

#[derive(Debug, Deserialize)]
pub struct GoalListQuery {
    pub workspace_id: Option<String>,
    pub horizon: Option<String>,
    pub horizon_key: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AddGoalLinkRequest {
    pub target_type: String,
    pub target_id: String,
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

pub async fn create_goal(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Json(body): Json<CreateGoalRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let goal = svc::create_goal(
        db,
        docs,
        &ctx,
        CreateGoalInput {
            workspace_id: body.workspace_id,
            parent_goal_id: body.parent_goal_id,
            user_role_id: body.user_role_id,
            title: body.title,
            horizon: body.horizon,
            horizon_key: body.horizon_key,
            target_value: body.target_value,
            current_value: body.current_value,
            unit: body.unit,
            vision: body.vision,
            success_criteria: body.success_criteria,
            milestones: body.milestones,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "goal_created",
        "Goal created.",
        None,
        serde_json::json!({ "goal": goal }),
    ))
}

pub async fn list_goals(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Query(query): Query<GoalListQuery>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let goals = svc::list_goals(
        db,
        &ctx,
        query.horizon,
        query.horizon_key,
        query.workspace_id,
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "goals_listed",
        "Goals retrieved.",
        None,
        serde_json::json!({ "goals": goals }),
    ))
}

pub async fn get_goal(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(goal_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let goal = svc::get_goal_detail(db, docs, &ctx, &goal_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "goal_retrieved",
        "Goal retrieved.",
        None,
        serde_json::json!({ "goal": goal }),
    ))
}

pub async fn update_goal(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(goal_id): Path<String>,
    Json(body): Json<UpdateGoalRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let goal = svc::update_goal(
        db,
        docs,
        &ctx,
        &goal_id,
        UpdateGoalInput {
            parent_goal_id: body.parent_goal_id,
            user_role_id: body.user_role_id,
            title: body.title,
            horizon: body.horizon,
            horizon_key: body.horizon_key,
            target_value: body.target_value,
            current_value: body.current_value,
            unit: body.unit,
            vision: body.vision,
            success_criteria: body.success_criteria,
            milestones: body.milestones,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "goal_updated",
        "Goal updated.",
        None,
        serde_json::json!({ "goal": goal }),
    ))
}

pub async fn delete_goal(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(goal_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    svc::delete_goal(db, docs, &ctx, &goal_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "goal_deleted",
        "Goal deleted.",
        None,
        serde_json::json!({ "deleted": true }),
    ))
}

pub async fn list_goal_links(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(goal_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let links = svc::list_goal_links(db, &ctx, &goal_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "goal_links_listed",
        "Goal links retrieved.",
        None,
        serde_json::json!({ "links": links }),
    ))
}

pub async fn add_goal_link(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(goal_id): Path<String>,
    Json(body): Json<AddGoalLinkRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let link = svc::add_goal_link(db, &ctx, &goal_id, body.target_type, body.target_id).await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "goal_link_created",
        "Goal link created.",
        None,
        serde_json::json!({ "link": link }),
    ))
}

pub async fn remove_goal_link(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((goal_id, target_type, target_id)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::remove_goal_link(db, &ctx, &goal_id, target_type, target_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "goal_link_removed",
        "Goal link removed.",
        None,
        serde_json::json!({ "deleted": true }),
    ))
}
