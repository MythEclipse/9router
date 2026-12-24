use std::path::{Path, PathBuf};

use laravel::console::{Console, command};
use rusqlite::{Connection, params_from_iter};
use serde_json::Value;

const TABLES: &[&str] = &[
    "providerConnections",
    "providerNodes",
    "proxyPools",
    "apiKeys",
    "combos",
    "settings",
    "usageHistory",
    "usageDaily",
    "requestDetails",
    "securityEvents",
    "accessEvents",
    "errorLogs",
];

fn default_source() -> PathBuf {
    let data_dir = std::env::var("DATA_DIR")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("storage/app"));
    data_dir.join("db").join("data.sqlite")
}

fn target_db() -> PathBuf {
    if let Ok(url) = std::env::var("DATABASE_URL") {
        let stripped = url
            .strip_prefix("sqlite://")
            .or_else(|| url.strip_prefix("sqlite:"))
            .unwrap_or(&url);
        let path = stripped.split('?').next().unwrap_or(stripped);
        if !path.is_empty() && path != ":memory:" {
            return PathBuf::from(path);
        }
    }
    PathBuf::from("storage/app/9router.sqlite")
}

fn table_columns(conn: &Connection, table: &str) -> Vec<String> {
    let Ok(mut statement) = conn.prepare(&format!("PRAGMA table_info(\"{table}\")")) else {
        return Vec::new();
    };
    let Ok(rows) = statement.query_map([], |row| row.get::<_, String>(1)) else {
        return Vec::new();
    };
    rows.filter_map(Result::ok).collect()
}

fn copy_table(source: &Connection, target: &Connection, table: &str) -> usize {
    let source_cols = table_columns(source, table);
    if source_cols.is_empty() {
        return 0;
    }
    let target_cols = table_columns(target, table);
    if target_cols.is_empty() {
        return 0;
    }
    let cols: Vec<String> = source_cols
        .iter()
        .filter(|col| target_cols.iter().any(|t| t.eq_ignore_ascii_case(col)))
        .cloned()
        .collect();
    if cols.is_empty() {
        return 0;
    }
    let quoted: Vec<String> = cols.iter().map(|col| format!("\"{col}\"")).collect();
    let select = format!("SELECT {} FROM \"{table}\"", quoted.join(", "));
    let placeholders = vec!["?"; cols.len()].join(", ");
    let insert = format!(
        "INSERT OR REPLACE INTO \"{table}\" ({}) VALUES ({placeholders})",
        quoted.join(", ")
    );
    let Ok(mut select_stmt) = source.prepare(&select) else {
        return 0;
    };
    let Ok(mut insert_stmt) = target.prepare(&insert) else {
        return 0;
    };
    let column_count = cols.len();
    let Ok(mut rows) = select_stmt.query([]) else {
        return 0;
    };
    let mut copied = 0;
    while let Ok(Some(row)) = rows.next() {
        let mut values: Vec<rusqlite::types::Value> = Vec::with_capacity(column_count);
        for index in 0..column_count {
            values.push(
                row.get::<_, rusqlite::types::Value>(index)
                    .unwrap_or(rusqlite::types::Value::Null),
            );
        }
        if insert_stmt.execute(params_from_iter(values.iter())).is_ok() {
            copied += 1;
        }
    }
    copied
}

fn import_json_file(target: &Connection, path: &Path, scope: &str) -> usize {
    let Ok(content) = std::fs::read_to_string(path) else {
        return 0;
    };
    let Ok(value) = serde_json::from_str::<Value>(&content) else {
        return 0;
    };
    let Ok(mut statement) = target.prepare("INSERT OR REPLACE INTO kv (scope, key, value) VALUES (?1, ?2, ?3)") else {
        return 0;
    };
    let mut count = 0;
    match value {
        Value::Object(map) => {
            for (key, entry) in map {
                if statement
                    .execute(rusqlite::params![scope, key, entry.to_string()])
                    .is_ok()
                {
                    count += 1;
                }
            }
        }
        Value::Array(items) => {
            for (index, entry) in items.into_iter().enumerate() {
                if statement
                    .execute(rusqlite::params![scope, format!("{index:06}"), entry.to_string()])
                    .is_ok()
                {
                    count += 1;
                }
            }
        }
        _ => {}
    }
    count
}

/// Import legacy 9router data from a SQLite database and JSON files.
#[command("legacy:import")]
pub async fn legacy_import(
    /// Source SQLite file (defaults to `$DATA_DIR/db/data.sqlite`).
    source: Option<String>,
    /// Report what would be imported without writing.
    #[arg(long)]
    dry_run: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let source_path = source.map(PathBuf::from).unwrap_or_else(default_source);
    if !source_path.exists() {
        console.line(format!("Legacy database not found: {}", source_path.display()));
        return Ok(());
    }
    let target_path = target_db();
    if !target_path.exists() {
        console.line(format!("Target database not found: {}", target_path.display()));
        return Ok(());
    }
    let source_conn = match Connection::open_with_flags(&source_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(conn) => conn,
        Err(error) => {
            console.line(format!("Failed to open legacy database: {error}"));
            return Ok(());
        }
    };
    let target_conn = match Connection::open(&target_path) {
        Ok(conn) => conn,
        Err(error) => {
            console.line(format!("Failed to open target database: {error}"));
            return Ok(());
        }
    };
    if !dry_run {
        let _ = target_conn.execute_batch("PRAGMA busy_timeout = 5000;");
    }
    for table in TABLES {
        let source_cols = table_columns(&source_conn, table);
        if source_cols.is_empty() {
            continue;
        }
        let count = source_conn
            .query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap_or(0);
        if dry_run {
            console.line(format!("{table}: {count} rows (dry run)"));
            continue;
        }
        let copied = copy_table(&source_conn, &target_conn, table);
        console.line(format!("{table}: {copied}/{count} rows imported"));
    }

    let data_dir = source_path
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let files = [
        ("db.json", "legacy_db"),
        ("usage.json", "legacy_usage"),
        ("disabledModels.json", "disabledModels"),
        ("request-details.json", "legacy_request_details"),
    ];
    for (file, scope) in files {
        let path = data_dir.join(file);
        if !path.exists() {
            continue;
        }
        if dry_run {
            console.line(format!("{file}: present (dry run)"));
            continue;
        }
        let imported = import_json_file(&target_conn, &path, scope);
        console.line(format!("{file}: {imported} entries imported into kv/{scope}"));
    }
    Ok(())
}
