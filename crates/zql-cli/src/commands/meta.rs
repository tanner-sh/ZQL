use serde_json::{Value, json};

use crate::cli::MetaCommand;
use crate::client::{RequestOptions, encode_query_component};
use crate::commands::{
    CommandContext, resolve_conn_and_target, resolve_conn_arg, resolve_connection,
};
use crate::errors::CliResult;
use crate::format::format_tabular;
use crate::i18n::CliMsg;
use crate::types::{
    MetadataObjectItemDto, MetadataResponseDto, ObjectDdlResponseDto, ObjectDetailDto,
    ObjectSearchResponseDto, OutputFormat,
};

pub async fn handle_meta_command(ctx: &CommandContext, action: &MetaCommand) -> CliResult<()> {
    match action {
        MetaCommand::Namespaces { conn, connection } => {
            let conn_ref = resolve_conn_arg(conn.as_deref(), connection.as_deref())?;
            handle_meta_namespaces(ctx, &conn_ref).await
        }
        MetaCommand::Objects {
            conn,
            connection,
            schema,
            object_type,
            keyword,
            page,
            size,
        } => {
            let conn_ref = resolve_conn_arg(conn.as_deref(), connection.as_deref())?;
            handle_meta_objects(
                ctx,
                &conn_ref,
                schema.as_deref(),
                object_type.as_deref(),
                keyword.as_deref(),
                *page,
                *size,
            )
            .await
        }
        MetaCommand::Describe {
            first,
            second,
            connection,
            schema,
        } => {
            let (conn_ref, object) =
                resolve_conn_and_target(first, second.as_deref(), connection.as_deref(), "object")?;
            handle_meta_describe(ctx, &conn_ref, &object, schema.as_deref()).await
        }
        MetaCommand::Ddl {
            first,
            second,
            connection,
            schema,
        } => {
            let (conn_ref, object) =
                resolve_conn_and_target(first, second.as_deref(), connection.as_deref(), "object")?;
            handle_meta_ddl(ctx, &conn_ref, &object, schema.as_deref()).await
        }
        MetaCommand::Search {
            first,
            second,
            connection,
            schema,
            limit,
        } => {
            let (conn_ref, keyword) = resolve_conn_and_target(
                first,
                second.as_deref(),
                connection.as_deref(),
                "keyword",
            )?;
            handle_meta_search(ctx, &conn_ref, &keyword, schema.as_deref(), *limit).await
        }
    }
}

pub async fn handle_meta_namespaces(ctx: &CommandContext, conn_ref: &str) -> CliResult<()> {
    let connection = resolve_connection(&ctx.client, conn_ref).await?;
    let meta: MetadataResponseDto = ctx
        .client
        .request_json(
            &format!("/api/metadata/{}", connection.id),
            &RequestOptions::get(),
        )
        .await?;

    let namespaces = meta
        .namespaces
        .or(meta.schemas)
        .or(meta.catalogs)
        .unwrap_or_default();
    let current = meta.current_schema.as_deref();

    let locale = ctx.locale();
    let headers = if ctx.format.is_human() {
        vec![
            CliMsg::ColNamespace.get(locale).to_string(),
            CliMsg::ColCurrent.get(locale).to_string(),
        ]
    } else {
        vec!["Namespace".to_string(), "Current".to_string()]
    };
    let rows: Vec<Vec<Value>> = namespaces
        .iter()
        .map(|ns| {
            vec![
                Value::String(ns.clone()),
                Value::String(
                    if current == Some(ns.as_str()) {
                        "*"
                    } else {
                        ""
                    }
                    .into(),
                ),
            ]
        })
        .collect();

    let raw = json!({
        "currentSchema": meta.current_schema,
        "namespaces": namespaces,
    });
    println!(
        "{}",
        format_tabular(ctx.format, &headers, &rows, Some(&raw))
    );
    Ok(())
}

