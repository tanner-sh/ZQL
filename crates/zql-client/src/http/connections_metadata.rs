//! `HttpWorkbenchClient` implementations of [`ConnectionsApi`] and [`MetadataApi`].

use super::HttpWorkbenchClient;
use super::transport::{HttpMethod, HttpRequestSpec};
use crate::{
    ClientFuture, ConnectionsApi, MetadataApi, ObjectPageQuery, ObjectSearchQuery,
    box_client_future,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use zql_core::{
    ActiveOperationsSnapshot, CapabilityReport, CellValue, CompilationError, CompleteSchemaCatalog,
    CompletionCatalog, ConnectionDetail, ConnectionPoolOverview, ConnectionProfile,
    ConnectionRequest, ConnectionTestResponse, DatabaseServerInfo, DbType, ForeignKeyInfo,
    MySqlTableProperties, MySqlTablePropertiesChange, ObjectDetail, ObjectPage, ObjectSearchHit, ObjectSearchResult,
    OracleTableStorage, PoolReapReport, RemotePoolSettings, RoutineInvokeRequest,
    RoutineInvokeResponse, RoutineParameterMeta, SchemaExportResponse, SchemaObjectDetail,
    SchemaObjectKind, SchemaObjectLifecycleRequest, SchemaObjectLifecycleResponse,
    SchemaObjectOperation, SchemaObjectSummary, SqlResult, TableDesignRequest, TableDesignResponse,
    TableLifecycleAction, TestConnectionRequest, ZqlResult,
};

// ── 3. ConnectionsApi ────────────────────────────────────────────────────────

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DraftTestBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    connection_id: Option<i64>,
    #[serde(flatten)]
    base: TestConnectionRequest,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerInfoWire {
    db_type: DbType,
    product_name: String,
    product_version: String,
    driver_name: String,
    #[serde(default, alias = "currentSchema")]
    current_namespace: Option<String>,
    #[serde(default)]
    current_user: Option<String>,
}

impl ConnectionsApi for HttpWorkbenchClient {
    fn list(&self) -> ClientFuture<'_, ZqlResult<Vec<ConnectionProfile>>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(HttpMethod::Get, "/api/connections"))
                .await
        })
    }

    fn get(&self, id: i64) -> ClientFuture<'_, ZqlResult<ConnectionDetail>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/connections/{id}"),
                ))
                .await
        })
    }

    fn create(&self, req: ConnectionRequest) -> ClientFuture<'_, ZqlResult<ConnectionProfile>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/connections").json(&req)?;
            client.send_json(spec).await
        })
    }

    fn update(
        &self,
        id: i64,
        req: ConnectionRequest,
    ) -> ClientFuture<'_, ZqlResult<ConnectionProfile>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Put, format!("/api/connections/{id}"))
                .json(&req)?;
            client.send_json(spec).await
        })
    }

    fn delete(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Delete,
                    format!("/api/connections/{id}"),
                ))
                .await
        })
    }

    fn test_draft(
        &self,
        req: TestConnectionRequest,
        editing_connection_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<ConnectionTestResponse>> {
        let client = self.clone();
        box_client_future(async move {
            let body = DraftTestBody {
                connection_id: editing_connection_id,
                base: req,
            };
            let spec =
                HttpRequestSpec::new(HttpMethod::Post, "/api/connections/test").json(&body)?;
            client.send_json(spec).await
        })
    }

    fn test_saved(&self, id: i64) -> ClientFuture<'_, ZqlResult<ConnectionTestResponse>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Post,
                    format!("/api/connections/{id}/test"),
                ))
                .await
        })
    }

    fn server_info(&self, id: i64) -> ClientFuture<'_, ZqlResult<DatabaseServerInfo>> {
        let client = self.clone();
        box_client_future(async move {
            let wire: ServerInfoWire = client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/connections/{id}/server-info"),
                ))
                .await?;
            Ok(DatabaseServerInfo {
                db_type: wire.db_type,
                product_name: wire.product_name,
                product_version: wire.product_version,
                driver_name: wire.driver_name,
                current_namespace: wire.current_namespace,
                current_user: wire.current_user,
            })
        })
    }

    fn capabilities(&self, id: i64) -> ClientFuture<'_, ZqlResult<CapabilityReport>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/connections/{id}/capabilities"),
                ))
                .await
        })
    }

    fn pool_overview(&self) -> ClientFuture<'_, ZqlResult<ConnectionPoolOverview>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    "/api/connections/pools",
                ))
                .await
        })
    }

    fn pool_settings(&self) -> ClientFuture<'_, ZqlResult<RemotePoolSettings>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    "/api/settings/remote-pool",
                ))
                .await
        })
    }

    fn update_pool_settings(
        &self,
        maximum_pool_size: i32,
    ) -> ClientFuture<'_, ZqlResult<RemotePoolSettings>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Put, "/api/settings/remote-pool")
                .json(&json!({ "maximumPoolSize": maximum_pool_size }))?;
            client.send_json(spec).await
        })
    }

    fn evict_pool(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Delete,
                    format!("/api/connections/{id}/pool"),
                ))
                .await
        })
    }

    fn reap_idle_pools(&self) -> ClientFuture<'_, ZqlResult<PoolReapReport>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Post,
                    "/api/connections/pools/reap",
                ))
                .await
        })
    }

    fn has_active_tasks(&self, id: i64) -> ClientFuture<'_, ZqlResult<bool>> {
        let client = self.clone();
        box_client_future(async move {
            let snap: ActiveOperationsSnapshot = client
                .send_json(
                    HttpRequestSpec::new(HttpMethod::Get, "/api/operations/active")
                        .query("connectionId", id.to_string()),
                )
                .await?;
            Ok(!snap.items.is_empty())
        })
    }
}

