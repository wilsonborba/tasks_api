//! Unified flexible schedule engine, occurrence rollover, and reminder/alarm services (T2.19).

use chrono::{
    DateTime, Datelike, Duration, FixedOffset, Months, NaiveDate, NaiveTime, TimeZone, Utc,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    core::error::AppError,
    dal::{
        local::{db::Db, reminders as rem_dal, schemas, tasks as tasks_dal},
        remote::{
            couchdb::{DocumentStore, upsert_validated_document},
            redis_cache::CacheStore,
        },
    },
    domain::{
        models::{
            auth::RequestContext,
            tasks::{REMINDER_KINDS, REMINDER_STATUSES, TaskReminder, TaskSummary},
        },
        services::{
            policy::AccessAction, tasks::invalidate_task_caches,
            workspaces::load_authorized_workspace,
        },
    },
};

pub const SCHEDULE_MODES: &[&str] = &["none", "single", "interval", "custom_dates", "custom_cycle"];
pub const INTERVAL_UNITS: &[&str] = &["day", "week", "month", "semester", "year"];
pub const ADVANCE_MODES: &[&str] = &["calendar", "after_completion"];
pub const LOOP_MODES: &[&str] = &["restart", "hold_last"];

/// Flexible schedule specification validated by `schedule_spec` and stored in CouchDB.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScheduleSpec {
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_n: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weekdays: Option<Vec<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub month_days: Option<Vec<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_dates: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycle_offsets: Option<Vec<i64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advance_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_yearly: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycle_index: Option<i64>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TaskScheduleState {
    pub task: TaskSummary,
    pub schedule: ScheduleSpec,
    pub next_due_at: Option<String>,
}

fn ict_offset() -> FixedOffset {
    FixedOffset::east_opt(7 * 3600).unwrap()
}

fn now_ict() -> DateTime<FixedOffset> {
    Utc::now().with_timezone(&ict_offset())
}

fn parse_rfc3339(field: &str, raw: &str) -> Result<DateTime<FixedOffset>, AppError> {
    DateTime::parse_from_rfc3339(raw.trim()).map_err(|_| AppError::Validation {
        text: format!("Field '{field}' must be a valid RFC 3339 datetime."),
        details: Some(json!({ "field": field })),
    })
}

fn parse_date_or_datetime(
    raw: &str,
    fallback_time: NaiveTime,
    offset: FixedOffset,
) -> Result<DateTime<FixedOffset>, AppError> {
    let trimmed = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Ok(dt);
    }
    if let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        let naive = date.and_time(fallback_time);
        return offset
            .from_local_datetime(&naive)
            .single()
            .ok_or_else(|| AppError::Validation {
                text: format!("Invalid date '{trimmed}'."),
                details: Some(json!({ "field": "custom_dates" })),
            });
    }
    Err(AppError::Validation {
        text: format!("Invalid date or datetime '{trimmed}' in custom_dates."),
        details: Some(json!({ "field": "custom_dates" })),
    })
}

