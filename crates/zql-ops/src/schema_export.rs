use crate::i18n::diff_transfer as i18n;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use zql_core::ZqlResult;
use zql_core::schema_export_order::{ExportOrderEdge, ExportOrderNode, order_schema_export};
use zql_engine::EngineHub;
use zql_store::{NewAuditEvent, Store};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaExportItem {
    pub order: usize,
    pub kind: String,
    pub name: String,
    pub depends_on: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaExportResponse {
    pub schema_name: Option<String>,
    pub script: String,
    pub items: Vec<SchemaExportItem>,
    pub cycles: Vec<Vec<String>>,
    pub warnings: Vec<String>,
    pub failed: usize,
}

/// Batch DDL exporter ordering tables & views in deterministic topological FK dependency order.
pub struct SchemaExportService {
    store: Arc<Store>,
    engine: Arc<EngineHub>,
}

impl SchemaExportService {
    pub fn new(store: Arc<Store>, engine: Arc<EngineHub>) -> Self {
        Self { store, engine }
    }

    pub async fn export_schema_ddl(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        selected_names: Option<&[String]>,
        actor: &str,
    ) -> ZqlResult<SchemaExportResponse> {
        let all = self
            .engine
            .metadata
            .list_all_objects(connection_id, schema)
            .await?;
        let objects: Vec<_> = all
            .into_iter()
            .filter(|o| match selected_names {
                Some(sel) if !sel.is_empty() => sel.iter().any(|s| s.eq_ignore_ascii_case(&o.name)),
                _ => true,
            })
            .collect();

        let mut nodes = Vec::with_capacity(objects.len());
        let mut name_to_key: HashMap<String, String> = HashMap::new();
        let mut key_to_schema: HashMap<String, Option<String>> = HashMap::new();
        for o in &objects {
            let key = format!(
                "{}:{}",
                o.object_type.to_ascii_uppercase(),
                o.name.to_lowercase()
            );
            name_to_key.insert(o.name.to_lowercase(), key.clone());
            key_to_schema.insert(key.clone(), o.schema_name.clone());
            nodes.push(ExportOrderNode {
                key,
                kind: o.object_type.to_ascii_uppercase(),
                name: o.name.clone(),
            });
        }

        let mut edges = Vec::new();
        for o in &objects {
            if !o.object_type.eq_ignore_ascii_case("TABLE") {
                continue;
            }
            if let Ok(detail) = self
                .engine
                .metadata
                .object_detail(connection_id, o.schema_name.as_deref().or(schema), &o.name)
                .await
            {
                let Some(dep_key) = name_to_key.get(&o.name.to_lowercase()).cloned() else {
                    continue;
                };
                for fk in &detail.foreign_keys {
                    if let Some(target_key) = name_to_key.get(&fk.referenced_table.to_lowercase()) {
                        edges.push(ExportOrderEdge {
                            dependent: dep_key.clone(),
                            dependency: target_key.clone(),
                        });
                    }
                }
            }
        }

        let ordered = order_schema_export(&nodes, &edges);
        let mut script_parts = Vec::new();
        let mut items = Vec::with_capacity(ordered.ordered.len());
        let mut warnings = Vec::new();
        let mut failed = 0usize;

        for (idx, node) in ordered.ordered.iter().enumerate() {
            let deps = ordered
                .depends_on
                .get(&node.key)
                .cloned()
                .unwrap_or_default();
            items.push(SchemaExportItem {
                order: idx + 1,
                kind: node.kind.clone(),
                name: node.name.clone(),
                depends_on: deps,
            });
            let node_schema = key_to_schema
                .get(&node.key)
                .and_then(|s| s.as_deref())
                .or(schema);
            match self
                .engine
                .metadata
                .object_ddl(connection_id, node_schema, &node.name)
                .await
            {
                Ok(ddl) => {
                    let clean = ddl.trim().trim_end_matches(';');
                    script_parts.push(format!(
                        "-- [{}] {} {}\n{};",
                        idx + 1,
                        node.kind,
                        node.name,
                        clean
                    ));
                }
                Err(e) => {
                    failed += 1;
                    warnings.push(i18n::format_schema_export_ddl_failed(
                        &node.kind, &node.name, &e.message,
                    ));
                }
            }
        }

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "OBJECT_DDL_EXPORT".into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id}")),
            detail: Some(format!("objects={}, failed={failed}", items.len())),
            ..Default::default()
        });

        Ok(SchemaExportResponse {
            schema_name: schema.map(Into::into),
            script: script_parts.join("\n\n"),
            items,
            cycles: ordered.cycles,
            warnings,
            failed,
        })
    }
}
