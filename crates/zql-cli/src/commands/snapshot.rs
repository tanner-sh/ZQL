use serde_json::{Map, Value, json};
use zql_core::i18n::Locale;

use crate::cli::{SnapshotCaptureArgs, SnapshotCommand, SnapshotDriftArgs, SnapshotLsArgs};
use crate::client::{RequestOptions, encode_query_component};
use crate::commands::diff::table_diff_rows;
use crate::commands::{CommandContext, resolve_conn_arg, resolve_connection};
use crate::errors::{CliError, CliResult};
use crate::format::{format_key_value, format_tabular};
use crate::i18n::{self, CliMsg};
use crate::types::{
    OutputFormat, SchemaSnapshotCaptureResponseDto, SchemaSnapshotDriftResponseDto,
    SchemaSnapshotSummaryDto, TableDiffItemDto,
};

pub async fn handle_snapshot_command(
    ctx: &CommandContext,
    action: &SnapshotCommand,
) -> CliResult<()> {
    match action {
        SnapshotCommand::Capture(args) => handle_snapshot_capture(ctx, args).await,
        SnapshotCommand::Ls(args) => handle_snapshot_ls(ctx, args).await,
        SnapshotCommand::Drift(args) => handle_snapshot_drift(ctx, args).await,
    }
}

pub async fn handle_snapshot_capture(
    ctx: &CommandContext,
    args: &SnapshotCaptureArgs,
) -> CliResult<()> {
    let locale = ctx.locale();
    let conn_ref = resolve_conn_arg(args.conn.as_deref(), args.connection.as_deref())?;
    let connection = resolve_connection(&ctx.client, &conn_ref).await?;

    let mut body = Map::new();
    body.insert("connectionId".into(), json!(connection.id));
    body.insert(
        "schemaName".into(),
        json!(args.schema.as_deref().unwrap_or("")),
    );
    if let Some(label) = args
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        body.insert("label".into(), json!(label));
    }

    let mut opts = RequestOptions::post();
    opts.json_body = Some(Value::Object(body));

    let resp: SchemaSnapshotCaptureResponseDto = ctx
        .client
        .request_json("/api/schema-snapshots", &opts)
        .await?;

    let output = render_snapshot_capture_output(ctx.format, locale, &resp);
    println!("{output}");

    if !ctx.quiet
        && !resp.warnings.is_empty()
        && !matches!(ctx.format, OutputFormat::Json | OutputFormat::Markdown)
    {
        for w in &resp.warnings {
            eprintln!("[WARN] {w}");
        }
    }

    Ok(())
}

pub async fn handle_snapshot_ls(ctx: &CommandContext, args: &SnapshotLsArgs) -> CliResult<()> {
    let locale = ctx.locale();
    if args.limit == Some(0) {
        return Err(CliError::usage(
            "INVALID_LIMIT",
            CliMsg::InvalidLimit.get(locale),
        ));
    }

    let conn_ref = resolve_conn_arg(args.conn.as_deref(), args.connection.as_deref())?;
    let connection = resolve_connection(&ctx.client, &conn_ref).await?;

    let mut qs = vec![format!("connectionId={}", connection.id)];
    if let Some(s) = args.schema.as_deref() {
        qs.push(format!("schemaName={}", encode_query_component(s)));
    }
    if let Some(limit) = args.limit {
        qs.push(format!("limit={}", limit.min(200)));
    }

    let snapshots: Vec<SchemaSnapshotSummaryDto> = ctx
        .client
        .request_json(
            &format!("/api/schema-snapshots?{}", qs.join("&")),
            &RequestOptions::get(),
        )
        .await?;

    let output = render_snapshot_list_output(ctx.format, locale, &snapshots);
    println!("{output}");
    Ok(())
}

