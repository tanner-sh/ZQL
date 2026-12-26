pub mod admin;
use crate::{
    crypto::{CryptoService, hex_encode},
    db::{Store, int_to_bool, sqlite_err},
    i18n::{self, StoreMsg},
};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use chrono::{DateTime, Duration, Utc};
use rand::Rng;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::sync::OnceLock;
use std::time::{Duration as StdDuration, Instant};
use zql_core::{ConnectionPermission, ErrorCode, ZqlError, ZqlResult};

pub const DEFAULT_LOCKOUT_THRESHOLD: i32 = 5;
pub const DEFAULT_LOCKOUT_MINUTES: i64 = 15;
const PAT_LAST_USED_DEBOUNCE: StdDuration = StdDuration::from_secs(60);
const PAT_LAST_USED_CACHE_PRUNE_THRESHOLD: usize = 1024;

/// Lazily initialized valid Argon2id PHC hash with identical parameters to real user passwords,
/// used to equalize authentication timing when a username does not exist.
fn dummy_argon2_hash() -> &'static str {
    static DUMMY_HASH: OnceLock<String> = OnceLock::new();
    DUMMY_HASH.get_or_init(|| {
        hash_password_argon2("zql-dummy-timing-equalizer-passphrase")
            .expect("Argon2id dummy hash generation must succeed")
    })
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppUserRecord {
    pub id: i64,
    pub provider: String,
    pub subject: Option<String>,
    pub username: String,
    pub display_name: String,
    pub role: String, // ADMIN | OPERATOR | VIEWER
    pub enabled: bool,
    pub auth_version: i64,
    pub failed_login_attempts: i32,
    pub locked_until: Option<String>,
    pub last_login_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppUserGroupRecord {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub member_user_ids: Vec<i64>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionAccessPolicyRecord {
    pub connection_id: i64,
    pub access_mode: String, // OPEN | RESTRICTED
    pub owner_user_id: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionAccessGrantRecord {
    pub connection_id: i64,
    pub grantee_type: String, // USER | GROUP
    pub grantee_id: i64,
    pub permission: ConnectionPermission,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppAccessTokenRecord {
    pub id: String,
    pub user_id: i64,
    pub name: String,
    pub issued_auth_version: i64,
    pub issued_provider: String,
    pub connection_scope: String, // ALL | SELECTED
    pub connection_ids: Vec<i64>,
    pub expires_at: Option<String>,
    pub last_used_at: Option<String>,
    pub last_used_ip: Option<String>,
    pub revoked_at: Option<String>,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CreatedAccessToken {
    pub token: AppAccessTokenRecord,
    /// Full secret `zql_pat_<id>.<secret>` returned once at creation time.
    pub plaintext: String,
}

impl std::fmt::Debug for CreatedAccessToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatedAccessToken")
            .field("token", &self.token)
            .field("plaintext", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedAccessToken {
    pub user: AppUserRecord,
    pub token: AppAccessTokenRecord,
}

impl Store {
    // ── Users & Lockout ──────────────────────────────────────────────────────

    pub fn create_local_user(
        &self,
        username: &str,
        display_name: &str,
        password: &str,
        role: &str,
    ) -> ZqlResult<AppUserRecord> {
        let username = username.trim();
        if username.is_empty() {
            return Err(ZqlError::bad_request(StoreMsg::RbacUsernameEmpty.text()));
        }
        let display_name = display_name.trim();
        let role_up = role.trim().to_ascii_uppercase();
        if username.len() > 120
            || !username
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            || display_name.is_empty()
            || display_name.chars().count() > 120
            || !matches!(role_up.as_str(), "ADMIN" | "OPERATOR" | "VIEWER")
        {
            return Err(ZqlError::bad_request(StoreMsg::RbacInvalidUserInput.text()));
        }
        if password.trim().is_empty() || !(12..=1000).contains(&password.chars().count()) {
            return Err(ZqlError::bad_request(
                StoreMsg::RbacInvalidPasswordLength.text(),
            ));
        }
        let hash = hash_password_argon2(password)?;
        let now = Utc::now().to_rfc3339();
        let id = {
            let mut conn = self.lock_conn()?;
            let tx = conn.transaction().map_err(sqlite_err)?;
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
            tx.execute(
                "INSERT INTO app_user (
                    provider, subject, username, display_name, password_hash, role,
                    enabled, auth_version, failed_login_attempts, locked_until, created_at, updated_at
                ) VALUES ('LOCAL', NULL, ?1, ?2, ?3, ?4, 1, 1, 0, NULL, ?5, ?5)",
                params![username, display_name, &hash, &role_up, &now],
            )
            .map_err(map_unique_username_err)?;
            let new_id = tx.last_insert_rowid();
            tx.commit().map_err(sqlite_err)?;
            new_id
        };
        self.get_user(id)
    }

    pub fn get_user(&self, id: i64) -> ZqlResult<AppUserRecord> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, provider, subject, username, display_name, role, enabled, auth_version,
                        failed_login_attempts, locked_until, last_login_at, created_at, updated_at
                 FROM app_user WHERE id = ?1",
            )
            .map_err(sqlite_err)?;
        stmt.query_row(params![id], map_user_row)
            .optional()
            .map_err(sqlite_err)?
            .ok_or_else(|| {
                ZqlError::not_found(ErrorCode::NotFound, i18n::format_rbac_user_not_found(id))
            })
    }

    pub fn get_user_by_username(&self, username: &str) -> ZqlResult<Option<AppUserRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, provider, subject, username, display_name, role, enabled, auth_version,
                        failed_login_attempts, locked_until, last_login_at, created_at, updated_at
                 FROM app_user WHERE LOWER(username) = LOWER(?1)",
            )
            .map_err(sqlite_err)?;
        stmt.query_row(params![username.trim()], map_user_row)
            .optional()
            .map_err(sqlite_err)
    }

    pub fn list_users(&self) -> ZqlResult<Vec<AppUserRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, provider, subject, username, display_name, role, enabled, auth_version,
                        failed_login_attempts, locked_until, last_login_at, created_at, updated_at
                 FROM app_user ORDER BY id ASC",
            )
            .map_err(sqlite_err)?;
        let rows = stmt.query_map([], map_user_row).map_err(sqlite_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
    }

    /// Authenticate a local user with Argon2id verification, timing-side-channel equalization,
    /// and transactional failed-attempt lockout tracking (no concurrent TOCTOU or account enumeration).
    pub fn authenticate_local_user(
        &self,
        username: &str,
        password: &str,
    ) -> ZqlResult<AppUserRecord> {
        type LocalUserLookupRow = (i64, Option<String>);
        let row: Option<LocalUserLookupRow> = {
            let conn = self.lock_conn()?;
            conn.query_row(
                "SELECT id, password_hash
                 FROM app_user WHERE LOWER(username) = LOWER(?1) AND provider = 'LOCAL'",
                params![username.trim()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(sqlite_err)?
        };

        // Always execute an equivalent-cost Argon2id verification outside the DB lock so unknown
        // usernames cannot be distinguished from existing ones by response latency.
        let Some((user_id, Some(pw_hash))) = row else {
            let _ = verify_password_argon2(password, dummy_argon2_hash());
            return Err(ZqlError::new(
                401,
                ErrorCode::AuthRequired,
                StoreMsg::RbacInvalidCredentials.text(),
            ));
        };

        let valid = verify_password_argon2(password, &pw_hash);

        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;

        // Re-read current account status and lockout state inside the transaction so concurrent
        // failed logins cannot bypass `DEFAULT_LOCKOUT_THRESHOLD` via TOCTOU.
        let state: Option<(bool, i32, Option<String>)> = tx
            .query_row(
                "SELECT enabled, failed_login_attempts, locked_until
                 FROM app_user WHERE id = ?1 AND provider = 'LOCAL'",
                params![user_id],
                |r| Ok((int_to_bool(r.get(0)?), r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(sqlite_err)?;

        let Some((enabled, failed_attempts, locked_until)) = state else {
            return Err(ZqlError::new(
                401,
                ErrorCode::AuthRequired,
                StoreMsg::RbacInvalidCredentials.text(),
            ));
        };

        let is_locked = locked_until
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .is_some_and(|dt| dt.with_timezone(&Utc) > now);

        if !valid {
            // Never reveal disabled/locked state on wrong password (prevents account enumeration).
            if enabled && !is_locked {
                // If an earlier lockout window has expired, reset the counter before counting this failure.
                let base_attempts = if locked_until.is_some() {
                    0
                } else {
                    failed_attempts.max(0)
                };
                let next_attempts = base_attempts.saturating_add(1);
                let next_lock = if next_attempts >= DEFAULT_LOCKOUT_THRESHOLD {
                    Some((now + Duration::minutes(DEFAULT_LOCKOUT_MINUTES)).to_rfc3339())
                } else {
                    None
                };
                tx.execute(
                    "UPDATE app_user SET failed_login_attempts = ?1, locked_until = ?2, updated_at = ?3 WHERE id = ?4",
                    params![next_attempts, next_lock.as_deref(), &now_str, user_id],
                )
                .map_err(sqlite_err)?;
                tx.commit().map_err(sqlite_err)?;
            }
            return Err(ZqlError::new(
                401,
                ErrorCode::AuthRequired,
                StoreMsg::RbacInvalidCredentials.text(),
            ));
        }

        if !enabled {
            return Err(ZqlError::forbidden(
                ErrorCode::AccessDenied,
                StoreMsg::RbacAccountDisabled.text(),
            ));
        }
        if is_locked {
            return Err(ZqlError::new(
                423,
                ErrorCode::AccessDenied,
                StoreMsg::RbacAccountLocked.text(),
            ));
        }

        tx.execute(
            "UPDATE app_user SET failed_login_attempts = 0, locked_until = NULL, last_login_at = ?1, updated_at = ?1 WHERE id = ?2",
            params![&now_str, user_id],
        )
        .map_err(sqlite_err)?;
        let user = tx
            .query_row(
                "SELECT id, provider, subject, username, display_name, role, enabled, auth_version,
                        failed_login_attempts, locked_until, last_login_at, created_at, updated_at
                 FROM app_user WHERE id = ?1",
                params![user_id],
                map_user_row,
            )
            .map_err(sqlite_err)?;
        tx.commit().map_err(sqlite_err)?;
        Ok(user)
    }

    /// Increment `auth_version` (invalidating previously issued sessions & PATs).
    pub fn bump_user_auth_version(&self, user_id: i64) -> ZqlResult<()> {
        let now = Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE app_user SET auth_version = auth_version + 1, updated_at = ?1 WHERE id = ?2",
            params![&now, user_id],
        )
        .map_err(sqlite_err)?;
        Ok(())
    }

    // ── Groups & Membership ──────────────────────────────────────────────────

    pub fn create_user_group(
        &self,
        name: &str,
        description: Option<&str>,
    ) -> ZqlResult<AppUserGroupRecord> {
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.chars().count() > 120 {
            return Err(ZqlError::bad_request(
                StoreMsg::RbacInvalidUserGroupName.text(),
            ));
        }
        let now = Utc::now().to_rfc3339();
        let id = {
            let conn = self.lock_conn()?;
            conn.execute(
                "INSERT INTO app_user_group (name, description, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
                params![trimmed, description, &now],
            )
            .map_err(map_unique_group_err)?;
            conn.last_insert_rowid()
        };
        Ok(AppUserGroupRecord {
            id,
            name: trimmed.to_string(),
            description: description.map(ToString::to_string),
            member_user_ids: Vec::new(),
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub fn add_user_to_group(&self, group_id: i64, user_id: i64) -> ZqlResult<()> {
        let now = Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT OR IGNORE INTO app_user_group_member (group_id, user_id, created_at) VALUES (?1, ?2, ?3)",
            params![group_id, user_id, &now],
        )
        .map_err(sqlite_err)?;
        Ok(())
    }

    pub fn remove_user_from_group(&self, group_id: i64, user_id: i64) -> ZqlResult<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM app_user_group_member WHERE group_id = ?1 AND user_id = ?2",
            params![group_id, user_id],
        )
        .map_err(sqlite_err)?;
        Ok(())
    }

    pub fn list_user_groups(&self) -> ZqlResult<Vec<AppUserGroupRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached("SELECT id, name, description, created_at, updated_at FROM app_user_group ORDER BY id ASC")
            .map_err(sqlite_err)?;
        let base = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .map_err(sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite_err)?;
        let mut out = Vec::with_capacity(base.len());
        for (id, name, description, created_at, updated_at) in base {
            let mut mstmt = conn
                .prepare("SELECT user_id FROM app_user_group_member WHERE group_id = ?1 ORDER BY user_id ASC")
                .map_err(sqlite_err)?;
            let members = mstmt
                .query_map(params![id], |r| r.get::<_, i64>(0))
                .map_err(sqlite_err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(sqlite_err)?;
            out.push(AppUserGroupRecord {
                id,
                name,
                description,
                member_user_ids: members,
                created_at,
                updated_at,
            });
        }
        Ok(out)
    }

    // ── Connection Access Policy & Grants ────────────────────────────────────

    pub fn get_connection_access_policy(
        &self,
        connection_id: i64,
    ) -> ZqlResult<Option<ConnectionAccessPolicyRecord>> {
        let conn = self.lock_conn()?;
        conn.query_row(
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
        .optional()
        .map_err(sqlite_err)
    }

    pub fn list_connection_access_grants(
        &self,
        connection_id: i64,
    ) -> ZqlResult<Vec<ConnectionAccessGrantRecord>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT connection_id, grantee_type, grantee_id, permission, created_at
                 FROM connection_access_grant
                 WHERE connection_id = ?1
                 ORDER BY grantee_type ASC, grantee_id ASC, permission ASC",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map(params![connection_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .map_err(sqlite_err)?;
        let mut out = Vec::new();
        for row in rows {
            let (cid, grantee_type, grantee_id, perm_str, created_at) = row.map_err(sqlite_err)?;
            if let Some(permission) = str_to_perm(&perm_str) {
                out.push(ConnectionAccessGrantRecord {
                    connection_id: cid,
                    grantee_type,
                    grantee_id,
                    permission,
                    created_at,
                });
            }
        }
        Ok(out)
    }

    pub fn set_connection_access_policy(
        &self,
        connection_id: i64,
        access_mode: &str,
        owner_user_id: Option<i64>,
    ) -> ZqlResult<ConnectionAccessPolicyRecord> {
        let mode = access_mode.trim().to_ascii_uppercase();
        if mode != "OPEN" && mode != "RESTRICTED" {
            return Err(ZqlError::bad_request(
                StoreMsg::RbacAccessModeOpenOrRestricted.text(),
            ));
        }
        let now = Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO connection_access_policy (connection_id, access_mode, owner_user_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT(connection_id) DO UPDATE SET
                access_mode = excluded.access_mode,
                owner_user_id = excluded.owner_user_id,
                updated_at = excluded.updated_at",
            params![connection_id, &mode, owner_user_id, &now],
        )
        .map_err(sqlite_err)?;
        conn.query_row(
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
        .map_err(sqlite_err)
    }

    pub fn grant_connection_permission(
        &self,
        connection_id: i64,
        grantee_type: &str,
        grantee_id: i64,
        permission: ConnectionPermission,
    ) -> ZqlResult<()> {
        let gtype = grantee_type.trim().to_ascii_uppercase();
        if gtype != "USER" && gtype != "GROUP" {
            return Err(ZqlError::bad_request(
                StoreMsg::RbacGranteeMustBeUserOrGroup.text(),
            ));
        }
        let now = Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT OR IGNORE INTO connection_access_grant (connection_id, grantee_type, grantee_id, permission, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                connection_id,
                &gtype,
                grantee_id,
                perm_to_str(permission),
                &now
            ],
        )
        .map_err(sqlite_err)?;
        Ok(())
    }

    pub fn revoke_connection_permission(
        &self,
        connection_id: i64,
        grantee_type: &str,
        grantee_id: i64,
        permission: ConnectionPermission,
    ) -> ZqlResult<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM connection_access_grant
             WHERE connection_id = ?1 AND grantee_type = ?2 AND grantee_id = ?3 AND permission = ?4",
            params![
                connection_id,
                grantee_type.trim().to_ascii_uppercase(),
                grantee_id,
                perm_to_str(permission)
            ],
        )
        .map_err(sqlite_err)?;
        Ok(())
    }

    /// Resolve effective permissions for `user_id` on `connection_id`:
    /// - Disabled user -> empty set
    /// - `ADMIN` role -> all 7 `ConnectionPermission`s
    /// - Policy `OPEN` (or no policy row) -> all permissions for `OPERATOR`; `ViewMetadata` + `Query` for `VIEWER`
    /// - Policy `RESTRICTED` -> if `owner_user_id == Some(user_id)` -> all 7 permissions;
    ///   otherwise union of direct `USER` grants and all `GROUP` grants for groups containing `user_id`
    ///   (with `ConnectionAdmin` implying all permissions).
    pub fn evaluate_connection_permissions(
        &self,
        user_id: i64,
        connection_id: i64,
    ) -> ZqlResult<HashSet<ConnectionPermission>> {
        let user = self.get_user(user_id)?;
        if !user.enabled {
            return Ok(HashSet::new());
        }
        let role = user.role.trim().to_ascii_uppercase();
        if role == "ADMIN" {
            return Ok(all_permissions());
        }
        // Fail-Closed for any unknown/corrupted role value.
        if role != "OPERATOR" && role != "VIEWER" {
            return Ok(HashSet::new());
        }

        let conn = self.lock_read_conn()?;
        let policy: Option<(String, Option<i64>)> = {
            let mut pstmt = conn
                .prepare_cached(
                    "SELECT access_mode, owner_user_id FROM connection_access_policy WHERE connection_id = ?1",
                )
                .map_err(sqlite_err)?;
            pstmt
                .query_row(params![connection_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
                .map_err(sqlite_err)?
        };

        let (mode, owner_user_id) = policy.unwrap_or_else(|| ("OPEN".to_string(), None));
        if mode.eq_ignore_ascii_case("OPEN") {
            return match role.as_str() {
                "VIEWER" => Ok(HashSet::from([
                    ConnectionPermission::ViewMetadata,
                    ConnectionPermission::Query,
                ])),
                "OPERATOR" => Ok(all_permissions()),
                _ => Ok(HashSet::new()),
            };
        }

        if owner_user_id == Some(user_id) {
            return Ok(all_permissions());
        }

        let mut perms = HashSet::new();
        let mut stmt = conn
            .prepare_cached(
                "SELECT permission FROM connection_access_grant
                 WHERE connection_id = ?1 AND (
                     (grantee_type = 'USER' AND grantee_id = ?2)
                     OR (grantee_type = 'GROUP' AND grantee_id IN (
                         SELECT group_id FROM app_user_group_member WHERE user_id = ?2
                     ))
                 )",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map(params![connection_id, user_id], |r| r.get::<_, String>(0))
            .map_err(sqlite_err)?;
        for r in rows {
            if let Some(p) = str_to_perm(&r.map_err(sqlite_err)?) {
                perms.insert(p);
            }
        }
        if perms.contains(&ConnectionPermission::ConnectionAdmin) {
            return Ok(all_permissions());
        }
        Ok(perms)
    }

    // ── Personal Access Tokens (`zql_pat_*`) ─────────────────────────────────

    pub fn create_access_token(
        &self,
        user_id: i64,
        name: &str,
        connection_scope: &str,
        connection_ids: &[i64],
        expires_at: Option<&str>,
    ) -> ZqlResult<CreatedAccessToken> {
        let trimmed_name = name.trim();
        if trimmed_name.is_empty() || trimmed_name.chars().count() > 120 {
            return Err(ZqlError::bad_request(StoreMsg::RbacTokenNameEmpty.text()));
        }
        let scope = connection_scope.trim().to_ascii_uppercase();
        if scope != "ALL" && scope != "SELECTED" {
            return Err(ZqlError::bad_request(
                StoreMsg::RbacTokenScopeAllOrSelected.text(),
            ));
        }
        if scope == "SELECTED" && connection_ids.is_empty() {
            return Err(ZqlError::new(
                400,
                ErrorCode::ConnectionScopeRequired,
                StoreMsg::RbacSelectedScopeRequiresConnection.text(),
            ));
        }
        if scope == "ALL" && !connection_ids.is_empty() {
            return Err(ZqlError::bad_request(
                StoreMsg::RbacTokenScopeMismatch.text(),
            ));
        }
        let normalized_expires = match expires_at.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                DateTime::parse_from_rfc3339(raw).map_err(|_| {
                    ZqlError::bad_request(StoreMsg::RbacTokenExpiresAtInvalid.text())
                })?;
                Some(raw.to_string())
            }
            None => None,
        };
        let dedup_conn_ids: Vec<i64> = connection_ids
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        let user = self.get_user(user_id)?;
        let token_id = format!("pat_{}", uuid::Uuid::new_v4().simple());
        let mut raw_secret = [0u8; 24];
        rand::rng().fill_bytes(&mut raw_secret);
        let secret_part = hex_encode(&raw_secret);
        let plaintext = format!("zql_pat_{token_id}.{secret_part}");
        let secret_hash = CryptoService::sha256_hex(plaintext.as_bytes());
        let now = Utc::now().to_rfc3339();

        {
            let mut conn = self.lock_conn()?;
            let tx = conn.transaction().map_err(sqlite_err)?;
            tx.execute(
                "INSERT INTO app_access_token (
                    id, user_id, name, secret_hash, issued_auth_version, issued_provider,
                    connection_scope, expires_at, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    &token_id,
                    user.id,
                    trimmed_name,
                    &secret_hash,
                    user.auth_version,
                    &user.provider,
                    &scope,
                    normalized_expires.as_deref(),
                    &now,
                ],
            )
            .map_err(sqlite_err)?;
            for &cid in &dedup_conn_ids {
                tx.execute(
                    "INSERT OR IGNORE INTO app_access_token_connection (token_id, connection_id) VALUES (?1, ?2)",
                    params![&token_id, cid],
                )
                .map_err(sqlite_err)?;
            }
            tx.commit().map_err(sqlite_err)?;
        }

        let token = AppAccessTokenRecord {
            id: token_id,
            user_id: user.id,
            name: trimmed_name.to_string(),
            issued_auth_version: user.auth_version,
            issued_provider: user.provider,
            connection_scope: scope,
            connection_ids: dedup_conn_ids,
            expires_at: normalized_expires,
            last_used_at: None,
            last_used_ip: None,
            revoked_at: None,
            created_at: now,
        };
        Ok(CreatedAccessToken { token, plaintext })
    }

    pub fn verify_access_token(
        &self,
        plaintext: &str,
        remote_ip: Option<&str>,
    ) -> ZqlResult<Option<VerifiedAccessToken>> {
        let trimmed = plaintext.trim();
        if !trimmed.starts_with("zql_pat_") {
            return Ok(None);
        }
        let secret_hash = CryptoService::sha256_hex(trimmed.as_bytes());
        let now_dt = Utc::now();
        let (mut token, user) = {
            let mut conn = self.lock_read_conn()?;
            let tx = conn.transaction().map_err(sqlite_err)?;

            let token_opt: Option<AppAccessTokenRecord> = {
                let mut tstmt = tx
                    .prepare_cached(
                        "SELECT id, user_id, name, issued_auth_version, issued_provider, connection_scope,
                                expires_at, last_used_at, last_used_ip, revoked_at, created_at
                         FROM app_access_token WHERE secret_hash = ?1",
                    )
                    .map_err(sqlite_err)?;
                tstmt
                    .query_row(params![&secret_hash], |r| {
                        Ok(AppAccessTokenRecord {
                            id: r.get(0)?,
                            user_id: r.get(1)?,
                            name: r.get(2)?,
                            issued_auth_version: r.get(3)?,
                            issued_provider: r.get(4)?,
                            connection_scope: r.get(5)?,
                            connection_ids: Vec::new(),
                            expires_at: r.get(6)?,
                            last_used_at: r.get(7)?,
                            last_used_ip: r.get(8)?,
                            revoked_at: r.get(9)?,
                            created_at: r.get(10)?,
                        })
                    })
                    .optional()
                    .map_err(sqlite_err)?
            };

            let Some(mut token) = token_opt else {
                return Ok(None);
            };
            if token.revoked_at.is_some() {
                return Ok(None);
            }
            if let Some(exp) = token.expires_at.as_deref()
                && DateTime::parse_from_rfc3339(exp).map_or(true, |d| d <= now_dt)
            {
                return Ok(None);
            }

            let user_opt: Option<AppUserRecord> = {
                let mut ustmt = tx
                    .prepare_cached(
                        "SELECT id, provider, subject, username, display_name, role, enabled, auth_version,
                                failed_login_attempts, locked_until, last_login_at, created_at, updated_at
                         FROM app_user WHERE id = ?1",
                    )
                    .map_err(sqlite_err)?;
                ustmt
                    .query_row(params![token.user_id], map_user_row)
                    .optional()
                    .map_err(sqlite_err)?
            };
            let Some(user) = user_opt else {
                return Ok(None);
            };
            if !user.enabled || user.auth_version != token.issued_auth_version {
                return Ok(None);
            }

            {
                let mut cstmt = tx
                    .prepare_cached("SELECT connection_id FROM app_access_token_connection WHERE token_id = ?1 ORDER BY connection_id ASC")
                    .map_err(sqlite_err)?;
                token.connection_ids = cstmt
                    .query_map(params![&token.id], |r| r.get::<_, i64>(0))
                    .map_err(sqlite_err)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(sqlite_err)?;
            }

            (token, user)
        };

        let should_persist_last_used = {
            let mut cache = self
                .pat_last_used_cache()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let now_inst = Instant::now();
            let needs_write = if token.last_used_at.is_none() {
                true
            } else {
                match cache.get(&token.id) {
                    Some((last_written, last_ip)) => {
                        last_ip.as_deref() != remote_ip
                            || now_inst.saturating_duration_since(*last_written)
                                >= PAT_LAST_USED_DEBOUNCE
                    }
                    None => true,
                }
            };
            if needs_write {
                if cache.len() >= PAT_LAST_USED_CACHE_PRUNE_THRESHOLD {
                    cache.retain(|_, (ts, _)| {
                        now_inst.saturating_duration_since(*ts) < PAT_LAST_USED_DEBOUNCE
                    });
                }
                cache.insert(
                    token.id.clone(),
                    (now_inst, remote_ip.map(ToString::to_string)),
                );
            }
            needs_write
        };

        if should_persist_last_used {
            let now = now_dt.to_rfc3339();
            let updated = {
                let conn = self.lock_conn()?;
                let mut ustmt = conn
                    .prepare_cached(
                        "UPDATE app_access_token SET last_used_at = ?1, last_used_ip = ?2 WHERE id = ?3 AND revoked_at IS NULL",
                    )
                    .map_err(sqlite_err)?;
                ustmt
                    .execute(params![&now, remote_ip, &token.id])
                    .map_err(sqlite_err)?
            };
            if updated == 0 {
                if let Ok(mut cache) = self.pat_last_used_cache().lock() {
                    cache.remove(&token.id);
                }
                return Ok(None);
            }
            token.last_used_at = Some(now);
            token.last_used_ip = remote_ip.map(ToString::to_string);
        }
        Ok(Some(VerifiedAccessToken { user, token }))
    }

    pub fn revoke_access_token(&self, token_id: &str) -> ZqlResult<()> {
        let now = Utc::now().to_rfc3339();
        {
            let conn = self.lock_conn()?;
            conn.execute(
                "UPDATE app_access_token SET revoked_at = COALESCE(revoked_at, ?1) WHERE id = ?2",
                params![&now, token_id],
            )
            .map_err(sqlite_err)?;
        }
        if let Ok(mut cache) = self.pat_last_used_cache().lock() {
            cache.remove(token_id);
        }
        Ok(())
    }

    pub fn list_user_access_tokens(&self, user_id: i64) -> ZqlResult<Vec<AppAccessTokenRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, user_id, name, issued_auth_version, issued_provider, connection_scope,
                        expires_at, last_used_at, last_used_ip, revoked_at, created_at
                 FROM app_access_token WHERE user_id = ?1 ORDER BY created_at DESC",
            )
            .map_err(sqlite_err)?;
        let mut tokens = stmt
            .query_map(params![user_id], |r| {
                Ok(AppAccessTokenRecord {
                    id: r.get(0)?,
                    user_id: r.get(1)?,
                    name: r.get(2)?,
                    issued_auth_version: r.get(3)?,
                    issued_provider: r.get(4)?,
                    connection_scope: r.get(5)?,
                    connection_ids: Vec::new(),
                    expires_at: r.get(6)?,
                    last_used_at: r.get(7)?,
                    last_used_ip: r.get(8)?,
                    revoked_at: r.get(9)?,
                    created_at: r.get(10)?,
                })
            })
            .map_err(sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite_err)?;

        for tok in &mut tokens {
            let mut cstmt = conn
                .prepare("SELECT connection_id FROM app_access_token_connection WHERE token_id = ?1 ORDER BY connection_id ASC")
                .map_err(sqlite_err)?;
            tok.connection_ids = cstmt
                .query_map(params![&tok.id], |r| r.get::<_, i64>(0))
                .map_err(sqlite_err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(sqlite_err)?;
        }
        Ok(tokens)
    }

    /// Check if a PAT allows access to `connection_id`.
    pub fn token_allows_connection(token: &AppAccessTokenRecord, connection_id: i64) -> bool {
        token.connection_scope.eq_ignore_ascii_case("ALL")
            || token.connection_ids.contains(&connection_id)
    }
}

pub fn hash_password_argon2(password: &str) -> ZqlResult<String> {
    let mut salt_bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut salt_bytes);
    let hash = Argon2::default()
        .hash_password_with_salt(password.as_bytes(), &salt_bytes)
        .map_err(|e| ZqlError::new(500, ErrorCode::InternalError, format!("Argon2 hash: {e}")))?;
    Ok(hash.to_string())
}

