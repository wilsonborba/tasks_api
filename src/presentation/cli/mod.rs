//! Operator CLI entrypoint for read-only Plane Slim export and idempotent Tasks v2 import.

use std::{fs, path::PathBuf, sync::Arc};

use crate::{
    core::{error::AppError, settings::Settings},
    dal::{
        local::{
            db::Db,
            plane_export::{PlaneSlimSnapshot, export_read_only_snapshot},
        },
        remote::couchdb::{CouchDocumentStore, DocumentStore, MemoryDocumentStore},
    },
    domain::services::plane_migration::import_plane_snapshot,
};

pub fn usage() -> &'static str {
    "Usage:
  tasks-migrate export --plane-db <URL> [--annotations-db <URL>] --out <SNAPSHOT_JSON>
  tasks-migrate import --snapshot <SNAPSHOT_JSON> [--dry-run] [--yes] [--report <REPORT_JSON>]
  tasks-migrate migrate --plane-db <URL> [--annotations-db <URL>] --snapshot-out <SNAPSHOT_JSON> [--dry-run] [--yes] [--report <REPORT_JSON>]"
}

pub async fn run_args(args: &[String]) -> Result<(), AppError> {
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        println!("{}", usage());
        return Ok(());
    }

    match args[0].as_str() {
        "export" => cmd_export(&args[1..]).await,
        "import" => cmd_import(&args[1..]).await,
        "migrate" => cmd_migrate(&args[1..]).await,
        other => Err(AppError::bad_request(format!(
            "Unknown subcommand '{other}'.\n{}",
            usage()
        ))),
    }
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> Result<Option<&'a str>, AppError> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == flag {
            let val = iter
                .next()
                .ok_or_else(|| AppError::bad_request(format!("Missing value for {flag}")))?;
            return Ok(Some(val.as_str()));
        }
    }
    Ok(None)
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

async fn cmd_export(args: &[String]) -> Result<(), AppError> {
    let plane_url = flag_value(args, "--plane-db")?
        .ok_or_else(|| AppError::bad_request("Missing required --plane-db <URL>"))?;
    let ann_url = flag_value(args, "--annotations-db")?;
    let out_path = flag_value(args, "--out")?
        .ok_or_else(|| AppError::bad_request("Missing required --out <SNAPSHOT_JSON>"))?;

    let plane_db = Db::connect(plane_url)?;
    let ann_db = match ann_url {
        Some(url) => Some(Db::connect(url)?),
        None => None,
    };

    let snapshot = export_read_only_snapshot(&plane_db, ann_db.as_ref()).await?;
    let payload = serde_json::to_string_pretty(&snapshot)
        .map_err(|err| AppError::Internal(format!("Failed to serialize snapshot: {err}")))?;
    write_json_file(out_path, &payload)?;
    println!("{payload}");
    Ok(())
}

async fn cmd_import(args: &[String]) -> Result<(), AppError> {
    let snapshot_path = flag_value(args, "--snapshot")?
        .ok_or_else(|| AppError::bad_request("Missing required --snapshot <SNAPSHOT_JSON>"))?;
    let dry_run = has_flag(args, "--dry-run");
    let confirmed = has_flag(args, "--yes");
    if !dry_run && !confirmed {
        return Err(AppError::bad_request(
            "Refusing to write to target database without --yes (use --dry-run to preview).",
        ));
    }

    let raw = fs::read_to_string(snapshot_path)
        .map_err(|err| AppError::bad_request(format!("Failed to read snapshot: {err}")))?;
    let snapshot: PlaneSlimSnapshot = serde_json::from_str(&raw)
        .map_err(|err| AppError::bad_request(format!("Invalid snapshot JSON: {err}")))?;

    let settings = Settings::load();
    let db_url = flag_value(args, "--database-url")?.unwrap_or(&settings.database_url);
    if db_url.trim().is_empty() {
        return Err(AppError::bad_request(
            "Target DATABASE_URL must be set or passed via --database-url.",
        ));
    }
    let tasks_db = Db::connect(db_url)?;

    let docs: Arc<dyn DocumentStore> = if dry_run {
        Arc::new(MemoryDocumentStore::new())
    } else if !settings.couchdb_url.is_empty() {
        Arc::new(CouchDocumentStore::new(
            &settings.couchdb_url,
            &settings.couchdb_database,
            settings.couchdb_user.clone(),
            settings.couchdb_password.clone(),
        )?)
    } else {
        return Err(AppError::bad_request(
            "COUCHDB_URL must be configured for non-dry-run imports.",
        ));
    };

    let report = import_plane_snapshot(&tasks_db, docs.as_ref(), &snapshot, dry_run).await?;
    let json = serde_json::to_string_pretty(&report)
        .map_err(|err| AppError::Internal(format!("Failed to serialize report: {err}")))?;
    if let Some(report_path) = flag_value(args, "--report")? {
        write_json_file(report_path, &json)?;
    }
    println!("{json}");
    Ok(())
}

async fn cmd_migrate(args: &[String]) -> Result<(), AppError> {
    let plane_url = flag_value(args, "--plane-db")?
        .ok_or_else(|| AppError::bad_request("Missing required --plane-db <URL>"))?;
    let ann_url = flag_value(args, "--annotations-db")?;
    let snapshot_out = flag_value(args, "--snapshot-out")?
        .ok_or_else(|| AppError::bad_request("Missing required --snapshot-out <SNAPSHOT_JSON>"))?;
    let dry_run = has_flag(args, "--dry-run");
    let confirmed = has_flag(args, "--yes");
    if !dry_run && !confirmed {
        return Err(AppError::bad_request(
            "Refusing to write to target database without --yes (use --dry-run to preview).",
        ));
    }

    let plane_db = Db::connect(plane_url)?;
    let ann_db = match ann_url {
        Some(url) => Some(Db::connect(url)?),
        None => None,
    };
    let snapshot = export_read_only_snapshot(&plane_db, ann_db.as_ref()).await?;
    let snap_payload = serde_json::to_string_pretty(&snapshot)
        .map_err(|err| AppError::Internal(format!("Failed to serialize snapshot: {err}")))?;
    write_json_file(snapshot_out, &snap_payload)?;

    let mut import_args = vec!["--snapshot".to_owned(), snapshot_out.to_owned()];
    if dry_run {
        import_args.push("--dry-run".to_owned());
    }
    if confirmed {
        import_args.push("--yes".to_owned());
    }
    if let Some(db_url) = flag_value(args, "--database-url")? {
        import_args.push("--database-url".to_owned());
        import_args.push(db_url.to_owned());
    }
    if let Some(report_path) = flag_value(args, "--report")? {
        import_args.push("--report".to_owned());
        import_args.push(report_path.to_owned());
    }
    cmd_import(&import_args).await
}

fn write_json_file(path: &str, contents: &str) -> Result<(), AppError> {
    let pb = PathBuf::from(path);
    if let Some(parent) = pb.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|err| AppError::Internal(format!("Failed to create directory: {err}")))?;
    }
    fs::write(pb, contents)
        .map_err(|err| AppError::Internal(format!("Failed to write file {path}: {err}")))
}
