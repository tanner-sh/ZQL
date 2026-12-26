use super::*;
use crate::audit::{NewAuditEvent, append_audit_log_in_tx};
use crate::i18n::{self, StoreMsg};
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

impl std::fmt::Debug for UserInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserInput")
            .field("username", &self.username)
            .field("display_name", &self.display_name)
            .field("role", &self.role)
            .field("enabled", &self.enabled)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .finish()
    }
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
        _ => {
            return Err(ZqlError::bad_request(
                StoreMsg::RbacGranteeMustBeUserOrGroup.text(),
            ));
        }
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
            return Err(ZqlError::bad_request(
                StoreMsg::RbacInvalidPasswordLength.text(),
            ));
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
                let dup: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM app_user WHERE LOWER(username) = LOWER(?1) AND id <> ?2)",
                        params![username, id],
                        |r| r.get::<_, i64>(0),
                    )
                    .map_err(sqlite_err)?
                    != 0;
                if dup {
                    return Err(ZqlError::conflict(
                        ErrorCode::BadRequest,
                        StoreMsg::RbacUsernameTaken.text(),
                    ));
                }
                let n=tx.execute("UPDATE app_user SET username=?1,display_name=?2,role=?3,enabled=?4,
                    password_hash=COALESCE(?5,password_hash), auth_version=auth_version+
                    CASE WHEN username<>?1 OR role<>?3 OR enabled<>?4 OR ?5 IS NOT NULL THEN 1 ELSE 0 END,
                    failed_login_attempts=CASE WHEN ?5 IS NULL THEN failed_login_attempts ELSE 0 END,
                    locked_until=CASE WHEN ?5 IS NULL THEN locked_until ELSE NULL END,
                    updated_at=?6 WHERE id=?7 AND provider='LOCAL'",
                    params![username,name,role,req.enabled,hash,now,id]).map_err(map_unique_username_err)?;
                if n == 0 {
                    return Err(ZqlError::bad_request(
                        StoreMsg::RbacEditableLocalUserNotFound.text(),
                    ));
                }
                id
            } else {
                let dup: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM app_user WHERE LOWER(username) = LOWER(?1))",
                        params![username],
                        |r| r.get::<_, i64>(0),
                    )
                    .map_err(sqlite_err)?
                    != 0;
                if dup {
                    return Err(ZqlError::conflict(
                        ErrorCode::BadRequest,
                        StoreMsg::RbacUsernameTaken.text(),
                    ));
                }
                tx.execute("INSERT INTO app_user(provider,username,display_name,role,enabled,password_hash,created_at,updated_at)
                    VALUES('LOCAL',?1,?2,?3,?4,?5,?6,?6)",params![username,name,role,req.enabled,hash,now]).map_err(map_unique_username_err)?;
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
            return Err(ZqlError::bad_request(
                StoreMsg::RbacInvalidUserGroupName.text(),
            ));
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
                .map_err(map_unique_group_err)?;
                tx.execute("DELETE FROM app_user_group_member WHERE group_id=?1", [id])
                    .map_err(sqlite_err)?;
                id
            } else {
                tx.execute("INSERT INTO app_user_group(name,description,created_at,updated_at) VALUES(?1,?2,?3,?3)",params![name,req.description,now]).map_err(map_unique_group_err)?;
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

    /// Delete a user group inside a single transaction, cascading its `connection_access_grant`
    /// rows and appending a tamper-evident `USER_GROUP_DELETE` audit event.
    pub fn delete_user_group_audited(
        &self,
        group_id: i64,
        actor_name: Option<&str>,
    ) -> ZqlResult<()> {
        let actor = normalize_rbac_actor(actor_name);
        let audit_entry = {
            let mut conn = self.lock_conn()?;
            let tx = conn.transaction().map_err(sqlite_err)?;
            let name: String = tx
                .query_row(
                    "SELECT name FROM app_user_group WHERE id = ?1",
                    params![group_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sqlite_err)?
                .ok_or_else(|| {
                    ZqlError::not_found(ErrorCode::NotFound, StoreMsg::RbacUserGroupNotFound.text())
                })?;
            tx.execute(
                "DELETE FROM connection_access_grant WHERE grantee_type = 'GROUP' AND grantee_id = ?1",
                params![group_id],
            )
            .map_err(sqlite_err)?;
            tx.execute(
                "DELETE FROM app_user_group WHERE id = ?1",
                params![group_id],
            )
            .map_err(sqlite_err)?;
            let entry = append_audit_log_in_tx(
                &tx,
                &NewAuditEvent {
                    actor: actor.to_string(),
                    action: "USER_GROUP_DELETE".into(),
                    target: Some(format!("group:{group_id} ({name})")),
                    detail: Some("reason=group_deleted".into()),
                    ..Default::default()
                },
            )?;
            tx.commit().map_err(sqlite_err)?;
            entry
        };
        self.dispatch_audit_alert(&audit_entry);
        Ok(())
    }

    /// Safely update a user's `role` and `enabled` flag inside a single audited transaction:
    /// - Validates `role` in `ADMIN | OPERATOR | VIEWER`;
    /// - Protects the last enabled `ADMIN` and blocks self-demotion / self-disable when `actor_user_id` is supplied;
    /// - Increments `auth_version` whenever `role` OR `enabled` changes, revoking existing sessions & PATs;
    /// - Appends `USER_ROLE_CHANGE` and/or `USER_ENABLE`/`USER_DISABLE` audit events in the same transaction.
    pub fn update_user_role_and_enabled(
        &self,
        user_id: i64,
        role: &str,
        enabled: bool,
        actor_user_id: Option<i64>,
        actor_name: Option<&str>,
    ) -> ZqlResult<AppUserRecord> {
        let role_up = role.trim().to_ascii_uppercase();
        if !matches!(role_up.as_str(), "ADMIN" | "OPERATOR" | "VIEWER") {
            return Err(ZqlError::bad_request(StoreMsg::RbacInvalidUserInput.text()));
        }
        let actor = normalize_rbac_actor(actor_name);
        let now = Utc::now().to_rfc3339();
        let (updated_user, audits) = {
            let mut conn = self.lock_conn()?;
            let tx = conn.transaction().map_err(sqlite_err)?;
            let existing: (String, String, bool) = tx
                .query_row(
                    "SELECT username, role, enabled FROM app_user WHERE id = ?1",
                    params![user_id],
                    |r| Ok((r.get(0)?, r.get(1)?, int_to_bool(r.get(2)?))),
                )
                .optional()
                .map_err(sqlite_err)?
                .ok_or_else(|| {
                    ZqlError::not_found(
                        ErrorCode::NotFound,
                        i18n::format_rbac_user_not_found(user_id),
                    )
                })?;
            if !enabled || role_up != "ADMIN" {
                keep_admin(&tx, user_id, actor_user_id)?;
            }
            let role_changed = !existing.1.eq_ignore_ascii_case(&role_up);
            let enabled_changed = existing.2 != enabled;
            tx.execute(
                "UPDATE app_user
                 SET role = ?1,
                     enabled = ?2,
                     auth_version = auth_version + CASE WHEN role <> ?1 OR enabled <> ?2 THEN 1 ELSE 0 END,
                     updated_at = ?3
                 WHERE id = ?4",
                params![&role_up, i64::from(enabled), &now, user_id],
            )
            .map_err(sqlite_err)?;

            let mut audits = Vec::new();
            let target = format!("user:{user_id} ({})", existing.0);
            if role_changed {
                audits.push(append_audit_log_in_tx(
                    &tx,
                    &NewAuditEvent {
                        actor: actor.to_string(),
                        action: "USER_ROLE_CHANGE".into(),
                        target: Some(target.clone()),
                        detail: Some(format!("from={}, to={role_up}", existing.1)),
                        ..Default::default()
                    },
                )?);
            }
            if enabled_changed {
                audits.push(append_audit_log_in_tx(
                    &tx,
                    &NewAuditEvent {
                        actor: actor.to_string(),
                        action: if enabled {
                            "USER_ENABLE"
                        } else {
                            "USER_DISABLE"
                        }
                        .into(),
                        target: Some(target),
                        detail: Some(format!("enabled={enabled}")),
                        ..Default::default()
                    },
                )?);
            }
            let rec = tx
                .query_row(
                    "SELECT id, provider, subject, username, display_name, role, enabled, auth_version,
                            failed_login_attempts, locked_until, last_login_at, created_at, updated_at
                     FROM app_user WHERE id = ?1",
                    params![user_id],
                    map_user_row,
                )
                .map_err(sqlite_err)?;
            tx.commit().map_err(sqlite_err)?;
            (rec, audits)
        };
        for entry in &audits {
            self.dispatch_audit_alert(entry);
        }
        Ok(updated_user)
    }

    /// Safely reset a `LOCAL` user's password inside an audited transaction:
    /// - Enforces `12..=1000` character password policy (character count, not raw UTF-8 bytes);
    /// - Rejects non-`LOCAL` accounts;
    /// - Increments `auth_version` (revoking sessions & PATs) and clears lockout counters;
    /// - Appends a `USER_PASSWORD_RESET` audit event in the same transaction.
    pub fn reset_local_user_password(
        &self,
        user_id: i64,
        new_password: &str,
        actor_name: Option<&str>,
    ) -> ZqlResult<AppUserRecord> {
        if new_password.trim().is_empty() || !(12..=1000).contains(&new_password.chars().count()) {
            return Err(ZqlError::bad_request(
                StoreMsg::RbacInvalidPasswordLength.text(),
            ));
        }
        let hash = hash_password_argon2(new_password)?;
        let actor = normalize_rbac_actor(actor_name);
        let now = Utc::now().to_rfc3339();
        let (updated_user, audit_entry) = {
            let mut conn = self.lock_conn()?;
            let tx = conn.transaction().map_err(sqlite_err)?;
            let existing: (String, String) = tx
                .query_row(
                    "SELECT username, provider FROM app_user WHERE id = ?1",
                    params![user_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(sqlite_err)?
                .ok_or_else(|| {
                    ZqlError::not_found(
                        ErrorCode::NotFound,
                        i18n::format_rbac_user_not_found(user_id),
                    )
                })?;
            if existing.1 != "LOCAL" {
                return Err(ZqlError::bad_request(
                    StoreMsg::RbacEditableLocalUserNotFound.text(),
                ));
            }
            let affected = tx
                .execute(
                    "UPDATE app_user
                     SET password_hash = ?1,
                         auth_version = auth_version + 1,
                         failed_login_attempts = 0,
                         locked_until = NULL,
                         updated_at = ?2
                     WHERE id = ?3 AND provider = 'LOCAL'",
                    params![&hash, &now, user_id],
                )
                .map_err(sqlite_err)?;
            if affected == 0 {
                return Err(ZqlError::bad_request(
                    StoreMsg::RbacEditableLocalUserNotFound.text(),
                ));
            }
            let entry = append_audit_log_in_tx(
                &tx,
                &NewAuditEvent {
                    actor: actor.to_string(),
                    action: "USER_PASSWORD_RESET".into(),
                    target: Some(format!("user:{user_id} ({})", existing.0)),
                    detail: Some("reason=password_reset".into()),
                    ..Default::default()
                },
            )?;
            let rec = tx
                .query_row(
                    "SELECT id, provider, subject, username, display_name, role, enabled, auth_version,
                            failed_login_attempts, locked_until, last_login_at, created_at, updated_at
                     FROM app_user WHERE id = ?1",
                    params![user_id],
                    map_user_row,
                )
                .map_err(sqlite_err)?;
            tx.commit().map_err(sqlite_err)?;
            (rec, entry)
        };
        self.dispatch_audit_alert(&audit_entry);
        Ok(updated_user)
    }

    /// Update only a connection's `access_mode` (`OPEN` / `SHARED` / `RESTRICTED`) in an audited
    /// transaction without clobbering any existing `owner_user_id`.
    pub fn update_connection_access_mode(
        &self,
        connection_id: i64,
        access_mode: &str,
        actor_name: Option<&str>,
    ) -> ZqlResult<ConnectionAccessPolicyRecord> {
        let mode = match access_mode.trim().to_ascii_uppercase().as_str() {
            "OPEN" | "SHARED" => "OPEN",
            "RESTRICTED" => "RESTRICTED",
            _ => {
                return Err(ZqlError::bad_request(
                    StoreMsg::RbacAccessModeOpenOrRestricted.text(),
                ));
            }
        };
        let actor = normalize_rbac_actor(actor_name);
        let now = Utc::now().to_rfc3339();
        let (policy, audit_entry) = {
            let mut conn = self.lock_conn()?;
            let tx = conn.transaction().map_err(sqlite_err)?;
            let conn_exists: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM db_connection WHERE id = ?1)",
                    params![connection_id],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(sqlite_err)?
                != 0;
            if !conn_exists {
                return Err(ZqlError::not_found(
                    ErrorCode::NotFound,
                    format!("Connection {connection_id} not found"),
                ));
            }
            tx.execute(
                "INSERT INTO connection_access_policy (connection_id, access_mode, owner_user_id, created_at, updated_at)
                 VALUES (?1, ?2, NULL, ?3, ?3)
                 ON CONFLICT(connection_id) DO UPDATE SET
                    access_mode = excluded.access_mode,
                    updated_at = excluded.updated_at",
                params![connection_id, mode, &now],
            )
            .map_err(sqlite_err)?;
            let rec = tx
                .query_row(
                    "SELECT connection_id, access_mode, owner_user_id, created_at, updated_at
                     FROM connection_access_policy WHERE connection_id = ?1",
                    params![connection_id],
                    |r| {
                        Ok(ConnectionAccessPolicyRecord {
                            connection_id: r.get(0)?,
                            access_mode: r.get(1)?,
                            owner_user_id: r.get(2)?,
                            created_at: r.get(3)?,
                            updated_at: r.get(4)?,
                        })
                    },
                )
                .map_err(sqlite_err)?;
            let entry = append_audit_log_in_tx(
                &tx,
                &NewAuditEvent {
                    actor: actor.to_string(),
                    action: "CONNECTION_ACCESS_UPDATE".into(),
                    connection_id: Some(connection_id),
                    target: Some(format!("connection:{connection_id}")),
                    detail: Some(format!("accessMode={mode}")),
                    ..Default::default()
                },
            )?;
            tx.commit().map_err(sqlite_err)?;
            (rec, entry)
        };
        self.dispatch_audit_alert(&audit_entry);
        Ok(policy)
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
            _ => {
                return Err(ZqlError::bad_request(
                    StoreMsg::RbacInvalidAccessMode.text(),
                ));
            }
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
        let scope = scope.trim().to_ascii_uppercase();
        if !matches!(scope.as_str(), "ALL" | "SELECTED")
            || (scope == "SELECTED" && ids.is_empty())
            || (scope == "ALL" && !ids.is_empty())
        {
            return Err(ZqlError::bad_request(
                StoreMsg::RbacTokenScopeMismatch.text(),
            ));
        }
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        if tx.execute("UPDATE app_access_token SET connection_scope=?1 WHERE id=?2 AND user_id=?3 AND revoked_at IS NULL",
            params![&scope, id, user]).map_err(sqlite_err)?==0{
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

fn normalize_rbac_actor(actor: Option<&str>) -> &str {
    actor
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("desktop")
}
