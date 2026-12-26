//! Trilingual messages, formatters, and Markdown report generator for the migration engine
//! and `.zqlpkg` / `ZQLB` container codec.

use crate::migration::MigrationVerificationReport;
use std::fmt::Display;
use zql_core::i18n::{Locale, current_locale, en_plural};
use zql_store::{MigrationItemRecord, MigrationJobRecord};

zql_core::define_messages! {
    /// Static trilingual message keys for database migration and `.zqlpkg` packaging.
    pub enum MigrationMsg {
        InvalidTypeOverride => (
            "迁移目标类型覆盖值无效。",
            "遷移目標型別覆寫值無效。",
            "Invalid migration target type override."
        ),
        AssessSourceRequired => (
            "迁移评估必须指定 source_connection_id 或 source_artifact_id",
            "遷移評估必須指定 source_connection_id 或 source_artifact_id",
            "Migration assessment requires either source_connection_id or source_artifact_id."
        ),
        TargetReadonlyWarning => (
            "目标连接为只读模式，不允许写入迁移数据",
            "目標連線為唯讀模式，不允許寫入遷移資料",
            "Target connection is read-only and does not allow writing migrated data."
        ),
        NoMigratableTables => (
            "源库未找到可迁移的数据表",
            "來源資料庫找不到可遷移的資料表",
            "No migratable tables were found in the source database."
        ),
        TaskCancelled => (
            "任务已取消",
            "任務已取消",
            "Task cancelled"
        ),
        NoExportableTables => (
            "源库未找到可导出的数据表",
            "來源資料庫找不到可匯出的資料表",
            "No exportable tables were found in the source database."
        ),
        ExportCancelled => (
            "导出已取消",
            "匯出已取消",
            "Export cancelled"
        ),
        ExportCancelledSentence => (
            "导出已取消。",
            "匯出已取消。",
            "Export was cancelled."
        ),
        NoImportableTables => (
            "迁移包中未找到可导入的数据表",
            "遷移封裝套件中找不到可匯入的資料表",
            "No importable tables were found in the migration package."
        ),
        RetryRequiresTarget => (
            "仅支持对包含目标连接的迁移任务执行失败项重试",
            "僅支援對包含目標連線的遷移任務執行失敗項重試",
            "Retrying failed items is only supported for migration jobs with a target connection."
        ),
        InvalidJobOptions => (
            "原任务配置无效。",
            "原任務設定無效。",
            "Original migration job options are invalid."
        ),
        MissingAssessmentMetadata => (
            "任务缺少评估元数据，无法重试",
            "任務缺少評估中繼資料，無法重試",
            "Migration job is missing assessment metadata and cannot be retried."
        ),
        MissingSourceArtifactId => (
            "缺少源迁移包 ID",
            "缺少來源遷移封裝套件 ID",
            "Missing source migration package ID."
        ),
        MissingSourceConnectionId => (
            "缺少源连接 ID",
            "缺少來源連線 ID",
            "Missing source connection ID."
        ),
        InvalidConflictMode => (
            "无法识别原迁移任务的冲突策略。",
            "無法辨識原遷移任務的衝突策略。",
            "Unrecognized conflict policy in original migration job."
        ),
        VerifyRequiresTarget => (
            "仅支持对包含目标连接的迁移任务执行校验",
            "僅支援對包含目標連線的遷移任務執行驗證",
            "Verification is only supported for migration jobs with a target connection."
        ),
        VerifyMissingSource => (
            "无法定位迁移校验源端",
            "無法定位遷移驗證來源端",
            "Unable to locate the source for migration verification."
        ),
        VerifyCancelled => (
            "迁移校验已取消。",
            "遷移驗證已取消。",
            "Migration verification was cancelled."
        ),
        MigrationCancelled => (
            "迁移任务已取消",
            "遷移任務已取消",
            "Migration job cancelled"
        ),
        ImportCancelled => (
            "导入已取消",
            "匯入已取消",
            "Import cancelled"
        ),
        PackageUnreadable => (
            "迁移包不可读。",
            "遷移封裝套件無法讀取。",
            "Migration package is unreadable."
        ),
        PackageChangedReupload => (
            "迁移包已变化，请重新上传。",
            "遷移封裝套件已變更，請重新上傳。",
            "Migration package has changed on disk; please upload it again."
        ),
        SelectZqlpkgFile => (
            "请选择 .zqlpkg 迁移包。",
            "請選擇 .zqlpkg 遷移封裝套件。",
            "Please select a .zqlpkg migration package."
        ),
        PackageSourceInvalid => (
            "迁移包来源无效。",
            "遷移封裝套件來源無效。",
            "Invalid migration package source."
        ),
        PackageOpenCheckFailed => (
            "无法打开迁移包，请检查文件内容和格式版本。",
            "無法開啟遷移封裝套件，請檢查檔案內容與格式版本。",
            "Unable to open migration package; check file contents and format version."
        ),
        PackageMissingTableDefs => (
            "迁移包未包含匹配的数据表定义。",
            "遷移封裝套件未包含相符的資料表定義。",
            "Migration package does not contain matching table definitions."
        ),
        PackageInvalidRowCount => (
            "迁移包记录数无效。",
            "遷移封裝套件記錄筆數無效。",
            "Migration package row count is invalid."
        ),
        PackageInvalidSize => (
            "迁移包大小无效。",
            "遷移封裝套件大小無效。",
            "Migration package size is invalid."
        ),
        PackageManifestEncodeFailed => (
            "清单无法编码。",
            "清單無法編碼。",
            "Failed to encode package manifest."
        ),
        PackageVerifyTaskFailed => (
            "迁移包校验任务失败。",
            "遷移封裝套件驗證任務失敗。",
            "Migration package verification task failed."
        ),
        PackageInvalidPath => (
            "迁移包路径无效。",
            "遷移封裝套件路徑無效。",
            "Invalid migration package path."
        ),
        PackageReadFailed => (
            "无法读取迁移包。",
            "無法讀取遷移封裝套件。",
            "Unable to read migration package."
        ),
        PackageInUse => (
            "迁移任务正在使用此文件。",
            "遷移任務正在使用此檔案。",
            "This migration package is currently in use by an active migration job."
        ),
        OverlappingTables => (
            "迁移目标表与源表重叠，请选择其他目标数据库、Schema 或表名。",
            "遷移目標資料表與來源資料表重疊，請選擇其他目標資料庫、Schema 或資料表名稱。",
            "Target migration tables overlap with source tables; choose a different target database, schema, or table name."
        ),
        SqliteFileUndetermined => (
            "无法确定 SQLite 迁移所使用的数据库文件。",
            "無法確認 SQLite 遷移所使用的資料庫檔案。",
            "Unable to determine the database file used for SQLite migration."
        ),
        SubmitStartFailed => (
            "迁移任务启动失败。",
            "遷移任務啟動失敗。",
            "Failed to start migration job."
        ),
        ZqlbCellOverU32 => (
            "单列值超过 u32 长度上限",
            "單一欄位值超過 u32 長度上限",
            "Single cell value exceeds u32 length limit."
        ),
        ZqlbInvalidMagic => (
            "无效的 ZQLB 文件头魔数",
            "無效的 ZQLB 檔案標頭魔數",
            "Invalid ZQLB header magic bytes."
        ),
        ZqlbChunkTruncated => (
            "ZQLB 流式分块意外截断",
            "ZQLB 串流區塊意外截斷",
            "ZQLB streamed chunk was unexpectedly truncated."
        ),
        ZqlpkgManifestMismatch => (
            "迁移包清单、表结构与校验记录不一致。",
            "遷移封裝套件清單、資料表結構與驗證記錄不一致。",
            "Migration package manifest, schema, and checksum records do not match."
        ),
        ZqlpkgExpandedTooLarge => (
            "迁移包展开后超过 16 GiB。",
            "遷移封裝套件展開後超過 16 GiB。",
            "Migration package exceeds 16 GiB when expanded."
        ),
        ZqlpkgPartMissingChecksum => (
            "分片缺少校验记录。",
            "分片缺少驗證記錄。",
            "Data part is missing a checksum record."
        ),
        ZqlpkgPartDecodedTooLarge => (
            "迁移分片解码后超过 512 MiB。",
            "遷移分片解碼後超過 512 MiB。",
            "Decoded migration part exceeds 512 MiB."
        ),
    }
}

