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

        // RBAC admin errors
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
        Locale::ZhCn => format!("首条链式审计记录 #{id} 的 prev_hash 非空（可能存在头部删除篡改）。"),
        Locale::ZhTw => format!("首筆鏈式稽核記錄 #{id} 的 prev_hash 非空（可能存在頭部刪除竄改）。"),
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
        Locale::En => format!("Failed to open local database {path} read-only to verify master key: {err}"),
    }
}

pub(crate) fn format_master_key_decrypt_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "提供的主密钥无法解密本地数据库中的已有密文，已中止接管以防凭据不可读：{err}"
        ),
        Locale::ZhTw => format!(
            "提供的主金鑰無法解密本機資料庫中的現有密文，已中止接管以防憑證無法讀取：{err}"
        ),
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

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::{assert_messages_valid, contains_cjk, with_locale};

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
            ] {
                assert!(!s.trim().is_empty());
                assert!(!contains_cjk(&s), "English formatter leaked CJK: {s}");
            }
        });
    }
}
