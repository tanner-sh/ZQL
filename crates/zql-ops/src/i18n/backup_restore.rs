//! Trilingual messages and formatters for backup, restore, and native CLI tools.

use std::fmt::Display;
use zql_core::i18n::{Locale, current_locale, en_plural};

zql_core::define_messages! {
    /// Static trilingual message keys for backup, restore, and native tools.
    pub enum BackupRestoreMsg {
        BackupNameEmpty => (
            "备份任务名称不能为空。",
            "備份任務名稱不能為空。",
            "Backup task name cannot be empty."
        ),
        BackupTableRequired => (
            "按表备份必须选择数据表。",
            "按資料表備份必須選擇資料表。",
            "Table-level backup requires selecting at least one table."
        ),
        BackupCompleted => (
            "备份完成",
            "備份完成",
            "Backup completed"
        ),
        BackupCancelled => (
            "备份任务已取消。",
            "備份任務已取消。",
            "Backup task was cancelled."
        ),
        BackupRowMissingColumn => (
            "备份行缺少列值。",
            "備份列缺少欄位值。",
            "Backup row is missing a column value."
        ),
        NativeBackupCancelled => (
            "原生备份任务已被取消。",
            "原生備份任務已被取消。",
            "Native backup task was cancelled."
        ),
        NativeBackupTimeout => (
            "原生备份执行超时（超过 1 小时）。",
            "原生備份執行逾時（超過 1 小時）。",
            "Native backup timed out (exceeded 1 hour)."
        ),
        NoErrorOutput => (
            "无错误输出",
            "無錯誤輸出",
            "no error output"
        ),
        BackupFileMissing => (
            "备份文件已清理或不可访问。",
            "備份檔案已清理或無法存取。",
            "Backup file has been pruned or is inaccessible."
        ),
        BackupFileOutOfScope => (
            "备份文件超出允许范围。",
            "備份檔案超出允許範圍。",
            "Backup file is outside the allowed directory."
        ),
        BackupHistoryNoFile => (
            "备份历史没有可用文件。",
            "備份歷史沒有可用檔案。",
            "No file is available for this backup history entry."
        ),
        BackupCreateStagingDirFailed => (
            "创建备份暂存目录失败。",
            "建立備份暫存目錄失敗。",
            "Failed to create backup staging directory."
        ),
        BackupRetryOnlyFailed => (
            "只能重试上传失败的备份。",
            "只能重試上傳失敗的備份。",
            "Only backups whose upload failed can be retried."
        ),
        BackupStagingVerifyFailed => (
            "暂存文件完整性校验失败。",
            "暫存檔案完整性驗證失敗。",
            "Staging file integrity verification failed."
        ),
        BackupInvalidFileName => (
            "备份文件名无效。",
            "備份檔案名稱無效。",
            "Invalid backup file name."
        ),
        BackupVerifyPassed => (
            "文件级校验通过：文件可读、大小与 SHA-256 校验和完全一致（注意：此校验并非恢复演练）。",
            "檔案級驗證通過：檔案可讀、大小與 SHA-256 雜湊值完全一致（注意：此驗證並非還原演練）。",
            "File-level verification passed: file is readable and size/SHA-256 checksum match (note: this is not a restore drill)."
        ),
        BackupVerifyFailed => (
            "文件级校验失败：备份文件大小或 SHA-256 校验和与记录不一致，文件可能已损坏或被截断！",
            "檔案級驗證失敗：備份檔案大小或 SHA-256 雜湊值與記錄不一致，檔案可能已損毀或被截斷！",
            "File-level verification failed: backup file size or SHA-256 checksum does not match the recorded values; the file may be corrupted or truncated."
        ),
        BackupBinaryLiteralFailed => (
            "无法生成可还原的二进制字面量，已中止备份。",
            "無法產生可還原的二進位常值，已中止備份。",
            "Unable to format a restorable binary literal; backup aborted."
        ),
        TailHintPgCustom => (
            "检测到 PostgreSQL Custom Dump (PGDMP) 二进制归档格式（仅作提示，不作判据）",
            "偵測到 PostgreSQL Custom Dump (PGDMP) 二進位封存格式（僅供提示，不作判據）",
            "Detected PostgreSQL Custom Dump (PGDMP) binary archive format (informational only)"
        ),
        TailHintOracleDmp => (
            "检测到 Oracle Export (.dmp) 二进制导出格式（仅作提示，不作判据）",
            "偵測到 Oracle Export (.dmp) 二進位匯出格式（僅供提示，不作判據）",
            "Detected Oracle Export (.dmp) binary export format (informational only)"
        ),
        TailHintNativeDump => (
            "检测到原生二进制备份文件（.dump，仅作提示，不作判据）",
            "偵測到原生二進位備份檔案（.dump，僅供提示，不作判據）",
            "Detected native binary backup file (.dump; informational only)"
        ),
        TailHintLogicalEnd => (
            "尾部包含完整逻辑备份结束标记",
            "尾部包含完整邏輯備份結束標記",
            "File tail contains the complete logical backup end marker"
        ),
        TailHintNativeSqlEnd => (
            "尾部包含原生 SQL 导出结束标记",
            "尾部包含原生 SQL 匯出結束標記",
            "File tail contains a native SQL dump completion marker"
        ),
        TailHintNoMarker => (
            "未检测到标准逻辑备份尾部标记（仅作提示，不作判据）",
            "未偵測到標準邏輯備份尾部標記（僅供提示，不作判據）",
            "No standard logical backup end marker detected (informational only)"
        ),
        NativeToolAvailable => (
            "可用",
            "可用",
            "Available"
        ),
        NativeExtraArgsIllegalChars => (
            "原生工具附加参数包含非法控制或管道字符，已拒绝执行。",
            "原生工具附加參數包含非法控制或管線字元，已拒絕執行。",
            "Native tool extra arguments contain illegal control or shell metacharacters and were rejected."
        ),
        RestorePgDumpHeaderMissing => (
            "未检测到 PGDMP 文件头，请确认该文件由 pg_dump --format=custom 生成。",
            "未偵測到 PGDMP 檔案標頭，請確認該檔案由 pg_dump --format=custom 產生。",
            "PGDMP header not detected; confirm this file was produced by pg_dump --format=custom."
        ),
        RestoreCancelled => (
            "恢复任务已取消。",
            "還原任務已取消。",
            "Restore job was cancelled."
        ),
        RestoreNativeCancelled => (
            "原生恢复任务已被取消。",
            "原生還原任務已被取消。",
            "Native restore job was cancelled."
        ),
        RestoreNativeTimeout => (
            "原生恢复执行超时（超过 1 小时）。",
            "原生還原執行逾時（超過 1 小時）。",
            "Native restore timed out (exceeded 1 hour)."
        ),
        RestoreSqlCancelled => (
            "恢复任务已被取消。",
            "還原任務已被取消。",
            "Restore job was cancelled."
        ),
        RestoreNoExecutableSql => (
            "恢复文件中不包含可执行 SQL 语句。",
            "還原檔案中不包含可執行的 SQL 陳述式。",
            "Restore file contains no executable SQL statements."
        ),
        RestoreMysqlAppendUnsupported => (
            "原生 MySQL 工具无法确保跳过结构变更，不支持 APPEND，请使用 SQL 流式恢复。",
            "原生 MySQL 工具無法確保略過結構變更，不支援 APPEND，請使用 SQL 串流還原。",
            "The native MySQL CLI cannot guarantee skipping schema DDL and does not support APPEND; use streaming SQL restore instead."
        ),
        RestoreCommitUnknownHint => (
            "提交结果未知，请先人工核对目标数据库状态，切勿盲目重试。",
            "提交結果未知，請先人工核對目標資料庫狀態，切勿盲目重試。",
            "Commit outcome is unknown; inspect target database state manually before retrying and do not blindly retry."
        ),
        RestoreRollbackUnknownFallback => (
            "恢复执行失败",
            "還原執行失敗",
            "Restore execution failed"
        ),
    }
}

