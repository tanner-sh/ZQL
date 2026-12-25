use crate::drivers::RawObjectSummary;
use crate::i18n::ops::{OpsMsg, format_oracle_table_storage_not_found};
use crate::pool::PoolRegistry;
use zql_core::{
    CellValue, DiagramKeyColumn, DiagramRelation, DiagramTable, ErrorCode, ForeignKeyInfo,
    ObjectDetail, OracleTableStorageInfo, SchemaDiagram, ZqlError, ZqlResult,
};
use zql_dialects::DialectRegistry;
use zql_store::Store;
use moka::future::Cache;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObjectPage {
    pub schema_name: Option<String>,
    pub items: Vec<RawObjectSummary>,
    pub total: usize,
    pub page: usize,
    pub page_size: usize,
    pub has_more: bool,
    pub loaded_keyword: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObjectSearchHit {
    pub kind: String,
    pub schema_name: Option<String>,
    pub name: String,
    pub remarks: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CompletionCatalog {
    pub schema_name: String,
    pub names: Vec<String>,
    pub has_more: bool,
    pub loaded_keyword: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MySqlTableProperties {
    pub engine: Option<String>,
    pub charset: Option<String>,
    pub collation: Option<String>,
    pub auto_increment: Option<i64>,
    pub table_comment: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct OracleTablePartition {
    pub partition_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition_position: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tablespace_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high_value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub num_rows: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct OracleTableStorage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default)]
    pub table_name: String,
    pub tablespace_name: Option<String>,
    pub partitioned: bool,
    #[serde(default)]
    pub temporary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pct_free: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_extent: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_extent: Option<i64>,
    pub num_rows: Option<i64>,
    pub blocks: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partitioning_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subpartitioning_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition_count: Option<i64>,
    #[serde(default)]
    pub partitions: Vec<OracleTablePartition>,
}

impl From<OracleTableStorage> for OracleTableStorageInfo {
    fn from(s: OracleTableStorage) -> Self {
        Self {
            owner: s.owner,
            table_name: s.table_name,
            tablespace_name: s.tablespace_name,
            partitioned: s.partitioned,
            temporary: s.temporary,
            compression: s.compression,
            pct_free: s.pct_free,
            initial_extent: s.initial_extent,
            next_extent: s.next_extent,
            num_rows: s.num_rows,
            blocks: s.blocks,
            partitioning_type: s.partitioning_type,
            subpartitioning_type: s.subpartitioning_type,
            partition_count: s.partition_count,
        }
    }
}

const OBJECTS_CACHE_MAX_BYTES: u64 = 16 * 1024 * 1024;
const DETAIL_CACHE_MAX_BYTES: u64 = 24 * 1024 * 1024;

fn weigh_object_summaries((_, sc): &(i64, String), objs: &Arc<Vec<RawObjectSummary>>) -> u32 {
    let mut bytes = 64usize
        .saturating_add(sc.capacity())
        .saturating_add(objs.capacity().saturating_mul(std::mem::size_of::<RawObjectSummary>()));
    for o in objs.iter() {
        bytes = bytes
            .saturating_add(o.name.capacity())
            .saturating_add(o.object_type.capacity())
            .saturating_add(o.schema_name.as_ref().map_or(0, String::capacity))
            .saturating_add(o.remarks.as_ref().map_or(0, String::capacity));
    }
    bytes.clamp(1, u32::MAX as usize) as u32
}

fn weigh_object_detail((_, sc, tbl): &(i64, String, String), d: &Arc<ObjectDetail>) -> u32 {
    let mut bytes = 128usize
        .saturating_add(sc.capacity())
        .saturating_add(tbl.capacity())
        .saturating_add(d.name.capacity())
        .saturating_add(d.object_type.capacity())
        .saturating_add(d.structure_version.capacity())
        .saturating_add(d.schema_name.as_ref().map_or(0, String::capacity))
        .saturating_add(d.remarks.as_ref().map_or(0, String::capacity))
        .saturating_add(d.columns.capacity().saturating_mul(std::mem::size_of::<zql_core::ColumnInfo>()))
        .saturating_add(d.indexes.capacity().saturating_mul(std::mem::size_of::<zql_core::IndexInfo>()))
        .saturating_add(d.foreign_keys.capacity().saturating_mul(std::mem::size_of::<ForeignKeyInfo>()));
    for c in &d.columns {
        bytes = bytes
            .saturating_add(c.name.capacity())
            .saturating_add(c.type_name.capacity())
            .saturating_add(c.default_value.as_ref().map_or(0, String::capacity))
            .saturating_add(c.remarks.as_ref().map_or(0, String::capacity))
            .saturating_add(c.extra.as_ref().map_or(0, String::capacity));
    }
    for idx in &d.indexes {
        bytes = bytes.saturating_add(idx.name.capacity());
        for col in &idx.columns {
            bytes = bytes.saturating_add(col.capacity());
        }
    }
    for fk in &d.foreign_keys {
        bytes = bytes
            .saturating_add(fk.column.capacity())
            .saturating_add(fk.referenced_table.capacity())
            .saturating_add(fk.referenced_column.capacity());
    }
    bytes.clamp(1, u32::MAX as usize) as u32
}

/// Bounded multi-level metadata cache backed by `moka` (byte-weighted + `Arc` zero-copy hits).
pub struct MetadataCacheService {
    store: Arc<Store>,
    pools: Arc<PoolRegistry>,
    dialects: Arc<DialectRegistry>,
    namespaces_cache: Cache<i64, Vec<String>>,
    objects_cache: Cache<(i64, String), Arc<Vec<RawObjectSummary>>>,
    detail_cache: Cache<(i64, String, String), Arc<ObjectDetail>>,
}

impl MetadataCacheService {
    pub fn new(
        store: Arc<Store>,
        pools: Arc<PoolRegistry>,
        dialects: Arc<DialectRegistry>,
    ) -> Self {
        Self {
            store,
            pools,
            dialects,
            namespaces_cache: Cache::builder()
                .max_capacity(200)
                .time_to_live(Duration::from_secs(300))
                .build(),
            objects_cache: Cache::builder()
                .weigher(weigh_object_summaries)
                .max_capacity(OBJECTS_CACHE_MAX_BYTES)
                .time_to_live(Duration::from_secs(180))
                .support_invalidation_closures()
                .build(),
            detail_cache: Cache::builder()
                .weigher(weigh_object_detail)
                .max_capacity(DETAIL_CACHE_MAX_BYTES)
                .time_to_live(Duration::from_secs(180))
                .support_invalidation_closures()
                .build(),
        }
    }

    pub async fn invalidate_connection(&self, connection_id: i64) {
        self.namespaces_cache.invalidate(&connection_id).await;
        let _ = self
            .objects_cache
            .invalidate_entries_if(move |(cid, _), _| *cid == connection_id);
        let _ = self
            .detail_cache
            .invalidate_entries_if(move |(cid, _, _), _| *cid == connection_id);
        self.objects_cache.run_pending_tasks().await;
        self.detail_cache.run_pending_tasks().await;
    }

    pub async fn invalidate_object(&self, connection_id: i64, schema: Option<&str>, name: &str) {
        let s = schema.unwrap_or("").to_string();
        self.detail_cache
            .invalidate(&(connection_id, s.clone(), name.to_lowercase()))
            .await;
        self.objects_cache.invalidate(&(connection_id, s)).await;
    }

    pub async fn list_namespaces(&self, connection_id: i64) -> ZqlResult<Vec<String>> {
        if let Some(cached) = self.namespaces_cache.get(&connection_id).await {
            return Ok(cached);
        }
        let pooled = self.pools.borrow(connection_id).await?;
        let ns = pooled.session().list_namespaces().await?;
        self.namespaces_cache.insert(connection_id, ns.clone()).await;
        Ok(ns)
    }

    pub async fn list_all_objects_shared(
        &self,
        connection_id: i64,
        schema: Option<&str>,
    ) -> ZqlResult<Arc<Vec<RawObjectSummary>>> {
        let key = (connection_id, schema.unwrap_or("").to_string());
        if let Some(cached) = self.objects_cache.get(&key).await {
            return Ok(cached);
        }
        let pooled = self.pools.borrow(connection_id).await?;
        let objects = Arc::new(pooled.session().list_objects(schema).await?);
        self.objects_cache.insert(key, Arc::clone(&objects)).await;
        Ok(objects)
    }

    pub async fn list_all_objects(
        &self,
        connection_id: i64,
        schema: Option<&str>,
    ) -> ZqlResult<Vec<RawObjectSummary>> {
        let shared = self.list_all_objects_shared(connection_id, schema).await?;
        Ok(Arc::unwrap_or_clone(shared))
    }

    pub async fn list_objects_page(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        keyword: Option<&str>,
        object_type: Option<&str>,
        page: usize,
        page_size: usize,
    ) -> ZqlResult<ObjectPage> {
        let all = self.list_all_objects_shared(connection_id, schema).await?;
        let kw = keyword.unwrap_or("").trim().to_lowercase();
        let kind_filter = object_type.map(|t| t.trim().to_ascii_uppercase());

        let filtered: Vec<&RawObjectSummary> = all
            .iter()
            .filter(|o| {
                let kind_ok = kind_filter
                    .as_deref()
                    .map(|k| o.object_type.eq_ignore_ascii_case(k))
                    .unwrap_or(true);
                let kw_ok = kw.is_empty()
                    || o.name.to_lowercase().contains(&kw)
                    || o.remarks
                        .as_deref()
                        .is_some_and(|r| r.to_lowercase().contains(&kw));
                kind_ok && kw_ok
            })
            .collect();

        let total = filtered.len();
        let ps = page_size.clamp(1, 500);
        let start = page.saturating_mul(ps).min(total);
        let end = (start + ps).min(total);
        let items = filtered[start..end].iter().map(|o| (*o).clone()).collect();
        let has_more = end < total;

        Ok(ObjectPage {
            schema_name: schema.map(Into::into),
            items,
            total,
            page,
            page_size: ps,
            has_more,
            loaded_keyword: kw,
        })
    }

    pub async fn search_objects(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        keyword: &str,
        limit: usize,
    ) -> ZqlResult<Vec<ObjectSearchHit>> {
        let all = self.list_all_objects_shared(connection_id, schema).await?;
        let needle = keyword.trim().to_lowercase();
        let mut hits: Vec<ObjectSearchHit> = all
            .iter()
            .filter(|o| needle.is_empty() || o.name.to_lowercase().contains(&needle))
            .take(limit.clamp(1, 200))
            .map(|o| ObjectSearchHit {
                kind: o.object_type.clone(),
                schema_name: o.schema_name.clone(),
                name: o.name.clone(),
                remarks: o.remarks.clone(),
            })
            .collect();
        hits.sort_by(|a, b| {
            let a_prefix = u8::from(!a.name.to_lowercase().starts_with(&needle));
            let b_prefix = u8::from(!b.name.to_lowercase().starts_with(&needle));
            a_prefix.cmp(&b_prefix).then_with(|| a.name.cmp(&b.name))
        });
        Ok(hits)
    }

    pub async fn completion_catalog(
        &self,
        connection_id: i64,
        schema: Option<&str>,
    ) -> ZqlResult<CompletionCatalog> {
        let all = self.list_all_objects_shared(connection_id, schema).await?;
        let names = all.iter().map(|o| o.name.clone()).collect();
        Ok(CompletionCatalog {
            schema_name: schema.unwrap_or("").to_string(),
            names,
            has_more: false,
            loaded_keyword: String::new(),
        })
    }

    pub async fn object_detail_shared(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        object_name: &str,
    ) -> ZqlResult<Arc<ObjectDetail>> {
        let key = (
            connection_id,
            schema.unwrap_or("").to_string(),
            object_name.to_lowercase(),
        );
        if let Some(cached) = self.detail_cache.get(&key).await {
            return Ok(cached);
        }

        let pooled = self.pools.borrow(connection_id).await?;
        let columns = pooled.session().inspect_columns(schema, object_name).await?;
        let indexes = pooled.session().inspect_indexes(schema, object_name).await?;
        let foreign_keys = pooled
            .session()
            .inspect_foreign_keys(schema, object_name)
            .await?;

        let primary_keys: Vec<String> = columns
            .iter()
            .filter(|c| c.primary_key)
            .map(|c| c.name.clone())
            .collect();

        // Compute deterministic structure_version fingerprint for optimistic table design concurrency
        let version_input = serde_json::to_vec(&(&columns, &indexes, &primary_keys))
            .unwrap_or_default();
        let structure_version = format!("{:x}", Sha256::digest(&version_input));

        let detail = Arc::new(ObjectDetail {
            schema_name: schema.map(Into::into),
            name: object_name.to_string(),
            object_type: "TABLE".into(),
            remarks: None,
            columns,
            primary_keys,
            indexes,
            foreign_keys,
            incoming_foreign_keys: Vec::new(),
            structure_version,
        });
        self.detail_cache.insert(key, Arc::clone(&detail)).await;
        Ok(detail)
    }

    pub async fn object_detail(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        object_name: &str,
    ) -> ZqlResult<ObjectDetail> {
        let shared = self
            .object_detail_shared(connection_id, schema, object_name)
            .await?;
        Ok(Arc::unwrap_or_clone(shared))
    }

    pub async fn object_ddl(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        object_name: &str,
    ) -> ZqlResult<String> {
        let pooled = self.pools.borrow(connection_id).await?;
        if let Some(native) = pooled.session().inspect_ddl(schema, object_name).await?
            && !native.trim().is_empty() {
                return Ok(native);
            }
        drop(pooled);
        // Synthesize DDL from ObjectDetail using the connection's dialect
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let detail = self
            .object_detail_shared(connection_id, schema, object_name)
            .await?;
        let req = zql_core::TableDesignRequest {
            schema_name: schema.map(Into::into),
            table_name: object_name.to_string(),
            columns: detail
                .columns
                .iter()
                .map(|c| zql_core::ColumnDesign {
                    original_name: Some(c.name.clone()),
                    name: c.name.clone(),
                    type_name: c.type_name.clone(),
                    nullable: c.nullable,
                    default_value: c.default_value.clone(),
                    primary_key: c.primary_key,
                    auto_increment: c.auto_increment,
                    remarks: c.remarks.clone(),
                })
                .collect(),
            indexes: detail
                .indexes
                .iter()
                .filter(|i| !i.primary_key_backing)
                .map(|i| zql_core::IndexDesign {
                    original_name: Some(i.name.clone()),
                    name: i.name.clone(),
                    unique: i.unique,
                    columns: i.columns.clone(),
                })
                .collect(),
            expected_structure_version: None,
            production_confirmation: None,
        };
        let stmts = dialect.create_table_sql(schema, object_name, &req)?;
        Ok(stmts.join(";\n") + ";")
    }

    pub async fn schema_diagram(
        &self,
        connection_id: i64,
        schema: Option<&str>,
    ) -> ZqlResult<SchemaDiagram> {
        let objects = self.list_all_objects_shared(connection_id, schema).await?;
        let base_tables: Vec<&RawObjectSummary> = objects
            .iter()
            .filter(|o| o.object_type.eq_ignore_ascii_case("TABLE"))
            .take(150)
            .collect();

        let mut tables = Vec::with_capacity(base_tables.len());
        let mut relations = Vec::new();

        for obj in base_tables {
            let detail = self
                .object_detail_shared(connection_id, obj.schema_name.as_deref().or(schema), &obj.name)
                .await?;
            let fk_cols: HashSet<String> = detail
                .foreign_keys
                .iter()
                .map(|fk| fk.column.to_lowercase())
                .collect();
            for fk in &detail.foreign_keys {
                relations.push(DiagramRelation {
                    constraint_name: fk.name.clone(),
                    from_table: obj.name.clone(),
                    from_column: fk.column.clone(),
                    to_table: fk.referenced_table.clone(),
                    to_column: fk.referenced_column.clone(),
                });
            }
            let key_columns: Vec<DiagramKeyColumn> = detail
                .columns
                .iter()
                .filter(|c| c.primary_key || fk_cols.contains(&c.name.to_lowercase()))
                .map(|c| DiagramKeyColumn {
                    name: c.name.clone(),
                    type_name: Some(c.type_name.clone()),
                    primary_key: c.primary_key,
                    foreign_key: fk_cols.contains(&c.name.to_lowercase()),
                })
                .collect();
            tables.push(DiagramTable {
                name: obj.name.clone(),
                schema_name: obj
                    .schema_name
                    .clone()
                    .or_else(|| schema.map(Into::into))
                    .unwrap_or_default(),
                key_columns,
                column_count: detail.columns.len(),
            });
        }

        Ok(SchemaDiagram {
            schema_name: schema.map(Into::into),
            tables,
            relations,
        })
    }

    pub async fn object_row_count(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        table: &str,
        timeout_secs: u64,
    ) -> ZqlResult<i64> {
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let qualified = dialect.qualified_name(schema, table);
        let sql = format!("SELECT COUNT(*) FROM {qualified}");
        let pooled = self.pools.borrow(connection_id).await?;
        let res = pooled
            .session()
            .execute_query(&sql, &[], 1, timeout_secs.max(1), CancellationToken::new())
            .await
            .map_err(|e| {
                if e.code == zql_core::ErrorCode::SqlTimeout {
                    ZqlError::new(
                        408,
                        zql_core::ErrorCode::RowCountTimeout,
                        OpsMsg::RowCountTimeout.text(),
                    )
                } else {
                    e
                }
            })?;
        let count = res
            .rows
            .first()
            .and_then(|r| r.first())
            .and_then(|v| match v {
                zql_core::CellValue::Int(n) => Some(*n),
                zql_core::CellValue::String(s) => s.parse::<i64>().ok(),
                _ => None,
            })
            .unwrap_or(0);
        Ok(count)
    }

    pub async fn inspect_mysql_table_properties(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        table: &str,
    ) -> ZqlResult<MySqlTableProperties> {
        let profile = self.store.get_connection(connection_id)?;
        if !profile.db_type.is_mysql_compatible() {
            return Err(ZqlError::bad_request(
                OpsMsg::MysqlPropertiesConnectionOnly.text(),
            ));
        }
        let pooled = self.pools.borrow(connection_id).await?;
        let ns_param = schema.map(|s| zql_core::CellValue::String(s.to_string())).unwrap_or(zql_core::CellValue::Null);
        let res = pooled
            .session()
            .execute_query(
                "SELECT ENGINE, TABLE_COLLATION, AUTO_INCREMENT, TABLE_COMMENT FROM information_schema.TABLES \
                 WHERE TABLE_SCHEMA = COALESCE(?, DATABASE()) AND TABLE_NAME = ?",
                &[ns_param, zql_core::CellValue::String(table.to_string())],
                1,
                15,
                CancellationToken::new(),
            )
            .await?;
        let row = res.rows.first();
        let collation = row.and_then(|r| r.get(1)).filter(|v| !v.is_null()).map(|v| v.as_display_string());
        let charset = collation.as_deref().and_then(|c| c.split('_').next()).map(Into::into);
        Ok(MySqlTableProperties {
            engine: row.and_then(|r| r.first()).filter(|v| !v.is_null()).map(|v| v.as_display_string()),
            charset,
            collation,
            auto_increment: row.and_then(|r| r.get(2)).and_then(|v| match v {
                zql_core::CellValue::Int(n) => Some(*n),
                _ => None,
            }),
            table_comment: row.and_then(|r| r.get(3)).filter(|v| !v.is_null()).map(|v| v.as_display_string()),
        })
    }

    pub async fn inspect_oracle_table_storage(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        table: &str,
    ) -> ZqlResult<OracleTableStorage> {
        let profile = self.store.get_connection(connection_id)?;
        if !profile.db_type.is_oracle_family() {
            return Err(ZqlError::bad_request(OpsMsg::OracleStoragePanelOnly.text()));
        }
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let storage_sql = dialect.oracle_table_storage_sql().ok_or_else(|| {
            ZqlError::new(
                501,
                ErrorCode::SchemaObjectOperationUnsupported,
                OpsMsg::DialectStoragePartitionUnsupported.text(),
            )
        })?;

        let schema_param = schema
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| CellValue::String(s.to_string()))
            .unwrap_or(CellValue::Null);
        let table_param = CellValue::String(table.trim().to_string());
        let bind_params = [schema_param, table_param];

        let pooled = self.pools.borrow(connection_id).await?;
        let raw = pooled
            .session()
            .execute_query(storage_sql, &bind_params, 5, 20, CancellationToken::new())
            .await?;

        let row = raw.rows.first().ok_or_else(|| {
            ZqlError::not_found(
                ErrorCode::SchemaObjectNotFound,
                format_oracle_table_storage_not_found(table),
            )
        })?;

        let mut storage = parse_oracle_storage_row(row, table);

        if let Some(part_sql) = dialect.oracle_table_partitions_sql()
            && let Ok(part_raw) = pooled
                .session()
                .execute_query(part_sql, &bind_params, 1000, 20, CancellationToken::new())
                .await
        {
            storage.partitions = part_raw
                .rows
                .iter()
                .filter_map(|r| parse_oracle_partition_row(r))
                .collect();
            if !storage.partitions.is_empty() {
                storage.partitioned = true;
                if storage.partition_count.is_none() {
                    storage.partition_count = Some(storage.partitions.len() as i64);
                }
            }
        }

        Ok(storage)
    }

    /// Return `zql_core::OracleTableStorageInfo` summary directly for Oracle / OceanBase-Oracle / Dameng tables.
    pub async fn inspect_oracle_table_storage_info(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        table: &str,
    ) -> ZqlResult<OracleTableStorageInfo> {
        Ok(self
            .inspect_oracle_table_storage(connection_id, schema, table)
            .await?
            .into())
    }
}

fn cell_str_opt(cell: Option<&CellValue>) -> Option<String> {
    cell.filter(|v| !v.is_null())
        .map(|v| v.as_display_string().trim().to_string())
        .filter(|s| !s.is_empty())
}

fn cell_i64_opt(cell: Option<&CellValue>) -> Option<i64> {
    match cell? {
        CellValue::Int(n) => Some(*n),
        CellValue::Float(f) if f.is_finite() => Some(*f as i64),
        CellValue::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn cell_yes_bool(cell: Option<&CellValue>) -> bool {
    match cell {
        Some(CellValue::Bool(b)) => *b,
        Some(CellValue::Int(n)) => *n != 0,
        Some(CellValue::String(s)) => matches!(
            s.trim().to_ascii_uppercase().as_str(),
            "YES" | "Y" | "TRUE" | "1"
        ),
        _ => false,
    }
}

pub(crate) fn parse_oracle_storage_row(row: &[CellValue], fallback_table: &str) -> OracleTableStorage {
    OracleTableStorage {
        owner: cell_str_opt(row.first()),
        table_name: cell_str_opt(row.get(1)).unwrap_or_else(|| fallback_table.to_string()),
        tablespace_name: cell_str_opt(row.get(2)),
        partitioned: cell_yes_bool(row.get(3)),
        temporary: cell_yes_bool(row.get(4)),
        compression: cell_str_opt(row.get(5)),
        pct_free: cell_i64_opt(row.get(6)),
        initial_extent: cell_i64_opt(row.get(7)),
        next_extent: cell_i64_opt(row.get(8)),
        num_rows: cell_i64_opt(row.get(9)),
        blocks: cell_i64_opt(row.get(10)),
        partitioning_type: cell_str_opt(row.get(11)),
        subpartitioning_type: cell_str_opt(row.get(12)),
        partition_count: cell_i64_opt(row.get(13)),
        partitions: Vec::new(),
    }
}

pub(crate) fn parse_oracle_partition_row(row: &[CellValue]) -> Option<OracleTablePartition> {
    let partition_name = cell_str_opt(row.first())?;
    Some(OracleTablePartition {
        partition_name,
        partition_position: cell_i64_opt(row.get(1)),
        tablespace_name: cell_str_opt(row.get(2)),
        high_value: cell_str_opt(row.get(3)),
        num_rows: cell_i64_opt(row.get(4)),
        compression: cell_str_opt(row.get(5)),
    })
}

pub fn collect_incoming_fks(table: &str, all_fks: &[(String, ForeignKeyInfo)]) -> Vec<ForeignKeyInfo> {
    all_fks
        .iter()
        .filter(|(_, fk)| fk.referenced_table.eq_ignore_ascii_case(table))
        .map(|(_, fk)| fk.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_oracle_table_storage_and_partition_rows() {
        let row = vec![
            CellValue::String("HR".into()),
            CellValue::String("ORDERS".into()),
            CellValue::String("USERS".into()),
            CellValue::String("YES".into()),
            CellValue::String("N".into()),
            CellValue::String("ENABLED".into()),
            CellValue::Int(10),
            CellValue::Int(65536),
            CellValue::Int(1048576),
            CellValue::Int(125000),
            CellValue::Int(4096),
            CellValue::String("RANGE".into()),
            CellValue::String("NONE".into()),
            CellValue::Int(4),
        ];
        let mut storage = parse_oracle_storage_row(&row, "ORDERS");
        assert_eq!(storage.owner.as_deref(), Some("HR"));
        assert_eq!(storage.tablespace_name.as_deref(), Some("USERS"));
        assert!(storage.partitioned);
        assert!(!storage.temporary);
        assert_eq!(storage.num_rows, Some(125000));
        assert_eq!(storage.blocks, Some(4096));
        assert_eq!(storage.partitioning_type.as_deref(), Some("RANGE"));
        assert_eq!(storage.partition_count, Some(4));

        let p_row = vec![
            CellValue::String("P_2025".into()),
            CellValue::Int(1),
            CellValue::String("USERS".into()),
            CellValue::String("TO_DATE('2026-01-01','YYYY-MM-DD')".into()),
            CellValue::Int(50000),
            CellValue::String("DISABLED".into()),
        ];
        let part = parse_oracle_partition_row(&p_row).unwrap();
        assert_eq!(part.partition_name, "P_2025");
        assert_eq!(part.partition_position, Some(1));
        assert_eq!(part.num_rows, Some(50000));
        storage.partitions.push(part);

        let info: OracleTableStorageInfo = storage.into();
        assert_eq!(info.table_name, "ORDERS");
        assert!(info.partitioned);
        assert_eq!(info.partition_count, Some(4));
    }
}
