//! Payload schema guardrail (Reports pattern): validates received payloads against published
//! schema fields before any document reaches CouchDB.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::core::error::AppError;

/// Supported field types declared in `schema_fields`.
pub const FIELD_TYPES: &[&str] = &[
    "string", "integer", "float", "boolean", "date", "datetime", "object", "array",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ValidationViolationType {
    MissingRequiredField,
    TypeMismatch { expected: String, found: String },
    UnknownField,
    SchemaNotFound,
    InvalidRoot,
    InvalidDefinition,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValidationError {
    pub field_path: String,
    pub message: String,
    pub error_type: ValidationViolationType,
}

impl ValidationError {
    pub fn definition(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field_path: path.into(),
            message: message.into(),
            error_type: ValidationViolationType::InvalidDefinition,
        }
    }
}

/// One declared schema field. `path` uses dots for nested objects (`meta.source`) and `[]` for
/// array element objects (`checklist[].title`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SchemaField {
    pub path: String,
    #[serde(rename = "type")]
    pub field_type: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Validate a schema definition before storing a draft or publishing a version.
pub fn check_fields(fields: &[SchemaField]) -> Vec<ValidationError> {
    let mut errors = Vec::new();
    let mut seen: BTreeMap<&str, &str> = BTreeMap::new();

    if fields.is_empty() {
        errors.push(ValidationError::definition(
            "$",
            "A schema needs at least one field.",
        ));
    }

    for f in fields {
        if !FIELD_TYPES.contains(&f.field_type.as_str()) {
            errors.push(ValidationError::definition(
                &f.path,
                format!(
                    "Unknown type '{}' (allowed: {}).",
                    f.field_type,
                    FIELD_TYPES.join(", ")
                ),
            ));
        }

        let valid_path = !f.path.is_empty()
            && f.path.split('.').all(|seg| {
                let name = seg.strip_suffix("[]").unwrap_or(seg);
                !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            });
        if !valid_path {
            errors.push(ValidationError::definition(&f.path, "Invalid field path."));
        }

        if seen
            .insert(f.path.as_str(), f.field_type.as_str())
            .is_some()
        {
            errors.push(ValidationError::definition(
                &f.path,
                "Duplicate field path.",
            ));
        }
    }

    for f in fields {
        if let Some((parent, _)) = f.path.rsplit_once('.') {
            let (parent_path, needs) = match parent.strip_suffix("[]") {
                Some(p) => (p, "array"),
                None => (parent, "object"),
            };
            if seen.get(parent_path).copied() != Some(needs) {
                errors.push(ValidationError::definition(
                    &f.path,
                    format!("Parent '{parent_path}' must be declared with type {needs}."),
                ));
            }
        }
    }

    errors
}

/// Validate a JSON payload against a published field list.
pub fn validate_payload(
    fields: &[SchemaField],
    payload: &Value,
) -> Result<(), Vec<ValidationError>> {
    let Some(root) = payload.as_object() else {
        return Err(vec![ValidationError {
            field_path: "$".into(),
            message: "Payload root must be a JSON object.".into(),
            error_type: ValidationViolationType::InvalidRoot,
        }]);
    };

    let mut errors = Vec::new();
    validate_object(root, "", fields, &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Validate a JSON payload and return Option 2 HTTP 422 `AppError::Validation` on violation.
pub fn validate_payload_or_422(fields: &[SchemaField], payload: &Value) -> Result<(), AppError> {
    validate_payload(fields, payload).map_err(|violations| AppError::Validation {
        text: "Payload failed schema guardrail validation.".into(),
        details: Some(json!({ "violations": violations })),
    })
}

/// Build an Option 2 HTTP 422 error when no published schema version exists.
pub fn schema_not_found_422(scope_id: &str, schema_name: &str, version: Option<i64>) -> AppError {
    let target = match version {
        Some(v) => format!("{scope_id}:{schema_name} v{v}"),
        None => format!("{scope_id}:{schema_name}"),
    };
    AppError::Validation {
        text: format!("No published schema found for '{target}'."),
        details: Some(json!({
            "violations": [
                ValidationError {
                    field_path: "$".into(),
                    message: format!("Published schema '{target}' was not found."),
                    error_type: ValidationViolationType::SchemaNotFound,
                }
            ]
        })),
    }
}

fn children<'a>(fields: &'a [SchemaField], prefix: &str) -> Vec<(&'a str, &'a SchemaField)> {
    fields
        .iter()
        .filter_map(|f| {
            let rest = f.path.strip_prefix(prefix)?;
            (!rest.contains('.')).then_some((rest, f))
        })
        .collect()
}

fn validate_object(
    obj: &Map<String, Value>,
    prefix: &str,
    fields: &[SchemaField],
    errors: &mut Vec<ValidationError>,
) {
    let expected = children(fields, prefix);
    for (name, f) in &expected {
        let missing = obj.get(*name).map(Value::is_null).unwrap_or(true);
        if f.required && missing {
            errors.push(ValidationError {
                field_path: f.path.clone(),
                message: format!("Required field '{}' is missing.", f.path),
                error_type: ValidationViolationType::MissingRequiredField,
            });
        }
    }

    for (key, value) in obj {
        let path = format!("{prefix}{key}");
        match expected.iter().find(|(name, _)| name == key) {
            None => errors.push(ValidationError {
                field_path: path.clone(),
                message: format!("Undeclared field '{path}' is not defined in the schema."),
                error_type: ValidationViolationType::UnknownField,
            }),
            Some((_, _)) if value.is_null() => {}
            Some((_, f)) => validate_value(value, f, fields, errors),
        }
    }
}

fn validate_value(
    value: &Value,
    f: &SchemaField,
    fields: &[SchemaField],
    errors: &mut Vec<ValidationError>,
) {
    let ok = match f.field_type.as_str() {
        "string" => value.is_string(),
        "integer" => value.is_i64() || value.is_u64(),
        "float" => value.is_number(),
        "boolean" => value.is_boolean(),
        "date" => value
            .as_str()
            .map(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok())
            .unwrap_or(false),
        "datetime" => value
            .as_str()
            .map(|s| chrono::DateTime::parse_from_rfc3339(s).is_ok())
            .unwrap_or(false),
        "object" => match value.as_object() {
            Some(child) => {
                validate_object(child, &format!("{}.", f.path), fields, errors);
                true
            }
            None => false,
        },
        "array" => match value.as_array() {
            Some(items) => {
                let item_prefix = format!("{}[].", f.path);
                if !children(fields, &item_prefix).is_empty() {
                    for (i, item) in items.iter().enumerate() {
                        match item.as_object() {
                            Some(obj) => validate_object(obj, &item_prefix, fields, errors),
                            None => errors.push(ValidationError {
                                field_path: format!("{}[{}]", f.path, i),
                                message: format!("Items of '{}' must be objects.", f.path),
                                error_type: ValidationViolationType::TypeMismatch {
                                    expected: "object".into(),
                                    found: type_name(item).into(),
                                },
                            }),
                        }
                    }
                }
                true
            }
            None => false,
        },
        _ => false,
    };

    if !ok {
        errors.push(ValidationError {
            field_path: f.path.clone(),
            message: format!("Field '{}' must be of type {}.", f.path, f.field_type),
            error_type: ValidationViolationType::TypeMismatch {
                expected: f.field_type.clone(),
                found: type_name(value).into(),
            },
        });
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "float",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::IntoResponse;

    fn sample_fields() -> Vec<SchemaField> {
        let f = |path: &str, t: &str, required: bool| SchemaField {
            path: path.into(),
            field_type: t.into(),
            required,
            description: None,
        };
        vec![
            f("title", "string", true),
            f("estimate_minutes", "integer", false),
            f("score", "float", false),
            f("archived", "boolean", true),
            f("due_date", "date", false),
            f("scheduled_at", "datetime", false),
            f("meta", "object", false),
            f("meta.source", "string", true),
            f("steps", "array", false),
            f("steps[].name", "string", true),
            f("steps[].done", "boolean", true),
        ]
    }

    #[test]
    fn accepts_valid_nested_payload() {
        let fields = sample_fields();
        assert!(check_fields(&fields).is_empty());
        let payload = json!({
            "title": "Ship Phase 1",
            "estimate_minutes": 45,
            "score": 0.95,
            "archived": false,
            "due_date": "2026-12-30",
            "scheduled_at": "2026-12-26T14:55:00+07:00",
            "meta": { "source": "annotations" },
            "steps": [
                { "name": "Run tests", "done": true }
            ]
        });
        assert!(validate_payload_or_422(&fields, &payload).is_ok());
    }

    #[test]
    fn rejects_missing_required_type_mismatch_and_unknown_with_422() {
        let fields = sample_fields();
        let bad = json!({
            "archived": "yes",
            "due_date": "not-a-date",
            "meta": {},
            "steps": [{ "name": "Step 1" }],
            "undeclared_extra": 123
        });

        let err = validate_payload_or_422(&fields, &bad).unwrap_err();
        let resp = err.into_response();
        assert_eq!(resp.status(), axum::http::StatusCode::UNPROCESSABLE_ENTITY);

        let errors = validate_payload(&fields, &bad).unwrap_err();
        assert!(errors.iter().any(|e| {
            e.field_path == "title" && e.error_type == ValidationViolationType::MissingRequiredField
        }));
        assert!(errors.iter().any(|e| {
            e.field_path == "archived"
                && matches!(e.error_type, ValidationViolationType::TypeMismatch { .. })
        }));
        assert!(errors.iter().any(|e| {
            e.field_path == "due_date"
                && matches!(e.error_type, ValidationViolationType::TypeMismatch { .. })
        }));
        assert!(errors.iter().any(|e| {
            e.field_path == "meta.source"
                && e.error_type == ValidationViolationType::MissingRequiredField
        }));
        assert!(errors.iter().any(|e| {
            e.field_path == "steps[].done"
                && e.error_type == ValidationViolationType::MissingRequiredField
        }));
        assert!(errors.iter().any(|e| {
            e.field_path == "undeclared_extra"
                && e.error_type == ValidationViolationType::UnknownField
        }));
    }

    #[test]
    fn check_fields_rejects_missing_parent_unknown_type_and_duplicates() {
        let bad = vec![
            SchemaField {
                path: "nested.leaf".into(),
                field_type: "string".into(),
                required: false,
                description: None,
            },
            SchemaField {
                path: "dup".into(),
                field_type: "decimal".into(),
                required: false,
                description: None,
            },
            SchemaField {
                path: "dup".into(),
                field_type: "string".into(),
                required: false,
                description: None,
            },
        ];
        assert_eq!(check_fields(&bad).len(), 3);
    }
}