pub(crate) fn format_target_prod_warning(conn_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "目标连接属于生产环境 (PROD)，执行迁移前必须输入精确连接名「{conn_name}」进行二次确认"
        ),
        Locale::ZhTw => format!(
            "目標連線屬於正式環境 (PROD)，執行遷移前必須輸入精確連線名稱「{conn_name}」進行二次確認"
        ),
        Locale::En => format!(
            "Target connection is a production environment (PROD); enter the exact connection name \"{conn_name}\" to confirm before migrating."
        ),
    }
}

pub(crate) fn format_direct_job_title(job_id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("在线数据迁移 #{job_id}"),
        Locale::ZhTw => format!("線上資料遷移 #{job_id}"),
        Locale::En => format!("Direct Data Migration #{job_id}"),
    }
}

pub(crate) fn format_export_job_title(file_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("导出迁移包 {file_name}"),
        Locale::ZhTw => format!("匯出遷移封裝套件 {file_name}"),
        Locale::En => format!("Export migration package {file_name}"),
    }
}

pub(crate) fn format_export_incomplete_failed(err_msg: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("迁移包导出失败，未发布不完整文件：{err_msg}"),
        Locale::ZhTw => format!("遷移封裝套件匯出失敗，未發布不完整檔案：{err_msg}"),
        Locale::En => {
            format!("Migration package export failed; incomplete file was not published: {err_msg}")
        }
    }
}