pub fn verify_password_argon2(password: &str, phc_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(phc_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

fn map_user_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AppUserRecord> {
    Ok(AppUserRecord {
        id: r.get(0)?,
        provider: r.get(1)?,
        subject: r.get(2)?,
        username: r.get(3)?,
        display_name: r.get(4)?,
        role: r.get(5)?,
        enabled: int_to_bool(r.get(6)?),
        auth_version: r.get(7)?,
        failed_login_attempts: r.get(8)?,
        locked_until: r.get(9)?,
        last_login_at: r.get(10)?,
        created_at: r.get(11)?,
        updated_at: r.get(12)?,
    })
}

fn all_permissions() -> HashSet<ConnectionPermission> {
    HashSet::from([
        ConnectionPermission::ViewMetadata,
        ConnectionPermission::Query,
        ConnectionPermission::DataWrite,
        ConnectionPermission::Ddl,
        ConnectionPermission::Export,
        ConnectionPermission::BackupRestore,
        ConnectionPermission::ConnectionAdmin,
    ])
}

fn perm_to_str(p: ConnectionPermission) -> &'static str {
    match p {
        ConnectionPermission::ViewMetadata => "VIEW_METADATA",
        ConnectionPermission::Query => "QUERY",
        ConnectionPermission::DataWrite => "DATA_WRITE",
        ConnectionPermission::Ddl => "DDL",
        ConnectionPermission::Export => "EXPORT",
        ConnectionPermission::BackupRestore => "BACKUP_RESTORE",
        ConnectionPermission::ConnectionAdmin => "CONNECTION_ADMIN",
    }
}

pub(crate) fn map_unique_username_err(err: rusqlite::Error) -> ZqlError {
    if let rusqlite::Error::SqliteFailure(ref f, _) = err
        && f.code == rusqlite::ErrorCode::ConstraintViolation
    {
        return ZqlError::conflict(ErrorCode::BadRequest, StoreMsg::RbacUsernameTaken.text());
    }
    sqlite_err(err)
}

pub(crate) fn map_unique_group_err(err: rusqlite::Error) -> ZqlError {
    if let rusqlite::Error::SqliteFailure(ref f, _) = err
        && f.code == rusqlite::ErrorCode::ConstraintViolation
    {
        return ZqlError::conflict(
            ErrorCode::BadRequest,
            StoreMsg::RbacUserGroupNameTaken.text(),
        );
    }
    sqlite_err(err)
}

fn str_to_perm(s: &str) -> Option<ConnectionPermission> {
    match s.trim().to_ascii_uppercase().as_str() {
        "VIEW_METADATA" => Some(ConnectionPermission::ViewMetadata),
        "QUERY" => Some(ConnectionPermission::Query),
        "DATA_WRITE" => Some(ConnectionPermission::DataWrite),
        "DDL" => Some(ConnectionPermission::Ddl),
        "EXPORT" => Some(ConnectionPermission::Export),
        "BACKUP_RESTORE" => Some(ConnectionPermission::BackupRestore),
        "CONNECTION_ADMIN" => Some(ConnectionPermission::ConnectionAdmin),
        _ => None,
    }
}

#[cfg(test)]
mod perf_phase1_tests {
    use super::*;
    use crate::audit::NewAuditEvent;
    use zql_core::{ConnectionRequest, DbType, Environment};

    #[test]
    fn argon2_verifies_legacy_phc_and_fresh_hashes() {
        // Standard PHC Argon2id v19 hash vector (identical format emitted by argon2 0.5).
        let legacy_phc = "$argon2id$v=19$m=65536,t=2,p=1$c29tZXNhbHQ$CTFhFdXPJO1aFaMaO6Mm5c8y7cJHAph8ArZWb2GRPPc";
        assert!(verify_password_argon2("password", legacy_phc));
        assert!(!verify_password_argon2("wrong-password", legacy_phc));

        let fresh = hash_password_argon2("CorrectHorseBattery1!").unwrap();
        assert!(fresh.starts_with("$argon2id$v=19$"));
        assert!(verify_password_argon2("CorrectHorseBattery1!", &fresh));
        assert!(!verify_password_argon2("WrongPassword1!", &fresh));
    }

    #[test]
    fn pat_last_used_debounces_same_ip_and_flushes_on_ip_change() {
        let store = Store::open_in_memory("test-master-key").unwrap();
        let user = store
            .create_local_user("alice", "Alice", "CorrectHorseBattery1!", "ADMIN")
            .unwrap();
        let created = store
            .create_access_token(user.id, "cli", "ALL", &[], None)
            .unwrap();

        let first = store
            .verify_access_token(&created.plaintext, Some("127.0.0.1"))
            .unwrap()
            .expect("first verify succeeds");
        let first_ts = first
            .token
            .last_used_at
            .clone()
            .expect("first verify writes last_used_at");
        assert_eq!(first.token.last_used_ip.as_deref(), Some("127.0.0.1"));

        // Second verify within 60s from same IP must skip SQLite UPDATE (timestamp stays identical).
        std::thread::sleep(StdDuration::from_millis(5));
        let second = store
            .verify_access_token(&created.plaintext, Some("127.0.0.1"))
            .unwrap()
            .expect("second verify succeeds");
        assert_eq!(
            second.token.last_used_at.as_deref(),
            Some(first_ts.as_str())
        );

        // Verify from a different IP must immediately persist the updated IP and timestamp.
        let third = store
            .verify_access_token(&created.plaintext, Some("10.0.0.2"))
            .unwrap()
            .expect("ip-change verify succeeds");
        assert_eq!(third.token.last_used_ip.as_deref(), Some("10.0.0.2"));
        assert_ne!(third.token.last_used_at.as_deref(), Some(first_ts.as_str()));

        // Simulate >60s elapsed in cache -> next same-IP verify flushes to SQLite.
        {
            let mut cache = store.pat_last_used_cache().lock().unwrap();
            if let Some(entry) = cache.get_mut(&created.token.id) {
                entry.0 = Instant::now() - StdDuration::from_secs(61);
            }
        }
        std::thread::sleep(StdDuration::from_millis(5));
        let fourth = store
            .verify_access_token(&created.plaintext, Some("10.0.0.2"))
            .unwrap()
            .expect("post-window verify succeeds");
        assert_ne!(fourth.token.last_used_at, third.token.last_used_at);
    }

    #[test]
    fn auth_hash_indexes_exist_and_connections_version_tracks_mutations() {
        let store = Store::open_in_memory("test-master-key").unwrap();
        {
            let conn = store.lock_conn().unwrap();
            let pat_idx: i64 = conn
                .query_row(
                    "SELECT COUNT(1) FROM sqlite_master WHERE type='index' AND name='idx_app_access_token_secret_hash'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            let mcp_idx: i64 = conn
                .query_row(
                    "SELECT COUNT(1) FROM sqlite_master WHERE type='index' AND name='idx_mcp_agent_key_hash'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(pat_idx, 1);
            assert_eq!(mcp_idx, 1);
        }

        let v0 = store.connections_version();
        let created = store
            .create_connection(&ConnectionRequest {
                name: "demo".into(),
                db_type: DbType::Sqlite,
                jdbc_url: "jdbc:sqlite::memory:".into(),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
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
        let v1 = store.connections_version();
        assert!(v1 > v0);

        let _ = store
            .update_connection(
                created.id,
                &ConnectionRequest {
                    name: "demo-renamed".into(),
                    db_type: DbType::Sqlite,
                    jdbc_url: "jdbc:sqlite::memory:".into(),
                    username: String::new(),
                    password: None,
                    environment: Environment::Dev,
                    readonly: true,
                    driver_mode: Default::default(),
                    group_name: None,
                    tags: None,
                    default_schema: None,
                    init_sql: None,
                    description: None,
                    ssh: None,
                },
            )
            .unwrap();
        let v2 = store.connections_version();
        assert!(v2 > v1);

        let (hist, audit) = store
            .record_sql_history_and_audit(
                created.id,
                "SELECT 1",
                "Query",
                "SUCCESS",
                2,
                None,
                "alice",
                &NewAuditEvent {
                    actor: "alice".into(),
                    action: "SQL_QUERY".into(),
                    connection_id: Some(created.id),
                    target: Some(format!("connection:{}", created.id)),
                    detail: Some("SELECT 1".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(hist.sql_text, "SELECT 1");
        assert!(audit.event_hash.is_some());
        let verified = store.verify_audit_chain().unwrap();
        assert_eq!(verified.status, crate::audit::AuditChainStatus::Valid);
        assert_eq!(verified.checked_count, 1);

        store.delete_connection(created.id, true).unwrap();
        assert!(store.connections_version() > v2);
    }
}
