package dev.zql.agent;

import java.util.function.Function;

/**
 * Zero-dependency trilingual localization ({@code zh-CN}, {@code zh-TW}, {@code en})
 * for {@code zql-jdbc-agent}.
 *
 * <p>Resolution priority:
 * <ol>
 *   <li>Per-request JSON-RPC {@code params.locale} (or top-level {@code locale})</li>
 *   <li>Session-level {@code locale} cached during {@code session.open}</li>
 *   <li>Startup environment variable {@code ZQL_LANG}</li>
 *   <li>Fallback: {@link Locale#EN}</li>
 * </ol>
 */
public final class I18n {
    private I18n() {}

    public enum Locale {
        ZH_CN("zh-CN"),
        ZH_TW("zh-TW"),
        EN("en");

        private final String code;

        Locale(String code) {
            this.code = code;
        }

        public String code() {
            return code;
        }

        public String text(String zhCn, String zhTw, String en) {
            return switch (this) {
                case ZH_CN -> zhCn;
                case ZH_TW -> zhTw;
                case EN -> en;
            };
        }
    }

    /**
     * Parse a BCP-47 / POSIX locale tag into a supported {@link Locale}, or {@code null}
     * if blank, {@code C}/{@code POSIX}, or an unsupported language.
     */
    public static Locale fromBcp47Tag(String raw) {
        if (raw == null) {
            return null;
        }
        String trimmed = raw.trim();
        if (trimmed.isEmpty()) {
            return null;
        }
        int dot = trimmed.indexOf('.');
        String noEncoding = dot >= 0 ? trimmed.substring(0, dot) : trimmed;
        int at = noEncoding.indexOf('@');
        String noModifier = (at >= 0 ? noEncoding.substring(0, at) : noEncoding).trim();
        if (noModifier.isEmpty()) {
            return null;
        }

        String normalized = noModifier.replace('_', '-').toLowerCase(java.util.Locale.ROOT);
        String[] rawParts = normalized.split("-");
        String lang = null;
        int startIdx = 0;
        for (int i = 0; i < rawParts.length; i++) {
            String part = stripLeadingHash(rawParts[i]);
            if (!part.isEmpty()) {
                lang = part;
                startIdx = i + 1;
                break;
            }
        }
        if (lang == null) {
            return null;
        }
        if ("en".equals(lang)) {
            return Locale.EN;
        }
        if ("zh".equals(lang)) {
            for (int i = startIdx; i < rawParts.length; i++) {
                String subtag = stripLeadingHash(rawParts[i]);
                if ("hant".equals(subtag) || "tw".equals(subtag) || "hk".equals(subtag) || "mo".equals(subtag)) {
                    return Locale.ZH_TW;
                }
                if ("hans".equals(subtag) || "cn".equals(subtag) || "sg".equals(subtag)) {
                    return Locale.ZH_CN;
                }
            }
            return Locale.ZH_CN;
        }
        return null;
    }

    private static String stripLeadingHash(String s) {
        int idx = 0;
        while (idx < s.length() && s.charAt(idx) == '#') {
            idx++;
        }
        return idx == 0 ? s : s.substring(idx);
    }

    /**
     * Resolve a non-empty locale tag, falling back to {@link Locale#EN} for unsupported languages.
     */
    public static Locale resolveTag(String raw) {
        Locale parsed = fromBcp47Tag(raw);
        return parsed != null ? parsed : Locale.EN;
    }

    /**
     * Parse an optional JSON-RPC {@code locale} field value.
     * Returns {@code null} when absent, non-string, or blank so callers fall through to session/env defaults.
     */
    public static Locale parseOptional(Object raw) {
        if (!(raw instanceof String str)) {
            return null;
        }
        String trimmed = str.trim();
        if (trimmed.isEmpty()) {
            return null;
        }
        if ("system".equalsIgnoreCase(trimmed)) {
            return fromSystemEnv();
        }
        return resolveTag(trimmed);
    }

