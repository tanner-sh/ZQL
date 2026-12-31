use clap::Parser;
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command as ProcessCommand, Stdio};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use uuid::Uuid;
use zql_cli::cli::{
    Cli, Command, DiffCommand, ShellArg, SnapshotCommand, SqlCommand, SqlCommaPositionArg,
    SqlFormatStyleArg, SqlIndentStyleArg, SqlKeywordCaseArg, localized_command,
};
use zql_cli::commands::completions::generate_completions;
use zql_cli::commands::diff::{render_data_diff_output, render_schema_diff_output};
use zql_cli::commands::snapshot::{
    render_snapshot_capture_output, render_snapshot_drift_output, render_snapshot_list_output,
    validate_snapshot_id,
};
use zql_cli::commands::sql::{
    build_unified_line_diff, normalize_sql_for_format_check, parse_db_type_dialect,
};
use zql_cli::errors::{CliError, ExitCode};
use zql_cli::format::{format_error_output, format_key_value, format_markdown_table, format_tabular};
use zql_cli::types::{
    DataDiffResponseDto, DataDiffRowDto, DiffSummaryDto, OutputFormat,
    SchemaDiffResponseDto, SchemaSnapshotCaptureResponseDto, SchemaSnapshotDriftResponseDto,
    SchemaSnapshotSummaryDto, TableDiffItemDto,
};
use zql_core::DbType;
use zql_core::i18n::{Locale, contains_cjk, with_locale};

fn temp_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("zql-cli-gate-{prefix}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[derive(Clone, Debug)]
struct CapturedRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

async fn read_http_request(sock: &mut tokio::net::TcpStream) -> Option<CapturedRequest> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let mut header_end = None;
    let mut content_length: usize = 0;

    loop {
        let n = sock.read(&mut buf).await.ok()?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
        if header_end.is_none()
            && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
        {
            header_end = Some(pos + 4);
            let head = String::from_utf8_lossy(&raw[..pos]);
            for line in head.lines().skip(1) {
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    content_length = v.trim().parse().unwrap_or(0);
                }
            }
        }
        if let Some(end) = header_end
            && raw.len() >= end + content_length
        {
            break;
        }
    }

    let end = header_end?;
    let head = String::from_utf8_lossy(&raw[..end - 4]);
    let mut lines = head.lines();
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let body_end = (end + content_length).min(raw.len());
    let body = String::from_utf8_lossy(&raw[end..body_end]).to_string();
    Some(CapturedRequest {
        method,
        path,
        headers,
        body,
    })
}

async fn write_json_response(sock: &mut tokio::net::TcpStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = sock.write_all(resp.as_bytes()).await;
}

async fn spawn_mock_server<F>(handler: F) -> (String, Arc<Mutex<Vec<CapturedRequest>>>, tokio::task::JoinHandle<()>)
where
    F: Fn(&CapturedRequest) -> (&'static str, String) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded: Arc<Mutex<Vec<CapturedRequest>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded_bg = recorded.clone();
    let handler = Arc::new(handler);

    let task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let recorded_conn = recorded_bg.clone();
            let handler_conn = handler.clone();
            tokio::spawn(async move {
                let Some(req) = read_http_request(&mut sock).await else {
                    return;
                };
                recorded_conn.lock().unwrap().push(req.clone());
                let (status, body) = if req.method == "GET" && req.path == "/api/system/info" {
                    (
                        "200 OK",
                        r#"{"product":"ZQL","version":"0.1.0","apiVersion":1,"mode":"web","authMode":"DISABLED"}"#.to_string(),
                    )
                } else if req.method == "GET" && req.path == "/api/connections" {
                    (
                        "200 OK",
                        r#"[{"id":1,"name":"dev-pg","dbType":"postgresql","environment":"dev","jdbcUrl":"jdbc:postgresql://localhost/dev"},{"id":2,"name":"prod-pg","dbType":"postgresql","environment":"prod","jdbcUrl":"jdbc:postgresql://localhost/prod"}]"#.to_string(),
                    )
                } else {
                    handler_conn(&req)
                };
                write_json_response(&mut sock, status, &body).await;
            });
        }
    });

    (format!("http://{addr}"), recorded, task)
}

fn run_zql_subprocess(
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
    extra_env: &[(&str, &str)],
) -> std::process::Output {
    let bin = env!("CARGO_BIN_EXE_zql");
    let mut cmd = ProcessCommand::new(bin);
    cmd.args(args)
        .env_remove("ZQL_SERVER")
        .env_remove("ZQL_TOKEN")
        .env_remove("ZQL_LANG")
        .env_remove("ZQL_CONFIG")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    if stdin_bytes.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn().expect("spawn zql binary");
    if let Some(bytes) = stdin_bytes {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(bytes).unwrap();
    }
    child.wait_with_output().expect("wait zql binary")
}

// ===========================================================================
// 1. CLI Parsing, Validation, Normalization & Unified Diff Unit Tests
// ===========================================================================

