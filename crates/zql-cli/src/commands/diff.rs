use serde_json::{Map, Value, json};
use zql_core::i18n::Locale;

use crate::cli::{DiffCommand, DiffDataArgs, DiffSchemaArgs};
use crate::client::RequestOptions;
use crate::commands::meta::split_object_name;
use crate::commands::{CommandContext, resolve_connection};
use crate::errors::{CliError, CliResult};
use crate::format::{format_cell_value, format_tabular};
use crate::i18n::{self, CliMsg};
use crate::types::{
    DataDiffResponseDto, OutputFormat, SchemaDiffResponseDto, TableDiffItemDto,
};

pub async fn handle_diff_command(ctx: &CommandContext, action: &DiffCommand) -> CliResult<()> {
    match action {
        DiffCommand::Schema(args) => handle_diff_schema(ctx, args).await,
        DiffCommand::Data(args) => handle_diff_data(ctx, args).await,
    }
}

pub async fn handle_diff_schema(ctx: &CommandContext, args: &DiffSchemaArgs) -> CliResult<()> {
    let locale = ctx.locale();
    let source_conn = resolve_connection(&ctx.client, &args.source).await?;
    let target_conn = resolve_connection(&ctx.client, &args.target).await?;

    let tables = split_comma_list(&args.tables);
    let mut body = Map::new();
    body.insert("sourceConnectionId".into(), json!(source_conn.id));
    if let Some(s) = &args.source_schema {
        body.insert("sourceSchema".into(), json!(s));
    }
    body.insert("targetConnectionId".into(), json!(target_conn.id));
    if let Some(s) = &args.target_schema {
        body.insert("targetSchema".into(), json!(s));
    }
    body.insert("includeDrops".into(), json!(args.include_drops));
    if !tables.is_empty() {
        body.insert("tables".into(), json!(tables));
    }

    let mut opts = RequestOptions::post();
    opts.json_body = Some(Value::Object(body));

    let resp: SchemaDiffResponseDto = ctx
        .client
        .request_json("/api/schema-diff", &opts)
        .await?;

    let src_label = format_endpoint_label(&source_conn.name, args.source_schema.as_deref());
    let dst_label = format_endpoint_label(&target_conn.name, args.target_schema.as_deref());

    let output = render_schema_diff_output(
        ctx.format,
        locale,
        &src_label,
        &dst_label,
        &resp,
        args.ddl,
        args.show_identical,
    );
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
            i18n::format_schema_diff_drift_error(resp.total_changes(), locale),
        ));
    }

    Ok(())
}

