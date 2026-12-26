use crate::i18n::diff_transfer as i18n;
use crate::i18n::diff_transfer::{DiffSide, DiffTransferMsg};
use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use zql_core::{
    CellValue, ColumnDesign, ErrorCode, IndexDesign, ObjectDetail, TableDesignRequest, ZqlError,
    ZqlResult,
};
use zql_dialects::DialectRegistry;
use zql_engine::EngineHub;
use zql_store::{NewAuditEvent, Store};

pub const DATA_DIFF_MAX_BYTES: usize = 64 * 1024 * 1024; // 64 MiB
pub const DATA_DIFF_MAX_CELL_CHARS: usize = 262_144;
pub const DATA_DIFF_MAX_CONCURRENT: usize = 2;
pub const DATA_DIFF_MAX_DIFFERENCES: usize = 2_000;

// ── Schema Diff ──────────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiffRequest {
    pub source_connection_id: i64,
    pub source_schema: Option<String>,
    pub target_connection_id: i64,
    pub target_schema: Option<String>,
    pub actor: Option<String>,
}

/// Optional extensions for schema diff without breaking existing `SchemaDiffRequest` struct literals.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiffOptions {
    /// Emit `DROP TABLE` statements for tables only present in target (defaults to `false` for safety).
    #[serde(default)]
    pub include_drops: bool,
    /// Optional case-insensitive subset of table names to compare.
    #[serde(default)]
    pub tables: Option<Vec<String>>,
}

/// Combined JSON-friendly request carrying both `SchemaDiffRequest` and `SchemaDiffOptions`.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiffCompareRequest {
    #[serde(flatten)]
    pub base: SchemaDiffRequest,
    #[serde(flatten)]
    pub options: SchemaDiffOptions,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TableDiffItem {
    pub table_name: String,
    /// `ADDED` (only in source), `REMOVED` (only in target), `MODIFIED`, `IDENTICAL`
    pub status: String,
    pub column_diffs: Vec<String>,
    pub index_diffs: Vec<String>,
    pub ddl_statements: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiffResponse {
    pub added_tables: usize,
    pub removed_tables: usize,
    pub modified_tables: usize,
    pub identical_tables: usize,
    pub items: Vec<TableDiffItem>,
    pub migration_script: String,
    #[serde(default)]
    pub warnings: Vec<String>,
}

pub struct SchemaDiffService {
    store: Arc<Store>,
    engine: Arc<EngineHub>,
    dialects: Arc<DialectRegistry>,
}

impl SchemaDiffService {
    pub fn new(store: Arc<Store>, engine: Arc<EngineHub>, dialects: Arc<DialectRegistry>) -> Self {
        Self {
            store,
            engine,
            dialects,
        }
    }

    pub async fn compare(&self, req: &SchemaDiffRequest) -> ZqlResult<SchemaDiffResponse> {
        self.compare_with_options(req, &SchemaDiffOptions::default())
            .await
    }

    pub async fn compare_with_options(
        &self,
        req: &SchemaDiffRequest,
        options: &SchemaDiffOptions,
    ) -> ZqlResult<SchemaDiffResponse> {
        let table_filter: Option<HashSet<String>> = options
            .tables
            .as_ref()
            .filter(|list| !list.is_empty())
            .map(|list| {
                list.iter()
                    .map(|t| t.trim().to_lowercase())
                    .filter(|t| !t.is_empty())
                    .collect()
            })
            .filter(|set: &HashSet<String>| !set.is_empty());

        let ((src_tables, mut warnings), (dst_tables, dst_warnings)) = tokio::try_join!(
            self.load_schema_tables(
                req.source_connection_id,
                req.source_schema.as_deref(),
                table_filter.as_ref(),
                DiffSide::Source,
            ),
            self.load_schema_tables(
                req.target_connection_id,
                req.target_schema.as_deref(),
                table_filter.as_ref(),
                DiffSide::Target,
            ),
        )?;
        warnings.extend(dst_warnings);

        let dst_profile = self.store.get_connection(req.target_connection_id)?;
        let target_dialect = self
            .dialects
            .dialect_for(dst_profile.db_type, &dst_profile.jdbc_url);

        let mut result = compare_object_details_with_options(
            &src_tables,
            &dst_tables,
            req.target_schema.as_deref(),
            Some(target_dialect.as_ref()),
            options.include_drops,
        )?;
        warnings.extend(result.warnings);
        result.warnings = warnings;

        let actor = req.actor.as_deref().unwrap_or("desktop");
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SCHEMA_DIFF".into(),
            connection_id: Some(req.target_connection_id),
            target: Some(format!(
                "connection:{} vs connection:{}",
                req.source_connection_id, req.target_connection_id
            )),
            detail: Some(format!(
                "added={}, modified={}, removed={}, includeDrops={}",
                result.added_tables,
                result.modified_tables,
                result.removed_tables,
                options.include_drops
            )),
            ..Default::default()
        });

        Ok(result)
    }

    async fn load_schema_tables(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        table_filter: Option<&HashSet<String>>,
        side: DiffSide,
    ) -> ZqlResult<(Vec<ObjectDetail>, Vec<String>)> {
        let objs = self
            .engine
            .metadata
            .list_all_objects(connection_id, schema)
            .await?;
        let base: Vec<_> = objs
            .into_iter()
            .filter(|o| o.object_type.eq_ignore_ascii_case("TABLE"))
            .filter(|o| table_filter.is_none_or(|filter| filter.contains(&o.name.to_lowercase())))
            .collect();
        if base.len() > 500 {
            return Err(
                ZqlError::bad_request(DiffTransferMsg::SchemaDiffTooManyTables.text())
                    .with_details(
                        serde_json::json!({ "code": ErrorCode::SchemaDiffTooManyTables }),
                    ),
            );
        }
        let concurrency = self.engine.pools.max_pool_size().clamp(1, 4);
        let mut details = Vec::with_capacity(base.len());
        let mut warnings = Vec::new();
        let mut fetch_stream = stream::iter(base.into_iter().map(|o| {
            let metadata = self.engine.metadata.clone();
            let schema_owned = o.schema_name.clone().or_else(|| schema.map(str::to_string));
            let table_name = o.name;
            async move {
                let res = metadata
                    .object_detail_shared(connection_id, schema_owned.as_deref(), &table_name)
                    .await;
                (table_name, res)
            }
        }))
        .buffer_unordered(concurrency);

        while let Some((table_name, res)) = fetch_stream.next().await {
            match res {
                Ok(d) => details.push((*d).clone()),
                Err(err) => {
                    warnings.push(i18n::format_schema_diff_read_table_failed(
                        side,
                        &table_name,
                        &err.message,
                    ));
                }
            }
        }
        details.sort_by_key(|a| a.name.to_lowercase());
        Ok((details, warnings))
    }
}