pub(crate) fn format_backup_create_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建备份目录失败：{err}"),
        Locale::ZhTw => format!("建立備份目錄失敗：{err}"),
        Locale::En => format!("Failed to create backup directory: {err}"),
    }
}

pub(crate) fn format_backup_remote_size_mismatch(expected: u64, actual: u64) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("远端备份大小校验失败（期望 {expected} 字节，远端实际 {actual} 字节）。")
        }
        Locale::ZhTw => {
            format!("遠端備份大小驗證失敗（預期 {expected} 位元組，遠端實際 {actual} 位元組）。")
        }
        Locale::En => format!(
            "Remote backup size verification failed (expected {expected} {}, remote has {actual} {}).",
            en_plural(expected, "byte", "bytes"),
            en_plural(actual, "byte", "bytes")
        ),
    }
}

pub(crate) fn format_backup_local_ok_upload_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("本地备份成功，但远端上传失败（已保留暂存文件供重试）：{err}")
        }
        Locale::ZhTw => {
            format!("本機備份成功，但遠端上傳失敗（已保留暫存檔案供重試）：{err}")
        }
        Locale::En => format!(
            "Local backup succeeded, but remote upload failed (staging file retained for retry): {err}"
        ),
    }
}

pub(crate) fn format_backup_create_file_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建备份文件失败：{err}"),
        Locale::ZhTw => format!("建立備份檔案失敗：{err}"),
        Locale::En => format!("Failed to create backup file: {err}"),
    }
}

