use super::*;
use crate::i18n::StoreMsg;
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInput {
    pub username: String,
    pub display_name: String,
    pub role: String,
    pub enabled: bool,
    pub password: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupInput {
    pub name: String,
    pub description: Option<String>,
    pub member_user_ids: Vec<i64>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub grantee_type: String,
    pub grantee_id: i64,
    pub permissions: Vec<ConnectionPermission>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessPolicy {
    pub access_mode: String,
    pub owner_user_id: Option<i64>,
    pub grants: Vec<Grant>,
}

fn keep_admin(tx: &rusqlite::Transaction<'_>, id: i64, actor: Option<i64>) -> ZqlResult<()> {
    if actor == Some(id) {
        return Err(ZqlError::bad_request(
            StoreMsg::RbacCannotModifySelfRole.text(),
        ));
    }
    let last: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM app_user WHERE role='ADMIN' AND enabled=1 AND id=?1)
        AND NOT EXISTS(SELECT 1 FROM app_user WHERE role='ADMIN' AND enabled=1 AND id<>?1)",
            [id],
            |r| r.get(0),
        )
        .map_err(sqlite_err)?;
    if last {
        return Err(ZqlError::bad_request(StoreMsg::RbacMustKeepOneAdmin.text()));
    }
    Ok(())
}

fn check_grantee(tx: &rusqlite::Transaction<'_>, kind: &str, id: i64) -> ZqlResult<()> {
    let sql = match kind {
        "USER" => "SELECT EXISTS(SELECT 1 FROM app_user WHERE id=?1)",
        "GROUP" => "SELECT EXISTS(SELECT 1 FROM app_user_group WHERE id=?1)",
        _ => return Err(ZqlError::bad_request(StoreMsg::RbacGranteeMustBeUserOrGroup.text())),
    };
    if !tx
        .query_row(sql, [id], |r| r.get::<_, bool>(0))
        .map_err(sqlite_err)?
    {
        return Err(ZqlError::bad_request(StoreMsg::RbacGranteeNotFound.text()));
    }
    Ok(())
}

impl Store {
    pub fn save_local_user(
        &self,
        id: Option<i64>,
        actor: Option<i64>,
        req: &UserInput,
    ) -> ZqlResult<AppUserRecord> {
        let username = req.username.trim();
        let name = req.display_name.trim();
        let role = req.role.trim().to_ascii_uppercase();
        if username.is_empty()
            || username.len() > 120
            || !username
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            || name.is_empty()
            || name.chars().count() > 120
            || !matches!(role.as_str(), "ADMIN" | "OPERATOR" | "VIEWER")
        {
            return Err(ZqlError::bad_request(StoreMsg::RbacInvalidUserInput.text()));
        }
        let password = req.password.as_deref().filter(|s| !s.is_empty());
        if (id.is_none() && password.is_none())
            || password
                .is_some_and(|p| p.trim().is_empty() || !(12..=1000).contains(&p.chars().count()))
        {
            return Err(ZqlError::bad_request(StoreMsg::RbacInvalidPasswordLength.text()));
        }
        let hash = password.map(hash_password_argon2).transpose()?;
        let now = Utc::now().to_rfc3339();
        let user_id = {
            let mut conn = self.lock_conn()?;
            let tx = conn.transaction().map_err(sqlite_err)?;
            let user_id = if let Some(id) = id {
                if !req.enabled || role != "ADMIN" {
                    keep_admin(&tx, id, actor)?
                }
                let n=tx.execute("UPDATE app_user SET username=?1,display_name=?2,role=?3,enabled=?4,
                    password_hash=COALESCE(?5,password_hash), auth_version=auth_version+
                    CASE WHEN username<>?1 OR role<>?3 OR enabled<>?4 OR ?5 IS NOT NULL THEN 1 ELSE 0 END,
                    failed_login_attempts=CASE WHEN ?5 IS NULL THEN failed_login_attempts ELSE 0 END,
                    locked_until=CASE WHEN ?5 IS NULL THEN locked_until ELSE NULL END,
                    updated_at=?6 WHERE id=?7 AND provider='LOCAL'",
                    params![username,name,role,req.enabled,hash,now,id]).map_err(sqlite_err)?;
                if n == 0 {
                    return Err(ZqlError::bad_request(
                        StoreMsg::RbacEditableLocalUserNotFound.text(),
                    ));
                }
                id
            } else {
                tx.execute("INSERT INTO app_user(provider,username,display_name,role,enabled,password_hash,created_at,updated_at)
                    VALUES('LOCAL',?1,?2,?3,?4,?5,?6,?6)",params![username,name,role,req.enabled,hash,now]).map_err(sqlite_err)?;
                tx.last_insert_rowid()
            };
            tx.commit().map_err(sqlite_err)?;
            user_id
        };
        self.get_user(user_id)
    }

    pub fn delete_local_user(&self, id: i64, actor: Option<i64>) -> ZqlResult<()> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        keep_admin(&tx, id, actor)?;
        if tx
            .execute(
                "DELETE FROM app_user WHERE id=?1 AND provider='LOCAL'",
                [id],
            )
            .map_err(sqlite_err)?
            == 0
        {
            return Err(ZqlError::bad_request(
                StoreMsg::RbacDeletableLocalUserNotFound.text(),
            ));
        }
        tx.execute(
            "DELETE FROM connection_access_grant WHERE grantee_type='USER' AND grantee_id=?1",
            [id],
        )
        .map_err(sqlite_err)?;
        tx.execute(
            "UPDATE connection_access_policy SET owner_user_id=NULL WHERE owner_user_id=?1",
            [id],
        )
        .map_err(sqlite_err)?;
        tx.commit().map_err(sqlite_err)
    }