// ── 4. MetadataApi ───────────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NamespacesWire {
    #[serde(default)]
    namespaces: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemarksWire {
    #[serde(default)]
    remarks: HashMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DdlWire {
    #[serde(default)]
    ddl: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelationsWire {
    #[serde(default)]
    incoming_foreign_keys: Vec<ForeignKeyInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RowCountWire {
    row_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchWire {
    #[serde(default)]
    items: Vec<ObjectSearchHit>,
    #[serde(default)]
    truncated: bool,
    #[serde(default)]
    total_matched: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DesignResponseWire {
    #[serde(default)]
    sql: Vec<String>,
    #[serde(default)]
    executed: bool,
    #[serde(default)]
    compilation_errors: Vec<CompilationError>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SchemaObjectsPageWire {
    #[serde(default)]
    items: Vec<SchemaObjectSummary>,
    #[serde(default)]
    has_more: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SchemaObjectHeaderWire {
    kind: SchemaObjectKind,
    schema_name: Option<String>,
    name: String,
    #[serde(default)]
    target_table: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DependencyItemWire {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SchemaObjectDetailWire {
    object: SchemaObjectHeaderWire,
    #[serde(default)]
    source: String,
    #[serde(default)]
    structure_version: String,
    #[serde(default)]
    parameters: Vec<RoutineParameterMeta>,
    #[serde(default)]
    target_table: Option<String>,
    #[serde(default)]
    dependencies: Vec<DependencyItemWire>,
    #[serde(default)]
    operations: Vec<SchemaObjectOperation>,
    #[serde(default)]
    compilation_errors: Vec<CompilationError>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TemplateWire {
    #[serde(default)]
    source: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RoutineOutParamWire {
    name: String,
    value: CellValue,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RoutineResultEntryWire {
    result: SqlResult,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RoutineInvokeWire {
    #[serde(default)]
    elapsed_ms: u64,
    #[serde(default)]
    return_value: Option<CellValue>,
    #[serde(default)]
    out_parameters: Vec<RoutineOutParamWire>,
    #[serde(default)]
    results: Vec<RoutineResultEntryWire>,
    #[serde(default)]
    messages: Vec<String>,
    #[serde(default)]
    warnings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportCandidateItemWire {
    kind: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportCandidatesWire {
    #[serde(default)]
    objects: Vec<ExportCandidateItemWire>,
}

fn schema_object_kind_code(kind: SchemaObjectKind) -> &'static str {
    match kind {
        SchemaObjectKind::View => "VIEW",
        SchemaObjectKind::MaterializedView => "MATERIALIZED_VIEW",
        SchemaObjectKind::Sequence => "SEQUENCE",
        SchemaObjectKind::Trigger => "TRIGGER",
        SchemaObjectKind::Procedure => "PROCEDURE",
        SchemaObjectKind::Function => "FUNCTION",
    }
}

fn build_object_key(kind: SchemaObjectKind, schema: Option<&str>, name: &str) -> String {
    format!(
        "{}:{}:{}",
        schema_object_kind_code(kind),
        schema.unwrap_or(""),
        name
    )
}

fn object_confirmation_name(schema: Option<&str>, name: &str) -> String {
    schema
        .filter(|s| !s.is_empty())
        .map_or_else(|| name.to_string(), |s| format!("{s}.{name}"))
}

fn serialize_design_columns_and_indexes(
    req: &TableDesignRequest,
    current: Option<&ObjectDetail>,
) -> (Vec<serde_json::Value>, Vec<serde_json::Value>, Vec<String>) {
    let mut columns: Vec<serde_json::Value> = req
        .columns
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "type": c.type_name,
                "originalName": c.original_name,
                "nullable": c.nullable,
                "defaultValue": c.default_value,
                "deleted": false,
                "remarks": c.remarks,
                "identity": c.auto_increment,
                "primaryKey": c.primary_key,
            })
        })
        .collect();

    let mut indexes: Vec<serde_json::Value> = req
        .indexes
        .iter()
        .map(|i| {
            json!({
                "name": i.name,
                "originalName": i.original_name,
                "columns": i.columns,
                "unique": i.unique,
                "deleted": false,
            })
        })
        .collect();

    // Server requires explicitly flagged `deleted: true` entries for columns/indexes omitted from `req`.
    if let Some(detail) = current {
        for old_col in &detail.columns {
            let still_present = req.columns.iter().any(|c| {
                c.original_name
                    .as_deref()
                    .unwrap_or(&c.name)
                    .eq_ignore_ascii_case(&old_col.name)
            });
            if !still_present {
                columns.push(json!({
                    "name": old_col.name,
                    "originalName": old_col.name,
                    "type": old_col.type_name,
                    "nullable": old_col.nullable,
                    "deleted": true,
                }));
            }
        }
        for old_idx in detail.indexes.iter().filter(|i| !i.primary_key_backing) {
            let still_present = req.indexes.iter().any(|i| {
                i.original_name
                    .as_deref()
                    .unwrap_or(&i.name)
                    .eq_ignore_ascii_case(&old_idx.name)
            });
            if !still_present {
                indexes.push(json!({
                    "name": old_idx.name,
                    "originalName": old_idx.name,
                    "columns": old_idx.columns,
                    "unique": old_idx.unique,
                    "deleted": true,
                }));
            }
        }
    }

    let primary_keys: Vec<String> = req
        .columns
        .iter()
        .filter(|c| c.primary_key)
        .map(|c| c.name.clone())
        .collect();

    (columns, indexes, primary_keys)
}

impl HttpWorkbenchClient {
    async fn fetch_object_detail_internal(
        &self,
        conn_id: i64,
        schema: Option<&str>,
        name: &str,
    ) -> ZqlResult<ObjectDetail> {
        let spec = HttpRequestSpec::new(
            HttpMethod::Get,
            format!("/api/metadata/{conn_id}/objects/detail"),
        )
        .query("objectName", name)
        .query_opt("schemaName", schema.map(ToOwned::to_owned));
        self.send_json(spec).await
    }

    async fn fetch_schema_object_detail_wire(
        &self,
        conn_id: i64,
        kind: SchemaObjectKind,
        schema: Option<&str>,
        name: &str,
    ) -> ZqlResult<SchemaObjectDetailWire> {
        let key = build_object_key(kind, schema, name);
        let spec = HttpRequestSpec::new(
            HttpMethod::Get,
            format!("/api/metadata/{conn_id}/schema-objects/detail"),
        )
        .query("objectKey", key);
        self.send_json(spec).await
    }

    async fn submit_design_change(
        &self,
        conn_id: i64,
        req: TableDesignRequest,
        execute: bool,
    ) -> ZqlResult<TableDesignResponse> {
        let current = self
            .fetch_object_detail_internal(conn_id, req.schema_name.as_deref(), &req.table_name)
            .await
            .ok();
        let structure_version = req
            .expected_structure_version
            .clone()
            .or_else(|| current.as_ref().map(|d| d.structure_version.clone()));
        let (columns, indexes, primary_keys) =
            serialize_design_columns_and_indexes(&req, current.as_ref());
        let confirmation = execute
            .then(|| object_confirmation_name(req.schema_name.as_deref(), &req.table_name));
        let path = if execute {
            format!("/api/metadata/{conn_id}/objects/design/execute")
        } else {
            format!("/api/metadata/{conn_id}/objects/design/preview")
        };
        let spec = HttpRequestSpec::new(HttpMethod::Post, path)
            .prod_confirmation(req.production_confirmation.as_deref())
            .json(&json!({
                "schemaName": req.schema_name,
                "tableName": req.table_name,
                "structureVersion": structure_version,
                "confirmation": confirmation,
                "columns": columns,
                "indexes": indexes,
                "primaryKeys": primary_keys,
            }))?;
        let wire: DesignResponseWire = self.send_json(spec).await?;
        Ok(TableDesignResponse {
            statements: wire.sql,
            executed: wire.executed,
        })
    }

    async fn submit_table_lifecycle(
        &self,
        conn_id: i64,
        action: TableLifecycleAction,
        production_confirmation: Option<String>,
        expected_structure_version: Option<String>,
        execute: bool,
    ) -> ZqlResult<TableDesignResponse> {
        let path = if execute {
            format!("/api/metadata/{conn_id}/tables/lifecycle/execute")
        } else {
            format!("/api/metadata/{conn_id}/tables/lifecycle/preview")
        };

        let (payload, prod_confirm) = match action {
            TableLifecycleAction::Create { design } => {
                let prod = production_confirmation.or_else(|| design.production_confirmation.clone());
                let (columns, indexes, primary_keys) =
                    serialize_design_columns_and_indexes(&design, None);
                let confirmation = execute.then(|| {
                    object_confirmation_name(design.schema_name.as_deref(), &design.table_name)
                });
                (
                    json!({
                        "operation": "CREATE",
                        "schemaName": design.schema_name,
                        "tableName": design.table_name,
                        "confirmation": confirmation,
                        "columns": columns,
                        "indexes": indexes,
                        "primaryKeys": primary_keys,
                    }),
                    prod,
                )
            }
            TableLifecycleAction::Rename {
                schema_name,
                table_name,
                new_table_name,
            } => {
                let structure_version = match expected_structure_version
                    .filter(|v| !v.trim().is_empty())
                {
                    Some(ver) => ver,
                    None => {
                        self.fetch_object_detail_internal(
                            conn_id,
                            schema_name.as_deref(),
                            &table_name,
                        )
                        .await?
                        .structure_version
                    }
                };
                let confirmation =
                    execute.then(|| object_confirmation_name(schema_name.as_deref(), &table_name));
                (
                    json!({
                        "operation": "RENAME",
                        "schemaName": schema_name,
                        "tableName": table_name,
                        "newTableName": new_table_name,
                        "structureVersion": structure_version,
                        "confirmation": confirmation,
                    }),
                    production_confirmation,
                )
            }
            TableLifecycleAction::Drop {
                schema_name,
                table_name,
            } => {
                let structure_version = match expected_structure_version
                    .filter(|v| !v.trim().is_empty())
                {
                    Some(ver) => ver,
                    None => {
                        self.fetch_object_detail_internal(
                            conn_id,
                            schema_name.as_deref(),
                            &table_name,
                        )
                        .await?
                        .structure_version
                    }
                };
                let confirmation =
                    execute.then(|| object_confirmation_name(schema_name.as_deref(), &table_name));
                (
                    json!({
                        "operation": "DROP",
                        "schemaName": schema_name,
                        "tableName": table_name,
                        "structureVersion": structure_version,
                        "confirmation": confirmation,
                    }),
                    production_confirmation,
                )
            }
        };

        let spec = HttpRequestSpec::new(HttpMethod::Post, path)
            .prod_confirmation(prod_confirm.as_deref())
            .json(&payload)?;
        let wire: DesignResponseWire = self.send_json(spec).await?;
        Ok(TableDesignResponse {
            statements: wire.sql,
            executed: wire.executed,
        })
    }

    async fn submit_mysql_properties(
        &self,
        conn_id: i64,
        change: MySqlTablePropertiesChange,
        execute: bool,
    ) -> ZqlResult<TableDesignResponse> {
        let path = if execute {
            format!("/api/metadata/{conn_id}/table-properties/execute")
        } else {
            format!("/api/metadata/{conn_id}/table-properties/preview")
        };
        let confirmation = execute
            .then(|| object_confirmation_name(change.schema_name.as_deref(), &change.table_name));
        let spec = HttpRequestSpec::new(HttpMethod::Post, path)
            .prod_confirmation(change.production_confirmation.as_deref())
            .json(&json!({
                "schemaName": change.schema_name,
                "tableName": change.table_name,
                "engine": change.engine,
                "characterSet": change.charset,
                "collation": change.collation,
                "autoIncrement": change.auto_increment,
                "tableComment": change.table_comment,
                "confirmation": confirmation,
            }))?;
        let wire: DesignResponseWire = self.send_json(spec).await?;
        Ok(TableDesignResponse {
            statements: wire.sql,
            executed: wire.executed,
        })
    }

    async fn submit_schema_object_lifecycle(
        &self,
        conn_id: i64,
        req: SchemaObjectLifecycleRequest,
        target_table: Option<String>,
        expected_structure_version: Option<String>,
        execute: bool,
    ) -> ZqlResult<SchemaObjectLifecycleResponse> {
        let key = build_object_key(req.kind, req.schema_name.as_deref(), &req.name);
        let structure_version = if req.operation != SchemaObjectOperation::Create {
            match expected_structure_version.filter(|v| !v.trim().is_empty()) {
                Some(ver) => Some(ver),
                None => {
                    let current = self
                        .fetch_schema_object_detail_wire(
                            conn_id,
                            req.kind,
                            req.schema_name.as_deref(),
                            &req.name,
                        )
                        .await?;
                    Some(current.structure_version)
                }
            }
        } else {
            None
        };
        let confirmation =
            execute.then(|| object_confirmation_name(req.schema_name.as_deref(), &req.name));
        let path = if execute {
            format!("/api/metadata/{conn_id}/schema-objects/lifecycle/execute")
        } else {
            format!("/api/metadata/{conn_id}/schema-objects/lifecycle/preview")
        };
        let spec = HttpRequestSpec::new(HttpMethod::Post, path)
            .prod_confirmation(req.production_confirmation.as_deref())
            .json(&json!({
                "schemaName": req.schema_name,
                "objectName": req.name,
                "objectKey": key,
                "kind": req.kind,
                "operation": req.operation,
                "source": req.ddl,
                "targetTable": target_table,
                "structureVersion": structure_version,
                "confirmation": confirmation,
            }))?;
        let wire: DesignResponseWire = self.send_json(spec).await?;
        Ok(SchemaObjectLifecycleResponse {
            statements: wire.sql,
            executed: wire.executed,
            compilation_errors: wire.compilation_errors,
        })
    }
}

impl MetadataApi for HttpWorkbenchClient {
    fn namespaces(&self, conn_id: i64) -> ClientFuture<'_, ZqlResult<Vec<String>>> {
        let client = self.clone();
        box_client_future(async move {
            let wire: NamespacesWire = client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/metadata/{conn_id}/namespaces"),
                ))
                .await?;
            Ok(wire.namespaces)
        })
    }

    fn objects_page(
        &self,
        conn_id: i64,
        query: ObjectPageQuery,
    ) -> ClientFuture<'_, ZqlResult<ObjectPage>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Get,
                format!("/api/metadata/{conn_id}/objects"),
            )
            .query_opt("schema", query.schema_name)
            .query_opt("objectType", query.object_type)
            .query_opt("keyword", query.keyword)
            .query("page", query.page.to_string())
            .query("pageSize", query.page_size.max(1).to_string());
            client.send_json(spec).await
        })
    }

    fn complete_schema_catalog(
        &self,
        conn_id: i64,
        schema: Option<String>,
        refresh: bool,
    ) -> ClientFuture<'_, ZqlResult<CompleteSchemaCatalog>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Get,
                format!("/api/metadata/{conn_id}/objects/complete"),
            )
            .query_opt("schemaName", schema)
            .query("refresh", refresh.to_string());
            client.send_json(spec).await
        })
    }

    fn object_remarks(
        &self,
        conn_id: i64,
        schema: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<HashMap<String, String>>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Get,
                format!("/api/metadata/{conn_id}/objects/remarks"),
            )
            .query_opt("schemaName", schema);
            let wire: RemarksWire = client.send_json(spec).await?;
            Ok(wire.remarks)
        })
    }

    fn object_detail(
        &self,
        conn_id: i64,
        schema: Option<String>,
        name: String,
    ) -> ClientFuture<'_, ZqlResult<ObjectDetail>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .fetch_object_detail_internal(conn_id, schema.as_deref(), &name)
                .await
        })
    }

    fn incoming_foreign_keys(
        &self,
        conn_id: i64,
        schema: Option<String>,
        table: String,
    ) -> ClientFuture<'_, ZqlResult<Vec<ForeignKeyInfo>>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Get,
                format!("/api/metadata/{conn_id}/objects/relations"),
            )
            .query("objectName", table)
            .query_opt("schemaName", schema);
            let wire: RelationsWire = client.send_json(spec).await?;
            Ok(wire.incoming_foreign_keys)
        })
    }

    fn object_ddl(
        &self,
        conn_id: i64,
        schema: Option<String>,
        name: String,
    ) -> ClientFuture<'_, ZqlResult<String>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Get,
                format!("/api/metadata/{conn_id}/objects/ddl"),
            )
            .query("objectName", name)
            .query_opt("schemaName", schema);
            let wire: DdlWire = client.send_json(spec).await?;
            Ok(wire.ddl)
        })
    }

    fn object_row_count(
        &self,
        conn_id: i64,
        schema: Option<String>,
        name: String,
        timeout_secs: Option<u64>,
    ) -> ClientFuture<'_, ZqlResult<i64>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Get,
                format!("/api/metadata/{conn_id}/objects/row-count"),
            )
            .query("tableName", name)
            .query_opt("schemaName", schema)
            .query_opt_display("timeoutSecs", timeout_secs);
            let wire: RowCountWire = client.send_json(spec).await?;
            Ok(wire.row_count)
        })
    }

    fn search_objects(
        &self,
        conn_id: i64,
        query: ObjectSearchQuery,
    ) -> ClientFuture<'_, ZqlResult<ObjectSearchResult>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Get,
                format!("/api/metadata/{conn_id}/search"),
            )
            .query("keyword", query.keyword)
            .query_opt("schema", query.schema_name)
            .query("limit", query.limit.max(1).to_string());
            let wire: SearchWire = client.send_json(spec).await?;
            Ok(ObjectSearchResult {
                items: wire.items,
                truncated: wire.truncated,
                total_matched: wire.total_matched,
            })
        })
    }

    fn completion_catalog(
        &self,
        conn_id: i64,
        schema: Option<String>,
        refresh: bool,
    ) -> ClientFuture<'_, ZqlResult<CompletionCatalog>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Get,
                format!("/api/metadata/{conn_id}/completion-catalog"),
            )
            .query_opt("schemaName", schema)
            .query("refresh", refresh.to_string());
            client.send_json(spec).await
        })
    }

    fn mysql_table_properties(
        &self,
        conn_id: i64,
        schema: Option<String>,
        table: String,
    ) -> ClientFuture<'_, ZqlResult<MySqlTableProperties>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Get,
                format!("/api/metadata/{conn_id}/table-properties"),
            )
            .query("objectName", table)
            .query_opt("schemaName", schema);
            client.send_json(spec).await
        })
    }

    fn oracle_table_storage(
        &self,
        conn_id: i64,
        schema: Option<String>,
        table: String,
    ) -> ClientFuture<'_, ZqlResult<OracleTableStorage>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Get,
                format!("/api/metadata/{conn_id}/oracle-storage"),
            )
            .query("objectName", table)
            .query_opt("schemaName", schema);
            client.send_json(spec).await
        })
    }

    fn invalidate_connection(&self, conn_id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Post,
                format!("/api/metadata/{conn_id}/invalidate"),
            )
            .json(&json!({}))?;
            client.send_empty(spec).await
        })
    }

    fn invalidate_schema(
        &self,
        conn_id: i64,
        schema: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Post,
                format!("/api/metadata/{conn_id}/invalidate"),
            )
            .json(&json!({ "schemaName": schema }))?;
            client.send_empty(spec).await
        })
    }

    fn preview_design(
        &self,
        conn_id: i64,
        req: TableDesignRequest,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        let client = self.clone();
        box_client_future(async move { client.submit_design_change(conn_id, req, false).await })
    }

    fn execute_design(
        &self,
        conn_id: i64,
        req: TableDesignRequest,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        let client = self.clone();
        box_client_future(async move { client.submit_design_change(conn_id, req, true).await })
    }

    fn preview_table_lifecycle(
        &self,
        conn_id: i64,
        action: TableLifecycleAction,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        self.preview_table_lifecycle_checked(conn_id, action, None)
    }

    fn preview_table_lifecycle_checked(
        &self,
        conn_id: i64,
        action: TableLifecycleAction,
        expected_structure_version: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .submit_table_lifecycle(conn_id, action, None, expected_structure_version, false)
                .await
        })
    }

    fn execute_table_lifecycle(
        &self,
        conn_id: i64,
        action: TableLifecycleAction,
        production_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        self.execute_table_lifecycle_checked(conn_id, action, production_confirmation, None)
    }

    fn execute_table_lifecycle_checked(
        &self,
        conn_id: i64,
        action: TableLifecycleAction,
        production_confirmation: Option<String>,
        expected_structure_version: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .submit_table_lifecycle(
                    conn_id,
                    action,
                    production_confirmation,
                    expected_structure_version,
                    true,
                )
                .await
        })
    }

    fn preview_mysql_properties(
        &self,
        conn_id: i64,
        change: MySqlTablePropertiesChange,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        let client = self.clone();
        box_client_future(async move {
            client.submit_mysql_properties(conn_id, change, false).await
        })
    }

    fn execute_mysql_properties(
        &self,
        conn_id: i64,
        change: MySqlTablePropertiesChange,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        let client = self.clone();
        box_client_future(async move {
            client.submit_mysql_properties(conn_id, change, true).await
        })
    }

    fn list_schema_objects(
        &self,
        conn_id: i64,
        schema: Option<String>,
        kind: Option<SchemaObjectKind>,
        keyword: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<Vec<SchemaObjectSummary>>> {
        let client = self.clone();
        box_client_future(async move {
            if let Some(k) = kind {
                let mut all = Vec::new();
                let mut page = 0usize;
                loop {
                    let spec = HttpRequestSpec::new(
                        HttpMethod::Get,
                        format!("/api/metadata/{conn_id}/schema-objects"),
                    )
                    .query("kind", schema_object_kind_code(k))
                    .query_opt("schemaName", schema.clone())
                    .query_opt("keyword", keyword.clone())
                    .query("page", page.to_string())
                    .query("pageSize", "500");
                    let chunk: SchemaObjectsPageWire = client.send_json(spec).await?;
                    all.extend(chunk.items);
                    if !chunk.has_more || page >= 20 {
                        break;
                    }
                    page += 1;
                }
                return Ok(all);
            }

            let catalog: CompleteSchemaCatalog = client
                .send_json(
                    HttpRequestSpec::new(
                        HttpMethod::Get,
                        format!("/api/metadata/{conn_id}/objects/complete"),
                    )
                    .query_opt("schemaName", schema),
                )
                .await?;
            let needle = keyword
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase);
            let mut items: Vec<SchemaObjectSummary> = (*catalog.schema_objects).clone();
            if let Some(kw) = needle {
                items.retain(|it| it.name.to_lowercase().contains(&kw));
            }
            Ok(items)
        })
    }

    fn schema_object_detail(
        &self,
        conn_id: i64,
        kind: SchemaObjectKind,
        schema: Option<String>,
        name: String,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectDetail>> {
        let client = self.clone();
        box_client_future(async move {
            let wire = client
                .fetch_schema_object_detail_wire(conn_id, kind, schema.as_deref(), &name)
                .await?;
            Ok(SchemaObjectDetail {
                kind: wire.object.kind,
                schema_name: wire.object.schema_name,
                name: wire.object.name,
                source: wire.source,
                compilation_errors: wire.compilation_errors,
                dependencies: wire.dependencies.into_iter().map(|d| d.name).collect(),
                parameters: wire.parameters,
                operations: wire.operations,
                target_table: wire.target_table.or(wire.object.target_table),
            })
        })
    }

    fn schema_object_template(
        &self,
        conn_id: i64,
        kind: SchemaObjectKind,
        schema: Option<String>,
        name: String,
    ) -> ClientFuture<'_, ZqlResult<String>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Get,
                format!("/api/metadata/{conn_id}/schema-objects/template"),
            )
            .query("kind", schema_object_kind_code(kind))
            .query("objectName", name)
            .query_opt("schemaName", schema);
            let wire: TemplateWire = client.send_json(spec).await?;
            Ok(wire.source)
        })
    }

    fn preview_schema_object_lifecycle(
        &self,
        conn_id: i64,
        req: SchemaObjectLifecycleRequest,
        target_table: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectLifecycleResponse>> {
        self.preview_schema_object_lifecycle_checked(conn_id, req, target_table, None)
    }

    fn preview_schema_object_lifecycle_checked(
        &self,
        conn_id: i64,
        req: SchemaObjectLifecycleRequest,
        target_table: Option<String>,
        expected_structure_version: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectLifecycleResponse>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .submit_schema_object_lifecycle(
                    conn_id,
                    req,
                    target_table,
                    expected_structure_version,
                    false,
                )
                .await
        })
    }

    fn execute_schema_object_lifecycle(
        &self,
        conn_id: i64,
        req: SchemaObjectLifecycleRequest,
        target_table: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectLifecycleResponse>> {
        self.execute_schema_object_lifecycle_checked(conn_id, req, target_table, None)
    }

    fn execute_schema_object_lifecycle_checked(
        &self,
        conn_id: i64,
        req: SchemaObjectLifecycleRequest,
        target_table: Option<String>,
        expected_structure_version: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectLifecycleResponse>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .submit_schema_object_lifecycle(
                    conn_id,
                    req,
                    target_table,
                    expected_structure_version,
                    true,
                )
                .await
        })
    }

    fn invoke_routine(
        &self,
        req: RoutineInvokeRequest,
    ) -> ClientFuture<'_, ZqlResult<RoutineInvokeResponse>> {
        self.invoke_routine_checked(req, None)
    }

    fn invoke_routine_checked(
        &self,
        req: RoutineInvokeRequest,
        expected_structure_version: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<RoutineInvokeResponse>> {
        let client = self.clone();
        box_client_future(async move {
            let key = build_object_key(req.kind, req.schema_name.as_deref(), &req.name);
            let structure_version = match expected_structure_version
                .filter(|v| !v.trim().is_empty())
            {
                Some(ver) => ver,
                None => {
                    client
                        .fetch_schema_object_detail_wire(
                            req.connection_id,
                            req.kind,
                            req.schema_name.as_deref(),
                            &req.name,
                        )
                        .await?
                        .structure_version
                }
            };
            let arguments: Vec<serde_json::Value> = req
                .params
                .into_iter()
                .enumerate()
                .map(|(idx, p)| {
                    let is_null = matches!(p.value, CellValue::Null);
                    json!({
                        "position": (idx + 1) as u32,
                        "name": p.name,
                        "value": if is_null { None } else { Some(p.value.as_display_string()) },
                        "nullValue": is_null,
                        "mode": p.mode,
                    })
                })
                .collect();
            let spec = HttpRequestSpec::new(
                HttpMethod::Post,
                format!("/api/metadata/{}/schema-objects/invoke", req.connection_id),
            )
            .prod_confirmation(req.production_confirmation.as_deref())
            .json(&json!({
                "objectKey": key,
                "structureVersion": structure_version,
                "executionId": req.execution_id,
                "arguments": arguments,
            }))?;
            let wire: RoutineInvokeWire = client.send_json(spec).await?;
            Ok(RoutineInvokeResponse {
                elapsed_ms: wire.elapsed_ms,
                return_value: wire.return_value,
                out_params: wire
                    .out_parameters
                    .into_iter()
                    .map(|p| (p.name, p.value))
                    .collect(),
                result_sets: wire.results.into_iter().map(|r| r.result).collect(),
                output_lines: wire.messages,
                warnings: wire.warnings,
            })
        })
    }

    fn export_schema_ddl(
        &self,
        conn_id: i64,
        schema: Option<String>,
        objects: Option<Vec<String>>,
    ) -> ClientFuture<'_, ZqlResult<SchemaExportResponse>> {
        let client = self.clone();
        box_client_future(async move {
            let candidates: ExportCandidatesWire = client
                .send_json(
                    HttpRequestSpec::new(
                        HttpMethod::Get,
                        format!("/api/metadata/{conn_id}/schema-export/candidates"),
                    )
                    .query_opt("schemaName", schema.clone()),
                )
                .await?;
            let selected: Vec<serde_json::Value> = match objects {
                Some(names) => names
                    .into_iter()
                    .map(|name| {
                        let kind = candidates
                            .objects
                            .iter()
                            .find(|c| c.name.eq_ignore_ascii_case(&name))
                            .map(|c| c.kind.as_str())
                            .unwrap_or("TABLE");
                        json!({ "kind": kind, "name": name })
                    })
                    .collect(),
                None => candidates
                    .objects
                    .into_iter()
                    .map(|c| json!({ "kind": c.kind, "name": c.name }))
                    .collect(),
            };
            let spec = HttpRequestSpec::new(
                HttpMethod::Post,
                format!("/api/metadata/{conn_id}/schema-export"),
            )
            .json(&json!({
                "schemaName": schema,
                "objects": selected,
                "stripDefiner": true,
            }))?;
            client.send_json(spec).await
        })
    }
}