pub(crate) fn format_backup_write_file_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入备份文件失败：{err}"),
        Locale::ZhTw => format!("寫入備份檔案失敗：{err}"),
        Locale::En => format!("Failed to write backup file: {err}"),
    }
}

pub(crate) fn format_backup_flush_file_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("刷新备份文件失败：{err}"),
        Locale::ZhTw => format!("重新整理備份檔案失敗：{err}"),
        Locale::En => format!("Failed to flush backup file: {err}"),
    }
}

pub(crate) fn format_backup_unsupported_native_method(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的原生备份方式：{other}"),
        Locale::ZhTw => format!("不支援的原生備份方式：{other}"),
        Locale::En => format!("Unsupported native backup method: {other}"),
    }
}

pub(crate) fn format_backup_parse_endpoint_failed(url: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法解析原生备份连接地址：{url}"),
        Locale::ZhTw => format!("無法解析原生備份連線位址：{url}"),
        Locale::En => format!("Failed to parse connection endpoint for native backup: {url}"),
    }
}

pub(crate) fn format_backup_create_native_file_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建原生备份文件失败：{err}"),
        Locale::ZhTw => format!("建立原生備份檔案失敗：{err}"),
        Locale::En => format!("Failed to create native backup file: {err}"),
    }
}

pub(crate) fn format_backup_unsupported_native_tool(display_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的原生备份工具类型：{display_name}"),
        Locale::ZhTw => format!("不支援的原生備份工具類型：{display_name}"),
        Locale::En => format!("Unsupported native backup tool: {display_name}"),
    }
}

pub(crate) fn format_backup_spawn_native_failed(display_name: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("启动原生工具 {display_name} 失败：{err}"),
        Locale::ZhTw => format!("啟動原生工具 {display_name} 失敗：{err}"),
        Locale::En => format!("Failed to launch native tool {display_name}: {err}"),
    }
}

pub(crate) fn format_backup_wait_native_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("等待原生工具进程失败：{err}"),
        Locale::ZhTw => format!("等待原生工具程序失敗：{err}"),
        Locale::En => format!("Failed while waiting for native tool process: {err}"),
    }
}

pub(crate) fn format_backup_native_exit_failed(
    display_name: &str,
    code: Option<i32>,
    detail: &str,
) -> String {
    let locale = current_locale();
    let effective = if detail.is_empty() {
        BackupRestoreMsg::NoErrorOutput.get(locale)
    } else {
        detail
    };
    match locale {
        Locale::ZhCn => {
            format!("原生备份工具 {display_name} 退出失败（exit={code:?}）：{effective}")
        }
        Locale::ZhTw => {
            format!("原生備份工具 {display_name} 結束失敗（exit={code:?}）：{effective}")
        }
        Locale::En => format!(
            "Native backup tool {display_name} exited with error (exit={code:?}): {effective}"
        ),
    }
}

pub(crate) fn format_backup_file_open_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("备份文件不存在或无法读取：{err}"),
        Locale::ZhTw => format!("備份檔案不存在或無法讀取：{err}"),
        Locale::En => format!("Backup file does not exist or cannot be read: {err}"),
    }
}

pub(crate) fn format_backup_file_read_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取备份文件失败：{err}"),
        Locale::ZhTw => format!("讀取備份檔案失敗：{err}"),
        Locale::En => format!("Failed to read backup file: {err}"),
    }
}

pub(crate) fn format_native_tool_unavailable(display_name: &str, status_msg: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("{display_name} 不可用：{status_msg}"),
        Locale::ZhTw => format!("{display_name} 無法使用：{status_msg}"),
        Locale::En => format!("{display_name} is unavailable: {status_msg}"),
    }
}

