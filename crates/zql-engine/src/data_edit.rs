use crate::drivers::{DbParam, QueryBatch, uses_postgres_wire_protocol};
use crate::i18n::ops::{
    OpsMsg, format_binary_column_not_editable, format_binary_storage_type_ambiguous,
    format_commit_changes_exceeded, format_empty_string_non_char_column,
    format_filter_between_bounds, format_filter_in_requires_value, format_filter_parse_boolean,
    format_filter_parse_decimal, format_filter_parse_float, format_filter_parse_integer,
    format_invalid_binary_snapshot_value, format_unknown_column_in_change, format_update_conflict,
};
use crate::i18n::sql::SqlMsg;
use crate::metadata::MetadataCacheService;
use crate::pool::PoolRegistry;
use crate::sql::{classify_sql_batch, sanitize_error_for_history};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;
use zql_core::codec::{
    CursorDirection, RowLocatorCodec, RowLocatorPayload, TableCursorCodec, TableCursorPayload,
};
use zql_core::sql_export::{
    ExportOptions, export_result_with_dialect, unique_xml_tags, write_xml_row_into,
};
use zql_core::xlsx::XlsxStreamWriter;
use zql_core::{
    CellValue, ColumnInfo, DataEditConflictDetail, DbType, ErrorCode, ExecutionGuard, ExportFormat,
    FilterLogic, FilterOperator, ResultColumn, SortDirection, StatementKind, TablePage, TableQuery,
    TableSortRule, ZqlError, ZqlResult,
};
use zql_dialects::{DialectRegistry, SqlResultPushdown};
use zql_store::{NewAuditEvent, Store};