/// Pure deterministic schema comparison shared by `SchemaDiffService` AND `SchemaSnapshotService`.
/// Defaults to `include_drops = false` so `DROP TABLE` statements are never emitted unconditionally.
pub fn compare_object_details(
    source: &[ObjectDetail],
    target: &[ObjectDetail],
    target_schema: Option<&str>,
    target_dialect: Option<&dyn zql_dialects::DatabaseDialect>,
) -> ZqlResult<SchemaDiffResponse> {
    compare_object_details_with_options(source, target, target_schema, target_dialect, false)
}

/// Pure deterministic schema comparison with explicit control over destructive `DROP TABLE` DDL emission.
pub fn compare_object_details_with_options(
    source: &[ObjectDetail],
    target: &[ObjectDetail],
    target_schema: Option<&str>,
    target_dialect: Option<&dyn zql_dialects::DatabaseDialect>,
    include_drops: bool,
) -> ZqlResult<SchemaDiffResponse> {
    let src_map: BTreeMap<String, &ObjectDetail> =
        source.iter().map(|t| (t.name.to_lowercase(), t)).collect();
    let dst_map: BTreeMap<String, &ObjectDetail> =
        target.iter().map(|t| (t.name.to_lowercase(), t)).collect();

    let mut all_keys: Vec<String> = src_map.keys().chain(dst_map.keys()).cloned().collect();
    all_keys.sort();
    all_keys.dedup();

    let mut items = Vec::new();
    let mut script_parts = Vec::new();
    let mut warnings = Vec::new();
    let (mut added, mut removed, mut modified, mut identical) = (0, 0, 0, 0);

    for k in all_keys {
        match (src_map.get(&k), dst_map.get(&k)) {
            (Some(s), None) => {
                added += 1;
                let ddl = if let Some(d) = target_dialect {
                    let req = detail_to_design(s, target_schema, d.supports_column_comments());
                    match d.create_table_sql(target_schema, &s.name, &req) {
                        Ok(stmts) => stmts,
                        Err(err) => {
                            warnings.push(i18n::format_schema_diff_create_ddl_failed(
                                &s.name,
                                &err.message,
                            ));
                            vec![]
                        }
                    }
                } else {
                    vec![]
                };
                script_parts.extend(ddl.iter().map(|q| format!("{q};")));
                items.push(TableDiffItem {
                    table_name: s.name.clone(),
                    status: "ADDED".into(),
                    column_diffs: vec![i18n::format_schema_diff_added_table(s.columns.len())],
                    index_diffs: vec![],
                    ddl_statements: ddl,
                });
            }
            (None, Some(t)) => {
                removed += 1;
                let ddl = if include_drops && let Some(d) = target_dialect {
                    vec![d.drop_table_sql(target_schema, &t.name)]
                } else {
                    vec![]
                };
                script_parts.extend(ddl.iter().map(|q| format!("{q};")));
                items.push(TableDiffItem {
                    table_name: t.name.clone(),
                    status: "REMOVED".into(),
                    column_diffs: vec![DiffTransferMsg::SchemaDiffTargetOnlyTable.text().into()],
                    index_diffs: vec![],
                    ddl_statements: ddl,
                });
            }
            (Some(s), Some(t)) => {
                let (col_diffs, idx_diffs) = diff_single_table(s, t, false);
                if col_diffs.is_empty() && idx_diffs.is_empty() {
                    identical += 1;
                    items.push(TableDiffItem {
                        table_name: s.name.clone(),
                        status: "IDENTICAL".into(),
                        column_diffs: vec![],
                        index_diffs: vec![],
                        ddl_statements: vec![],
                    });
                } else {
                    modified += 1;
                    let ddl = if let Some(d) = target_dialect {
                        let req = detail_to_design(s, target_schema, d.supports_column_comments());
                        match d.alter_table_sql(target_schema, &t.name, t, &req) {
                            Ok(stmts) => stmts,
                            Err(err) => {
                                warnings.push(i18n::format_schema_diff_alter_ddl_failed(
                                    &t.name,
                                    &err.message,
                                ));
                                vec![]
                            }
                        }
                    } else {
                        vec![]
                    };
                    script_parts.extend(ddl.iter().map(|q| format!("{q};")));
                    items.push(TableDiffItem {
                        table_name: s.name.clone(),
                        status: "MODIFIED".into(),
                        column_diffs: col_diffs,
                        index_diffs: idx_diffs,
                        ddl_statements: ddl,
                    });
                }
            }
            (None, None) => {}
        }
    }

    Ok(SchemaDiffResponse {
        added_tables: added,
        removed_tables: removed,
        modified_tables: modified,
        identical_tables: identical,
        items,
        migration_script: script_parts.join("\n"),
        warnings,
    })
}

