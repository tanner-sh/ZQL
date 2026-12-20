use crate::drivers::RawObjectSummary;
use crate::pool::PoolRegistry;
use zql_core::{
    DiagramKeyColumn, DiagramRelation, DiagramTable, ForeignKeyInfo, ZqlError, ZqlResult,
    ObjectDetail, SchemaDiagram,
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

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OracleTableStorage {
    pub tablespace_name: Option<String>,
    pub partitioned: bool,
    pub num_rows: Option<i64>,
    pub blocks: Option<i64>,
}

/// Bounded multi-level metadata cache backed by `moka`.
pub struct MetadataCacheService {
    store: Arc<Store>,
    pools: Arc<PoolRegistry>,
    dialects: Arc<DialectRegistry>,
    namespaces_cache: Cache<i64, Vec<String>>,
    objects_cache: Cache<(i64, String), Vec<RawObjectSummary>>,
    detail_cache: Cache<(i64, String, String), ObjectDetail>,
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
                .max_capacity(500)
                .time_to_live(Duration::from_secs(180))
                .support_invalidation_closures()
                .build(),
            detail_cache: Cache::builder()
                .max_capacity(2000)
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

    pub async fn list_all_objects(
        &self,
        connection_id: i64,
        schema: Option<&str>,
    ) -> ZqlResult<Vec<RawObjectSummary>> {
        let key = (connection_id, schema.unwrap_or("").to_string());
        if let Some(cached) = self.objects_cache.get(&key).await {
            return Ok(cached);
        }
        let pooled = self.pools.borrow(connection_id).await?;
        let objects = pooled.session().list_objects(schema).await?;
        self.objects_cache.insert(key, objects.clone()).await;
        Ok(objects)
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
        let all = self.list_all_objects(connection_id, schema).await?;
        let kw = keyword.unwrap_or("").trim().to_lowercase();
        let kind_filter = object_type.map(|t| t.trim().to_ascii_uppercase());

        let filtered: Vec<RawObjectSummary> = all
            .into_iter()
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
        let items = filtered[start..end].to_vec();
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
        let all = self.list_all_objects(connection_id, schema).await?;
        let needle = keyword.trim().to_lowercase();
        let mut hits: Vec<ObjectSearchHit> = all
            .into_iter()
            .filter(|o| needle.is_empty() || o.name.to_lowercase().contains(&needle))
            .take(limit.clamp(1, 200))
            .map(|o| ObjectSearchHit {
                kind: o.object_type,
                schema_name: o.schema_name,
                name: o.name,
                remarks: o.remarks,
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
        let all = self.list_all_objects(connection_id, schema).await?;
        let names = all.into_iter().map(|o| o.name).collect();
        Ok(CompletionCatalog {
            schema_name: schema.unwrap_or("").to_string(),
            names,
            has_more: false,
            loaded_keyword: String::new(),
        })
    }

    pub async fn object_detail(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        object_name: &str,
    ) -> ZqlResult<ObjectDetail> {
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

        let detail = ObjectDetail {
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
        };
        self.detail_cache.insert(key, detail.clone()).await;
        Ok(detail)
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
        // Synthesize DDL from ObjectDetail using the connection's dialect
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let detail = self.object_detail(connection_id, schema, object_name).await?;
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
        let objects = self.list_all_objects(connection_id, schema).await?;
        let base_tables: Vec<RawObjectSummary> = objects
            .into_iter()
            .filter(|o| o.object_type.eq_ignore_ascii_case("TABLE"))
            .take(150)
            .collect();

        let mut tables = Vec::with_capacity(base_tables.len());
        let mut relations = Vec::new();

        for obj in base_tables {
            let detail = self
                .object_detail(connection_id, obj.schema_name.as_deref().or(schema), &obj.name)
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
                name: obj.name,
                schema_name: obj.schema_name.or_else(|| schema.map(Into::into)).unwrap_or_default(),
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
                    ZqlError::new(408, zql_core::ErrorCode::RowCountTimeout, "统计表行数超时，大表请改用估算值。")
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
            return Err(ZqlError::bad_request("表属性管理仅支持 MySQL / MariaDB / OceanBase(MySQL) 连接。"));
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
        _schema: Option<&str>,
        _table: &str,
    ) -> ZqlResult<OracleTableStorage> {
        let profile = self.store.get_connection(connection_id)?;
        if !profile.db_type.is_oracle_family() {
            return Err(ZqlError::bad_request("存储与分区面板仅支持 Oracle / 达梦 / OceanBase(Oracle) 连接。"));
        }
        let _session = self.pools.borrow(connection_id).await?;
        Err(ZqlError::new(501, zql_core::ErrorCode::SchemaObjectOperationUnsupported,
            "当前驱动尚未实现表存储与分区检查。"))
    }
}

pub fn collect_incoming_fks(table: &str, all_fks: &[(String, ForeignKeyInfo)]) -> Vec<ForeignKeyInfo> {
    all_fks
        .iter()
        .filter(|(_, fk)| fk.referenced_table.eq_ignore_ascii_case(table))
        .map(|(_, fk)| fk.clone())
        .collect()
}