const EXPORT_STREAM_BATCH_SIZE: usize = 2_000;
const EXPORT_WRITER_BUF_BYTES: usize = 256 * 1024;
static STREAM_EXPORT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub const MAX_DATA_COMMIT_CHANGES: usize = 1000;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct TableDataRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub table_name: String,
    pub page_size: Option<usize>,
    pub cursor: Option<String>,
    pub offset: Option<usize>,
    #[serde(default)]
    pub query: TableQuery,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RowUpdateChange {
    pub row_locator: String,
    /// Original cell values read by UI for optimistic concurrency verification.
    pub original_values: HashMap<String, CellValue>,
    /// Modified column values.
    pub updates: HashMap<String, CellValue>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RowDeleteChange {
    pub row_locator: String,
    pub original_values: HashMap<String, CellValue>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct DataChangeBatch {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub table_name: String,
    #[serde(default)]
    pub inserts: Vec<HashMap<String, CellValue>>,
    #[serde(default)]
    pub updates: Vec<RowUpdateChange>,
    #[serde(default)]
    pub deletes: Vec<RowDeleteChange>,
    pub production_confirmation: Option<String>,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataPreviewResponse {
    pub statements: Vec<String>,
    pub insert_count: usize,
    pub update_count: usize,
    pub delete_count: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataCommitResponse {
    pub inserted: usize,
    pub updated: usize,
    pub deleted: usize,
    pub elapsed_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExportArtifact {
    pub file_name: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
    pub row_count: usize,
    pub truncated: bool,
    pub row_limit: Option<usize>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TableExportRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub table_name: String,
    pub format: ExportFormat,
    #[serde(default)]
    pub query: TableQuery,
    #[serde(default)]
    pub csv_bom: bool,
    pub max_rows: Option<usize>,
    pub production_confirmation: Option<String>,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct QueryExportRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub sql: String,
    pub format: ExportFormat,
    pub target_table: Option<String>,
    #[serde(default)]
    pub csv_bom: bool,
    pub max_rows: Option<usize>,
    pub production_confirmation: Option<String>,
    pub actor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileExportSummary {
    pub row_count: usize,
    pub byte_len: u64,
    pub truncated: bool,
    pub row_limit: Option<usize>,
}

pub struct DataEditService {
    store: Arc<Store>,
    pools: Arc<PoolRegistry>,
    dialects: Arc<DialectRegistry>,
    metadata: Arc<MetadataCacheService>,
    table_view_audit_gate: std::sync::Mutex<HashMap<(String, i64, String), Instant>>,
}

const TABLE_VIEW_AUDIT_COALESCE_SECS: u64 = 60;
const MAX_TABLE_VIEW_AUDIT_GATE_ENTRIES: usize = 256;

impl DataEditService {
    pub fn new(
        store: Arc<Store>,
        pools: Arc<PoolRegistry>,
        dialects: Arc<DialectRegistry>,
        metadata: Arc<MetadataCacheService>,
    ) -> Self {
        Self {
            store,
            pools,
            dialects,
            metadata,
            table_view_audit_gate: std::sync::Mutex::new(HashMap::new()),
        }
    }

    fn should_record_table_view_audit(
        &self,
        actor: &str,
        connection_id: i64,
        schema_name: Option<&str>,
        table_name: &str,
    ) -> bool {
        let Ok(mut gate) = self.table_view_audit_gate.lock() else {
            return true;
        };
        let key = (
            actor.to_string(),
            connection_id,
            format!(
                "{}.{}",
                schema_name.unwrap_or_default().to_ascii_lowercase(),
                table_name.to_ascii_lowercase()
            ),
        );
        let now = Instant::now();
        if let Some(prev) = gate.get(&key)
            && now.duration_since(*prev).as_secs() < TABLE_VIEW_AUDIT_COALESCE_SECS
        {
            return false;
        }
        if gate.len() >= MAX_TABLE_VIEW_AUDIT_GATE_ENTRIES && !gate.contains_key(&key) {
            gate.retain(|_, ts| now.duration_since(*ts).as_secs() < TABLE_VIEW_AUDIT_COALESCE_SECS);
            if gate.len() >= MAX_TABLE_VIEW_AUDIT_GATE_ENTRIES
                && let Some(evict) = gate.keys().next().cloned()
            {
                gate.remove(&evict);
            }
        }
        gate.insert(key, now);
        true
    }

    /// Browse table rows with server-side filters, sorts, cursor/offset paging, and HMAC row locators.
    pub async fn browse_table(&self, req: &TableDataRequest) -> ZqlResult<TablePage> {
        self.browse_table_inner(req, false).await
    }

    /// 桌面端表数据浏览入口：跳过全页 `row_locators` 预编码，仅在用户实际提交编辑/删除时按需签发定位符。
    pub async fn browse_table_lazy(&self, req: &TableDataRequest) -> ZqlResult<TablePage> {
        self.browse_table_inner(req, true).await
    }

    /// 按需为单行数据签发 HMAC-SHA256 `RowLocator`（主键列存在 `NULL` 或越界时返回 `None`）。
    pub fn encode_row_locator(
        &self,
        connection_id: i64,
        schema_name: Option<&str>,
        table_name: &str,
        row: &[CellValue],
        pk_columns: &[(String, usize)],
    ) -> Option<String> {
        if pk_columns.is_empty() {
            return None;
        }
        let mut keys = Vec::with_capacity(pk_columns.len());
        for (name, idx) in pk_columns {
            let val = row.get(*idx)?;
            if val.is_null() {
                return None;
            }
            keys.push((name.clone(), val.clone()));
        }
        RowLocatorCodec::encode(
            &RowLocatorPayload {
                connection_id,
                schema_name: schema_name.map(Into::into),
                table_name: table_name.to_string(),
                keys,
                key_is_binary: Vec::new(),
                original_binary_cols: BTreeMap::new(),
            },
            self.store.crypto().key_bytes(),
        )
        .ok()
    }

    /// 按需为单行数据签发携带真实二进制/文本存储类标记的 HMAC-SHA256 `RowLocator`。
    #[allow(clippy::too_many_arguments)]
    pub fn encode_row_locator_with_types(
        &self,
        db_type: DbType,
        connection_id: i64,
        schema_name: Option<&str>,
        table_name: &str,
        columns: &[ColumnInfo],
        row: &[CellValue],
        row_idx: usize,
        binary_cells: Option<&[u8]>,
        pk_columns: &[(String, usize)],
    ) -> Option<String> {
        if pk_columns.is_empty() {
            return None;
        }
        let col_count = row.len();
        let mut keys = Vec::with_capacity(pk_columns.len());
        let mut key_is_binary = Vec::with_capacity(pk_columns.len());
        let mut pk_has_binary_col = false;
        for (name, idx) in pk_columns {
            let val = row.get(*idx)?;
            if val.is_null() {
                return None;
            }
            keys.push((name.clone(), val.clone()));
            let is_bin = zql_core::binary_cell_bit_get(binary_cells, col_count, row_idx, *idx);
            key_is_binary.push(is_bin);
            if columns
                .get(*idx)
                .is_some_and(|c| is_non_editable_binary_type(&c.type_name))
                || columns.iter().any(|c| {
                    c.name.eq_ignore_ascii_case(name) && is_non_editable_binary_type(&c.type_name)
                })
            {
                pk_has_binary_col = true;
            }
        }
        let has_binary_bitmap = binary_cells.is_some();
        let emit_key_flags = has_binary_bitmap
            && (key_is_binary.iter().any(|&b| b)
                || (db_type == DbType::Sqlite && pk_has_binary_col));
        let mut original_binary_cols = BTreeMap::new();
        if has_binary_bitmap {
            for (col_idx, col) in columns.iter().enumerate() {
                if col_idx >= col_count {
                    break;
                }
                if col.name.is_empty() || pk_columns.iter().any(|(_, pk_i)| *pk_i == col_idx) {
                    continue;
                }
                let Some(val) = row.get(col_idx) else {
                    continue;
                };
                if val.is_null() {
                    continue;
                }
                let is_bin =
                    zql_core::binary_cell_bit_get(binary_cells, col_count, row_idx, col_idx);
                if is_bin {
                    original_binary_cols.insert(col.name.to_ascii_lowercase(), true);
                } else if db_type == DbType::Sqlite && is_non_editable_binary_type(&col.type_name) {
                    original_binary_cols.insert(col.name.to_ascii_lowercase(), false);
                }
            }
        }
        RowLocatorCodec::encode(
            &RowLocatorPayload {
                connection_id,
                schema_name: schema_name.map(Into::into),
                table_name: table_name.to_string(),
                keys,
                key_is_binary: if emit_key_flags {
                    key_is_binary
                } else {
                    Vec::new()
                },
                original_binary_cols,
            },
            self.store.crypto().key_bytes(),
        )
        .ok()
    }

    async fn browse_table_inner(
        &self,
        req: &TableDataRequest,
        lazy_locators: bool,
    ) -> ZqlResult<TablePage> {
        let profile = self.store.get_connection(req.connection_id)?;
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let detail = self
            .metadata
            .object_detail(profile.id, req.schema_name.as_deref(), &req.table_name)
            .await?;

        let page_size = req.page_size.unwrap_or(100).clamp(1, 2000);
        let hmac_key = self.store.crypto().key_bytes();

        use sha2::{Digest, Sha256};
        let query_hash = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&req.query)
                    .map_err(|_| ZqlError::bad_request(OpsMsg::CannotSerializePagination.text()))?
            )
        );
        let cursor = req
            .cursor
            .as_deref()
            .map(|token| TableCursorCodec::decode(token, hmac_key))
            .transpose()?;
        if let Some(cur) = &cursor
            && (cur.connection_id != profile.id
                || cur.table_name != req.table_name
                || cur.schema_name != req.schema_name
                || cur
                    .query_hash
                    .as_ref()
                    .is_some_and(|hash| hash != &query_hash))
        {
            return Err(ZqlError::bad_request(OpsMsg::CursorMismatch.text()));
        }
        let mut effective_query = req.query.clone();
        let by_pk = effective_query.sorts.is_empty() && !detail.primary_keys.is_empty();
        let seek = cursor
            .as_ref()
            .filter(|cur| !cur.boundary_values.is_empty());
        let backwards = seek.is_some_and(|c| c.direction == CursorDirection::Prev);
        let effective_offset = cursor
            .as_ref()
            .and_then(|c| c.offset)
            .or(req.offset)
            .unwrap_or(0);
        if seek.is_none() && effective_offset > 1_000_000 {
            return Err(ZqlError::bad_request(SqlMsg::PageOffsetExceeded.text()));
        }
        if by_pk {
            effective_query
                .sorts
                .extend(detail.primary_keys.iter().map(|pk| TableSortRule {
                    column: pk.clone(),
                    direction: if backwards {
                        SortDirection::Desc
                    } else {
                        SortDirection::Asc
                    },
                }));
        }
        let qualified = dialect.qualified_name(req.schema_name.as_deref(), &req.table_name);
        let select_cols = if detail.columns.is_empty() {
            "*".to_string()
        } else {
            detail
                .columns
                .iter()
                .map(|c| dialect.quote_identifier(&c.name))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut base_sql = format!("SELECT {select_cols} FROM {qualified}");
        let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
        let col_types: HashMap<String, &str> = detail
            .columns
            .iter()
            .map(|c| (c.name.to_ascii_lowercase(), c.type_name.as_str()))
            .collect();
        let mut bind_vals: Vec<DbParam> = Vec::new();
        if let Some(cur) = seek {
            if !by_pk
                || cur
                    .boundary_values
                    .iter()
                    .map(|(name, _)| name)
                    .ne(detail.primary_keys.iter())
                || cur.boundary_values.iter().any(|(_, v)| v.is_null())
            {
                return Err(ZqlError::bad_request(
                    OpsMsg::PaginationPrimaryKeyChanged.text(),
                ));
            }
            // 展开复合主键的字典序比较，兼容不支持元组比较的方言。
            let mut alternatives = Vec::new();
            for end in 0..cur.boundary_values.len() {
                let mut terms = Vec::new();
                for (i, (key, val)) in cur.boundary_values[..=end].iter().enumerate() {
                    let op = if i < end {
                        "="
                    } else if backwards {
                        "<"
                    } else {
                        ">"
                    };
                    let col_ty = col_types.get(&key.to_ascii_lowercase()).copied();
                    let explicit_bin = cur.boundary_is_binary.get(i).copied();
                    let param =
                        resolve_typed_param(profile.db_type, key, col_ty, val, explicit_bin)?;
                    bind_vals.push(param);
                    let placeholder = if numbered {
                        format!("${}", bind_vals.len())
                    } else {
                        "?".into()
                    };
                    terms.push(format!(
                        "{} {op} {placeholder}",
                        dialect.quote_identifier(key)
                    ));
                }
                alternatives.push(format!("({})", terms.join(" AND ")));
            }
            base_sql.push_str(&format!(" WHERE {}", alternatives.join(" OR ")));
        }
        let (pushed_sql, typed_binds) = build_typed_table_pushdown(
            dialect.as_ref(),
            &base_sql,
            &effective_query,
            &detail.columns,
            numbered,
            bind_vals.len(),
        )?;
        bind_vals.extend(typed_binds.into_iter().map(DbParam::Cell));
        let sql_offset = if seek.is_some() { 0 } else { effective_offset };
        let paged_sql = dialect.page_query(&pushed_sql, page_size + 1, sql_offset);

        let started = Instant::now();
        let pooled = self.pools.borrow(profile.id).await?;
        self.pools.ensure_current(&profile)?;
        let mut raw = pooled
            .session()
            .execute_query_typed(
                &paged_sql,
                &bind_vals,
                page_size + 1,
                60,
                CancellationToken::new(),
            )
            .await?;

        if let Some(helper) = dialect.pagination_helper_column()
            && let Some(pos) = raw
                .columns
                .iter()
                .position(|c| c.label.eq_ignore_ascii_case(helper))
        {
            raw.remove_column(pos);
        }

        let extra = raw.rows.len() > page_size;
        raw.truncate_rows(page_size);
        if backwards {
            raw.reverse_rows();
        }
        let has_more = if backwards {
            !raw.rows.is_empty()
        } else {
            extra
        };
        let has_prev = if backwards {
            extra
        } else {
            effective_offset > 0 || seek.is_some()
        };

        let (editable, edit_disabled_reason) = if profile.readonly {
            (false, Some(OpsMsg::EditDisabledReadonly.text().into()))
        } else if profile.db_type == DbType::ClickHouse {
            (false, Some(OpsMsg::EditDisabledClickHouse.text().into()))
        } else if detail.primary_keys.is_empty() {
            (false, Some(OpsMsg::EditDisabledNoPrimaryKey.text().into()))
        } else {
            (true, None)
        };

        let pk_indices: Vec<(String, usize)> = if editable || by_pk {
            detail
                .primary_keys
                .iter()
                .filter_map(|pk| {
                    raw.columns
                        .iter()
                        .position(|c| c.label.eq_ignore_ascii_case(pk))
                        .map(|idx| (pk.clone(), idx))
                })
                .collect()
        } else {
            vec![]
        };

        let row_locators: Vec<Option<String>> = if lazy_locators {
            Vec::new()
        } else if editable && pk_indices.len() == detail.primary_keys.len() {
            raw.rows
                .iter()
                .enumerate()
                .map(|(row_idx, row)| {
                    self.encode_row_locator_with_types(
                        profile.db_type,
                        profile.id,
                        req.schema_name.as_deref(),
                        &req.table_name,
                        &detail.columns,
                        row,
                        row_idx,
                        raw.binary_cells.as_deref(),
                        &pk_indices,
                    )
                })
                .collect()
        } else {
            vec![None; raw.rows.len()]
        };

        let keyset = by_pk
            && pk_indices.len() == detail.primary_keys.len()
            && raw.rows.iter().all(|row| {
                pk_indices
                    .iter()
                    .all(|(_, i)| row.get(*i).is_some_and(|v| !v.is_null()))
            });
        let pk_has_binary_col = pk_indices.iter().any(|(name, _)| {
            detail.columns.iter().any(|c| {
                c.name.eq_ignore_ascii_case(name) && is_non_editable_binary_type(&c.type_name)
            })
        });
        let has_binary_bitmap = raw.binary_cells.is_some();
        let make_cursor = |direction, row_idx: Option<usize>, offset| {
            let (boundary_values, boundary_is_binary) = row_idx
                .filter(|_| keyset)
                .and_then(|r_idx| raw.rows.get(r_idx).map(|row| (r_idx, row)))
                .map(|(r_idx, row)| {
                    let vals = pk_indices
                        .iter()
                        .map(|(name, i)| (name.clone(), row[*i].clone()))
                        .collect::<Vec<_>>();
                    let bins = pk_indices
                        .iter()
                        .map(|(_, i)| raw.is_binary_cell(r_idx, *i))
                        .collect::<Vec<_>>();
                    let emit_bins = has_binary_bitmap
                        && (bins.iter().any(|&b| b)
                            || (profile.db_type == DbType::Sqlite && pk_has_binary_col));
                    (vals, if emit_bins { bins } else { Vec::new() })
                })
                .unwrap_or_default();
            TableCursorCodec::encode(
                &TableCursorPayload {
                    connection_id: profile.id,
                    schema_name: req.schema_name.clone(),
                    table_name: req.table_name.clone(),
                    direction,
                    query_hash: Some(query_hash.clone()),
                    boundary_values,
                    boundary_is_binary,
                    offset: Some(offset),
                },
                hmac_key,
            )
        };
        let next_cursor = has_more
            .then(|| {
                make_cursor(
                    CursorDirection::Next,
                    raw.rows.len().checked_sub(1),
                    effective_offset.saturating_add(page_size),
                )
            })
            .transpose()?;
        let prev_cursor = has_prev
            .then(|| {
                make_cursor(
                    CursorDirection::Prev,
                    (!raw.rows.is_empty()).then_some(0),
                    effective_offset.saturating_sub(page_size),
                )
            })
            .transpose()?;

        let actor = req.actor.as_deref().unwrap_or("desktop");
        if self.should_record_table_view_audit(
            actor,
            profile.id,
            req.schema_name.as_deref(),
            &req.table_name,
        ) {
            let _ = self.store.append_audit_log(&NewAuditEvent {
                actor: actor.into(),
                action: "TABLE_VIEW".into(),
                connection_id: Some(profile.id),
                target: Some(format!(
                    "connection:{} table:{}",
                    profile.id, req.table_name
                )),
                detail: Some(format!(
                    "offset={effective_offset}, rows={}",
                    raw.rows.len()
                )),
                ..Default::default()
            });
        }

        Ok(TablePage {
            schema_name: req.schema_name.clone(),
            table_name: req.table_name.clone(),
            columns: detail.columns,
            rows: raw.rows,
            row_locators,
            primary_keys: detail.primary_keys,
            editable,
            edit_disabled_reason,
            next_cursor,
            prev_cursor,
            has_more,
            elapsed_ms: started.elapsed().as_millis() as u64,
            binary_cells: raw.binary_cells,
        })
    }

    pub async fn count_rows(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        table: &str,
        timeout_secs: u64,
    ) -> ZqlResult<i64> {
        self.metadata
            .object_row_count(connection_id, schema, table, timeout_secs)
            .await
    }

    /// Generate human-readable preview SQL for staged inserts, updates, and deletes.
    pub async fn preview_changes(&self, batch: &DataChangeBatch) -> ZqlResult<DataPreviewResponse> {
        let profile = self.store.get_connection(batch.connection_id)?;
        let detail = self
            .metadata
            .object_detail(profile.id, batch.schema_name.as_deref(), &batch.table_name)
            .await?;
        validate_change_batch(batch, &detail.columns)?;

        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let qualified = dialect.qualified_name(batch.schema_name.as_deref(), &batch.table_name);
        let hmac_key = self.store.crypto().key_bytes();

        let mut statements = Vec::new();
        for ins in &batch.inserts {
            let mut cols: Vec<&String> = ins.keys().collect();
            cols.sort();
            let col_sql = cols
                .iter()
                .map(|c| dialect.quote_identifier(c))
                .collect::<Vec<_>>()
                .join(", ");
            let val_sql = cols
                .iter()
                .map(|c| dialect.literal(&ins[*c]))
                .collect::<Vec<_>>()
                .join(", ");
            statements.push(format!(
                "INSERT INTO {qualified} ({col_sql}) VALUES ({val_sql});"
            ));
        }

        for upd in &batch.updates {
            let loc = self.verify_locator(batch, &upd.row_locator, hmac_key)?;
            let mut cols: Vec<&String> = upd.updates.keys().collect();
            cols.sort();
            let set_sql = cols
                .iter()
                .map(|c| {
                    format!(
                        "{} = {}",
                        dialect.quote_identifier(c),
                        dialect.literal(&upd.updates[*c])
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            let where_sql = loc
                .keys
                .iter()
                .enumerate()
                .map(|(i, (k, v))| {
                    let lit = format_preview_key_literal(
                        dialect.as_ref(),
                        v,
                        loc.key_is_binary.get(i).copied(),
                    );
                    format!("{} = {lit}", dialect.quote_identifier(k))
                })
                .collect::<Vec<_>>()
                .join(" AND ");
            statements.push(format!(
                "UPDATE {qualified} SET {set_sql} WHERE {where_sql};"
            ));
        }

        for del in &batch.deletes {
            let loc = self.verify_locator(batch, &del.row_locator, hmac_key)?;
            let where_sql = loc
                .keys
                .iter()
                .enumerate()
                .map(|(i, (k, v))| {
                    let lit = format_preview_key_literal(
                        dialect.as_ref(),
                        v,
                        loc.key_is_binary.get(i).copied(),
                    );
                    format!("{} = {lit}", dialect.quote_identifier(k))
                })
                .collect::<Vec<_>>()
                .join(" AND ");
            statements.push(format!("DELETE FROM {qualified} WHERE {where_sql};"));
        }

        Ok(DataPreviewResponse {
            statements,
            insert_count: batch.inserts.len(),
            update_count: batch.updates.len(),
            delete_count: batch.deletes.len(),
        })
    }

    /// Fetch the latest database row for a conflicting row locator so the UI can show side-by-side diff.
    pub async fn fetch_conflict_row(
        &self,
        connection_id: i64,
        schema_name: Option<&str>,
        table_name: &str,
        row_locator: &str,
        actor: &str,
    ) -> ZqlResult<Option<HashMap<String, CellValue>>> {
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let hmac_key = self.store.crypto().key_bytes();
        let loc = RowLocatorCodec::decode(row_locator, hmac_key)?;
        if loc.connection_id != connection_id
            || !loc.table_name.eq_ignore_ascii_case(table_name)
            || !same_schema(loc.schema_name.as_deref(), schema_name)
        {
            return Err(ZqlError::bad_request(
                OpsMsg::RowLocatorMismatchCurrentTable.text(),
            ));
        }

        let detail_cols = self
            .metadata
            .object_detail_shared(profile.id, schema_name, table_name)
            .await
            .map(|d| d.columns.clone())
            .unwrap_or_default();
        let col_types: HashMap<String, &str> = detail_cols
            .iter()
            .map(|c| (c.name.to_ascii_lowercase(), c.type_name.as_str()))
            .collect();
        let qualified = dialect.qualified_name(schema_name, table_name);
        let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
        let empty_is_null = profile.db_type.is_oracle_family();
        let mut where_parts = Vec::new();
        let mut binds: Vec<DbParam> = Vec::new();
        for (i, (k, v)) in loc.keys.iter().enumerate() {
            append_column_eq_clause(
                dialect.as_ref(),
                profile.db_type,
                k,
                col_types.get(&k.to_ascii_lowercase()).copied(),
                v,
                loc.key_is_binary.get(i).copied(),
                numbered,
                empty_is_null,
                &mut binds,
                &mut where_parts,
            )?;
        }
        let sql = format!(
            "SELECT * FROM {qualified} WHERE {}",
            where_parts.join(" AND ")
        );
        let pooled = self.pools.borrow(connection_id).await?;
        self.pools.ensure_current(&profile)?;
        let raw = pooled
            .session()
            .execute_query_typed(&sql, &binds, 1, 30, CancellationToken::new())
            .await?;

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "DATA_CONFLICT_READ".into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id} table:{table_name}")),
            detail: None,
            ..Default::default()
        });

        let Some(row) = raw.rows.into_iter().next() else {
            return Ok(None);
        };
        let mut map = HashMap::new();
        for (col, val) in raw.columns.into_iter().zip(row) {
            map.insert(col.label, val);
        }
        Ok(Some(map))
    }

    /// Commit staged changes atomically inside a transaction with optimistic concurrency verification.
    pub async fn commit_changes(&self, batch: &DataChangeBatch) -> ZqlResult<DataCommitResponse> {
        let profile = self.store.get_connection(batch.connection_id)?;
        ExecutionGuard::check_execution(
            &profile,
            StatementKind::Mutation,
            batch.production_confirmation.as_deref(),
            &[],
            true,
        )?;

        let detail = self
            .metadata
            .object_detail(profile.id, batch.schema_name.as_deref(), &batch.table_name)
            .await?;
        validate_change_batch(batch, &detail.columns)?;

        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let qualified = dialect.qualified_name(batch.schema_name.as_deref(), &batch.table_name);
        let hmac_key = self.store.crypto().key_bytes();
        let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
        let empty_is_null = profile.db_type.is_oracle_family();
        let started = Instant::now();

        let (session, _tunnel) = self.pools.open_dedicated(profile.id).await?;
        self.pools.ensure_current(&profile)?;
        session.begin_transaction().await?;

        let tx_res: ZqlResult<(usize, usize, usize)> = async {
            let mut inserted = 0usize;
            let mut updated = 0usize;
            let mut deleted = 0usize;

            for ins in &batch.inserts {
                let mut cols: Vec<&String> = ins.keys().collect();
                cols.sort();
                let mut binds = Vec::with_capacity(cols.len());
                let mut placeholders = Vec::with_capacity(cols.len());
                for c in &cols {
                    binds.push(ins[*c].clone());
                    placeholders.push(if numbered {
                        format!("${}", binds.len())
                    } else {
                        "?".into()
                    });
                }
                let col_sql = cols
                    .iter()
                    .map(|c| dialect.quote_identifier(c))
                    .collect::<Vec<_>>()
                    .join(", ");
                let sql = format!(
                    "INSERT INTO {qualified} ({col_sql}) VALUES ({})",
                    placeholders.join(", ")
                );
                session
                    .execute_update(&sql, &binds, 30, CancellationToken::new())
                    .await?;
                inserted += 1;
            }

            let col_types: HashMap<String, &str> = detail
                .columns
                .iter()
                .map(|c| (c.name.to_ascii_lowercase(), c.type_name.as_str()))
                .collect();

            for (upd_idx, upd) in batch.updates.iter().enumerate() {
                if upd.updates.is_empty() {
                    continue;
                }
                let loc = self.verify_locator(batch, &upd.row_locator, hmac_key)?;
                let mut binds: Vec<DbParam> = Vec::new();

                let mut upd_cols: Vec<&String> = upd.updates.keys().collect();
                upd_cols.sort();
                let mut set_parts = Vec::with_capacity(upd_cols.len());
                for c in upd_cols {
                    binds.push(DbParam::Cell(upd.updates[c].clone()));
                    let p = if numbered {
                        format!("${}", binds.len())
                    } else {
                        "?".into()
                    };
                    set_parts.push(format!("{} = {p}", dialect.quote_identifier(c)));
                }

                let mut where_parts = Vec::new();
                for (i, (k, v)) in loc.keys.iter().enumerate() {
                    append_column_eq_clause(
                        dialect.as_ref(),
                        profile.db_type,
                        k,
                        col_types.get(&k.to_ascii_lowercase()).copied(),
                        v,
                        loc.key_is_binary.get(i).copied(),
                        numbered,
                        empty_is_null,
                        &mut binds,
                        &mut where_parts,
                    )?;
                }
                // Optimistic concurrency: verify every original column still matches original_values
                append_optimistic_where_clauses(
                    dialect.as_ref(),
                    profile.db_type,
                    &detail.columns,
                    &loc.keys,
                    &loc.original_binary_cols,
                    &upd.original_values,
                    numbered,
                    empty_is_null,
                    &mut binds,
                    &mut where_parts,
                )?;

                let sql = format!(
                    "UPDATE {qualified} SET {} WHERE {}",
                    set_parts.join(", "),
                    where_parts.join(" AND ")
                );
                let affected = session
                    .execute_update_typed(&sql, &binds, 30, CancellationToken::new())
                    .await?;
                if affected != 1 {
                    let change_index = batch.inserts.len() + upd_idx;
                    let detail = DataEditConflictDetail {
                        change_index: Some(change_index),
                        key_token: Some(upd.row_locator.clone()),
                        operation: Some("UPDATE".into()),
                        affected_rows: Some(affected.max(0) as u64),
                    };
                    return Err(ZqlError::conflict(
                        ErrorCode::DataEditConflict,
                        format_update_conflict(affected),
                    )
                    .with_conflict_target(Some(change_index), Some(upd.row_locator.clone()))
                    .with_data_edit_conflict(&detail));
                }
                updated += 1;
            }

            for (del_idx, del) in batch.deletes.iter().enumerate() {
                let loc = self.verify_locator(batch, &del.row_locator, hmac_key)?;
                let mut binds: Vec<DbParam> = Vec::new();
                let mut where_parts = Vec::new();
                for (i, (k, v)) in loc.keys.iter().enumerate() {
                    append_column_eq_clause(
                        dialect.as_ref(),
                        profile.db_type,
                        k,
                        col_types.get(&k.to_ascii_lowercase()).copied(),
                        v,
                        loc.key_is_binary.get(i).copied(),
                        numbered,
                        empty_is_null,
                        &mut binds,
                        &mut where_parts,
                    )?;
                }
                // Optimistic concurrency on DELETE: verify original_values match before deleting
                append_optimistic_where_clauses(
                    dialect.as_ref(),
                    profile.db_type,
                    &detail.columns,
                    &loc.keys,
                    &loc.original_binary_cols,
                    &del.original_values,
                    numbered,
                    empty_is_null,
                    &mut binds,
                    &mut where_parts,
                )?;
                let sql = format!(
                    "DELETE FROM {qualified} WHERE {}",
                    where_parts.join(" AND ")
                );
                let affected = session
                    .execute_update_typed(&sql, &binds, 30, CancellationToken::new())
                    .await?;
                if affected != 1 {
                    let change_index = batch.inserts.len() + batch.updates.len() + del_idx;
                    let detail = DataEditConflictDetail {
                        change_index: Some(change_index),
                        key_token: Some(del.row_locator.clone()),
                        operation: Some("DELETE".into()),
                        affected_rows: Some(affected.max(0) as u64),
                    };
                    return Err(ZqlError::conflict(
                        ErrorCode::DataEditConflict,
                        OpsMsg::DeleteConflict.text(),
                    )
                    .with_conflict_target(Some(change_index), Some(del.row_locator.clone()))
                    .with_data_edit_conflict(&detail));
                }
                deleted += 1;
            }
            Ok((inserted, updated, deleted))
        }
        .await;

        match tx_res {
            Ok((inserted, updated, deleted)) => {
                session.commit_transaction().await?;
                let actor = batch.actor.as_deref().unwrap_or("desktop");
                let _ = self.store.append_audit_log(&NewAuditEvent {
                    actor: actor.into(),
                    action: "DATA_COMMIT".into(),
                    connection_id: Some(profile.id),
                    target: Some(format!(
                        "connection:{} table:{}",
                        profile.id, batch.table_name
                    )),
                    detail: Some(format!(
                        "inserted={inserted}, updated={updated}, deleted={deleted}"
                    )),
                    ..Default::default()
                });
                Ok(DataCommitResponse {
                    inserted,
                    updated,
                    deleted,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                })
            }
            Err(err) => {
                if !session.is_broken() {
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_secs(10),
                        session.rollback_transaction(),
                    )
                    .await;
                }
                Err(err)
            }
        }
    }

    /// Export table data reusing the exact browse filter/sort query (without pagination).
    pub async fn export_table(&self, req: &TableExportRequest) -> ZqlResult<ExportArtifact> {
        let profile = self.store.get_connection(req.connection_id)?;
        ExecutionGuard::check_production(&profile, req.production_confirmation.as_deref())?;
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let detail = self
            .metadata
            .object_detail(profile.id, req.schema_name.as_deref(), &req.table_name)
            .await?;

        let mut effective_query = req.query.clone();
        if effective_query.sorts.is_empty() && !detail.primary_keys.is_empty() {
            effective_query
                .sorts
                .extend(detail.primary_keys.iter().map(|pk| TableSortRule {
                    column: pk.clone(),
                    direction: SortDirection::Asc,
                }));
        }

        let qualified = dialect.qualified_name(req.schema_name.as_deref(), &req.table_name);
        let base_sql = format!("SELECT * FROM {qualified}");
        let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
        let (pushed_sql, binds) = build_typed_table_pushdown(
            dialect.as_ref(),
            &base_sql,
            &effective_query,
            &detail.columns,
            numbered,
            0,
        )?;
        let max_rows = req.max_rows.unwrap_or(10_000).clamp(1, 100_000);
        let actor = req.actor.as_deref().unwrap_or("desktop");
        let started = Instant::now();

        let mut pooled = self.pools.borrow(profile.id).await?;
        self.pools.ensure_current(&profile)?;
        let raw_res = pooled
            .session()
            .execute_query(&pushed_sql, &binds, max_rows, 120, CancellationToken::new())
            .await;
        if matches!(
            &raw_res,
            Err(e) if matches!(e.code, ErrorCode::SqlCancelled | ErrorCode::SqlTimeout)
        ) {
            pooled.mark_broken();
        }
        let raw = match raw_res {
            Ok(r) => r,
            Err(err) => {
                // Record failed table export in sql_history (P-02)
                let _ = self.store.insert_sql_history(
                    profile.id,
                    &base_sql,
                    "Query",
                    "FAILED",
                    started.elapsed().as_millis() as i64,
                    Some(&err.message),
                    actor,
                );
                return Err(err);
            }
        };

        let row_count = raw.rows.len();
        let truncated = raw.has_more;
        let format = req.format;
        let opts = ExportOptions {
            csv_bom: req.csv_bom,
            target_table: Some(qualified),
            sheet_name: Some(req.table_name.clone()),
        };
        let db_type = profile.db_type;
        let columns = raw.columns;
        let rows = raw.rows;
        let locale = zql_core::i18n::current_locale();
        let bytes = tokio::task::spawn_blocking(move || {
            zql_core::i18n::with_locale(locale, || {
                export_result_with_dialect(format, &columns, &rows, &opts, Some(db_type))
            })
        })
        .await
        .map_err(|e| ZqlError::internal(format!("Export formatting task failed: {e}")))??;

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SQL_EXPORT".into(),
            connection_id: Some(profile.id),
            target: Some(format!(
                "connection:{} table:{}",
                profile.id, req.table_name
            )),
            detail: Some(format!("format={:?}, rows={}", req.format, row_count)),
            ..Default::default()
        });

        Ok(ExportArtifact {
            file_name: format!("{}.{}", req.table_name, req.format.extension()),
            content_type: req.format.content_type().into(),
            row_count,
            truncated,
            row_limit: Some(max_rows),
            bytes,
        })
    }

    /// Stream table export directly to `destination` via an atomic `.part` file without allocating
    /// a full-file `Vec<u8>` buffer in memory.
    pub async fn export_table_to_file(
        &self,
        req: &TableExportRequest,
        destination: &std::path::Path,
    ) -> ZqlResult<FileExportSummary> {
        let profile = self.store.get_connection(req.connection_id)?;
        ExecutionGuard::check_production(&profile, req.production_confirmation.as_deref())?;
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let detail = self
            .metadata
            .object_detail_shared(profile.id, req.schema_name.as_deref(), &req.table_name)
            .await?;

        let mut effective_query = req.query.clone();
        if effective_query.sorts.is_empty() && !detail.primary_keys.is_empty() {
            effective_query
                .sorts
                .extend(detail.primary_keys.iter().map(|pk| TableSortRule {
                    column: pk.clone(),
                    direction: SortDirection::Asc,
                }));
        }

        let qualified = dialect.qualified_name(req.schema_name.as_deref(), &req.table_name);
        let base_sql = format!("SELECT * FROM {qualified}");
        let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
        let (pushed_sql, binds) = build_typed_table_pushdown(
            dialect.as_ref(),
            &base_sql,
            &effective_query,
            &detail.columns,
            numbered,
            0,
        )?;
        let max_rows = req.max_rows.unwrap_or(10_000).clamp(1, 100_000);
        let actor = req.actor.as_deref().unwrap_or("desktop");
        let started = Instant::now();

        let mut pooled = self.pools.borrow(profile.id).await?;
        self.pools.ensure_current(&profile)?;

        let opts = ExportOptions {
            csv_bom: req.csv_bom,
            target_table: Some(qualified),
            sheet_name: Some(req.table_name.clone()),
        };
        let export_res = stream_query_export_to_file(
            pooled.session().as_ref(),
            &pushed_sql,
            &binds,
            max_rows,
            120,
            CancellationToken::new(),
            destination,
            req.format,
            opts,
            Some(profile.db_type),
            false,
        )
        .await;
        if matches!(
            &export_res,
            Err(e) if matches!(e.code, ErrorCode::SqlCancelled | ErrorCode::SqlTimeout)
        ) {
            pooled.mark_broken();
        }
        let summary = match export_res {
            Ok(s) => s,
            Err(err) => {
                let _ = self.store.insert_sql_history(
                    profile.id,
                    &base_sql,
                    "Query",
                    "FAILED",
                    started.elapsed().as_millis() as i64,
                    Some(&err.message),
                    actor,
                );
                return Err(err);
            }
        };

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SQL_EXPORT".into(),
            connection_id: Some(profile.id),
            target: Some(format!(
                "connection:{} table:{}",
                profile.id, req.table_name
            )),
            detail: Some(format!(
                "format={:?}, rows={}",
                req.format, summary.row_count
            )),
            ..Default::default()
        });

        Ok(summary)
    }

    /// Export a single read-only SQL query in any of the 6 formats.
    pub async fn export_query(&self, req: &QueryExportRequest) -> ZqlResult<ExportArtifact> {
        self.export_query_cancellable(req, CancellationToken::new())
            .await
    }

    /// Export a single read-only parameterized SQL query (`:param` bindings) in any of the 6 formats.
    pub async fn export_query_with_params(
        &self,
        req: &QueryExportRequest,
        params: Option<&HashMap<String, CellValue>>,
    ) -> ZqlResult<ExportArtifact> {
        self.export_bound_query(req, params, CancellationToken::new())
            .await
    }

    pub async fn export_query_cancellable(
        &self,
        req: &QueryExportRequest,
        cancel: CancellationToken,
    ) -> ZqlResult<ExportArtifact> {
        self.export_bound_query(req, None, cancel).await
    }

    pub async fn export_bound_query(
        &self,
        req: &QueryExportRequest,
        params: Option<&HashMap<String, CellValue>>,
        cancel: CancellationToken,
    ) -> ZqlResult<ExportArtifact> {
        let profile = self.store.get_connection(req.connection_id)?;
        let sql_trimmed = req.sql.trim().trim_end_matches(';');
        let (classified, _, stmt_count) = classify_sql_batch(sql_trimmed, profile.db_type);
        if stmt_count != 1 || !classified.readonly_safe {
            return Err(ZqlError::forbidden(
                ErrorCode::ReadonlyQueryRequired,
                OpsMsg::ExportReadonlySingleQueryOnly.text(),
            ));
        }
        ExecutionGuard::check_production(&profile, req.production_confirmation.as_deref())?;

        let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
        let bound = params
            .map(|p| {
                zql_dialects::SqlParameters::bind_for_dialect(
                    sql_trimmed,
                    p,
                    numbered,
                    profile.db_type,
                )
            })
            .transpose()?;
        let (sql, values) = bound.as_ref().map_or((sql_trimmed, &[][..]), |b| {
            (b.sql.as_str(), b.values.as_slice())
        });
        let max_rows = req.max_rows.unwrap_or(10_000).clamp(1, 100_000);
        let actor = req.actor.as_deref().unwrap_or("desktop");
        let started = Instant::now();

        let mut pooled = self.pools.borrow(profile.id).await?;
        self.pools.ensure_current(&profile)?;
        let orig_ns = pooled.select_namespace(req.schema_name.as_deref()).await?;
        let raw_res = pooled
            .session()
            .execute_query(sql, values, max_rows, 120, cancel)
            .await;
        if matches!(
            &raw_res,
            Err(e) if matches!(e.code, ErrorCode::SqlCancelled | ErrorCode::SqlTimeout)
        ) {
            pooled.mark_broken();
        } else {
            pooled.restore_namespace(orig_ns.as_deref()).await;
        }
        let raw = match raw_res {
            Ok(r) => r,
            Err(err) => {
                let sanitized = sanitize_error_for_history(&err.message, params);
                let _ = self.store.insert_sql_history(
                    profile.id,
                    sql_trimmed,
                    "Query",
                    "FAILED",
                    started.elapsed().as_millis() as i64,
                    Some(&sanitized),
                    actor,
                );
                return Err(err);
            }
        };

        let row_count = raw.rows.len();
        let truncated = raw.has_more;
        let cols: Vec<ResultColumn> = raw.columns;
        let rows = raw.rows;
        let format = req.format;
        let opts = ExportOptions {
            csv_bom: req.csv_bom,
            target_table: req.target_table.clone(),
            sheet_name: Some("QueryResult".into()),
        };
        let db_type = profile.db_type;
        let locale = zql_core::i18n::current_locale();
        let bytes = tokio::task::spawn_blocking(move || {
            zql_core::i18n::with_locale(locale, || {
                export_result_with_dialect(format, &cols, &rows, &opts, Some(db_type))
            })
        })
        .await
        .map_err(|e| ZqlError::internal(format!("Export formatting task failed: {e}")))??;

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SQL_EXPORT".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{}", profile.id)),
            detail: Some(format!("format={:?}, rows={}", req.format, row_count)),
            ..Default::default()
        });

        Ok(ExportArtifact {
            file_name: format!("export.{}", req.format.extension()),
            content_type: req.format.content_type().into(),
            row_count,
            truncated,
            row_limit: Some(max_rows),
            bytes,
        })
    }

    /// Stream single read-only SQL query export directly to `destination` via an atomic `.part` file.
    /// When `reject_if_truncated` is `true` and the query exceeds `max_rows` (`raw.has_more`),
    /// returns `truncated: true` immediately WITHOUT creating or overwriting `destination`.
    pub async fn export_query_to_file(
        &self,
        req: &QueryExportRequest,
        destination: &std::path::Path,
        reject_if_truncated: bool,
    ) -> ZqlResult<FileExportSummary> {
        self.export_query_to_file_with_params(
            req,
            None,
            destination,
            reject_if_truncated,
            CancellationToken::new(),
        )
        .await
    }

    pub async fn export_query_to_file_cancellable(
        &self,
        req: &QueryExportRequest,
        destination: &std::path::Path,
        reject_if_truncated: bool,
        cancel: CancellationToken,
    ) -> ZqlResult<FileExportSummary> {
        self.export_query_to_file_with_params(req, None, destination, reject_if_truncated, cancel)
            .await
    }

    /// Parameterized streaming query export supporting `:param` bindings (compatible API for Wave 2B/3).
    pub async fn export_query_to_file_with_params(
        &self,
        req: &QueryExportRequest,
        params: Option<&HashMap<String, CellValue>>,
        destination: &std::path::Path,
        reject_if_truncated: bool,
        cancel: CancellationToken,
    ) -> ZqlResult<FileExportSummary> {
        let profile = self.store.get_connection(req.connection_id)?;
        let sql_trimmed = req.sql.trim().trim_end_matches(';');
        let (classified, _, stmt_count) = classify_sql_batch(sql_trimmed, profile.db_type);
        if stmt_count != 1 || !classified.readonly_safe {
            return Err(ZqlError::forbidden(
                ErrorCode::ReadonlyQueryRequired,
                OpsMsg::ExportReadonlySingleQueryOnly.text(),
            ));
        }
        ExecutionGuard::check_production(&profile, req.production_confirmation.as_deref())?;

        let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
        let bound = params
            .map(|p| {
                zql_dialects::SqlParameters::bind_for_dialect(
                    sql_trimmed,
                    p,
                    numbered,
                    profile.db_type,
                )
            })
            .transpose()?;
        let (sql, values) = bound.as_ref().map_or((sql_trimmed, &[][..]), |b| {
            (b.sql.as_str(), b.values.as_slice())
        });
        let max_rows = req.max_rows.unwrap_or(10_000).clamp(1, 100_000);
        let actor = req.actor.as_deref().unwrap_or("desktop");
        let started = Instant::now();

        let mut pooled = self.pools.borrow(profile.id).await?;
        self.pools.ensure_current(&profile)?;
        let orig_ns = pooled.select_namespace(req.schema_name.as_deref()).await?;
        let opts = ExportOptions {
            csv_bom: req.csv_bom,
            target_table: req.target_table.clone(),
            sheet_name: Some("QueryResult".into()),
        };
        let export_res = stream_query_export_to_file(
            pooled.session().as_ref(),
            sql,
            values,
            max_rows,
            120,
            cancel.clone(),
            destination,
            req.format,
            opts,
            Some(profile.db_type),
            reject_if_truncated,
        )
        .await;
        if matches!(
            &export_res,
            Err(e) if matches!(e.code, ErrorCode::SqlCancelled | ErrorCode::SqlTimeout)
        ) {
            pooled.mark_broken();
        } else {
            pooled.restore_namespace(orig_ns.as_deref()).await;
        }
        let summary = match export_res {
            Ok(s) => s,
            Err(err) => {
                let sanitized = sanitize_error_for_history(&err.message, params);
                let _ = self.store.insert_sql_history(
                    profile.id,
                    sql_trimmed,
                    "Query",
                    "FAILED",
                    started.elapsed().as_millis() as i64,
                    Some(&sanitized),
                    actor,
                );
                return Err(err);
            }
        };

        if reject_if_truncated && summary.truncated {
            return Ok(summary);
        }

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SQL_EXPORT".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{}", profile.id)),
            detail: Some(format!(
                "format={:?}, rows={}",
                req.format, summary.row_count
            )),
            ..Default::default()
        });

        Ok(summary)
    }

    fn verify_locator(
        &self,
        batch: &DataChangeBatch,
        token: &str,
        hmac_key: &[u8; 32],
    ) -> ZqlResult<RowLocatorPayload> {
        let loc = RowLocatorCodec::decode(token, hmac_key)?;
        if loc.connection_id != batch.connection_id
            || !loc.table_name.eq_ignore_ascii_case(&batch.table_name)
            || !same_schema(loc.schema_name.as_deref(), batch.schema_name.as_deref())
        {
            return Err(ZqlError::bad_request(
                OpsMsg::RowLocatorMismatchTargetTable.text(),
            ));
        }
        if loc.keys.is_empty() {
            return Err(ZqlError::bad_request(
                OpsMsg::RowLocatorMissingPrimaryKey.text(),
            ));
        }
        Ok(loc)
    }
}

