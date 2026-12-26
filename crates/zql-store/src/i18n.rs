//! Trilingual message catalog and dynamic formatters for `zql-store`.

use std::fmt::Display;
use zql_core::i18n::{Locale, current_locale, en_plural};

zql_core::define_messages! {
    /// Static trilingual message keys owned by `zql-store`.
    pub enum StoreMsg {
        // Audit log & webhook errors
        AuditNotFound => ("审计记录不存在。", "稽核記錄不存在。", "Audit log entry not found."),
        AuditWebhookEmbeddedCredentials => (
            "审计 Webhook URL 不允许包含内嵌凭据。",
            "稽核 Webhook URL 不允許包含內嵌憑證。",
            "Audit webhook URL must not contain embedded credentials."
        ),
        AuditWebhookMissingHost => (
            "审计 Webhook URL 缺少主机名。",
            "稽核 Webhook URL 缺少主機名稱。",
            "Audit webhook URL is missing a hostname."
        ),
        AuditChainHeadAnchorMismatch => (
            "审计链末端与 audit_chain_state.anchor_hash 不一致（可能存在尾部截断）。",
            "稽核鏈末端與 audit_chain_state.anchor_hash 不一致（可能存在尾部截斷）。",
            "Audit chain head does not match audit_chain_state.anchor_hash (possible tail truncation)."
        ),
        AuditChainAnchorMissing => (
            "审计链锚点 audit_chain_state 缺失或已被清空。",
            "稽核鏈錨點 audit_chain_state 缺失或已被清空。",
            "Audit chain anchor in audit_chain_state is missing or has been cleared."
        ),

        // Crypto & master key errors
        MasterKeyEmpty => (
            "主密钥材料不能为空。",
            "主金鑰材料不能為空。",
            "Master key material cannot be empty."
        ),
        MasterKeyInvalidChars => (
            "主密钥材料不能包含换行符或空字符。",
            "主金鑰材料不能包含換行符號或空字元。",
            "Master key material must not contain newlines or NUL characters."
        ),
        ArchiveHeaderEncodeFailed => (
            "归档头编码失败。",
            "封存檔標頭編碼失敗。",
            "Failed to encode archive header."
        ),

        // Ops repo errors & status messages
        InterruptedJobRecovery => (
            "进程异常重启，任务已中断恢复",
            "程序異常重啟，任務已中斷恢復",
            "Process restarted unexpectedly; interrupted job recovered as failed"
        ),
        InterruptedRestoreCommitUnknown => (
            "进程在恢复提交阶段异常重启，数据库提交结果未知，请先核查目标库后再决定是否重试",
            "程序在還原提交階段異常重啟，資料庫提交結果未知，請先核查目標庫後再決定是否重試",
            "Process restarted unexpectedly during restore commit; database outcome is unknown—verify target state before retrying"
        ),
        RemoteUploadCompleted => (
            "远端上传完成",
            "遠端上傳完成",
            "Remote upload completed"
        ),
        TaskNotFoundOrConnectionChanged => (
            "任务不存在或所属连接已改变。",
            "任務不存在或所屬連線已變更。",
            "Task does not exist or its connection has changed."
        ),
        NoRunningBackupRecord => (
            "未找到正在执行的备份记录。",
            "找不到正在執行的備份記錄。",
            "No running backup record found."
        ),
        BackupHistoryNotFound => (
            "找不到该备份历史。",
            "找不到該筆備份歷史。",
            "Backup history entry not found."
        ),
        RestoreJobStatusChanged => (
            "恢复任务状态已变化。",
            "還原任務狀態已變更。",
            "Restore job status has changed."
        ),
        SnapshotNotFound => (
            "快照不存在。",
            "快照不存在。",
            "Schema snapshot not found."
        ),
        SnapshotScheduleNotFound => (
            "快照计划不存在。",
            "快照排程不存在。",
            "Schema snapshot schedule not found."
        ),
        ScheduledQueryNotFoundOrConnectionChanged => (
            "定时任务不存在或连接已改变。",
            "排程任務不存在或連線已變更。",
            "Scheduled query does not exist or its connection has changed."
        ),
        ExportRunNotFound => (
            "找不到该任务的成功导出记录。",
            "找不到該任務的成功匯出記錄。",
            "No successful export run found for this task."
        ),

        // SQL dev errors
        SqlFileCannotReexecute => (
            "当前文件无法再次执行。",
            "目前檔案無法再次執行。",
            "This SQL file cannot be executed again."
        ),

        // RBAC auth, user & admin errors
        RbacUsernameEmpty => (
            "用户名不能为空。",
            "使用者名稱不能為空。",
            "Username cannot be empty."
        ),
        RbacPasswordTooShort => (
            "密码长度至少为 8 个字符。",
            "密碼長度至少為 8 個字元。",
            "Password must be at least 8 characters."
        ),
        RbacInvalidCredentials => (
            "用户名或密码错误。",
            "使用者名稱或密碼錯誤。",
            "Invalid username or password."
        ),
        RbacAccountDisabled => (
            "该用户账号已被禁用。",
            "此使用者帳號已停用。",
            "User account is disabled."
        ),
        RbacAccountLocked => (
            "由于多次登录失败，该账号已暂时锁定，请稍后重试。",
            "由於多次登入失敗，此帳號已暫時鎖定，請稍後再試。",
            "Account is temporarily locked due to repeated failed login attempts."
        ),
        RbacAccessModeOpenOrRestricted => (
            "访问模式必须为 OPEN 或 RESTRICTED。",
            "存取模式必須為 OPEN 或 RESTRICTED。",
            "Access mode must be OPEN or RESTRICTED."
        ),
        RbacTokenScopeAllOrSelected => (
            "令牌授权范围必须为 ALL 或 SELECTED。",
            "權杖授權範圍必須為 ALL 或 SELECTED。",
            "Token connection scope must be ALL or SELECTED."
        ),
        RbacSelectedScopeRequiresConnection => (
            "授权范围为 SELECTED 时至少需要指定一个连接。",
            "授權範圍為 SELECTED 時至少需要指定一個連線。",
            "SELECTED connection scope requires at least one connection."
        ),
        RbacCannotModifySelfRole => (
            "不能删除、停用或降低当前登录账号的角色。",
            "無法刪除、停用或降低目前登入帳號的角色。",
            "Cannot delete, disable, or demote the currently signed-in account."
        ),
        RbacMustKeepOneAdmin => (
            "必须保留至少一个启用的管理员。",
            "必須保留至少一位啟用的管理員。",
            "At least one enabled administrator must remain."
        ),
        RbacGranteeMustBeUserOrGroup => (
            "授权对象必须为用户或用户组。",
            "授權對象必須為使用者或使用者群組。",
            "Grantee must be a user or a user group."
        ),
        RbacGranteeNotFound => (
            "授权对象不存在。",
            "授權對象不存在。",
            "Grantee does not exist."
        ),
        RbacInvalidUserInput => (
            "账号名称、显示名或角色无效。",
            "帳號名稱、顯示名稱或角色無效。",
            "Invalid username, display name, or role."
        ),
        RbacInvalidPasswordLength => (
            "密码长度应为 12 至 1000 个字符。",
            "密碼長度應為 12 至 1000 個字元。",
            "Password length must be between 12 and 1000 characters."
        ),
        RbacEditableLocalUserNotFound => (
            "找不到可编辑的本地用户。",
            "找不到可編輯的本機使用者。",
            "No editable local user found."
        ),
        RbacDeletableLocalUserNotFound => (
            "找不到可删除的本地用户。",
            "找不到可刪除的本機使用者。",
            "No deletable local user found."
        ),
        RbacInvalidUserGroupName => (
            "用户组名称无效。",
            "使用者群組名稱無效。",
            "Invalid user group name."
        ),
        RbacUserGroupNotFound => (
            "用户组不存在。",
            "使用者群組不存在。",
            "User group does not exist."
        ),
        RbacInvalidAccessMode => (
            "访问模式无效。",
            "存取模式無效。",
            "Invalid access mode."
        ),
        RbacTokenScopeMismatch => (
            "令牌授权范围与连接列表不符。",
            "權杖授權範圍與連線清單不符。",
            "Token connection scope does not match the provided connection list."
        ),
        RbacOnlyModifyOwnActiveToken => (
            "只能修改本人尚未吊销的令牌。",
            "只能修改本人尚未撤銷的權杖。",
            "You can only modify your own active (unrevoked) access tokens."
        ),
        RbacUsernameTaken => (
            "用户名已存在（不区分大小写）。",
            "使用者名稱已存在（不區分大小寫）。",
            "Username already exists (case-insensitive)."
        ),
        RbacUserGroupNameTaken => (
            "用户组名称已存在。",
            "使用者群組名稱已存在。",
            "User group name already exists."
        ),
        RbacTokenNameEmpty => (
            "令牌名称不能为空或超过 120 个字符。",
            "權杖名稱不能為空或超過 120 個字元。",
            "Access token name must not be empty or exceed 120 characters."
        ),
        RbacTokenExpiresAtInvalid => (
            "令牌过期时间格式无效（需为 RFC 3339 时间戳）。",
            "權杖過期時間格式無效（需為 RFC 3339 時間戳記）。",
            "Access token expiration timestamp is invalid (expected RFC 3339)."
        ),

        // MCP settings & agent validation errors
        McpSettingsOutOfRange => (
            "MCP 限制配置数值超出允许的安全范围。",
            "MCP 限制設定數值超出允許的安全範圍。",
            "MCP settings limit values are outside the allowed safety bounds."
        ),
        McpReadonlyConnectionWriteDenied => (
            "只读连接禁止授予 MCP 写入或完全权限（仅允许 READ_ONLY）。",
            "唯讀連線禁止授予 MCP 寫入或完整權限（僅允許 READ_ONLY）。",
            "Read-only connections cannot be granted MCP write or full access (READ_ONLY only)."
        ),
        McpDuplicateConnectionGrant => (
            "MCP Agent 授权列表中包含重复的连接。",
            "MCP Agent 授權清單中包含重複的連線。",
            "MCP agent grants contain a duplicate connection entry."
        ),
        McpAgentIdEmpty => (
            "MCP Agent ID 不能为空。",
            "MCP Agent ID 不能為空。",
            "MCP agent ID cannot be empty."
        ),
        McpAgentIdTaken => (
            "MCP Agent ID 已存在。",
            "MCP Agent ID 已存在。",
            "MCP agent ID already exists."
        ),

        // SQL snippet & storage profile validation errors
        SnippetNameEmpty => (
            "SQL 片段名称不能为空。",
            "SQL 片段名稱不能為空。",
            "SQL snippet name cannot be empty."
        ),
        SnippetSqlEmpty => (
            "SQL 片段内容不能为空。",
            "SQL 片段內容不能為空。",
            "SQL snippet SQL text cannot be empty."
        ),
        SnippetVisibilityInvalid => (
            "SQL 片段可见性必须为 PRIVATE 或 SHARED。",
            "SQL 片段可見性必須為 PRIVATE 或 SHARED。",
            "SQL snippet visibility must be PRIVATE or SHARED."
        ),
        StorageProfileNameTaken => (
            "存储配置名称已存在。",
            "儲存設定名稱已存在。",
            "Storage profile name already exists."
        ),
    }
}