pub async fn handle_snapshot_drift(
    ctx: &CommandContext,
    args: &SnapshotDriftArgs,
) -> CliResult<()> {
    let locale = ctx.locale();
    let baseline_id = match (args.id.as_deref(), args.connection.as_deref()) {
        (Some(_), Some(_)) => {
            return Err(CliError::usage(
                "CONFLICTING_SNAPSHOT_TARGET",
                CliMsg::ConflictingSnapshotTarget.get(locale),
            ));
        }
        (None, None) => {
            return Err(CliError::usage(
                "MISSING_SNAPSHOT_TARGET",
                CliMsg::MissingSnapshotTarget.get(locale),
            ));
        }
        (Some(raw_id), None) => validate_snapshot_id(raw_id, locale)?,
        (None, Some(conn_ref)) => {
            let connection = resolve_connection(&ctx.client, conn_ref).await?;
            let mut qs = vec![format!("connectionId={}", connection.id), "limit=1".into()];
            if let Some(s) = args.schema.as_deref() {
                qs.push(format!("schemaName={}", encode_query_component(s)));
            }
            let snapshots: Vec<SchemaSnapshotSummaryDto> = ctx
                .client
                .request_json(
                    &format!("/api/schema-snapshots?{}", qs.join("&")),
                    &RequestOptions::get(),
                )
                .await?;
            let latest = snapshots.first().ok_or_else(|| {
                CliError::execution(
                    "SNAPSHOT_NOT_FOUND",
                    i18n::format_snapshot_not_found_for_conn(
                        &connection.name,
                        args.schema.as_deref(),
                        locale,
                    ),
                )
            })?;
            latest.id
        }
    };

    let target_id = match args.target_snapshot.as_deref() {
        Some(raw) => Some(validate_snapshot_id(raw, locale)?),
        None => None,
    };

    let path = match target_id {
        Some(tid) => format!("/api/schema-snapshots/{baseline_id}/drift?targetSnapshotId={tid}"),
        None => format!("/api/schema-snapshots/{baseline_id}/drift"),
    };

    let resp: SchemaSnapshotDriftResponseDto =
        ctx.client.request_json(&path, &RequestOptions::get()).await?;

    let output = render_snapshot_drift_output(ctx.format, locale, &resp, args.show_identical);
    if !output.is_empty() {
        println!("{output}");
    }

    if !ctx.quiet
        && !resp.warnings.is_empty()
        && !matches!(ctx.format, OutputFormat::Json | OutputFormat::Markdown)
    {
        for w in &resp.warnings {
            eprintln!("[WARN] {w}");
        }
    }

    if args.fail_on_drift && resp.has_drift() {
        return Err(CliError::diff_detected(
            "SCHEMA_DRIFT_DETECTED",
            i18n::format_snapshot_drift_error(resp.baseline.id, resp.total_changes(), locale),
        ));
    }

    Ok(())
}

/// Validate a positive numeric snapshot ID before placing it into a REST path or query string.
pub fn validate_snapshot_id(raw: &str, locale: Locale) -> CliResult<i64> {
    let trimmed = raw.trim();
    if trimmed.chars().all(|c| c.is_ascii_digit())
        && let Ok(id) = trimmed.parse::<i64>()
        && id > 0
    {
        return Ok(id);
    }
    Err(CliError::usage(
        "INVALID_SNAPSHOT_ID",
        i18n::format_invalid_snapshot_id(raw, locale),
    ))
}

/// Pure renderer for `zql snapshot capture` across all 5 formats.
pub fn render_snapshot_capture_output(
    format: OutputFormat,
    locale: Locale,
    resp: &SchemaSnapshotCaptureResponseDto,
) -> String {
    let s = &resp.snapshot;
    let is_human = format.is_human();
    let key = |msg: CliMsg, machine: &str| -> String {
        if is_human {
            msg.get(locale).to_string()
        } else {
            machine.to_string()
        }
    };
    let changed_val: Value = if is_human {
        Value::String(
            if resp.changed {
                CliMsg::LabelNewSnapshot.get(locale)
            } else {
                CliMsg::LabelUnchanged.get(locale)
            }
            .to_string(),
        )
    } else {
        Value::Bool(resp.changed)
    };
    let checksum_val = if is_human {
        short_checksum(&s.checksum)
    } else {
        s.checksum.clone()
    };

    let entries = vec![
        (key(CliMsg::ColId, "id"), json!(s.id)),
        (
            key(CliMsg::ColConnectionId, "connectionId"),
            json!(s.connection_id),
        ),
        (key(CliMsg::ColSchema, "schemaName"), json!(s.schema_name)),
        (key(CliMsg::ColLabel, "label"), json!(s.label)),
        (key(CliMsg::ColTables, "tableCount"), json!(s.table_count)),
        (key(CliMsg::ColChecksum, "checksum"), json!(checksum_val)),
        (key(CliMsg::ColChanged, "changed"), changed_val),
        (
            key(CliMsg::ColCapturedAt, "capturedAt"),
            json!(s.captured_at),
        ),
        (
            key(CliMsg::ColCapturedBy, "capturedBy"),
            json!(s.captured_by),
        ),
    ];

    let raw = serde_json::to_value(resp).ok();
    let mut rendered = format_key_value(format, &entries, raw.as_ref());
    if format == OutputFormat::Markdown && !resp.warnings.is_empty() {
        let list = resp
            .warnings
            .iter()
            .map(|w| format!("- {w}"))
            .collect::<Vec<_>>()
            .join("\n");
        rendered.push_str(&format!(
            "\n\n### {}\n\n{list}",
            CliMsg::LabelWarnings.get(locale)
        ));
    }
    rendered
}