pub(crate) fn format_native_tool_override_failed(msg: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("指定路径无法执行：{msg}"),
        Locale::ZhTw => format!("指定路徑無法執行：{msg}"),
        Locale::En => format!("Configured executable path failed to run: {msg}"),
    }
}

pub(crate) fn format_native_tool_name_not_allowed(
    display_name: &str,
    actual_name: &str,
    allowed: &str,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "指定的可执行文件名「{actual_name}」不在 {display_name} 允许列表（{allowed}）内，已拒绝执行。"
        ),
        Locale::ZhTw => format!(
            "指定的可執行檔案名稱「{actual_name}」不在 {display_name} 允許清單（{allowed}）內，已拒絕執行。"
        ),
        Locale::En => format!(
            "Configured executable name \"{actual_name}\" is not in the allowlist ({allowed}) for {display_name} and was rejected."
        ),
    }
}

pub(crate) fn format_native_arg_invalid(label: &str, value: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("原生工具参数 {label} 包含非法字符或选项前缀（{value}），已拒绝执行。")
        }
        Locale::ZhTw => {
            format!("原生工具參數 {label} 包含非法字元或選項前綴（{value}），已拒絕執行。")
        }
        Locale::En => format!(
            "Native tool parameter {label} contains illegal characters or an option prefix ({value}) and was rejected."
        ),
    }
}

pub(crate) fn format_native_probe_unrecognized_output(
    display_name: &str,
    code: Option<i32>,
) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("{display_name} 版本探测失败（退出码 {code:?} 且输出不符合受控版本特征）。")
        }
        Locale::ZhTw => {
            format!("{display_name} 版本探測失敗（結束代碼 {code:?} 且輸出不符合受控版本特徵）。")
        }
        Locale::En => format!(
            "{display_name} version probe failed (exit code {code:?} and output did not match expected version signature)."
        ),
    }
}

pub(crate) fn format_native_tool_not_found(names: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("未找到可执行文件（已搜索 {names}）"),
        Locale::ZhTw => format!("找不到可執行檔案（已搜尋 {names}）"),
        Locale::En => format!("Executable not found (searched: {names})"),
    }
}

pub(crate) fn format_native_probe_timeout(secs: u64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("探测超时（>{secs}s）"),
        Locale::ZhTw => format!("探測逾時（>{secs}s）"),
        Locale::En => format!("Probe timed out (>{secs}s)"),
    }
}

pub(crate) fn format_native_probe_exit_code(code: Option<i32>) -> String {
    match current_locale() {
        Locale::ZhCn => format!("退出码 {code:?}"),
        Locale::ZhTw => format!("結束代碼 {code:?}"),
        Locale::En => format!("Exit code {code:?}"),
    }
}

pub(crate) fn format_oracle_parfile_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建 Oracle parfile 目录失败：{err}"),
        Locale::ZhTw => format!("建立 Oracle parfile 目錄失敗：{err}"),
        Locale::En => format!("Failed to create Oracle parfile directory: {err}"),
    }
}

pub(crate) fn format_oracle_parfile_create_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建 Oracle parfile 失败：{err}"),
        Locale::ZhTw => format!("建立 Oracle parfile 失敗：{err}"),
        Locale::En => format!("Failed to create Oracle parfile: {err}"),
    }
}

pub(crate) fn format_oracle_parfile_write_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入 Oracle parfile 失败：{err}"),
        Locale::ZhTw => format!("寫入 Oracle parfile 失敗：{err}"),
        Locale::En => format!("Failed to write Oracle parfile: {err}"),
    }
}

pub(crate) fn format_native_extra_arg_not_allowed(display_name: &str, tok: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("原生工具 {display_name} 附加参数「{tok}」不在安全白名单内，已拒绝执行。")
        }
        Locale::ZhTw => {
            format!("原生工具 {display_name} 附加參數「{tok}」不在安全白名單內，已拒絕執行。")
        }
        Locale::En => format!(
            "Extra argument \"{tok}\" for {display_name} is not in the security allowlist and was rejected."
        ),
    }
}

pub(crate) fn format_native_extra_arg_missing_value(tok: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("原生工具参数「{tok}」缺少对应的取值。"),
        Locale::ZhTw => format!("原生工具參數「{tok}」缺少對應的值。"),
        Locale::En => format!("Native tool argument \"{tok}\" is missing its required value."),
    }
}