/// Format an archive-import conflict-renamed connection or MCP agent name for `locale`.
///
/// The generated name is persisted into SQLite at import time and never mutated by subsequent
/// language switches.
pub fn format_import_rename(base: &str, index: usize, locale: Locale) -> String {
    if index <= 1 {
        match locale {
            Locale::ZhCn => format!("{base}（导入）"),
            Locale::ZhTw => format!("{base}（匯入）"),
            Locale::En => format!("{base} (Imported)"),
        }
    } else {
        match locale {
            Locale::ZhCn => format!("{base}（导入 {index}）"),
            Locale::ZhTw => format!("{base}（匯入 {index}）"),
            Locale::En => format!("{base} (Imported {index})"),
        }
    }
}

pub(crate) fn format_import_rename_uuid(base: &str, id: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{base}（导入 {id}）"),
        Locale::ZhTw => format!("{base}（匯入 {id}）"),
        Locale::En => format!("{base} (Imported {id})"),
    }
}

pub(crate) fn format_unsupported_archive_conflict(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("不支持的配置归档冲突策略：{other}（仅支持 skip / rename / overwrite）")
        }
        Locale::ZhTw => {
            format!("不支援的設定封存衝突策略：{other}（僅支援 skip / rename / overwrite）")
        }
        Locale::En => format!(
            "Unsupported config archive conflict policy: {other} (supported: skip / rename / overwrite)"
        ),
    }
}