fn validate_spec(spec: &ScheduleSpec) -> Result<(), AppError> {
    if !SCHEDULE_MODES.contains(&spec.mode.as_str()) {
        return Err(AppError::Validation {
            text: format!(
                "Field 'mode' must be one of: {}.",
                SCHEDULE_MODES.join(", ")
            ),
            details: Some(json!({ "field": "mode" })),
        });
    }

    if let Some(adv) = spec.advance_mode.as_deref()
        && !ADVANCE_MODES.contains(&adv)
    {
        return Err(AppError::Validation {
            text: "Field 'advance_mode' must be 'calendar' or 'after_completion'.".into(),
            details: Some(json!({ "field": "advance_mode" })),
        });
    }

    if let Some(start) = spec.start_at.as_deref() {
        parse_rfc3339("start_at", start)?;
    }

    match spec.mode.as_str() {
        "none" => Ok(()),
        "single" => {
            if spec.start_at.as_deref().is_none_or(|s| s.trim().is_empty()) {
                return Err(AppError::Validation {
                    text: "Single schedule mode requires 'start_at'.".into(),
                    details: Some(json!({ "field": "start_at" })),
                });
            }
            Ok(())
        }
        "interval" => {
            let every_n = spec.every_n.unwrap_or(0);
            if every_n < 1 {
                return Err(AppError::Validation {
                    text: "Field 'every_n' must be >= 1 for interval schedules.".into(),
                    details: Some(json!({ "field": "every_n" })),
                });
            }
            let unit = spec.unit.as_deref().unwrap_or("");
            if !INTERVAL_UNITS.contains(&unit) {
                return Err(AppError::Validation {
                    text: format!(
                        "Field 'unit' must be one of: {}.",
                        INTERVAL_UNITS.join(", ")
                    ),
                    details: Some(json!({ "field": "unit" })),
                });
            }
            if let Some(weekdays) = &spec.weekdays
                && weekdays.iter().any(|&w| !(1..=7).contains(&w))
            {
                return Err(AppError::Validation {
                    text: "Weekdays must be ISO weekday numbers 1..=7.".into(),
                    details: Some(json!({ "field": "weekdays" })),
                });
            }
            if let Some(month_days) = &spec.month_days
                && month_days.iter().any(|&d| !(1..=31).contains(&d))
            {
                return Err(AppError::Validation {
                    text: "Month days must be in range 1..=31.".into(),
                    details: Some(json!({ "field": "month_days" })),
                });
            }
            Ok(())
        }
        "custom_dates" => {
            let dates = spec.custom_dates.as_deref().unwrap_or(&[]);
            if dates.is_empty() {
                return Err(AppError::Validation {
                    text: "Field 'custom_dates' must contain at least one date.".into(),
                    details: Some(json!({ "field": "custom_dates" })),
                });
            }
            let default_time = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
            let offset = ict_offset();
            for d in dates {
                parse_date_or_datetime(d, default_time, offset)?;
            }
            Ok(())
        }
        "custom_cycle" => {
            let offsets = spec.cycle_offsets.as_deref().unwrap_or(&[]);
            if offsets.is_empty() {
                return Err(AppError::Validation {
                    text: "Field 'cycle_offsets' must contain at least one day offset.".into(),
                    details: Some(json!({ "field": "cycle_offsets" })),
                });
            }
            if offsets.iter().any(|&d| d < 1) {
                return Err(AppError::Validation {
                    text: "All values in 'cycle_offsets' must be >= 1.".into(),
                    details: Some(json!({ "field": "cycle_offsets" })),
                });
            }
            if let Some(lm) = spec.loop_mode.as_deref()
                && !LOOP_MODES.contains(&lm)
            {
                return Err(AppError::Validation {
                    text: "Field 'loop_mode' must be 'restart' or 'hold_last'.".into(),
                    details: Some(json!({ "field": "loop_mode" })),
                });
            }
            if let Some(idx) = spec.cycle_index
                && (idx < 0 || (idx as usize) >= offsets.len())
            {
                return Err(AppError::Validation {
                    text: "Field 'cycle_index' is out of bounds for 'cycle_offsets'.".into(),
                    details: Some(json!({ "field": "cycle_index" })),
                });
            }
            Ok(())
        }
        _ => unreachable!(),
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let next_month_first = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1).unwrap()
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1).unwrap()
    };
    next_month_first.pred_opt().unwrap().day()
}

fn add_months_with_day(
    dt: DateTime<FixedOffset>,
    months: u32,
    preferred_day: Option<u32>,
) -> DateTime<FixedOffset> {
    let offset = *dt.offset();
    let time = dt.time();
    let base_date = dt.date_naive();
    let shifted = base_date
        .checked_add_months(Months::new(months))
        .unwrap_or(base_date);
    let target_day = preferred_day
        .unwrap_or_else(|| base_date.day())
        .min(days_in_month(shifted.year(), shifted.month()));
    let final_date = NaiveDate::from_ymd_opt(shifted.year(), shifted.month(), target_day).unwrap();
    offset
        .from_local_datetime(&final_date.and_time(time))
        .single()
        .unwrap_or(dt)
}