/// Pure renderer for `zql snapshot ls` across all 5 formats.
pub fn render_snapshot_list_output(
    format: OutputFormat,
    locale: Locale,
    snapshots: &[SchemaSnapshotSummaryDto],
) -> String {
    if snapshots.is_empty() && format == OutputFormat::Table {
        return CliMsg::LabelNoSnapshots.get(locale).to_string();
    }

    let is_human = format.is_human();
    let headers = if is_human {
        vec![
            CliMsg::ColId.get(locale).to_string(),
            CliMsg::ColSchema.get(locale).to_string(),
            CliMsg::ColLabel.get(locale).to_string(),
            CliMsg::ColTables.get(locale).to_string(),
            CliMsg::ColChecksum.get(locale).to_string(),
            CliMsg::ColCapturedAt.get(locale).to_string(),
            CliMsg::ColCapturedBy.get(locale).to_string(),
        ]
    } else {
        vec![
            "ID".to_string(),
            "Schema".to_string(),
            "Label".to_string(),
            "Tables".to_string(),
            "Checksum".to_string(),
            "CapturedAt".to_string(),
            "CapturedBy".to_string(),
        ]
    };

    let rows: Vec<Vec<Value>> = snapshots
        .iter()
        .map(|s| {
            let checksum = if is_human {
                short_checksum(&s.checksum)
            } else {
                s.checksum.clone()
            };
            vec![
                json!(s.id),
                json!(s.schema_name),
                json!(s.label.as_deref().unwrap_or("")),
                json!(s.table_count),
                json!(checksum),
                json!(s.captured_at),
                json!(s.captured_by),
            ]
        })
        .collect();

    let raw = serde_json::to_value(snapshots).ok();
    format_tabular(format, &headers, &rows, raw.as_ref())
}

/// Pure renderer for `zql snapshot drift` across all 5 formats.
pub fn render_snapshot_drift_output(
    format: OutputFormat,
    locale: Locale,
    resp: &SchemaSnapshotDriftResponseDto,
    show_identical: bool,
) -> String {
    match format {
        OutputFormat::Json => {
            serde_json::to_string_pretty(resp).unwrap_or_else(|_| "{}".to_string())
        }
        OutputFormat::Ndjson => resp
            .tables
            .iter()
            .map(|item| serde_json::to_string(item).unwrap_or_else(|_| "{}".to_string()))
            .collect::<Vec<_>>()
            .join("\n"),
        OutputFormat::Csv => {
            let headers = vec![
                "Table".to_string(),
                "Status".to_string(),
                "ColumnChanges".to_string(),
                "IndexChanges".to_string(),
            ];
            let rows = table_diff_rows(&resp.tables, false);
            format_tabular(OutputFormat::Csv, &headers, &rows, None)
        }
        OutputFormat::Table => render_snapshot_drift_table(locale, resp, show_identical),
        OutputFormat::Markdown => render_snapshot_drift_markdown(locale, resp, show_identical),
    }
}

fn target_display_label(resp: &SchemaSnapshotDriftResponseDto, locale: Locale) -> String {
    if let Some(target) = &resp.target {
        format!("#{} ({})", target.id, target.captured_at)
    } else if !resp.target_label.trim().is_empty() {
        resp.target_label.clone()
    } else {
        CliMsg::LabelLiveSchema.get(locale).to_string()
    }
}

