use crate::drivers::{RawObjectSummary, uses_postgres_wire_protocol};
use crate::i18n::ops::{OpsMsg, format_oracle_table_storage_not_found};
use crate::pool::PoolRegistry;
use crate::schema_objects::SchemaObjectSummary;
use futures::stream::{self, StreamExt};
use moka::future::Cache;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use zql_core::{
    CellValue, DbType, DiagramKeyColumn, DiagramRelation, DiagramTable, ErrorCode, ForeignKeyInfo,
    ObjectDetail, OracleTableStorageInfo, SchemaDiagram, SchemaObjectKind, ZqlError, ZqlResult,
};
use zql_dialects::DialectRegistry;
use zql_store::Store;

/// Normalize an optional schema / namespace name into a canonical lowercase cache key.
pub fn normalize_schema_key(schema: Option<&str>) -> String {
    schema
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .unwrap_or_default()
}

fn clean_schema_param(schema: Option<&str>) -> Option<&str> {
    schema.map(str::trim).filter(|s| !s.is_empty())
}

/// Complete `moka`-cached metadata snapshot for a single `(connection_id, schema)`:
/// exposes zero-copy `Arc` slices shared across Resource Explorer, SQL autocomplete/diagnostics,
/// and `⌘P` object search without duplicating `VIEW`/`MATERIALIZED_VIEW` queries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompleteSchemaCatalog {
    pub schema_name: Option<String>,
    /// All tables/views (and materialized views where natively returned) from `objects_cache`.
    pub objects: Arc<Vec<RawObjectSummary>>,
    /// All supported non-table schema objects (`VIEW`, `MATERIALIZED_VIEW`, `SEQUENCE`,
    /// `TRIGGER`, `PROCEDURE`, `FUNCTION`) from `schema_objects_cache`.
    pub schema_objects: Arc<Vec<SchemaObjectSummary>>,
}

impl CompleteSchemaCatalog {
    /// Iterate over base `TABLE` entries in [`Self::objects`].
    pub fn tables(&self) -> impl Iterator<Item = &RawObjectSummary> {
        self.objects
            .iter()
            .filter(|o| o.object_type.eq_ignore_ascii_case("TABLE"))
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty() && self.schema_objects.is_empty()
    }
}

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

/// Paginated object search result carrying exact `limit + 1` truncation detection (R-17).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObjectSearchResult {
    pub items: Vec<ObjectSearchHit>,
    pub truncated: bool,
    pub total_matched: usize,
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

pub(crate) const OBJECTS_CACHE_MAX_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const SCHEMA_OBJECTS_CACHE_MAX_BYTES: u64 = 16 * 1024 * 1024;
const DETAIL_CACHE_MAX_BYTES: u64 = 24 * 1024 * 1024;

fn weigh_object_summaries((_, sc): &(i64, String), objs: &Arc<Vec<RawObjectSummary>>) -> u32 {
    let mut bytes = 64usize.saturating_add(sc.capacity()).saturating_add(
        objs.capacity()
            .saturating_mul(std::mem::size_of::<RawObjectSummary>()),
    );
    for o in objs.iter() {
        bytes = bytes
            .saturating_add(o.name.capacity())
            .saturating_add(o.object_type.capacity())
            .saturating_add(o.schema_name.as_ref().map_or(0, String::capacity))
            .saturating_add(o.remarks.as_ref().map_or(0, String::capacity));
    }
    bytes.clamp(1, u32::MAX as usize) as u32
}