pub async fn handle_meta_objects(
    ctx: &CommandContext,
    conn_ref: &str,
    schema: Option<&str>,
    object_type: Option<&str>,
    keyword: Option<&str>,
    page: Option<usize>,
    page_size: Option<usize>,
) -> CliResult<()> {
    let connection = resolve_connection(&ctx.client, conn_ref).await?;
    let wanted_type = object_type.map(|t| t.trim().to_ascii_uppercase());
    let requested_page = page.unwrap_or(0);
    let mut backend_page = if wanted_type.is_some() {
        0
    } else {
        requested_page
    };

    let fetch_page = |p: usize| {
        let mut qs = vec![format!("page={p}")];
        if let Some(s) = schema {
            qs.push(format!("schema={}", encode_query_component(s)));
        }
        if let Some(kw) = keyword {
            qs.push(format!("keyword={}", encode_query_component(kw)));
        }
        if let Some(ps) = page_size {
            qs.push(format!("pageSize={ps}"));
        }
        let path = format!("/api/metadata/{}?{}", connection.id, qs.join("&"));
        async move {
            ctx.client
                .request_json::<MetadataResponseDto>(&path, &RequestOptions::get())
                .await
        }
    };

    let mut meta = fetch_page(backend_page).await?;
    let current_schema = meta.current_schema.clone();
    let mut objects: Vec<MetadataObjectItemDto> = meta.objects;

    if let Some(wanted) = wanted_type {
        let ps = meta.page_size.or(page_size).unwrap_or(200);
        let mut remaining_skip = requested_page.saturating_mul(ps);
        let mut collected = Vec::new();
        loop {
            for item in objects.into_iter() {
                if item.r#type.to_ascii_uppercase().contains(&wanted) {
                    if remaining_skip > 0 {
                        remaining_skip -= 1;
                    } else if collected.len() < ps {
                        collected.push(item);
                    }
                }
            }
            if collected.len() >= ps || !meta.has_more || backend_page >= 1000 {
                break;
            }
            backend_page += 1;
            meta = fetch_page(backend_page).await?;
            if meta.objects.is_empty() {
                break;
            }
            objects = meta.objects;
        }
        objects = collected;
    }

    let locale = ctx.locale();
    let headers = if ctx.format.is_human() {
        vec![
            CliMsg::ColSchema.get(locale).to_string(),
            CliMsg::ColName.get(locale).to_string(),
            CliMsg::ColType.get(locale).to_string(),
            CliMsg::ColRemarks.get(locale).to_string(),
        ]
    } else {
        vec![
            "Schema".to_string(),
            "Name".to_string(),
            "Type".to_string(),
            "Remarks".to_string(),
        ]
    };
    let rows: Vec<Vec<Value>> = objects
        .iter()
        .map(|obj| {
            vec![
                Value::String(
                    obj.schema_name
                        .clone()
                        .or_else(|| current_schema.clone())
                        .unwrap_or_default(),
                ),
                Value::String(obj.name.clone()),
                Value::String(obj.r#type.clone()),
                Value::String(obj.remarks.clone().unwrap_or_default()),
            ]
        })
        .collect();

    let raw = serde_json::to_value(&objects).ok();
    println!(
        "{}",
        format_tabular(ctx.format, &headers, &rows, raw.as_ref())
    );
    Ok(())
}

pub async fn handle_meta_describe(
    ctx: &CommandContext,
    conn_ref: &str,
    object_name: &str,
    explicit_schema: Option<&str>,
) -> CliResult<()> {
    let connection = resolve_connection(&ctx.client, conn_ref).await?;
    let (schema, name) = split_object_name(object_name, explicit_schema);
    let mut qs = vec![format!("objectName={}", encode_query_component(&name))];
    if let Some(s) = schema {
        qs.push(format!("schemaName={}", encode_query_component(&s)));
    }
    let detail: ObjectDetailDto = ctx
        .client
        .request_json(
            &format!(
                "/api/metadata/{}/objects/detail?{}",
                connection.id,
                qs.join("&")
            ),
            &RequestOptions::get(),
        )
        .await?;

    if ctx.format == OutputFormat::Json {
        println!(
            "{}",
            serde_json::to_string_pretty(&detail).unwrap_or_else(|_| "{}".to_string())
        );
        return Ok(());
    }

    let locale = ctx.locale();
    let headers = if ctx.format.is_human() {
        vec![
            CliMsg::ColColumn.get(locale).to_string(),
            CliMsg::ColType.get(locale).to_string(),
            CliMsg::ColNullable.get(locale).to_string(),
            CliMsg::ColKey.get(locale).to_string(),
            CliMsg::ColDefault.get(locale).to_string(),
            CliMsg::ColRemarks.get(locale).to_string(),
        ]
    } else {
        vec![
            "Column".to_string(),
            "Type".to_string(),
            "Nullable".to_string(),
            "Key".to_string(),
            "Default".to_string(),
            "Remarks".to_string(),
        ]
    };
    let rows: Vec<Vec<Value>> = detail
        .columns
        .iter()
        .map(|col| {
            let is_pk = col.primary_key.unwrap_or(false)
                || detail.primary_keys.iter().any(|k| k == &col.name);
            vec![
                Value::String(col.name.clone()),
                Value::String(
                    col.type_name
                        .clone()
                        .or_else(|| col.col_type.clone())
                        .unwrap_or_default(),
                ),
                Value::String(
                    if col.nullable == Some(false) {
                        "NO"
                    } else {
                        "YES"
                    }
                    .into(),
                ),
                Value::String(if is_pk { "PK" } else { "" }.into()),
                Value::String(col.default_value.clone().unwrap_or_default()),
                Value::String(col.remarks.clone().unwrap_or_default()),
            ]
        })
        .collect();

    println!("{}", format_tabular(ctx.format, &headers, &rows, None));
    if ctx.format == OutputFormat::Table && !detail.indexes.is_empty() && !ctx.quiet {
        println!("\n{}", CliMsg::MetaIndexesHeading.get(locale));
        for idx in &detail.indexes {
            let uniq = if idx.unique { "[UNIQUE] " } else { "" };
            println!("  {uniq}{} ({})", idx.name, idx.columns.join(", "));
        }
    }
    Ok(())
}