pub(crate) fn format_import_job_title(artifact_name: &str, target_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("导入迁移包 {artifact_name} -> {target_name}"),
        Locale::ZhTw => format!("匯入遷移封裝套件 {artifact_name} -> {target_name}"),
        Locale::En => format!("Import migration package {artifact_name} -> {target_name}"),
    }
}

pub(crate) fn format_retry_no_failed_items(job_id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("迁移任务 #{job_id} 没有需要重试的失败项"),
        Locale::ZhTw => format!("遷移任務 #{job_id} 沒有需要重試的失敗項目"),
        Locale::En => format!("Migration job #{job_id} has no failed items to retry."),
    }
}

pub(crate) fn format_retry_job_title(job_id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("重试迁移 #{job_id}"),
        Locale::ZhTw => format!("重試遷移 #{job_id}"),
        Locale::En => format!("Retry Migration #{job_id}"),
    }
}

pub(crate) fn format_verify_job_title(job_id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("校验迁移 #{job_id}"),
        Locale::ZhTw => format!("驗證遷移 #{job_id}"),
        Locale::En => format!("Verify Migration #{job_id}"),
    }
}

pub(crate) fn format_verify_passed(level: &str, rows: u64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("校验通过 ({level}, {rows} 行)"),
        Locale::ZhTw => format!("驗證通過 ({level}, {rows} 列)"),
        Locale::En => format!(
            "Verification passed ({level}, {rows} {})",
            en_plural(rows, "row", "rows")
        ),
    }
}

pub(crate) fn format_verify_row_mismatch(src_rows: u64, dst_rows: u64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("行数不一致: 源={src_rows}, 目标={dst_rows}"),
        Locale::ZhTw => format!("列數不一致：來源={src_rows}，目標={dst_rows}"),
        Locale::En => format!("Row count mismatch: source={src_rows}, target={dst_rows}"),
    }
}

pub(crate) fn format_verify_digest_mismatch(src_digest: &str, dst_digest: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("行摘要不一致: 源={src_digest}, 目标={dst_digest}"),
        Locale::ZhTw => format!("資料列摘要不一致：來源={src_digest}，目標={dst_digest}"),
        Locale::En => format!("Row digest mismatch: source={src_digest}, target={dst_digest}"),
    }
}