    /**
     * Resolve process default locale from {@code ZQL_LANG}, falling back to {@link Locale#EN}.
     */
    public static Locale fromEnv() {
        return fromEnvWith(System::getenv, java.util.Locale.getDefault().toLanguageTag());
    }

    /**
     * Pure testable version of {@link #fromEnv()}.
     */
    public static Locale fromEnvWith(Function<String, String> env, String jvmFallbackTag) {
        String zqlLang = env.apply("ZQL_LANG");
        if (zqlLang != null && !zqlLang.trim().isEmpty()) {
            String trimmed = zqlLang.trim();
            if ("system".equalsIgnoreCase(trimmed)) {
                return fromSystemEnvWith(env, jvmFallbackTag);
            }
            return resolveTag(trimmed);
        }
        return Locale.EN;
    }

    public static Locale fromSystemEnv() {
        return fromSystemEnvWith(System::getenv, java.util.Locale.getDefault().toLanguageTag());
    }

    public static Locale fromSystemEnvWith(Function<String, String> env, String jvmFallbackTag) {
        for (String key : new String[] {"LC_ALL", "LC_MESSAGES", "LANG"}) {
            String val = env.apply(key);
            if (val != null && !val.trim().isEmpty()) {
                String trimmed = val.trim();
                Locale parsed = fromBcp47Tag(trimmed);
                if (parsed != null) {
                    return parsed;
                }
                String lower = trimmed.toLowerCase(java.util.Locale.ROOT);
                if (!"c".equals(lower) && !"posix".equals(lower) && !lower.startsWith("c.")) {
                    return Locale.EN;
                }
            }
        }
        if (jvmFallbackTag != null && !jvmFallbackTag.trim().isEmpty()) {
            return resolveTag(jvmFallbackTag);
        }
        return Locale.EN;
    }

    // =========================================================================
    // DriverLoader messages
    // =========================================================================

    public static String unconfiguredDir(Locale locale) {
        return safe(locale).text("<未配置>", "<未設定>", "<unconfigured>");
    }

    public static String noneLoaded(Locale locale) {
        return safe(locale).text("无", "無", "none");
    }

    public static String endpointSummary(Locale locale, String sanitized) {
        if (sanitized == null || sanitized.isBlank()) {
            return "";
        }
        return switch (safe(locale)) {
            case ZH_CN -> "（目标：" + sanitized + "）";
            case ZH_TW -> "（目標：" + sanitized + "）";
            case EN -> " (target: " + sanitized + ")";
        };
    }

    public static String missingJdbcDriver(
        Locale locale,
        String label,
        String endpoint,
        String dirHint,
        String loaded
    ) {
        return switch (safe(locale)) {
            case ZH_CN -> "未找到可处理「" + label + "」" + endpoint + "的 JDBC 驱动（目录：" + dirHint
                + "，已扫描 JAR：" + loaded + "）。请将厂商 JDBC 驱动 JAR 放入该目录后重试。";
            case ZH_TW -> "找不到可處理「" + label + "」" + endpoint + "的 JDBC 驅動程式（目錄：" + dirHint
                + "，已掃描 JAR：" + loaded + "）。請將廠商 JDBC 驅動程式 JAR 放入該目錄後重試。";
            case EN -> "No JDBC driver found for \"" + label + "\"" + endpoint
                + " (directory: " + dirHint + ", scanned JARs: " + loaded
                + "). Place the vendor JDBC driver JAR in this directory and retry.";
        };
    }

    public static String driverRejectedUrl(Locale locale, String driverClass) {
        return switch (safe(locale)) {
            case ZH_CN -> "JDBC 驱动 " + driverClass + " 拒绝了该连接 URL";
            case ZH_TW -> "JDBC 驅動程式 " + driverClass + " 拒絕了該連線 URL";
            case EN -> "JDBC driver " + driverClass + " rejected the connection URL";
        };
    }