#[test]
fn parse_diff_snapshot_sql_fmt_and_completions_commands() {
    // diff schema
    let ds = Cli::try_parse_from([
        "zql",
        "--format",
        "markdown",
        "diff",
        "schema",
        "--source",
        "dev-pg",
        "--target",
        "prod-pg",
        "--source-schema",
        "public",
        "--target-schema",
        "app",
        "--table",
        "users,orders",
        "--include-drops",
        "--ddl",
        "--show-identical",
        "--fail-on-drift",
    ])
    .unwrap();
    assert_eq!(ds.format.as_deref(), Some("markdown"));
    match ds.command {
        Some(Command::Diff {
            action: DiffCommand::Schema(args),
        }) => {
            assert_eq!(args.source, "dev-pg");
            assert_eq!(args.target, "prod-pg");
            assert_eq!(args.source_schema.as_deref(), Some("public"));
            assert_eq!(args.target_schema.as_deref(), Some("app"));
            assert_eq!(args.tables, vec!["users,orders"]);
            assert!(args.include_drops);
            assert!(args.ddl);
            assert!(args.show_identical);
            assert!(args.fail_on_drift);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    // diff data
    let dd = Cli::try_parse_from([
        "zql",
        "diff",
        "data",
        "--from",
        "dev-pg",
        "--to",
        "prod-pg",
        "--table",
        "public.users",
        "--target-table",
        "users_copy",
        "--key",
        "id,tenant_id",
        "--include-deletes",
        "--max-rows",
        "500",
        "--script",
        "--fail-on-drift",
    ])
    .unwrap();
    match dd.command {
        Some(Command::Diff {
            action: DiffCommand::Data(args),
        }) => {
            assert_eq!(args.source, "dev-pg");
            assert_eq!(args.target, "prod-pg");
            assert_eq!(args.table, "public.users");
            assert_eq!(args.target_table.as_deref(), Some("users_copy"));
            assert_eq!(args.key_columns, vec!["id,tenant_id"]);
            assert!(args.include_deletes);
            assert_eq!(args.max_rows, Some(500));
            assert!(args.script);
            assert!(args.fail_on_drift);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    // snapshot capture / ls / drift
    match Cli::try_parse_from([
        "zql",
        "snapshot",
        "capture",
        "dev-pg",
        "--schema",
        "public",
        "--label",
        "v1.2.0",
    ])
    .unwrap()
    .command
    {
        Some(Command::Snapshot {
            action: SnapshotCommand::Capture(args),
        }) => {
            assert_eq!(args.conn.as_deref(), Some("dev-pg"));
            assert_eq!(args.schema.as_deref(), Some("public"));
            assert_eq!(args.label.as_deref(), Some("v1.2.0"));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match Cli::try_parse_from([
        "zql",
        "snapshot",
        "ls",
        "--connection",
        "dev-pg",
        "--limit",
        "15",
    ])
    .unwrap()
    .command
    {
        Some(Command::Snapshot {
            action: SnapshotCommand::Ls(args),
        }) => {
            assert_eq!(args.connection.as_deref(), Some("dev-pg"));
            assert_eq!(args.limit, Some(15));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    match Cli::try_parse_from([
        "zql",
        "snapshot",
        "drift",
        "42",
        "--target-snapshot",
        "45",
        "--fail-on-drift",
    ])
    .unwrap()
    .command
    {
        Some(Command::Snapshot {
            action: SnapshotCommand::Drift(args),
        }) => {
            assert_eq!(args.id.as_deref(), Some("42"));
            assert_eq!(args.target_snapshot.as_deref(), Some("45"));
            assert!(args.fail_on_drift);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    // sql fmt & format alias
    match Cli::try_parse_from([
        "zql",
        "sql",
        "fmt",
        "-c",
        "select 1",
        "--dialect",
        "pg",
        "--style",
        "river",
        "--indent",
        "spaces2",
        "--keyword-case",
        "lower",
        "--comma",
        "leading",
        "--check",
    ])
    .unwrap()
    .command
    {
        Some(Command::Sql {
            action: SqlCommand::Fmt(args),
        }) => {
            assert_eq!(args.sql.as_deref(), Some("select 1"));
            assert_eq!(args.dialect.as_deref(), Some("pg"));
            assert_eq!(args.style, Some(SqlFormatStyleArg::River));
            assert_eq!(args.indent, Some(SqlIndentStyleArg::Spaces2));
            assert_eq!(args.keyword_case, Some(SqlKeywordCaseArg::Lower));
            assert_eq!(args.comma, Some(SqlCommaPositionArg::Leading));
            assert!(args.check);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    assert!(matches!(
        Cli::try_parse_from(["zql", "sql", "format", "-f", "q.sql"])
            .unwrap()
            .command,
        Some(Command::Sql {
            action: SqlCommand::Fmt(_)
        })
    ));

    // completions for all 4 shells (+ pwsh alias)
    for (raw, expected) in [
        ("bash", ShellArg::Bash),
        ("zsh", ShellArg::Zsh),
        ("fish", ShellArg::Fish),
        ("powershell", ShellArg::Powershell),
        ("pwsh", ShellArg::Powershell),
    ] {
        match Cli::try_parse_from(["zql", "completions", raw])
            .unwrap()
            .command
        {
            Some(Command::Completions(args)) => assert_eq!(args.shell, expected),
            other => panic!("unexpected command for {raw}: {other:?}"),
        }
    }
}

#[test]
fn validation_normalization_and_unified_diff_helpers() {
    assert_eq!(OutputFormat::parse("markdown").unwrap(), OutputFormat::Markdown);
    assert_eq!(OutputFormat::parse("md").unwrap(), OutputFormat::Markdown);
    assert_eq!(OutputFormat::Markdown.as_str(), "markdown");
    assert!(OutputFormat::Markdown.is_human());
    assert!(!OutputFormat::Json.is_human());

    // Snapshot ID validation rejects non-numeric and traversal payloads
    assert_eq!(validate_snapshot_id("42", Locale::En).unwrap(), 42);
    for bad in ["0", "-1", "abc", "1/../2", ""] {
        let err = validate_snapshot_id(bad, Locale::En).unwrap_err();
        assert_eq!(err.code, "INVALID_SNAPSHOT_ID");
        assert_eq!(err.exit_code, ExitCode::UsageError);
    }

    // Dialect parser covers all 11 dialects and aliases
    assert_eq!(
        parse_db_type_dialect("pg", Locale::En).unwrap(),
        DbType::PostgreSql
    );
    assert_eq!(
        parse_db_type_dialect("mssql", Locale::En).unwrap(),
        DbType::SqlServer
    );
    assert_eq!(
        parse_db_type_dialect("ob-mysql", Locale::En).unwrap(),
        DbType::OceanBaseMySql
    );
    assert_eq!(
        parse_db_type_dialect("dameng", Locale::En).unwrap(),
        DbType::Dameng
    );
    assert_eq!(
        parse_db_type_dialect("invalid-db", Locale::En)
            .unwrap_err()
            .code,
        "INVALID_DIALECT"
    );

    // Format check normalization
    assert_eq!(
        normalize_sql_for_format_check("SELECT 1\r\n"),
        normalize_sql_for_format_check("SELECT 1")
    );
    assert_eq!(
        normalize_sql_for_format_check("\u{FEFF}SELECT\r\n    1\n"),
        "SELECT\n    1"
    );
    assert_ne!(
        normalize_sql_for_format_check("  SELECT 1\n"),
        normalize_sql_for_format_check("SELECT 1")
    );
    assert_ne!(
        normalize_sql_for_format_check("SELECT 1\n\n"),
        normalize_sql_for_format_check("SELECT 1")
    );

    // Unified line diff
    let diff = build_unified_line_diff("select a, b\nfrom users", "SELECT\n    a,\n    b\nFROM users", "q.sql");
    assert!(diff.contains("--- q.sql (original)"));
    assert!(diff.contains("+++ q.sql (formatted)"));
    assert!(diff.contains("-select a, b"));
    assert!(diff.contains("+FROM users"));

    // ExitCode::DiffDetected
    let err = CliError::diff_detected("SCHEMA_DRIFT_DETECTED", "drift");
    assert_eq!(err.exit_code, ExitCode::DiffDetected);
    assert_eq!(err.exit_code.as_i32(), 4);
    assert_eq!(
        format_error_output(&err, OutputFormat::Markdown),
        "[SCHEMA_DRIFT_DETECTED] drift"
    );
}

// ===========================================================================
// 2. Markdown & Multi-Format Renderers Across All 3 Locales
// ===========================================================================

#[test]
fn markdown_table_and_diff_snapshot_renderers_all_formats_and_locales() {
    // Markdown pipe & newline escaping
    let md = format_markdown_table(
        &["Name".into(), "Expr".into()],
        &[vec![json!("a|b"), json!("line1\nline2")]],
    );
    assert!(md.contains("| Name | Expr |"));
    assert!(md.contains("| --- | --- |"));
    assert!(md.contains("| a\\|b | line1 line2 |"));

    with_locale(Locale::En, || {
        let kv_md = format_key_value(
            OutputFormat::Markdown,
            &[("ID".into(), json!(7)), ("Status".into(), json!("OK"))],
            None,
        );
        assert!(kv_md.contains("| Field | Value |"));
        assert!(kv_md.contains("| ID | 7 |"));
        assert!(!contains_cjk(&kv_md));

        let tab_md = format_tabular(
            OutputFormat::Markdown,
            &["Col".into()],
            &[vec![json!("v")]],
            None,
        );
        assert!(tab_md.contains("| Col |"));
    });

    let schema_resp = SchemaDiffResponseDto {
        added_tables: 1,
        removed_tables: 0,
        modified_tables: 1,
        identical_tables: 3,
        items: vec![
            TableDiffItemDto {
                table_name: "users".into(),
                status: "MODIFIED".into(),
                column_diffs: vec!["+ email varchar(255)".into()],
                index_diffs: vec!["+ idx_users_email".into()],
                ddl_statements: vec!["ALTER TABLE users ADD COLUMN email VARCHAR(255);".into()],
            },
            TableDiffItemDto {
                table_name: "audit_v2".into(),
                status: "ADDED".into(),
                column_diffs: vec!["+ 4 columns".into()],
                index_diffs: vec![],
                ddl_statements: vec!["CREATE TABLE audit_v2 (id BIGINT);".into()],
            },
            TableDiffItemDto {
                table_name: "settings".into(),
                status: "IDENTICAL".into(),
                column_diffs: vec![],
                index_diffs: vec![],
                ddl_statements: vec![],
            },
        ],
        migration_script: "ALTER TABLE users ADD COLUMN email VARCHAR(255);".into(),
        warnings: vec!["Skipped view v_summary".into()],
    };

    let data_resp = DataDiffResponseDto {
        source: None,
        target: None,
        source_table: "users".into(),
        target_table: "users".into(),
        key_columns: vec!["id".into()],
        columns: vec!["id".into(), "name".into()],
        summary: DiffSummaryDto {
            only_in_source: 1,
            only_in_target: 0,
            different: 1,
            identical: 10,
        },
        rows: vec![DataDiffRowDto {
            key: vec![json!("42")],
            columns: vec!["name".into()],
            change: "DIFFERENT".into(),
            source_values: vec![json!("Alice")],
            target_values: vec![Value::Null],
        }],
        script: vec!["UPDATE users SET name = 'Alice' WHERE id = 42;".into()],
        truncated: false,
        warnings: vec![],
    };

    let snap_summary = SchemaSnapshotSummaryDto {
        id: 10,
        connection_id: 1,
        schema_name: "public".into(),
        label: Some("v1.0".into()),
        table_count: 12,
        checksum: "abcdef0123456789fedcba".into(),
        captured_by: "admin".into(),
        captured_at: "2026-12-31T00:00:00Z".into(),
        last_seen_at: "2026-12-31T00:00:00Z".into(),
    };
    let capture_resp = SchemaSnapshotCaptureResponseDto {
        snapshot: snap_summary.clone(),
        changed: true,
        warnings: vec![],
    };
    let drift_resp = SchemaSnapshotDriftResponseDto {
        baseline: snap_summary.clone(),
        target: None,
        target_label: "Live Schema".into(),
        summary: DiffSummaryDto {
            only_in_source: 1,
            only_in_target: 0,
            different: 1,
            identical: 10,
        },
        tables: schema_resp.items.clone(),
        audit_events: vec![json!({"id": 1, "action": "TABLE_DESIGN_EXECUTE"})],
        warnings: vec![],
    };

    for &loc in Locale::ALL {
        with_locale(loc, || {
            for fmt in [
                OutputFormat::Table,
                OutputFormat::Json,
                OutputFormat::Ndjson,
                OutputFormat::Csv,
                OutputFormat::Markdown,
            ] {
                let s_out = render_schema_diff_output(
                    fmt,
                    loc,
                    "dev/public",
                    "prod/public",
                    &schema_resp,
                    true,
                    false,
                );
                let d_out = render_data_diff_output(
                    fmt,
                    loc,
                    "dev:users",
                    "prod:users",
                    &data_resp,
                    true,
                );
                let c_out = render_snapshot_capture_output(fmt, loc, &capture_resp);
                let l_out = render_snapshot_list_output(fmt, loc, std::slice::from_ref(&snap_summary));
                let dr_out = render_snapshot_drift_output(fmt, loc, &drift_resp, false);

                for rendered in [&s_out, &d_out, &c_out, &l_out, &dr_out] {
                    assert!(!rendered.trim().is_empty());
                    if loc == Locale::En {
                        assert!(
                            !contains_cjk(rendered),
                            "English output ({fmt:?}) leaked CJK:\n{rendered}"
                        );
                    }
                }
                if fmt == OutputFormat::Markdown {
                    assert!(s_out.contains("## "));
                    assert!(s_out.contains("```sql"));
                    assert!(s_out.contains("ALTER TABLE users"));
                    assert!(!s_out.contains("`settings`")); // IDENTICAL filtered by default
                    assert!(d_out.contains("```sql"));
                    assert!(d_out.contains("NULL"));
                    assert!(dr_out.contains("## "));
                    assert!(dr_out.contains("| --- |"));
                }
                if fmt == OutputFormat::Json {
                    let _: Value = serde_json::from_str(&s_out).unwrap();
                    let _: Value = serde_json::from_str(&d_out).unwrap();
                    let _: Value = serde_json::from_str(&c_out).unwrap();
                    let _: Value = serde_json::from_str(&l_out).unwrap();
                    let _: Value = serde_json::from_str(&dr_out).unwrap();
                }
            }
        });
    }
}

// ===========================================================================
// 3. E2E Mock HTTP Integration Tests (`ExitCode::DiffDetected (4)` vs `0`)
// ===========================================================================

#[tokio::test]
async fn e2e_diff_schema_drift_and_clean_gates() {
    let (server_url, recorded, srv) = spawn_mock_server(|req| {
        if req.method == "POST" && req.path == "/api/schema-diff" {
            let body: Value = serde_json::from_str(&req.body).unwrap_or_default();
            if body.get("targetSchema").and_then(Value::as_str) == Some("clean") {
                return (
                    "200 OK",
                    json!({
                        "addedTables": 0,
                        "removedTables": 0,
                        "modifiedTables": 0,
                        "identicalTables": 4,
                        "items": [{
                            "tableName": "users",
                            "status": "IDENTICAL",
                            "columnDiffs": [],
                            "indexDiffs": [],
                            "ddlStatements": []
                        }],
                        "migrationScript": "",
                        "warnings": []
                    })
                    .to_string(),
                );
            }
            return (
                "200 OK",
                json!({
                    "addedTables": 1,
                    "removedTables": 0,
                    "modifiedTables": 1,
                    "identicalTables": 2,
                    "items": [
                        {
                            "tableName": "users",
                            "status": "MODIFIED",
                            "columnDiffs": ["+ email varchar(255)"],
                            "indexDiffs": [],
                            "ddlStatements": ["ALTER TABLE users ADD COLUMN email VARCHAR(255);"]
                        },
                        {
                            "tableName": "events",
                            "status": "ADDED",
                            "columnDiffs": ["+ 3 columns"],
                            "indexDiffs": [],
                            "ddlStatements": ["CREATE TABLE events (id BIGINT);"]
                        }
                    ],
                    "migrationScript": "ALTER TABLE users ADD COLUMN email VARCHAR(255);",
                    "warnings": []
                })
                .to_string(),
            );
        }
        ("404 Not Found", r#"{"code":"NOT_FOUND","message":"unknown"}"#.to_string())
    })
    .await;

    // 1. Drift detected + --fail-on-drift + markdown + --ddl + --include-drops -> exit 4
    let out_drift = tokio::task::spawn_blocking({
        let url = server_url.clone();
        move || {
            run_zql_subprocess(
                &[
                    "--lang",
                    "en",
                    "--server",
                    &url,
                    "--format",
                    "markdown",
                    "diff",
                    "schema",
                    "--source",
                    "dev-pg",
                    "--target",
                    "prod-pg",
                    "--source-schema",
                    "public",
                    "--target-schema",
                    "public",
                    "--table",
                    "users,events",
                    "--include-drops",
                    "--ddl",
                    "--fail-on-drift",
                ],
                None,
                &[],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(out_drift.status.code(), Some(ExitCode::DiffDetected.as_i32()));
    let stdout = String::from_utf8_lossy(&out_drift.stdout);
    let stderr = String::from_utf8_lossy(&out_drift.stderr);
    assert!(stdout.contains("## Schema Diff:"), "stdout: {stdout}");
    assert!(stdout.contains("`users`"), "stdout: {stdout}");
    assert!(stdout.contains("```sql\nALTER TABLE users"), "stdout: {stdout}");
    assert!(stderr.contains("SCHEMA_DRIFT_DETECTED"), "stderr: {stderr}");
    assert!(!contains_cjk(&stdout));
    assert!(!contains_cjk(&stderr));

    // Verify exact request payload sent to POST /api/schema-diff
    {
        let reqs = recorded.lock().unwrap();
        let diff_req = reqs
            .iter()
            .find(|r| r.method == "POST" && r.path == "/api/schema-diff")
            .expect("POST /api/schema-diff recorded");
        let parsed: Value = serde_json::from_str(&diff_req.body).unwrap();
        assert_eq!(parsed["sourceConnectionId"], 1);
        assert_eq!(parsed["targetConnectionId"], 2);
        assert_eq!(parsed["sourceSchema"], "public");
        assert_eq!(parsed["targetSchema"], "public");
        assert_eq!(parsed["includeDrops"], true);
        assert_eq!(parsed["tables"], json!(["users", "events"]));
    }

    // 2. Drift present WITHOUT --fail-on-drift -> exit 0
    let out_no_fail = tokio::task::spawn_blocking({
        let url = server_url.clone();
        move || {
            run_zql_subprocess(
                &[
                    "--lang",
                    "en",
                    "--server",
                    &url,
                    "--format",
                    "json",
                    "diff",
                    "schema",
                    "--source",
                    "dev-pg",
                    "--target",
                    "prod-pg",
                ],
                None,
                &[],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(out_no_fail.status.code(), Some(0));
    let json_val: Value = serde_json::from_slice(&out_no_fail.stdout).unwrap();
    assert_eq!(json_val["modifiedTables"], 1);

    // 3. Clean schema WITH --fail-on-drift -> exit 0
    let out_clean = tokio::task::spawn_blocking({
        let url = server_url.clone();
        move || {
            run_zql_subprocess(
                &[
                    "--lang",
                    "en",
                    "--server",
                    &url,
                    "--format",
                    "markdown",
                    "diff",
                    "schema",
                    "--source",
                    "dev-pg",
                    "--target",
                    "prod-pg",
                    "--target-schema",
                    "clean",
                    "--fail-on-drift",
                ],
                None,
                &[],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(out_clean.status.code(), Some(0));
    let clean_stdout = String::from_utf8_lossy(&out_clean.stdout);
    assert!(clean_stdout.contains("No drift"), "stdout: {clean_stdout}");

    srv.abort();
}

#[tokio::test]
async fn e2e_diff_data_drift_and_clean_gates() {
    let (server_url, recorded, srv) = spawn_mock_server(|req| {
        if req.method == "POST" && req.path == "/api/schema-diff/data" {
            let body: Value = serde_json::from_str(&req.body).unwrap_or_default();
            if body.get("sourceTable").and_then(Value::as_str) == Some("clean_tbl") {
                return (
                    "200 OK",
                    json!({
                        "sourceTable": "clean_tbl",
                        "targetTable": "clean_tbl",
                        "keyColumns": ["id"],
                        "columns": ["id", "name"],
                        "summary": {
                            "onlyInSource": 0,
                            "onlyInTarget": 0,
                            "different": 0,
                            "identical": 5
                        },
                        "rows": [],
                        "script": [],
                        "truncated": false,
                        "warnings": []
                    })
                    .to_string(),
                );
            }
            return (
                "200 OK",
                json!({
                    "sourceTable": "users",
                    "targetTable": "users",
                    "keyColumns": ["id"],
                    "columns": ["id", "name"],
                    "summary": {
                        "onlyInSource": 1,
                        "onlyInTarget": 0,
                        "different": 1,
                        "identical": 8
                    },
                    "rows": [
                        {
                            "key": ["7"],
                            "columns": ["name"],
                            "change": "DIFFERENT",
                            "sourceValues": ["Alice"],
                            "targetValues": ["Bob"]
                        }
                    ],
                    "script": ["UPDATE users SET name = 'Alice' WHERE id = 7;"],
                    "truncated": true,
                    "warnings": []
                })
                .to_string(),
            );
        }
        ("404 Not Found", r#"{"code":"NOT_FOUND","message":"unknown"}"#.to_string())
    })
    .await;

    // 1. Data drift + --fail-on-drift + markdown + --script + --quiet (truncation warning still emitted!) -> exit 4
    let out_drift = tokio::task::spawn_blocking({
        let url = server_url.clone();
        move || {
            run_zql_subprocess(
                &[
                    "--lang",
                    "en",
                    "--quiet",
                    "--server",
                    &url,
                    "--format",
                    "markdown",
                    "diff",
                    "data",
                    "--source",
                    "dev-pg",
                    "--target",
                    "prod-pg",
                    "--table",
                    "public.users",
                    "--key",
                    "id",
                    "--include-deletes",
                    "--max-rows",
                    "250",
                    "--script",
                    "--fail-on-drift",
                ],
                None,
                &[],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(out_drift.status.code(), Some(ExitCode::DiffDetected.as_i32()));
    let stdout = String::from_utf8_lossy(&out_drift.stdout);
    let stderr = String::from_utf8_lossy(&out_drift.stderr);
    assert!(stdout.contains("## Data Diff:"), "stdout: {stdout}");
    assert!(stdout.contains("`DIFFERENT`"), "stdout: {stdout}");
    assert!(stdout.contains("```sql\nUPDATE users"), "stdout: {stdout}");
    assert!(stderr.contains("DATA_DRIFT_DETECTED"), "stderr: {stderr}");
    assert!(stderr.contains("truncated"), "stderr: {stderr}");

    {
        let reqs = recorded.lock().unwrap();
        let req = reqs
            .iter()
            .find(|r| r.method == "POST" && r.path == "/api/schema-diff/data")
            .unwrap();
        let parsed: Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(parsed["sourceConnectionId"], 1);
        assert_eq!(parsed["targetConnectionId"], 2);
        assert_eq!(parsed["sourceSchema"], "public");
        assert_eq!(parsed["sourceTable"], "users");
        assert_eq!(parsed["targetTable"], "users");
        assert_eq!(parsed["keyColumns"], json!(["id"]));
        assert_eq!(parsed["includeDeletes"], true);
        assert_eq!(parsed["maxRows"], 250);
    }

    // 2. Clean data + --fail-on-drift -> exit 0
    let out_clean = tokio::task::spawn_blocking({
        let url = server_url.clone();
        move || {
            run_zql_subprocess(
                &[
                    "--lang",
                    "en",
                    "--server",
                    &url,
                    "--format",
                    "table",
                    "diff",
                    "data",
                    "--source",
                    "dev-pg",
                    "--target",
                    "prod-pg",
                    "--table",
                    "clean_tbl",
                    "--fail-on-drift",
                ],
                None,
                &[],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(out_clean.status.code(), Some(0));

    srv.abort();
}

#[tokio::test]
async fn e2e_snapshot_capture_ls_and_drift_gates() {
    let (server_url, recorded, srv) = spawn_mock_server(|req| {
        if req.method == "POST" && req.path == "/api/schema-snapshots" {
            return (
                "200 OK",
                json!({
                    "snapshot": {
                        "id": 10,
                        "connectionId": 1,
                        "schemaName": "public",
                        "label": "release-1",
                        "tableCount": 12,
                        "checksum": "1234567890abcdef1234567890abcdef",
                        "capturedBy": "admin",
                        "capturedAt": "2026-12-31T00:00:00Z",
                        "lastSeenAt": "2026-12-31T00:00:00Z"
                    },
                    "changed": true,
                    "warnings": []
                })
                .to_string(),
            );
        }
        if req.method == "GET" && req.path.starts_with("/api/schema-snapshots?") {
            return (
                "200 OK",
                json!([
                    {
                        "id": 10,
                        "connectionId": 1,
                        "schemaName": "public",
                        "label": "release-1",
                        "tableCount": 12,
                        "checksum": "1234567890abcdef1234567890abcdef",
                        "capturedBy": "admin",
                        "capturedAt": "2026-12-31T00:00:00Z",
                        "lastSeenAt": "2026-12-31T00:00:00Z"
                    }
                ])
                .to_string(),
            );
        }
        if req.method == "GET" && req.path == "/api/schema-snapshots/10/drift" {
            return (
                "200 OK",
                json!({
                    "baseline": {
                        "id": 10,
                        "connectionId": 1,
                        "schemaName": "public",
                        "label": "release-1",
                        "tableCount": 12,
                        "checksum": "1234567890abcdef",
                        "capturedBy": "admin",
                        "capturedAt": "2026-12-31T00:00:00Z",
                        "lastSeenAt": "2026-12-31T00:00:00Z"
                    },
                    "target": null,
                    "targetLabel": "Live Schema",
                    "summary": {
                        "onlyInSource": 1,
                        "onlyInTarget": 0,
                        "different": 1,
                        "identical": 10
                    },
                    "tables": [
                        {
                            "tableName": "orders",
                            "status": "MODIFIED",
                            "columnDiffs": ["+ col note text"],
                            "indexDiffs": [],
                            "ddlStatements": []
                        }
                    ],
                    "auditEvents": [],
                    "warnings": []
                })
                .to_string(),
            );
        }
        if req.method == "GET"
            && req.path == "/api/schema-snapshots/11/drift?targetSnapshotId=12"
        {
            return (
                "200 OK",
                json!({
                    "baseline": {
                        "id": 11,
                        "connectionId": 1,
                        "schemaName": "public",
                        "label": "v1",
                        "tableCount": 12,
                        "checksum": "aaaa",
                        "capturedBy": "admin",
                        "capturedAt": "2026-12-30T00:00:00Z",
                        "lastSeenAt": "2026-12-30T00:00:00Z"
                    },
                    "target": {
                        "id": 12,
                        "connectionId": 1,
                        "schemaName": "public",
                        "label": "v2",
                        "tableCount": 12,
                        "checksum": "aaaa",
                        "capturedBy": "admin",
                        "capturedAt": "2026-12-31T00:00:00Z",
                        "lastSeenAt": "2026-12-31T00:00:00Z"
                    },
                    "targetLabel": "2026-12-31T00:00:00Z",
                    "summary": {
                        "onlyInSource": 0,
                        "onlyInTarget": 0,
                        "different": 0,
                        "identical": 12
                    },
                    "tables": [],
                    "auditEvents": [],
                    "warnings": []
                })
                .to_string(),
            );
        }
        ("404 Not Found", r#"{"code":"NOT_FOUND","message":"unknown"}"#.to_string())
    })
    .await;

    // 1. snapshot capture
    let cap = tokio::task::spawn_blocking({
        let url = server_url.clone();
        move || {
            run_zql_subprocess(
                &[
                    "--lang",
                    "en",
                    "--server",
                    &url,
                    "--format",
                    "json",
                    "snapshot",
                    "capture",
                    "dev-pg",
                    "--schema",
                    "public",
                    "--label",
                    "release-1",
                ],
                None,
                &[],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(cap.status.code(), Some(0));
    let cap_json: Value = serde_json::from_slice(&cap.stdout).unwrap();
    assert_eq!(cap_json["snapshot"]["id"], 10);
    assert_eq!(cap_json["changed"], true);

    // 2. snapshot ls
    let ls = tokio::task::spawn_blocking({
        let url = server_url.clone();
        move || {
            run_zql_subprocess(
                &[
                    "--lang",
                    "en",
                    "--server",
                    &url,
                    "--format",
                    "markdown",
                    "snapshot",
                    "ls",
                    "dev-pg",
                    "--schema",
                    "public",
                    "--limit",
                    "10",
                ],
                None,
                &[],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(ls.status.code(), Some(0));
    let ls_stdout = String::from_utf8_lossy(&ls.stdout);
    assert!(ls_stdout.contains("| ID |"), "stdout: {ls_stdout}");
    assert!(ls_stdout.contains("release-1"), "stdout: {ls_stdout}");

    // 3. snapshot drift (by ID) WITH drift + --fail-on-drift -> exit 4
    let drift_fail = tokio::task::spawn_blocking({
        let url = server_url.clone();
        move || {
            run_zql_subprocess(
                &[
                    "--lang",
                    "en",
                    "--server",
                    &url,
                    "--format",
                    "markdown",
                    "snapshot",
                    "drift",
                    "10",
                    "--fail-on-drift",
                ],
                None,
                &[],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(
        drift_fail.status.code(),
        Some(ExitCode::DiffDetected.as_i32())
    );
    let drift_stdout = String::from_utf8_lossy(&drift_fail.stdout);
    assert!(drift_stdout.contains("## Schema Drift: Snapshot #10"), "stdout: {drift_stdout}");
    assert!(drift_stdout.contains("`orders`"), "stdout: {drift_stdout}");
    assert!(String::from_utf8_lossy(&drift_fail.stderr).contains("SCHEMA_DRIFT_DETECTED"));

    // 4. snapshot drift (by --connection resolving latest snapshot #10) -> exit 4
    let drift_by_conn = tokio::task::spawn_blocking({
        let url = server_url.clone();
        move || {
            run_zql_subprocess(
                &[
                    "--lang",
                    "en",
                    "--server",
                    &url,
                    "--format",
                    "table",
                    "snapshot",
                    "drift",
                    "--connection",
                    "dev-pg",
                    "--schema",
                    "public",
                    "--fail-on-drift",
                ],
                None,
                &[],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(
        drift_by_conn.status.code(),
        Some(ExitCode::DiffDetected.as_i32())
    );

    // 5. snapshot drift (baseline 11 vs target 12, clean) -> exit 0
    let drift_clean = tokio::task::spawn_blocking({
        let url = server_url.clone();
        move || {
            run_zql_subprocess(
                &[
                    "--lang",
                    "en",
                    "--server",
                    &url,
                    "--format",
                    "markdown",
                    "snapshot",
                    "drift",
                    "11",
                    "--target-snapshot",
                    "12",
                    "--fail-on-drift",
                ],
                None,
                &[],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(drift_clean.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&drift_clean.stdout).contains("No drift"));

    // Verify exact capture & ls requests
    {
        let reqs = recorded.lock().unwrap();
        let cap_req = reqs
            .iter()
            .find(|r| r.method == "POST" && r.path == "/api/schema-snapshots")
            .unwrap();
        let cap_body: Value = serde_json::from_str(&cap_req.body).unwrap();
        assert_eq!(cap_body["connectionId"], 1);
        assert_eq!(cap_body["schemaName"], "public");
        assert_eq!(cap_body["label"], "release-1");
        assert!(
            reqs.iter()
                .any(|r| r.method == "GET" && r.path == "/api/schema-snapshots?connectionId=1&schemaName=public&limit=10")
        );
    }

    srv.abort();
}

#[tokio::test]
async fn e2e_sql_fmt_normal_and_check_mode_never_modifies_files() {
    let (server_url, recorded, srv) = spawn_mock_server(|req| {
        if req.method == "POST" && req.path == "/api/sql/format" {
            let body: Value = serde_json::from_str(&req.body).unwrap_or_default();
            let input = body.get("sql").and_then(Value::as_str).unwrap_or("");
            let formatted = if input.to_ascii_lowercase().contains("users") {
                "SELECT\n    a,\n    b\nFROM users\nWHERE id = 1"
            } else {
                "SELECT 1"
            };
            return ("200 OK", json!({ "sql": formatted }).to_string());
        }
        ("404 Not Found", r#"{"code":"NOT_FOUND","message":"unknown"}"#.to_string())
    })
    .await;

    let dir = temp_dir("sql-fmt");
    let unformatted_file = dir.join("unformatted.sql");
    let original_unformatted = "select a, b from users where id = 1\n";
    fs::write(&unformatted_file, original_unformatted).unwrap();

    let formatted_crlf_file = dir.join("formatted_crlf.sql");
    let original_formatted_crlf = "SELECT\r\n    a,\r\n    b\r\nFROM users\r\nWHERE id = 1\r\n";
    fs::write(&formatted_crlf_file, original_formatted_crlf).unwrap();

    // 1. Non-check mode outputs raw formatted SQL directly to stdout (even when piped!)
    let fmt_out = tokio::task::spawn_blocking({
        let url = server_url.clone();
        move || {
            run_zql_subprocess(
                &[
                    "--lang",
                    "en",
                    "--server",
                    &url,
                    "sql",
                    "fmt",
                    "-c",
                    "select a, b from users where id = 1",
                    "--dialect",
                    "postgresql",
                    "--style",
                    "river",
                    "--indent",
                    "spaces2",
                ],
                None,
                &[],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(fmt_out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&fmt_out.stdout),
        "SELECT\n    a,\n    b\nFROM users\nWHERE id = 1\n"
    );

    // Verify request payload included dbType and options
    {
        let reqs = recorded.lock().unwrap();
        let req = reqs
            .iter()
            .find(|r| r.method == "POST" && r.path == "/api/sql/format")
            .unwrap();
        let parsed: Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(parsed["dbType"], "postgresql");
        assert_eq!(parsed["options"]["style"], "river");
        assert_eq!(parsed["options"]["indent"], "spaces2");
    }

    // 2. --check on unformatted file -> exit 4, clear diff on stdout, file NEVER modified
    let check_fail = tokio::task::spawn_blocking({
        let url = server_url.clone();
        let path = unformatted_file.clone();
        move || {
            run_zql_subprocess(
                &[
                    "--lang",
                    "en",
                    "--server",
                    &url,
                    "sql",
                    "fmt",
                    "--check",
                    "-f",
                    path.to_str().unwrap(),
                ],
                None,
                &[],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(
        check_fail.status.code(),
        Some(ExitCode::DiffDetected.as_i32())
    );
    let check_stdout = String::from_utf8_lossy(&check_fail.stdout);
    assert!(check_stdout.contains("-select a, b from users where id = 1"), "stdout: {check_stdout}");
    assert!(check_stdout.contains("+FROM users"), "stdout: {check_stdout}");
    assert!(String::from_utf8_lossy(&check_fail.stderr).contains("SQL_FORMAT_DIFF"));
    // File must remain byte-for-byte untouched!
    assert_eq!(
        fs::read_to_string(&unformatted_file).unwrap(),
        original_unformatted
    );

    // 3. --check on already-formatted CRLF file -> normalized match -> exit 0, file untouched
    let check_ok = tokio::task::spawn_blocking({
        let url = server_url.clone();
        let path = formatted_crlf_file.clone();
        move || {
            run_zql_subprocess(
                &[
                    "--lang",
                    "en",
                    "--server",
                    &url,
                    "sql",
                    "fmt",
                    "--check",
                    "-f",
                    path.to_str().unwrap(),
                ],
                None,
                &[],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(check_ok.status.code(), Some(0));
    assert_eq!(
        fs::read_to_string(&formatted_crlf_file).unwrap(),
        original_formatted_crlf
    );

    // 4. --check via piped stdin (mismatch, markdown format -> exit 4; match -> exit 0)
    let stdin_fail = tokio::task::spawn_blocking({
        let url = server_url.clone();
        move || {
            run_zql_subprocess(
                &[
                    "--lang",
                    "en",
                    "--server",
                    &url,
                    "--format",
                    "markdown",
                    "sql",
                    "fmt",
                    "--check",
                ],
                Some(b"select 1\n"),
                &[],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(
        stdin_fail.status.code(),
        Some(ExitCode::DiffDetected.as_i32())
    );
    let stdin_md = String::from_utf8_lossy(&stdin_fail.stdout);
    assert!(stdin_md.contains("```diff"), "stdout: {stdin_md}");
    assert!(stdin_md.contains("-select 1"), "stdout: {stdin_md}");
    assert!(stdin_md.contains("+SELECT 1"), "stdout: {stdin_md}");

    let stdin_ok = tokio::task::spawn_blocking({
        let url = server_url.clone();
        move || {
            run_zql_subprocess(
                &["--lang", "en", "--server", &url, "sql", "fmt", "--check"],
                Some(b"SELECT 1\n"),
                &[],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(stdin_ok.status.code(), Some(0));

    // 5. Explicit --format json in non-check mode outputs JSON envelope
    let fmt_json = tokio::task::spawn_blocking({
        let url = server_url.clone();
        move || {
            run_zql_subprocess(
                &[
                    "--lang",
                    "en",
                    "--server",
                    &url,
                    "--format",
                    "json",
                    "sql",
                    "fmt",
                    "select 1",
                ],
                None,
                &[],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(fmt_json.status.code(), Some(0));
    let val: Value = serde_json::from_slice(&fmt_json.stdout).unwrap();
    assert_eq!(val["sql"], "SELECT 1");

    // 6. Security boundary: explicit --server NEVER inherits profile credentials,
    // and X-Zql-Lang header matches --lang.
    let cfg_path = dir.join("profiles.json");
    fs::write(
        &cfg_path,
        json!({
            "defaultProfile": "corp",
            "profiles": {
                "corp": {
                    "url": "https://corp.example.com",
                    "token": "zql_pat_should_never_leak",
                    "headers": { "X-Secret-Gateway": "top-secret" }
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let iso_out = tokio::task::spawn_blocking({
        let url = server_url.clone();
        let cfg = cfg_path.clone();
        move || {
            run_zql_subprocess(
                &[
                    "--lang",
                    "zh-TW",
                    "--server",
                    &url,
                    "sql",
                    "fmt",
                    "-c",
                    "SELECT 1",
                ],
                None,
                &[("ZQL_CONFIG", cfg.to_str().unwrap())],
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(iso_out.status.code(), Some(0));
    {
        let reqs = recorded.lock().unwrap();
        let last_fmt = reqs
            .iter()
            .rev()
            .find(|r| r.method == "POST" && r.path == "/api/sql/format")
            .unwrap();
        assert!(
            !last_fmt
                .headers
                .iter()
                .any(|(k, v)| k == "authorization" || v.contains("zql_pat_should_never_leak")),
            "explicit --server leaked profile Authorization header: {:?}",
            last_fmt.headers
        );
        assert!(
            !last_fmt
                .headers
                .iter()
                .any(|(k, _)| k == "x-secret-gateway"),
            "explicit --server leaked profile custom header: {:?}",
            last_fmt.headers
        );
        assert!(
            last_fmt
                .headers
                .iter()
                .any(|(k, v)| k == "x-zql-lang" && v == "zh-TW"),
            "missing X-Zql-Lang: zh-TW header: {:?}",
            last_fmt.headers
        );
    }

    srv.abort();
    let _ = fs::remove_dir_all(&dir);
}

// ===========================================================================
// 4. Shell Completions (All 4 Shells, Zero Server Dependency, Syntax Valid)
// ===========================================================================

#[test]
fn completions_generate_valid_scripts_for_all_four_shells() {
    let common_tokens = [
        "diff",
        "schema",
        "data",
        "snapshot",
        "capture",
        "drift",
        "fmt",
        "completions",
        "markdown",
        "powershell",
    ];
    let flag_names = ["fail-on-drift", "include-drops", "check"];

    for shell in [
        ShellArg::Bash,
        ShellArg::Zsh,
        ShellArg::Fish,
        ShellArg::Powershell,
    ] {
        let expected_flags: Vec<String> = flag_names
            .iter()
            .map(|name| {
                if shell == ShellArg::Fish {
                    format!("-l {name}")
                } else {
                    format!("--{name}")
                }
            })
            .collect();

        // Test unit generator across all 3 locales
        for &loc in Locale::ALL {
            let cmd = localized_command(loc);
            let script = generate_completions(shell, &cmd);
            assert!(
                !script.trim().is_empty(),
                "empty completion script for {shell:?}/{loc}"
            );
            for tok in common_tokens {
                assert!(
                    script.contains(tok),
                    "missing token {tok:?} in {shell:?} ({loc}) completion script"
                );
            }
            for flag in &expected_flags {
                assert!(
                    script.contains(flag),
                    "missing flag {flag:?} in {shell:?} ({loc}) completion script"
                );
            }
            if loc == Locale::En {
                assert!(
                    !contains_cjk(&script),
                    "English {shell:?} completion script leaked CJK"
                );
            }
        }

        // Test subprocess execution with NO running server & isolated empty config
        let out = run_zql_subprocess(
            &["--lang", "en", "completions", shell.as_str()],
            None,
            &[("ZQL_HOME", "/nonexistent-zql-home-for-completions-test")],
        );
        assert_eq!(
            out.status.code(),
            Some(0),
            "completions {} failed: {}",
            shell.as_str(),
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        for tok in common_tokens {
            assert!(
                stdout.contains(tok),
                "subprocess completions {} missing {tok:?}",
                shell.as_str()
            );
        }
        for flag in &expected_flags {
            assert!(
                stdout.contains(flag),
                "subprocess completions {} missing flag {flag:?}",
                shell.as_str()
            );
        }
        assert!(!contains_cjk(&stdout));

        // Verify shell syntax directly when bash/zsh is available on host
        #[cfg(unix)]
        if matches!(shell, ShellArg::Bash | ShellArg::Zsh) {
            let shell_bin = shell.as_str();
            if let Ok(mut child) = ProcessCommand::new(shell_bin)
                .arg("-n")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
            {
                child.stdin.take().unwrap().write_all(&out.stdout).unwrap();
                let check = child.wait_with_output().unwrap();
                assert!(
                    check.status.success(),
                    "{shell_bin} -n syntax check failed: {}",
                    String::from_utf8_lossy(&check.stderr)
                );
            }
        }
    }
}

// ===========================================================================
// 5. Trilingual Help Completeness for All New Subcommands
// ===========================================================================

#[test]
fn trilingual_help_for_all_new_subcommands_has_zero_cjk_in_en() {
    let paths: &[&[&str]] = &[
        &["diff"],
        &["diff", "schema"],
        &["diff", "data"],
        &["snapshot"],
        &["snapshot", "capture"],
        &["snapshot", "ls"],
        &["snapshot", "drift"],
        &["sql", "fmt"],
        &["completions"],
    ];

    for &loc in Locale::ALL {
        for path in paths {
            let mut root = localized_command(loc);
            let mut target = &mut root;
            for seg in *path {
                target = target
                    .find_subcommand_mut(seg)
                    .unwrap_or_else(|| panic!("subcommand {path:?} not found"));
            }
            let help = target.render_help().to_string();
            assert!(!help.trim().is_empty());
            match loc {
                Locale::En => {
                    assert!(
                        !contains_cjk(&help),
                        "English help for {path:?} leaked CJK:\n{help}"
                    );
                }
                Locale::ZhCn | Locale::ZhTw => {
                    assert!(
                        contains_cjk(&help),
                        "{loc} help for {path:?} should be localized:\n{help}"
                    );
                }
            }
        }
    }
}