pub fn format_markdown_report(
    job: &MigrationJobRecord,
    items: &[MigrationItemRecord],
    report: Option<&MigrationVerificationReport>,
) -> String {
    let locale = current_locale();
    let mut md = String::new();
    match locale {
        Locale::ZhCn => {
            md.push_str(&format!("# 数据迁移报告 (Job #{})\n\n", job.id));
            md.push_str(&format!("- **模式**: `{}`\n", job.mode));
            md.push_str(&format!(
                "- **源端 -> 目标端**: `{}` -> `{}`\n",
                job.source_db_type, job.target_db_type
            ));
            md.push_str(&format!("- **状态**: `{}`\n", job.status));
            md.push_str(&format!(
                "- **表进度**: {}/{} 成功，{} 失败\n",
                job.completed_items, job.total_items, job.failed_items
            ));
            md.push_str(&format!(
                "- **迁移行数 / 字节数**: {} 行 / {} 字节\n",
                job.migrated_rows, job.migrated_bytes
            ));
            if let Some(vs) = &job.verify_status {
                md.push_str(&format!("- **校验状态**: `{vs}`\n"));
            }
            md.push_str(&format!("- **执行人**: {}\n\n", job.actor));

            md.push_str("## 表级迁移明细\n\n");
            md.push_str("| 源表 | 目标表 | 状态 | 迁移行数 | 字节数 | 校验状态 | 备注 |\n");
        }
        Locale::ZhTw => {
            md.push_str(&format!("# 資料遷移報告 (Job #{})\n\n", job.id));
            md.push_str(&format!("- **模式**: `{}`\n", job.mode));
            md.push_str(&format!(
                "- **來源端 -> 目標端**: `{}` -> `{}`\n",
                job.source_db_type, job.target_db_type
            ));
            md.push_str(&format!("- **狀態**: `{}`\n", job.status));
            md.push_str(&format!(
                "- **資料表進度**: {}/{} 成功，{} 失敗\n",
                job.completed_items, job.total_items, job.failed_items
            ));
            md.push_str(&format!(
                "- **遷移列數 / 位元組數**: {} 列 / {} 位元組\n",
                job.migrated_rows, job.migrated_bytes
            ));
            if let Some(vs) = &job.verify_status {
                md.push_str(&format!("- **驗證狀態**: `{vs}`\n"));
            }
            md.push_str(&format!("- **執行人**: {}\n\n", job.actor));

            md.push_str("## 資料表遷移明細\n\n");
            md.push_str(
                "| 來源資料表 | 目標資料表 | 狀態 | 遷移列數 | 位元組數 | 驗證狀態 | 備註 |\n",
            );
        }
        Locale::En => {
            md.push_str(&format!("# Data Migration Report (Job #{})\n\n", job.id));
            md.push_str(&format!("- **Mode**: `{}`\n", job.mode));
            md.push_str(&format!(
                "- **Source -> Target**: `{}` -> `{}`\n",
                job.source_db_type, job.target_db_type
            ));
            md.push_str(&format!("- **Status**: `{}`\n", job.status));
            md.push_str(&format!(
                "- **Table Progress**: {}/{} succeeded, {} failed\n",
                job.completed_items, job.total_items, job.failed_items
            ));
            md.push_str(&format!(
                "- **Migrated Rows / Bytes**: {} {} / {} {}\n",
                job.migrated_rows,
                en_plural(job.migrated_rows, "row", "rows"),
                job.migrated_bytes,
                en_plural(job.migrated_bytes, "byte", "bytes")
            ));
            if let Some(vs) = &job.verify_status {
                md.push_str(&format!("- **Verification Status**: `{vs}`\n"));
            }
            md.push_str(&format!("- **Actor**: {}\n\n", job.actor));

            md.push_str("## Table Migration Details\n\n");
            md.push_str(
                "| Source Table | Target Table | Status | Migrated Rows | Bytes | Verification | Notes |\n",
            );
        }
    }

    md.push_str("| --- | --- | --- | ---: | ---: | --- | --- |\n");
    for item in items {
        md.push_str(&format!(
            "| `{}` | `{}` | {} | {} | {} | {} | {} |\n",
            item.source_name,
            item.target_name,
            item.status,
            item.migrated_rows,
            item.migrated_bytes,
            item.verify_status.as_deref().unwrap_or("-"),
            item.error_message.as_deref().unwrap_or("-")
        ));
    }

    if let Some(vr) = report {
        match locale {
            Locale::ZhCn => {
                md.push_str(&format!("\n## 校验详情 ({})\n\n", vr.level.as_str()));
                md.push_str("| 源表 | 目标表 | 源行数 | 目标行数 | 摘要匹配 | 说明 |\n");
            }
            Locale::ZhTw => {
                md.push_str(&format!("\n## 驗證詳情 ({})\n\n", vr.level.as_str()));
                md.push_str(
                    "| 來源資料表 | 目標資料表 | 來源列數 | 目標列數 | 摘要相符 | 說明 |\n",
                );
            }
            Locale::En => {
                md.push_str(&format!(
                    "\n## Verification Details ({})\n\n",
                    vr.level.as_str()
                ));
                md.push_str("| Source Table | Target Table | Source Rows | Target Rows | Digest Match | Details |\n");
            }
        }
        md.push_str("| --- | --- | ---: | ---: | --- | --- |\n");
        for t in &vr.tables {
            md.push_str(&format!(
                "| `{}` | `{}` | {} | {} | {} | {} |\n",
                t.source_name,
                t.target_name,
                t.source_rows,
                t.target_rows,
                if t.passed { "PASS" } else { "FAIL" },
                t.message
            ));
        }
    }
    md
}

pub(crate) fn format_job_not_found(job_id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("迁移任务 #{job_id} 不存在"),
        Locale::ZhTw => format!("遷移任務 #{job_id} 不存在"),
        Locale::En => format!("Migration job #{job_id} not found."),
    }
}

pub(crate) fn format_artifact_not_found(artifact_id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("迁移包 #{artifact_id} 不存在"),
        Locale::ZhTw => format!("遷移封裝套件 #{artifact_id} 不存在"),
        Locale::En => format!("Migration package #{artifact_id} not found."),
    }
}

pub(crate) fn format_program_object_warning(kind: &str, name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("程序对象 {kind} `{name}` 需要跨库人工复核语法兼容性"),
        Locale::ZhTw => format!("程式物件 {kind} `{name}` 需要跨資料庫人工複核語法相容性"),
        Locale::En => format!(
            "Program object {kind} `{name}` requires manual cross-database syntax compatibility review."
        ),
    }
}

pub(crate) fn format_target_table_exists_fail(table_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("目标表 `{table_name}` 已存在 (conflict_mode=FAIL)"),
        Locale::ZhTw => format!("目標資料表 `{table_name}` 已存在 (conflict_mode=FAIL)"),
        Locale::En => format!("Target table `{table_name}` already exists (conflict_mode=FAIL)."),
    }
}