// Audit webhook & verification formatters
pub(crate) fn format_audit_webhook_invalid_url(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的审计 Webhook URL：{err}"),
        Locale::ZhTw => format!("無效的稽核 Webhook URL：{err}"),
        Locale::En => format!("Invalid audit webhook URL: {err}"),
    }
}

pub(crate) fn format_audit_webhook_scheme_rejected(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("审计 Webhook 仅允许 http/https 协议，已拒绝协议：{other}"),
        Locale::ZhTw => format!("稽核 Webhook 僅允許 http/https 通訊協定，已拒絕：{other}"),
        Locale::En => {
            format!("Audit webhook only allows http/https schemes; rejected scheme: {other}")
        }
    }
}

pub(crate) fn format_audit_webhook_ip_blocked(host: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "审计 Webhook 目标地址被安全策略拒绝（禁止访问环回/内网/云元数据地址：{host}）。"
        ),
        Locale::ZhTw => format!(
            "稽核 Webhook 目標位址被安全原則拒絕（禁止存取環回/內網/雲端中繼資料位址：{host}）。"
        ),
        Locale::En => format!(
            "Audit webhook target address blocked by security policy (loopback/private/cloud-metadata address forbidden: {host})."
        ),
    }
}

pub(crate) fn format_audit_webhook_host_blocked(host: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("审计 Webhook 目标主机名被安全策略拒绝：{host}"),
        Locale::ZhTw => format!("稽核 Webhook 目標主機名稱被安全原則拒絕：{host}"),
        Locale::En => format!("Audit webhook target hostname blocked by security policy: {host}"),
    }
}