/// Chronological drift comparison (`baseline -> current`), intentionally emitting NO rollback DDL.
/// Tables created after `baseline` (present in `current`, absent in `baseline`) are reported as `ADDED`
/// (`added_tables`), while tables dropped after `baseline` are reported as `REMOVED` (`removed_tables`).
pub fn compare_snapshot_drift(
    baseline: &[ObjectDetail],
    current: &[ObjectDetail],
) -> SchemaDiffResponse {
    let base_map: BTreeMap<String, &ObjectDetail> = baseline
        .iter()
        .map(|t| (t.name.to_lowercase(), t))
        .collect();
    let cur_map: BTreeMap<String, &ObjectDetail> =
        current.iter().map(|t| (t.name.to_lowercase(), t)).collect();

    let mut all_keys: Vec<String> = base_map.keys().chain(cur_map.keys()).cloned().collect();
    all_keys.sort();
    all_keys.dedup();

    let mut items = Vec::new();
    let (mut added, mut removed, mut modified, mut identical) = (0, 0, 0, 0);

    for k in all_keys {
        match (base_map.get(&k), cur_map.get(&k)) {
            (None, Some(cur)) => {
                added += 1;
                items.push(TableDiffItem {
                    table_name: cur.name.clone(),
                    status: "ADDED".into(),
                    column_diffs: vec![i18n::format_snapshot_drift_added_table(cur.columns.len())],
                    index_diffs: vec![],
                    ddl_statements: vec![],
                });
            }
            (Some(base), None) => {
                removed += 1;
                items.push(TableDiffItem {
                    table_name: base.name.clone(),
                    status: "REMOVED".into(),
                    column_diffs: vec![DiffTransferMsg::SnapshotDriftTableRemoved.text().into()],
                    index_diffs: vec![],
                    ddl_statements: vec![],
                });
            }
            (Some(base), Some(cur)) => {
                let (col_diffs, idx_diffs) = diff_single_table(cur, base, true);
                if col_diffs.is_empty() && idx_diffs.is_empty() {
                    identical += 1;
                    items.push(TableDiffItem {
                        table_name: cur.name.clone(),
                        status: "IDENTICAL".into(),
                        column_diffs: vec![],
                        index_diffs: vec![],
                        ddl_statements: vec![],
                    });
                } else {
                    modified += 1;
                    items.push(TableDiffItem {
                        table_name: cur.name.clone(),
                        status: "MODIFIED".into(),
                        column_diffs: col_diffs,
                        index_diffs: idx_diffs,
                        ddl_statements: vec![],
                    });
                }
            }
            (None, None) => {}
        }
    }

    SchemaDiffResponse {
        added_tables: added,
        removed_tables: removed,
        modified_tables: modified,
        identical_tables: identical,
        items,
        migration_script: String::new(),
        warnings: Vec::new(),
    }
}

fn normalize_default(raw: Option<&str>) -> &str {
    raw.map(str::trim).unwrap_or("")
}

fn extract_primary_keys(detail: &ObjectDetail) -> Vec<String> {
    if !detail.primary_keys.is_empty() {
        return detail.primary_keys.clone();
    }
    detail
        .columns
        .iter()
        .filter(|c| c.primary_key)
        .map(|c| c.name.clone())
        .collect()
}