pub(crate) fn format_unknown_type_fallback(
    table: &str,
    col: &str,
    src_type: &str,
    mapped: &str,
) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("列 `{table}.{col}` 源类型 `{src_type}` 未识别，回退映射为 `{mapped}`")
        }
        Locale::ZhTw => {
            format!("欄位 `{table}.{col}` 來源型別 `{src_type}` 無法辨識，回退對應為 `{mapped}`")
        }
        Locale::En => format!(
            "Source type `{src_type}` for column `{table}.{col}` is unrecognized; falling back to `{mapped}`."
        ),
    }
}

pub fn format_invalid_decimal_literal(trimmed: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("迁移数据包含非法十进制字面量（已拒绝以防注入）：{trimmed}"),
        Locale::ZhTw => format!("遷移資料包含非法十進位常值（已拒絕以防注入）：{trimmed}"),
        Locale::En => format!(
            "Migration data contains an invalid decimal literal (rejected to prevent SQL injection): {trimmed}"
        ),
    }
}

pub(crate) fn format_metadata_sqlite_err(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("迁移元数据读写错误: {err}"),
        Locale::ZhTw => format!("遷移中繼資料讀寫錯誤：{err}"),
        Locale::En => format!("Migration metadata read/write error: {err}"),
    }
}

pub(crate) fn format_migration_io_err(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("迁移文件 I/O 错误: {err}"),
        Locale::ZhTw => format!("遷移檔案 I/O 錯誤：{err}"),
        Locale::En => format!("Migration file I/O error: {err}"),
    }
}

pub(crate) fn format_zqlb_cell_limit(max_bytes: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("ZQLB 单元格数据超过安全上限（{max_bytes} 字节）。"),
        Locale::ZhTw => format!("ZQLB 儲存格資料超過安全上限（{max_bytes} 位元組）。"),
        Locale::En => format!(
            "ZQLB cell data exceeds safety limit ({max_bytes} {}).",
            en_plural(max_bytes, "byte", "bytes")
        ),
    }
}

pub fn format_zqlb_gzip_bomb(max_bytes: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "ZQLB GZIP 解压后单列字节数超过安全上限（{max_bytes} 字节），已拒绝（疑似压缩炸弹）。"
        ),
        Locale::ZhTw => format!(
            "ZQLB GZIP 解壓縮後單一欄位位元組數超過安全上限（{max_bytes} 位元組），已拒絕（疑似壓縮炸彈）。"
        ),
        Locale::En => format!(
            "ZQLB GZIP decompressed cell size exceeds safety limit ({max_bytes} {}) and was rejected (suspected decompression bomb).",
            en_plural(max_bytes, "byte", "bytes")
        ),
    }
}

pub(crate) fn format_zqlb_unsupported_codec(codec: u8) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的 ZQLB 压缩编码: {codec}"),
        Locale::ZhTw => format!("不支援的 ZQLB 壓縮編碼：{codec}"),
        Locale::En => format!("Unsupported ZQLB compression codec: {codec}"),
    }
}

pub(crate) fn format_zqlb_column_count_mismatch(expected: u32, actual: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("ZQLB 行列数不匹配: 期望 {expected}，实际 {actual}"),
        Locale::ZhTw => format!("ZQLB 列欄位數不符：預期 {expected}，實際 {actual}"),
        Locale::En => format!("ZQLB row column count mismatch: expected {expected}, got {actual}"),
    }
}

pub(crate) fn format_zqlb_unsupported_version(ver: u8) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的 ZQLB 格式版本: {ver}"),
        Locale::ZhTw => format!("不支援的 ZQLB 格式版本：{ver}"),
        Locale::En => format!("Unsupported ZQLB format version: {ver}"),
    }
}

pub(crate) fn format_zqlb_invalid_column_count(count: u32, max_cols: u32) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的 ZQLB 列数 {count}（允许范围 1..={max_cols}）。"),
        Locale::ZhTw => format!("無效的 ZQLB 欄位數 {count}（允許範圍 1..={max_cols}）。"),
        Locale::En => format!("Invalid ZQLB column count {count} (allowed range: 1..={max_cols})."),
    }
}

pub(crate) fn format_zqlb_total_decompressed_limit(max_bytes: u64) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("ZQLB 分片累计解码字节数超过安全上限（{max_bytes} 字节），已拒绝。")
        }
        Locale::ZhTw => {
            format!("ZQLB 分片累計解碼位元組數超過安全上限（{max_bytes} 位元組），已拒絕。")
        }
        Locale::En => format!(
            "ZQLB part cumulative decoded bytes exceed safety limit ({max_bytes} {}) and were rejected.",
            en_plural(max_bytes, "byte", "bytes")
        ),
    }
}