pub(crate) fn format_audit_preceding_missing_hash(start_id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("审计记录 #{start_id} 的前驱行缺少 event_hash（此前已存在链式记录）。")
        }
        Locale::ZhTw => {
            format!("稽核記錄 #{start_id} 的前驅列缺少 event_hash（此前已存在鏈式記錄）。")
        }
        Locale::En => {
            format!("Audit row preceding #{start_id} is missing event_hash after chained rows")
        }
    }
}

pub(crate) fn format_audit_row_missing_hash(id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("审计记录 #{id} 在链式记录之后缺少 event_hash。"),
        Locale::ZhTw => format!("稽核記錄 #{id} 在鏈式記錄之後缺少 event_hash。"),
        Locale::En => format!("Audit row #{id} is missing event_hash after chained rows"),
    }
}

pub(crate) fn format_audit_first_row_non_null_prev(id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("首条链式审计记录 #{id} 的 prev_hash 非空（可能存在头部删除篡改）。")
        }
        Locale::ZhTw => {
            format!("首筆鏈式稽核記錄 #{id} 的 prev_hash 非空（可能存在頭部刪除竄改）。")
        }
        Locale::En => format!(
            "First chained audit row #{id} has non-null prev_hash (possible head deletion tampering)"
        ),
    }
}

pub(crate) fn format_audit_prev_hash_mismatch(id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("审计记录 #{id} 的 prev_hash 与前驱 event_hash 不一致。"),
        Locale::ZhTw => format!("稽核記錄 #{id} 的 prev_hash 與前驅 event_hash 不一致。"),
        Locale::En => format!("Audit row #{id} prev_hash does not match preceding event_hash"),
    }
}