pub(crate) fn format_native_extra_arg_invalid_value(tok: &str, val: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("原生工具参数「{tok}」的取值「{val}」不合法。"),
        Locale::ZhTw => format!("原生工具參數「{tok}」的值「{val}」無效。"),
        Locale::En => format!("Invalid value \"{val}\" for native tool argument \"{tok}\"."),
    }
}

pub(crate) fn format_restore_create_cache_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建恢复缓存目录失败：{err}"),
        Locale::ZhTw => format!("建立還原快取目錄失敗：{err}"),
        Locale::En => format!("Failed to create restore cache directory: {err}"),
    }
}

pub(crate) fn format_restore_publish_cache_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("发布恢复缓存文件失败：{err}"),
        Locale::ZhTw => format!("發布還原快取檔案失敗：{err}"),
        Locale::En => format!("Failed to publish restore cache file: {err}"),
    }
}

pub(crate) fn format_restore_create_upload_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建恢复上传目录失败：{err}"),
        Locale::ZhTw => format!("建立還原上傳目錄失敗：{err}"),
        Locale::En => format!("Failed to create restore upload directory: {err}"),
    }
}

pub(crate) fn format_restore_save_upload_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("保存恢复上传文件失败：{err}"),
        Locale::ZhTw => format!("儲存還原上傳檔案失敗：{err}"),
        Locale::En => format!("Failed to save uploaded restore file: {err}"),
    }
}

fn join_table_sample(tables: &[String], locale: Locale) -> String {
    let sep = match locale {
        Locale::ZhCn | Locale::ZhTw => "、",
        Locale::En => ", ",
    };
    tables
        .iter()
        .take(10)
        .cloned()
        .collect::<Vec<_>>()
        .join(sep)
}

pub(crate) fn format_restore_conflict_safe(count: usize, tables: &[String]) -> String {
    let locale = current_locale();
    let sample = join_table_sample(tables, locale);
    match locale {
        Locale::ZhCn => format!(
            "目标库已存在 {count} 张同名表（{sample}），SAFE 模式下建表将产生冲突，请切换为 APPEND 或 OVERWRITE 策略。"
        ),
        Locale::ZhTw => format!(
            "目標資料庫已存在 {count} 張同名資料表（{sample}），SAFE 模式下建立資料表將產生衝突，請切換為 APPEND 或 OVERWRITE 策略。"
        ),
        Locale::En => format!(
            "Target database already contains {count} conflicting {} ({sample}); CREATE TABLE will fail in SAFE mode. Switch to APPEND or OVERWRITE.",
            en_plural(count, "table", "tables")
        ),
    }
}

pub(crate) fn format_restore_conflict_append(count: usize, tables: &[String]) -> String {
    let locale = current_locale();
    let sample = join_table_sample(tables, locale);
    match locale {
        Locale::ZhCn => format!(
            "目标库已存在 {count} 张同名表（{sample}），APPEND 模式将跳过建表 DDL 并追加数据。"
        ),
        Locale::ZhTw => format!(
            "目標資料庫已存在 {count} 張同名資料表（{sample}），APPEND 模式將略過建表 DDL 並附加資料。"
        ),
        Locale::En => format!(
            "Target database already contains {count} existing {} ({sample}); APPEND mode will skip CREATE DDL and append rows.",
            en_plural(count, "table", "tables")
        ),
    }
}

pub(crate) fn format_restore_conflict_overwrite(count: usize, tables: &[String]) -> String {
    let locale = current_locale();
    let sample = join_table_sample(tables, locale);
    match locale {
        Locale::ZhCn => format!(
            "目标库已存在 {count} 张同名表（{sample}），OVERWRITE 模式将在恢复前删除这些冲突表（须通过 ExecutionGuard 确认）。"
        ),
        Locale::ZhTw => format!(
            "目標資料庫已存在 {count} 張同名資料表（{sample}），OVERWRITE 模式將在還原前刪除這些衝突資料表（須通過 ExecutionGuard 確認）。"
        ),
        Locale::En => format!(
            "Target database already contains {count} conflicting {} ({sample}); OVERWRITE mode will drop these tables before restoring (subject to ExecutionGuard confirmation).",
            en_plural(count, "table", "tables")
        ),
    }
}

pub(crate) fn format_restore_cross_db_warning(src: &str, dst: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "源备份类型（{src}）与目标连接类型（{dst}）不同，建议跨库迁移使用「数据库转换」。"
        ),
        Locale::ZhTw => format!(
            "來源備份類型（{src}）與目標連線類型（{dst}）不同，建議跨資料庫遷移使用「資料庫轉換」。"
        ),
        Locale::En => format!(
            "Source backup type ({src}) differs from target connection type ({dst}); use Database Migration for cross-database transfers."
        ),
    }
}