fn sorted_custom_datetimes(
    spec: &ScheduleSpec,
    anchor: DateTime<FixedOffset>,
) -> Result<Vec<DateTime<FixedOffset>>, AppError> {
    let raw = spec.custom_dates.as_deref().unwrap_or(&[]);
    let time = anchor.time();
    let offset = *anchor.offset();
    let mut parsed: Vec<DateTime<FixedOffset>> = raw
        .iter()
        .map(|item| parse_date_or_datetime(item, time, offset))
        .collect::<Result<Vec<_>, _>>()?;
    parsed.sort();
    parsed.dedup();
    Ok(parsed)
}

/// Compute initial `next_due_at` when assigning a schedule to a task.
pub fn compute_initial_next_due_at(
    spec: &ScheduleSpec,
    now: DateTime<FixedOffset>,
) -> Result<Option<DateTime<FixedOffset>>, AppError> {
    validate_spec(spec)?;

    let anchor = match spec.start_at.as_deref() {
        Some(raw) => parse_rfc3339("start_at", raw)?,
        None => now,
    };

    match spec.mode.as_str() {
        "none" => Ok(None),
        "single" => Ok(Some(anchor)),
        "interval" => {
            let unit = spec.unit.as_deref().unwrap_or("day");
            if unit == "week"
                && let Some(weekdays) = spec.weekdays.as_deref()
                && !weekdays.is_empty()
            {
                for offset_days in 0..7 {
                    let candidate = anchor + Duration::days(offset_days);
                    let wd = candidate.weekday().number_from_monday();
                    if weekdays.contains(&wd) {
                        return Ok(Some(candidate));
                    }
                }
            }
            if matches!(unit, "month" | "semester" | "year")
                && let Some(month_days) = spec.month_days.as_deref()
                && !month_days.is_empty()
            {
                let mut days = month_days.to_vec();
                days.sort_unstable();
                let current_day = anchor.day();
                if let Some(&d) = days.iter().find(|&&d| d >= current_day) {
                    let clamped = d.min(days_in_month(anchor.year(), anchor.month()));
                    let dt = NaiveDate::from_ymd_opt(anchor.year(), anchor.month(), clamped)
                        .unwrap()
                        .and_time(anchor.time());
                    if let Some(local) = anchor.offset().from_local_datetime(&dt).single()
                        && local >= anchor
                    {
                        return Ok(Some(local));
                    }
                }
                let step = match unit {
                    "semester" => 6,
                    "year" => 12,
                    _ => 1,
                };
                return Ok(Some(add_months_with_day(anchor, step, Some(days[0]))));
            }
            Ok(Some(anchor))
        }
        "custom_dates" => {
            let dates = sorted_custom_datetimes(spec, anchor)?;
            if let Some(&first_upcoming) = dates.iter().find(|&&d| d >= anchor) {
                return Ok(Some(first_upcoming));
            }
            if spec.repeat_yearly.unwrap_or(false) {
                let mut candidate = dates[0];
                while candidate < anchor {
                    candidate = add_months_with_day(candidate, 12, None);
                }
                return Ok(Some(candidate));
            }
            Ok(None)
        }
        "custom_cycle" => {
            let offsets = spec.cycle_offsets.as_deref().unwrap_or(&[]);
            let idx = spec.cycle_index.unwrap_or(0) as usize;
            let days = offsets[idx];
            Ok(Some(anchor + Duration::days(days)))
        }
        _ => Ok(None),
    }
}

