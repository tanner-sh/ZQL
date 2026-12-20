use crate::drivers::uses_postgres_wire_protocol;
use crate::metadata::MetadataCacheService;
use crate::pool::PoolRegistry;
use crate::sql::classify_sql_batch;
use zql_core::codec::{CursorDirection, RowLocatorCodec, RowLocatorPayload, TableCursorCodec, TableCursorPayload};
use zql_core::sql_export::{export_result, ExportOptions};
use zql_core::{
    CellValue, DbType, ErrorCode, ExecutionGuard, ExportFormat, ZqlError, ZqlResult,
    ResultColumn, SortDirection, StatementKind, TablePage, TableQuery, TableSortRule,
};
use zql_dialects::{DialectRegistry, SqlResultPushdown};
use zql_store::{NewAuditEvent, Store};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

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

pub struct DataEditService {
    store: Arc<Store>,
    pools: Arc<PoolRegistry>,
    dialects: Arc<DialectRegistry>,
    metadata: Arc<MetadataCacheService>,
}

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
        }
    }

    /// Browse table rows with server-side filters, sorts, cursor/offset paging, and HMAC row locators.
    pub async fn browse_table(&self, req: &TableDataRequest) -> ZqlResult<TablePage> {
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
            .map_err(|_| ZqlError::bad_request("无法序列化分页条件。"))?));
        let cursor = req.cursor.as_deref().map(|token| TableCursorCodec::decode(token, hmac_key)).transpose()?;
        if let Some(cur) = &cursor
            && (cur.connection_id != profile.id || cur.table_name != req.table_name
                || cur.schema_name != req.schema_name
                || cur.query_hash.as_ref().is_some_and(|hash| hash != &query_hash))
        {
            return Err(ZqlError::bad_request("分页游标与当前表或查询条件不匹配。"));
        }
        let mut effective_query = req.query.clone();
        let by_pk = effective_query.sorts.is_empty() && !detail.primary_keys.is_empty();
        let seek = cursor.as_ref().filter(|cur| !cur.boundary_values.is_empty());
        let backwards = seek.is_some_and(|c| c.direction == CursorDirection::Prev);
        let effective_offset = cursor.as_ref().and_then(|c| c.offset).or(req.offset).unwrap_or(0);
        if seek.is_none() && effective_offset > 1_000_000 {
            return Err(ZqlError::bad_request("分页偏移量不能超过 1000000。"));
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
                return Err(ZqlError::bad_request("分页主键已变化，请重新查询。"));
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
        let pushed = SqlResultPushdown::wrap_with_offset(
            dialect.as_ref(), &base_sql, &effective_query, numbered, bind_vals.len(),
        )?;
        bind_vals.extend(pushed.bind_values.into_iter().map(CellValue::String));
        let sql_offset = if seek.is_some() { 0 } else { effective_offset };
        let paged_sql = dialect.page_query(&pushed.sql, page_size + 1, sql_offset);

        let started = Instant::now();
        let pooled = self.pools.borrow(profile.id).await?;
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
            (false, Some("只读连接不允许编辑表数据。".into()))
        } else if profile.db_type == DbType::ClickHouse {
            (false, Some("ClickHouse 不支持事务性行内编辑，已禁用编辑。".into()))
        } else if detail.primary_keys.is_empty() {
            (false, Some("该表没有主键，无法安全定位行，已禁用编辑。".into()))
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

        let row_locators: Vec<Option<String>> = if editable && pk_indices.len() == detail.primary_keys.len() {
            raw.rows
                .iter()
                .map(|row| {
                    let keys = pk_indices
                        .iter()
                        .map(|(k, i)| (k.clone(), row.get(*i).cloned().unwrap_or(CellValue::Null)))
                        .collect();
                    RowLocatorCodec::encode(
                        &RowLocatorPayload {
                            connection_id: profile.id,
                            schema_name: req.schema_name.clone(),
                            table_name: req.table_name.clone(),
                            keys,
                        },
                        hmac_key,
                    )
                    .ok()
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
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "TABLE_VIEW".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{} table:{}", profile.id, req.table_name)),
            detail: Some(format!("offset={effective_offset}, rows={}", raw.rows.len())),
            ..Default::default()
        });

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
            return Err(ZqlError::bad_request("行定位令牌与当前表不匹配。"));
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

        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let qualified = dialect.qualified_name(batch.schema_name.as_deref(), &batch.table_name);
        let hmac_key = self.store.crypto().key_bytes();
        let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
        let empty_is_null = profile.db_type.is_oracle_family();
        let started = Instant::now();

        let (session, _tunnel) = self.pools.open_dedicated(profile.id).await?;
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

            for upd in &batch.updates {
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
                    return Err(ZqlError::conflict(
                        ErrorCode::DataEditConflict,
                        format!(
                            "更新冲突：目标行已被其他会话修改或删除（影响行数 {affected}），请刷新后重试。"
                        ),
                    ));
                }
                updated += 1;
            }

            for del in &batch.deletes {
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
                    return Err(ZqlError::conflict(
                        ErrorCode::DataEditConflict,
                        "删除冲突：目标行已不存在或已被修改。",
                    ));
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
                let _ = session.rollback_transaction().await;
                Err(err)
            }
        }
    }

    /// Export table data reusing the exact browse filter/sort query (without pagination).
    pub async fn export_table(&self, req: &TableExportRequest) -> ZqlResult<ExportArtifact> {
        let profile = self.store.get_connection(req.connection_id)?;
        ExecutionGuard::check_production(&profile, req.production_confirmation.as_deref())?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let qualified = dialect.qualified_name(req.schema_name.as_deref(), &req.table_name);
        let base_sql = format!("SELECT * FROM {qualified}");
        let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
        let pushed = SqlResultPushdown::wrap(dialect.as_ref(), &base_sql, &req.query, numbered)?;
        let binds: Vec<CellValue> = pushed
            .bind_values
            .into_iter()
            .map(CellValue::String)
            .collect();
        let max_rows = req.max_rows.unwrap_or(10_000).clamp(1, 100_000);

        let pooled = self.pools.borrow(profile.id).await?;
        let raw = pooled
            .session()
            .execute_query(&pushed.sql, &binds, max_rows, 120, CancellationToken::new())
            .await?;

        let bytes = export_result(
            req.format,
            &raw.columns,
            &raw.rows,
            &ExportOptions {
                csv_bom: req.csv_bom,
                target_table: Some(qualified),
                sheet_name: Some(req.table_name.clone()),
            },
        )?;

        let actor = req.actor.as_deref().unwrap_or("desktop");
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

    /// Export a single read-only SQL query in any of the 6 formats.
    pub async fn export_query(&self, req: &QueryExportRequest) -> ZqlResult<ExportArtifact> {
        self.export_query_cancellable(req, CancellationToken::new()).await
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
                "导出仅接受单条只读查询语句。",
            ));
        }
        ExecutionGuard::check_production(&profile, req.production_confirmation.as_deref())?;

        let bound = params.map(|p| zql_dialects::SqlParameters::bind(
            sql_trimmed, p, profile.db_type == DbType::PostgreSql,
        )).transpose()?;
        let (sql, values) = bound.as_ref().map_or((sql_trimmed, &[][..]), |b| (b.sql.as_str(), b.values.as_slice()));
        let max_rows = req.max_rows.unwrap_or(10_000).clamp(1, 100_000);
        let pooled = self.pools.borrow(profile.id).await?;
        let orig_ns = pooled.session().current_namespace().await.ok().flatten();
        if let Some(ns) = req.schema_name.as_deref().filter(|s| !s.is_empty()) {
            let _ = pooled.session().activate_namespace(ns).await;
        }
        let raw_res = pooled
            .session()
            .execute_query(sql, values, max_rows, 120, cancel)
            .await;
        if let Some(ns) = orig_ns.as_deref() {
            let _ = pooled.session().activate_namespace(ns).await;
        }
        let raw = raw_res?;

        let cols: Vec<ResultColumn> = raw.columns;
        let bytes = export_result(
            req.format,
            &cols,
            &raw.rows,
            &ExportOptions {
                csv_bom: req.csv_bom,
                target_table: req.target_table.clone(),
                sheet_name: Some("QueryResult".into()),
            },
        )?;

        let actor = req.actor.as_deref().unwrap_or("desktop");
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
            return Err(ZqlError::bad_request("行定位令牌与目标表不匹配。"));
        }
        if loc.keys.is_empty() {
            return Err(ZqlError::bad_request("行定位令牌缺少主键值。"));
        }
        Ok(loc)
    }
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
}