pub(crate) fn format_restore_file_access_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法访问恢复文件：{err}"),
        Locale::ZhTw => format!("無法存取還原檔案：{err}"),
        Locale::En => format!("Failed to access restore file: {err}"),
    }
}

pub(crate) fn format_restore_native_tool_mismatch(
    format: &str,
    tool: &str,
    target_label: &str,
) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!(
                "备份格式 {format} 需要原生工具 {tool}，与目标连接类型（{target_label}）不匹配。"
            )
        }
        Locale::ZhTw => {
            format!(
                "備份格式 {format} 需要原生工具 {tool}，與目標連線類型（{target_label}）不相符。"
            )
        }
        Locale::En => format!(
            "Backup format {format} requires native tool {tool}, which does not match target connection type ({target_label})."
        ),
    }
}

pub fn format_restore_no_transactions_warning(target_label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "{target_label} 暂不支持跨语句手动事务：恢复过程将逐条执行，若中途失败或取消，已执行的建表与写入无法回滚。"
        ),
        Locale::ZhTw => format!(
            "{target_label} 暫不支援跨陳述式手動交易：還原過程將逐條執行，若中途失敗或取消，已執行的建表與寫入無法回滾。"
        ),
        Locale::En => format!(
            "{target_label} does not support multi-statement manual transactions: statements will execute individually and executed DDL/writes cannot be rolled back on failure or cancellation."
        ),
    }
}

pub(crate) fn format_restore_implicit_ddl_warning(target_label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "{target_label} 的 DDL 语句会隐式提交事务：若恢复中途失败或取消，已执行的结构变更无法回滚。"
        ),
        Locale::ZhTw => format!(
            "{target_label} 的 DDL 陳述式會隱式提交交易：若還原中途失敗或取消，已執行的結構變更無法回滾。"
        ),
        Locale::En => format!(
            "{target_label} commits transactions implicitly on DDL statements: executed schema changes cannot be rolled back if restore fails or is cancelled."
        ),
    }
}

pub(crate) fn format_restore_op_title(source_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("恢复 {source_name}"),
        Locale::ZhTw => format!("還原 {source_name}"),
        Locale::En => format!("Restore {source_name}"),
    }
}

pub(crate) fn format_restore_parse_endpoint_failed(url: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法解析原生恢复连接地址：{url}"),
        Locale::ZhTw => format!("無法解析原生還原連線位址：{url}"),
        Locale::En => format!("Failed to parse connection endpoint for native restore: {url}"),
    }
}

pub(crate) fn format_restore_open_sql_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("打开恢复 SQL 文件失败：{err}"),
        Locale::ZhTw => format!("開啟還原 SQL 檔案失敗：{err}"),
        Locale::En => format!("Failed to open restore SQL file: {err}"),
    }
}

pub(crate) fn format_restore_unsupported_native_tool(display_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的原生恢复工具：{display_name}"),
        Locale::ZhTw => format!("不支援的原生還原工具：{display_name}"),
        Locale::En => format!("Unsupported native restore tool: {display_name}"),
    }
}

pub(crate) fn format_restore_spawn_native_failed(display_name: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("启动原生恢复工具 {display_name} 失败：{err}"),
        Locale::ZhTw => format!("啟動原生還原工具 {display_name} 失敗：{err}"),
        Locale::En => format!("Failed to launch native restore tool {display_name}: {err}"),
    }
}

pub(crate) fn format_restore_wait_native_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("等待原生恢复进程失败：{err}"),
        Locale::ZhTw => format!("等待原生還原程序失敗：{err}"),
        Locale::En => format!("Failed while waiting for native restore process: {err}"),
    }
}

pub(crate) fn format_restore_native_exit_failed(
    display_name: &str,
    code: Option<i32>,
    detail: &str,
) -> String {
    let locale = current_locale();
    let effective = if detail.is_empty() {
        BackupRestoreMsg::NoErrorOutput.get(locale)
    } else {
        detail
    };
    match locale {
        Locale::ZhCn => {
            format!("原生恢复工具 {display_name} 执行失败（exit={code:?}）：{effective}")
        }
        Locale::ZhTw => {
            format!("原生還原工具 {display_name} 執行失敗（exit={code:?}）：{effective}")
        }
        Locale::En => {
            format!("Native restore tool {display_name} failed (exit={code:?}): {effective}")
        }
    }
}