    public static String friendlyDbLabel(String dbType, Locale locale) {
        if (dbType == null) {
            return "unknown";
        }
        Locale loc = safe(locale);
        return switch (dbType.toLowerCase(java.util.Locale.ROOT)) {
            case "oracle" -> "Oracle";
            case "oceanbase-oracle" -> loc.text(
                "OceanBase（Oracle 模式）",
                "OceanBase（Oracle 模式）",
                "OceanBase (Oracle Mode)"
            );
            case "dm" -> loc.text("达梦", "達夢", "Dameng");
            case "h2" -> "H2";
            case "sqlserver" -> "SQL Server";
            case "postgresql" -> "PostgreSQL";
            case "mysql" -> "MySQL";
            case "mariadb" -> "MariaDB";
            case "oceanbase-mysql" -> loc.text(
                "OceanBase（MySQL 模式）",
                "OceanBase（MySQL 模式）",
                "OceanBase (MySQL Mode)"
            );
            case "clickhouse" -> "ClickHouse";
            case "sqlite" -> "SQLite";
            default -> dbType;
        };
    }

    // =========================================================================
    // JdbcSessionManager messages
    // =========================================================================

    public static String unknownAgentMethod(Locale locale, String method) {
        return switch (safe(locale)) {
            case ZH_CN -> "未知的驱动代理方法：" + method;
            case ZH_TW -> "未知的驅動程式代理方法：" + method;
            case EN -> "Unknown driver agent method: " + method;
        };
    }

    public static String sessionNotFound(Locale locale, String sessionId) {
        return switch (safe(locale)) {
            case ZH_CN -> "外部驱动会话不存在或已关闭：" + sessionId;
            case ZH_TW -> "外部驅動程式工作階段不存在或已關閉：" + sessionId;
            case EN -> "External driver session does not exist or has been closed: " + sessionId;
        };
    }

    public static String jdbcUrlEmpty(Locale locale) {
        return safe(locale).text(
            "jdbcUrl 不能为空",
            "jdbcUrl 不可為空",
            "jdbcUrl must not be empty"
        );
    }

    public static String oracleOrai18nHint(Locale locale) {
        return safe(locale).text(
            "（请在「驱动管理」中补全 Oracle 组件或手动导入 orai18n.jar）",
            "（請在「驅動程式管理」中補齊 Oracle 元件或手動匯入 orai18n.jar）",
            " (complete the Oracle components in Driver Management or manually import orai18n.jar)"
        );
    }

    public static String jdbcConnectFailed(Locale locale, String errMsg) {
        return switch (safe(locale)) {
            case ZH_CN -> "JDBC 连接失败：" + errMsg;
            case ZH_TW -> "JDBC 連線失敗：" + errMsg;
            case EN -> "JDBC connection failed: " + errMsg;
        };
    }

    public static String routineNameEmpty(Locale locale) {
        return safe(locale).text(
            "例程名称 name 不能为空",
            "常式名稱 name 不可為空",
            "Routine name must not be empty"
        );
    }

    public static String invalidRoutineName(Locale locale, String detail) {
        return switch (safe(locale)) {
            case ZH_CN -> "例程名称包含非法字符或格式无效：" + detail;
            case ZH_TW -> "常式名稱包含無效字元或格式不正確：" + detail;
            case EN -> "Routine name contains invalid characters or syntax: " + detail;
        };
    }

    public static String invalidBinaryParameter(Locale locale, int paramIndex, String detail) {
        return switch (safe(locale)) {
            case ZH_CN -> "第 " + paramIndex + " 个二进制参数（$zqlBytes）无效：" + detail;
            case ZH_TW -> "第 " + paramIndex + " 個二進位參數（$zqlBytes）無效：" + detail;
            case EN -> "Invalid binary parameter ($zqlBytes) at index " + paramIndex + ": " + detail;
        };
    }

    public static String indexDdlFetchFailed(Locale locale, String indexName, String detail) {
        return switch (safe(locale)) {
            case ZH_CN -> "获取索引「" + indexName + "」的 DDL 失败：" + detail;
            case ZH_TW -> "取得索引「" + indexName + "」的 DDL 失敗：" + detail;
            case EN -> "Failed to fetch DDL for index \"" + indexName + "\": " + detail;
        };
    }