/// Compute the next occurrence and updated `ScheduleSpec` when completing one occurrence.
pub fn advance_on_completion(
    spec: &ScheduleSpec,
    current_due: Option<DateTime<FixedOffset>>,
    completed_at: DateTime<FixedOffset>,
) -> Result<(Option<DateTime<FixedOffset>>, ScheduleSpec), AppError> {
    validate_spec(spec)?;

    let advance_after_completion = spec.advance_mode.as_deref() == Some("after_completion");
    let base = if advance_after_completion {
        completed_at
    } else {
        current_due.unwrap_or(completed_at)
    };

    match spec.mode.as_str() {
        "none" | "single" => Ok((None, spec.clone())),
        "interval" => {
            let every_n = spec.every_n.unwrap_or(1);
            let unit = spec.unit.as_deref().unwrap_or("day");
            let next = match unit {
                "day" => base + Duration::days(every_n),
                "week" => {
                    if let Some(weekdays) = spec.weekdays.as_deref()
                        && !weekdays.is_empty()
                    {
                        let mut sorted = weekdays.to_vec();
                        sorted.sort_unstable();
                        sorted.dedup();
                        let cur_wd = base.weekday().number_from_monday();
                        if let Some(&next_wd) = sorted.iter().find(|&&d| d > cur_wd) {
                            base + Duration::days(i64::from(next_wd - cur_wd))
                        } else {
                            let days_to_next_monday = i64::from(8 - cur_wd);
                            let week_jump = (every_n - 1) * 7;
                            let first_wd_offset = i64::from(sorted[0] - 1);
                            base + Duration::days(days_to_next_monday + week_jump + first_wd_offset)
                        }
                    } else {
                        base + Duration::days(every_n * 7)
                    }
                }
                "month" => advance_months_rule(base, every_n as u32, spec.month_days.as_deref()),
                "semester" => {
                    advance_months_rule(base, (every_n * 6) as u32, spec.month_days.as_deref())
                }
                "year" => {
                    advance_months_rule(base, (every_n * 12) as u32, spec.month_days.as_deref())
                }
                _ => base + Duration::days(every_n),
            };
            Ok((Some(next), spec.clone()))
        }
        "custom_dates" => {
            let anchor = match spec.start_at.as_deref() {
                Some(raw) => parse_rfc3339("start_at", raw)?,
                None => base,
            };
            let dates = sorted_custom_datetimes(spec, anchor)?;
            if let Some(&next_date) = dates.iter().find(|&&d| d > base) {
                return Ok((Some(next_date), spec.clone()));
            }
            if spec.repeat_yearly.unwrap_or(false) {
                let mut shifted_strs = Vec::with_capacity(dates.len());
                let mut next_year_dates = Vec::with_capacity(dates.len());
                for d in dates {
                    let mut next_d = add_months_with_day(d, 12, None);
                    while next_d <= base {
                        next_d = add_months_with_day(next_d, 12, None);
                    }
                    shifted_strs.push(next_d.to_rfc3339());
                    next_year_dates.push(next_d);
                }
                let mut updated = spec.clone();
                updated.custom_dates = Some(shifted_strs);
                return Ok((next_year_dates.into_iter().next(), updated));
            }
            Ok((None, spec.clone()))
        }
        "custom_cycle" => {
            let offsets = spec.cycle_offsets.as_deref().unwrap_or(&[]);
            let current_idx = spec.cycle_index.unwrap_or(0) as usize;
            let next_idx = if current_idx + 1 < offsets.len() {
                current_idx + 1
            } else if spec.loop_mode.as_deref() == Some("hold_last") {
                offsets.len() - 1
            } else {
                0
            };
            let next_due = base + Duration::days(offsets[next_idx]);
            let mut updated = spec.clone();
            updated.cycle_index = Some(next_idx as i64);
            Ok((Some(next_due), updated))
        }
        _ => Ok((None, spec.clone())),
    }
}

fn advance_months_rule(
    base: DateTime<FixedOffset>,
    months: u32,
    month_days: Option<&[u32]>,
) -> DateTime<FixedOffset> {
    if let Some(days_slice) = month_days
        && !days_slice.is_empty()
    {
        let mut days = days_slice.to_vec();
        days.sort_unstable();
        days.dedup();
        if let Some(&next_day) = days.iter().find(|&&d| d > base.day())
            && months == 1
        {
            let clamped = next_day.min(days_in_month(base.year(), base.month()));
            let naive = NaiveDate::from_ymd_opt(base.year(), base.month(), clamped)
                .unwrap()
                .and_time(base.time());
            if let Some(dt) = base.offset().from_local_datetime(&naive).single() {
                return dt;
            }
        }
        return add_months_with_day(base, months, Some(days[0]));
    }
    add_months_with_day(base, months, None)
}