fn diff_single_table(
    s: &ObjectDetail,
    t: &ObjectDetail,
    is_drift: bool,
) -> (Vec<String>, Vec<String>) {
    let mut col_diffs = Vec::new();
    let s_cols: HashMap<String, &zql_core::ColumnInfo> = s
        .columns
        .iter()
        .map(|c| (c.name.to_lowercase(), c))
        .collect();
    let t_cols: HashMap<String, &zql_core::ColumnInfo> = t
        .columns
        .iter()
        .map(|c| (c.name.to_lowercase(), c))
        .collect();

    for sc in &s.columns {
        match t_cols.get(&sc.name.to_lowercase()) {
            None => col_diffs.push(i18n::format_diff_added_column(&sc.name, &sc.type_name)),
            Some(tc) => {
                if !sc.type_name.eq_ignore_ascii_case(&tc.type_name) {
                    col_diffs.push(i18n::format_diff_column_type_changed(
                        &sc.name,
                        &tc.type_name,
                        &sc.type_name,
                    ));
                }
                if sc.nullable != tc.nullable {
                    col_diffs.push(i18n::format_diff_column_nullable_changed(
                        &sc.name,
                        tc.nullable,
                        sc.nullable,
                    ));
                }
                let s_def = normalize_default(sc.default_value.as_deref());
                let t_def = normalize_default(tc.default_value.as_deref());
                if s_def != t_def {
                    col_diffs.push(i18n::format_diff_column_default_changed(
                        &sc.name, t_def, s_def,
                    ));
                }
                if sc.auto_increment != tc.auto_increment {
                    col_diffs.push(i18n::format_diff_column_auto_inc_changed(
                        &sc.name,
                        tc.auto_increment,
                        sc.auto_increment,
                    ));
                }
                if sc.remarks.as_deref().unwrap_or("") != tc.remarks.as_deref().unwrap_or("") {
                    col_diffs.push(i18n::format_diff_column_comment_changed(&sc.name));
                }
            }
        }
    }
    for tc in &t.columns {
        if !s_cols.contains_key(&tc.name.to_lowercase()) {
            col_diffs.push(i18n::format_diff_extra_column(&tc.name, is_drift));
        }
    }

    let mut idx_diffs = Vec::new();
    let s_pks = extract_primary_keys(s);
    let t_pks = extract_primary_keys(t);
    let s_pks_lower: Vec<String> = s_pks.iter().map(|k| k.to_lowercase()).collect();
    let t_pks_lower: Vec<String> = t_pks.iter().map(|k| k.to_lowercase()).collect();
    if s_pks_lower != t_pks_lower {
        idx_diffs.push(i18n::format_diff_pk_changed(
            &t_pks.join(", "),
            &s_pks.join(", "),
        ));
    }

    let s_idx: HashMap<String, &zql_core::IndexInfo> = s
        .indexes
        .iter()
        .filter(|i| !i.primary_key_backing)
        .map(|i| (i.name.to_lowercase(), i))
        .collect();
    let t_idx: HashMap<String, &zql_core::IndexInfo> = t
        .indexes
        .iter()
        .filter(|i| !i.primary_key_backing)
        .map(|i| (i.name.to_lowercase(), i))
        .collect();
    for (k, si) in &s_idx {
        match t_idx.get(k) {
            None => idx_diffs.push(i18n::format_diff_added_index(&si.name)),
            Some(ti) if ti.unique != si.unique || ti.columns != si.columns => {
                idx_diffs.push(i18n::format_diff_index_changed(&si.name));
            }
            _ => {}
        }
    }
    for (k, ti) in &t_idx {
        if !s_idx.contains_key(k) {
            idx_diffs.push(i18n::format_diff_extra_index(&ti.name, is_drift));
        }
    }
    (col_diffs, idx_diffs)
}

fn detail_to_design(
    src: &ObjectDetail,
    target_schema: Option<&str>,
    include_comments: bool,
) -> TableDesignRequest {
    TableDesignRequest {
        schema_name: target_schema.map(Into::into),
        table_name: src.name.clone(),
        columns: src
            .columns
            .iter()
            .map(|c| ColumnDesign {
                original_name: Some(c.name.clone()),
                name: c.name.clone(),
                type_name: c.type_name.clone(),
                nullable: c.nullable,
                default_value: c.default_value.clone(),
                primary_key: c.primary_key,
                auto_increment: c.auto_increment,
                remarks: if include_comments {
                    c.remarks.clone()
                } else {
                    None
                },
            })
            .collect(),
        indexes: src
            .indexes
            .iter()
            .filter(|i| !i.primary_key_backing)
            .map(|i| IndexDesign {
                original_name: Some(i.name.clone()),
                name: i.name.clone(),
                unique: i.unique,
                columns: i.columns.clone(),
            })
            .collect(),
        expected_structure_version: None,
        production_confirmation: None,
    }
}

