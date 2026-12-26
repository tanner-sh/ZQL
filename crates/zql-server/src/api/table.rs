use super::*;
use zql_engine::{RowDeleteChange, RowUpdateChange};

fn table_response(page: zql_core::TablePage, request: &TableDataRequest) -> Value {
    let rows: Vec<_> = page
        .rows
        .iter()
        .map(|row| {
            page.columns
                .iter()
                .zip(row)
                .map(|(col, v)| (col.name.clone(), json!(v)))
                .collect::<serde_json::Map<_, _>>()
        })
        .collect();
    let keyset = request.query.sorts.is_empty()
        && !page.primary_keys.is_empty()
        && rows.iter().all(|row| {
            page.primary_keys
                .iter()
                .all(|k| row.get(k).is_some_and(|v| !v.is_null()))
        });
    let mut response = json!(page);
    response["rows"] = json!(rows);
    response["rowKeyTokens"] = json!(page.row_locators);
    response["keyColumns"] = json!(page.primary_keys);
    response["navigationMode"] = json!(if keyset { "KEYSET" } else { "OFFSET" });
    for (col_meta, col) in page
        .columns
        .iter()
        .zip(response["columns"].as_array_mut().into_iter().flatten())
    {
        let col_editable = page.editable
            && !zql_engine::data_edit::is_generated_column(col_meta)
            && !zql_engine::data_edit::is_non_editable_binary_type(&col_meta.type_name);
        col["editable"] = json!(col_editable);
        col["truncated"] = json!(false);
    }
    response
}

pub(super) async fn get_table_data(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(mut request): Query<TableDataRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, request.connection_id, &[Perm::Query])?;
    request.actor = Some(ctx.actor);
    let page = state
        .services
        .engine
        .data_edit
        .browse_table(&request)
        .await?;
    Ok(Json(table_response(page, &request)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FlatTableRequest {
    connection_id: i64,
    schema_name: Option<String>,
    table_name: String,
    cursor: Option<String>,
    page_size: Option<usize>,
    #[serde(flatten)]
    query: TableQuery,
}

pub(super) async fn query_table_data(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(input): Json<FlatTableRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(&state.services.store, input.connection_id, &[Perm::Query])?;
    let request = TableDataRequest {
        connection_id: input.connection_id,
        schema_name: input.schema_name,
        table_name: input.table_name,
        cursor: input.cursor,
        page_size: input.page_size,
        query: input.query,
        actor: Some(ctx.actor),
        offset: None,
    };
    let page = state
        .services
        .engine
        .data_edit
        .browse_table(&request)
        .await?;
    Ok(Json(table_response(page, &request)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RowChange {
    #[serde(rename = "type")]
    kind: String,
    key_token: Option<String>,
    values: Option<HashMap<String, CellValue>>,
    original_values: Option<HashMap<String, CellValue>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ChangeRequest {
    #[serde(flatten)]
    batch: DataChangeBatch,
    changes: Option<Vec<RowChange>>,
    row_locator: Option<String>,
}

impl ChangeRequest {
    fn into_batch(self) -> ApiResult<DataChangeBatch> {
        let mut batch = self.batch;
        if let Some(changes) = self.changes {
            if !batch.inserts.is_empty() || !batch.updates.is_empty() || !batch.deletes.is_empty() {
                return Err(
                    ZqlError::bad_request(ApiMsg::TableChangeCannotMixFormats.text()).into(),
                );
            }
            for change in changes {
                match change.kind.to_ascii_uppercase().as_str() {
                    "INSERT" => batch.inserts.push(change.values.unwrap_or_default()),
                    "UPDATE" | "DELETE" => {
                        let row_locator = change.key_token.ok_or_else(|| {
                            ZqlError::bad_request(ApiMsg::TableChangeMissingKeyToken.text())
                        })?;
                        let original_values = change.original_values.unwrap_or_default();
                        if change.kind.eq_ignore_ascii_case("UPDATE") {
                            batch.updates.push(RowUpdateChange {
                                row_locator,
                                original_values,
                                updates: change.values.unwrap_or_default(),
                            });
                        } else {
                            batch.deletes.push(RowDeleteChange {
                                row_locator,
                                original_values,
                            });
                        }
                    }
                    _ => {
                        return Err(
                            ZqlError::bad_request(ApiMsg::TableChangeUnknownType.text()).into()
                        );
                    }
                }
            }
        }
        if batch.inserts.is_empty() && batch.updates.is_empty() && batch.deletes.is_empty() {
            return Err(ZqlError::bad_request(ApiMsg::TableChangeAtLeastOneRequired.text()).into());
        }
        if batch.inserts.iter().any(HashMap::is_empty)
            || batch
                .updates
                .iter()
                .any(|u| u.updates.is_empty() || u.original_values.is_empty())
            || batch.deletes.iter().any(|d| d.original_values.is_empty())
        {
            return Err(ZqlError::bad_request(ApiMsg::TableChangeMissingValues.text()).into());
        }
        Ok(batch)
    }
}

pub(super) async fn post_data_preview(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<ChangeRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(
        &state.services.store,
        req.batch.connection_id,
        &[Perm::DataWrite],
    )?;
    let batch = req.into_batch()?;
    let preview = state
        .services
        .engine
        .data_edit
        .preview_changes(&batch)
        .await?;
    let mut value = json!(preview);
    value["sql"] = json!(preview.statements);
    Ok(Json(value))
}

pub(super) async fn post_data_commit(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<ChangeRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(
        &state.services.store,
        req.batch.connection_id,
        &[Perm::DataWrite],
    )?;
    let mut batch = req.into_batch()?;
    batch.production_confirmation = batch
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    batch.actor = Some(ctx.actor);
    let editor = &state.services.engine.data_edit;
    let preview = editor.preview_changes(&batch).await?;
    let result = editor.commit_changes(&batch).await?;
    let mut value = json!(result);
    value["sql"] = json!(preview.statements);
    value["affectedRows"] = json!(result.inserted + result.updated + result.deleted);
    Ok(Json(value))
}

pub(super) async fn post_data_conflict_row(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<ChangeRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    let batch = req.batch;
    ctx.require_permissions(
        &state.services.store,
        batch.connection_id,
        &[Perm::Query, Perm::DataWrite],
    )?;
    let token = match (req.row_locator, req.changes.as_deref()) {
        (Some(token), None) => Some(token),
        (None, Some([change])) => change.key_token.clone(),
        _ => None,
    }
    .ok_or_else(|| ZqlError::bad_request(ApiMsg::ConflictRowRequiresKeyToken.text()))?;
    let row = state
        .services
        .engine
        .data_edit
        .fetch_conflict_row(
            batch.connection_id,
            batch.schema_name.as_deref(),
            &batch.table_name,
            &token,
            &ctx.actor,
        )
        .await?;
    Ok(Json(
        json!({"row":row,"found":row.is_some(),"values":row.unwrap_or_default(),"truncated":false}),
    ))
}
