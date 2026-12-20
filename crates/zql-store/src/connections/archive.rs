//! 与 MyDataDev v1 归档互操作。原生 ZQL 归档使用独立的封装格式。
use super::*;
use crate::{ConfigArchiveHeader, NewAuditEvent};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use zql_core::McpAccessLevel;

#[derive(Serialize, Deserialize)]
pub struct Envelope {
    #[serde(flatten)]
    header: ConfigArchiveHeader,
    cipher: String,
    payload: String,
}

#[derive(Deserialize)]
struct Payload {
    connections: Vec<ConnectionRequest>,
    mcp: Option<Agents>,
}
#[derive(Deserialize)]
struct Agents {
    agents: Vec<Agent>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Agent {
    agent_id: String,
    key_hash: String,
    enabled: bool,
    allow_production: bool,
    allow_connection_management: bool,
    grants: Vec<Grant>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Grant {
    connection_name: String,
    access_level: McpAccessLevel,
}

fn check_passphrase(pass: &str) -> ZqlResult<()> {
    if !(12..=200).contains(&pass.chars().count()) || pass.trim().is_empty() {
        return Err(ZqlError::bad_request("请输入 12 到 200 位归档口令。"));
    }
    Ok(())
}

impl Store {
    fn archive_agents(&self, names: &HashMap<i64, String>) -> ZqlResult<Value> {
        let settings = self.get_mcp_settings()?;
        let mut limits = json!(settings);
        if let Some(o) = limits.as_object_mut() {
            for key in [
                "enabled",
                "createdAt",
                "updatedAt",
                "scriptMaxConcurrentPerConnection",
            ] {
                o.remove(key);
            }
        }
        limits["maxScriptsPerConnection"] = json!(settings.script_max_concurrent_per_connection);
        let mut agents = vec![];
        for a in self.list_mcp_agents()? {
            let hash: String = self
                .lock_conn()?
                .query_row(
                    "SELECT key_hash FROM mcp_agent WHERE agent_id=?1",
                    params![a.agent_id],
                    |r| r.get(0),
                )
                .map_err(sqlite_err)?;
            let grants: Vec<_> = a
                .connections
                .iter()
                .filter_map(|g| {
                    names
                        .get(&g.connection_id)
                        .map(|name| json!({"connectionName":name,"accessLevel":g.access_level}))
                })
                .collect();
            agents.push(json!({"agentId":a.agent_id,"keyHash":hash,"enabled":a.enabled,"allowProduction":a.allow_production,"allowConnectionManagement":a.allow_connection_management,"grants":grants}));
        }
        Ok(json!({"enabled":settings.enabled,"limits":limits,"agents":agents}))
    }
    pub fn export_legacy_archive(
        &self,
        actor: &str,
        pass: &str,
        ids: &[i64],
        include_mcp: bool,
    ) -> ZqlResult<Envelope> {
        check_passphrase(pass)?;
        let selected: HashMap<_, _> = self
            .list_connections()?
            .into_iter()
            .filter(|c| ids.is_empty() || ids.contains(&c.id))
            .map(|c| (c.id, c.name))
            .collect();
        if selected.is_empty() || ids.iter().any(|id| !selected.contains_key(id)) {
            return Err(ZqlError::bad_request("没有可导出的连接或所选连接不存在。"));
        }
        let ids: Vec<_> = selected.keys().copied().collect();
        let connections = self.archive_connections(Some(&ids))?;
        let mcp = if include_mcp {
            Some(self.archive_agents(&selected)?)
        } else {
            None
        };
        let payload = json!({"exportedAt":Utc::now(),"exportedBy":actor,"sourceVersion":env!("CARGO_PKG_VERSION"),"connections":connections,"mcp":mcp});
        let archive = ConfigArchiveCrypto::encrypt_legacy(&payload.to_string(), pass)?;
        for (id, name) in selected {
            self.append_audit_log(&NewAuditEvent {
                actor: actor.into(),
                action: "CONNECTION_ARCHIVE_EXPORT".into(),
                connection_id: Some(id),
                target: Some(name),
                ..Default::default()
            })?;
        }
        Ok(Envelope {
            header: archive.header,
            cipher: ConfigArchiveCrypto::LEGACY_CIPHER.into(),
            payload: archive.ciphertext,
        })
    }

    pub fn import_legacy_archive(
        &self,
        actor: &str,
        pass: &str,
        archive: Envelope,
        rename: bool,
        import_mcp: bool,
    ) -> ZqlResult<Value> {
        check_passphrase(pass)?;
        if archive.cipher != ConfigArchiveCrypto::LEGACY_CIPHER {
            return Err(ZqlError::bad_request("不支持的归档算法。"));
        }
        let archive = EncryptedConfigArchive {
            header: archive.header,
            ciphertext: archive.payload,
        };
        let plaintext = ConfigArchiveCrypto::decrypt_legacy(&archive, pass)
            .map_err(|_| ZqlError::bad_request("归档格式或口令无效。"))?;
        let payload: Payload = serde_json::from_str(&plaintext)
            .map_err(|_| ZqlError::bad_request("连接归档内容无效。"))?;
        if payload.connections.is_empty() {
            return Err(ZqlError::bad_request("归档中没有连接。"));
        }
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        let mut existing: HashSet<_> = tx
            .prepare("SELECT name FROM db_connection")
            .map_err(sqlite_err)?
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite_err)?
            .into_iter()
            .map(|s| s.to_lowercase())
            .collect();
        let mut imported = vec![];
        let mut skipped = vec![];
        let mut renamed = 0;
        let mut created = HashMap::new();
        let mut seen = HashSet::new();
        for mut req in payload.connections {
            let name = req.name.trim().to_owned();
            if name.is_empty() {
                skipped.push("(未命名)".into());
                continue;
            }
            if !seen.insert(name.to_lowercase()) {
                return Err(ZqlError::bad_request("归档内存在重名连接。"));
            }
            req.name = name.clone();
            if existing.contains(&name.to_lowercase()) {
                if !rename {
                    skipped.push(name);
                    continue;
                }
                let stem: String = name.chars().take(100).collect();
                let mut candidate = format!("{stem}（导入）");
                let mut n = 2;
                while existing.contains(&candidate.to_lowercase()) {
                    candidate = format!("{stem}（导入） {n}");
                    n += 1;
                }
                req.name = candidate;
                renamed += 1;
            }
            let id = self.insert_connection(&tx, &req)?;
            created.insert(name, id);
            existing.insert(req.name.to_lowercase());
            imported.push(req.name);
        }
        let mcp = if let Some(mcp) = payload.mcp.filter(|_| import_mcp) {
            Some(restore_agents(&tx, mcp, &created)?)
        } else {
            None
        };
        tx.commit().map_err(sqlite_err)?;
        drop(conn);
        self.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "CONNECTION_ARCHIVE_IMPORT".into(),
            detail: Some(format!(
                "imported={}, skipped={}, renamed={renamed}",
                imported.len(),
                skipped.len()
            )),
            ..Default::default()
        })?;
        Ok(
            json!({"imported":imported.len(),"skipped":skipped.len(),"renamed":renamed,"importedNames":imported,"skippedNames":skipped,"mcp":mcp}),
        )
    }
}
fn restore_agents(
    tx: &rusqlite::Transaction<'_>,
    mcp: Agents,
    created: &HashMap<String, i64>,
) -> ZqlResult<Value> {
    let mut imported = vec![];
    let mut skipped = vec![];
    let mut dropped = vec![];
    let now = Utc::now().to_rfc3339();
    for a in mcp.agents {
        let id = &a.agent_id;
        if id.is_empty()
            || id.len() > 64
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
            || a.key_hash.len() != 64
            || !a.key_hash.bytes().all(|c| c.is_ascii_hexdigit())
        {
            skipped.push(format!(
                "{id}：代理名或密钥格式不兼容，请在目标端重新创建。"
            ));
            continue;
        }
        let inserted=tx.execute("INSERT OR IGNORE INTO mcp_agent (agent_id,key_hash,enabled,allow_production,allow_connection_management,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?6)",params![id,a.key_hash,a.enabled,a.allow_production,a.allow_connection_management,now]).map_err(sqlite_err)?;
        if inserted == 0 {
            skipped.push(format!("{id}：代理已存在。"));
            continue;
        }
        for g in a.grants {
            let Some(cid) = created.get(&g.connection_name) else {
                dropped.push(format!("{id} → {}：未新建连接", g.connection_name));
                continue;
            };
            let level = match g.access_level {
                McpAccessLevel::ReadOnly => "READ_ONLY",
                McpAccessLevel::DataWrite => "DATA_WRITE",
                McpAccessLevel::Full => "FULL",
            };
            tx.execute("INSERT INTO mcp_agent_connection (agent_id,connection_id,access_level) VALUES (?1,?2,?3)",params![id,cid,level]).map_err(sqlite_err)?;
        }
        imported.push(id.clone());
    }
    Ok(
        json!({"settingsApplied":false,"settingsNote":"保留目标端 MCP 开关、限额和允许的来源。","importedAgents":imported,"skippedAgents":skipped,"droppedGrants":dropped}),
    )
}