pub(crate) fn format_zqlb_invalid_row_marker(marker: u8) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的 ZQLB 行帧标记: 0x{marker:02X}"),
        Locale::ZhTw => format!("無效的 ZQLB 資料列訊框標記：0x{marker:02X}"),
        Locale::En => format!("Invalid ZQLB row frame marker: 0x{marker:02X}"),
    }
}

pub(crate) fn format_zqlb_frame_too_large(len: usize, max_bytes: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("ZQLB 帧长度 {len} 字节超过单列安全上限 {max_bytes} 字节"),
        Locale::ZhTw => {
            format!("ZQLB 訊框長度 {len} 位元組超過單一欄位安全上限 {max_bytes} 位元組")
        }
        Locale::En => format!(
            "ZQLB frame length ({len} {}) exceeds per-cell safety limit ({max_bytes} {}).",
            en_plural(len, "byte", "bytes"),
            en_plural(max_bytes, "byte", "bytes")
        ),
    }
}

pub(crate) fn format_zqlb_frame_truncated(declared: usize, actual: usize) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("ZQLB 帧数据意外截断：声明 {declared} 字节，实际仅读取 {actual} 字节")
        }
        Locale::ZhTw => {
            format!("ZQLB 訊框資料意外截斷：宣告 {declared} 位元組，實際僅讀取 {actual} 位元組")
        }
        Locale::En => format!(
            "ZQLB frame truncated unexpectedly: declared {declared} {}, read only {actual}.",
            en_plural(declared, "byte", "bytes")
        ),
    }
}

pub(crate) fn format_zqlb_stream_too_large(max_bytes: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("ZQLB 流式分块总长度超过单列安全上限 {max_bytes} 字节"),
        Locale::ZhTw => format!("ZQLB 串流區塊總長度超過單一欄位安全上限 {max_bytes} 位元組"),
        Locale::En => format!(
            "ZQLB streamed chunk total exceeds per-cell safety limit ({max_bytes} {}).",
            en_plural(max_bytes, "byte", "bytes")
        ),
    }
}

pub(crate) fn format_zqlb_unknown_cell_tag(tag: u8) -> String {
    match current_locale() {
        Locale::ZhCn => format!("未知的 ZQLB 单元格类型标记: {tag}"),
        Locale::ZhTw => format!("未知的 ZQLB 儲存格型別標記：{tag}"),
        Locale::En => format!("Unknown ZQLB cell type tag: {tag}"),
    }
}

pub(crate) fn format_zqlpkg_unsupported_version(ver: i32) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的 .zqlpkg 格式版本: {ver}"),
        Locale::ZhTw => format!("不支援的 .zqlpkg 格式版本：{ver}"),
        Locale::En => format!("Unsupported .zqlpkg format version: {ver}"),
    }
}

pub(crate) fn format_zqlpkg_checksum_mismatch(path: &str, expected: &str, actual: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(".zqlpkg 校验失败 ({path}): 期望 {expected}, 实际 {actual}"),
        Locale::ZhTw => format!(".zqlpkg 驗證失敗 ({path})：預期 {expected}，實際 {actual}"),
        Locale::En => {
            format!(".zqlpkg checksum mismatch ({path}): expected {expected}, got {actual}")
        }
    }
}

pub(crate) fn format_zqlpkg_part_checksum_failed(path: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("数据分片校验失败 ({path})"),
        Locale::ZhTw => format!("資料分片驗證失敗 ({path})"),
        Locale::En => format!("Data part checksum verification failed ({path})"),
    }
}

pub(crate) fn format_zqlpkg_missing_entry(name: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!(".zqlpkg 缺少条目 {name}: {err}"),
        Locale::ZhTw => format!(".zqlpkg 缺少項目 {name}：{err}"),
        Locale::En => format!(".zqlpkg is missing entry \"{name}\": {err}"),
    }
}

pub(crate) fn format_zqlpkg_entry_declared_too_large(name: &str, limit: u64) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!(".zqlpkg 条目 {name} 声明体积超过安全上限（{limit} 字节），已拒绝。")
        }
        Locale::ZhTw => {
            format!(".zqlpkg 項目 {name} 宣告大小超過安全上限（{limit} 位元組），已拒絕。")
        }
        Locale::En => format!(
            ".zqlpkg entry \"{name}\" declared size exceeds safety limit ({limit} {}) and was rejected.",
            en_plural(limit, "byte", "bytes")
        ),
    }
}

pub(crate) fn format_zqlpkg_entry_expanded_too_large(name: &str, limit: u64) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!(".zqlpkg 条目 {name} 解压体积超过安全上限（{limit} 字节），已拒绝。")
        }
        Locale::ZhTw => {
            format!(".zqlpkg 項目 {name} 解壓縮大小超過安全上限（{limit} 位元組），已拒絕。")
        }
        Locale::En => format!(
            ".zqlpkg entry \"{name}\" expanded size exceeds safety limit ({limit} {}) and was rejected.",
            en_plural(limit, "byte", "bytes")
        ),
    }
}