async fn ensure_schedule_spec_schema(db: &Db) -> Result<(), AppError> {
    let latest = schemas::get_latest_published(db, "system", "schedule_spec").await?;
    if latest.is_none_or(|s| s.version < 2) {
        schemas::seed_system_schemas(db).await?;
    }
    Ok(())
}

pub async fn set_task_schedule(
    db: &Db,
    docs: &dyn DocumentStore,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    task_id: &str,
    mut spec: ScheduleSpec,
) -> Result<TaskScheduleState, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    let (ws, _) =
        load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Write).await?;

    if spec.mode == "custom_cycle" && spec.cycle_index.is_none() {
        spec.cycle_index = Some(0);
    }

    let next_due = compute_initial_next_due_at(&spec, now_ict())?;
    let next_due_str = next_due.map(|dt| dt.to_rfc3339());

    ensure_schedule_spec_schema(db).await?;
    let payload = serde_json::to_value(&spec)
        .map_err(|err| AppError::Internal(format!("Failed serializing schedule spec: {err}")))?;

    let doc_id = format!("schedule:{task_id}");
    let next_due_for_sql = next_due_str.clone();
    let status_for_sql = task.status.clone();
    let completed_for_sql = task.completed_at.clone();

    upsert_validated_document(
        db,
        docs,
        "system",
        "schedule_spec",
        &doc_id,
        "schedule_spec",
        payload,
        move |_doc| async move {
            tasks_dal::update_schedule_state(
                db,
                task_id,
                next_due_for_sql,
                &status_for_sql,
                completed_for_sql,
            )
            .await?;
            Ok(())
        },
    )
    .await?;

    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;
    let updated_task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;

    Ok(TaskScheduleState {
        task: updated_task,
        schedule: spec,
        next_due_at: next_due_str,
    })
}

pub async fn get_task_schedule(
    db: &Db,
    docs: &dyn DocumentStore,
    ctx: &RequestContext,
    task_id: &str,
) -> Result<TaskScheduleState, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Read).await?;

    let doc_id = format!("schedule:{task_id}");
    let schedule = match docs.get_doc(&doc_id).await? {
        Some(doc) => serde_json::from_value::<ScheduleSpec>(doc.payload)
            .map_err(|err| AppError::Internal(format!("Invalid stored schedule payload: {err}")))?,
        None => ScheduleSpec {
            mode: "none".to_owned(),
            start_at: None,
            every_n: None,
            unit: None,
            weekdays: None,
            month_days: None,
            custom_dates: None,
            cycle_offsets: None,
            advance_mode: None,
            repeat_yearly: None,
            loop_mode: None,
            cycle_index: None,
        },
    };

    Ok(TaskScheduleState {
        next_due_at: task.next_due_at.clone(),
        task,
        schedule,
    })
}