    public static String indexDdlEmpty(Locale locale, String indexName) {
        return switch (safe(locale)) {
            case ZH_CN -> "获取索引「" + indexName + "」的 DDL 返回空结果";
            case ZH_TW -> "取得索引「" + indexName + "」的 DDL 傳回空結果";
            case EN -> "DBMS_METADATA.GET_DDL returned empty DDL for index \"" + indexName + "\"";
        };
    }

    public static String cellReadFailed(Locale locale, int columnIndex, String errorType) {
        return switch (safe(locale)) {
            case ZH_CN -> "第 " + columnIndex + " 列数据读取失败（" + errorType + "）";
            case ZH_TW -> "第 " + columnIndex + " 欄資料讀取失敗（" + errorType + "）";
            case EN -> "Failed to read value for column " + columnIndex + " (" + errorType + ")";
        };
    }

    public static String blobTooLarge(Locale locale) {
        return safe(locale).text(
            "BLOB 过大，无法完整读取",
            "BLOB 過大，無法完整讀取",
            "BLOB is too large to read in full"
        );
    }

    public static String blobLengthMismatch(Locale locale) {
        return safe(locale).text(
            "BLOB 读取长度不一致",
            "BLOB 讀取長度不一致",
            "BLOB read length mismatch"
        );
    }

    public static String clobTooLarge(Locale locale) {
        return safe(locale).text(
            "CLOB 过大，无法完整读取",
            "CLOB 過大，無法完整讀取",
            "CLOB is too large to read in full"
        );
    }

    public static String clobLengthMismatch(Locale locale) {
        return safe(locale).text(
            "CLOB 读取长度不一致",
            "CLOB 讀取長度不一致",
            "CLOB read length mismatch"
        );
    }

    public static String lobReadFailed(Locale locale) {
        return safe(locale).text(
            "无法完整读取 JDBC 大字段",
            "無法完整讀取 JDBC 大型欄位",
            "Unable to read JDBC large object in full"
        );
    }

    public static String namespaceSwitchFailed(Locale locale) {
        return safe(locale).text(
            "无法切换到指定命名空间",
            "無法切換至指定命名空間",
            "Unable to switch to the specified namespace"
        );
    }

    public static String driverDidNotSwitchNamespace(Locale locale) {
        return safe(locale).text(
            "驱动未切换到指定命名空间",
            "驅動程式未切換至指定命名空間",
            "Driver did not switch to the specified namespace"
        );
    }

    public static String sqlCancelledWithDetail(Locale locale, String detail) {
        return switch (safe(locale)) {
            case ZH_CN -> "SQL 执行已被取消：" + detail;
            case ZH_TW -> "SQL 執行已取消：" + detail;
            case EN -> "SQL execution was cancelled: " + detail;
        };
    }

    public static String sqlTimeoutWithDetail(Locale locale, String detail) {
        return switch (safe(locale)) {
            case ZH_CN -> "SQL 执行超时：" + detail;
            case ZH_TW -> "SQL 執行逾時：" + detail;
            case EN -> "SQL execution timed out: " + detail;
        };
    }

    // =========================================================================
    // Main frame-level messages
    // =========================================================================

    public static String jsonRpcRequestMustBeObject(Locale locale) {
        return safe(locale).text(
            "JSON-RPC 请求必须为对象",
            "JSON-RPC 請求必須為物件",
            "JSON-RPC request must be an object"
        );
    }

    public static String jsonRpcMissingMethod(Locale locale) {
        return safe(locale).text(
            "缺少 JSON-RPC method 字段",
            "缺少 JSON-RPC method 欄位",
            "Missing JSON-RPC method field"
        );
    }

    public static String unknownError(Locale locale) {
        return safe(locale).text("未知错误", "未知錯誤", "Unknown error");
    }

    public static String agentBusy(Locale locale) {
        return safe(locale).text(
            "驱动代理并发请求已满，请稍后重试",
            "驅動程式代理程式並行請求已滿，請稍後重試",
            "Driver agent worker queue is full; please retry later"
        );
    }

    private static Locale safe(Locale locale) {
        return locale != null ? locale : Locale.EN;
    }
}