#[allow(clippy::too_many_arguments)]
async fn stream_query_export_to_file(
    session: &dyn crate::drivers::DbSession,
    sql: &str,
    params: &[CellValue],
    max_rows: usize,
    timeout_secs: u64,
    cancel: CancellationToken,
    destination: &Path,
    format: ExportFormat,
    options: ExportOptions,
    db_type: Option<DbType>,
    reject_if_truncated: bool,
) -> ZqlResult<FileExportSummary> {
    if format == ExportFormat::Sql
        && options
            .target_table
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
    {
        return Err(
            ZqlError::bad_request(zql_core::i18n::CoreMsg::SqlExportTargetRequired.text())
                .with_details(serde_json::json!({ "code": ErrorCode::SqlExportTargetRequired })),
        );
    }

    let (batch_tx, mut batch_rx) = tokio::sync::mpsc::channel::<QueryBatch>(4);
    let (finish_tx, finish_rx) = tokio::sync::oneshot::channel::<Result<Vec<ResultColumn>, ()>>();

    let dest_owned = destination.to_path_buf();
    let locale = zql_core::i18n::current_locale();
    let writer_handle = tokio::task::spawn_blocking(move || -> ZqlResult<u64> {
        zql_core::i18n::with_locale(locale, || {
            let parent = dest_owned.parent().unwrap_or_else(|| Path::new("."));
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    ZqlError::internal(crate::i18n::ops::format_export_create_dir_failed(e))
                })?;
            }
            let stem = dest_owned
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("export");
            let seq = STREAM_EXPORT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let part_path =
                parent.join(format!(".{stem}.{}.{nanos}.{seq}.part", std::process::id()));

            let outcome = (|| -> ZqlResult<Option<u64>> {
                let file = std::fs::File::create(&part_path).map_err(|e| {
                    ZqlError::internal(crate::i18n::ops::format_export_create_tmp_failed(e))
                })?;
                let mut sink = StreamingExportSink::new(
                    BufWriter::with_capacity(EXPORT_WRITER_BUF_BYTES, file),
                    format,
                    options,
                    db_type,
                );
                while let Some(batch) = batch_rx.blocking_recv() {
                    sink.write_batch(&batch.columns, &batch.rows)?;
                }
                let final_cols = match finish_rx.blocking_recv() {
                    Ok(Ok(cols)) => cols,
                    _ => return Ok(None),
                };
                let mut buf_writer = sink.finish(&final_cols)?;
                buf_writer.flush().map_err(|e| {
                    ZqlError::internal(crate::i18n::ops::format_export_flush_failed(e))
                })?;
                let file = buf_writer.into_inner().map_err(|e| {
                    ZqlError::internal(crate::i18n::ops::format_export_finalize_tmp_failed(e))
                })?;
                let len = file.metadata().map(|m| m.len()).unwrap_or(0);
                drop(file);
                std::fs::rename(&part_path, &dest_owned).map_err(|e| {
                    ZqlError::internal(crate::i18n::ops::format_export_rename_failed(e))
                })?;
                Ok(Some(len))
            })();

            match outcome {
                Ok(Some(len)) => Ok(len),
                Ok(None) => {
                    let _ = std::fs::remove_file(&part_path);
                    Ok(0)
                }
                Err(err) => {
                    let _ = std::fs::remove_file(&part_path);
                    Err(err)
                }
            }
        })
    });

    let query_res = session
        .query_batches(
            sql,
            params,
            max_rows,
            EXPORT_STREAM_BATCH_SIZE,
            timeout_secs,
            cancel.clone(),
            batch_tx,
        )
        .await;

    let summary = match query_res {
        Ok(s) => s,
        Err(err) => {
            let _ = finish_tx.send(Err(()));
            let _ = writer_handle.await;
            return Err(err);
        }
    };

    if cancel.is_cancelled() {
        let _ = finish_tx.send(Err(()));
        let _ = writer_handle.await;
        return Err(ZqlError::new(
            409,
            ErrorCode::SqlCancelled,
            OpsMsg::ExportCancelled.text(),
        ));
    }

    if reject_if_truncated && summary.has_more {
        let _ = finish_tx.send(Err(()));
        let _ = writer_handle.await;
        return Ok(FileExportSummary {
            row_count: summary.total_rows as usize,
            byte_len: 0,
            truncated: true,
            row_limit: Some(max_rows),
        });
    }

    let _ = finish_tx.send(Ok(summary.columns));
    let byte_len = writer_handle
        .await
        .map_err(|e| ZqlError::internal(format!("Export file task failed: {e}")))??;

    Ok(FileExportSummary {
        row_count: summary.total_rows as usize,
        byte_len,
        truncated: summary.has_more,
        row_limit: Some(max_rows),
    })
}

