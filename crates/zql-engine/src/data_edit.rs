use crate::i18n::ops::{
    OpsMsg, format_binary_column_not_editable, format_commit_changes_exceeded,
    format_empty_string_non_char_column, format_filter_between_bounds,
    format_filter_in_requires_value, format_filter_parse_boolean, format_filter_parse_decimal,
    format_filter_parse_float, format_filter_parse_integer, format_unknown_column_in_change,
    format_update_conflict,
};
use crate::i18n::sql::SqlMsg;
use crate::drivers::uses_postgres_wire_protocol;
use crate::metadata::MetadataCacheService;
use crate::pool::PoolRegistry;
use crate::sql::{classify_sql_batch, sanitize_error_for_history};
use zql_core::codec::{CursorDirection, RowLocatorCodec, RowLocatorPayload, TableCursorCodec, TableCursorPayload};
use zql_core::sql_export::{
    export_result_to_file_with_dialect, export_result_with_dialect, ExportOptions,
};
use zql_core::{
    CellValue, ColumnInfo, DataEditConflictDetail, DbType, ErrorCode, ExecutionGuard, ExportFormat,
    FilterLogic, FilterOperator, ResultColumn, SortDirection, StatementKind, TablePage, TableQuery,
    TableSortRule, ZqlError, ZqlResult,
};
use zql_dialects::{DialectRegistry, SqlResultPushdown};
use zql_store::{NewAuditEvent, Store};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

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
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let detail = self
            .metadata
            .object_detail(profile.id, req.schema_name.as_deref(), &req.table_name)
            .await?;

        let page_size = req.page_size.unwrap_or(100).clamp(1, 2000);
        let hmac_key = self.store.crypto().key_bytes();

        use sha2::{Digest, Sha256};
        let query_hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&req.query)
            .map_err(|_| ZqlError::bad_request(OpsMsg::CannotSerializePagination.text()))?));
        let cursor = req.cursor.as_deref().map(|token| TableCursorCodec::decode(token, hmac_key)).transpose()?;
        if let Some(cur) = &cursor
            && (cur.connection_id != profile.id || cur.table_name != req.table_name
                || cur.schema_name != req.schema_name
                || cur.query_hash.as_ref().is_some_and(|hash| hash != &query_hash))
        {
            return Err(ZqlError::bad_request(OpsMsg::CursorMismatch.text()));
        }
        let mut effective_query = req.query.clone();
        let by_pk = effective_query.sorts.is_empty() && !detail.primary_keys.is_empty();
        let seek = cursor.as_ref().filter(|cur| !cur.boundary_values.is_empty());
        let backwards = seek.is_some_and(|c| c.direction == CursorDirection::Prev);
        let effective_offset = cursor.as_ref().and_then(|c| c.offset).or(req.offset).unwrap_or(0);
        if seek.is_none() && effective_offset > 1_000_000 {
            return Err(ZqlError::bad_request(SqlMsg::PageOffsetExceeded.text()));
        }
        if by_pk {
            effective_query.sorts.extend(detail.primary_keys.iter().map(|pk| TableSortRule {
                column: pk.clone(),
                direction: if backwards { SortDirection::Desc } else { SortDirection::Asc },
            }));
        }
        let qualified = dialect.qualified_name(req.schema_name.as_deref(), &req.table_name);
        let mut base_sql = format!("SELECT * FROM {qualified}");
        let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
        let mut bind_vals = Vec::new();
        if let Some(cur) = seek {
            if !by_pk || cur.boundary_values.iter().map(|(name, _)| name).ne(detail.primary_keys.iter())
                || cur.boundary_values.iter().any(|(_,v)| v.is_null())
            {
                return Err(ZqlError::bad_request(OpsMsg::PaginationPrimaryKeyChanged.text()));
            }
            // 展开复合主键的字典序比较，兼容不支持元组比较的方言。
            let mut alternatives = Vec::new();
            for end in 0..cur.boundary_values.len() {
                let mut terms = Vec::new();
                for (i,(key,val)) in cur.boundary_values[..=end].iter().enumerate() {
                    let op = if i < end { "=" } else if backwards { "<" } else { ">" };
                    bind_vals.push(val.clone());
                    let placeholder = if numbered { format!("${}", bind_vals.len()) } else { "?".into() };
                    terms.push(format!("{} {op} {placeholder}", dialect.quote_identifier(key)));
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
        bind_vals.extend(typed_binds);
        let sql_offset = if seek.is_some() { 0 } else { effective_offset };
        let paged_sql = dialect.page_query(&pushed_sql, page_size + 1, sql_offset);

        let started = Instant::now();
        let pooled = self.pools.borrow(profile.id).await?;
        self.pools.ensure_current(&profile)?;
        let mut raw = pooled
            .session()
            .execute_query(&paged_sql, &bind_vals, page_size + 1, 60, CancellationToken::new())
            .await?;

        if let Some(helper) = dialect.pagination_helper_column()
            && let Some(pos) = raw
                .columns
                .iter()
                .position(|c| c.label.eq_ignore_ascii_case(helper))
            {
                raw.columns.remove(pos);
                for row in &mut raw.rows {
                    if pos < row.len() {
                        row.remove(pos);
                    }
                }
            }

        let extra = raw.rows.len() > page_size;
        raw.rows.truncate(page_size);
        if backwards {
            raw.rows.reverse();
        }
        let has_more = if backwards { !raw.rows.is_empty() } else { extra };
        let has_prev = if backwards { extra } else { effective_offset > 0 || seek.is_some() };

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
                .map(|row| {
                    self.encode_row_locator(
                        profile.id,
                        req.schema_name.as_deref(),
                        &req.table_name,
                        row,
                        &pk_indices,
                    )
                })
                .collect()
        } else {
            vec![None; raw.rows.len()]
        };

        let keyset = by_pk && pk_indices.len() == detail.primary_keys.len()
            && raw.rows.iter().all(|row| pk_indices.iter().all(|(_,i)| row.get(*i).is_some_and(|v| !v.is_null())));
        let make_cursor = |direction, row: Option<&Vec<CellValue>>, offset| {
            let boundary_values = row.filter(|_| keyset).map(|row| {
                pk_indices.iter().map(|(name,i)| (name.clone(), row[*i].clone())).collect()
            }).unwrap_or_default();
            TableCursorCodec::encode(&TableCursorPayload {
                connection_id: profile.id,
                schema_name: req.schema_name.clone(),
                table_name: req.table_name.clone(),
                direction,
                query_hash: Some(query_hash.clone()),
                boundary_values,
                offset: Some(offset),
            }, hmac_key)
        };
        let next_cursor = has_more.then(|| make_cursor(CursorDirection::Next, raw.rows.last(),
            effective_offset.saturating_add(page_size))).transpose()?;
        let prev_cursor = has_prev.then(|| make_cursor(CursorDirection::Prev, raw.rows.first(),
            effective_offset.saturating_sub(page_size))).transpose()?;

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
                target: Some(format!("connection:{} table:{}", profile.id, req.table_name)),
                detail: Some(format!("offset={effective_offset}, rows={}", raw.rows.len())),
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

        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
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
            statements.push(format!("INSERT INTO {qualified} ({col_sql}) VALUES ({val_sql});"));
        }

        for upd in &batch.updates {
            let loc = self.verify_locator(batch, &upd.row_locator, hmac_key)?;
            let mut cols: Vec<&String> = upd.updates.keys().collect();
            cols.sort();
            let set_sql = cols
                .iter()
                .map(|c| format!("{} = {}", dialect.quote_identifier(c), dialect.literal(&upd.updates[*c])))
                .collect::<Vec<_>>()
                .join(", ");
            let where_sql = loc
                .keys
                .iter()
                .map(|(k, v)| format!("{} = {}", dialect.quote_identifier(k), dialect.literal(v)))
                .collect::<Vec<_>>()
                .join(" AND ");
            statements.push(format!("UPDATE {qualified} SET {set_sql} WHERE {where_sql};"));
        }

        for del in &batch.deletes {
            let loc = self.verify_locator(batch, &del.row_locator, hmac_key)?;
            let where_sql = loc
                .keys
                .iter()
                .map(|(k, v)| format!("{} = {}", dialect.quote_identifier(k), dialect.literal(v)))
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
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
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

        let qualified = dialect.qualified_name(schema_name, table_name);
        let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
        let mut where_parts = Vec::new();
        let mut binds = Vec::new();
        for (k, v) in &loc.keys {
            binds.push(v.clone());
            let p = if numbered { format!("${}", binds.len()) } else { "?".into() };
            where_parts.push(format!("{} = {p}", dialect.quote_identifier(k)));
        }
        let sql = format!("SELECT * FROM {qualified} WHERE {}", where_parts.join(" AND "));
        let pooled = self.pools.borrow(connection_id).await?;
        self.pools.ensure_current(&profile)?;
        let raw = pooled
            .session()
            .execute_query(&sql, &binds, 1, 30, CancellationToken::new())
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

        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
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
                    placeholders.push(if numbered { format!("${}", binds.len()) } else { "?".into() });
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

            for (upd_idx, upd) in batch.updates.iter().enumerate() {
                if upd.updates.is_empty() {
                    continue;
                }
                let loc = self.verify_locator(batch, &upd.row_locator, hmac_key)?;
                let mut binds = Vec::new();

                let mut upd_cols: Vec<&String> = upd.updates.keys().collect();
                upd_cols.sort();
                let mut set_parts = Vec::with_capacity(upd_cols.len());
                for c in upd_cols {
                    binds.push(upd.updates[c].clone());
                    let p = if numbered { format!("${}", binds.len()) } else { "?".into() };
                    set_parts.push(format!("{} = {p}", dialect.quote_identifier(c)));
                }

                let mut where_parts = Vec::new();
                for (k, v) in &loc.keys {
                    binds.push(v.clone());
                    let p = if numbered { format!("${}", binds.len()) } else { "?".into() };
                    where_parts.push(format!("{} = {p}", dialect.quote_identifier(k)));
                }
                // Optimistic concurrency: verify every original column still matches original_values
                append_optimistic_where_clauses(
                    dialect.as_ref(),
                    &loc.keys,
                    &upd.original_values,
                    numbered,
                    empty_is_null,
                    &mut binds,
                    &mut where_parts,
                );

                let sql = format!(
                    "UPDATE {qualified} SET {} WHERE {}",
                    set_parts.join(", "),
                    where_parts.join(" AND ")
                );
                let affected = session
                    .execute_update(&sql, &binds, 30, CancellationToken::new())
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
                let mut binds = Vec::new();
                let mut where_parts = Vec::new();
                for (k, v) in &loc.keys {
                    binds.push(v.clone());
                    let p = if numbered { format!("${}", binds.len()) } else { "?".into() };
                    where_parts.push(format!("{} = {p}", dialect.quote_identifier(k)));
                }
                // Optimistic concurrency on DELETE: verify original_values match before deleting
                append_optimistic_where_clauses(
                    dialect.as_ref(),
                    &loc.keys,
                    &del.original_values,
                    numbered,
                    empty_is_null,
                    &mut binds,
                    &mut where_parts,
                );
                let sql = format!("DELETE FROM {qualified} WHERE {}", where_parts.join(" AND "));
                let affected = session
                    .execute_update(&sql, &binds, 30, CancellationToken::new())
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
                    target: Some(format!("connection:{} table:{}", profile.id, batch.table_name)),
                    detail: Some(format!("inserted={inserted}, updated={updated}, deleted={deleted}")),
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
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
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

        let bytes = export_result_with_dialect(
            req.format,
            &raw.columns,
            &raw.rows,
            &ExportOptions {
                csv_bom: req.csv_bom,
                target_table: Some(qualified),
                sheet_name: Some(req.table_name.clone()),
            },
            Some(profile.db_type),
        )?;

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SQL_EXPORT".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{} table:{}", profile.id, req.table_name)),
            detail: Some(format!("format={:?}, rows={}", req.format, raw.rows.len())),
            ..Default::default()
        });

        Ok(ExportArtifact {
            file_name: format!("{}.{}", req.table_name, req.format.extension()),
            content_type: req.format.content_type().into(),
            row_count: raw.rows.len(),
            truncated: raw.has_more,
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
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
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

        let byte_len = export_result_to_file_with_dialect(
            destination,
            req.format,
            &raw.columns,
            &raw.rows,
            &ExportOptions {
                csv_bom: req.csv_bom,
                target_table: Some(qualified),
                sheet_name: Some(req.table_name.clone()),
            },
            Some(profile.db_type),
        )?;

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SQL_EXPORT".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{} table:{}", profile.id, req.table_name)),
            detail: Some(format!("format={:?}, rows={}", req.format, raw.rows.len())),
            ..Default::default()
        });

        Ok(FileExportSummary {
            row_count: raw.rows.len(),
            byte_len,
            truncated: raw.has_more,
            row_limit: Some(max_rows),
        })
    }

    /// Export a single read-only SQL query in any of the 6 formats.
    pub async fn export_query(&self, req: &QueryExportRequest) -> ZqlResult<ExportArtifact> {
        self.export_query_cancellable(req, CancellationToken::new()).await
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
        &self, req: &QueryExportRequest, cancel: CancellationToken,
    ) -> ZqlResult<ExportArtifact> {
        self.export_bound_query(req, None, cancel).await
    }

    pub async fn export_bound_query(
        &self, req: &QueryExportRequest, params: Option<&HashMap<String, CellValue>>,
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
        let (sql, values) = bound.as_ref().map_or((sql_trimmed, &[][..]), |b| (b.sql.as_str(), b.values.as_slice()));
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

        let cols: Vec<ResultColumn> = raw.columns;
        let bytes = export_result_with_dialect(
            req.format,
            &cols,
            &raw.rows,
            &ExportOptions {
                csv_bom: req.csv_bom,
                target_table: req.target_table.clone(),
                sheet_name: Some("QueryResult".into()),
            },
            Some(profile.db_type),
        )?;

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SQL_EXPORT".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{}", profile.id)),
            detail: Some(format!("format={:?}, rows={}", req.format, raw.rows.len())),
            ..Default::default()
        });

        Ok(ExportArtifact {
            file_name: format!("export.{}", req.format.extension()),
            content_type: req.format.content_type().into(),
            row_count: raw.rows.len(),
            truncated: raw.has_more,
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
        let (sql, values) = bound
            .as_ref()
            .map_or((sql_trimmed, &[][..]), |b| (b.sql.as_str(), b.values.as_slice()));
        let max_rows = req.max_rows.unwrap_or(10_000).clamp(1, 100_000);
        let actor = req.actor.as_deref().unwrap_or("desktop");
        let started = Instant::now();

        let mut pooled = self.pools.borrow(profile.id).await?;
        self.pools.ensure_current(&profile)?;
        let orig_ns = pooled.select_namespace(req.schema_name.as_deref()).await?;
        let raw_res = pooled
            .session()
            .execute_query(sql, values, max_rows, 120, cancel.clone())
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

        if cancel.is_cancelled() {
            return Err(ZqlError::new(
                409,
                ErrorCode::SqlCancelled,
                OpsMsg::ExportCancelled.text(),
            ));
        }

        if reject_if_truncated && raw.has_more {
            return Ok(FileExportSummary {
                row_count: raw.rows.len(),
                byte_len: 0,
                truncated: true,
                row_limit: Some(max_rows),
            });
        }

        let byte_len = export_result_to_file_with_dialect(
            destination,
            req.format,
            &raw.columns,
            &raw.rows,
            &ExportOptions {
                csv_bom: req.csv_bom,
                target_table: req.target_table.clone(),
                sheet_name: Some("QueryResult".into()),
            },
            Some(profile.db_type),
        )?;

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SQL_EXPORT".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{}", profile.id)),
            detail: Some(format!("format={:?}, rows={}", req.format, raw.rows.len())),
            ..Default::default()
        });

        Ok(FileExportSummary {
            row_count: raw.rows.len(),
            byte_len,
            truncated: raw.has_more,
            row_limit: Some(max_rows),
        })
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
    let base = lower
        .split(['(', ' '])
        .next()
        .unwrap_or("")
        .trim();
    match base {
        "int" | "integer" | "bigint" | "smallint" | "tinyint" | "mediumint" | "int2" | "int4"
        | "int8" | "serial" | "bigserial" | "smallserial" | "uint8" | "uint16" | "uint32"
        | "uint64" | "int16" | "int32" | "int64" | "year" => ColumnFilterKind::Integer,
        "float" | "double" | "real" | "float4" | "float8" | "float32" | "float64"
        | "binary_float" | "binary_double" => ColumnFilterKind::Float,
        "decimal" | "numeric" | "dec" | "money" | "smallmoney" => ColumnFilterKind::Decimal,
        "number" => {
            // Oracle NUMBER(p,0) is integer; NUMBER(p,s) or bare NUMBER is decimal
            if let Some(inner) = lower.split_once('(').and_then(|(_, r)| r.split_once(')')).map(|(i, _)| i)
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

pub(crate) fn is_non_editable_binary_type(type_name: &str) -> bool {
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
                Ok(Some(CellValue::String(trimmed.to_string())))
            } else if !trimmed.contains(['.', 'e', 'E'])
                && let Ok(n) = trimmed.parse::<i64>()
            {
                Ok(Some(CellValue::Int(n)))
            } else {
                // Preserve full arbitrary-precision decimal text instead of lossy `f64` conversion (P2-15)
                Ok(Some(CellValue::String(trimmed.to_string())))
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
            Ok(Some(CellValue::String(trimmed.to_string())))
        }
        ColumnFilterKind::Text => Ok(Some(CellValue::String(raw.to_string()))),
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
        let binds = pushed.bind_values.into_iter().map(CellValue::String).collect();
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
                let p = next_placeholder(&mut binds, CellValue::String(pat));
                format!("{lower_expr} LIKE {p}{like_escape_clause}")
            }
            FilterOperator::NotContains => {
                let pat = format!(
                    "%{}%",
                    SqlResultPushdown::escape_like_value_for(db_type, &val.to_lowercase())
                );
                let p = next_placeholder(&mut binds, CellValue::String(pat));
                format!("({col_q} IS NULL OR {lower_expr} NOT LIKE {p}{like_escape_clause})")
            }
            FilterOperator::StartsWith => {
                let pat = format!(
                    "{}%",
                    SqlResultPushdown::escape_like_value_for(db_type, &val.to_lowercase())
                );
                let p = next_placeholder(&mut binds, CellValue::String(pat));
                format!("{lower_expr} LIKE {p}{like_escape_clause}")
            }
            FilterOperator::EndsWith => {
                let pat = format!(
                    "%{}",
                    SqlResultPushdown::escape_like_value_for(db_type, &val.to_lowercase())
                );
                let p = next_placeholder(&mut binds, CellValue::String(pat));
                format!("{lower_expr} LIKE {p}{like_escape_clause}")
            }
            FilterOperator::Eq => {
                if let Some(typed) = parse_typed_filter_value(&rule.column, kind, val, numbered_placeholders)? {
                    let p = next_placeholder(&mut binds, typed);
                    format!("{col_q} = {p}")
                } else {
                    let p = next_placeholder(&mut binds, CellValue::String(val.to_string()));
                    format!("{text_expr} = {p}")
                }
            }
            FilterOperator::Ne => {
                if let Some(typed) = parse_typed_filter_value(&rule.column, kind, val, numbered_placeholders)? {
                    let p = next_placeholder(&mut binds, typed);
                    format!("({col_q} IS NULL OR {col_q} <> {p})")
                } else {
                    let p = next_placeholder(&mut binds, CellValue::String(val.to_string()));
                    format!("({col_q} IS NULL OR {text_expr} <> {p})")
                }
            }
            FilterOperator::Gt => {
                if let Some(typed) = parse_typed_filter_value(&rule.column, kind, val, numbered_placeholders)? {
                    let p = next_placeholder(&mut binds, typed);
                    format!("{col_q} > {p}")
                } else {
                    let p = next_placeholder(&mut binds, CellValue::String(val.to_string()));
                    format!("{text_expr} > {p}")
                }
            }
            FilterOperator::Gte => {
                if let Some(typed) = parse_typed_filter_value(&rule.column, kind, val, numbered_placeholders)? {
                    let p = next_placeholder(&mut binds, typed);
                    format!("{col_q} >= {p}")
                } else {
                    let p = next_placeholder(&mut binds, CellValue::String(val.to_string()));
                    format!("{text_expr} >= {p}")
                }
            }
            FilterOperator::Lt => {
                if let Some(typed) = parse_typed_filter_value(&rule.column, kind, val, numbered_placeholders)? {
                    let p = next_placeholder(&mut binds, typed);
                    format!("{col_q} < {p}")
                } else {
                    let p = next_placeholder(&mut binds, CellValue::String(val.to_string()));
                    format!("{text_expr} < {p}")
                }
            }
            FilterOperator::Lte => {
                if let Some(typed) = parse_typed_filter_value(&rule.column, kind, val, numbered_placeholders)? {
                    let p = next_placeholder(&mut binds, typed);
                    format!("{col_q} <= {p}")
                } else {
                    let p = next_placeholder(&mut binds, CellValue::String(val.to_string()));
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
                        let p1 = next_placeholder(&mut binds, CellValue::String(val.to_string()));
                        let p2 = next_placeholder(&mut binds, CellValue::String(v2.to_string()));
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
                    match parse_typed_filter_value(&rule.column, kind, item, numbered_placeholders)? {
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
                        ps.push(next_placeholder(&mut binds, CellValue::String(item.to_string())));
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

fn append_optimistic_where_clauses(
    dialect: &dyn zql_dialects::DatabaseDialect,
    pk_keys: &[(String, CellValue)],
    original_values: &HashMap<String, CellValue>,
    numbered: bool,
    empty_is_null: bool,
    binds: &mut Vec<CellValue>,
    where_parts: &mut Vec<String>,
) {
    let mut orig_cols: Vec<&String> = original_values.keys().collect();
    orig_cols.sort();
    for col in orig_cols {
        if pk_keys.iter().any(|(k, _)| k.eq_ignore_ascii_case(col)) {
            continue;
        }
        let orig_val = &original_values[col];
        let treat_as_null = orig_val.is_null()
            || (empty_is_null && matches!(orig_val, CellValue::String(s) if s.is_empty()));
        if treat_as_null {
            where_parts.push(format!("{} IS NULL", dialect.quote_identifier(col)));
        } else {
            binds.push(orig_val.clone());
            let p = if numbered {
                format!("${}", binds.len())
            } else {
                "?".into()
            };
            where_parts.push(format!("{} = {p}", dialect.quote_identifier(col)));
        }
    }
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
        orig.insert("note".into(), CellValue::String(String::new()));
        orig.insert("name".into(), CellValue::String("alice".into()));

        append_optimistic_where_clauses(
            ora.as_ref(),
            &[("id".into(), CellValue::Int(1))],
            &orig,
            false,
            true,
            &mut binds,
            &mut where_parts,
        );
        assert!(where_parts.contains(&"\"note\" IS NULL".to_string()));
        assert!(where_parts.contains(&"\"name\" = ?".to_string()));
        assert_eq!(binds, vec![CellValue::String("alice".into())]);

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
        assert!(!sql.contains("CAST(\"price\""), "numeric filter must not CAST to text: {sql}");
        assert!(sql.contains("\"active\" = $2"), "sql={sql}");
        assert!(sql.contains("\"created_at\" >= $3"), "sql={sql}");
        assert!(sql.contains("LOWER(CAST(\"note\" AS TEXT)) LIKE $4"), "sql={sql}");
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
    fn validate_change_batch_rejects_empty_string_on_non_character_columns_and_decimal_filter_keeps_precision() {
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
            },
        ];

        // Writing "" into integer/decimal column must be rejected (P-02)
        let mut bad_ins = HashMap::new();
        bad_ins.insert("age".into(), CellValue::String(String::new()));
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
        ok_ins.insert("note".into(), CellValue::String(String::new()));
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
}