pub(crate) fn format_restore_native_success(display_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("原生恢复工具 {display_name} 执行成功"),
        Locale::ZhTw => format!("原生還原工具 {display_name} 執行成功"),
        Locale::En => format!("Native restore tool {display_name} completed successfully"),
    }
}

pub(crate) fn format_restore_overwrite_drop_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("OVERWRITE 模式清理冲突表失败：{err}"),
        Locale::ZhTw => format!("OVERWRITE 模式清理衝突資料表失敗：{err}"),
        Locale::En => format!("Failed to drop conflicting table in OVERWRITE mode: {err}"),
    }
}

pub(crate) fn format_restore_stmt_failed(stmt_num: usize, line: i64, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("第 {stmt_num} 条语句（行 {line}）失败：{err}"),
        Locale::ZhTw => format!("第 {stmt_num} 條陳述式（第 {line} 行）失敗：{err}"),
        Locale::En => format!("Statement #{stmt_num} (line {line}) failed: {err}"),
    }
}

pub fn format_restore_commit_unknown(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "恢复事务提交结果未知（COMMIT 阶段异常：{err}）。目标库可能已提交部分或全部变更，请先人工核对目标库数据状态，切勿盲目重试恢复！"
        ),
        Locale::ZhTw => format!(
            "還原交易提交結果未知（COMMIT 階段異常：{err}）。目標資料庫可能已提交部分或全部變更，請先人工核對目標資料庫資料狀態，切勿盲目重試還原！"
        ),
        Locale::En => format!(
            "Restore transaction commit outcome is UNKNOWN (error during COMMIT: {err}). The target database may already have committed changes; inspect the target database manually and do NOT blindly retry restore."
        ),
    }
}

pub(crate) fn format_restore_executed_with_skipped_ddl(done: usize, skipped: usize) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("已成功执行 {done} 条语句（APPEND 模式跳过 {skipped} 条建表/结构 DDL）")
        }
        Locale::ZhTw => {
            format!("已成功執行 {done} 條陳述式（APPEND 模式略過 {skipped} 條建表/結構 DDL）")
        }
        Locale::En => format!(
            "Successfully executed {done} {} (APPEND mode skipped {skipped} schema DDL {})",
            en_plural(done, "statement", "statements"),
            en_plural(skipped, "statement", "statements")
        ),
    }
}

pub(crate) fn format_restore_executed(done: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("已成功执行 {done} 条语句"),
        Locale::ZhTw => format!("已成功執行 {done} 條陳述式"),
        Locale::En => format!(
            "Successfully executed {done} {}",
            en_plural(done, "statement", "statements")
        ),
    }
}

pub(crate) fn format_restore_pg_dump_target_mismatch(target_label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("PG_DUMP 格式仅支持恢复到 PostgreSQL 兼容连接（当前为 {target_label}）。")
        }
        Locale::ZhTw => {
            format!("PG_DUMP 格式僅支援還原至 PostgreSQL 相容連線（目前為 {target_label}）。")
        }
        Locale::En => format!(
            "PG_DUMP format can only be restored to a PostgreSQL-compatible connection (current: {target_label})."
        ),
    }
}

pub(crate) fn format_restore_oracle_dmp_target_mismatch(target_label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("ORACLE_DMP 格式仅支持恢复到 Oracle 兼容连接（当前为 {target_label}）。")
        }
        Locale::ZhTw => {
            format!("ORACLE_DMP 格式僅支援還原至 Oracle 相容連線（目前為 {target_label}）。")
        }
        Locale::En => format!(
            "ORACLE_DMP format can only be restored to an Oracle-compatible connection (current: {target_label})."
        ),
    }
}

pub(crate) fn format_restore_native_cli_unsupported(target_label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("{target_label} 不支持原生命令行恢复，请使用 SQL 流式恢复。")
        }
        Locale::ZhTw => {
            format!("{target_label} 不支援原生命令列還原，請使用 SQL 串流還原。")
        }
        Locale::En => format!(
            "{target_label} does not support native CLI restore; use streaming SQL restore instead."
        ),
    }
}

pub(crate) fn format_restore_unsupported_format(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的恢复文件格式：{other}"),
        Locale::ZhTw => format!("不支援的還原檔案格式：{other}"),
        Locale::En => format!("Unsupported restore file format: {other}"),
    }
}