pub(crate) fn format_audit_event_hash_mismatch(id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("审计记录 #{id} 的 event_hash 校验不匹配（检测到篡改）。"),
        Locale::ZhTw => format!("稽核記錄 #{id} 的 event_hash 驗證不符（偵測到竄改）。"),
        Locale::En => format!("Audit row #{id} event_hash mismatch (tampering detected)"),
    }
}

pub(crate) fn format_audit_verified_valid(checked: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("已校验 {checked} 条链式审计记录。"),
        Locale::ZhTw => format!("已驗證 {checked} 筆鏈式稽核記錄。"),
        Locale::En => format!(
            "Verified {checked} chained audit {}",
            en_plural(checked, "event", "events")
        ),
    }
}

pub(crate) fn format_audit_verified_partial(checked: usize, unchained: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "已校验 {checked} 条链式审计记录；链起点之前存在 {unchained} 条历史未入链记录。"
        ),
        Locale::ZhTw => format!(
            "已驗證 {checked} 筆鏈式稽核記錄；鏈起點之前存在 {unchained} 筆歷史未入鏈記錄。"
        ),
        Locale::En => format!(
            "Verified {checked} chained {}; {unchained} legacy unchained {} precede chain start",
            en_plural(checked, "event", "events"),
            en_plural(unchained, "row", "rows")
        ),
    }
}

// Crypto / master key formatters
pub(crate) fn format_master_key_db_open_failed(path: impl Display, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法只读打开本地数据库 {path} 进行主密钥校验：{err}"),
        Locale::ZhTw => format!("無法以唯讀模式開啟本機資料庫 {path} 進行主金鑰驗證：{err}"),
        Locale::En => {
            format!("Failed to open local database {path} read-only to verify master key: {err}")
        }
    }
}

pub(crate) fn format_master_key_decrypt_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("提供的主密钥无法解密本地数据库中的已有密文，已中止接管以防凭据不可读：{err}")
        }
        Locale::ZhTw => {
            format!("提供的主金鑰無法解密本機資料庫中的現有密文，已中止接管以防憑證無法讀取：{err}")
        }
        Locale::En => format!(
            "Provided master key cannot decrypt existing secrets in the local database; adoption aborted to prevent unreadable credentials: {err}"
        ),
    }
}

pub(crate) fn format_keychain_sync_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("OS Keychain 同步失败（密钥文件已写入）：{err}"),
        Locale::ZhTw => format!("OS Keychain 同步失敗（金鑰檔案已寫入）：{err}"),
        Locale::En => format!("Failed to sync OS Keychain (key file was written): {err}"),
    }
}

pub(crate) fn format_keychain_unavailable(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("OS Keychain 不可用（密钥文件已写入）：{err}"),
        Locale::ZhTw => format!("OS Keychain 無法使用（金鑰檔案已寫入）：{err}"),
        Locale::En => format!("OS Keychain unavailable (key file was written): {err}"),
    }
}

pub(crate) fn format_key_file_missing_parent(path: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("密钥文件路径缺少父目录：{path}"),
        Locale::ZhTw => format!("金鑰檔案路徑缺少上層目錄：{path}"),
        Locale::En => format!("Key file path is missing a parent directory: {path}"),
    }
}