pub async fn handle_meta_ddl(
    ctx: &CommandContext,
    conn_ref: &str,
    object_name: &str,
    explicit_schema: Option<&str>,
) -> CliResult<()> {
    let connection = resolve_connection(&ctx.client, conn_ref).await?;
    let (schema, name) = split_object_name(object_name, explicit_schema);
    let mut qs = vec![format!("objectName={}", encode_query_component(&name))];
    if let Some(s) = schema {
        qs.push(format!("schemaName={}", encode_query_component(&s)));
    }
    let ddl: ObjectDdlResponseDto = ctx
        .client
        .request_json(
            &format!(
                "/api/metadata/{}/objects/ddl?{}",
                connection.id,
                qs.join("&")
            ),
            &RequestOptions::get(),
        )
        .await?;

    if ctx.format == OutputFormat::Json {
        println!(
            "{}",
            serde_json::to_string_pretty(&ddl).unwrap_or_else(|_| "{}".to_string())
        );
    } else if ctx.format == OutputFormat::Markdown {
        println!("```sql\n{}\n```", ddl.ddl.trim_end());
    } else {
        println!("{}", ddl.ddl.trim_end());
    }
    Ok(())
}

pub async fn handle_meta_search(
    ctx: &CommandContext,
    conn_ref: &str,
    keyword: &str,
    schema: Option<&str>,
    limit: Option<usize>,
) -> CliResult<()> {
    let connection = resolve_connection(&ctx.client, conn_ref).await?;
    let mut qs = vec![format!("keyword={}", encode_query_component(keyword))];
    if let Some(s) = schema {
        qs.push(format!("schema={}", encode_query_component(s)));
    }
    if let Some(lim) = limit {
        qs.push(format!("limit={lim}"));
    }
    let resp: ObjectSearchResponseDto = ctx
        .client
        .request_json(
            &format!("/api/metadata/{}/search?{}", connection.id, qs.join("&")),
            &RequestOptions::get(),
        )
        .await?;
    let items = resp.into_items();

    let locale = ctx.locale();
    let headers = if ctx.format.is_human() {
        vec![
            CliMsg::ColSchema.get(locale).to_string(),
            CliMsg::ColObject.get(locale).to_string(),
            CliMsg::ColType.get(locale).to_string(),
            CliMsg::ColMatchedColumn.get(locale).to_string(),
            CliMsg::ColRemarks.get(locale).to_string(),
        ]
    } else {
        vec![
            "Schema".to_string(),
            "Object".to_string(),
            "Type".to_string(),
            "Matched Column".to_string(),
            "Remarks".to_string(),
        ]
    };
    let rows: Vec<Vec<Value>> = items
        .iter()
        .map(|item| {
            vec![
                Value::String(item.schema_name.clone().unwrap_or_default()),
                Value::String(item.name.clone()),
                Value::String(
                    item.item_type
                        .clone()
                        .or_else(|| item.kind.clone())
                        .unwrap_or_default(),
                ),
                Value::String(item.column_name.clone().unwrap_or_default()),
                Value::String(item.remarks.clone().unwrap_or_default()),
            ]
        })
        .collect();

    let raw = serde_json::to_value(&items).ok();
    println!(
        "{}",
        format_tabular(ctx.format, &headers, &rows, raw.as_ref())
    );
    Ok(())
}

pub fn split_object_name(raw: &str, explicit_schema: Option<&str>) -> (Option<String>, String) {
    if let Some(s) = explicit_schema {
        return (Some(s.to_string()), raw.to_string());
    }
    if let Some(dot) = raw.find('.')
        && dot > 0
        && dot < raw.len() - 1
    {
        return (Some(raw[..dot].to_string()), raw[dot + 1..].to_string());
    }
    (None, raw.to_string())
}