// ── Data Diff (PK-Hash Row-by-Row Comparison) ────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataDiffRequest {
    pub source_connection_id: i64,
    pub source_schema: Option<String>,
    pub source_table: String,
    pub target_connection_id: i64,
    pub target_schema: Option<String>,
    pub target_table: String,
    #[serde(default)]
    #[serde(alias = "includeDeletes")]
    pub include_delete: bool, // default false!
    pub max_rows: Option<usize>,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataDiffRowChange {
    pub key: Vec<(String, CellValue)>,
    pub kind: String, // SOURCE_ONLY | TARGET_ONLY | MODIFIED
    pub source_values: Option<HashMap<String, CellValue>>,
    pub target_values: Option<HashMap<String, CellValue>>,
    pub changed_columns: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataDiffResponse {
    pub key_columns: Vec<String>,
    pub compared_columns: Vec<String>,
    pub skipped_columns: Vec<String>,
    pub warnings: Vec<String>,
    pub source_only_count: usize,
    pub target_only_count: usize,
    pub modified_count: usize,
    pub identical_count: usize,
    pub changes: Vec<DataDiffRowChange>,
    pub sync_script: String,
    #[serde(default)]
    pub truncated: bool,
}

pub struct DataDiffService {
    store: Arc<Store>,
    engine: Arc<EngineHub>,
    dialects: Arc<DialectRegistry>,
    concurrency: Arc<Semaphore>,
}

impl DataDiffService {
    pub fn new(store: Arc<Store>, engine: Arc<EngineHub>, dialects: Arc<DialectRegistry>) -> Self {
        Self {
            store,
            engine,
            dialects,
            concurrency: Arc::new(Semaphore::new(DATA_DIFF_MAX_CONCURRENT)),
        }
    }

    /// Compare two tables by primary-key hash (never collation-dependent merge),
    /// skipping binary/LOB columns with warnings, enforcing memory/cell/concurrency budgets,
    /// and emitting target-dialect sync SQL (no `DELETE` unless explicitly requested).
    pub async fn compare_data(&self, req: &DataDiffRequest) -> ZqlResult<DataDiffResponse> {
        self.compare_by_keys(req, &[]).await
    }

    pub async fn compare_by_keys(
        &self,
        req: &DataDiffRequest,
        keys: &[String],
    ) -> ZqlResult<DataDiffResponse> {
        let _permit = self.concurrency.clone().try_acquire_owned().map_err(|_| {
            ZqlError::new(
                429,
                ErrorCode::DataDiffBusy,
                i18n::format_data_diff_busy(DATA_DIFF_MAX_CONCURRENT),
            )
        })?;

        let src_profile = self.store.get_connection(req.source_connection_id)?;
        let dst_profile = self.store.get_connection(req.target_connection_id)?;
        let src_dialect = self
            .dialects
            .dialect_for(src_profile.db_type, &src_profile.jdbc_url);
        let dst_dialect = self
            .dialects
            .dialect_for(dst_profile.db_type, &dst_profile.jdbc_url);

        let src_detail = self
            .engine
            .metadata
            .object_detail(
                src_profile.id,
                req.source_schema.as_deref(),
                &req.source_table,
            )
            .await?;
        let dst_detail = self
            .engine
            .metadata
            .object_detail(
                dst_profile.id,
                req.target_schema.as_deref(),
                &req.target_table,
            )
            .await?;

        if keys.is_empty()
            && (src_detail.primary_keys.is_empty() || dst_detail.primary_keys.is_empty())
        {
            return Err(ZqlError::bad_request(DiffTransferMsg::DataDiffNoKey.text())
                .with_details(serde_json::json!({ "code": ErrorCode::DataDiffNoKey })));
        }

        let src_col_map: HashMap<String, &zql_core::ColumnInfo> = src_detail
            .columns
            .iter()
            .map(|c| (c.name.to_lowercase(), c))
            .collect();
        let dst_col_map: HashMap<String, &zql_core::ColumnInfo> = dst_detail
            .columns
            .iter()
            .map(|c| (c.name.to_lowercase(), c))
            .collect();

        let mut compared_columns = Vec::new();
        let mut skipped_columns = Vec::new();
        let mut warnings = Vec::new();
        for sc in &src_detail.columns {
            let Some(tc) = dst_col_map.get(&sc.name.to_lowercase()) else {
                skipped_columns.push(sc.name.clone());
                warnings.push(i18n::format_data_diff_src_only_col(&sc.name));
                continue;
            };
            if is_binary_or_lob(&sc.type_name) || is_binary_or_lob(&tc.type_name) {
                skipped_columns.push(sc.name.clone());
                warnings.push(i18n::format_data_diff_binary_col_skipped(&sc.name));
                continue;
            }
            compared_columns.push(sc.name.clone());
        }
        for tc in &dst_detail.columns {
            if !src_col_map.contains_key(&tc.name.to_lowercase()) {
                skipped_columns.push(tc.name.clone());
                warnings.push(i18n::format_data_diff_dst_only_col(&tc.name));
            }
        }

        let requested = if keys.is_empty() {
            &src_detail.primary_keys
        } else {
            keys
        };
        let mut key_columns = Vec::new();
        let mut key_indices = Vec::new();
        for name in requested {
            let (col_idx, col) = compared_columns
                .iter()
                .enumerate()
                .find(|(_, c)| c.eq_ignore_ascii_case(name))
                .ok_or_else(|| {
                    ZqlError::bad_request(i18n::format_data_diff_key_not_comparable(name))
                })?;
            if key_indices.contains(&col_idx) {
                return Err(ZqlError::bad_request(
                    DiffTransferMsg::DataDiffDuplicateKeyParam.text(),
                ));
            }
            key_columns.push(col.clone());
            key_indices.push(col_idx);
        }
        let max_rows = req.max_rows.unwrap_or(50_000).clamp(1, 200_000);
        let shared_bytes = AtomicUsize::new(0);

        // Validate schema-level primary key type compatibility before comparing/generating sync SQL.
        let mut suppress_sync_script = false;
        let mut schema_flagged_keys = HashSet::new();
        for (k_pos, col_name) in key_columns.iter().enumerate() {
            let lower = col_name.to_lowercase();
            if let (Some(sc), Some(tc)) = (src_col_map.get(&lower), dst_col_map.get(&lower)) {
                let src_fam = classify_key_type_family(&sc.type_name);
                let dst_fam = classify_key_type_family(&tc.type_name);
                if src_fam != KeyTypeFamily::Unknown
                    && dst_fam != KeyTypeFamily::Unknown
                    && src_fam != dst_fam
                {
                    suppress_sync_script = true;
                    schema_flagged_keys.insert(k_pos);
                    warnings.push(i18n::format_data_diff_key_type_incompatible(
                        col_name,
                        &sc.type_name,
                        &tc.type_name,
                    ));
                }
            }
        }

        // Fetch source & target tables concurrently using compact index-based rows (no per-row
        // HashMap<String, CellValue> column-name duplication).
        let (src_rows, dst_rows) = tokio::try_join!(
            self.load_keyed_rows(
                src_profile.id,
                src_dialect.as_ref(),
                req.source_schema.as_deref(),
                &src_detail.name,
                &compared_columns,
                &key_columns,
                &key_indices,
                max_rows,
                &shared_bytes,
            ),
            self.load_keyed_rows(
                dst_profile.id,
                dst_dialect.as_ref(),
                req.target_schema.as_deref(),
                &dst_detail.name,
                &compared_columns,
                &key_columns,
                &key_indices,
                max_rows,
                &shared_bytes,
            ),
        )?;
        let mut estimated_bytes = shared_bytes.load(Ordering::Relaxed);

        // Runtime value-kind check (catches untyped SQLite keys, dynamic affinity mixing, or
        // cross-driver numeric-as-text vs integer key mismatches without coercing leading zeros).
        for (k_pos, &col_idx) in key_indices.iter().enumerate() {
            if schema_flagged_keys.contains(&k_pos) {
                continue;
            }
            let src_kinds: HashSet<KeyValueKind> = src_rows
                .values()
                .filter_map(|r| r.get(col_idx).and_then(classify_key_value_kind))
                .collect();
            let dst_kinds: HashSet<KeyValueKind> = dst_rows
                .values()
                .filter_map(|r| r.get(col_idx).and_then(classify_key_value_kind))
                .collect();
            let mixed_within_side = src_kinds.len() > 1 || dst_kinds.len() > 1;
            let mismatched_across_sides =
                !src_kinds.is_empty() && !dst_kinds.is_empty() && src_kinds != dst_kinds;
            if mixed_within_side || mismatched_across_sides {
                suppress_sync_script = true;
                warnings.push(i18n::format_data_diff_key_value_mismatch(
                    &key_columns[k_pos],
                ));
            }
        }

        // Guard against target-coerced key collisions between unmatched source & target keys
        // (e.g. Int(1) vs String("1")) while preserving meaningful leading zeros like "001" vs "1".
        if !suppress_sync_script
            && has_unmatched_display_key_collision(&src_rows, &dst_rows, &key_indices)
        {
            suppress_sync_script = true;
            warnings.push(
                DiffTransferMsg::DataDiffKeyCollisionSuppressed
                    .text()
                    .to_string(),
            );
        }

        let mut changes = Vec::new();
        let mut sync_stmts = Vec::new();
        let mut truncated = false;
        let (mut src_only, mut dst_only, mut modified, mut identical) = (0, 0, 0, 0);
        let dst_qualified =
            dst_dialect.qualified_name(req.target_schema.as_deref(), &dst_detail.name);
        let col_list_sql = compared_columns
            .iter()
            .map(|c| dst_dialect.quote_identifier(c))
            .collect::<Vec<_>>()
            .join(", ");

        let key_index_set: HashSet<usize> = key_indices.iter().copied().collect();

        let mut push_sync_stmt = |stmt: String, est: &mut usize| -> ZqlResult<()> {
            *est += stmt.len() + 1;
            if *est > DATA_DIFF_MAX_BYTES {
                return Err(ZqlError::new(
                    413,
                    ErrorCode::DataDiffMemoryLimit,
                    DiffTransferMsg::DataDiffMemoryLimitWithScript.text(),
                ));
            }
            sync_stmts.push(stmt);
            Ok(())
        };

        for (pk_hash, s_row) in &src_rows {
            match dst_rows.get(pk_hash) {
                None => {
                    src_only += 1;
                    if changes.len() >= DATA_DIFF_MAX_DIFFERENCES {
                        truncated = true;
                        continue;
                    }
                    if !suppress_sync_script {
                        let vals = (0..compared_columns.len())
                            .map(|i| {
                                dst_dialect.script_literal(s_row.get(i).unwrap_or(&CellValue::Null))
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        push_sync_stmt(
                            format!(
                                "INSERT INTO {dst_qualified} ({col_list_sql}) VALUES ({vals});"
                            ),
                            &mut estimated_bytes,
                        )?;
                    }
                    changes.push(DataDiffRowChange {
                        key: build_key_pairs(&key_columns, &key_indices, s_row),
                        kind: "SOURCE_ONLY".into(),
                        source_values: Some(row_to_map(&compared_columns, s_row)),
                        target_values: None,
                        changed_columns: vec![],
                    });
                }
                Some(t_row) => {
                    let changed_indices: Vec<usize> = (0..compared_columns.len())
                        .filter(|&i| s_row.get(i) != t_row.get(i))
                        .collect();
                    if changed_indices.is_empty() {
                        identical += 1;
                    } else {
                        modified += 1;
                        if changes.len() >= DATA_DIFF_MAX_DIFFERENCES {
                            truncated = true;
                            continue;
                        }
                        let pk_vals = build_key_pairs(&key_columns, &key_indices, s_row);
                        if !suppress_sync_script {
                            let set_sql = changed_indices
                                .iter()
                                .copied()
                                .filter(|i| !key_index_set.contains(i))
                                .map(|i| {
                                    format!(
                                        "{} = {}",
                                        dst_dialect.quote_identifier(&compared_columns[i]),
                                        dst_dialect.script_literal(
                                            s_row.get(i).unwrap_or(&CellValue::Null)
                                        )
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join(", ");
                            let where_sql = pk_vals
                                .iter()
                                .map(|(k, v)| {
                                    format!(
                                        "{} = {}",
                                        dst_dialect.quote_identifier(k),
                                        dst_dialect.script_literal(v)
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join(" AND ");
                            if !set_sql.is_empty() {
                                push_sync_stmt(
                                    format!(
                                        "UPDATE {dst_qualified} SET {set_sql} WHERE {where_sql};"
                                    ),
                                    &mut estimated_bytes,
                                )?;
                            }
                        }
                        changes.push(DataDiffRowChange {
                            key: pk_vals,
                            kind: "MODIFIED".into(),
                            source_values: Some(row_to_map(&compared_columns, s_row)),
                            target_values: Some(row_to_map(&compared_columns, t_row)),
                            changed_columns: changed_indices
                                .into_iter()
                                .map(|i| compared_columns[i].clone())
                                .collect(),
                        });
                    }
                }
            }
        }

        for (pk_hash, t_row) in &dst_rows {
            if !src_rows.contains_key(pk_hash) {
                dst_only += 1;
                if changes.len() >= DATA_DIFF_MAX_DIFFERENCES {
                    truncated = true;
                    continue;
                }
                let pk_vals = build_key_pairs(&key_columns, &key_indices, t_row);
                if req.include_delete && !suppress_sync_script {
                    let where_sql = pk_vals
                        .iter()
                        .map(|(k, v)| {
                            format!(
                                "{} = {}",
                                dst_dialect.quote_identifier(k),
                                dst_dialect.script_literal(v)
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(" AND ");
                    push_sync_stmt(
                        format!("DELETE FROM {dst_qualified} WHERE {where_sql};"),
                        &mut estimated_bytes,
                    )?;
                }
                changes.push(DataDiffRowChange {
                    key: pk_vals,
                    kind: "TARGET_ONLY".into(),
                    source_values: None,
                    target_values: Some(row_to_map(&compared_columns, t_row)),
                    changed_columns: vec![],
                });
            }
        }

        if truncated {
            warnings.push(i18n::format_data_diff_truncated(DATA_DIFF_MAX_DIFFERENCES));
        }

        let actor = req.actor.as_deref().unwrap_or("desktop");
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "DATA_DIFF".into(),
            connection_id: Some(req.target_connection_id),
            target: Some(format!("connection:{} table:{}", req.target_connection_id, dst_detail.name)),
            detail: Some(format!(
                "srcOnly={src_only}, dstOnly={dst_only}, modified={modified}, identical={identical}, truncated={truncated}"
            )),
            ..Default::default()
        });

        Ok(DataDiffResponse {
            key_columns,
            compared_columns,
            skipped_columns,
            warnings,
            source_only_count: src_only,
            target_only_count: dst_only,
            modified_count: modified,
            identical_count: identical,
            changes,
            sync_script: sync_stmts.join("\n"),
            truncated,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn load_keyed_rows(
        &self,
        conn_id: i64,
        dialect: &dyn zql_dialects::DatabaseDialect,
        schema: Option<&str>,
        canonical_table: &str,
        cols: &[String],
        keys: &[String],
        key_indices: &[usize],
        max_rows: usize,
        estimated_bytes: &AtomicUsize,
    ) -> ZqlResult<BTreeMap<String, Vec<CellValue>>> {
        let qualified = dialect.qualified_name(schema, canonical_table);
        let col_sql = cols
            .iter()
            .map(|c| dialect.quote_identifier(c))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!("SELECT {col_sql} FROM {qualified}");
        let pooled = self.engine.pools.borrow(conn_id).await?;
        let raw = pooled
            .session()
            .execute_query(&sql, &[], max_rows + 1, 120, CancellationToken::new())
            .await?;
        if raw.rows.len() > max_rows {
            return Err(ZqlError::new(
                413,
                ErrorCode::DataDiffTooManyRows,
                i18n::format_data_diff_too_many_rows(canonical_table, max_rows),
            ));
        }

        let cell_struct_size = std::mem::size_of::<CellValue>();
        let mut map = BTreeMap::new();
        for mut row in raw.rows {
            if row.len() < cols.len() {
                row.resize(cols.len(), CellValue::Null);
            } else if row.len() > cols.len() {
                row.truncate(cols.len());
            }

            // Account for BTreeMap entry + Vec header + CellValue slots + String heap bytes.
            let mut row_bytes = 64 + cols.len() * cell_struct_size;
            for (i, c) in cols.iter().enumerate() {
                let cell_len = cell_display_len(&row[i]);
                if cell_len > DATA_DIFF_MAX_CELL_CHARS {
                    return Err(ZqlError::new(
                        413,
                        ErrorCode::DataDiffCellLimit,
                        i18n::format_data_diff_cell_limit(c, DATA_DIFF_MAX_CELL_CHARS),
                    ));
                }
                if let CellValue::String(s) = &row[i] {
                    row_bytes += s.len();
                }
            }
            for &ki in key_indices {
                if row[ki].is_null() {
                    return Err(ZqlError::bad_request(
                        DiffTransferMsg::DataDiffNullKey.text(),
                    ));
                }
            }
            let pk_hash = encode_row_key(keys, key_indices, &row)?;
            row_bytes += pk_hash.capacity();

            let total_est = estimated_bytes.fetch_add(row_bytes, Ordering::Relaxed) + row_bytes;
            if total_est > DATA_DIFF_MAX_BYTES {
                return Err(ZqlError::new(
                    413,
                    ErrorCode::DataDiffMemoryLimit,
                    DiffTransferMsg::DataDiffMemoryLimit.text(),
                ));
            }
            if map.contains_key(&pk_hash) {
                return Err(ZqlError::conflict(
                    ErrorCode::DataDiffDuplicateKey,
                    i18n::format_data_diff_duplicate_key(canonical_table),
                ));
            }
            map.insert(pk_hash, row);
        }
        Ok(map)
    }
}

fn cell_display_len(cell: &CellValue) -> usize {
    match cell {
        CellValue::Null => 0,
        CellValue::Bool(b) => {
            if *b {
                4
            } else {
                5
            }
        }
        CellValue::Int(_) => 20,
        CellValue::Float(_) => 24,
        CellValue::String(s) => s.len(),
    }
}

fn build_key_pairs(
    keys: &[String],
    key_indices: &[usize],
    row: &[CellValue],
) -> Vec<(String, CellValue)> {
    keys.iter()
        .zip(key_indices.iter().copied())
        .map(|(k, i)| (k.clone(), row.get(i).cloned().unwrap_or(CellValue::Null)))
        .collect()
}

fn row_to_map(cols: &[String], row: &[CellValue]) -> HashMap<String, CellValue> {
    let mut map = HashMap::with_capacity(cols.len());
    for (c, v) in cols.iter().zip(row.iter()) {
        map.insert(c.clone(), v.clone());
    }
    map
}

fn encode_row_key(keys: &[String], key_indices: &[usize], row: &[CellValue]) -> ZqlResult<String> {
    let refs: Vec<(&str, &CellValue)> = keys
        .iter()
        .zip(key_indices.iter().copied())
        .map(|(k, i)| (k.as_str(), &row[i]))
        .collect();
    serde_json::to_string(&refs)
        .map_err(|_| ZqlError::bad_request(DiffTransferMsg::DataDiffSerializeKeyFailed.text()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyTypeFamily {
    Integer,
    Decimal,
    Float,
    String,
    Uuid,
    Boolean,
    Date,
    Time,
    DateTime,
    Unknown,
}

fn classify_key_type_family(type_name: &str) -> KeyTypeFamily {
    use zql_dialects::type_mapping::{CanonicalTypeKind, normalize_type};
    if type_name.trim().is_empty() {
        return KeyTypeFamily::Unknown;
    }
    match normalize_type(type_name).kind {
        CanonicalTypeKind::TinyInt
        | CanonicalTypeKind::SmallInt
        | CanonicalTypeKind::Int
        | CanonicalTypeKind::BigInt => KeyTypeFamily::Integer,
        CanonicalTypeKind::Decimal => KeyTypeFamily::Decimal,
        CanonicalTypeKind::Float | CanonicalTypeKind::Double => KeyTypeFamily::Float,
        CanonicalTypeKind::Char
        | CanonicalTypeKind::Varchar
        | CanonicalTypeKind::Text
        | CanonicalTypeKind::Clob
        | CanonicalTypeKind::Json
        | CanonicalTypeKind::Xml => KeyTypeFamily::String,
        CanonicalTypeKind::Uuid => KeyTypeFamily::Uuid,
        CanonicalTypeKind::Boolean => KeyTypeFamily::Boolean,
        CanonicalTypeKind::Date => KeyTypeFamily::Date,
        CanonicalTypeKind::Time => KeyTypeFamily::Time,
        CanonicalTypeKind::DateTime | CanonicalTypeKind::TimestampTz => KeyTypeFamily::DateTime,
        CanonicalTypeKind::Binary
        | CanonicalTypeKind::Varbinary
        | CanonicalTypeKind::Blob
        | CanonicalTypeKind::Unknown => KeyTypeFamily::Unknown,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum KeyValueKind {
    Int,
    Float,
    Bool,
    String,
}

fn classify_key_value_kind(val: &CellValue) -> Option<KeyValueKind> {
    match val {
        CellValue::Null => None,
        CellValue::Int(_) => Some(KeyValueKind::Int),
        CellValue::Float(_) => Some(KeyValueKind::Float),
        CellValue::Bool(_) => Some(KeyValueKind::Bool),
        CellValue::String(_) => Some(KeyValueKind::String),
    }
}

fn has_unmatched_display_key_collision(
    src_rows: &BTreeMap<String, Vec<CellValue>>,
    dst_rows: &BTreeMap<String, Vec<CellValue>>,
    key_indices: &[usize],
) -> bool {
    let mut dst_only_displays: HashSet<Vec<String>> = HashSet::new();
    for (pk_hash, t_row) in dst_rows {
        if !src_rows.contains_key(pk_hash) {
            let tuple: Vec<String> = key_indices
                .iter()
                .map(|&i| {
                    t_row
                        .get(i)
                        .map_or_else(String::new, CellValue::as_display_string)
                })
                .collect();
            dst_only_displays.insert(tuple);
        }
    }
    if dst_only_displays.is_empty() {
        return false;
    }
    for (pk_hash, s_row) in src_rows {
        if !dst_rows.contains_key(pk_hash) {
            let tuple: Vec<String> = key_indices
                .iter()
                .map(|&i| {
                    s_row
                        .get(i)
                        .map_or_else(String::new, CellValue::as_display_string)
                })
                .collect();
            if dst_only_displays.contains(&tuple) {
                return true;
            }
        }
    }
    false
}

pub fn is_binary_or_lob(type_name: &str) -> bool {
    let lower = type_name.to_ascii_lowercase();
    [
        "blob",
        "bytea",
        "binary",
        "varbinary",
        "raw",
        "image",
        "clob",
        "nclob",
    ]
    .iter()
    .any(|k| lower.contains(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexed_row_helpers_produce_exact_maps_and_distinct_typed_keys() {
        let cols = vec!["id".to_string(), "name".to_string(), "flag".to_string()];
        let keys = vec!["id".to_string()];
        let key_indices = vec![0usize];
        let row_int = vec![
            CellValue::Int(1),
            CellValue::String("a".into()),
            CellValue::Bool(true),
        ];
        let row_str = vec![
            CellValue::String("1".into()),
            CellValue::String("a".into()),
            CellValue::Bool(true),
        ];
        assert_ne!(
            encode_row_key(&keys, &key_indices, &row_int).unwrap(),
            encode_row_key(&keys, &key_indices, &row_str).unwrap()
        );
        let pairs = build_key_pairs(&keys, &key_indices, &row_int);
        assert_eq!(pairs, vec![("id".to_string(), CellValue::Int(1))]);
        let map = row_to_map(&cols, &row_int);
        assert_eq!(map.get("name"), Some(&CellValue::String("a".into())));
        assert_eq!(map.get("flag"), Some(&CellValue::Bool(true)));
    }
}