enum StreamingExportState {
    Uninitialized {
        writer: Option<BufWriter<std::fs::File>>,
    },
    Csv {
        writer: BufWriter<std::fs::File>,
        col_count: usize,
        line: String,
    },
    Json {
        writer: BufWriter<std::fs::File>,
        key_literals: Vec<String>,
        row_buf: Vec<u8>,
        wrote_any_row: bool,
    },
    Sql {
        writer: BufWriter<std::fs::File>,
        table: String,
        col_list: String,
        col_count: usize,
        line: String,
    },
    Xml {
        writer: BufWriter<std::fs::File>,
        tags: Vec<String>,
        columns: Vec<ResultColumn>,
        line: String,
    },
    Markdown {
        writer: BufWriter<std::fs::File>,
        col_count: usize,
        line: String,
    },
    Xlsx {
        xlsx: Box<XlsxStreamWriter<BufWriter<std::fs::File>>>,
    },
}

struct StreamingExportSink {
    format: ExportFormat,
    options: ExportOptions,
    db_type: Option<DbType>,
    state: StreamingExportState,
}

impl StreamingExportSink {
    fn new(
        writer: BufWriter<std::fs::File>,
        format: ExportFormat,
        options: ExportOptions,
        db_type: Option<DbType>,
    ) -> Self {
        Self {
            format,
            options,
            db_type,
            state: StreamingExportState::Uninitialized {
                writer: Some(writer),
            },
        }
    }

    fn map_io(e: std::io::Error) -> ZqlError {
        ZqlError::internal(crate::i18n::ops::format_export_write_data_failed(e))
    }