    pub fn save_user_group(
        &self,
        id: Option<i64>,
        req: &GroupInput,
    ) -> ZqlResult<AppUserGroupRecord> {
        let name = req.name.trim();
        if name.is_empty() || name.chars().count() > 120 {
            return Err(ZqlError::bad_request(StoreMsg::RbacInvalidUserGroupName.text()));
        }
        let now = Utc::now().to_rfc3339();
        let group_id = {
            let mut conn = self.lock_conn()?;
            let tx = conn.transaction().map_err(sqlite_err)?;
            let group_id = if let Some(id) = id {
                check_grantee(&tx, "GROUP", id)?;
                tx.execute(
                    "UPDATE app_user_group SET name=?1,description=?2,updated_at=?3 WHERE id=?4",
                    params![name, req.description, now, id],
                )
                .map_err(sqlite_err)?;
                tx.execute("DELETE FROM app_user_group_member WHERE group_id=?1", [id])
                    .map_err(sqlite_err)?;
                id
            } else {
                tx.execute("INSERT INTO app_user_group(name,description,created_at,updated_at) VALUES(?1,?2,?3,?3)",params![name,req.description,now]).map_err(sqlite_err)?;
                tx.last_insert_rowid()
            };
            for uid in &req.member_user_ids {
                check_grantee(&tx, "USER", *uid)?;
                tx.execute("INSERT OR IGNORE INTO app_user_group_member(group_id,user_id,created_at) VALUES(?1,?2,?3)",params![group_id,uid,now]).map_err(sqlite_err)?;
            }
            tx.commit().map_err(sqlite_err)?;
            group_id
        };
        self.list_user_groups()?
            .into_iter()
            .find(|g| g.id == group_id)
            .ok_or_else(|| ZqlError::bad_request(StoreMsg::RbacUserGroupNotFound.text()))
    }
    pub fn delete_user_group(&self, id: i64) -> ZqlResult<()> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        tx.execute(
            "DELETE FROM connection_access_grant WHERE grantee_type='GROUP' AND grantee_id=?1",
            [id],
        )
        .map_err(sqlite_err)?;
        tx.execute("DELETE FROM app_user_group WHERE id=?1", [id])
            .map_err(sqlite_err)?;
        tx.commit().map_err(sqlite_err)
    }

    pub fn access_policy(&self, id: i64) -> ZqlResult<AccessPolicy> {
        self.get_connection(id)?;
        let conn = self.lock_read_conn()?;
        let (mode,owner):(String,Option<i64>)=conn.query_row("SELECT access_mode,owner_user_id FROM connection_access_policy WHERE connection_id=?1",
            [id],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(sqlite_err)?.unwrap_or(("OPEN".into(),None));
        let mut stmt=conn.prepare("SELECT grantee_type,grantee_id,permission FROM connection_access_grant WHERE connection_id=?1 ORDER BY permission").map_err(sqlite_err)?;
        let rows = stmt
            .query_map([id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(sqlite_err)?;
        let mut grants = BTreeMap::new();
        for row in rows {
            let (kind, id, perm) = row.map_err(sqlite_err)?;
            if let Some(p) = str_to_perm(&perm) {
                grants.entry((kind, id)).or_insert_with(Vec::new).push(p);
            }
        }
        Ok(AccessPolicy {
            access_mode: if mode == "OPEN" {
                "SHARED".into()
            } else {
                mode
            },
            owner_user_id: owner,
            grants: grants
                .into_iter()
                .map(|((grantee_type, grantee_id), permissions)| Grant {
                    grantee_type,
                    grantee_id,
                    permissions,
                })
                .collect(),
        })
    }

    pub fn replace_access_policy(&self, id: i64, req: &AccessPolicy) -> ZqlResult<()> {
        let mode = match req.access_mode.to_ascii_uppercase().as_str() {
            "SHARED" | "OPEN" => "OPEN",
            "RESTRICTED" => "RESTRICTED",
            _ => return Err(ZqlError::bad_request(StoreMsg::RbacInvalidAccessMode.text())),
        };
        let now = Utc::now().to_rfc3339();
        self.get_connection(id)?;
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        if let Some(owner) = req.owner_user_id {
            check_grantee(&tx, "USER", owner)?;
        }
        tx.execute("INSERT INTO connection_access_policy(connection_id,access_mode,owner_user_id,created_at,updated_at)
            VALUES(?1,?2,?3,?4,?4) ON CONFLICT(connection_id) DO UPDATE SET access_mode=?2,owner_user_id=?3,updated_at=?4",
            params![id,mode,req.owner_user_id,now]).map_err(sqlite_err)?;
        tx.execute(
            "DELETE FROM connection_access_grant WHERE connection_id=?1",
            [id],
        )
        .map_err(sqlite_err)?;
        if mode == "RESTRICTED" {
            for grant in &req.grants {
                let kind = grant.grantee_type.to_ascii_uppercase();
                check_grantee(&tx, &kind, grant.grantee_id)?;
                for &permission in &grant.permissions {
                    tx.execute("INSERT OR IGNORE INTO connection_access_grant(connection_id,grantee_type,grantee_id,permission,created_at)
                        VALUES(?1,?2,?3,?4,?5)",params![id,kind,grant.grantee_id,perm_to_str(permission),now]).map_err(sqlite_err)?;
                }
            }
        }
        tx.commit().map_err(sqlite_err)
    }

    pub fn change_token_connections(
        &self,
        user: i64,
        id: &str,
        scope: &str,
        ids: &[i64],
    ) -> ZqlResult<()> {
        if !matches!(scope, "ALL" | "SELECTED")
            || (scope == "SELECTED" && ids.is_empty())
            || (scope == "ALL" && !ids.is_empty())
        {
            return Err(ZqlError::bad_request(StoreMsg::RbacTokenScopeMismatch.text()));
        }
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        if tx.execute("UPDATE app_access_token SET connection_scope=?1 WHERE id=?2 AND user_id=?3 AND revoked_at IS NULL",
            params![scope,id,user]).map_err(sqlite_err)?==0{
            return Err(ZqlError::forbidden(
                ErrorCode::AccessDenied,
                StoreMsg::RbacOnlyModifyOwnActiveToken.text(),
            ))
        }
        tx.execute(
            "DELETE FROM app_access_token_connection WHERE token_id=?1",
            [id],
        )
        .map_err(sqlite_err)?;
        for cid in ids {
            tx.execute("INSERT OR IGNORE INTO app_access_token_connection(token_id,connection_id) VALUES(?1,?2)",params![id,cid]).map_err(sqlite_err)?;
        }
        tx.commit().map_err(sqlite_err)
    }
}