pub async fn handle_diff_data(ctx: &CommandContext, args: &DiffDataArgs) -> CliResult<()> {
    let locale = ctx.locale();
    if args.max_rows == Some(0) {
        return Err(CliError::usage(
            "INVALID_MAX_ROWS",
            CliMsg::InvalidMaxRows.get(locale),
        ));
    }

    let source_conn = resolve_connection(&ctx.client, &args.source).await?;
    let target_conn = resolve_connection(&ctx.client, &args.target).await?;

    let (source_schema, source_table) =
        split_object_name(&args.table, args.source_schema.as_deref());
    let (target_schema, target_table) = match args.target_table.as_deref() {
        Some(raw) => split_object_name(raw, args.target_schema.as_deref()),
        None => (args.target_schema.clone(), source_table.clone()),
    };

    let key_columns = split_comma_list(&args.key_columns);

    let mut body = Map::new();
    body.insert("sourceConnectionId".into(), json!(source_conn.id));
    body.insert("sourceTable".into(), json!(source_table));
    if let Some(s) = &source_schema {
        body.insert("sourceSchema".into(), json!(s));
    }
    body.insert("targetConnectionId".into(), json!(target_conn.id));
    body.insert("targetTable".into(), json!(target_table));
    if let Some(s) = &target_schema {
        body.insert("targetSchema".into(), json!(s));
    }
    if !key_columns.is_empty() {
        body.insert("keyColumns".into(), json!(key_columns));
    }
    body.insert("includeDeletes".into(), json!(args.include_deletes));
    if let Some(mr) = args.max_rows {
        body.insert("maxRows".into(), json!(mr));
    }

    let mut opts = RequestOptions::post();
    opts.json_body = Some(Value::Object(body));

    let resp: DataDiffResponseDto = ctx
        .client
        .request_json("/api/schema-diff/data", &opts)
        .await?;

    let src_label = format_table_endpoint_label(
        &source_conn.name,
        source_schema.as_deref(),
        if resp.source_table.is_empty() {
            &source_table
        } else {
            &resp.source_table
        },
    );
    let dst_label = format_table_endpoint_label(
        &target_conn.name,
        target_schema.as_deref(),
        if resp.target_table.is_empty() {
            &target_table
        } else {
            &resp.target_table
        },
    );

    let output = render_data_diff_output(
        ctx.format,
        locale,
        &src_label,
        &dst_label,
        &resp,
        args.script,
    );
    if !output.is_empty() {
        println!("{output}");
    }

    // Never swallow truncation warnings even in `--quiet` mode.
    if resp.truncated {
        eprintln!("{}", CliMsg::WarnDataDiffTruncated.get(locale));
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
            "DATA_DRIFT_DETECTED",
            i18n::format_data_diff_drift_error(resp.total_changes(), locale),
        ));
    }

    Ok(())
}

/// Pure renderer for `zql diff schema` across all 5 output formats (`table`, `json`, `ndjson`, `csv`, `markdown`).
pub fn render_schema_diff_output(
    format: OutputFormat,
    locale: Locale,
    src_label: &str,
    dst_label: &str,
    resp: &SchemaDiffResponseDto,
    include_ddl: bool,
    show_identical: bool,
) -> String {
    match format {
        OutputFormat::Json => {
            serde_json::to_string_pretty(resp).unwrap_or_else(|_| "{}".to_string())
        }
        OutputFormat::Ndjson => resp
            .items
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
            let rows = table_diff_rows(&resp.items, false);
            format_tabular(OutputFormat::Csv, &headers, &rows, None)
        }
        OutputFormat::Table => render_schema_diff_table(
            locale,
            src_label,
            dst_label,
            resp,
            include_ddl,
            show_identical,
        ),
        OutputFormat::Markdown => render_schema_diff_markdown(
            locale,
            src_label,
            dst_label,
            resp,
            include_ddl,
            show_identical,
        ),
    }
}

fn render_schema_diff_table(
    locale: Locale,
    src_label: &str,
    dst_label: &str,
    resp: &SchemaDiffResponseDto,
    include_ddl: bool,
    show_identical: bool,
) -> String {
    let mut parts = Vec::new();
    parts.push(i18n::format_schema_diff_heading(src_label, dst_label, locale));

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
        resp.added_tables,
        CliMsg::LabelRemoved.get(locale),
        resp.removed_tables,
        CliMsg::LabelModified.get(locale),
        resp.modified_tables,
        CliMsg::LabelIdentical.get(locale),
        resp.identical_tables,
    ));

    let visible: Vec<&TableDiffItemDto> = resp
        .items
        .iter()
        .filter(|item| show_identical || !item.is_identical())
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
        let owned: Vec<TableDiffItemDto> = visible.into_iter().cloned().collect();
        let rows = table_diff_rows(&owned, false);
        parts.push(format_tabular(OutputFormat::Table, &headers, &rows, None));
    }

    if include_ddl && !resp.migration_script.trim().is_empty() {
        parts.push(String::new());
        parts.push(format!("{}:", CliMsg::LabelMigrationDdl.get(locale)));
        parts.push(resp.migration_script.trim_end().to_string());
    }

    parts.join("\n")
}