pub async fn complete_occurrence(
    db: &Db,
    docs: &dyn DocumentStore,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    task_id: &str,
    completed_at_raw: Option<String>,
) -> Result<TaskScheduleState, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    let (ws, _) =
        load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Write).await?;

    let completed_at = match completed_at_raw {
        Some(raw) => parse_rfc3339("completed_at", &raw)?,
        None => now_ict(),
    };

    let doc_id = format!("schedule:{task_id}");
    let current_spec = match docs.get_doc(&doc_id).await? {
        Some(doc) => serde_json::from_value::<ScheduleSpec>(doc.payload)
            .map_err(|err| AppError::Internal(format!("Invalid stored schedule payload: {err}")))?,
        None => {
            let updated_task = tasks_dal::update_schedule_state(
                db,
                task_id,
                None,
                "completed",
                Some(completed_at.to_rfc3339()),
            )
            .await?;
            invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;
            return Ok(TaskScheduleState {
                task: updated_task,
                schedule: ScheduleSpec {
                    mode: "none".to_owned(),
                    start_at: None,
                    every_n: None,
                    unit: None,
                    weekdays: None,
                    month_days: None,
                    custom_dates: None,
                    cycle_offsets: None,
                    advance_mode: None,
                    repeat_yearly: None,
                    loop_mode: None,
                    cycle_index: None,
                },
                next_due_at: None,
            });
        }
    };

    let current_due = task
        .next_due_at
        .as_deref()
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok());

    let (next_due, updated_spec) = advance_on_completion(&current_spec, current_due, completed_at)?;
    let next_due_str = next_due.map(|d| d.to_rfc3339());
    let (next_status, next_completed_at) = if next_due_str.is_some() {
        ("todo", None)
    } else {
        ("completed", Some(completed_at.to_rfc3339()))
    };

    ensure_schedule_spec_schema(db).await?;
    let payload = serde_json::to_value(&updated_spec)
        .map_err(|err| AppError::Internal(format!("Failed serializing schedule spec: {err}")))?;

    let next_due_sql = next_due_str.clone();
    let next_status_owned = next_status.to_owned();
    upsert_validated_document(
        db,
        docs,
        "system",
        "schedule_spec",
        &doc_id,
        "schedule_spec",
        payload,
        move |_doc| async move {
            tasks_dal::update_schedule_state(
                db,
                task_id,
                next_due_sql,
                &next_status_owned,
                next_completed_at,
            )
            .await?;
            Ok(())
        },
    )
    .await?;

    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;
    let updated_task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;

    Ok(TaskScheduleState {
        task: updated_task,
        schedule: updated_spec,
        next_due_at: next_due_str,
    })
}

// --- Reminders and Alarms ---

pub async fn create_reminder(
    db: &Db,
    ctx: &RequestContext,
    task_id: &str,
    remind_at: &str,
    kind: Option<String>,
) -> Result<TaskReminder, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Write).await?;

    let parsed_ts = parse_rfc3339("remind_at", remind_at)?;
    let kind_val = kind.as_deref().unwrap_or("notification").trim();
    if !REMINDER_KINDS.contains(&kind_val) {
        return Err(AppError::Validation {
            text: "Field 'kind' must be 'notification' or 'alarm'.".into(),
            details: Some(json!({ "field": "kind" })),
        });
    }

    rem_dal::create_reminder(db, task_id, &parsed_ts.to_rfc3339(), kind_val).await
}

pub async fn list_task_reminders(
    db: &Db,
    ctx: &RequestContext,
    task_id: &str,
) -> Result<Vec<TaskReminder>, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Read).await?;
    rem_dal::list_for_task(db, task_id).await
}

pub async fn update_reminder(
    db: &Db,
    ctx: &RequestContext,
    reminder_id: &str,
    remind_at: Option<String>,
    status: Option<String>,
) -> Result<TaskReminder, AppError> {
    let (existing, workspace_id) = rem_dal::get_reminder(db, reminder_id)
        .await?
        .ok_or_else(|| AppError::not_found("Reminder was not found."))?;
    load_authorized_workspace(db, ctx, &workspace_id, AccessAction::Write).await?;

    let next_status = match status {
        Some(raw) => {
            let s = raw.trim();
            if !REMINDER_STATUSES.contains(&s) {
                return Err(AppError::Validation {
                    text: format!(
                        "Field 'status' must be one of: {}.",
                        REMINDER_STATUSES.join(", ")
                    ),
                    details: Some(json!({ "field": "status" })),
                });
            }
            s.to_owned()
        }
        None => existing.status.clone(),
    };

    let next_remind_at = match remind_at {
        Some(raw) => parse_rfc3339("remind_at", &raw)?.to_rfc3339(),
        None => {
            if next_status == "snoozed" {
                return Err(AppError::Validation {
                    text: "Snoozing a reminder requires a new 'remind_at' timestamp.".into(),
                    details: Some(json!({ "field": "remind_at" })),
                });
            }
            existing.remind_at.clone()
        }
    };

    rem_dal::update_reminder(db, reminder_id, &next_remind_at, &next_status)
        .await?
        .ok_or_else(|| AppError::not_found("Reminder was not found."))
}