fn render_snapshot_drift_table(
    locale: Locale,
    resp: &SchemaSnapshotDriftResponseDto,
    show_identical: bool,
) -> String {
    let mut parts = Vec::new();
    let target_desc = target_display_label(resp, locale);
    parts.push(i18n::format_snapshot_drift_heading(
        resp.baseline.id,
        &resp.baseline.schema_name,
        &target_desc,
        locale,
    ));

    let status_text = if resp.has_drift() {
        format!(
            "{} ({})",
            CliMsg::LabelDriftDetected.get(locale),
            i18n::format_diff_changes_count(resp.total_changes(), locale)
        )
    } else {
        CliMsg::LabelNoDrift.get(locale).to_string()
    };
    parts.push(format!(
        "{}: {} | {}: {} | {}: {} | {}: {} | {}: {}",
        CliMsg::ColStatus.get(locale),
        status_text,
        CliMsg::LabelAdded.get(locale),
        resp.summary.only_in_source,
        CliMsg::LabelRemoved.get(locale),
        resp.summary.only_in_target,
        CliMsg::LabelModified.get(locale),
        resp.summary.different,
        CliMsg::LabelIdentical.get(locale),
        resp.summary.identical,
    ));

    let visible: Vec<TableDiffItemDto> = resp
        .tables
        .iter()
        .filter(|item| show_identical || !item.is_identical())
        .cloned()
        .collect();

    if visible.is_empty() {
        parts.push(CliMsg::LabelNoSchemaDiff.get(locale).to_string());
    } else {
        let headers = vec![
            CliMsg::ColTable.get(locale).to_string(),
            CliMsg::ColStatus.get(locale).to_string(),
            CliMsg::ColColumnChanges.get(locale).to_string(),
            CliMsg::ColIndexChanges.get(locale).to_string(),
        ];
        let rows = table_diff_rows(&visible, false);
        parts.push(format_tabular(OutputFormat::Table, &headers, &rows, None));
    }

    if !resp.audit_events.is_empty() {
        parts.push(i18n::format_audit_events_count(
            resp.audit_events.len(),
            locale,
        ));
    }

    parts.join("\n")
}

fn render_snapshot_drift_markdown(
    locale: Locale,
    resp: &SchemaSnapshotDriftResponseDto,
    show_identical: bool,
) -> String {
    let mut sections = Vec::new();
    let target_desc = target_display_label(resp, locale);
    sections.push(format!(
        "## {}",
        i18n::format_snapshot_drift_heading(
            resp.baseline.id,
            &resp.baseline.schema_name,
            &target_desc,
            locale
        )
    ));

    let status_text = if resp.has_drift() {
        format!(
            "{} ({})",
            CliMsg::LabelDriftDetected.get(locale),
            i18n::format_diff_changes_count(resp.total_changes(), locale)
        )
    } else {
        CliMsg::LabelNoDrift.get(locale).to_string()
    };
    sections.push(format!(
        "**{}**: {} | **{}**: {} | **{}**: {} | **{}**: {} | **{}**: {}",
        CliMsg::ColStatus.get(locale),
        status_text,
        CliMsg::LabelAdded.get(locale),
        resp.summary.only_in_source,
        CliMsg::LabelRemoved.get(locale),
        resp.summary.only_in_target,
        CliMsg::LabelModified.get(locale),
        resp.summary.different,
        CliMsg::LabelIdentical.get(locale),
        resp.summary.identical,
    ));

    let visible: Vec<TableDiffItemDto> = resp
        .tables
        .iter()
        .filter(|item| show_identical || !item.is_identical())
        .cloned()
        .collect();

    if visible.is_empty() {
        sections.push(CliMsg::LabelNoSchemaDiff.get(locale).to_string());
    } else {
        let headers = vec![
            CliMsg::ColTable.get(locale).to_string(),
            CliMsg::ColStatus.get(locale).to_string(),
            CliMsg::ColColumnChanges.get(locale).to_string(),
            CliMsg::ColIndexChanges.get(locale).to_string(),
        ];
        let rows = table_diff_rows(&visible, true);
        sections.push(format_tabular(
            OutputFormat::Markdown,
            &headers,
            &rows,
            None,
        ));
    }

    if !resp.audit_events.is_empty() {
        sections.push(format!(
            "### {}\n\n{}",
            CliMsg::LabelAuditEvents.get(locale),
            i18n::format_audit_events_count(resp.audit_events.len(), locale)
        ));
    }

    if !resp.warnings.is_empty() {
        let list = resp
            .warnings
            .iter()
            .map(|w| format!("- {w}"))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!(
            "### {}\n\n{list}",
            CliMsg::LabelWarnings.get(locale)
        ));
    }

    sections.join("\n\n")
}

fn short_checksum(full: &str) -> String {
    if full.len() > 12 {
        full[..12].to_string()
    } else {
        full.to_string()
    }
}