    fn ensure_init(
        &mut self,
        columns: &[ResultColumn],
        sample_rows: &[Vec<CellValue>],
    ) -> ZqlResult<()> {
        if !matches!(self.state, StreamingExportState::Uninitialized { .. }) {
            return Ok(());
        }
        let mut writer = match &mut self.state {
            StreamingExportState::Uninitialized { writer } => writer.take().expect("writer"),
            _ => unreachable!(),
        };
        self.state = match self.format {
            ExportFormat::Csv => {
                if self.options.csv_bom {
                    writer
                        .write_all(&[0xEF, 0xBB, 0xBF])
                        .map_err(Self::map_io)?;
                }
                let mut line = String::with_capacity(256);
                for (i, col) in columns.iter().enumerate() {
                    if i > 0 {
                        line.push(',');
                    }
                    push_stream_csv_cell(&mut line, &col.label);
                }
                line.push_str("\r\n");
                writer.write_all(line.as_bytes()).map_err(Self::map_io)?;
                StreamingExportState::Csv {
                    writer,
                    col_count: columns.len(),
                    line,
                }
            }
            ExportFormat::Json => {
                let keys = stream_unique_json_keys(columns);
                let mut key_literals = Vec::with_capacity(keys.len());
                for key in &keys {
                    let encoded = serde_json::to_string(key).map_err(|e| {
                        ZqlError::internal(crate::i18n::ops::format_export_json_key_failed(e))
                    })?;
                    key_literals.push(encoded);
                }
                StreamingExportState::Json {
                    writer,
                    key_literals,
                    row_buf: Vec::with_capacity(256),
                    wrote_any_row: false,
                }
            }
            ExportFormat::Sql => {
                let table = self
                    .options
                    .target_table
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        ZqlError::bad_request(
                            zql_core::i18n::CoreMsg::SqlExportTargetRequired.text(),
                        )
                        .with_details(
                            serde_json::json!({ "code": ErrorCode::SqlExportTargetRequired }),
                        )
                    })?
                    .to_string();
                let col_list = columns
                    .iter()
                    .map(|c| stream_quote_ident(self.db_type, &c.label))
                    .collect::<Vec<_>>()
                    .join(", ");
                StreamingExportState::Sql {
                    writer,
                    table,
                    col_list,
                    col_count: columns.len(),
                    line: String::with_capacity(256),
                }
            }
            ExportFormat::Xml => {
                writer
                    .write_all(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rows>\n")
                    .map_err(Self::map_io)?;
                let tags = unique_xml_tags(columns);
                StreamingExportState::Xml {
                    writer,
                    tags,
                    columns: columns.to_vec(),
                    line: String::with_capacity(256),
                }
            }
            ExportFormat::Markdown => {
                let mut line = String::with_capacity(256);
                if !columns.is_empty() {
                    line.push('|');
                    for c in columns {
                        line.push(' ');
                        line.push_str(&stream_escape_md(&c.label));
                        line.push_str(" |");
                    }
                    line.push('\n');
                    line.push('|');
                    for (idx, col) in columns.iter().enumerate() {
                        if stream_is_numeric_column(col, idx, sample_rows) {
                            line.push_str(" ---: |");
                        } else {
                            line.push_str(" --- |");
                        }
                    }
                    line.push('\n');
                    writer.write_all(line.as_bytes()).map_err(Self::map_io)?;
                }
                StreamingExportState::Markdown {
                    writer,
                    col_count: columns.len(),
                    line,
                }
            }
            ExportFormat::Xlsx => {
                let sheet = self.options.sheet_name.as_deref().unwrap_or("Result");
                let xlsx = Box::new(XlsxStreamWriter::new(writer, sheet, columns)?);
                StreamingExportState::Xlsx { xlsx }
            }
        };
        Ok(())
    }

    fn write_batch(&mut self, columns: &[ResultColumn], rows: &[Vec<CellValue>]) -> ZqlResult<()> {
        self.ensure_init(columns, rows)?;
        let db_type = self.db_type;
        match &mut self.state {
            StreamingExportState::Uninitialized { .. } => unreachable!(),
            StreamingExportState::Csv {
                writer,
                col_count,
                line,
            } => {
                for row in rows {
                    line.clear();
                    for i in 0..*col_count {
                        if i > 0 {
                            line.push(',');
                        }
                        if let Some(cell) = row.get(i)
                            && !cell.is_null()
                        {
                            push_stream_csv_cell(line, &cell.as_display_string());
                        }
                    }
                    line.push_str("\r\n");
                    writer.write_all(line.as_bytes()).map_err(Self::map_io)?;
                }
            }
            StreamingExportState::Json {
                writer,
                key_literals,
                row_buf,
                wrote_any_row,
            } => {
                let map_json_io = |e: std::io::Error| {
                    ZqlError::internal(crate::i18n::ops::format_export_json_write_failed(e))
                };
                for row in rows {
                    if !*wrote_any_row {
                        writer.write_all(b"[\n").map_err(map_json_io)?;
                    }
                    row_buf.clear();
                    if *wrote_any_row {
                        row_buf.extend_from_slice(b",\n");
                    }
                    *wrote_any_row = true;
                    if key_literals.is_empty() {
                        row_buf.extend_from_slice(b"  {}");
                    } else {
                        row_buf.extend_from_slice(b"  {\n");
                        for (col_idx, key_lit) in key_literals.iter().enumerate() {
                            if col_idx > 0 {
                                row_buf.extend_from_slice(b",\n");
                            }
                            row_buf.extend_from_slice(b"    ");
                            row_buf.extend_from_slice(key_lit.as_bytes());
                            row_buf.extend_from_slice(b": ");
                            match row.get(col_idx).unwrap_or(&CellValue::Null) {
                                CellValue::Null => row_buf.extend_from_slice(b"null"),
                                CellValue::Bool(true) => row_buf.extend_from_slice(b"true"),
                                CellValue::Bool(false) => row_buf.extend_from_slice(b"false"),
                                CellValue::Int(n) => {
                                    serde_json::to_writer(&mut *row_buf, n).map_err(|e| {
                                        ZqlError::internal(
                                            crate::i18n::ops::format_export_json_num_failed(e),
                                        )
                                    })?;
                                }
                                CellValue::Float(f) => {
                                    if let Some(num) = serde_json::Number::from_f64(*f) {
                                        serde_json::to_writer(&mut *row_buf, &num).map_err(
                                            |e| {
                                                ZqlError::internal(
                                                    crate::i18n::ops::format_export_json_float_failed(e),
                                                )
                                            },
                                        )?;
                                    } else {
                                        serde_json::to_writer(&mut *row_buf, &f.to_string())
                                            .map_err(|e| {
                                                ZqlError::internal(
                                                    crate::i18n::ops::format_export_json_float_failed(e),
                                                )
                                            })?;
                                    }
                                }
                                CellValue::String(s) => {
                                    serde_json::to_writer(&mut *row_buf, s).map_err(|e| {
                                        ZqlError::internal(
                                            crate::i18n::ops::format_export_json_str_failed(e),
                                        )
                                    })?;
                                }
                            }
                        }
                        row_buf.extend_from_slice(b"\n  }");
                    }
                    writer.write_all(row_buf).map_err(map_json_io)?;
                }
            }
            StreamingExportState::Sql {
                writer,
                table,
                col_list,
                col_count,
                line,
            } => {
                for row in rows {
                    line.clear();
                    line.push_str("INSERT INTO ");
                    line.push_str(table);
                    line.push_str(" (");
                    line.push_str(col_list);
                    line.push_str(") VALUES (");
                    for i in 0..*col_count {
                        if i > 0 {
                            line.push_str(", ");
                        }
                        let cell = row.get(i).unwrap_or(&CellValue::Null);
                        line.push_str(&stream_sql_literal(db_type, cell));
                    }
                    line.push_str(");\n");
                    writer.write_all(line.as_bytes()).map_err(Self::map_io)?;
                }
            }
            StreamingExportState::Xml {
                writer,
                tags,
                columns,
                line,
            } => {
                for row in rows {
                    line.clear();
                    write_xml_row_into(line, tags, columns, row);
                    writer.write_all(line.as_bytes()).map_err(Self::map_io)?;
                }
            }
            StreamingExportState::Markdown {
                writer,
                col_count,
                line,
            } => {
                if *col_count == 0 {
                    return Ok(());
                }
                for row in rows {
                    line.clear();
                    line.push('|');
                    for i in 0..*col_count {
                        line.push(' ');
                        match row.get(i).unwrap_or(&CellValue::Null) {
                            CellValue::Null => line.push_str("NULL"),
                            v => line.push_str(&stream_escape_md(&v.as_display_string())),
                        }
                        line.push_str(" |");
                    }
                    line.push('\n');
                    writer.write_all(line.as_bytes()).map_err(Self::map_io)?;
                }
            }
            StreamingExportState::Xlsx { xlsx } => {
                xlsx.write_batch(rows)?;
            }
        }
        Ok(())
    }

    fn finish(mut self, final_columns: &[ResultColumn]) -> ZqlResult<BufWriter<std::fs::File>> {
        self.ensure_init(final_columns, &[])?;
        match self.state {
            StreamingExportState::Uninitialized { .. } => unreachable!(),
            StreamingExportState::Csv { writer, .. }
            | StreamingExportState::Sql { writer, .. }
            | StreamingExportState::Markdown { writer, .. } => Ok(writer),
            StreamingExportState::Json {
                mut writer,
                wrote_any_row,
                ..
            } => {
                let tail: &[u8] = if wrote_any_row { b"\n]" } else { b"[]" };
                writer.write_all(tail).map_err(|e| {
                    ZqlError::internal(crate::i18n::ops::format_export_json_write_failed(e))
                })?;
                Ok(writer)
            }
            StreamingExportState::Xml { mut writer, .. } => {
                writer.write_all(b"</rows>\n").map_err(Self::map_io)?;
                Ok(writer)
            }
            StreamingExportState::Xlsx { xlsx } => xlsx.finish(),
        }
    }
}

fn push_stream_csv_cell(out: &mut String, text: &str) {
    if text.contains([',', '"', '\r', '\n']) {
        out.push('"');
        for ch in text.chars() {
            if ch == '"' {
                out.push('"');
            }
            out.push(ch);
        }
        out.push('"');
    } else {
        out.push_str(text);
    }
}

fn stream_unique_json_keys(columns: &[ResultColumn]) -> Vec<String> {
    let raw_names: Vec<String> = columns
        .iter()
        .enumerate()
        .map(|(idx, col)| {
            let trimmed = col.label.trim();
            if trimmed.is_empty() {
                format!("col_{}", idx + 1)
            } else {
                col.label.clone()
            }
        })
        .collect();
    let all_originals: HashSet<&str> = raw_names.iter().map(String::as_str).collect();
    let mut used: HashSet<String> = HashSet::with_capacity(columns.len());
    let mut keys = Vec::with_capacity(columns.len());
    for base in &raw_names {
        if used.insert(base.clone()) {
            keys.push(base.clone());
        } else {
            let mut suffix = 2usize;
            loop {
                let candidate = format!("{base}_{suffix}");
                if !used.contains(&candidate) && !all_originals.contains(candidate.as_str()) {
                    used.insert(candidate.clone());
                    keys.push(candidate);
                    break;
                }
                suffix += 1;
            }
        }
    }
    keys
}

fn stream_quote_ident(db_type: Option<DbType>, ident: &str) -> String {
    match db_type {
        Some(DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql | DbType::ClickHouse) => {
            format!("`{}`", ident.replace('`', "``"))
        }
        Some(DbType::SqlServer) => format!("[{}]", ident.replace(']', "]]")),
        _ => format!("\"{}\"", ident.replace('"', "\"\"")),
    }
}

fn stream_sql_literal(db_type: Option<DbType>, val: &CellValue) -> String {
    match val {
        CellValue::Null => "NULL".into(),
        CellValue::Bool(b) => {
            if db_type == Some(DbType::PostgreSql) {
                if *b { "TRUE" } else { "FALSE" }.into()
            } else if *b {
                "1".into()
            } else {
                "0".into()
            }
        }
        CellValue::Int(n) => n.to_string(),
        CellValue::Float(f) if f.is_finite() => f.to_string(),
        CellValue::Float(f) => format!("'{}'", f.to_string().replace('\'', "''")),
        CellValue::String(s) => match db_type {
            Some(db) if db.is_mysql_compatible() || db == DbType::ClickHouse => {
                format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''"))
            }
            Some(DbType::SqlServer) if !s.is_ascii() => {
                format!("N'{}'", s.replace('\'', "''"))
            }
            _ => format!("'{}'", s.replace('\'', "''")),
        },
    }
}

fn stream_escape_md(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace('\r', "")
        .replace('\n', "<br/>")
}