fn weigh_schema_object_summaries(
    (_, sc): &(i64, String),
    objs: &Arc<Vec<SchemaObjectSummary>>,
) -> u32 {
    let mut bytes = 64usize.saturating_add(sc.capacity()).saturating_add(
        objs.capacity()
            .saturating_mul(std::mem::size_of::<SchemaObjectSummary>()),
    );
    for o in objs.iter() {
        bytes = bytes
            .saturating_add(o.name.capacity())
            .saturating_add(o.status.capacity())
            .saturating_add(o.object_key.capacity())
            .saturating_add(o.schema_name.as_ref().map_or(0, String::capacity))
            .saturating_add(o.subtype.as_ref().map_or(0, String::capacity));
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
        .saturating_add(
            d.columns
                .capacity()
                .saturating_mul(std::mem::size_of::<zql_core::ColumnInfo>()),
        )
        .saturating_add(
            d.indexes
                .capacity()
                .saturating_mul(std::mem::size_of::<zql_core::IndexInfo>()),
        )
        .saturating_add(
            d.foreign_keys
                .capacity()
                .saturating_mul(std::mem::size_of::<ForeignKeyInfo>()),
        );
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

fn list_objects_covers_materialized_views(
    db_type: DbType,
    jdbc_url: &str,
    objects: &[RawObjectSummary],
) -> bool {
    matches!(db_type, DbType::PostgreSql | DbType::ClickHouse)
        || uses_postgres_wire_protocol(db_type, jdbc_url)
        || objects.iter().any(|o| {
            o.object_type.eq_ignore_ascii_case("MATERIALIZED_VIEW")
                || o.object_type.eq_ignore_ascii_case("MATERIALIZED VIEW")
        })
}

fn synthesize_schema_objects_from_raw(
    objects: &[RawObjectSummary],
    kind: SchemaObjectKind,
) -> Vec<SchemaObjectSummary> {
    objects
        .iter()
        .filter(|o| match kind {
            SchemaObjectKind::View => o.object_type.eq_ignore_ascii_case("VIEW"),
            SchemaObjectKind::MaterializedView => {
                o.object_type.eq_ignore_ascii_case("MATERIALIZED_VIEW")
                    || o.object_type.eq_ignore_ascii_case("MATERIALIZED VIEW")
            }
            _ => false,
        })
        .map(|o| {
            let object_key = format!(
                "{:?}:{}:{}",
                kind,
                o.schema_name.as_deref().unwrap_or(""),
                o.name
            );
            SchemaObjectSummary {
                kind,
                schema_name: o.schema_name.clone(),
                name: o.name.clone(),
                status: "VALID".into(),
                object_key,
                subtype: None,
            }
        })
        .collect()
}

/// Bounded multi-level metadata cache backed by `moka` (byte-weighted, per-key async
/// single-flight coalescing via `try_get_with`, and `Arc` zero-copy hits).
pub struct MetadataCacheService {
    store: Arc<Store>,
    pools: Arc<PoolRegistry>,
    dialects: Arc<DialectRegistry>,
    namespaces_cache: Cache<i64, Arc<Vec<String>>>,
    objects_cache: Cache<(i64, String), Arc<Vec<RawObjectSummary>>>,
    schema_objects_cache: Cache<(i64, String), Arc<Vec<SchemaObjectSummary>>>,
    detail_cache: Cache<(i64, String, String), Arc<ObjectDetail>>,
    #[cfg(test)]
    namespaces_fetch_count: AtomicUsize,
    #[cfg(test)]
    objects_fetch_count: AtomicUsize,
    #[cfg(test)]
    schema_objects_fetch_count: AtomicUsize,
    #[cfg(test)]
    schema_object_sql_queries: AtomicUsize,
    #[cfg(test)]
    test_fetch_delay: std::sync::Mutex<Option<Duration>>,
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
            schema_objects_cache: Cache::builder()
                .weigher(weigh_schema_object_summaries)
                .max_capacity(SCHEMA_OBJECTS_CACHE_MAX_BYTES)
                .time_to_live(Duration::from_secs(180))
                .support_invalidation_closures()
                .build(),
            detail_cache: Cache::builder()
                .weigher(weigh_object_detail)
                .max_capacity(DETAIL_CACHE_MAX_BYTES)
                .time_to_live(Duration::from_secs(180))
                .support_invalidation_closures()
                .build(),
            #[cfg(test)]
            namespaces_fetch_count: AtomicUsize::new(0),
            #[cfg(test)]
            objects_fetch_count: AtomicUsize::new(0),
            #[cfg(test)]
            schema_objects_fetch_count: AtomicUsize::new(0),
            #[cfg(test)]
            schema_object_sql_queries: AtomicUsize::new(0),
            #[cfg(test)]
            test_fetch_delay: std::sync::Mutex::new(None),
        }
    }

    pub async fn invalidate_connection(&self, connection_id: i64) {
        self.namespaces_cache.invalidate(&connection_id).await;
        let _ = self
            .objects_cache
            .invalidate_entries_if(move |(cid, _), _| *cid == connection_id);
        let _ = self
            .schema_objects_cache
            .invalidate_entries_if(move |(cid, _), _| *cid == connection_id);
        let _ = self
            .detail_cache
            .invalidate_entries_if(move |(cid, _, _), _| *cid == connection_id);
        self.objects_cache.run_pending_tasks().await;
        self.schema_objects_cache.run_pending_tasks().await;
        self.detail_cache.run_pending_tasks().await;
    }

    /// Invalidate cached objects, programmable schema objects, and table details for a single
    /// `(connection_id, schema)` (case-insensitive & trimmed). When `schema` is `None` or blank,
    /// invalidates all schema-scoped caches for `connection_id` while keeping `namespaces_cache`.
    pub async fn invalidate_schema(&self, connection_id: i64, schema: Option<&str>) {
        let norm = normalize_schema_key(schema);
        if norm.is_empty() {
            let _ = self
                .objects_cache
                .invalidate_entries_if(move |(cid, _), _| *cid == connection_id);
            let _ = self
                .schema_objects_cache
                .invalidate_entries_if(move |(cid, _), _| *cid == connection_id);
            let _ = self
                .detail_cache
                .invalidate_entries_if(move |(cid, _, _), _| *cid == connection_id);
        } else {
            self.objects_cache
                .invalidate(&(connection_id, norm.clone()))
                .await;
            self.objects_cache
                .invalidate(&(connection_id, String::new()))
                .await;
            self.schema_objects_cache
                .invalidate(&(connection_id, norm.clone()))
                .await;
            self.schema_objects_cache
                .invalidate(&(connection_id, String::new()))
                .await;
            let norm_for_detail = norm;
            let _ = self
                .detail_cache
                .invalidate_entries_if(move |(cid, sc, _), _| {
                    *cid == connection_id && (sc == &norm_for_detail || sc.is_empty())
                });
        }
        self.objects_cache.run_pending_tasks().await;
        self.schema_objects_cache.run_pending_tasks().await;
        self.detail_cache.run_pending_tasks().await;
    }

    pub async fn invalidate_object(&self, connection_id: i64, schema: Option<&str>, name: &str) {
        let s = normalize_schema_key(schema);
        let obj_lower = name.trim().to_lowercase();
        self.detail_cache
            .invalidate(&(connection_id, s.clone(), obj_lower.clone()))
            .await;
        self.objects_cache
            .invalidate(&(connection_id, s.clone()))
            .await;
        self.schema_objects_cache
            .invalidate(&(connection_id, s.clone()))
            .await;
        if !s.is_empty() {
            self.detail_cache
                .invalidate(&(connection_id, String::new(), obj_lower))
                .await;
            self.objects_cache
                .invalidate(&(connection_id, String::new()))
                .await;
            self.schema_objects_cache
                .invalidate(&(connection_id, String::new()))
                .await;
        }
        self.objects_cache.run_pending_tasks().await;
        self.schema_objects_cache.run_pending_tasks().await;
        self.detail_cache.run_pending_tasks().await;
    }

    pub async fn list_namespaces_shared(&self, connection_id: i64) -> ZqlResult<Arc<Vec<String>>> {
        self.namespaces_cache
            .try_get_with(
                connection_id,
                Box::pin(async {
                    #[cfg(test)]
                    {
                        self.namespaces_fetch_count.fetch_add(1, Ordering::SeqCst);
                        let delay = *self.test_fetch_delay.lock().unwrap();
                        if let Some(d) = delay {
                            tokio::time::sleep(d).await;
                        }
                    }
                    let pooled = self.pools.borrow(connection_id).await?;
                    let ns = pooled.session().list_namespaces().await?;
                    Ok::<Arc<Vec<String>>, ZqlError>(Arc::new(ns))
                }),
            )
            .await
            .map_err(|e| (*e).clone())
    }

    pub async fn list_namespaces(&self, connection_id: i64) -> ZqlResult<Vec<String>> {
        let shared = self.list_namespaces_shared(connection_id).await?;
        Ok(Arc::unwrap_or_clone(shared))
    }

    pub async fn list_all_objects_shared(
        &self,
        connection_id: i64,
        schema: Option<&str>,
    ) -> ZqlResult<Arc<Vec<RawObjectSummary>>> {
        let req_schema = clean_schema_param(schema);
        let key = (connection_id, normalize_schema_key(req_schema));
        self.objects_cache
            .try_get_with(
                key,
                Box::pin(async {
                    #[cfg(test)]
                    {
                        self.objects_fetch_count.fetch_add(1, Ordering::SeqCst);
                        let delay = *self.test_fetch_delay.lock().unwrap();
                        if let Some(d) = delay {
                            tokio::time::sleep(d).await;
                        }
                    }
                    let pooled = self.pools.borrow(connection_id).await?;
                    let objects = pooled.session().list_objects(req_schema).await?;
                    Ok::<Arc<Vec<RawObjectSummary>>, ZqlError>(Arc::new(objects))
                }),
            )
            .await
            .map_err(|e| (*e).clone())
    }

    pub async fn list_all_objects(
        &self,
        connection_id: i64,
        schema: Option<&str>,
    ) -> ZqlResult<Vec<RawObjectSummary>> {
        let shared = self.list_all_objects_shared(connection_id, schema).await?;
        Ok(Arc::unwrap_or_clone(shared))
    }

    /// Fetch and cache all supported non-table schema objects (`VIEW`, `MATERIALIZED_VIEW`,
    /// `SEQUENCE`, `TRIGGER`, `PROCEDURE`, `FUNCTION`) for `(connection_id, normalized_schema)`
    /// with single-flight coalescing. Views (and materialized views on dialects whose
    /// `list_objects` already returns them) are synthesized from `objects_cache` with zero
    /// duplicate database queries.
    pub async fn list_schema_objects_shared(
        &self,
        connection_id: i64,
        schema: Option<&str>,
    ) -> ZqlResult<Arc<Vec<SchemaObjectSummary>>> {
        self.list_schema_objects_shared_with_objects(connection_id, schema, None)
            .await
    }

    async fn list_schema_objects_shared_with_objects(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        prefetched_objects: Option<Arc<Vec<RawObjectSummary>>>,
    ) -> ZqlResult<Arc<Vec<SchemaObjectSummary>>> {
        let req_schema = clean_schema_param(schema);
        let key = (connection_id, normalize_schema_key(req_schema));
        self.schema_objects_cache
            .try_get_with(
                key,
                Box::pin(async {
                    #[cfg(test)]
                    {
                        self.schema_objects_fetch_count
                            .fetch_add(1, Ordering::SeqCst);
                        let delay = *self.test_fetch_delay.lock().unwrap();
                        if let Some(d) = delay {
                            tokio::time::sleep(d).await;
                        }
                    }
                    let profile = self.store.get_connection(connection_id)?;
                    let dialect = self
                        .dialects
                        .dialect_for(profile.db_type, &profile.jdbc_url);
                    let kinds = [
                        SchemaObjectKind::View,
                        SchemaObjectKind::MaterializedView,
                        SchemaObjectKind::Sequence,
                        SchemaObjectKind::Trigger,
                        SchemaObjectKind::Procedure,
                        SchemaObjectKind::Function,
                    ];
                    let supported: Vec<(SchemaObjectKind, &'static str)> = kinds
                        .into_iter()
                        .filter_map(|k| dialect.schema_objects().list_sql(k).map(|sql| (k, sql)))
                        .collect();
                    if supported.is_empty() {
                        return Ok(Arc::new(Vec::new()));
                    }

                    // Reuse `list_all_objects_shared` so `VIEW` (all 11 dialects) and
                    // `MATERIALIZED_VIEW` (PG / ClickHouse / H2-PG / JDBC) are never queried twice.
                    let objects_opt = match prefetched_objects {
                        Some(objs) => Some(objs),
                        None => self
                            .list_all_objects_shared(connection_id, req_schema)
                            .await
                            .ok(),
                    };

                    let mut all = Vec::new();
                    let mut remaining: Vec<(SchemaObjectKind, &'static str)> = Vec::new();
                    if let Some(ref objs) = objects_opt {
                        let covers_matviews = list_objects_covers_materialized_views(
                            profile.db_type,
                            &profile.jdbc_url,
                            objs,
                        );
                        for (kind, sql) in supported {
                            match kind {
                                SchemaObjectKind::View => {
                                    all.extend(synthesize_schema_objects_from_raw(objs, kind));
                                }
                                SchemaObjectKind::MaterializedView if covers_matviews => {
                                    all.extend(synthesize_schema_objects_from_raw(objs, kind));
                                }
                                _ => remaining.push((kind, sql)),
                            }
                        }
                    } else {
                        remaining = supported;
                    }

                    if !remaining.is_empty() {
                        let pooled = self.pools.borrow(connection_id).await?;
                        self.pools.ensure_current(&profile)?;
                        for (kind, list_sql) in remaining {
                            #[cfg(test)]
                            self.schema_object_sql_queries
                                .fetch_add(1, Ordering::SeqCst);

                            let params = if list_sql.contains('?')
                                || list_sql.contains("$1")
                                || list_sql.contains("@P1")
                            {
                                vec![req_schema.map(CellValue::from).unwrap_or(CellValue::Null)]
                            } else {
                                vec![]
                            };
                            let raw = match pooled
                                .session()
                                .execute_query(list_sql, &params, 0, 60, CancellationToken::new())
                                .await
                            {
                                Ok(r) => r,
                                Err(err) => {
                                    tracing::debug!(
                                        connection_id,
                                        kind = ?kind,
                                        error = %err.message,
                                        "skipping schema object kind during explorer auto-load"
                                    );
                                    continue;
                                }
                            };
                            for row in raw.rows {
                                let s_name = row
                                    .first()
                                    .filter(|v| !v.is_null())
                                    .map(|v| v.as_display_string());
                                let name = match row.get(1) {
                                    Some(v) if !v.is_null() => v.as_display_string(),
                                    _ => continue,
                                };
                                let status = row
                                    .get(2)
                                    .filter(|v| !v.is_null())
                                    .map(|v| v.as_display_string())
                                    .unwrap_or_else(|| "VALID".into());
                                let subtype = row
                                    .get(3)
                                    .filter(|v| !v.is_null())
                                    .map(|v| v.as_display_string().trim().to_string())
                                    .filter(|s| !s.is_empty());
                                let object_key = format!(
                                    "{:?}:{}:{}",
                                    kind,
                                    s_name.as_deref().unwrap_or(""),
                                    name
                                );
                                all.push(SchemaObjectSummary {
                                    kind,
                                    schema_name: s_name,
                                    name,
                                    status,
                                    object_key,
                                    subtype,
                                });
                            }
                        }
                    }

                    Ok::<Arc<Vec<SchemaObjectSummary>>, ZqlError>(Arc::new(all))
                }),
            )
            .await
            .map_err(|e| (*e).clone())
    }

    /// Aggregate read-only catalog loader returning both cached `objects` (`TABLE` / `VIEW` /
    /// `MATERIALIZED_VIEW`) and cached `schema_objects` (`VIEW` / `MATERIALIZED_VIEW` /
    /// `SEQUENCE` / `TRIGGER` / `PROCEDURE` / `FUNCTION`) as shared `Arc` slices without
    /// duplicating view/materialized-view queries.
    pub async fn list_complete_schema_catalog(
        &self,
        connection_id: i64,
        schema: Option<&str>,
    ) -> ZqlResult<CompleteSchemaCatalog> {
        let req_schema = clean_schema_param(schema);
        let objects = self
            .list_all_objects_shared(connection_id, req_schema)
            .await?;
        let schema_objects = self
            .list_schema_objects_shared_with_objects(
                connection_id,
                req_schema,
                Some(Arc::clone(&objects)),
            )
            .await?;
        Ok(CompleteSchemaCatalog {
            schema_name: req_schema.map(Into::into),
            objects,
            schema_objects,
        })
    }

    /// On-demand batch table/view comments loader (keeps default `list_objects` fast on large schemas).
    pub async fn list_object_remarks(
        &self,
        connection_id: i64,
        schema: Option<&str>,
    ) -> ZqlResult<HashMap<String, String>> {
        let req_schema = clean_schema_param(schema);
        let pooled = self.pools.borrow(connection_id).await?;
        pooled.session().list_object_remarks(req_schema).await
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

    /// Global object search with exact `limit + 1` truncation detection and prefix-first ranking (R-17).
    pub async fn search_objects_with_truncation(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        keyword: &str,
        limit: usize,
    ) -> ZqlResult<ObjectSearchResult> {
        let all = self.list_all_objects_shared(connection_id, schema).await?;
        let needle = keyword.trim().to_lowercase();
        let clamped_limit = limit.clamp(1, 200);

        let mut matched: Vec<ObjectSearchHit> = all
            .iter()
            .filter(|o| needle.is_empty() || o.name.to_lowercase().contains(&needle))
            .map(|o| ObjectSearchHit {
                kind: o.object_type.clone(),
                schema_name: o.schema_name.clone(),
                name: o.name.clone(),
                remarks: o.remarks.clone(),
            })
            .collect();
        matched.sort_by(|a, b| {
            let a_prefix = u8::from(!a.name.to_lowercase().starts_with(&needle));
            let b_prefix = u8::from(!b.name.to_lowercase().starts_with(&needle));
            a_prefix.cmp(&b_prefix).then_with(|| a.name.cmp(&b.name))
        });

        let total_matched = matched.len();
        let truncated = total_matched > clamped_limit;
        matched.truncate(clamped_limit);
        Ok(ObjectSearchResult {
            items: matched,
            truncated,
            total_matched,
        })
    }

    pub async fn search_objects(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        keyword: &str,
        limit: usize,
    ) -> ZqlResult<Vec<ObjectSearchHit>> {
        Ok(self
            .search_objects_with_truncation(connection_id, schema, keyword, limit)
            .await?
            .items)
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

    /// Cache-only lookup that never borrows a remote pool session (safe to invoke while holding a pool permit).
    pub async fn try_cached_object_detail(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        object_name: &str,
    ) -> Option<Arc<ObjectDetail>> {
        let req_schema = clean_schema_param(schema);
        let key = (
            connection_id,
            normalize_schema_key(req_schema),
            object_name.trim().to_lowercase(),
        );
        self.detail_cache.get(&key).await
    }

    pub async fn object_detail_shared(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        object_name: &str,
    ) -> ZqlResult<Arc<ObjectDetail>> {
        let req_schema = clean_schema_param(schema);
        let key = (
            connection_id,
            normalize_schema_key(req_schema),
            object_name.trim().to_lowercase(),
        );
        self.detail_cache
            .try_get_with(
                key,
                Box::pin(async {
                    let pooled = self.pools.borrow(connection_id).await?;
                    let columns = pooled
                        .session()
                        .inspect_columns(req_schema, object_name)
                        .await?;
                    let indexes = pooled
                        .session()
                        .inspect_indexes(req_schema, object_name)
                        .await?;
                    let foreign_keys = pooled
                        .session()
                        .inspect_foreign_keys(req_schema, object_name)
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

                    Ok::<Arc<ObjectDetail>, ZqlError>(Arc::new(ObjectDetail {
                        schema_name: req_schema.map(Into::into),
                        name: object_name.to_string(),
                        object_type: "TABLE".into(),
                        remarks: None,
                        columns,
                        primary_keys,
                        indexes,
                        foreign_keys,
                        incoming_foreign_keys: Vec::new(),
                        structure_version,
                    }))
                }),
            )
            .await
            .map_err(|e| (*e).clone())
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
            && !native.trim().is_empty()
        {
            return Ok(native);
        }
        drop(pooled);
        // Synthesize DDL from ObjectDetail using the connection's dialect
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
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
        if base_tables.is_empty() {
            return Ok(SchemaDiagram {
                schema_name: schema.map(Into::into),
                tables,
                relations,
            });
        }

        // Fast path: 1-3 schema-wide catalog queries (PostgreSQL, MySQL/MariaDB, MSSQL, SQLite)
        // retrieving columns + foreign keys in bulk without querying unused indexes.
        let batch_schema = clean_schema_param(
            base_tables
                .first()
                .and_then(|o| o.schema_name.as_deref())
                .or(schema),
        );
        let single_schema = base_tables.iter().all(|o| {
            let eff = clean_schema_param(o.schema_name.as_deref().or(schema));
            match (eff, batch_schema) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                (None, None) => true,
                _ => false,
            }
        });
        let batch_res = if single_schema {
            let pooled = self.pools.borrow(connection_id).await?;
            let res = pooled
                .session()
                .inspect_schema_columns_and_fks(batch_schema)
                .await;
            drop(pooled);
            res.ok().flatten()
        } else {
            None
        };

        if let Some((cols_map, fks_map)) = batch_res {
            let cols_ci: HashMap<String, &Vec<zql_core::ColumnInfo>> = cols_map
                .iter()
                .map(|(k, v)| (k.to_lowercase(), v))
                .collect();
            let fks_ci: HashMap<String, &Vec<ForeignKeyInfo>> =
                fks_map.iter().map(|(k, v)| (k.to_lowercase(), v)).collect();

            for obj in base_tables {
                let cols = cols_map
                    .get(&obj.name)
                    .or_else(|| cols_ci.get(&obj.name.to_lowercase()).copied());
                let fks = fks_map
                    .get(&obj.name)
                    .or_else(|| fks_ci.get(&obj.name.to_lowercase()).copied());

                let fk_cols: HashSet<String> = fks
                    .into_iter()
                    .flatten()
                    .map(|fk| fk.column.to_lowercase())
                    .collect();
                for fk in fks.into_iter().flatten() {
                    relations.push(DiagramRelation {
                        constraint_name: fk.name.clone(),
                        from_table: obj.name.clone(),
                        from_column: fk.column.clone(),
                        to_table: fk.referenced_table.clone(),
                        to_column: fk.referenced_column.clone(),
                    });
                }
                let key_columns: Vec<DiagramKeyColumn> = cols
                    .into_iter()
                    .flatten()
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
                    column_count: cols.map_or(0, Vec::len),
                });
            }
        } else {
            // Bounded concurrent fallback for drivers without schema-wide batch inspection
            // (ClickHouse / Oracle / Dameng / H2 external agents).
            // Collect owned task tuples before `stream::iter` so the returned future stays `Send`
            // across `tokio::spawn` / Axum handlers without higher-ranked borrow bounds.
            let concurrency = self.pools.max_pool_size().clamp(1, 4);
            let fallback_tasks: Vec<(usize, String, String, Option<String>)> = base_tables
                .into_iter()
                .enumerate()
                .map(|(idx, obj)| {
                    let eff_schema = obj
                        .schema_name
                        .clone()
                        .or_else(|| schema.map(str::to_string));
                    let display_schema = eff_schema.clone().unwrap_or_default();
                    (idx, obj.name.clone(), display_schema, eff_schema)
                })
                .collect();
            let mut indexed_details: Vec<(usize, String, String, Arc<ObjectDetail>)> =
                Vec::with_capacity(fallback_tasks.len());
            let mut stream = stream::iter(fallback_tasks.into_iter().map(
                |(idx, name, display_schema, eff_schema)| async move {
                    let detail = self
                        .object_detail_shared(connection_id, eff_schema.as_deref(), &name)
                        .await?;
                    Ok::<_, ZqlError>((idx, name, display_schema, detail))
                },
            ))
            .buffer_unordered(concurrency);

            while let Some(res) = stream.next().await {
                indexed_details.push(res?);
            }
            indexed_details.sort_by_key(|(idx, _, _, _)| *idx);

            for (_, obj_name, display_schema, detail) in indexed_details {
                let fk_cols: HashSet<String> = detail
                    .foreign_keys
                    .iter()
                    .map(|fk| fk.column.to_lowercase())
                    .collect();
                for fk in &detail.foreign_keys {
                    relations.push(DiagramRelation {
                        constraint_name: fk.name.clone(),
                        from_table: obj_name.clone(),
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
                    name: obj_name,
                    schema_name: display_schema,
                    key_columns,
                    column_count: detail.columns.len(),
                });
            }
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
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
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
        let ns_param = schema
            .map(zql_core::CellValue::from)
            .unwrap_or(zql_core::CellValue::Null);
        let res = pooled
            .session()
            .execute_query(
                "SELECT ENGINE, TABLE_COLLATION, AUTO_INCREMENT, TABLE_COMMENT FROM information_schema.TABLES \
                 WHERE TABLE_SCHEMA = COALESCE(?, DATABASE()) AND TABLE_NAME = ?",
                &[ns_param, zql_core::CellValue::from(table)],
                1,
                15,
                CancellationToken::new(),
            )
            .await?;
        let row = res.rows.first();
        let collation = row
            .and_then(|r| r.get(1))
            .filter(|v| !v.is_null())
            .map(|v| v.as_display_string());
        let charset = collation
            .as_deref()
            .and_then(|c| c.split('_').next())
            .map(Into::into);
        Ok(MySqlTableProperties {
            engine: row
                .and_then(|r| r.first())
                .filter(|v| !v.is_null())
                .map(|v| v.as_display_string()),
            charset,
            collation,
            auto_increment: row.and_then(|r| r.get(2)).and_then(|v| match v {
                zql_core::CellValue::Int(n) => Some(*n),
                _ => None,
            }),
            table_comment: row
                .and_then(|r| r.get(3))
                .filter(|v| !v.is_null())
                .map(|v| v.as_display_string()),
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
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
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
            .map(CellValue::from)
            .unwrap_or(CellValue::Null);
        let table_param = CellValue::from(table.trim());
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
                .filter_map(parse_oracle_partition_row)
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

pub(crate) fn parse_oracle_storage_row(
    row: &[CellValue],
    fallback_table: &str,
) -> OracleTableStorage {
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

pub fn collect_incoming_fks(
    table: &str,
    all_fks: &[(String, ForeignKeyInfo)],
) -> Vec<ForeignKeyInfo> {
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

    #[test]
    fn normalize_schema_key_trims_and_lowercases_consistently() {
        assert_eq!(normalize_schema_key(None), "");
        assert_eq!(normalize_schema_key(Some("")), "");
        assert_eq!(normalize_schema_key(Some("   ")), "");
        assert_eq!(normalize_schema_key(Some("PUBLIC")), "public");
        assert_eq!(normalize_schema_key(Some("  Sales_Prod  ")), "sales_prod");
        assert_eq!(OBJECTS_CACHE_MAX_BYTES, 64 * 1024 * 1024);
    }

    #[test]
    fn objects_cache_64mib_accommodates_50k_lightweight_tables() {
        let objs: Arc<Vec<RawObjectSummary>> = Arc::new(
            (0..50_000)
                .map(|i| RawObjectSummary {
                    schema_name: Some("public".into()),
                    name: format!("biz_order_detail_{i:05}"),
                    object_type: "TABLE".into(),
                    remarks: None,
                })
                .collect(),
        );
        let weight = u64::from(weigh_object_summaries(&(1, "public".into()), &objs));
        assert!(
            weight < OBJECTS_CACHE_MAX_BYTES,
            "50k lightweight tables weighed {weight} bytes, must fit inside {OBJECTS_CACHE_MAX_BYTES}"
        );
    }

    fn make_sqlite_metadata_env(
        tag: &str,
        setup_sql: &str,
    ) -> (
        Arc<PoolRegistry>,
        Arc<MetadataCacheService>,
        Arc<crate::schema_objects::SchemaObjectService>,
        i64,
        std::path::PathBuf,
    ) {
        let path = std::env::temp_dir().join(format!("zql-meta-{tag}-{}.db", uuid::Uuid::new_v4()));
        if !setup_sql.trim().is_empty() {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(setup_sql).unwrap();
        }
        let url = format!("jdbc:sqlite:{}", path.display());
        let store = Arc::new(Store::open_in_memory("meta-test-key").unwrap());
        let dialects = Arc::new(DialectRegistry::new());
        let pools = Arc::new(PoolRegistry::new(store.clone()));
        let metadata = Arc::new(MetadataCacheService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
        ));
        let schema_objects = Arc::new(crate::schema_objects::SchemaObjectService::new(
            store.clone(),
            pools.clone(),
            dialects,
            metadata.clone(),
        ));
        let conn = store
            .create_connection(&zql_core::ConnectionRequest {
                name: format!("sqlite-{tag}"),
                db_type: DbType::Sqlite,
                jdbc_url: url,
                username: String::new(),
                password: None,
                environment: zql_core::Environment::Dev,
                readonly: false,
                driver_mode: zql_core::DriverMode::Native,
                group_name: None,
                tags: None,
                default_schema: Some("main".into()),
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();
        (pools, metadata, schema_objects, conn.id, path)
    }

    #[tokio::test]
    async fn single_flight_and_case_normalized_schema_cache_coalesce_concurrent_fetches() {
        let (_pools, metadata, _so, cid, path) = make_sqlite_metadata_env(
            "singleflight",
            "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT);\n\
             CREATE VIEW v_users AS SELECT id FROM users;",
        );
        *metadata.test_fetch_delay.lock().unwrap() = Some(Duration::from_millis(40));

        let variants = [
            Some("main"),
            Some("MAIN"),
            Some("  Main  "),
            Some("main"),
            Some("MAIN"),
            Some(" mAiN "),
            Some("main"),
            Some("MAIN"),
        ];
        let futs = variants
            .into_iter()
            .map(|sc| metadata.list_all_objects_shared(cid, sc));
        let results = futures::future::try_join_all(futs).await.unwrap();

        assert_eq!(
            metadata.objects_fetch_count.load(Ordering::SeqCst),
            1,
            "concurrent normalized-key requests must coalesce into a single DB fetch"
        );
        let first = &results[0];
        assert!(
            first
                .iter()
                .any(|o| o.name == "users" && o.object_type == "TABLE")
        );
        assert!(
            first
                .iter()
                .any(|o| o.name == "v_users" && o.object_type == "VIEW")
        );
        for res in &results[1..] {
            assert!(
                Arc::ptr_eq(first, res),
                "all callers must share the exact same Arc"
            );
        }

        // Subsequent hit with another casing also stays cached
        let again = metadata
            .list_all_objects_shared(cid, Some("  mAiN"))
            .await
            .unwrap();
        assert!(Arc::ptr_eq(first, &again));
        assert_eq!(metadata.objects_fetch_count.load(Ordering::SeqCst), 1);

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn complete_catalog_caches_schema_objects_without_duplicate_view_query_and_invalidates_per_schema()
     {
        let aux_path =
            std::env::temp_dir().join(format!("zql-meta-aux-{}.db", uuid::Uuid::new_v4()));
        {
            let aux_conn = rusqlite::Connection::open(&aux_path).unwrap();
            aux_conn
                .execute_batch(
                    "CREATE TABLE orders (aux_id INTEGER PRIMARY KEY, aux_note TEXT);\n\
                     CREATE VIEW v_aux_orders AS SELECT aux_id FROM orders;",
                )
                .unwrap();
        }
        let main_sql = "CREATE TABLE orders (id INTEGER PRIMARY KEY, total INTEGER);\n\
             CREATE VIEW v_orders AS SELECT id FROM orders;\n\
             CREATE TRIGGER trg_orders AFTER INSERT ON orders BEGIN SELECT 1; END;";
        let (pools, metadata, schema_objects, cid, main_path) =
            make_sqlite_metadata_env("complete_catalog", main_sql);

        // Attach the secondary SQLite database onto the warm pooled session so `aux` schema is live
        {
            let aux_escaped = aux_path.display().to_string().replace('\'', "''");
            let pooled = pools.borrow(cid).await.unwrap();
            pooled
                .session()
                .execute_update(
                    &format!("ATTACH DATABASE '{aux_escaped}' AS aux"),
                    &[],
                    5,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
        }

        // 1. Load complete catalog for `main`
        let cat_main = metadata
            .list_complete_schema_catalog(cid, Some("main"))
            .await
            .unwrap();
        assert_eq!(cat_main.tables().count(), 1);
        assert!(
            cat_main
                .objects
                .iter()
                .any(|o| o.name == "orders" && o.object_type == "TABLE")
        );
        assert!(
            cat_main
                .objects
                .iter()
                .any(|o| o.name == "v_orders" && o.object_type == "VIEW")
        );
        assert!(
            cat_main
                .schema_objects
                .iter()
                .any(|o| o.kind == SchemaObjectKind::View && o.name == "v_orders")
        );
        assert!(
            cat_main
                .schema_objects
                .iter()
                .any(|o| o.kind == SchemaObjectKind::Trigger && o.name == "trg_orders")
        );
        // SQLite supports View + Trigger in `SchemaObjectSql`; because View is synthesized from
        // `objects`, only Trigger (1 SQL query) should have executed against SQLite!
        assert_eq!(
            metadata.schema_object_sql_queries.load(Ordering::SeqCst),
            1,
            "VIEW must be synthesized from list_objects without running a duplicate SQL query"
        );

        // 2. SchemaObjectService::list_all_supported hits the exact same `moka` cache
        let so_shared = schema_objects
            .list_all_supported_shared(cid, Some("  MAIN "))
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&cat_main.schema_objects, &so_shared));
        assert_eq!(
            metadata.schema_objects_fetch_count.load(Ordering::SeqCst),
            1
        );

        let filtered = schema_objects
            .list_all_supported(cid, Some("main"), Some("trg"))
            .await
            .unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "trg_orders");
        assert_eq!(
            metadata.schema_objects_fetch_count.load(Ordering::SeqCst),
            1
        );

        // 3. Load `aux` attached schema & inspect its columns via `object_detail_shared`
        let cat_aux = metadata
            .list_complete_schema_catalog(cid, Some("aux"))
            .await
            .unwrap();
        assert!(cat_aux.objects.iter().any(|o| o.name == "orders"));
        assert!(cat_aux.objects.iter().any(|o| o.name == "v_aux_orders"));
        let aux_detail = metadata
            .object_detail_shared(cid, Some("AUX"), "orders")
            .await
            .unwrap();
        let aux_cols: Vec<&str> = aux_detail.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(aux_cols, vec!["aux_id", "aux_note"]);

        let fetches_before_inv = metadata.objects_fetch_count.load(Ordering::SeqCst);
        let so_fetches_before_inv = metadata.schema_objects_fetch_count.load(Ordering::SeqCst);

        // 4. `invalidate_schema(cid, Some("MAIN"))` evicts `main` ONLY, keeping `aux` hot!
        metadata.invalidate_schema(cid, Some("MAIN")).await;
        let cat_aux_still_cached = metadata
            .list_complete_schema_catalog(cid, Some("aux"))
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&cat_aux.objects, &cat_aux_still_cached.objects));
        assert!(Arc::ptr_eq(
            &cat_aux.schema_objects,
            &cat_aux_still_cached.schema_objects
        ));
        assert_eq!(
            metadata.objects_fetch_count.load(Ordering::SeqCst),
            fetches_before_inv
        );
        assert_eq!(
            metadata.schema_objects_fetch_count.load(Ordering::SeqCst),
            so_fetches_before_inv
        );

        // `main` must refetch after `invalidate_schema`
        let cat_main_reloaded = metadata
            .list_complete_schema_catalog(cid, Some("main"))
            .await
            .unwrap();
        assert!(!Arc::ptr_eq(&cat_main.objects, &cat_main_reloaded.objects));
        assert!(!Arc::ptr_eq(
            &cat_main.schema_objects,
            &cat_main_reloaded.schema_objects
        ));
        assert_eq!(
            metadata.objects_fetch_count.load(Ordering::SeqCst),
            fetches_before_inv + 1
        );
        assert_eq!(
            metadata.schema_objects_fetch_count.load(Ordering::SeqCst),
            so_fetches_before_inv + 1
        );

        // 5. `invalidate_connection(cid)` evicts BOTH `main` and `aux`
        metadata.invalidate_connection(cid).await;
        let cat_aux_reloaded = metadata
            .list_complete_schema_catalog(cid, Some("aux"))
            .await
            .unwrap();
        assert!(!Arc::ptr_eq(&cat_aux.objects, &cat_aux_reloaded.objects));
        assert!(!Arc::ptr_eq(
            &cat_aux.schema_objects,
            &cat_aux_reloaded.schema_objects
        ));

        let _ = std::fs::remove_file(main_path);
        let _ = std::fs::remove_file(aux_path);
    }

    #[tokio::test]
    async fn schema_diagram_batch_fast_path_extracts_tables_pks_and_fks() {
        let db_path =
            std::env::temp_dir().join(format!("zql-er-batch-{}.db", uuid::Uuid::new_v4()));
        {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "PRAGMA foreign_keys = ON;
                 CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, bio TEXT);
                 CREATE TABLE orders (
                     id INTEGER PRIMARY KEY,
                     user_id INTEGER NOT NULL REFERENCES users(id),
                     total REAL
                 );",
            )
            .unwrap();
        }
        let store = Arc::new(Store::open_in_memory("test-master-key").unwrap());
        let dialects = Arc::new(DialectRegistry::default());
        let pools = Arc::new(PoolRegistry::new(store.clone()));
        let metadata = MetadataCacheService::new(store.clone(), pools, dialects);
        let conn = store
            .create_connection(&zql_core::ConnectionRequest {
                name: "er-sqlite".into(),
                db_type: DbType::Sqlite,
                jdbc_url: format!("jdbc:sqlite:{}", db_path.display()),
                username: String::new(),
                password: None,
                environment: zql_core::Environment::Dev,
                readonly: false,
                driver_mode: Default::default(),
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();

        fn assert_send<T: std::future::Future + Send>(fut: T) -> T {
            fut
        }
        let diagram = assert_send(metadata.schema_diagram(conn.id, Some("main")))
            .await
            .unwrap();
        assert_eq!(diagram.tables.len(), 2);
        let orders = diagram.tables.iter().find(|t| t.name == "orders").unwrap();
        assert_eq!(orders.column_count, 3);
        assert_eq!(orders.key_columns.len(), 2);
        assert!(
            orders
                .key_columns
                .iter()
                .any(|c| c.name == "id" && c.primary_key)
        );
        assert!(
            orders
                .key_columns
                .iter()
                .any(|c| c.name == "user_id" && c.foreign_key)
        );
        assert_eq!(diagram.relations.len(), 1);
        assert_eq!(diagram.relations[0].from_table, "orders");
        assert_eq!(diagram.relations[0].from_column, "user_id");
        assert_eq!(diagram.relations[0].to_table, "users");
        assert_eq!(diagram.relations[0].to_column, "id");

        let _ = std::fs::remove_file(db_path);
    }

    #[tokio::test]
    async fn search_objects_with_truncation_ranks_prefix_matches_and_reports_exact_truncation() {
        let path = std::env::temp_dir().join(format!("zql-search-{}.db", uuid::Uuid::new_v4()));
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE z_item_alpha (id INT);\
                 CREATE TABLE a_item_beta (id INT);\
                 CREATE TABLE item_primary (id INT);\
                 CREATE TABLE item_secondary (id INT);",
            )
            .unwrap();
        }
        let store = Arc::new(Store::open_in_memory("search-trunc-key").unwrap());
        let dialects = Arc::new(DialectRegistry::new());
        let pools = Arc::new(PoolRegistry::new(store.clone()));
        let metadata = MetadataCacheService::new(store.clone(), pools, dialects);
        let cid = store
            .create_connection(&zql_core::ConnectionRequest {
                name: "search-sqlite".into(),
                db_type: DbType::Sqlite,
                jdbc_url: format!("jdbc:sqlite:{}", path.display()),
                username: String::new(),
                password: None,
                environment: zql_core::Environment::Dev,
                readonly: false,
                driver_mode: zql_core::DriverMode::Native,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap()
            .id;

        // 4 matches total, limit 2 -> truncated = true, prefix matches ranked first (R-17)
        let res = metadata
            .search_objects_with_truncation(cid, Some("main"), "item", 2)
            .await
            .unwrap();
        assert!(res.truncated);
        assert_eq!(res.total_matched, 4);
        assert_eq!(res.items.len(), 2);
        assert_eq!(res.items[0].name, "item_primary");
        assert_eq!(res.items[1].name, "item_secondary");

        // Exact boundary limit == total_matched -> truncated = false
        let exact = metadata
            .search_objects_with_truncation(cid, Some("main"), "item", 4)
            .await
            .unwrap();
        assert!(!exact.truncated);
        assert_eq!(exact.items.len(), 4);

        let _ = std::fs::remove_file(path);
    }
}