pub(crate) fn format_zqlb_utf8_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("ZQLB UTF-8 解码失败: {err}"),
        Locale::ZhTw => format!("ZQLB UTF-8 解碼失敗：{err}"),
        Locale::En => format!("ZQLB UTF-8 decoding failed: {err}"),
    }
}

pub(crate) fn format_package_io_err(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("迁移包 I/O 错误: {err}"),
        Locale::ZhTw => format!("遷移封裝套件 I/O 錯誤：{err}"),
        Locale::En => format!("Migration package I/O error: {err}"),
    }
}

pub(crate) fn format_package_json_err(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("迁移包 JSON 序列化错误: {err}"),
        Locale::ZhTw => format!("遷移封裝套件 JSON 序列化錯誤：{err}"),
        Locale::En => format!("Migration package JSON serialization error: {err}"),
    }
}

pub(crate) fn format_package_zip_err(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("迁移包 ZIP 处理失败: {err}"),
        Locale::ZhTw => format!("遷移封裝套件 ZIP 處理失敗：{err}"),
        Locale::En => format!("Migration package ZIP processing failed: {err}"),
    }
}

pub(crate) fn format_unique_index_create_failed(
    table: &str,
    ddl: &str,
    err: impl Display,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!("表「{table}」创建唯一索引失败（{ddl}）：{err}"),
        Locale::ZhTw => format!("資料表「{table}」建立唯一索引失敗（{ddl}）：{err}"),
        Locale::En => format!("Failed to create unique index on table \"{table}\" ({ddl}): {err}"),
    }
}

pub(crate) fn format_index_create_failed(table: &str, ddl: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("表「{table}」创建索引失败（{ddl}）：{err}"),
        Locale::ZhTw => format!("資料表「{table}」建立索引失敗（{ddl}）：{err}"),
        Locale::En => format!("Failed to create index on table \"{table}\" ({ddl}): {err}"),
    }
}

pub(crate) fn format_unique_index_unsupported_blocking(
    table: &str,
    idx_name: &str,
    target_db: &str,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "表「{table}」的唯一索引「{idx_name}」（表达式索引、部分索引或目标不支持的索引）无法在目标方言 {target_db} 上无损保留；已阻断迁移以防止静默丢失或改变唯一约束。"
        ),
        Locale::ZhTw => format!(
            "資料表「{table}」的唯一索引「{idx_name}」（運算式索引、部分索引或目標不支援的索引）無法在目標方言 {target_db} 上無損保留；已阻斷遷移以防止靜默遺失或改變唯一約束。"
        ),
        Locale::En => format!(
            "Unique index \"{idx_name}\" on table \"{table}\" (expression, partial, or unsupported index) cannot be preserved losslessly on target dialect {target_db}; migration blocked to prevent silently dropping or altering uniqueness constraints."
        ),
    }
}

pub(crate) fn format_index_unsupported_warning(
    table: &str,
    idx_name: &str,
    target_db: &str,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "表「{table}」的非唯一索引「{idx_name}」无法在目标方言 {target_db} 上等价转换，已跳过。"
        ),
        Locale::ZhTw => format!(
            "資料表「{table}」的非唯一索引「{idx_name}」無法在目標方言 {target_db} 上等價轉換，已略過。"
        ),
        Locale::En => format!(
            "Non-unique index \"{idx_name}\" on table \"{table}\" cannot be equivalently translated for target dialect {target_db} and was skipped."
        ),
    }
}

pub(crate) fn format_generated_column_unsupported_blocking(
    table: &str,
    col: &str,
    target_db: &str,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "表「{table}」的生成列「{col}」缺少可迁移的生成表达式或目标方言 {target_db} 不支持等价保留；已阻断迁移以防止静默降级为普通列。"
        ),
        Locale::ZhTw => format!(
            "資料表「{table}」的產生欄位「{col}」缺少可遷移的產生運算式或目標方言 {target_db} 不支援等價保留；已阻斷遷移以防止靜默降級為一般欄位。"
        ),
        Locale::En => format!(
            "Generated column \"{col}\" on table \"{table}\" lacks a portable generation expression or cannot be equivalently preserved on target dialect {target_db}; migration blocked to prevent silent downgrade to a regular column."
        ),
    }
}

pub(crate) fn format_all_columns_generated_blocking(table: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("表「{table}」的所有列均为生成列，没有可直接写入的列，无法执行数据迁移。")
        }
        Locale::ZhTw => format!(
            "資料表「{table}」的所有欄位皆為產生欄位，沒有可直接寫入的欄位，無法執行資料遷移。"
        ),
        Locale::En => format!(
            "All columns of table \"{table}\" are generated columns with no directly writable columns; data migration cannot proceed."
        ),
    }
}