fn stream_is_numeric_column(col: &ResultColumn, col_idx: usize, rows: &[Vec<CellValue>]) -> bool {
    if let Some(type_name) = col.type_name.as_deref() {
        let base = type_name
            .trim()
            .split(['(', ' '])
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();
        if matches!(
            base.as_str(),
            "INT"
                | "INTEGER"
                | "BIGINT"
                | "SMALLINT"
                | "TINYINT"
                | "MEDIUMINT"
                | "INT2"
                | "INT4"
                | "INT8"
                | "INT16"
                | "INT32"
                | "INT64"
                | "INT128"
                | "UINT8"
                | "UINT16"
                | "UINT32"
                | "UINT64"
                | "SERIAL"
                | "BIGSERIAL"
                | "SMALLSERIAL"
                | "FLOAT"
                | "FLOAT4"
                | "FLOAT8"
                | "FLOAT32"
                | "FLOAT64"
                | "DOUBLE"
                | "REAL"
                | "DECIMAL"
                | "NUMERIC"
                | "NUMBER"
                | "MONEY"
                | "SMALLMONEY"
                | "BINARY_FLOAT"
                | "BINARY_DOUBLE"
        ) {
            return true;
        }
    }
    let mut saw_value = false;
    for row in rows {
        match row.get(col_idx) {
            None | Some(CellValue::Null) => {}
            Some(CellValue::Int(_)) | Some(CellValue::Float(_)) => saw_value = true,
            _ => return false,
        }
    }
    saw_value
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ColumnFilterKind {
    Integer,
    Float,
    Decimal,
    Boolean,
    Date,
    DateTime,
    Text,
    Unknown,
}

pub(crate) fn classify_column_filter_kind(type_name: &str) -> ColumnFilterKind {
    let lower = type_name.trim().to_ascii_lowercase();
    let base = lower.split(['(', ' ']).next().unwrap_or("").trim();
    match base {
        "int" | "integer" | "bigint" | "smallint" | "tinyint" | "mediumint" | "int2" | "int4"
        | "int8" | "serial" | "bigserial" | "smallserial" | "uint8" | "uint16" | "uint32"
        | "uint64" | "int16" | "int32" | "int64" | "year" => ColumnFilterKind::Integer,
        "float" | "double" | "real" | "float4" | "float8" | "float32" | "float64"
        | "binary_float" | "binary_double" => ColumnFilterKind::Float,
        "decimal" | "numeric" | "dec" | "money" | "smallmoney" => ColumnFilterKind::Decimal,
        "number" => {
            // Oracle NUMBER(p,0) is integer; NUMBER(p,s) or bare NUMBER is decimal
            if let Some(inner) = lower
                .split_once('(')
                .and_then(|(_, r)| r.split_once(')'))
                .map(|(i, _)| i)
                && let Some((_, scale)) = inner.split_once(',')
                && scale.trim() == "0"
            {
                return ColumnFilterKind::Integer;
            }
            ColumnFilterKind::Decimal
        }
        "bool" | "boolean" => ColumnFilterKind::Boolean,
        "bit" => {
            if lower.contains("(1)") || lower == "bit" {
                ColumnFilterKind::Boolean
            } else {
                ColumnFilterKind::Unknown
            }
        }
        "date" => ColumnFilterKind::Date,
        "timestamp" | "timestamptz" | "datetime" | "datetime2" | "smalldatetime"
        | "datetimeoffset" | "time" | "timetz" => ColumnFilterKind::DateTime,
        "char" | "varchar" | "varchar2" | "nvarchar" | "nvarchar2" | "nchar" | "text" | "clob"
        | "nclob" | "tinytext" | "mediumtext" | "longtext" | "string" | "character" | "bpchar"
        | "uuid" | "uniqueidentifier" | "enum" | "set" => ColumnFilterKind::Text,
        _ => ColumnFilterKind::Unknown,
    }
}

pub fn is_non_editable_binary_type(type_name: &str) -> bool {
    let lower = type_name.trim().to_ascii_lowercase();
    let base = lower.split(['(', ' ']).next().unwrap_or("").trim();
    matches!(
        base,
        "blob"
            | "tinyblob"
            | "mediumblob"
            | "longblob"
            | "binary"
            | "varbinary"
            | "bytea"
            | "raw"
            | "image"
            | "bfile"
            | "rowversion"
    ) || lower.starts_with("long raw")
}

/// Returns `true` when column metadata indicates a computed / generated column (VIRTUAL or STORED)
/// that cannot be directly inserted or updated. Explicitly excludes `IDENTITY` and MySQL 8
/// `DEFAULT_GENERATED` columns which are normal editable columns.
pub fn is_generated_column(col: &ColumnInfo) -> bool {
    let Some(extra) = col.extra.as_deref() else {
        return false;
    };
    let upper = extra.trim().to_ascii_uppercase();
    if upper.contains("IDENTITY") {
        return false;
    }
    upper.contains("VIRTUAL GENERATED")
        || upper.contains("STORED GENERATED")
        || upper.contains("PERSISTENT GENERATED")
        || upper.contains("GENERATED ALWAYS AS STORED")
        || upper.contains("GENERATED ALWAYS AS VIRTUAL")
        || upper == "VIRTUAL"
        || upper == "STORED"
        || upper.contains("COMPUTED")
}

fn validate_change_batch(batch: &DataChangeBatch, columns: &[ColumnInfo]) -> ZqlResult<()> {
    let total_changes = batch.inserts.len() + batch.updates.len() + batch.deletes.len();
    if total_changes > MAX_DATA_COMMIT_CHANGES {
        return Err(ZqlError::bad_request(format_commit_changes_exceeded(
            total_changes,
            MAX_DATA_COMMIT_CHANGES,
        )));
    }
    if columns.is_empty() {
        return Ok(());
    }
    let col_map: HashMap<String, &ColumnInfo> = columns
        .iter()
        .map(|c| (c.name.to_ascii_lowercase(), c))
        .collect();

    let check_col = |col_name: &str, val: &CellValue, op: OpsMsg| -> ZqlResult<()> {
        let Some(meta) = col_map.get(&col_name.to_ascii_lowercase()) else {
            return Err(ZqlError::bad_request(format_unknown_column_in_change(
                op, col_name,
            )));
        };
        if is_generated_column(meta) {
            return Err(ZqlError::bad_request(
                crate::i18n::sql::format_generated_column_not_editable(&meta.name),
            ));
        }
        if is_non_editable_binary_type(&meta.type_name) && !val.is_null() {
            return Err(ZqlError::bad_request(format_binary_column_not_editable(
                &meta.name,
                &meta.type_name,
            )));
        }
        // Reject writing empty string `""` into non-character columns (P-02)
        if matches!(val, CellValue::String(s) if s.is_empty()) {
            let kind = classify_column_filter_kind(&meta.type_name);
            if matches!(
                kind,
                ColumnFilterKind::Integer
                    | ColumnFilterKind::Float
                    | ColumnFilterKind::Decimal
                    | ColumnFilterKind::Boolean
                    | ColumnFilterKind::Date
                    | ColumnFilterKind::DateTime
            ) {
                return Err(ZqlError::bad_request(format_empty_string_non_char_column(
                    &meta.name,
                    &meta.type_name,
                )));
            }
        }
        Ok(())
    };

    for ins in &batch.inserts {
        for (col, val) in ins {
            check_col(col, val, OpsMsg::OpInsertRow)?;
        }
    }
    for upd in &batch.updates {
        for (col, val) in &upd.updates {
            check_col(col, val, OpsMsg::OpUpdateRow)?;
        }
    }
    Ok(())
}

fn is_valid_decimal_literal(s: &str) -> bool {
    let body = s
        .strip_prefix('+')
        .or_else(|| s.strip_prefix('-'))
        .unwrap_or(s);
    if body.is_empty() {
        return false;
    }
    let (mantissa, exp) = match body.find(['e', 'E']) {
        Some(pos) => (&body[..pos], Some(&body[pos + 1..])),
        None => (body, None),
    };
    let (int_part, frac_part) = match mantissa.split_once('.') {
        Some((a, b)) => (a, b),
        None => (mantissa, ""),
    };
    if (int_part.is_empty() && frac_part.is_empty())
        || !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return false;
    }
    if let Some(e) = exp {
        let e_digits = e
            .strip_prefix('+')
            .or_else(|| e.strip_prefix('-'))
            .unwrap_or(e);
        if e_digits.is_empty() || !e_digits.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    true
}

fn parse_typed_filter_value(
    col_name: &str,
    kind: ColumnFilterKind,
    raw: &str,
    numbered_pg: bool,
) -> ZqlResult<Option<CellValue>> {
    let trimmed = raw.trim();
    match kind {
        ColumnFilterKind::Integer => {
            let n = trimmed
                .parse::<i64>()
                .map_err(|_| ZqlError::bad_request(format_filter_parse_integer(col_name, raw)))?;
            Ok(Some(CellValue::Int(n)))
        }
        ColumnFilterKind::Float => {
            let f = trimmed
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or_else(|| ZqlError::bad_request(format_filter_parse_float(col_name, raw)))?;
            Ok(Some(CellValue::Float(f)))
        }
        ColumnFilterKind::Decimal => {
            if !is_valid_decimal_literal(trimmed) {
                return Err(ZqlError::bad_request(format_filter_parse_decimal(
                    col_name, raw,
                )));
            }
            if numbered_pg {
                // PostgreSQL driver's `adapt_pg_param` encodes `CellValue::String` directly as exact `PgNumeric`
                Ok(Some(CellValue::from(trimmed)))
            } else if !trimmed.contains(['.', 'e', 'E'])
                && let Ok(n) = trimmed.parse::<i64>()
            {
                Ok(Some(CellValue::Int(n)))
            } else {
                // Preserve full arbitrary-precision decimal text instead of lossy `f64` conversion (P2-15)
                Ok(Some(CellValue::from(trimmed)))
            }
        }
        ColumnFilterKind::Boolean => match trimmed.to_ascii_lowercase().as_str() {
            "true" | "t" | "1" | "yes" | "on" => Ok(Some(CellValue::Bool(true))),
            "false" | "f" | "0" | "no" | "off" => Ok(Some(CellValue::Bool(false))),
            _ => Err(ZqlError::bad_request(format_filter_parse_boolean(
                col_name, raw,
            ))),
        },
        ColumnFilterKind::Date | ColumnFilterKind::DateTime => {
            if trimmed.is_empty() {
                return Ok(None);
            }
            Ok(Some(CellValue::from(trimmed)))
        }
        ColumnFilterKind::Text => Ok(Some(CellValue::from(raw))),
        ColumnFilterKind::Unknown => Ok(None),
    }
}

/// Build typed table browse/export SQL with `WHERE` and `ORDER BY` using real column metadata,
/// avoiding `CAST AS TEXT` on numeric/date/boolean columns so comparisons (`9 < 100`) and B-tree indexes work properly.
pub(crate) fn build_typed_table_pushdown(
    dialect: &dyn zql_dialects::DatabaseDialect,
    base_sql: &str,
    query: &TableQuery,
    columns: &[ColumnInfo],
    numbered_placeholders: bool,
    param_offset: usize,
) -> ZqlResult<(String, Vec<CellValue>)> {
    if query.filters.is_empty() {
        let pushed = SqlResultPushdown::wrap_with_offset(
            dialect,
            base_sql,
            query,
            numbered_placeholders,
            param_offset,
        )?;
        let binds = pushed
            .bind_values
            .into_iter()
            .map(CellValue::from)
            .collect();
        return Ok((pushed.sql, binds));
    }

    let clean_base = base_sql.trim().trim_end_matches(';').trim_end();
    let source = dialect.result_pushdown_source(clean_base);
    let mut sql = format!("SELECT * FROM ({source}) zql_view");
    let mut binds: Vec<CellValue> = Vec::new();
    let empty_is_null = dialect.db_type().is_oracle_family();
    let db_type = dialect.db_type();
    let (_, like_escape_clause) = SqlResultPushdown::like_escape_clause(db_type);

    let col_kinds: HashMap<String, ColumnFilterKind> = columns
        .iter()
        .map(|c| {
            (
                c.name.to_ascii_lowercase(),
                classify_column_filter_kind(&c.type_name),
            )
        })
        .collect();

    let next_placeholder = |binds: &mut Vec<CellValue>, val: CellValue| -> String {
        binds.push(val);
        if numbered_placeholders {
            format!("${}", param_offset + binds.len())
        } else {
            "?".into()
        }
    };

    let mut clauses = Vec::with_capacity(query.filters.len());
    for rule in &query.filters {
        let col_q = dialect.quote_identifier(&rule.column);
        let text_expr = SqlResultPushdown::text_expression(dialect, &col_q);
        let lower_expr = format!("LOWER({text_expr})");
        let val = rule.value.as_deref().unwrap_or("");
        let kind = col_kinds
            .get(&rule.column.to_ascii_lowercase())
            .copied()
            .unwrap_or(ColumnFilterKind::Unknown);
        let is_strict_non_text = matches!(
            kind,
            ColumnFilterKind::Integer
                | ColumnFilterKind::Float
                | ColumnFilterKind::Decimal
                | ColumnFilterKind::Boolean
                | ColumnFilterKind::Date
                | ColumnFilterKind::DateTime
        );

        let clause = match rule.operator {
            FilterOperator::IsNull => {
                if empty_is_null || is_strict_non_text {
                    format!("{col_q} IS NULL")
                } else {
                    format!("({col_q} IS NULL OR {text_expr} = '')")
                }
            }
            FilterOperator::IsNotNull => {
                if empty_is_null || is_strict_non_text {
                    format!("{col_q} IS NOT NULL")
                } else {
                    format!("({col_q} IS NOT NULL AND {text_expr} <> '')")
                }
            }
            FilterOperator::Contains => {
                let pat = format!(
                    "%{}%",
                    SqlResultPushdown::escape_like_value_for(db_type, &val.to_lowercase())
                );
                let p = next_placeholder(&mut binds, CellValue::from(pat));
                format!("{lower_expr} LIKE {p}{like_escape_clause}")
            }
            FilterOperator::NotContains => {
                let pat = format!(
                    "%{}%",
                    SqlResultPushdown::escape_like_value_for(db_type, &val.to_lowercase())
                );
                let p = next_placeholder(&mut binds, CellValue::from(pat));
                format!("({col_q} IS NULL OR {lower_expr} NOT LIKE {p}{like_escape_clause})")
            }
            FilterOperator::StartsWith => {
                let pat = format!(
                    "{}%",
                    SqlResultPushdown::escape_like_value_for(db_type, &val.to_lowercase())
                );
                let p = next_placeholder(&mut binds, CellValue::from(pat));
                format!("{lower_expr} LIKE {p}{like_escape_clause}")
            }
            FilterOperator::EndsWith => {
                let pat = format!(
                    "%{}",
                    SqlResultPushdown::escape_like_value_for(db_type, &val.to_lowercase())
                );
                let p = next_placeholder(&mut binds, CellValue::from(pat));
                format!("{lower_expr} LIKE {p}{like_escape_clause}")
            }
            FilterOperator::Eq => {
                if let Some(typed) =
                    parse_typed_filter_value(&rule.column, kind, val, numbered_placeholders)?
                {
                    let p = next_placeholder(&mut binds, typed);
                    format!("{col_q} = {p}")
                } else {
                    let p = next_placeholder(&mut binds, CellValue::from(val));
                    format!("{text_expr} = {p}")
                }
            }
            FilterOperator::Ne => {
                if let Some(typed) =
                    parse_typed_filter_value(&rule.column, kind, val, numbered_placeholders)?
                {
                    let p = next_placeholder(&mut binds, typed);
                    format!("({col_q} IS NULL OR {col_q} <> {p})")
                } else {
                    let p = next_placeholder(&mut binds, CellValue::from(val));
                    format!("({col_q} IS NULL OR {text_expr} <> {p})")
                }
            }
            FilterOperator::Gt => {
                if let Some(typed) =
                    parse_typed_filter_value(&rule.column, kind, val, numbered_placeholders)?
                {
                    let p = next_placeholder(&mut binds, typed);
                    format!("{col_q} > {p}")
                } else {
                    let p = next_placeholder(&mut binds, CellValue::from(val));
                    format!("{text_expr} > {p}")
                }
            }
            FilterOperator::Gte => {
                if let Some(typed) =
                    parse_typed_filter_value(&rule.column, kind, val, numbered_placeholders)?
                {
                    let p = next_placeholder(&mut binds, typed);
                    format!("{col_q} >= {p}")
                } else {
                    let p = next_placeholder(&mut binds, CellValue::from(val));
                    format!("{text_expr} >= {p}")
                }
            }
            FilterOperator::Lt => {
                if let Some(typed) =
                    parse_typed_filter_value(&rule.column, kind, val, numbered_placeholders)?
                {
                    let p = next_placeholder(&mut binds, typed);
                    format!("{col_q} < {p}")
                } else {
                    let p = next_placeholder(&mut binds, CellValue::from(val));
                    format!("{text_expr} < {p}")
                }
            }
            FilterOperator::Lte => {
                if let Some(typed) =
                    parse_typed_filter_value(&rule.column, kind, val, numbered_placeholders)?
                {
                    let p = next_placeholder(&mut binds, typed);
                    format!("{col_q} <= {p}")
                } else {
                    let p = next_placeholder(&mut binds, CellValue::from(val));
                    format!("{text_expr} <= {p}")
                }
            }
            FilterOperator::Between => {
                let v2 = rule.second_value.as_deref().ok_or_else(|| {
                    ZqlError::bad_request(format_filter_between_bounds(&rule.column))
                })?;
                let t1 = parse_typed_filter_value(&rule.column, kind, val, numbered_placeholders)?;
                let t2 = parse_typed_filter_value(&rule.column, kind, v2, numbered_placeholders)?;
                match (t1, t2) {
                    (Some(b1), Some(b2)) => {
                        let p1 = next_placeholder(&mut binds, b1);
                        let p2 = next_placeholder(&mut binds, b2);
                        format!("{col_q} BETWEEN {p1} AND {p2}")
                    }
                    _ => {
                        let p1 = next_placeholder(&mut binds, CellValue::from(val));
                        let p2 = next_placeholder(&mut binds, CellValue::from(v2));
                        format!("{text_expr} BETWEEN {p1} AND {p2}")
                    }
                }
            }
            FilterOperator::In => {
                let items: Vec<&str> = if !rule.values.is_empty() {
                    rule.values.iter().map(String::as_str).collect()
                } else {
                    val.split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .collect()
                };
                if items.is_empty() {
                    return Err(ZqlError::bad_request(format_filter_in_requires_value(
                        &rule.column,
                    )));
                }
                let mut typed_items = Vec::with_capacity(items.len());
                let mut all_typed = true;
                for item in &items {
                    match parse_typed_filter_value(&rule.column, kind, item, numbered_placeholders)?
                    {
                        Some(tv) => typed_items.push(tv),
                        None => {
                            all_typed = false;
                            break;
                        }
                    }
                }
                if all_typed {
                    let mut ps = Vec::with_capacity(typed_items.len());
                    for tv in typed_items {
                        ps.push(next_placeholder(&mut binds, tv));
                    }
                    format!("{col_q} IN ({})", ps.join(", "))
                } else {
                    let mut ps = Vec::with_capacity(items.len());
                    for item in items {
                        ps.push(next_placeholder(&mut binds, CellValue::from(item)));
                    }
                    format!("{text_expr} IN ({})", ps.join(", "))
                }
            }
        };
        clauses.push(clause);
    }

    let joiner = match query.filter_logic {
        FilterLogic::And => " AND ",
        FilterLogic::Or => " OR ",
    };
    sql.push_str(" WHERE ");
    sql.push_str(&clauses.join(joiner));

    if !query.sorts.is_empty() {
        let parts: Vec<String> = query
            .sorts
            .iter()
            .map(|s| {
                let dir = match s.direction {
                    SortDirection::Asc => "ASC",
                    SortDirection::Desc => "DESC",
                };
                format!("{} {dir}", dialect.quote_identifier(&s.column))
            })
            .collect();
        sql.push_str(" ORDER BY ");
        sql.push_str(&parts.join(", "));
    }

    Ok((sql, binds))
}

fn same_schema(left: Option<&str>, right: Option<&str>) -> bool {
    fn norm(s: Option<&str>) -> Option<&str> {
        s.map(str::trim).filter(|v| !v.is_empty())
    }
    match (norm(left), norm(right)) {
        (None, None) => true,
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    }
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Extract validated even-length uppercase hexadecimal digits from a driver binary display
/// string (`0x...` or `\x...`). Returns `None` for any non-hex string so plain text values are
/// never misinterpreted as binary.
fn extract_hex_binary_digits(s: &str) -> Option<String> {
    let hex = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .or_else(|| s.strip_prefix("\\x"))
        .or_else(|| s.strip_prefix("\\X"))?;
    if hex.len().is_multiple_of(2) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex.to_ascii_uppercase())
    } else {
        None
    }
}