fn render_schema_diff_markdown(
    locale: Locale,
    src_label: &str,
    dst_label: &str,
    resp: &SchemaDiffResponseDto,
    include_ddl: bool,
    show_identical: bool,
) -> String {
    let mut sections = Vec::new();
    sections.push(format!(
        "## {}",
        i18n::format_schema_diff_heading(
            &format!("`{src_label}`"),
            &format!("`{dst_label}`"),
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
        resp.added_tables,
        CliMsg::LabelRemoved.get(locale),
        resp.removed_tables,
        CliMsg::LabelModified.get(locale),
        resp.modified_tables,
        CliMsg::LabelIdentical.get(locale),
        resp.identical_tables,
    ));

    let visible: Vec<TableDiffItemDto> = resp
        .items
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

    if include_ddl && !resp.migration_script.trim().is_empty() {
        sections.push(format!(
            "### {}\n\n```sql\n{}\n```",
            CliMsg::LabelMigrationDdl.get(locale),
            resp.migration_script.trim_end()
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

/// Pure renderer for `zql diff data` across all 5 output formats.
pub fn render_data_diff_output(
    format: OutputFormat,
    locale: Locale,
    src_label: &str,
    dst_label: &str,
    resp: &DataDiffResponseDto,
    include_script: bool,
) -> String {
    match format {
        OutputFormat::Json => {
            serde_json::to_string_pretty(resp).unwrap_or_else(|_| "{}".to_string())
        }
        OutputFormat::Ndjson => resp
            .rows
            .iter()
            .map(|row| serde_json::to_string(row).unwrap_or_else(|_| "{}".to_string()))
            .collect::<Vec<_>>()
            .join("\n"),
        OutputFormat::Csv => {
            let headers = vec![
                "Key".to_string(),
                "Change".to_string(),
                "Columns".to_string(),
                "SourceValues".to_string(),
                "TargetValues".to_string(),
            ];
            let rows = data_diff_rows(resp, false);
            format_tabular(OutputFormat::Csv, &headers, &rows, None)
        }
        OutputFormat::Table => {
            render_data_diff_table(locale, src_label, dst_label, resp, include_script)
        }
        OutputFormat::Markdown => {
            render_data_diff_markdown(locale, src_label, dst_label, resp, include_script)
        }
    }
}

fn render_data_diff_table(
    locale: Locale,
    src_label: &str,
    dst_label: &str,
    resp: &DataDiffResponseDto,
    include_script: bool,
) -> String {
    let mut parts = Vec::new();
    parts.push(i18n::format_data_diff_heading(src_label, dst_label, locale));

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
        CliMsg::LabelOnlyInSource.get(locale),
        resp.summary.only_in_source,
        CliMsg::LabelOnlyInTarget.get(locale),
        resp.summary.only_in_target,
        CliMsg::LabelDifferent.get(locale),
        resp.summary.different,
        CliMsg::LabelIdentical.get(locale),
        resp.summary.identical,
    ));

    if resp.rows.is_empty() {
        parts.push(CliMsg::LabelNoDataDiff.get(locale).to_string());
    } else {
        let headers = vec![
            CliMsg::ColKeyValues.get(locale).to_string(),
            CliMsg::ColChange.get(locale).to_string(),
            CliMsg::ColColumns.get(locale).to_string(),
            CliMsg::ColSourceValues.get(locale).to_string(),
            CliMsg::ColTargetValues.get(locale).to_string(),
        ];
        let rows = data_diff_rows(resp, false);
        parts.push(format_tabular(OutputFormat::Table, &headers, &rows, None));
    }

    if include_script && !resp.script.is_empty() {
        parts.push(String::new());
        parts.push(format!("{}:", CliMsg::LabelSyncScript.get(locale)));
        parts.push(resp.script.join("\n"));
    }

    parts.join("\n")
}

fn render_data_diff_markdown(
    locale: Locale,
    src_label: &str,
    dst_label: &str,
    resp: &DataDiffResponseDto,
    include_script: bool,
) -> String {
    let mut sections = Vec::new();
    sections.push(format!(
        "## {}",
        i18n::format_data_diff_heading(
            &format!("`{src_label}`"),
            &format!("`{dst_label}`"),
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
        CliMsg::LabelOnlyInSource.get(locale),
        resp.summary.only_in_source,
        CliMsg::LabelOnlyInTarget.get(locale),
        resp.summary.only_in_target,
        CliMsg::LabelDifferent.get(locale),
        resp.summary.different,
        CliMsg::LabelIdentical.get(locale),
        resp.summary.identical,
    ));

    if resp.rows.is_empty() {
        sections.push(CliMsg::LabelNoDataDiff.get(locale).to_string());
    } else {
        let headers = vec![
            CliMsg::ColKeyValues.get(locale).to_string(),
            CliMsg::ColChange.get(locale).to_string(),
            CliMsg::ColColumns.get(locale).to_string(),
            CliMsg::ColSourceValues.get(locale).to_string(),
            CliMsg::ColTargetValues.get(locale).to_string(),
        ];
        let rows = data_diff_rows(resp, true);
        sections.push(format_tabular(
            OutputFormat::Markdown,
            &headers,
            &rows,
            None,
        ));
    }

    if include_script && !resp.script.is_empty() {
        sections.push(format!(
            "### {}\n\n```sql\n{}\n```",
            CliMsg::LabelSyncScript.get(locale),
            resp.script.join("\n")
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

pub(crate) fn table_diff_rows(items: &[TableDiffItemDto], markdown_code: bool) -> Vec<Vec<Value>> {
    items
        .iter()
        .map(|item| {
            let name = if markdown_code {
                format!("`{}`", item.table_name)
            } else {
                item.table_name.clone()
            };
            let status = if markdown_code {
                format!("`{}`", item.status)
            } else {
                item.status.clone()
            };
            let col_summary = if item.column_diffs.is_empty() {
                "-".to_string()
            } else {
                item.column_diffs.join("; ")
            };
            let idx_summary = if item.index_diffs.is_empty() {
                "-".to_string()
            } else {
                item.index_diffs.join("; ")
            };
            vec![
                Value::String(name),
                Value::String(status),
                Value::String(col_summary),
                Value::String(idx_summary),
            ]
        })
        .collect()
}

fn data_diff_rows(resp: &DataDiffResponseDto, markdown_code: bool) -> Vec<Vec<Value>> {
    resp.rows
        .iter()
        .map(|row| {
            let key_str = row
                .key
                .iter()
                .map(|v| format_cell_value(v, "NULL"))
                .collect::<Vec<_>>()
                .join(", ");
            let key_cell = if markdown_code {
                format!("`{key_str}`")
            } else {
                key_str
            };
            let change_cell = if markdown_code {
                format!("`{}`", row.change)
            } else {
                row.change.clone()
            };
            let cols = row.columns.join(", ");
            let src_vals = row
                .source_values
                .iter()
                .map(|v| format_cell_value(v, "NULL"))
                .collect::<Vec<_>>()
                .join(", ");
            let dst_vals = row
                .target_values
                .iter()
                .map(|v| format_cell_value(v, "NULL"))
                .collect::<Vec<_>>()
                .join(", ");
            vec![
                Value::String(key_cell),
                Value::String(change_cell),
                Value::String(cols),
                Value::String(src_vals),
                Value::String(dst_vals),
            ]
        })
        .collect()
}

fn split_comma_list(raw: &[String]) -> Vec<String> {
    raw.iter()
        .flat_map(|item| item.split(','))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn format_endpoint_label(conn: &str, schema: Option<&str>) -> String {
    match schema.filter(|s| !s.trim().is_empty()) {
        Some(s) => format!("{conn}/{s}"),
        None => conn.to_string(),
    }
}

fn format_table_endpoint_label(conn: &str, schema: Option<&str>, table: &str) -> String {
    match schema.filter(|s| !s.trim().is_empty()) {
        Some(s) => format!("{conn}:{s}.{table}"),
        None => format!("{conn}:{table}"),
    }
}