pub(crate) fn format_zqlb_table_cell_limit(
    table: &str,
    col: &str,
    actual_bytes: usize,
    max_bytes: usize,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "表「{table}」列「{col}」单格原始体积（{actual_bytes} 字节）超过迁移包单格安全上限（{max_bytes} 字节），已拒绝导出。"
        ),
        Locale::ZhTw => format!(
            "資料表「{table}」欄位「{col}」單格原始大小（{actual_bytes} 位元組）超過遷移封裝套件單格安全上限（{max_bytes} 位元組），已拒絕匯出。"
        ),
        Locale::En => format!(
            "Table \"{table}\" column \"{col}\" raw cell size ({actual_bytes} {}) exceeds the migration package per-cell limit ({max_bytes} {}); export rejected.",
            en_plural(actual_bytes, "byte", "bytes"),
            en_plural(max_bytes, "byte", "bytes")
        ),
    }
}

pub(crate) fn format_zqlb_table_row_limit(
    table: &str,
    actual_bytes: u64,
    max_bytes: u64,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "表「{table}」单行解压体积（{actual_bytes} 字节）超过迁移包单分片解码上限（{max_bytes} 字节），已拒绝导出。"
        ),
        Locale::ZhTw => format!(
            "資料表「{table}」單列解壓縮大小（{actual_bytes} 位元組）超過遷移封裝套件單分片解碼上限（{max_bytes} 位元組），已拒絕匯出。"
        ),
        Locale::En => format!(
            "Table \"{table}\" single-row decoded size ({actual_bytes} {}) exceeds the migration package per-part decoded limit ({max_bytes} {}); export rejected.",
            en_plural(actual_bytes, "byte", "bytes"),
            en_plural(max_bytes, "byte", "bytes")
        ),
    }
}

pub(crate) fn format_zqlb_table_part_wire_limit(
    table: &str,
    actual_bytes: u64,
    max_bytes: u64,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "表「{table}」单行写入分片体积（{actual_bytes} 字节）超过迁移包单条目上限（{max_bytes} 字节），已拒绝导出。"
        ),
        Locale::ZhTw => format!(
            "資料表「{table}」單列寫入分片大小（{actual_bytes} 位元組）超過遷移封裝套件單一條目上限（{max_bytes} 位元組），已拒絕匯出。"
        ),
        Locale::En => format!(
            "Table \"{table}\" single-row encoded part size ({actual_bytes} {}) exceeds the migration package ZIP entry limit ({max_bytes} {}); export rejected.",
            en_plural(actual_bytes, "byte", "bytes"),
            en_plural(max_bytes, "byte", "bytes")
        ),
    }
}

#[cfg(test)]
mod extra_i18n_tests {
    use super::*;
    use zql_core::i18n::{contains_cjk, with_locale};

    fn assert_trilingual(name: &str, f: impl Fn() -> String) {
        for &loc in Locale::ALL {
            let text = with_locale(loc, &f);
            assert!(!text.trim().is_empty(), "{name} empty for {loc:?}");
            if loc == Locale::En {
                assert!(!contains_cjk(&text), "{name} leaked CJK in en: {text:?}");
            }
        }
    }

    #[test]
    fn new_migration_formatters_are_trilingual_and_english_is_cjk_free() {
        assert_trilingual("unique_idx_err", || {
            format_unique_index_create_failed(
                "items",
                r#"CREATE UNIQUE INDEX "u" ON "items" ("code")"#,
                "duplicate key",
            )
        });
        assert_trilingual("idx_err", || {
            format_index_create_failed(
                "items",
                r#"CREATE INDEX "i" ON "items" ("name")"#,
                "name too long",
            )
        });
        assert_trilingual("table_cell_lim", || {
            format_zqlb_table_cell_limit("items", "body", 67_108_865, 67_108_864)
        });
        assert_trilingual("table_row_lim", || {
            format_zqlb_table_row_limit("items", 600_000_000, 536_870_912)
        });
        assert_trilingual("table_part_wire", || {
            format_zqlb_table_part_wire_limit("items", 300_000_000, 268_435_456)
        });
        assert_trilingual("unique_idx_blocking", || {
            format_unique_index_unsupported_blocking("items", "by_code", "MySQL")
        });
        assert_trilingual("idx_warn", || {
            format_index_unsupported_warning("items", "idx_note", "ClickHouse")
        });
        assert_trilingual("gen_col_blocking", || {
            format_generated_column_unsupported_blocking("items", "calc", "PostgreSQL")
        });
        assert_trilingual("all_gen_blocking", || {
            format_all_columns_generated_blocking("items")
        });
    }
}