// RBAC formatters
pub(crate) fn format_rbac_user_not_found(id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("用户 #{id} 不存在。"),
        Locale::ZhTw => format!("使用者 #{id} 不存在。"),
        Locale::En => format!("User #{id} not found."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use crate::rbac_repo::{DEFAULT_LOCKOUT_THRESHOLD, admin::UserInput};
    use zql_core::{
        ConnectionPermission, ErrorCode,
        i18n::{assert_messages_valid, contains_cjk, with_locale},
    };

    #[test]
    fn store_dictionary_is_complete_and_clean() {
        assert_messages_valid(StoreMsg::ALL, StoreMsg::get);
    }

    #[test]
    fn store_formatters_produce_clean_english() {
        with_locale(Locale::En, || {
            for s in [
                format_import_rename("prod-db", 1, Locale::En),
                format_import_rename("prod-db", 2, Locale::En),
                format_unsupported_archive_conflict("merge"),
                format_audit_webhook_invalid_url("bad"),
                format_audit_webhook_scheme_rejected("ftp"),
                format_audit_webhook_ip_blocked("127.0.0.1"),
                format_audit_webhook_host_blocked("localhost"),
                format_audit_preceding_missing_hash(3),
                format_audit_row_missing_hash(4),
                format_audit_first_row_non_null_prev(1),
                format_audit_prev_hash_mismatch(2),
                format_audit_event_hash_mismatch(5),
                format_audit_verified_valid(1),
                format_audit_verified_valid(3),
                format_audit_verified_partial(1, 2),
                format_master_key_db_open_failed("/tmp/a.db", "io"),
                format_master_key_decrypt_failed("bad tag"),
                format_keychain_sync_failed("denied"),
                format_keychain_unavailable("missing"),
                format_key_file_missing_parent("key"),
                format_rbac_user_not_found(42),
            ] {
                assert!(!s.trim().is_empty());
                assert!(!contains_cjk(&s), "English formatter leaked CJK: {s}");
            }
        });
    }

    #[test]
    fn rbac_repo_errors_follow_scoped_locale_across_all_three_languages() {
        let store = Store::open_in_memory("rbac-i18n-test-key").unwrap();
        let admin = store
            .create_local_user("admin_i18n", "Admin", "AdminPass#2026!", "ADMIN")
            .unwrap();
        let active = store
            .create_local_user("alice_i18n", "Alice", "AlicePass#2026!", "OPERATOR")
            .unwrap();
        let disabled = store
            .create_local_user("disabled_i18n", "Disabled", "DisabledPass#2026!", "VIEWER")
            .unwrap();
        store
            .save_local_user(
                Some(disabled.id),
                Some(admin.id),
                &UserInput {
                    username: disabled.username.clone(),
                    display_name: disabled.display_name.clone(),
                    role: disabled.role.clone(),
                    enabled: false,
                    password: None,
                },
            )
            .unwrap();
        let locked = store
            .create_local_user("locked_i18n", "Locked", "LockedPass#2026!", "VIEWER")
            .unwrap();
        for _ in 0..DEFAULT_LOCKOUT_THRESHOLD {
            let err = store
                .authenticate_local_user(&locked.username, "WrongPass#2026!")
                .unwrap_err();
            assert_eq!(err.status, 401);
            assert_eq!(err.code, ErrorCode::AuthRequired);
        }

        for &loc in Locale::ALL {
            with_locale(loc, || {
                // create_local_user validation errors
                let empty_user = store
                    .create_local_user("   ", "Empty", "ValidPass#2026!", "VIEWER")
                    .unwrap_err();
                assert_eq!(empty_user.status, 400);
                assert_eq!(empty_user.message, StoreMsg::RbacUsernameEmpty.get(loc));

                let short_pw = store
                    .create_local_user("short_pw", "Short", "1234567", "VIEWER")
                    .unwrap_err();
                assert_eq!(short_pw.status, 400);
                assert_eq!(
                    short_pw.message,
                    StoreMsg::RbacInvalidPasswordLength.get(loc)
                );

                // get_user 404 error
                let missing_user = store.get_user(999_999).unwrap_err();
                assert_eq!(missing_user.status, 404);
                assert_eq!(missing_user.code, ErrorCode::NotFound);
                assert_eq!(missing_user.message, format_rbac_user_not_found(999_999));

                // authenticate_local_user: unknown user, wrong password, disabled, locked
                let unknown_err = store
                    .authenticate_local_user("no_such_user", "AnyPass#2026!")
                    .unwrap_err();
                assert_eq!(unknown_err.status, 401);
                assert_eq!(unknown_err.code, ErrorCode::AuthRequired);
                assert_eq!(
                    unknown_err.message,
                    StoreMsg::RbacInvalidCredentials.get(loc)
                );

                let wrong_pw_err = store
                    .authenticate_local_user(&active.username, "WrongPass#2026!")
                    .unwrap_err();
                assert_eq!(wrong_pw_err.status, 401);
                assert_eq!(wrong_pw_err.code, ErrorCode::AuthRequired);
                assert_eq!(
                    wrong_pw_err.message,
                    StoreMsg::RbacInvalidCredentials.get(loc)
                );

                let disabled_err = store
                    .authenticate_local_user(&disabled.username, "DisabledPass#2026!")
                    .unwrap_err();
                assert_eq!(disabled_err.status, 403);
                assert_eq!(disabled_err.code, ErrorCode::AccessDenied);
                assert_eq!(disabled_err.message, StoreMsg::RbacAccountDisabled.get(loc));

                let locked_err = store
                    .authenticate_local_user(&locked.username, "LockedPass#2026!")
                    .unwrap_err();
                assert_eq!(locked_err.status, 423);
                assert_eq!(locked_err.code, ErrorCode::AccessDenied);
                assert_eq!(locked_err.message, StoreMsg::RbacAccountLocked.get(loc));

                // Policy / grant / PAT validation errors
                let bad_mode = store
                    .set_connection_access_policy(1, "INVALID_MODE", None)
                    .unwrap_err();
                assert_eq!(bad_mode.status, 400);
                assert_eq!(
                    bad_mode.message,
                    StoreMsg::RbacAccessModeOpenOrRestricted.get(loc)
                );

                let bad_grantee = store
                    .grant_connection_permission(1, "ROLE", active.id, ConnectionPermission::Query)
                    .unwrap_err();
                assert_eq!(bad_grantee.status, 400);
                assert_eq!(
                    bad_grantee.message,
                    StoreMsg::RbacGranteeMustBeUserOrGroup.get(loc)
                );

                let bad_scope = store
                    .create_access_token(active.id, "pat-bad-scope", "CUSTOM", &[], None)
                    .unwrap_err();
                assert_eq!(bad_scope.status, 400);
                assert_eq!(
                    bad_scope.message,
                    StoreMsg::RbacTokenScopeAllOrSelected.get(loc)
                );

                let empty_selected = store
                    .create_access_token(active.id, "pat-empty", "SELECTED", &[], None)
                    .unwrap_err();
                assert_eq!(empty_selected.status, 400);
                assert_eq!(empty_selected.code, ErrorCode::ConnectionScopeRequired);
                assert_eq!(
                    empty_selected.message,
                    StoreMsg::RbacSelectedScopeRequiresConnection.get(loc)
                );

                if loc == Locale::En {
                    for msg in [
                        &empty_user.message,
                        &short_pw.message,
                        &missing_user.message,
                        &unknown_err.message,
                        &wrong_pw_err.message,
                        &disabled_err.message,
                        &locked_err.message,
                        &bad_mode.message,
                        &bad_grantee.message,
                        &bad_scope.message,
                        &empty_selected.message,
                    ] {
                        assert!(!contains_cjk(msg), "English RBAC error leaked CJK: {msg}");
                    }
                }
            });
        }

        // Verify distinct regional Chinese wording (Simplified vs Taiwan Traditional)
        assert_ne!(
            StoreMsg::RbacInvalidCredentials.get(Locale::ZhCn),
            StoreMsg::RbacInvalidCredentials.get(Locale::ZhTw)
        );
        assert_ne!(
            StoreMsg::RbacAccountDisabled.get(Locale::ZhCn),
            StoreMsg::RbacAccountDisabled.get(Locale::ZhTw)
        );
        assert_ne!(
            StoreMsg::RbacAccountLocked.get(Locale::ZhCn),
            StoreMsg::RbacAccountLocked.get(Locale::ZhTw)
        );
        assert_ne!(
            with_locale(Locale::ZhCn, || format_rbac_user_not_found(7)),
            with_locale(Locale::ZhTw, || format_rbac_user_not_found(7))
        );
    }
}