/// Decode a `0x...` / `\x...` driver hex display string into raw bytes.
fn decode_hex_binary_bytes(s: &str) -> Option<Vec<u8>> {
    let hex = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .or_else(|| s.strip_prefix("\\x"))
        .or_else(|| s.strip_prefix("\\X"))?;
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().as_chunks::<2>().0 {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn format_preview_key_literal(
    dialect: &dyn zql_dialects::DatabaseDialect,
    val: &CellValue,
    explicit_is_binary: Option<bool>,
) -> String {
    if explicit_is_binary == Some(true)
        && let CellValue::String(s) = val
        && let Some(bytes) = decode_hex_binary_bytes(s)
    {
        return dialect.script_binary_literal(&bytes);
    }
    dialect.literal(val)
}

fn resolve_typed_param(
    db_type: DbType,
    col_name: &str,
    col_type: Option<&str>,
    val: &CellValue,
    explicit_is_binary: Option<bool>,
) -> ZqlResult<DbParam> {
    let declared_binary = col_type.is_some_and(is_non_editable_binary_type);
    let bind_as_binary = match explicit_is_binary {
        Some(true) => true,
        Some(false) => false,
        None => {
            if declared_binary {
                if db_type == DbType::Sqlite {
                    if matches!(val, CellValue::String(s) if extract_hex_binary_digits(s).is_some())
                    {
                        return Err(ZqlError::bad_request(format_binary_storage_type_ambiguous(
                            col_name,
                        )));
                    }
                    false
                } else {
                    matches!(val, CellValue::String(s) if extract_hex_binary_digits(s).is_some())
                }
            } else {
                false
            }
        }
    };
    if bind_as_binary {
        let bytes = match val {
            CellValue::String(s) => decode_hex_binary_bytes(s),
            _ => None,
        }
        .ok_or_else(|| ZqlError::bad_request(format_invalid_binary_snapshot_value(col_name)))?;
        Ok(DbParam::Bytes(bytes))
    } else {
        Ok(DbParam::Cell(val.clone()))
    }
}

#[allow(clippy::too_many_arguments)]
fn append_column_eq_clause(
    dialect: &dyn zql_dialects::DatabaseDialect,
    db_type: DbType,
    col_name: &str,
    col_type: Option<&str>,
    val: &CellValue,
    explicit_is_binary: Option<bool>,
    numbered: bool,
    empty_is_null: bool,
    binds: &mut Vec<DbParam>,
    where_parts: &mut Vec<String>,
) -> ZqlResult<()> {
    let col_q = dialect.quote_identifier(col_name);
    let treat_as_null =
        val.is_null() || (empty_is_null && matches!(val, CellValue::String(s) if s.is_empty()));
    if treat_as_null {
        where_parts.push(format!("{col_q} IS NULL"));
        return Ok(());
    }

    let param = resolve_typed_param(db_type, col_name, col_type, val, explicit_is_binary)?;
    let is_binary_param = matches!(&param, DbParam::Bytes(_));
    binds.push(param);
    let p = if numbered {
        format!("${}", binds.len())
    } else {
        "?".into()
    };

    if is_binary_param {
        let base_ty = col_type
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
            .split(['(', ' '])
            .next()
            .unwrap_or("")
            .to_string();
        match db_type {
            DbType::SqlServer if base_ty == "image" => {
                where_parts.push(format!("CAST({col_q} AS VARBINARY(MAX)) = {p}"));
            }
            DbType::Oracle | DbType::OceanBaseOracle if base_ty == "blob" => {
                where_parts.push(format!("DBMS_LOB.COMPARE({col_q}, TO_BLOB({p})) = 0"));
            }
            DbType::Dameng if base_ty == "blob" => {
                where_parts.push(format!("DBMS_LOB.COMPARE({col_q}, {p}) = 0"));
            }
            _ => {
                where_parts.push(format!("{col_q} = {p}"));
            }
        }
    } else {
        where_parts.push(format!("{col_q} = {p}"));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn append_optimistic_where_clauses(
    dialect: &dyn zql_dialects::DatabaseDialect,
    db_type: DbType,
    columns: &[ColumnInfo],
    pk_keys: &[(String, CellValue)],
    original_binary_cols: &BTreeMap<String, bool>,
    original_values: &HashMap<String, CellValue>,
    numbered: bool,
    empty_is_null: bool,
    binds: &mut Vec<DbParam>,
    where_parts: &mut Vec<String>,
) -> ZqlResult<()> {
    let col_types: HashMap<String, &str> = columns
        .iter()
        .map(|c| (c.name.to_ascii_lowercase(), c.type_name.as_str()))
        .collect();
    let mut orig_cols: Vec<&String> = original_values.keys().collect();
    orig_cols.sort();
    for col in orig_cols {
        if pk_keys.iter().any(|(k, _)| k.eq_ignore_ascii_case(col)) {
            continue;
        }
        let col_lower = col.to_ascii_lowercase();
        append_column_eq_clause(
            dialect,
            db_type,
            col,
            col_types.get(&col_lower).copied(),
            &original_values[col],
            original_binary_cols.get(&col_lower).copied(),
            numbered,
            empty_is_null,
            binds,
            where_parts,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oracle_optimistic_check_uses_is_null_for_empty_string_and_same_schema_guards_cross_schema() {
        let reg = DialectRegistry::new();
        let ora = reg.dialect_for(DbType::Oracle, "");
        let mut binds = Vec::new();
        let mut where_parts = Vec::new();
        let mut orig = HashMap::new();
        orig.insert("note".into(), CellValue::from(""));
        orig.insert("name".into(), CellValue::String("alice".into()));

        append_optimistic_where_clauses(
            ora.as_ref(),
            DbType::Oracle,
            &[],
            &[("id".into(), CellValue::Int(1))],
            &BTreeMap::new(),
            &orig,
            false,
            true,
            &mut binds,
            &mut where_parts,
        )
        .unwrap();
        assert!(where_parts.contains(&"\"note\" IS NULL".to_string()));
        assert!(where_parts.contains(&"\"name\" = ?".to_string()));
        assert_eq!(
            binds,
            vec![DbParam::Cell(CellValue::String("alice".into()))]
        );

        assert!(same_schema(None, Some("")));
        assert!(same_schema(Some("public"), Some("PUBLIC")));
        assert!(!same_schema(Some("schema_a"), Some("schema_b")));
        assert!(!same_schema(Some("schema_a"), None));
    }

    #[test]
    fn typed_table_pushdown_binds_numeric_bool_date_without_cast_and_rejects_binary_edits() {
        let reg = DialectRegistry::new();
        let pg = reg.dialect_for(DbType::PostgreSql, "");
        let cols = vec![
            ColumnInfo {
                name: "price".into(),
                type_name: "integer".into(),
                column_size: None,
                decimal_digits: None,
                nullable: false,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            },
            ColumnInfo {
                name: "active".into(),
                type_name: "boolean".into(),
                column_size: None,
                decimal_digits: None,
                nullable: false,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            },
            ColumnInfo {
                name: "created_at".into(),
                type_name: "timestamp".into(),
                column_size: None,
                decimal_digits: None,
                nullable: true,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            },
            ColumnInfo {
                name: "note".into(),
                type_name: "varchar(64)".into(),
                column_size: None,
                decimal_digits: None,
                nullable: true,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            },
            ColumnInfo {
                name: "payload".into(),
                type_name: "bytea".into(),
                column_size: None,
                decimal_digits: None,
                nullable: true,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            },
        ];
        let query = TableQuery {
            filter_logic: FilterLogic::And,
            filters: vec![
                zql_core::TableFilterRule {
                    column: "price".into(),
                    operator: FilterOperator::Gt,
                    value: Some("9".into()),
                    second_value: None,
                    values: vec![],
                },
                zql_core::TableFilterRule {
                    column: "active".into(),
                    operator: FilterOperator::Eq,
                    value: Some("true".into()),
                    second_value: None,
                    values: vec![],
                },
                zql_core::TableFilterRule {
                    column: "created_at".into(),
                    operator: FilterOperator::Gte,
                    value: Some("2025-01-01 00:00:00".into()),
                    second_value: None,
                    values: vec![],
                },
                zql_core::TableFilterRule {
                    column: "note".into(),
                    operator: FilterOperator::Contains,
                    value: Some("ok".into()),
                    second_value: None,
                    values: vec![],
                },
            ],
            sorts: vec![],
        };
        let (sql, binds) =
            build_typed_table_pushdown(pg.as_ref(), "SELECT * FROM items", &query, &cols, true, 0)
                .unwrap();
        assert!(sql.contains("\"price\" > $1"), "sql={sql}");
        assert!(
            !sql.contains("CAST(\"price\""),
            "numeric filter must not CAST to text: {sql}"
        );
        assert!(sql.contains("\"active\" = $2"), "sql={sql}");
        assert!(sql.contains("\"created_at\" >= $3"), "sql={sql}");
        assert!(
            sql.contains("LOWER(CAST(\"note\" AS TEXT)) LIKE $4"),
            "sql={sql}"
        );
        assert_eq!(
            binds,
            vec![
                CellValue::Int(9),
                CellValue::Bool(true),
                CellValue::String("2025-01-01 00:00:00".into()),
                CellValue::String("%ok%".into()),
            ]
        );

        assert!(is_non_editable_binary_type("BLOB"));
        assert!(is_non_editable_binary_type("varbinary(max)"));
        assert!(is_non_editable_binary_type("bytea"));
        assert!(!is_non_editable_binary_type("varchar(255)"));
    }

    #[test]
    fn validate_change_batch_rejects_empty_string_on_non_character_columns_and_decimal_filter_keeps_precision()
     {
        let cols = vec![
            ColumnInfo {
                name: "age".into(),
                type_name: "INTEGER".into(),
                column_size: None,
                decimal_digits: None,
                nullable: true,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            },
            ColumnInfo {
                name: "amount".into(),
                type_name: "DECIMAL(30,8)".into(),
                column_size: None,
                decimal_digits: None,
                nullable: true,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            },
            ColumnInfo {
                name: "note".into(),
                type_name: "VARCHAR(100)".into(),
                column_size: None,
                decimal_digits: None,
                nullable: true,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            },
        ];

        // Writing "" into integer/decimal column must be rejected (P-02)
        let mut bad_ins = HashMap::new();
        bad_ins.insert("age".into(), CellValue::from(""));
        let bad_batch = DataChangeBatch {
            inserts: vec![bad_ins],
            ..Default::default()
        };
        assert_eq!(
            validate_change_batch(&bad_batch, &cols).unwrap_err().code,
            ErrorCode::BadRequest
        );

        // Writing "" into VARCHAR column and NULL into integer column are allowed
        let mut ok_ins = HashMap::new();
        ok_ins.insert("age".into(), CellValue::Null);
        ok_ins.insert("note".into(), CellValue::from(""));
        let ok_batch = DataChangeBatch {
            inserts: vec![ok_ins],
            ..Default::default()
        };
        assert!(validate_change_batch(&ok_batch, &cols).is_ok());

        // High-precision Decimal filter on non-PG must preserve exact digits without f64 rounding (P2-15)
        let precise = "12345678901234567890.12345678";
        assert_eq!(
            parse_typed_filter_value("amount", ColumnFilterKind::Decimal, precise, false).unwrap(),
            Some(CellValue::String(precise.into()))
        );
        assert_eq!(
            parse_typed_filter_value("amount", ColumnFilterKind::Decimal, "42", false).unwrap(),
            Some(CellValue::Int(42))
        );
        assert!(
            parse_typed_filter_value("amount", ColumnFilterKind::Decimal, "NaN", false).is_err()
        );
    }

    #[test]
    fn optimistic_where_handles_binary_columns_per_dialect_without_misclassifying_text_0x() {
        let reg = DialectRegistry::new();
        let cols = vec![
            ColumnInfo {
                name: "data".into(),
                type_name: "BLOB".into(),
                column_size: None,
                decimal_digits: None,
                nullable: true,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            },
            ColumnInfo {
                name: "note".into(),
                type_name: "TEXT".into(),
                column_size: None,
                decimal_digits: None,
                nullable: true,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            },
        ];
        let mut orig = HashMap::new();
        orig.insert("data".into(), CellValue::from("0xabcd"));
        orig.insert("note".into(), CellValue::from("0xABCD"));
        let pk = vec![("id".to_string(), CellValue::Int(1))];
        let bin_flags = BTreeMap::from([("data".to_string(), true)]);
        let text_flags = BTreeMap::from([("data".to_string(), false)]);

        // SQLite with explicit binary flag binds native DbParam::Bytes, plain TEXT stays DbParam::Cell
        let sqlite = reg.dialect_for(DbType::Sqlite, "");
        let (mut binds, mut parts) = (Vec::new(), Vec::new());
        append_optimistic_where_clauses(
            sqlite.as_ref(),
            DbType::Sqlite,
            &cols,
            &pk,
            &bin_flags,
            &orig,
            false,
            false,
            &mut binds,
            &mut parts,
        )
        .unwrap();
        assert_eq!(parts, vec!["\"data\" = ?", "\"note\" = ?"]);
        assert_eq!(
            binds,
            vec![
                DbParam::Bytes(vec![0xAB, 0xCD]),
                DbParam::Cell(CellValue::from("0xABCD")),
            ]
        );

        // SQLite with explicit non-binary flag keeps TEXT '0xabcd' as DbParam::Cell
        let (mut binds, mut parts) = (Vec::new(), Vec::new());
        append_optimistic_where_clauses(
            sqlite.as_ref(),
            DbType::Sqlite,
            &cols,
            &pk,
            &text_flags,
            &orig,
            false,
            false,
            &mut binds,
            &mut parts,
        )
        .unwrap();
        assert_eq!(parts, vec!["\"data\" = ?", "\"note\" = ?"]);
        assert_eq!(
            binds,
            vec![
                DbParam::Cell(CellValue::from("0xabcd")),
                DbParam::Cell(CellValue::from("0xABCD")),
            ]
        );

        // SQLite legacy untyped token on BLOB column holding 0x... fails closed (BadRequest)
        let (mut binds, mut parts) = (Vec::new(), Vec::new());
        let legacy_err = append_optimistic_where_clauses(
            sqlite.as_ref(),
            DbType::Sqlite,
            &cols,
            &pk,
            &BTreeMap::new(),
            &orig,
            false,
            false,
            &mut binds,
            &mut parts,
        )
        .unwrap_err();
        assert_eq!(legacy_err.code, ErrorCode::BadRequest);

        // H2 binds native DbParam::Bytes without HEXTORAW(?) (#20)
        let h2 = reg.dialect_for(DbType::H2, "");
        let (mut binds, mut parts) = (Vec::new(), Vec::new());
        append_optimistic_where_clauses(
            h2.as_ref(),
            DbType::H2,
            &cols,
            &pk,
            &bin_flags,
            &orig,
            false,
            false,
            &mut binds,
            &mut parts,
        )
        .unwrap();
        assert_eq!(parts, vec!["\"data\" = ?", "\"note\" = ?"]);
        assert_eq!(
            binds,
            vec![
                DbParam::Bytes(vec![0xAB, 0xCD]),
                DbParam::Cell(CellValue::from("0xABCD")),
            ]
        );

        // MySQL & MSSQL bind native DbParam::Bytes without UNHEX/CONVERT wrapper
        let mysql = reg.dialect_for(DbType::MySql, "");
        let (mut binds, mut parts) = (Vec::new(), Vec::new());
        append_optimistic_where_clauses(
            mysql.as_ref(),
            DbType::MySql,
            &cols,
            &pk,
            &bin_flags,
            &orig,
            false,
            false,
            &mut binds,
            &mut parts,
        )
        .unwrap();
        assert_eq!(parts, vec!["`data` = ?", "`note` = ?"]);
        assert_eq!(
            binds,
            vec![
                DbParam::Bytes(vec![0xAB, 0xCD]),
                DbParam::Cell(CellValue::from("0xABCD")),
            ]
        );

        let mssql = reg.dialect_for(DbType::SqlServer, "");
        let (mut binds, mut parts) = (Vec::new(), Vec::new());
        append_optimistic_where_clauses(
            mssql.as_ref(),
            DbType::SqlServer,
            &cols,
            &pk,
            &bin_flags,
            &orig,
            false,
            false,
            &mut binds,
            &mut parts,
        )
        .unwrap();
        assert_eq!(parts, vec!["[data] = ?", "[note] = ?"]);
        assert_eq!(
            binds,
            vec![
                DbParam::Bytes(vec![0xAB, 0xCD]),
                DbParam::Cell(CellValue::from("0xABCD")),
            ]
        );
    }

    #[tokio::test]
    async fn sqlite_generated_columns_blob_delete_and_streaming_xml_regressions() {
        use zql_core::{ConnectionRequest, DriverMode, Environment};

        let dir = std::env::temp_dir().join(format!(
            "zql-data-edit-reg-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("edit.db");

        let store = Arc::new(Store::open_in_memory("data-edit-reg-key").unwrap());
        let dialects = Arc::new(DialectRegistry::new());
        let pools = Arc::new(PoolRegistry::new(store.clone()));
        let metadata = Arc::new(MetadataCacheService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
        ));
        let svc = DataEditService::new(store.clone(), pools.clone(), dialects, metadata);
        let conn = store
            .create_connection(&ConnectionRequest {
                name: "sqlite-edit".into(),
                db_type: DbType::Sqlite,
                jdbc_url: format!("jdbc:sqlite:{}", db_path.display()),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Native,
                group_name: None,
                tags: None,
                default_schema: Some("main".into()),
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();

        let exec = |sql: &str| {
            let pools = pools.clone();
            let cid = conn.id;
            let sql = sql.to_string();
            async move {
                let p = pools.borrow(cid).await.unwrap();
                p.session()
                    .execute_update(&sql, &[], 10, CancellationToken::new())
                    .await
                    .unwrap();
            }
        };

        // #07: Virtual & stored generated columns (including one BEFORE primary key)
        exec(
            "CREATE TABLE gen_items (\
                calc_before INT GENERATED ALWAYS AS (val + 1) VIRTUAL, \
                id INTEGER PRIMARY KEY, \
                calc_mid INT GENERATED ALWAYS AS (id + 10) STORED, \
                val INT NOT NULL\
            )",
        )
        .await;
        exec("INSERT INTO gen_items (id, val) VALUES (1, 92)").await;

        let req = TableDataRequest {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "gen_items".into(),
            ..Default::default()
        };
        let lazy_page = svc.browse_table_lazy(&req).await.unwrap();
        assert_eq!(lazy_page.columns.len(), 4);
        assert_eq!(lazy_page.rows[0].len(), 4);
        let val_pos = lazy_page
            .columns
            .iter()
            .position(|c| c.name == "val")
            .unwrap();
        let id_pos = lazy_page
            .columns
            .iter()
            .position(|c| c.name == "id")
            .unwrap();
        assert_eq!(lazy_page.rows[0][val_pos], CellValue::Int(92));
        assert_eq!(lazy_page.rows[0][id_pos], CellValue::Int(1));
        assert!(is_generated_column(&lazy_page.columns[0]));
        assert!(is_generated_column(&lazy_page.columns[2]));
        assert!(!is_generated_column(&lazy_page.columns[val_pos]));

        let full_page = svc.browse_table(&req).await.unwrap();
        let loc = full_page.row_locators[0].clone().unwrap();

        // Reject updating a generated column
        let bad_upd = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "gen_items".into(),
            updates: vec![RowUpdateChange {
                row_locator: loc.clone(),
                original_values: HashMap::from([("calc_mid".into(), CellValue::Int(11))]),
                updates: HashMap::from([("calc_mid".into(), CellValue::Int(99))]),
            }],
            ..Default::default()
        };
        assert_eq!(
            svc.commit_changes(&bad_upd).await.unwrap_err().code,
            ErrorCode::BadRequest
        );

        // Updating non-generated `val` succeeds and recalculates generated columns cleanly
        let good_upd = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "gen_items".into(),
            updates: vec![RowUpdateChange {
                row_locator: loc,
                original_values: HashMap::from([("val".into(), CellValue::Int(92))]),
                updates: HashMap::from([("val".into(), CellValue::Int(100))]),
            }],
            ..Default::default()
        };
        assert_eq!(svc.commit_changes(&good_upd).await.unwrap().updated, 1);

        // #20: BLOB deletion succeeds when unchanged, conflicts when modified, and plain TEXT "0xABCD" stays text
        exec("CREATE TABLE blob_items (id INTEGER PRIMARY KEY, data BLOB, note TEXT)").await;
        exec("INSERT INTO blob_items VALUES (1, X'ABCD', '0xABCD')").await;
        exec("INSERT INTO blob_items VALUES (2, X'', '0x1234')").await;
        exec("INSERT INTO blob_items VALUES (3, X'ABCD', '0x9999')").await;

        let blob_req = TableDataRequest {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "blob_items".into(),
            ..Default::default()
        };
        let blob_page = svc.browse_table(&blob_req).await.unwrap();
        let row_map = |idx: usize| -> HashMap<String, CellValue> {
            blob_page
                .columns
                .iter()
                .zip(&blob_page.rows[idx])
                .map(|(c, v)| (c.name.clone(), v.clone()))
                .collect()
        };

        // Delete unchanged non-empty BLOB + TEXT "0xABCD" -> succeeds
        let del1 = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "blob_items".into(),
            deletes: vec![RowDeleteChange {
                row_locator: blob_page.row_locators[0].clone().unwrap(),
                original_values: row_map(0),
            }],
            ..Default::default()
        };
        assert_eq!(svc.commit_changes(&del1).await.unwrap().deleted, 1);

        // Delete unchanged empty BLOB X'' -> succeeds
        let del2 = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "blob_items".into(),
            deletes: vec![RowDeleteChange {
                row_locator: blob_page.row_locators[1].clone().unwrap(),
                original_values: row_map(1),
            }],
            ..Default::default()
        };
        assert_eq!(svc.commit_changes(&del2).await.unwrap().deleted, 1);

        // Concurrent BLOB mutation on row 3 -> MUST trigger DataEditConflict
        exec("UPDATE blob_items SET data = X'ABCE' WHERE id = 3").await;
        let del3 = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "blob_items".into(),
            deletes: vec![RowDeleteChange {
                row_locator: blob_page.row_locators[2].clone().unwrap(),
                original_values: row_map(2),
            }],
            ..Default::default()
        };
        assert_eq!(
            svc.commit_changes(&del3).await.unwrap_err().code,
            ErrorCode::DataEditConflict
        );

        // #20 (Stage 1 full SQLite storage-class fidelity):
        // 1) TEXT '0xABCD' stored in a BLOB column deletes cleanly when unchanged
        // 2) Concurrent TEXT '0xABCD' -> BLOB X'ABCD' mutation MUST trigger DataEditConflict & keep row
        // 3) BLOB PRIMARY KEY holding both TEXT '0x1234' and BLOB X'1234' deletes ONLY targeted row
        exec("CREATE TABLE mixed_blob (id INTEGER PRIMARY KEY, data BLOB)").await;
        exec("INSERT INTO mixed_blob VALUES (1, '0xABCD'), (2, '0xABCD'), (3, X'ABCD')").await;
        let mixed_req = TableDataRequest {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "mixed_blob".into(),
            ..Default::default()
        };
        let mixed_page = svc.browse_table(&mixed_req).await.unwrap();
        assert!(!mixed_page.is_binary_cell(0, 1));
        assert!(!mixed_page.is_binary_cell(1, 1));
        assert!(mixed_page.is_binary_cell(2, 1));
        let mixed_map = |idx: usize| -> HashMap<String, CellValue> {
            mixed_page
                .columns
                .iter()
                .zip(&mixed_page.rows[idx])
                .map(|(c, v)| (c.name.clone(), v.clone()))
                .collect()
        };

        // Row 1 unchanged TEXT '0xABCD' in BLOB column -> delete succeeds
        let del_text_ok = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "mixed_blob".into(),
            deletes: vec![RowDeleteChange {
                row_locator: mixed_page.row_locators[0].clone().unwrap(),
                original_values: mixed_map(0),
            }],
            ..Default::default()
        };
        assert_eq!(svc.commit_changes(&del_text_ok).await.unwrap().deleted, 1);

        // Row 2 concurrently mutated from TEXT '0xABCD' to BLOB X'ABCD' -> MUST conflict & preserve row
        exec("UPDATE mixed_blob SET data = X'ABCD' WHERE id = 2").await;
        let del_text_conflict = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "mixed_blob".into(),
            deletes: vec![RowDeleteChange {
                row_locator: mixed_page.row_locators[1].clone().unwrap(),
                original_values: mixed_map(1),
            }],
            ..Default::default()
        };
        assert_eq!(
            svc.commit_changes(&del_text_conflict)
                .await
                .unwrap_err()
                .code,
            ErrorCode::DataEditConflict
        );

        // Row 3 concurrently mutated from BLOB X'ABCD' to TEXT '0xABCD' -> MUST conflict & preserve row
        exec("UPDATE mixed_blob SET data = '0xABCD' WHERE id = 3").await;
        let del_blob_conflict = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "mixed_blob".into(),
            deletes: vec![RowDeleteChange {
                row_locator: mixed_page.row_locators[2].clone().unwrap(),
                original_values: mixed_map(2),
            }],
            ..Default::default()
        };
        assert_eq!(
            svc.commit_changes(&del_blob_conflict)
                .await
                .unwrap_err()
                .code,
            ErrorCode::DataEditConflict
        );
        {
            let p = pools.borrow(conn.id).await.unwrap();
            let q = p
                .session()
                .execute_query(
                    "SELECT id, typeof(data) FROM mixed_blob ORDER BY id",
                    &[],
                    10,
                    10,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
            assert_eq!(
                q.rows.into_vec_rows(),
                vec![
                    vec![CellValue::Int(2), CellValue::from("blob")],
                    vec![CellValue::Int(3), CellValue::from("text")],
                ]
            );
        }

        // BLOB PRIMARY KEY holding both TEXT '0x1234' and BLOB X'1234'
        exec("CREATE TABLE pk_blob (k BLOB PRIMARY KEY, note TEXT)").await;
        exec("INSERT INTO pk_blob VALUES ('0x1234', 'text-row'), (X'1234', 'blob-row')").await;
        let pk_req = TableDataRequest {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "pk_blob".into(),
            ..Default::default()
        };
        let pk_page = svc.browse_table(&pk_req).await.unwrap();
        assert_eq!(pk_page.rows.len(), 2);
        let blob_row_idx = (0..pk_page.rows.len())
            .find(|&i| pk_page.is_binary_cell(i, 0))
            .expect("must locate true BLOB PK row");
        let text_row_idx = 1 - blob_row_idx;
        assert!(!pk_page.is_binary_cell(text_row_idx, 0));

        // fetch_conflict_row on the BLOB PK row must resolve exact BLOB row, not TEXT row
        let fetched_blob = svc
            .fetch_conflict_row(
                conn.id,
                Some("main"),
                "pk_blob",
                pk_page.row_locators[blob_row_idx].as_deref().unwrap(),
                "tester",
            )
            .await
            .unwrap()
            .expect("blob row found");
        assert_eq!(fetched_blob.get("note"), Some(&CellValue::from("blob-row")));

        // Delete ONLY the BLOB PK row -> TEXT PK row must survive intact
        let blob_orig: HashMap<String, CellValue> = pk_page
            .columns
            .iter()
            .zip(&pk_page.rows[blob_row_idx])
            .map(|(c, v)| (c.name.clone(), v.clone()))
            .collect();
        let del_pk_blob = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "pk_blob".into(),
            deletes: vec![RowDeleteChange {
                row_locator: pk_page.row_locators[blob_row_idx].clone().unwrap(),
                original_values: blob_orig,
            }],
            ..Default::default()
        };
        assert_eq!(svc.commit_changes(&del_pk_blob).await.unwrap().deleted, 1);
        {
            let p = pools.borrow(conn.id).await.unwrap();
            let q = p
                .session()
                .execute_query(
                    "SELECT typeof(k), k, note FROM pk_blob",
                    &[],
                    10,
                    10,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
            assert_eq!(
                q.rows.into_vec_rows(),
                vec![vec![
                    CellValue::from("text"),
                    CellValue::from("0x1234"),
                    CellValue::from("text-row"),
                ]]
            );
        }

        // #29: Streaming XML export preserves distinct Chinese columns & strips illegal control chars
        let xml_path = dir.join("stream.xml");
        let export_req = QueryExportRequest {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            sql: "SELECT 'A' || char(1) || 'B' AS \"姓名\", '上海' AS \"地址\"".into(),
            format: ExportFormat::Xml,
            target_table: None,
            csv_bom: false,
            max_rows: Some(100),
            production_confirmation: None,
            actor: Some("tester".into()),
        };
        let summary = svc
            .export_query_to_file(&export_req, &xml_path, false)
            .await
            .unwrap();
        assert_eq!(summary.row_count, 1);
        let xml = std::fs::read_to_string(&xml_path).unwrap();
        assert!(!xml.contains('\u{1}'), "xml:\n{xml}");
        assert!(xml.contains("<姓名>AB</姓名>"), "xml:\n{xml}");
        assert!(xml.contains("<地址>上海</地址>"), "xml:\n{xml}");
        let expected_cols = ["姓名", "地址"].map(|s| ResultColumn {
            key: s.into(),
            label: s.into(),
            type_name: None,
            nullable: true,
            source_table: None,
            source_column: None,
            editable: false,
            remarks: None,
        });
        let expected_xml = zql_core::sql_export::format_xml(
            &expected_cols,
            &[vec![CellValue::from("A\u{1}B"), CellValue::from("上海")]],
        );
        assert_eq!(xml, expected_xml);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