pub async fn delete_reminder(
    db: &Db,
    ctx: &RequestContext,
    reminder_id: &str,
) -> Result<(), AppError> {
    let (_, workspace_id) = rem_dal::get_reminder(db, reminder_id)
        .await?
        .ok_or_else(|| AppError::not_found("Reminder was not found."))?;
    load_authorized_workspace(db, ctx, &workspace_id, AccessAction::Write).await?;
    rem_dal::delete_reminder(db, reminder_id).await?;
    Ok(())
}

pub async fn list_due_reminders(
    db: &Db,
    ctx: &RequestContext,
    as_of: Option<String>,
) -> Result<Vec<TaskReminder>, AppError> {
    let ts = match as_of {
        Some(raw) => parse_rfc3339("as_of", &raw)?.to_rfc3339(),
        None => Utc::now().to_rfc3339(),
    };
    rem_dal::list_due_for_caller(
        db,
        &ctx.caller_app_id,
        ctx.user_uuid_id.as_deref(),
        ctx.agent_workspace_id.as_deref(),
        &ts,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(mode: &str) -> ScheduleSpec {
        ScheduleSpec {
            mode: mode.into(),
            start_at: None,
            every_n: None,
            unit: None,
            weekdays: None,
            month_days: None,
            custom_dates: None,
            cycle_offsets: None,
            advance_mode: None,
            repeat_yearly: None,
            loop_mode: None,
            cycle_index: None,
        }
    }

    #[test]
    fn interval_modes_handle_2d_15d_45d_semester_calendar_and_after_completion() {
        let start = DateTime::parse_from_rfc3339("2026-01-01T09:00:00+07:00").unwrap();
        let completed_late = DateTime::parse_from_rfc3339("2026-01-05T14:00:00+07:00").unwrap();

        // Every 2 days (calendar)
        let mut s2 = spec("interval");
        s2.start_at = Some(start.to_rfc3339());
        s2.every_n = Some(2);
        s2.unit = Some("day".into());
        let d2 = compute_initial_next_due_at(&s2, start).unwrap().unwrap();
        let (n2, _) = advance_on_completion(&s2, Some(d2), completed_late).unwrap();
        assert_eq!(n2.unwrap().format("%Y-%m-%d").to_string(), "2026-01-03");

        // Every 15 days (after_completion)
        let mut s15 = spec("interval");
        s15.start_at = Some(start.to_rfc3339());
        s15.every_n = Some(15);
        s15.unit = Some("day".into());
        s15.advance_mode = Some("after_completion".into());
        let (n15, _) = advance_on_completion(&s15, Some(start), completed_late).unwrap();
        assert_eq!(n15.unwrap().format("%Y-%m-%d").to_string(), "2026-01-20");

        // Every 45 days
        let mut s45 = spec("interval");
        s45.start_at = Some(start.to_rfc3339());
        s45.every_n = Some(45);
        s45.unit = Some("day".into());
        let (n45, _) = advance_on_completion(&s45, Some(start), start).unwrap();
        assert_eq!(n45.unwrap().format("%Y-%m-%d").to_string(), "2026-02-15");

        // Every semester (6 months)
        let mut sem = spec("interval");
        sem.start_at = Some(start.to_rfc3339());
        sem.every_n = Some(1);
        sem.unit = Some("semester".into());
        let (n_sem, _) = advance_on_completion(&sem, Some(start), start).unwrap();
        assert_eq!(n_sem.unwrap().format("%Y-%m-%d").to_string(), "2026-07-01");
    }

    #[test]
    fn custom_dates_and_variable_cycle_loops_advance_correctly() {
        let anchor = DateTime::parse_from_rfc3339("2027-01-01T09:00:00+07:00").unwrap();
        let mut cd = spec("custom_dates");
        cd.start_at = Some(anchor.to_rfc3339());
        cd.custom_dates = Some(vec![
            "2027-01-20".into(),
            "2027-03-04".into(),
            "2027-07-26".into(),
        ]);
        cd.repeat_yearly = Some(true);

        let d1 = compute_initial_next_due_at(&cd, anchor).unwrap().unwrap();
        assert_eq!(d1.format("%Y-%m-%d").to_string(), "2027-01-20");
        let (d2, cd2) = advance_on_completion(&cd, Some(d1), d1).unwrap();
        assert_eq!(d2.unwrap().format("%Y-%m-%d").to_string(), "2027-03-04");
        let (d3, cd3) = advance_on_completion(&cd2, d2, d2.unwrap()).unwrap();
        assert_eq!(d3.unwrap().format("%Y-%m-%d").to_string(), "2027-07-26");
        let (d4, _) = advance_on_completion(&cd3, d3, d3.unwrap()).unwrap();
        assert_eq!(d4.unwrap().format("%Y-%m-%d").to_string(), "2028-01-20");

        // Variable cycle [1, 3, 7, 15]
        let mut cyc = spec("custom_cycle");
        cyc.start_at = Some(anchor.to_rfc3339());
        cyc.cycle_offsets = Some(vec![1, 3, 7, 15]);
        cyc.loop_mode = Some("restart".into());
        cyc.cycle_index = Some(0);

        let c0 = compute_initial_next_due_at(&cyc, anchor).unwrap().unwrap();
        assert_eq!(c0.format("%Y-%m-%d").to_string(), "2027-01-02");
        let (c1, cyc1) = advance_on_completion(&cyc, Some(c0), c0).unwrap();
        assert_eq!(c1.unwrap().format("%Y-%m-%d").to_string(), "2027-01-05");
        assert_eq!(cyc1.cycle_index, Some(1));
        let (c2, cyc2) = advance_on_completion(&cyc1, c1, c1.unwrap()).unwrap();
        assert_eq!(c2.unwrap().format("%Y-%m-%d").to_string(), "2027-01-12");
        assert_eq!(cyc2.cycle_index, Some(2));
        let (c3, cyc3) = advance_on_completion(&cyc2, c2, c2.unwrap()).unwrap();
        assert_eq!(c3.unwrap().format("%Y-%m-%d").to_string(), "2027-01-27");
        assert_eq!(cyc3.cycle_index, Some(3));
        let (c4, cyc4) = advance_on_completion(&cyc3, c3, c3.unwrap()).unwrap();
        assert_eq!(c4.unwrap().format("%Y-%m-%d").to_string(), "2027-01-28");
        assert_eq!(cyc4.cycle_index, Some(0));
    }

    #[test]
    fn rejects_invalid_schedules_with_422() {
        let mut bad_interval = spec("interval");
        bad_interval.every_n = Some(0);
        bad_interval.unit = Some("day".into());
        assert_eq!(
            compute_initial_next_due_at(&bad_interval, now_ict())
                .unwrap_err()
                .status(),
            axum::http::StatusCode::UNPROCESSABLE_ENTITY
        );

        let mut bad_dates = spec("custom_dates");
        bad_dates.custom_dates = Some(vec![]);
        assert_eq!(
            compute_initial_next_due_at(&bad_dates, now_ict())
                .unwrap_err()
                .status(),
            axum::http::StatusCode::UNPROCESSABLE_ENTITY
        );

        let mut bad_cycle = spec("custom_cycle");
        bad_cycle.cycle_offsets = Some(vec![1, -3]);
        assert_eq!(
            compute_initial_next_due_at(&bad_cycle, now_ict())
                .unwrap_err()
                .status(),
            axum::http::StatusCode::UNPROCESSABLE_ENTITY
        );
    }
}