pub(crate) fn format_restore_unreliable_target(line: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("第 {line} 行无法可靠确定恢复目标，已拒绝自动删表。"),
        Locale::ZhTw => format!("第 {line} 行無法可靠確認還原目標，已拒絕自動刪除資料表。"),
        Locale::En => format!(
            "Cannot reliably determine restore target at line {line}; automatic DROP TABLE was rejected."
        ),
    }
}

pub(crate) fn format_restore_rollback_failed(cause: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "{cause}。事务回滚失败（{err}），目标库可能已生效或处于无法确认状态，请先人工核对目标库数据，切勿盲目重试！"
        ),
        Locale::ZhTw => format!(
            "{cause}。交易回滾失敗（{err}），目標資料庫可能已生效或處於無法確認狀態，請先人工核對目標資料庫資料，切勿盲目重試！"
        ),
        Locale::En => format!(
            "{cause}. Transaction rollback failed ({err}); changes may already have taken effect or remain in an unconfirmed state. Inspect the target database manually and do NOT blindly retry."
        ),
    }
}

pub(crate) fn format_restore_non_transactional_partial(
    cause: &str,
    done: usize,
    dropped: usize,
) -> String {
    match current_locale() {
        Locale::ZhCn => {
            if dropped > 0 {
                format!(
                    "{cause}。当前恢复未在单一事务内执行（目标方言不支持事务或含隐式提交 DDL）：此前已删除 {dropped} 张表并执行 {done} 条语句，均已生效且无法自动回滚。"
                )
            } else {
                format!(
                    "{cause}。当前恢复未在单一事务内执行（目标方言不支持事务或含隐式提交 DDL）：此前已执行 {done} 条语句，均已生效且无法自动回滚。"
                )
            }
        }
        Locale::ZhTw => {
            if dropped > 0 {
                format!(
                    "{cause}。目前還原未在單一交易內執行（目標方言不支援交易或含隱式提交 DDL）：先前已刪除 {dropped} 張資料表並執行 {done} 條陳述式，皆已生效且無法自動回滾。"
                )
            } else {
                format!(
                    "{cause}。目前還原未在單一交易內執行（目標方言不支援交易或含隱式提交 DDL）：先前已執行 {done} 條陳述式，皆已生效且無法自動回滾。"
                )
            }
        }
        Locale::En => {
            if dropped > 0 {
                format!(
                    "{cause}. Restore ran outside a single transaction (target dialect lacks transaction support or executes implicit-commit DDL): {dropped} dropped {} and {done} executed {} already took effect and cannot be rolled back automatically.",
                    en_plural(dropped, "table", "tables"),
                    en_plural(done, "statement", "statements")
                )
            } else {
                format!(
                    "{cause}. Restore ran outside a single transaction (target dialect lacks transaction support or executes implicit-commit DDL): {done} executed {} already took effect and cannot be rolled back automatically.",
                    en_plural(done, "statement", "statements")
                )
            }
        }
    }
}

pub(crate) fn format_sql_file_commit_unknown(cause: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "{cause}。事务提交结果未知（UNKNOWN），目标库可能已提交部分或全部变更，请先人工核对目标库状态，切勿盲目重试！"
        ),
        Locale::ZhTw => format!(
            "{cause}。交易提交結果未知（UNKNOWN），目標資料庫可能已提交部分或全部變更，請先人工核對目標資料庫狀態，切勿盲目重試！"
        ),
        Locale::En => format!(
            "{cause}. Transaction commit outcome is UNKNOWN; the target database may already have committed changes. Inspect the target database manually and do NOT blindly retry."
        ),
    }
}

pub(crate) fn format_scheduled_query_prod_reconfirm_required(conn_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "生产连接「{conn_name}」的配置已发生变化（改名、目标地址变更或环境切换），定时导出任务已自动暂停，请重新输入连接名确认后再启用或运行。"
        ),
        Locale::ZhTw => format!(
            "正式連線「{conn_name}」的設定已發生變更（重新命名、目標位址變更或環境切換），排程匯出任務已自動暫停，請重新輸入連線名稱確認後再啟用或執行。"
        ),
        Locale::En => format!(
            "Production connection \"{conn_name}\" configuration changed (renamed, redirected, or environment updated). The scheduled export task has been paused; re-confirm with the exact connection name before enabling or running it."
        ),
    }
}
