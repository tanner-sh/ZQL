//! Trilingual message catalog, locale resolution, and dynamic formatters for `zql-cli`.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt::Display;
use zql_core::i18n::{Locale, current_locale, en_plural, scoped_locale};

use crate::errors::{CliError, CliResult};

zql_core::define_messages! {
    /// Static trilingual message keys owned by `zql-cli`.
    pub enum CliMsg {
        // ── CLI help descriptions (`cli.rs`) ───────────────────────────────
        CliAbout => (
            "ZQL 伴生命令行工具与交互式 SQL/元数据 REPL",
            "ZQL 伴生命令列工具與互動式 SQL/中繼資料 REPL",
            "ZQL companion CLI and interactive SQL/metadata REPL"
        ),
        ArgProfileHelp => (
            "指定 ~/.config/zql/profiles.json 中的命名远端配置",
            "指定 ~/.config/zql/profiles.json 中的命名遠端設定檔",
            "Named remote profile from ~/.config/zql/profiles.json"
        ),
        ArgServerHelp => (
            "显式指定服务端基础 URL（仅与 ZQL_TOKEN 搭配，绝不继承 Profile 凭据）",
            "明確指定伺服器基礎 URL（僅與 ZQL_TOKEN 搭配，絕不繼承設定檔憑證）",
            "Explicit server base URL (pairs only with ZQL_TOKEN, never inherits profile credentials)"
        ),
        ArgFormatHelp => (
            "输出格式：table | json | ndjson | csv | markdown（`zql export` 时表示导出格式）",
            "輸出格式：table | json | ndjson | csv | markdown（`zql export` 時表示匯出格式）",
            "Output format: table | json | ndjson | csv | markdown (or export format for `zql export`)"
        ),
        ArgLangHelp => (
            "显示语言：zh-CN | zh-TW | en | system（支持 ZQL_LANG 环境变量与 BCP-47 别名）",
            "顯示語言：zh-CN | zh-TW | en | system（支援 ZQL_LANG 環境變數與 BCP-47 別名）",
            "Display language: zh-CN | zh-TW | en | system (also supports ZQL_LANG and BCP-47 aliases)"
        ),
        ArgTimeoutHelp => (
            "HTTP 请求超时时间（秒）",
            "HTTP 請求逾時時間（秒）",
            "HTTP request timeout in seconds"
        ),
        ArgQuietHelp => (
            "静默模式，隐藏辅助状态与提示信息",
            "安靜模式，隱藏輔助狀態與提示訊息",
            "Suppress auxiliary status/hint messages"
        ),
        ArgNoColorHelp => (
            "禁用 ANSI 彩色输出",
            "停用 ANSI 彩色輸出",
            "Disable ANSI color output"
        ),
        CmdReplAbout => (
            "启动交互式 SQL 与元数据 REPL",
            "啟動互動式 SQL 與中繼資料 REPL",
            "Start interactive SQL & metadata REPL"
        ),
        CmdStatusAbout => (
            "查看目标实例、服务端版本与当前认证身份",
            "檢視目標執行個體、伺服器版本與目前驗證身分",
            "Show target instance, server version, and authenticated identity"
        ),
        CmdLoginAbout => (
            "使用个人访问令牌（PAT）登录远端 ZQL 服务端",
            "使用個人存取權杖（PAT）登入遠端 ZQL 伺服器",
            "Authenticate against a remote ZQL server with a Personal Access Token (PAT)"
        ),
        CmdLogoutAbout => (
            "清除配置中保存的个人访问令牌",
            "清除設定檔中儲存的個人存取權杖",
            "Remove the stored Personal Access Token from a profile"
        ),
        CmdProfileAbout => (
            "管理命名远端配置（~/.config/zql/profiles.json）",
            "管理命名遠端設定檔（~/.config/zql/profiles.json）",
            "Manage named remote profiles (~/.config/zql/profiles.json)"
        ),
        CmdProfileLsAbout => (
            "列出已保存的配置",
            "列出已儲存的設定檔",
            "List configured profiles"
        ),
        CmdProfileUseAbout => (
            "切换默认配置（传入 `local` 切回本地桌面端自动发现）",
            "切換預設設定檔（傳入 `local` 切回本機桌面版自動探索）",
            "Switch the active default profile (pass `local` to revert to local Desktop discovery)"
        ),
        CmdProfileRmAbout => (
            "删除已保存的配置",
            "刪除已儲存的設定檔",
            "Remove a saved profile"
        ),
        CmdProfileSetAbout => (
            "配置 URL、令牌、自定义请求头（env:VAR）、Basic Auth 或 CA/mTLS 证书",
            "設定 URL、權杖、自訂標頭（env:VAR）、Basic Auth 或 CA/mTLS 憑證",
            "Configure profile URL, token, custom headers (env:VAR), Basic Auth, or CA/mTLS certs"
        ),
        CmdConnAbout => (
            "查看并测试数据库连接",
            "檢視並測試資料庫連線",
            "Inspect and test database connections"
        ),
        CmdConnLsAbout => (
            "列出可访问的数据库连接",
            "列出可存取的資料庫連線",
            "List accessible database connections"
        ),
        CmdConnInfoAbout => (
            "查看连接详情及实时数据库服务端元数据",
            "檢視連線詳細資訊與即時資料庫伺服器中繼資料",
            "Show connection details and live database server metadata"
        ),
        CmdConnTestAbout => (
            "测试数据库连接连通性",
            "測試資料庫連線連通性",
            "Test database connection connectivity"
        ),
        CmdSqlAbout => (
            "执行 SQL 查询、写入、EXPLAIN 执行计划、格式化、手动事务与后台脚本",
            "執行 SQL 查詢、寫入、EXPLAIN 執行計畫、格式化、手動交易與背景指令碼",
            "Execute SQL queries, mutations, EXPLAIN plans, formatting, transactions, and background scripts"
        ),
        CmdSqlQueryAbout => (
            "执行只读 SQL 查询",
            "執行唯讀 SQL 查詢",
            "Execute a read-only SQL query"
        ),
        CmdSqlExecAbout => (
            "执行写入/DDL 语句或 SQL 脚本文件",
            "執行寫入/DDL 陳述式或 SQL 指令碼檔案",
            "Execute a write/DDL statement or SQL script file"
        ),
        CmdSqlExplainAbout => (
            "查看 SQL 执行计划（EXPLAIN）",
            "檢視 SQL 執行計畫（EXPLAIN）",
            "Show SQL execution plan (EXPLAIN)"
        ),
        CmdSqlFmtAbout => (
            "格式化 SQL 或在 CI 中校验格式规范（--check）",
            "格式化 SQL 或在 CI 中驗證格式規範（--check）",
            "Format SQL or verify formatting compliance (--check)"
        ),
        CmdSqlTxAbout => (
            "管理跨命令手动事务",
            "管理跨命令手動交易",
            "Manage cross-command manual transactions"
        ),
        CmdSqlTxBeginAbout => (
            "开启手动事务并返回事务 UUID",
            "開啟手動交易並回傳交易 UUID",
            "Begin a manual transaction and return its UUID"
        ),
        CmdSqlTxStatusAbout => (
            "查看连接的当前活动事务",
            "檢視連線的目前活動交易",
            "Inspect the active transaction for a connection"
        ),
        CmdSqlTxExecAbout => (
            "在已开启的事务中执行 SQL",
            "在已開啟的交易中執行 SQL",
            "Execute SQL inside an open transaction"
        ),
        CmdSqlTxCommitAbout => (
            "提交已开启的事务",
            "提交已開啟的交易",
            "Commit an open transaction"
        ),
        CmdSqlTxRollbackAbout => (
            "回滚已开启的事务",
            "回滾已開啟的交易",
            "Rollback an open transaction"
        ),
        CmdSqlScriptAbout => (
            "提交、轮询并取消后台 SQL 脚本任务",
            "提交、輪詢並取消背景 SQL 指令碼任務",
            "Submit, poll, and cancel background SQL script jobs"
        ),
        CmdSqlScriptSubmitAbout => (
            "提交后台 SQL 脚本任务",
            "提交背景 SQL 指令碼任務",
            "Submit a background SQL script job"
        ),
        CmdSqlScriptStatusAbout => (
            "查询后台 SQL 脚本任务状态",
            "查詢背景 SQL 指令碼任務狀態",
            "Query background SQL script status"
        ),
        CmdSqlScriptCancelAbout => (
            "请求取消运行中的后台 SQL 脚本",
            "請求取消執行中的背景 SQL 指令碼",
            "Request cancellation of a running background SQL script"
        ),
        CmdMetaAbout => (
            "浏览命名空间、对象、表结构、DDL 与对象检索",
            "瀏覽命名空間、物件、資料表結構、DDL 與物件搜尋",
            "Browse namespaces, objects, table structure, DDL, and object search"
        ),
        CmdMetaNamespacesAbout => (
            "列出数据库命名空间 / Schema / Catalog",
            "列出資料庫命名空間 / Schema / Catalog",
            "List database namespaces / schemas / catalogs"
        ),
        CmdMetaObjectsAbout => (
            "列出表、视图与其他数据库对象",
            "列出資料表、檢視表與其他資料庫物件",
            "List tables, views, and other objects"
        ),
        CmdMetaDescribeAbout => (
            "查看表或视图的列定义、键与索引",
            "檢視資料表或檢視表的欄位定義、鍵與索引",
            "Describe columns, keys, and indexes of a table or view"
        ),
        CmdMetaDdlAbout => (
            "获取表、视图或对象的 DDL 语句",
            "取得資料表、檢視表或物件的 DDL 陳述式",
            "Fetch DDL statement for a table, view, or object"
        ),
        CmdMetaSearchAbout => (
            "按关键词检索数据库对象",
            "依關鍵字搜尋資料庫物件",
            "Search database objects by keyword"
        ),
        CmdExportAbout => (
            "导出表或查询结果（csv | json | sql | xml | markdown | xlsx）",
            "匯出資料表或查詢結果（csv | json | sql | xml | markdown | xlsx）",
            "Export a table or query result (csv | json | sql | xml | markdown | xlsx)"
        ),
        CmdApiAbout => (
            "已认证原始 REST API 通道（仅允许 `/api/*` 相对路径）",
            "已驗證原始 REST API 通道（僅允許 `/api/*` 相對路徑）",
            "Raw authenticated REST API escape hatch (/api/* relative paths only)"
        ),
        CmdDiffAbout => (
            "对比数据库结构与表数据，支持 CI/CD 漂移门禁",
            "比對資料庫結構與資料表資料，支援 CI/CD 漂移門禁",
            "Compare database schemas and table data with CI/CD drift gating"
        ),
        CmdDiffSchemaAbout => (
            "对比两个连接之间的数据库结构并可选生成迁移 DDL",
            "比對兩個連線之間的資料庫結構並可選產生遷移 DDL",
            "Compare schemas between two connections and optionally emit migration DDL"
        ),
        CmdDiffDataAbout => (
            "按主键或指定键列逐行对比两张表的数据差异",
            "依主鍵或指定鍵欄位逐列比對兩張資料表的資料差異",
            "Compare table rows between two connections by key columns"
        ),
        CmdSnapshotAbout => (
            "采集、列举结构快照并检测相对基线的结构漂移",
            "擷取、列舉結構快照並偵測相對於基準的結構漂移",
            "Capture, list, and detect schema drift against snapshots"
        ),
        CmdSnapshotCaptureAbout => (
            "采集当前结构快照并按 SHA-256 去重归档",
            "擷取目前結構快照並依 SHA-256 去重封存",
            "Capture a deduplicated schema snapshot"
        ),
        CmdSnapshotLsAbout => (
            "列举指定连接已保存的结构快照时间线",
            "列舉指定連線已儲存的結構快照時間軸",
            "List saved schema snapshots for a connection"
        ),
        CmdSnapshotDriftAbout => (
            "对比基线快照与当前实时结构（或目标快照）的漂移情况",
            "比對基準快照與目前即時結構（或目標快照）的漂移情況",
            "Check schema drift from a baseline snapshot to live schema or a target snapshot"
        ),
        CmdCompletionsAbout => (
            "生成 bash、zsh、fish 或 powershell 的 Shell 自动补全脚本",
            "產生 bash、zsh、fish 或 powershell 的 Shell 自動補全指令碼",
            "Generate shell completion scripts for bash, zsh, fish, or powershell"
        ),

        // ── Argument help for diff / snapshot / sql fmt / completions ──────
        ArgDiffSourceHelp => (
            "源数据库连接名称或数字 ID",
            "來源資料庫連線名稱或數字 ID",
            "Source connection name or numeric ID"
        ),
        ArgDiffTargetHelp => (
            "目标数据库连接名称或数字 ID",
            "目標資料庫連線名稱或數字 ID",
            "Target connection name or numeric ID"
        ),
        ArgDiffSourceSchemaHelp => (
            "源 Schema / 数据库名",
            "來源 Schema / 資料庫名稱",
            "Source schema / database name"
        ),
        ArgDiffTargetSchemaHelp => (
            "目标 Schema / 数据库名",
            "目標 Schema / 資料庫名稱",
            "Target schema / database name"
        ),
        ArgDiffTablesHelp => (
            "仅对比指定表名（可重复传入或以逗号分隔）",
            "僅比對指定資料表名稱（可重複傳入或以逗號分隔）",
            "Limit comparison to specific table names (repeatable or comma-separated)"
        ),
        ArgDiffIncludeDropsHelp => (
            "为仅在目标库存在的表生成 DROP TABLE 语句（默认关闭）",
            "為僅存在於目標庫的資料表產生 DROP TABLE 陳述式（預設關閉）",
            "Emit DROP TABLE statements for tables only present in target (off by default)"
        ),
        ArgDiffDdlHelp => (
            "在输出中附带生成的迁移 DDL 脚本",
            "在輸出中附帶產生的遷移 DDL 指令碼",
            "Include generated migration DDL script in output"
        ),
        ArgDiffShowIdenticalHelp => (
            "在表格与 Markdown 输出中也列出无差异的一致表",
            "在表格與 Markdown 輸出中也列出無差異的一致資料表",
            "Also list identical tables in table and markdown output"
        ),
        ArgDiffFailOnDriftHelp => (
            "检测到差异或漂移时以退出码 4 结束（无差异返回 0）",
            "偵測到差異或漂移時以結束代碼 4 結束（無差異回傳 0）",
            "Exit with code 4 when differences or drift are detected (0 when clean)"
        ),
        ArgDiffDataTableHelp => (
            "源表名（支持 `schema.table` 简写）",
            "來源資料表名稱（支援 `schema.table` 簡寫）",
            "Source table name (supports `schema.table` shorthand)"
        ),
        ArgDiffDataTargetTableHelp => (
            "目标表名（默认与源表同名，支持 `schema.table`）",
            "目標資料表名稱（預設與來源表同名，支援 `schema.table`）",
            "Target table name (defaults to source table; supports `schema.table`)"
        ),
        ArgDiffDataKeyHelp => (
            "显式指定对比键列（可重复或逗号分隔，默认使用主键）",
            "明確指定比對鍵欄位（可重複或逗號分隔，預設使用主鍵）",
            "Explicit key columns (repeatable or comma-separated; defaults to primary key)"
        ),
        ArgDiffDataIncludeDeletesHelp => (
            "为仅目标库存在的行生成 DELETE 同步语句（默认关闭）",
            "為僅存在於目標庫的資料列產生 DELETE 同步陳述式（預設關閉）",
            "Include DELETE statements for target-only rows in sync script (off by default)"
        ),
        ArgDiffDataMaxRowsHelp => (
            "单侧最多对比的行数上限",
            "單側最多比對的資料列數上限",
            "Maximum rows to compare per side"
        ),
        ArgDiffDataScriptHelp => (
            "在输出中附带生成的同步 SQL 脚本",
            "在輸出中附帶產生的同步 SQL 指令碼",
            "Include generated sync SQL script in output"
        ),
        ArgSnapshotConnPosHelp => (
            "连接名称或数字 ID（若已提供 --connection 则可省略）",
            "連線名稱或數字 ID（若已提供 --connection 則可省略）",
            "Connection name or numeric ID (optional if --connection is given)"
        ),
        ArgSnapshotConnFlagHelp => (
            "连接名称或数字 ID",
            "連線名稱或數字 ID",
            "Connection name or numeric ID"
        ),
        ArgSnapshotSchemaHelp => (
            "目标 Schema / 命名空间（留空表示默认命名空间）",
            "目標 Schema / 命名空間（留空表示預設命名空間）",
            "Target schema / namespace (defaults to connection default)"
        ),
        ArgSnapshotLabelHelp => (
            "快照备注标签（例如发布版本号或 Git SHA）",
            "快照備註標籤（例如發佈版本號或 Git SHA）",
            "Optional snapshot label (e.g. release tag or Git SHA)"
        ),
        ArgSnapshotLimitHelp => (
            "最多返回的快照条数（上限 200）",
            "最多回傳的快照筆數（上限 200）",
            "Maximum number of snapshots to list (max 200)"
        ),
        ArgSnapshotIdHelp => (
            "基线快照 ID（若提供 --connection 则自动取该连接最新快照）",
            "基準快照 ID（若提供 --connection 則自動取該連線最新快照）",
            "Baseline snapshot ID (optional when --connection is used to check latest snapshot)"
        ),
        ArgSnapshotTargetIdHelp => (
            "与指定目标快照 ID 对比而非当前实时结构",
            "與指定目標快照 ID 比對而非目前即時結構",
            "Compare against a target snapshot ID instead of live schema"
        ),
        ArgSqlFmtSqlPosHelp => (
            "内联 SQL 文本（也可使用 -c/--sql、-f/--file 或 stdin）",
            "內嵌 SQL 文字（也可使用 -c/--sql、-f/--file 或 stdin）",
            "Inline SQL text (alternative to -c/--sql, -f/--file, or stdin)"
        ),
        ArgSqlFmtSqlFlagHelp => (
            "内联 SQL 文本",
            "內嵌 SQL 文字",
            "Inline SQL statement"
        ),
        ArgSqlFmtFileHelp => (
            "待格式化的 SQL 文件路径",
            "待格式化的 SQL 檔案路徑",
            "Path to SQL file to format or check"
        ),
        ArgSqlFmtDialectHelp => (
            "SQL 方言（如 postgresql、mysql、sqlite、oracle、sqlserver、clickhouse 等）",
            "SQL 方言（如 postgresql、mysql、sqlite、oracle、sqlserver、clickhouse 等）",
            "SQL dialect (postgresql, mysql, mariadb, sqlite, sqlserver, oracle, dm, clickhouse, h2, ...)"
        ),
        ArgSqlFmtConnHelp => (
            "从指定连接自动推断 SQL 方言",
            "從指定連線自動推斷 SQL 方言",
            "Infer SQL dialect from a saved connection"
        ),
        ArgSqlFmtStyleHelp => (
            "排版风格：standard | river | compact",
            "排版風格：standard | river | compact",
            "Formatting style: standard | river | compact"
        ),
        ArgSqlFmtIndentHelp => (
            "缩进方式：spaces2 | spaces4 | tab",
            "縮排方式：spaces2 | spaces4 | tab",
            "Indentation unit: spaces2 | spaces4 | tab"
        ),
        ArgSqlFmtKeywordCaseHelp => (
            "关键字大小写：upper | lower | preserve",
            "關鍵字大小寫：upper | lower | preserve",
            "Keyword casing: upper | lower | preserve"
        ),
        ArgSqlFmtCommaHelp => (
            "多行列表逗号位置：trailing | leading",
            "多行清單逗號位置：trailing | leading",
            "Comma position in multiline lists: trailing | leading"
        ),
        ArgSqlFmtCheckHelp => (
            "仅检查是否已符合格式规范，不一致时输出差异并以退出码 4 结束（绝不修改文件）",
            "僅檢查是否已符合格式規範，不一致時輸出差異並以結束代碼 4 結束（絕不修改檔案）",
            "Check formatting without modifying files; exit with code 4 if formatting differs"
        ),
        ArgCompletionsShellHelp => (
            "目标 Shell 类型：bash | zsh | fish | powershell",
            "目標 Shell 類型：bash | zsh | fish | powershell",
            "Target shell: bash | zsh | fish | powershell"
        ),

        // ── HTTP client & error mapping (`client.rs`) ──────────────────────
        RedirectTooMany => (
            "重定向次数过多",
            "重新導向次數過多",
            "too many redirects"
        ),
        RedirectCrossOriginRejected => (
            "已拒绝跨源重定向",
            "已拒絕跨來源重新導向",
            "cross-origin redirect rejected"
        ),
        TlsCertRequired => (
            "使用 mTLS 私钥（--key）时必须同时提供匹配的客户端证书（--cert）。",
            "使用 mTLS 私鑰（--key）時必須同時提供相符的用戶端憑證（--cert）。",
            "mTLS private key (--key) requires a matching client certificate (--cert)."
        ),
        WarnServerAuthDisabled => (
            "警告：服务端鉴权已禁用，任何具有网络访问权限的客户端都将拥有完整权限。",
            "警告：伺服器驗證已停用，任何具備網路存取權限的用戶端都將擁有完整權限。",
            "Warning: server authentication is DISABLED; anyone with network access has full privileges."
        ),
        InvalidBasicAuthUsername => (
            "Basic Auth 用户名不能包含 ':' 或控制字符。",
            "Basic Auth 使用者名稱不能包含 ':' 或控制字元。",
            "Basic Auth username must not contain ':' or control characters."
        ),
        InvalidTokenHeaderChars => (
            "个人访问令牌（PAT）包含非法 HTTP 请求头字符（如换行或控制字符）。",
            "個人存取權杖（PAT）包含無效的 HTTP 標頭字元（如換行或控制字元）。",
            "Personal Access Token contains invalid HTTP header characters (such as newlines or control characters)."
        ),
        ServerUrlEmbeddedCredentials => (
            "服务端 URL 不允许内嵌用户名或密码，请改用 --basic-user 与 --basic-pass-env 或自定义请求头配置网关凭据。",
            "伺服器 URL 不允許內嵌使用者名稱或密碼，請改用 --basic-user 與 --basic-pass-env 或自訂標頭設定閘道憑證。",
            "Server URL must not contain embedded credentials; configure gateway auth with --basic-user and --basic-pass-env or custom headers instead."
        ),
        ConflictingTokenInput => (
            "不能同时指定 --token 和 --token-stdin。",
            "不能同時指定 --token 與 --token-stdin。",
            "Cannot specify both --token and --token-stdin."
        ),
        ProfileUrlChangedCredentialsCleared => (
            "提示：目标服务端 URL 已变更，已清空该配置原有的令牌、自定义请求头与 Basic Auth 凭据（如需继续使用请显式重新配置）。",
            "提示：目標伺服器 URL 已變更，已清空該設定檔原有的權杖、自訂標頭與 Basic Auth 憑證（如需繼續使用請明確重新設定）。",
            "Note: target server URL changed; cleared previous token, custom headers, and Basic Auth credentials (re-specify them explicitly if needed)."
        ),
        InvalidMaxRows => (
            "--max-rows 必须为大于 0 的正整数。",
            "--max-rows 必須為大於 0 的正整數。",
            "--max-rows must be a positive integer greater than 0."
        ),
        ReplConfirmUnscopedPrompt => (
            "确认执行无 WHERE 条件变更？输入 yes 继续 [yes/N]: ",
            "確認執行無 WHERE 條件變更？輸入 yes 繼續 [yes/N]: ",
            "Proceed with unscoped mutation? Type yes to continue [yes/N]: "
        ),
        ReplConfirmUnscopedNonInteractive => (
            "非交互式 REPL 无法确认无 WHERE 条件变更。请在交互式终端中运行 REPL，或改用 `zql sql exec --confirm-unscoped`。",
            "非互動式 REPL 無法確認無 WHERE 條件變更。請在互動式終端機中執行 REPL，或改用 `zql sql exec --confirm-unscoped`。",
            "Cannot confirm unscoped mutation in non-interactive REPL. Run REPL in an interactive terminal, or use `zql sql exec --confirm-unscoped`."
        ),
        ReplConfirmationCancelled => (
            "已取消确认，未执行该操作。",
            "已取消確認，未執行該操作。",
            "Confirmation cancelled; operation was not executed."
        ),
        ConflictingAuthHeaders => (
            "当前配置同时设置了 Basic Auth 与个人访问令牌（PAT），两者会在 HTTP Authorization 请求头上冲突。请移除其中一项（`zql profile set <name> --clear-basic-auth` 或 `zql logout`），或改用自定义请求头（`--header`）传递网关凭据。",
            "目前設定檔同時設定了 Basic Auth 與個人存取權杖（PAT），兩者會在 HTTP Authorization 標頭上衝突。請移除其中一項（`zql profile set <name> --clear-basic-auth` 或 `zql logout`），或改用自訂標頭（`--header`）傳遞閘道憑證。",
            "Profile configures both Basic Auth and a Personal Access Token, which conflict on the HTTP Authorization header. Remove one (`zql profile set <name> --clear-basic-auth` or `zql logout`), or pass gateway credentials via a custom header (`--header`)."
        ),
        CannotReachLocalDesktop => (
            "无法连接到本地 ZQL 桌面端实例，请确认 ZQL 桌面端正在运行。",
            "無法連線至本機 ZQL 桌面版執行個體，請確認 ZQL 桌面版正在執行。",
            "Cannot reach local ZQL Desktop instance; make sure ZQL Desktop is running."
        ),
        HintConfirmUnscoped => (
            "如需继续执行，请添加 --confirm-unscoped 参数后重试。",
            "如需繼續執行，請加上 --confirm-unscoped 參數後重試。",
            "Re-run with --confirm-unscoped to proceed."
        ),
        HintScriptDelimiter => (
            "请使用 --delimiter 指定脚本分隔符。",
            "請使用 --delimiter 指定指令碼分隔符號。",
            "Specify the script delimiter with --delimiter."
        ),
        HintLargeScript => (
            "请改用 `zql sql script submit` 后台执行，或添加 --allow-large-script 同步执行。",
            "請改用 `zql sql script submit` 背景執行，或加上 --allow-large-script 同步執行。",
            "Use `zql sql script submit` or pass --allow-large-script for synchronous execution."
        ),
        HintSqlExportTarget => (
            "导出 SQL 查询时请通过 --target-table <table> 指定目标表名。",
            "匯出 SQL 查詢時請透過 --target-table <table> 指定目標資料表名稱。",
            "Specify --target-table <table> for SQL query exports."
        ),

        // ── Instance & profile config (`config/instance.rs`, `profiles.rs`) ─
        ConflictingTarget => (
            "不能同时指定 --profile 和 --server。",
            "不能同時指定 --profile 與 --server。",
            "Cannot specify both --profile and --server."
        ),
        TokenServerMismatch => (
            "--server 与 ZQL_SERVER 不一致；请配置独立 Profile，或先使 ZQL_SERVER 与目标一致后再使用 ZQL_TOKEN。",
            "--server 與 ZQL_SERVER 不一致；請設定獨立設定檔，或先使 ZQL_SERVER 與目標一致後再使用 ZQL_TOKEN。",
            "--server does not match ZQL_SERVER; configure a dedicated profile or align ZQL_SERVER before using ZQL_TOKEN."
        ),
        TokenWithoutServer => (
            "设置了 ZQL_TOKEN 但未指定 ZQL_SERVER 或 --server。请显式指定目标服务端以防止令牌泄露。",
            "設定了 ZQL_TOKEN 但未指定 ZQL_SERVER 或 --server。請明確指定目標伺服器以防止權杖外洩。",
            "ZQL_TOKEN is set without ZQL_SERVER or --server. Specify the target server explicitly to prevent leaking tokens."
        ),
        DesktopNotRunning => (
            "未发现运行中的本地 ZQL 桌面端实例。请先启动 ZQL 桌面端，或运行 `zql login --server <url>`。",
            "找不到執行中的本機 ZQL 桌面版執行個體。請先啟動 ZQL 桌面版，或執行 `zql login --server <url>`。",
            "No running ZQL Desktop instance found. Start ZQL Desktop or run `zql login --server <url>`."
        ),

        // ── Common command errors (`commands/mod.rs`) ──────────────────────
        ConflictingConnection => (
            "请仅通过位置参数 <conn> 或 --connection <conn> 指定连接，不可同时传入。",
            "請僅透過位置參數 <conn> 或 --connection <conn> 指定連線，不可同時傳入。",
            "Specify either positional <conn> or --connection <conn>, not both."
        ),
        EmptyConnectionRef => (
            "连接名称或 ID 不能为空。",
            "連線名稱或 ID 不能為空。",
            "Connection name or ID cannot be empty."
        ),
        MissingConnectionArg => (
            "缺少连接名称或 ID（请传入 <conn> 或 --connection <conn>）。",
            "缺少連線名稱或 ID（請傳入 <conn> 或 --connection <conn>）。",
            "Missing connection name or ID (pass <conn> or --connection <conn>)."
        ),
        SpecifyConnectionRef => (
            "请指定连接名称或数字 ID。",
            "請指定連線名稱或數字 ID。",
            "Specify a connection name or numeric ID."
        ),
        ConflictingSqlInput => (
            "不能同时指定 -c/--sql 和 -f/--file。",
            "不能同時指定 -c/--sql 與 -f/--file。",
            "Cannot specify both -c/--sql and -f/--file."
        ),
        EmptySql => (
            "SQL 语句不能为空。",
            "SQL 陳述式不能為空。",
            "SQL statement cannot be empty."
        ),
        MissingSqlInput => (
            "请通过 -c/--sql <SQL>、-f/--file <FILE> 或管道标准输入提供 SQL。",
            "請透過 -c/--sql <SQL>、-f/--file <FILE> 或管線標準輸入提供 SQL。",
            "Provide SQL via -c/--sql <SQL>, -f/--file <FILE>, or piped stdin."
        ),

        // ── API command (`commands/api.rs`) ────────────────────────────────
        ConflictingApiBody => (
            "不能同时指定 --data 和 -f/--field。",
            "不能同時指定 --data 與 -f/--field。",
            "Cannot specify both --data and -f/--field."
        ),

        // ── Auth & profiles (`commands/auth.rs`) ───────────────────────────
        MissingServerOnLogin => (
            "登录时请通过 --server <url> 指定服务端地址。",
            "登入時請透過 --server <url> 指定伺服器位址。",
            "Specify --server <url> when logging in."
        ),
        EmptyToken => (
            "个人访问令牌（PAT）不能为空。",
            "個人存取權杖（PAT）不能為空。",
            "Personal Access Token cannot be empty."
        ),
        InvalidTokenFormat => (
            "个人访问令牌（PAT）必须以 'zql_pat_' 开头。",
            "個人存取權杖（PAT）必須以 'zql_pat_' 開頭。",
            "Personal Access Token must start with 'zql_pat_'."
        ),
        InvalidAccessToken => (
            "个人访问令牌无效、已过期或已被吊销。",
            "個人存取權杖無效、已過期或已被撤銷。",
            "Personal Access Token is invalid, expired, or revoked."
        ),
        PromptPasteToken => (
            "请粘贴个人访问令牌（zql_pat_*）：",
            "請貼上個人存取權杖（zql_pat_*）：",
            "Paste Personal Access Token (zql_pat_*): "
        ),
        NoActiveProfileToLogout => (
            "当前没有可退出的活动配置。",
            "目前沒有可登出的活動設定檔。",
            "No active profile to log out from."
        ),
        NoSavedProfiles => (
            "暂无已保存的配置（默认使用本地 ZQL 桌面端自动发现）。",
            "尚無已儲存的設定檔（預設使用本機 ZQL 桌面版自動探索）。",
            "No saved profiles (defaulting to local ZQL Desktop auto-discovery)."
        ),
        SwitchedToLocalDesktop => (
            "已将活动目标切回本地 ZQL 桌面端自动发现。",
            "已將活動目標切回本機 ZQL 桌面版自動探索。",
            "Switched active target back to local ZQL Desktop discovery."
        ),
        InvalidBasicAuthPair => (
            "--basic-user 与 --basic-pass-env 必须同时提供。",
            "--basic-user 與 --basic-pass-env 必須同時提供。",
            "Both --basic-user and --basic-pass-env must be provided together."
        ),
        AuthDisabledLabel => ("已禁用", "已停用", "disabled"),
        AuthPatSavedLabel => ("已保存 PAT", "已儲存 PAT", "PAT saved"),
        AuthNoTokenLabel => ("无令牌", "無權杖", "no token"),

        // ── Status (`commands/status.rs`) ──────────────────────────────────
        ConfiguredPatAuthFailed => (
            "已配置的个人访问令牌鉴权失败。",
            "已設定的個人存取權杖驗證失敗。",
            "Configured Personal Access Token failed authentication."
        ),
        NotAuthenticated => ("未认证", "未驗證", "not authenticated"),
        ScopeNone => ("无", "無", "none"),

        // ── Connection commands (`commands/conn.rs`) ───────────────────────
        ModeReadonly => ("只读", "唯讀", "readonly"),
        ModeReadwrite => ("读写", "讀寫", "readwrite"),
        ConnTestSucceeded => ("连接成功", "連線成功", "Connection succeeded"),
        ConnTestFailed => ("连接失败", "連線失敗", "Connection failed"),
        ConnTestFailedErr => ("连接测试失败。", "連線測試失敗。", "Connection test failed."),
        ConnTestStepFallback => ("步骤", "步驟", "step"),

        // ── Export command (`commands/export.rs`) ──────────────────────────
        ConflictingExportSource => (
            "不能同时指定 --table 和 SQL 输入（-c/--sql 或 -f/--file）。",
            "不能同時指定 --table 與 SQL 輸入（-c/--sql 或 -f/--file）。",
            "Cannot specify both --table and SQL input (-c/--sql or -f/--file)."
        ),
        InvalidExportTarget => (
            "--target-table 仅适用于 SQL 查询导出，且需为 1 至 3 段点分标识符。",
            "--target-table 僅適用於 SQL 查詢匯出，且須為 1 至 3 段以點分隔的識別字。",
            "--target-table is only valid for SQL query exports with 1 to 3 dot-separated identifier parts."
        ),
        WarnExportTruncated => (
            "警告：导出已达到服务端行数上限，结果已截断。",
            "警告：匯出已達到伺服器列數上限，結果已截斷。",
            "Warning: export reached server row limit and was truncated."
        ),

        // ── Metadata commands (`commands/meta.rs`) ─────────────────────────
        MetaIndexesHeading => ("索引：", "索引：", "Indexes:"),

        // ── SQL commands (`commands/sql.rs`) ───────────────────────────────
        InterruptedByCtrlC => (
            "操作已被 Ctrl-C 中断，已向服务端发送取消请求。",
            "操作已被 Ctrl-C 中斷，已向伺服器傳送取消請求。",
            "Operation interrupted by Ctrl-C; cancel request sent to server."
        ),
        SqlFileRequiredForFlags => (
            "--delimiter 与 --allow-large-script 必须配合 -f/--file 使用。",
            "--delimiter 與 --allow-large-script 必須搭配 -f/--file 使用。",
            "--delimiter and --allow-large-script require -f/--file."
        ),
        TxManualHintCli => (
            "手动事务请使用 `zql sql tx begin`、`zql sql tx exec` 和 `zql sql tx commit|rollback`。",
            "手動交易請使用 `zql sql tx begin`、`zql sql tx exec` 與 `zql sql tx commit|rollback`。",
            "Use `zql sql tx begin`, `zql sql tx exec`, and `zql sql tx commit|rollback` for manual transactions."
        ),
        TxManualHintRepl => (
            "交互式事务请使用 `\\tx begin|commit|rollback`。",
            "互動式交易請使用 `\\tx begin|commit|rollback`。",
            "Use `\\tx begin|commit|rollback` for interactive transactions."
        ),
        NoActiveTransaction => (
            "当前没有活动事务。",
            "目前沒有活動交易。",
            "No active transaction."
        ),
        NoActiveTransactionToCommit => (
            "当前没有可提交的活动事务。",
            "目前沒有可提交的活動交易。",
            "No active transaction to commit."
        ),
        NoActiveTransactionToRollback => (
            "当前没有可回滚的活动事务。",
            "目前沒有可回滾的活動交易。",
            "No active transaction to roll back."
        ),
        ScriptModeRequiredForEof => (
            "--end-of-file 必须配合 --tx-mode script 使用。",
            "--end-of-file 必須搭配 --tx-mode script 使用。",
            "--end-of-file requires --tx-mode script."
        ),
        SqlInsightsHeading => ("执行计划建议：", "執行計畫建議：", "Insights:"),
        WarnQueryTruncated => (
            "警告：查询结果已被截断。",
            "警告：查詢結果已被截斷。",
            "Warning: query result was truncated."
        ),
        UnknownError => ("未知错误", "未知錯誤", "unknown error"),

        // ── REPL (`repl.rs`) ───────────────────────────────────────────────
        ReplBannerHint => (
            "输入 \\help 查看命令，SQL 语句以 ';' 结尾，输入 \\q 退出。",
            "輸入 \\help 檢視命令，SQL 陳述式以 ';' 結尾，輸入 \\q 離開。",
            "Type \\help for commands, end SQL statements with ';', \\q to exit."
        ),
        ReplDesktopLabel => ("桌面端", "桌面版", "Desktop"),
        ReplBufferCleared => ("^C（已清空缓冲区）", "^C（已清空緩衝區）", "^C (buffer cleared)"),
        ReplHelpHeading => ("交互式 REPL 命令：", "互動式 REPL 命令：", "Interactive REPL commands:"),
        ReplHelpConn => ("管理当前活动连接", "管理目前活動連線", "Manage active connection"),
        ReplHelpSchema => (
            "查看、列出、设置或清除当前 Schema",
            "檢視、列出、設定或清除目前 Schema",
            "Show, list, set, or clear active schema"
        ),
        ReplHelpTables => ("列出表与数据库对象", "列出資料表與資料庫物件", "List tables/objects"),
        ReplHelpDescribe => ("查看表或视图结构", "檢視資料表或檢視表結構", "Describe table/view structure"),
        ReplHelpDdl => ("查看对象 DDL", "檢視物件 DDL", "Show object DDL"),
        ReplHelpSearch => ("检索数据库对象", "搜尋資料庫物件", "Search database objects"),
        ReplHelpFormat => ("查看或设置输出格式", "檢視或設定輸出格式", "Get or set output format"),
        ReplHelpTx => ("管理交互式事务", "管理互動式交易", "Manage interactive transaction"),
        ReplHelpStatus => ("查看实例与身份状态", "檢視執行個體與身分狀態", "Show instance & identity status"),
        ReplHelpSql => ("执行显式 SQL 子命令", "執行明確的 SQL 子命令", "Run explicit SQL subcommand"),
        ReplHelpMultiline => ("以 ';' 结尾的多行 SQL 语句", "以 ';' 結尾的多行 SQL 陳述式", "Multi-line SQL terminated with ';'"),
        ReplHelpQuit => ("退出 REPL", "離開 REPL", "Quit REPL"),
        ReplUsageConnUse => (
            "用法：\\conn use <name|id>",
            "用法：\\conn use <name|id>",
            "Usage: \\conn use <name|id>"
        ),
        ReplUsageDescribe => (
            "用法：\\describe <object>",
            "用法：\\describe <object>",
            "Usage: \\describe <object>"
        ),
        ReplUsageDdl => (
            "用法：\\ddl <object>",
            "用法：\\ddl <object>",
            "Usage: \\ddl <object>"
        ),
        ReplUsageSearch => (
            "用法：\\search <keyword>",
            "用法：\\search <keyword>",
            "Usage: \\search <keyword>"
        ),
        ReplUsageMetaDescribe => (
            "用法：meta describe <object>",
            "用法：meta describe <object>",
            "Usage: meta describe <object>"
        ),
        ReplUsageMetaDdl => (
            "用法：meta ddl <object>",
            "用法：meta ddl <object>",
            "Usage: meta ddl <object>"
        ),
        ReplUsageMetaSearch => (
            "用法：meta search <keyword>",
            "用法：meta search <keyword>",
            "Usage: meta search <keyword>"
        ),
        ReplSchemaDefault => (
            "当前 Schema：（默认）",
            "目前 Schema：（預設）",
            "Active schema: (default)"
        ),
        ReplSchemaCleared => (
            "已清除当前 Schema。",
            "已清除目前 Schema。",
            "Cleared active schema."
        ),
        ReplNoConnSelected => (
            "尚未选择连接，请先运行 `\\conn use <name|id>`。",
            "尚未選取連線，請先執行 `\\conn use <name|id>`。",
            "No connection selected. Run `\\conn use <name|id>` first."
        ),

        // ── Human-facing Table headers & key-value labels ──────────────────
        ColActive => ("当前", "目前", "Active"),
        ColName => ("名称", "名稱", "Name"),
        ColUrl => ("URL", "URL", "URL"),
        ColAuth => ("鉴权", "驗證", "Auth"),
        ColId => ("ID", "ID", "ID"),
        ColType => ("类型", "類型", "Type"),
        ColEnv => ("环境", "環境", "Env"),
        ColMode => ("模式", "模式", "Mode"),
        ColJdbcUrl => ("JDBC URL", "JDBC URL", "JDBC URL"),
        ColReadonly => ("只读", "唯讀", "Readonly"),
        ColServer => ("服务端", "伺服器", "Server"),
        ColDatabase => ("数据库", "資料庫", "Database"),
        ColCurrentSchema => ("当前 Schema", "目前 Schema", "Current Schema"),
        ColDbUser => ("数据库用户", "資料庫使用者", "DB User"),
        ColTarget => ("目标", "目標", "Target"),
        ColVersion => ("版本", "版本", "Version"),
        ColUser => ("用户", "使用者", "User"),
        ColToken => ("令牌", "權杖", "Token"),
        ColScope => ("范围", "範圍", "Scope"),
        ColNamespace => ("命名空间", "命名空間", "Namespace"),
        ColCurrent => ("当前", "目前", "Current"),
        ColSchema => ("Schema", "Schema", "Schema"),
        ColRemarks => ("备注", "備註", "Remarks"),
        ColColumn => ("列", "欄位", "Column"),
        ColNullable => ("可空", "可為空", "Nullable"),
        ColKey => ("键", "鍵", "Key"),
        ColDefault => ("默认值", "預設值", "Default"),
        ColObject => ("对象", "物件", "Object"),
        ColMatchedColumn => ("匹配列", "相符欄位", "Matched Column"),
        ColTxId => ("事务 ID", "交易 ID", "Transaction ID"),
        ColConnectionId => ("连接 ID", "連線 ID", "Connection ID"),
        ColStartedAt => ("开始时间", "開始時間", "Started At"),
        ColLastUsedAt => ("最后使用", "最後使用", "Last Used At"),
        ColStatementCount => ("语句数", "陳述式數", "Statements"),
        ColIdleTimeoutSeconds => ("空闲超时（秒）", "閒置逾時（秒）", "Idle Timeout (s)"),
        ColStatus => ("状态", "狀態", "Status"),
        ColPhase => ("阶段", "階段", "Phase"),
        ColStatementTotal => ("总语句数", "總陳述式數", "Total Statements"),
        ColStatementCurrent => ("当前语句", "目前陳述式", "Current Statement"),
        ColSuccessCount => ("成功数", "成功數", "Succeeded"),
        ColFailedCount => ("失败数", "失敗數", "Failed"),
        ColUnexecutedCount => ("未执行数", "未執行數", "Unexecuted"),
        ColMessage => ("消息", "訊息", "Message"),
        ColField => ("字段", "欄位", "Field"),
        ColValue => ("值", "值", "Value"),
        ColTable => ("表", "資料表", "Table"),
        ColColumnChanges => ("列变更", "欄位變更", "Column Changes"),
        ColIndexChanges => ("索引变更", "索引變更", "Index Changes"),
        ColKeyValues => ("主键值", "主鍵值", "Key"),
        ColChange => ("变更类型", "變更類型", "Change"),
        ColColumns => ("涉及列", "涉及欄位", "Columns"),
        ColSourceValues => ("源值", "來源值", "Source"),
        ColTargetValues => ("目标值", "目標值", "Target"),
        ColLabel => ("标签", "標籤", "Label"),
        ColTables => ("表数", "資料表數", "Tables"),
        ColChecksum => ("校验和", "雜湊碼", "Checksum"),
        ColCapturedAt => ("采集时间", "擷取時間", "Captured At"),
        ColCapturedBy => ("采集者", "擷取者", "Captured By"),
        ColLastSeenAt => ("最近出现", "最近出現", "Last Seen At"),
        ColChanged => ("是否变更", "是否變更", "Changed"),
        ColSource => ("来源", "來源", "Source"),
        ColFormatted => ("已格式化", "已格式化", "Formatted"),

        // ── Diff / Snapshot / SQL Format domain labels & errors ────────────
        LabelAdded => ("新增", "新增", "Added"),
        LabelRemoved => ("删除", "移除", "Removed"),
        LabelModified => ("修改", "修改", "Modified"),
        LabelIdentical => ("一致", "一致", "Identical"),
        LabelOnlyInSource => ("仅源库", "僅來源", "Only in Source"),
        LabelOnlyInTarget => ("仅目标库", "僅目標", "Only in Target"),
        LabelDifferent => ("存在差异", "存在差異", "Different"),
        LabelDriftDetected => ("检测到漂移", "偵測到漂移", "Drift detected"),
        LabelNoDrift => ("无漂移", "無漂移", "No drift"),
        LabelMigrationDdl => ("迁移 DDL", "遷移 DDL", "Migration DDL"),
        LabelSyncScript => ("同步 SQL 脚本", "同步 SQL 指令碼", "Sync SQL Script"),
        LabelWarnings => ("警告", "警告", "Warnings"),
        LabelAuditEvents => ("相关审计事件", "相關稽核事件", "Related Audit Events"),
        LabelLiveSchema => ("当前实时结构", "目前即時結構", "Live Schema"),
        LabelYes => ("是", "是", "yes"),
        LabelNo => ("否", "否", "no"),
        LabelUnchanged => ("未变化（已去重）", "未變更（已去重）", "unchanged (deduplicated)"),
        LabelNewSnapshot => ("新快照", "新快照", "new snapshot"),
        LabelSqlFmtCheckPassed => (
            "SQL 格式检查通过（已符合格式规范）。",
            "SQL 格式檢查通過（已符合格式規範）。",
            "SQL formatting check passed (already formatted)."
        ),
        LabelSqlFmtCheckFailedHeading => (
            "SQL 格式检查未通过",
            "SQL 格式檢查未通過",
            "SQL formatting check failed"
        ),
        LabelNoSchemaDiff => (
            "未检测到结构差异。",
            "未偵測到結構差異。",
            "No schema differences detected."
        ),
        LabelNoDataDiff => (
            "未检测到数据差异。",
            "未偵測到資料差異。",
            "No data differences detected."
        ),
        LabelNoSnapshots => (
            "暂无已保存的结构快照。",
            "尚無已儲存的結構快照。",
            "No schema snapshots found."
        ),
        WarnDataDiffTruncated => (
            "警告：数据对比结果已达到服务端上限并截断。",
            "警告：資料比對結果已達到伺服器上限並截斷。",
            "Warning: data diff results reached server limit and were truncated."
        ),
        InvalidLimit => (
            "--limit 必须为大于 0 的正整数。",
            "--limit 必須為大於 0 的正整數。",
            "--limit must be a positive integer greater than 0."
        ),
        ConflictingDialect => (
            "不能同时指定 --dialect 和 --connection。",
            "不能同時指定 --dialect 與 --connection。",
            "Cannot specify both --dialect and --connection."
        ),
        ConflictingSnapshotTarget => (
            "请仅传入位置参数 <id> 或 --connection <conn>，不可同时指定。",
            "請僅傳入位置參數 <id> 或 --connection <conn>，不可同時指定。",
            "Specify either positional <id> or --connection <conn>, not both."
        ),
        MissingSnapshotTarget => (
            "缺少基线目标：请传入快照 <id> 或指定 --connection <conn>。",
            "缺少基準目標：請傳入快照 <id> 或指定 --connection <conn>。",
            "Missing baseline target: pass snapshot <id> or specify --connection <conn>."
        ),
        ConflictingSqlFmtInput => (
            "请仅通过位置参数 <SQL>、-c/--sql 或 -f/--file 之一提供 SQL，不可同时指定。",
            "請僅透過位置參數 <SQL>、-c/--sql 或 -f/--file 之一提供 SQL，不可同時指定。",
            "Specify SQL via only one of positional <SQL>, -c/--sql, or -f/--file."
        ),
    }
}

// ── Locale resolution (`--lang` -> `ZQL_LANG` -> `sys_locale::get_locales()`) ─

/// Detect the OS system locale via `sys-locale`, falling back to [`Locale::En`]
/// when neither Chinese nor English is present.
pub fn detect_system_locale() -> Locale {
    Locale::resolve_system_tags(sys_locale::get_locales())
}

/// Resolve the active CLI [`Locale`] using the real host OS locale list:
/// `--lang` -> `ZQL_LANG` -> `sys_locale::get_locales()` (default `Locale::En`).
pub fn resolve_cli_locale(
    lang_flag: Option<&str>,
    env: &HashMap<String, String>,
) -> CliResult<Locale> {
    resolve_cli_locale_with(lang_flag, env, sys_locale::get_locales())
}

/// Testable core of [`resolve_cli_locale`] accepting injected OS locale tags.
///
/// Priority:
/// 1. Explicit `--lang <LANG>` flag (`zh-CN` / `zh-TW` / `en` / `system` / BCP-47 aliases).
///    An invalid `--lang` returns `INVALID_LOCALE` (`ExitCode::UsageError`).
/// 2. Non-empty `ZQL_LANG` environment variable (same accepted values).
///    An invalid non-empty `ZQL_LANG` returns `INVALID_LOCALE` (`ExitCode::UsageError`).
/// 3. `system_tags` resolved via [`Locale::resolve_system_tags`] (non-zh/en falls back to `en`).
pub fn resolve_cli_locale_with<I, S>(
    lang_flag: Option<&str>,
    env: &HashMap<String, String>,
    system_tags: I,
) -> CliResult<Locale>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let tags: Vec<String> = system_tags
        .into_iter()
        .map(|s| s.as_ref().to_string())
        .collect();
    let system_locale = Locale::resolve_system_tags(&tags);

    if let Some(raw) = lang_flag {
        let err_locale = scoped_locale().unwrap_or_else(|| {
            env.get("ZQL_LANG")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .and_then(|v| parse_lang_token(v, system_locale))
                .unwrap_or(system_locale)
        });
        return parse_explicit_locale(raw, system_locale, err_locale);
    }

    if let Some(raw) = env
        .get("ZQL_LANG")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let err_locale = scoped_locale().unwrap_or(system_locale);
        return parse_explicit_locale(raw, system_locale, err_locale);
    }

    Ok(system_locale)
}

/// Best-effort pre-scan of raw CLI args before `clap` parses them so `--help` and usage
/// messages render in the requested language without failing early on invalid values.
pub fn prescan_locale_for_clap<I, S>(
    raw_args: &[OsString],
    env: &HashMap<String, String>,
    system_tags: I,
) -> Locale
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let system_locale = Locale::resolve_system_tags(system_tags);
    let mut flag_val: Option<String> = None;
    let mut i = 1; // skip binary name
    while i < raw_args.len() {
        let arg = raw_args[i].to_string_lossy();
        if arg == "--" {
            break;
        }
        if arg == "--lang" {
            if let Some(next) = raw_args.get(i + 1) {
                flag_val = Some(next.to_string_lossy().into_owned());
                i += 2;
                continue;
            }
        } else if let Some(rest) = arg.strip_prefix("--lang=") {
            flag_val = Some(rest.to_string());
        }
        i += 1;
    }

    if let Some(raw) = flag_val.as_deref()
        && let Some(loc) = parse_lang_token(raw, system_locale)
    {
        return loc;
    }

    if let Some(raw) = env
        .get("ZQL_LANG")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        && let Some(loc) = parse_lang_token(raw, system_locale)
    {
        return loc;
    }

    system_locale
}

fn parse_lang_token(raw: &str, system_locale: Locale) -> Option<Locale> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("system") || trimmed.eq_ignore_ascii_case("auto") {
        return Some(system_locale);
    }
    Locale::from_bcp47_tag(trimmed)
}

fn parse_explicit_locale(
    raw: &str,
    system_locale: Locale,
    err_locale: Locale,
) -> CliResult<Locale> {
    parse_lang_token(raw, system_locale)
        .ok_or_else(|| CliError::usage("INVALID_LOCALE", format_invalid_locale(raw, err_locale)))
}

// ── Shared hint concatenation helper ─────────────────────────────────────────

/// Append a localized CLI hint to a server error message without introducing awkward spacing
/// between CJK sentences.
pub fn append_hint(message: &str, hint: &str, locale: Locale) -> String {
    let trimmed = message.trim_end();
    if trimmed.is_empty() {
        return hint.to_string();
    }
    match locale {
        Locale::ZhCn | Locale::ZhTw => {
            if trimmed.ends_with(['。', '！', '？', '；']) {
                format!("{trimmed}{hint}")
            } else {
                format!("{trimmed} {hint}")
            }
        }
        Locale::En => format!("{trimmed} {hint}"),
    }
}

// ── Parameterized formatters ─────────────────────────────────────────────────

pub fn format_invalid_locale(raw: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("不支持的语言标识 '{raw}'（可选：zh-CN、zh-TW、en、system 或 BCP-47 别名）。")
        }
        Locale::ZhTw => {
            format!("不支援的語言代碼 '{raw}'（可選：zh-CN、zh-TW、en、system 或 BCP-47 別名）。")
        }
        Locale::En => format!(
            "Unsupported language '{raw}' (expected: zh-CN, zh-TW, en, system, or a BCP-47 alias)."
        ),
    }
}

pub fn format_invalid_output_format(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("不支持的输出格式 '{other}'（可选：table、json、ndjson、csv、markdown）。")
        }
        Locale::ZhTw => {
            format!("不支援的輸出格式 '{other}'（可選：table、json、ndjson、csv、markdown）。")
        }
        Locale::En => {
            format!(
                "Unsupported output format '{other}' (expected: table, json, ndjson, csv, markdown)."
            )
        }
    }
}

pub fn format_invalid_export_format(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("不支持的导出格式 '{other}'（可选：csv、json、sql、xml、markdown、xlsx）。")
        }
        Locale::ZhTw => {
            format!("不支援的匯出格式 '{other}'（可選：csv、json、sql、xml、markdown、xlsx）。")
        }
        Locale::En => format!(
            "Unsupported export format '{other}' (expected: csv, json, sql, xml, markdown, xlsx)."
        ),
    }
}

// ── Client & HTTP formatters ─────────────────────────────────────────────────

pub fn format_invalid_server_url(raw: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无效的服务端 URL：'{raw}'。"),
        Locale::ZhTw => format!("無效的伺服器 URL：'{raw}'。"),
        Locale::En => format!("Invalid server URL: '{raw}'."),
    }
}

pub fn format_server_url_scheme_required(raw: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("服务端 URL 必须使用 http:// 或 https:// 并包含有效主机名：'{raw}'。")
        }
        Locale::ZhTw => {
            format!("伺服器 URL 必須使用 http:// 或 https:// 並包含有效主機名稱：'{raw}'。")
        }
        Locale::En => {
            format!("Server URL must use http:// or https:// with a valid host: '{raw}'.")
        }
    }
}

pub fn format_tls_ca_read_failed(path: &str, err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("读取 CA 证书文件 '{path}' 失败：{err}"),
        Locale::ZhTw => format!("讀取 CA 憑證檔案 '{path}' 失敗：{err}"),
        Locale::En => format!("Failed to read CA file '{path}': {err}"),
    }
}

pub fn format_tls_ca_invalid(path: &str, err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无效的 PEM CA 证书 '{path}'：{err}"),
        Locale::ZhTw => format!("無效的 PEM CA 憑證 '{path}'：{err}"),
        Locale::En => format!("Invalid PEM CA certificate '{path}': {err}"),
    }
}

pub fn format_tls_cert_read_failed(path: &str, err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("读取客户端证书 '{path}' 失败：{err}"),
        Locale::ZhTw => format!("讀取用戶端憑證 '{path}' 失敗：{err}"),
        Locale::En => format!("Failed to read client cert '{path}': {err}"),
    }
}

pub fn format_tls_key_read_failed(path: &str, err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("读取客户端私钥 '{path}' 失败：{err}"),
        Locale::ZhTw => format!("讀取用戶端私鑰 '{path}' 失敗：{err}"),
        Locale::En => format!("Failed to read client key '{path}': {err}"),
    }
}

pub fn format_tls_identity_pair_invalid(err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无效的 mTLS 客户端证书或私钥：{err}"),
        Locale::ZhTw => format!("無效的 mTLS 用戶端憑證或私鑰：{err}"),
        Locale::En => format!("Invalid mTLS client certificate/key: {err}"),
    }
}

pub fn format_tls_identity_file_invalid(path: &str, err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无效的 mTLS 客户端身份文件 '{path}'：{err}"),
        Locale::ZhTw => format!("無效的 mTLS 用戶端身分檔案 '{path}'：{err}"),
        Locale::En => format!("Invalid mTLS client identity '{path}': {err}"),
    }
}

pub fn format_http_client_init_failed(err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("初始化 HTTP 客户端失败：{err}"),
        Locale::ZhTw => format!("初始化 HTTP 用戶端失敗：{err}"),
        Locale::En => format!("Failed to initialize HTTP client: {err}"),
    }
}

pub fn format_invalid_backend_url(url: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("目标 {url} 不是有效的 ZQL 服务端。"),
        Locale::ZhTw => format!("目標 {url} 不是有效的 ZQL 伺服器。"),
        Locale::En => format!("Target {url} is not a valid ZQL server."),
    }
}

pub fn format_unexpected_backend_product(url: &str, product: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("目标 {url} 返回了意外的产品标识 '{product}'。"),
        Locale::ZhTw => format!("目標 {url} 回傳了非預期的產品識別 '{product}'。"),
        Locale::En => format!("Target {url} returned unexpected product '{product}'."),
    }
}

pub fn format_endpoint_not_desktop(url: &str, mode: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("端点 {url} 不是 ZQL 桌面端（mode={mode}），请先启动 ZQL 桌面端。"),
        Locale::ZhTw => format!("端點 {url} 不是 ZQL 桌面版（mode={mode}），請先啟動 ZQL 桌面版。"),
        Locale::En => {
            format!("Endpoint {url} is not ZQL Desktop (mode={mode}). Start ZQL Desktop first.")
        }
    }
}

pub fn format_incompatible_api_version(
    expected_api: u32,
    server_version: &str,
    server_api: u32,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!(
            "CLI（api v{expected_api}）与服务端 {server_version}（api v{server_api}）不兼容。"
        ),
        Locale::ZhTw => format!(
            "CLI（api v{expected_api}）與伺服器 {server_version}（api v{server_api}）不相容。"
        ),
        Locale::En => format!(
            "CLI (api v{expected_api}) is incompatible with server {server_version} (api v{server_api})."
        ),
    }
}

pub fn format_warn_version_mismatch(cli_ver: &str, server_ver: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("警告：CLI 版本（{cli_ver}）与服务端版本（{server_ver}）不一致。"),
        Locale::ZhTw => format!("警告：CLI 版本（{cli_ver}）與伺服器版本（{server_ver}）不一致。"),
        Locale::En => {
            format!("Warning: CLI version ({cli_ver}) differs from server version ({server_ver}).")
        }
    }
}

pub fn format_warn_insecure_http_credentials(url: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "警告：正在通过未加密的 HTTP（{url}）向非回环主机发送凭据，敏感令牌可能在网络中明文暴露；请改用 HTTPS。"
        ),
        Locale::ZhTw => format!(
            "警告：正在透過未加密的 HTTP（{url}）向非迴路主機傳送憑證，敏感權杖可能在網路中明文暴露；請改用 HTTPS。"
        ),
        Locale::En => format!(
            "Warning: sending credentials over unencrypted HTTP to non-loopback host ({url}); credentials may be exposed in plaintext. Use HTTPS instead."
        ),
    }
}

pub fn format_invalid_server_json(status: u16, err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("服务端返回了无效的 JSON（HTTP {status}）：{err}"),
        Locale::ZhTw => format!("伺服器回傳了無效的 JSON（HTTP {status}）：{err}"),
        Locale::En => format!("Server returned invalid JSON (HTTP {status}): {err}"),
    }
}

pub fn format_invalid_header_name(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无效的请求头名称：'{name}'。"),
        Locale::ZhTw => format!("無效的標頭名稱：'{name}'。"),
        Locale::En => format!("Invalid header name: '{name}'."),
    }
}

pub fn format_invalid_header_value(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("请求头 '{name}' 的值无效。"),
        Locale::ZhTw => format!("標頭 '{name}' 的值無效。"),
        Locale::En => format!("Invalid header value for '{name}'."),
    }
}

pub fn format_missing_basic_auth_env(var_name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("Basic Auth 密码环境变量 '{var_name}' 未设置或为空。"),
        Locale::ZhTw => format!("Basic Auth 密碼環境變數 '{var_name}' 未設定或為空。"),
        Locale::En => {
            format!("Basic auth password environment variable '{var_name}' is not set or empty.")
        }
    }
}

pub fn format_failed_to_reach(url: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无法连接到 {url}。"),
        Locale::ZhTw => format!("無法連線至 {url}。"),
        Locale::En => format!("Failed to reach {url}."),
    }
}

pub fn format_api_path_leading_slash(api_path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("API 路径必须以 '/' 开头：'{api_path}'。"),
        Locale::ZhTw => format!("API 路徑必須以 '/' 開頭：'{api_path}'。"),
        Locale::En => format!("API path must start with '/': '{api_path}'."),
    }
}

pub fn format_json_encode_failed(err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("编码 JSON 请求体失败：{err}"),
        Locale::ZhTw => format!("編碼 JSON 請求內容失敗：{err}"),
        Locale::En => format!("Failed to encode JSON body: {err}"),
    }
}

pub fn format_request_timeout(secs: u64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("请求在 {secs} 秒后超时。"),
        Locale::ZhTw => format!("請求在 {secs} 秒後逾時。"),
        Locale::En => format!("Request timed out after {secs}s."),
    }
}

pub fn format_redirect_rejected(url: &str, err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已拒绝来自 {url} 的重定向：{err}"),
        Locale::ZhTw => format!("已拒絕來自 {url} 的重新導向：{err}"),
        Locale::En => format!("Redirect rejected for {url}: {err}"),
    }
}

pub fn format_cannot_reach_remote(url: &str, err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无法连接到 {url}：{err}"),
        Locale::ZhTw => format!("無法連線至 {url}：{err}"),
        Locale::En => format!("Cannot reach {url}: {err}"),
    }
}

pub fn format_http_request_failed(status: u16, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("请求失败（HTTP {status}）。"),
        Locale::ZhTw => format!("請求失敗（HTTP {status}）。"),
        Locale::En => format!("Request failed (HTTP {status})."),
    }
}

pub fn format_hint_confirm_prod(expected: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("请添加 --confirm-prod {expected} 参数后重试。"),
        Locale::ZhTw => format!("請加上 --confirm-prod {expected} 參數後重試。"),
        Locale::En => format!("Re-run with --confirm-prod {expected}."),
    }
}

// ── Profile & config formatters ──────────────────────────────────────────────

pub fn format_profile_not_found(name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("未找到配置 '{name}'。"),
        Locale::ZhTw => format!("找不到設定檔 '{name}'。"),
        Locale::En => format!("Profile '{name}' not found."),
    }
}

pub fn format_profile_not_found_create_hint(name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("未找到配置 '{name}'。请传入 --url <URL> 创建，或运行 `zql login`。")
        }
        Locale::ZhTw => {
            format!("找不到設定檔 '{name}'。請傳入 --url <URL> 建立，或執行 `zql login`。")
        }
        Locale::En => format!(
            "Profile '{name}' not found. Provide --url <URL> to create it or run `zql login`."
        ),
    }
}

pub fn format_profile_parse_failed(path: impl Display, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析配置文件 {path} 失败：{err}"),
        Locale::ZhTw => format!("解析設定檔 {path} 失敗：{err}"),
        Locale::En => format!("Failed to parse profile config {path}: {err}"),
    }
}

pub fn format_profile_read_failed(path: impl Display, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取配置文件 {path} 失败：{err}"),
        Locale::ZhTw => format!("讀取設定檔 {path} 失敗：{err}"),
        Locale::En => format!("Failed to read profile config {path}: {err}"),
    }
}

pub fn format_profile_create_dir_failed(path: impl Display, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建配置目录 {path} 失败：{err}"),
        Locale::ZhTw => format!("建立設定目錄 {path} 失敗：{err}"),
        Locale::En => format!("Failed to create config directory {path}: {err}"),
    }
}

pub fn format_profile_serialize_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("序列化配置文件失败：{err}"),
        Locale::ZhTw => format!("序列化設定檔失敗：{err}"),
        Locale::En => format!("Failed to serialize profiles: {err}"),
    }
}

pub fn format_profile_write_failed(path: impl Display, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入配置文件 {path} 失败：{err}"),
        Locale::ZhTw => format!("寫入設定檔 {path} 失敗：{err}"),
        Locale::En => format!("Failed to write profile config {path}: {err}"),
    }
}

pub fn format_profile_lock_failed(path: impl Display, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("获取配置文件锁 {path} 失败：{err}"),
        Locale::ZhTw => format!("取得設定檔鎖定 {path} 失敗：{err}"),
        Locale::En => format!("Failed to lock profile config {path}: {err}"),
    }
}

pub fn format_empty_env_var_header(raw: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("请求头值 '{raw}' 必须指定非空的环境变量名。"),
        Locale::ZhTw => format!("標頭值 '{raw}' 必須指定非空的環境變數名稱。"),
        Locale::En => {
            format!("Header value '{raw}' must specify a non-empty environment variable name.")
        }
    }
}

pub fn format_missing_env_var_header(var_name: &str, raw: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("'{raw}' 引用的环境变量 '{var_name}' 未设置或为空。"),
        Locale::ZhTw => format!("'{raw}' 參照的環境變數 '{var_name}' 未設定或為空。"),
        Locale::En => {
            format!("Environment variable '{var_name}' referenced by '{raw}' is not set or empty.")
        }
    }
}

pub fn format_invalid_profile_name(raw: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的配置名称 '{raw}'（仅允许 1-64 位 A-Za-z0-9._-）。"),
        Locale::ZhTw => format!("無效的設定檔名稱 '{raw}'（僅允許 1-64 位 A-Za-z0-9._-）。"),
        Locale::En => {
            format!("Invalid profile name '{raw}' (allowed: 1-64 chars of A-Za-z0-9._-).")
        }
    }
}

pub fn format_invalid_header_spec(raw: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("请求头格式必须为 'Name=Value' 或 'Name: Value'：{raw}"),
        Locale::ZhTw => format!("標頭格式必須為 'Name=Value' 或 'Name: Value'：{raw}"),
        Locale::En => format!("Header must be formatted as 'Name=Value' or 'Name: Value': {raw}"),
    }
}

pub fn format_empty_header_name(raw: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("请求头名称不能为空：{raw}"),
        Locale::ZhTw => format!("標頭名稱不能為空：{raw}"),
        Locale::En => format!("Header name cannot be empty: {raw}"),
    }
}

// ── Command helpers (`commands/mod.rs`) ──────────────────────────────────────

pub fn format_conflicting_conn_with_target(target_label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "已指定 --connection 时请勿再传入位置参数 <conn>（仅需传入 <{target_label}>）。"
        ),
        Locale::ZhTw => format!(
            "已指定 --connection 時請勿再傳入位置參數 <conn>（僅需傳入 <{target_label}>）。"
        ),
        Locale::En => format!(
            "Do not pass positional <conn> when --connection is specified (expected only <{target_label}>)."
        ),
    }
}

pub fn format_missing_conn_and_target(target_label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "缺少参数，需要 <conn> <{target_label}>（或 --connection <conn> <{target_label}>）。"
        ),
        Locale::ZhTw => format!(
            "缺少參數，需要 <conn> <{target_label}>（或 --connection <conn> <{target_label}>）。"
        ),
        Locale::En => {
            format!("Expected <conn> <{target_label}> (or --connection <conn> <{target_label}>).")
        }
    }
}

pub fn format_connection_not_found(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("未找到连接 '{name}'，请运行 `zql conn ls` 查看可用连接。"),
        Locale::ZhTw => format!("找不到連線 '{name}'，請執行 `zql conn ls` 檢視可用連線。"),
        Locale::En => {
            format!(
                "Connection '{name}' not found. Run `zql conn ls` to inspect available connections."
            )
        }
    }
}

pub fn format_ambiguous_connection(name: &str, list: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("多个连接匹配 '{name}'，请改用数字 ID 指定：\n{list}"),
        Locale::ZhTw => format!("多個連線符合 '{name}'，請改用數字 ID 指定：\n{list}"),
        Locale::En => {
            format!("Multiple connections match '{name}'; specify a numeric ID instead:\n{list}")
        }
    }
}

pub fn format_sql_file_read_failed(path: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取 SQL 文件 '{path}' 失败：{err}"),
        Locale::ZhTw => format!("讀取 SQL 檔案 '{path}' 失敗：{err}"),
        Locale::En => format!("Failed to read SQL file '{path}': {err}"),
    }
}

pub fn format_sql_file_empty(path: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("SQL 文件为空：'{path}'。"),
        Locale::ZhTw => format!("SQL 檔案為空：'{path}'。"),
        Locale::En => format!("SQL file is empty: '{path}'."),
    }
}

pub fn format_stdin_sql_read_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("从标准输入读取 SQL 失败：{err}"),
        Locale::ZhTw => format!("從標準輸入讀取 SQL 失敗：{err}"),
        Locale::En => format!("Failed to read SQL from stdin: {err}"),
    }
}

pub fn format_invalid_param_pair(pair: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("参数格式必须为 key=value：'{pair}'。"),
        Locale::ZhTw => format!("參數格式必須為 key=value：'{pair}'。"),
        Locale::En => format!("Parameter must be formatted as key=value: '{pair}'."),
    }
}

pub fn format_invalid_param_name(key: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的参数名 '{key}'（仅允许 A-Za-z0-9_）。"),
        Locale::ZhTw => format!("無效的參數名稱 '{key}'（僅允許 A-Za-z0-9_）。"),
        Locale::En => format!("Invalid parameter name '{key}' (allowed: A-Za-z0-9_)."),
    }
}

// ── API command formatters (`commands/api.rs`) ───────────────────────────────

pub fn format_data_file_read_failed(path: &str, err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("读取 --data 文件 '{path}' 失败：{err}"),
        Locale::ZhTw => format!("讀取 --data 檔案 '{path}' 失敗：{err}"),
        Locale::En => format!("Failed to read --data file '{path}': {err}"),
    }
}

pub fn format_invalid_field_pair(pair: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("字段格式必须为 key=value：'{pair}'。"),
        Locale::ZhTw => format!("欄位格式必須為 key=value：'{pair}'。"),
        Locale::En => format!("Field must be formatted as key=value: '{pair}'."),
    }
}

pub fn format_empty_field_name(pair: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("字段名不能为空：'{pair}'。"),
        Locale::ZhTw => format!("欄位名稱不能為空：'{pair}'。"),
        Locale::En => format!("Field name cannot be empty: '{pair}'."),
    }
}

pub fn format_encode_fields_failed(err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("编码请求字段失败：{err}"),
        Locale::ZhTw => format!("編碼請求欄位失敗：{err}"),
        Locale::En => format!("Failed to encode fields: {err}"),
    }
}

pub fn format_invalid_http_method(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("不支持的 HTTP 方法 '{other}'（可选：GET、POST、PUT、PATCH、DELETE、HEAD）。")
        }
        Locale::ZhTw => {
            format!("不支援的 HTTP 方法 '{other}'（可選：GET、POST、PUT、PATCH、DELETE、HEAD）。")
        }
        Locale::En => format!(
            "Unsupported HTTP method '{other}' (expected GET, POST, PUT, PATCH, DELETE, HEAD)."
        ),
    }
}

pub fn format_api_path_no_full_url(api_path: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("`zql api` 仅接受相对 /api/ 路径，不接受完整 URL：'{api_path}'。"),
        Locale::ZhTw => format!("`zql api` 僅接受相對 /api/ 路徑，不接受完整 URL：'{api_path}'。"),
        Locale::En => {
            format!("`zql api` only accepts relative /api/ paths, not full URLs: '{api_path}'.")
        }
    }
}

pub fn format_api_path_prefix(api_path: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("`zql api` 路径必须以 '/api/' 开头：'{api_path}'。"),
        Locale::ZhTw => format!("`zql api` 路徑必須以 '/api/' 開頭：'{api_path}'。"),
        Locale::En => format!("`zql api` path must start with '/api/': '{api_path}'."),
    }
}

pub fn format_api_path_control_chars(api_path: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("`zql api` 路径包含非法空白或控制字符：'{api_path}'。"),
        Locale::ZhTw => format!("`zql api` 路徑包含非法空白或控制字元：'{api_path}'。"),
        Locale::En => format!(
            "`zql api` path contains invalid whitespace or control characters: '{api_path}'."
        ),
    }
}

pub fn format_api_path_backslash(api_path: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("`zql api` 路径不能包含反斜杠：'{api_path}'。"),
        Locale::ZhTw => format!("`zql api` 路徑不能包含反斜線：'{api_path}'。"),
        Locale::En => format!("`zql api` path must not contain backslashes: '{api_path}'."),
    }
}

pub fn format_api_path_traversal(api_path: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("`zql api` 路径不能包含路径穿越段（'..'）：'{api_path}'。"),
        Locale::ZhTw => format!("`zql api` 路徑不能包含路徑遍歷區段（'..'）：'{api_path}'。"),
        Locale::En => {
            format!("`zql api` path must not contain path traversal segments ('..'): '{api_path}'.")
        }
    }
}

// ── Auth & profile command output formatters (`commands/auth.rs`) ────────────

pub fn format_saved_profile_auth_disabled(name: &str, url: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已保存配置 \"{name}\"（{url}，已禁用鉴权）并设为当前活动配置。"),
        Locale::ZhTw => {
            format!("已儲存設定檔 \"{name}\"（{url}，已停用驗證）並設為目前活動設定檔。")
        }
        Locale::En => format!("Saved profile \"{name}\" ({url}, auth disabled) and set as active."),
    }
}

pub fn format_stdin_token_read_failed(err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("从标准输入读取令牌失败：{err}"),
        Locale::ZhTw => format!("從標準輸入讀取權杖失敗：{err}"),
        Locale::En => format!("Failed to read token from stdin: {err}"),
    }
}

pub fn format_prompt_token_read_failed(err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("读取令牌输入失败：{err}"),
        Locale::ZhTw => format!("讀取權杖輸入失敗：{err}"),
        Locale::En => format!("Failed to read token input: {err}"),
    }
}

pub fn format_logged_in_profile(
    name: &str,
    user: &str,
    role: Option<&str>,
    locale: Locale,
) -> String {
    let role_suffix = role.map(|r| format!(", {r}")).unwrap_or_default();
    match locale {
        Locale::ZhCn => {
            format!("已以 {user}{role_suffix} 身份登录配置 \"{name}\" 并设为当前活动配置。")
        }
        Locale::ZhTw => {
            format!("已以 {user}{role_suffix} 身分登入設定檔 \"{name}\" 並設為目前活動設定檔。")
        }
        Locale::En => {
            format!("Logged into \"{name}\" as {user}{role_suffix} and set as active profile.")
        }
    }
}

pub fn format_logged_out_profile(name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("已清除配置 \"{name}\" 中保存的访问令牌。"),
        Locale::ZhTw => format!("已清除設定檔 \"{name}\" 中儲存的存取權杖。"),
        Locale::En => format!("Cleared stored access token from profile \"{name}\"."),
    }
}

pub fn format_active_profile_set(name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("已将当前活动配置设为 \"{name}\"。"),
        Locale::ZhTw => format!("已將目前活動設定檔設為 \"{name}\"。"),
        Locale::En => format!("Active profile set to \"{name}\"."),
    }
}

pub fn format_removed_profile(name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("已删除配置 \"{name}\"。"),
        Locale::ZhTw => format!("已刪除設定檔 \"{name}\"。"),
        Locale::En => format!("Removed profile \"{name}\"."),
    }
}

pub fn format_updated_profile(name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("已更新配置 \"{name}\"。"),
        Locale::ZhTw => format!("已更新設定檔 \"{name}\"。"),
        Locale::En => format!("Updated profile \"{name}\"."),
    }
}

// ── Export formatters (`commands/export.rs`) ─────────────────────────────────

pub fn format_unexpected_export_content(media_type: &str, fmt: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("服务端为 {fmt} 导出返回了意外的 Content-Type '{media_type}'。"),
        Locale::ZhTw => format!("伺服器為 {fmt} 匯出回傳了非預期的 Content-Type '{media_type}'。"),
        Locale::En => {
            format!("Server returned unexpected Content-Type '{media_type}' for {fmt} export.")
        }
    }
}

pub fn format_export_create_dir_failed(
    path: impl Display,
    err: impl Display,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("创建目录 {path} 失败：{err}"),
        Locale::ZhTw => format!("建立目錄 {path} 失敗：{err}"),
        Locale::En => format!("Failed to create directory {path}: {err}"),
    }
}

pub fn format_export_create_tmp_failed(err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("创建导出临时文件失败：{err}"),
        Locale::ZhTw => format!("建立匯出暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to create temporary export file: {err}"),
    }
}

pub fn format_export_sync_failed(err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("落盘导出文件失败：{err}"),
        Locale::ZhTw => format!("寫入同步匯出檔案失敗：{err}"),
        Locale::En => format!("Failed to sync export file: {err}"),
    }
}

pub fn format_export_move_failed(path: impl Display, err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("将导出文件移动到 {path} 失败：{err}"),
        Locale::ZhTw => format!("將匯出檔案移動至 {path} 失敗：{err}"),
        Locale::En => format!("Failed to move export into {path}: {err}"),
    }
}

pub fn format_export_symlink_failed(
    path: impl Display,
    err: impl Display,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("解析导出目标符号链接 {path} 失败：{err}"),
        Locale::ZhTw => format!("解析匯出目標符號連結 {path} 失敗：{err}"),
        Locale::En => format!("Failed to resolve export target symlink {path}: {err}"),
    }
}

pub fn format_export_symlink_loop(path: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("导出目标符号链接层级过深或存在循环：{path}"),
        Locale::ZhTw => format!("匯出目標符號連結層級過深或存在循環：{path}"),
        Locale::En => {
            format!("Export target symlink has too many levels or contains a loop: {path}")
        }
    }
}

pub fn format_export_stream_interrupted(err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("导出数据流中断：{err}"),
        Locale::ZhTw => format!("匯出資料串流中斷：{err}"),
        Locale::En => format!("Export stream interrupted: {err}"),
    }
}

pub fn format_export_write_failed(err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("写入导出输出失败：{err}"),
        Locale::ZhTw => format!("寫入匯出輸出失敗：{err}"),
        Locale::En => format!("Failed to write export output: {err}"),
    }
}

pub fn format_exported_to(fmt: &str, path: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已导出（{fmt}）至 {path}"),
        Locale::ZhTw => format!("已匯出（{fmt}）至 {path}"),
        Locale::En => format!("Exported ({fmt}) to {path}"),
    }
}

// ── SQL command formatters (`commands/sql.rs`) ───────────────────────────────

pub fn format_request_timeout_cancelled(secs: u64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("请求在 {secs} 秒后超时，已向服务端发送取消请求。"),
        Locale::ZhTw => format!("請求在 {secs} 秒後逾時，已向伺服器傳送取消請求。"),
        Locale::En => format!("Request timed out after {secs}s; cancel request sent to server."),
    }
}

pub fn format_invalid_tx_uuid(id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无效的事务 UUID '{id}'（请使用 `zql sql tx begin` 返回的 ID）。"),
        Locale::ZhTw => format!("無效的交易 UUID '{id}'（請使用 `zql sql tx begin` 回傳的 ID）。"),
        Locale::En => {
            format!("Invalid transaction UUID '{id}' (use the ID returned by `zql sql tx begin`).")
        }
    }
}

pub fn format_script_ended_status(status: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("脚本执行结束，状态：{status}。"),
        Locale::ZhTw => format!("指令碼執行結束，狀態：{status}。"),
        Locale::En => format!("Script ended with status {status}."),
    }
}

pub fn format_bg_script_failed(status: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("后台脚本执行失败（status={status}）。"),
        Locale::ZhTw => format!("背景指令碼執行失敗（status={status}）。"),
        Locale::En => format!("Background script failed (status={status})."),
    }
}

pub fn format_invalid_script_task_id(id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无效的脚本任务 ID '{id}'（需要正整数）。"),
        Locale::ZhTw => format!("無效的指令碼任務 ID '{id}'（需要正整數）。"),
        Locale::En => format!("Invalid script task ID '{id}' (expected positive integer)."),
    }
}

pub fn format_script_wait_interrupted(task_id: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "已中断等待后台脚本 #{task_id}（任务仍在服务端运行；如需中止请执行 `zql sql script cancel {task_id}`）。"
        ),
        Locale::ZhTw => format!(
            "已中斷等待背景指令碼 #{task_id}（任務仍在伺服器執行；如需中止請執行 `zql sql script cancel {task_id}`）。"
        ),
        Locale::En => format!(
            "Interrupted waiting for background script #{task_id} (job is still running on server; run `zql sql script cancel {task_id}` to cancel)."
        ),
    }
}

pub fn format_sql_affected_rows(affected: i64, elapsed_ms: u64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("执行成功：影响 {affected} 行（{elapsed_ms}ms）"),
        Locale::ZhTw => format!("執行成功：影響 {affected} 列（{elapsed_ms}ms）"),
        Locale::En => format!(
            "OK: {affected} {} affected ({elapsed_ms}ms)",
            en_plural(affected.unsigned_abs(), "row", "rows")
        ),
    }
}

pub fn format_sql_row_count(count: usize, elapsed_ms: u64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("（共 {count} 行，耗时 {elapsed_ms}ms）"),
        Locale::ZhTw => format!("（共 {count} 列，耗時 {elapsed_ms}ms）"),
        Locale::En => format!(
            "({count} {}, {elapsed_ms}ms)",
            en_plural(count, "row", "rows")
        ),
    }
}

pub fn format_statement_index(index: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("语句 #{index}"),
        Locale::ZhTw => format!("陳述式 #{index}"),
        Locale::En => format!("Statement #{index}"),
    }
}

pub fn format_statement_failed(index: usize, err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("语句 #{index} 执行失败：{err}"),
        Locale::ZhTw => format!("陳述式 #{index} 執行失敗：{err}"),
        Locale::En => format!("Statement #{index} failed: {err}"),
    }
}

pub fn format_sql_script_ended_status(status: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("SQL 脚本执行结束，状态：{status}。"),
        Locale::ZhTw => format!("SQL 指令碼執行結束，狀態：{status}。"),
        Locale::En => format!("SQL script ended with status {status}."),
    }
}

// ── REPL formatters (`repl.rs`) ──────────────────────────────────────────────

pub fn format_repl_unknown_conn_sub(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("未知的 conn 子命令 '{other}'（可选：ls、use、info、test）。"),
        Locale::ZhTw => format!("未知的 conn 子命令 '{other}'（可選：ls、use、info、test）。"),
        Locale::En => {
            format!("Unknown conn subcommand '{other}' (expected: ls, use, info, test).")
        }
    }
}

pub fn format_repl_unknown_tx_sub(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("未知的 \\tx 子命令 '{other}'（可选：begin、status、commit、rollback）。")
        }
        Locale::ZhTw => {
            format!("未知的 \\tx 子命令 '{other}'（可選：begin、status、commit、rollback）。")
        }
        Locale::En => format!(
            "Unknown \\tx subcommand '{other}' (expected: begin, status, commit, rollback)."
        ),
    }
}

pub fn format_repl_unknown_meta_sub(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("未知的 meta 子命令 '{other}'。"),
        Locale::ZhTw => format!("未知的 meta 子命令 '{other}'。"),
        Locale::En => format!("Unknown meta subcommand '{other}'."),
    }
}

pub fn format_repl_unknown_sql_sub(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("未知的 sql 子命令 '{other}'（可选：query、exec、explain）。"),
        Locale::ZhTw => format!("未知的 sql 子命令 '{other}'（可選：query、exec、explain）。"),
        Locale::En => {
            format!("Unknown sql subcommand '{other}' (expected: query, exec, explain).")
        }
    }
}

pub fn format_repl_unknown_meta_command(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("未知的元命令 '{other}'，输入 \\help 查看可用命令。"),
        Locale::ZhTw => format!("未知的中繼命令 '{other}'，輸入 \\help 檢視可用命令。"),
        Locale::En => {
            format!("Unknown meta-command '{other}'. Type \\help for available commands.")
        }
    }
}

pub fn format_repl_init_failed(err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("初始化 REPL 失败：{err}"),
        Locale::ZhTw => format!("初始化 REPL 失敗：{err}"),
        Locale::En => format!("Failed to initialize REPL: {err}"),
    }
}

pub fn format_repl_confirm_read_failed(err: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("读取确认输入失败：{err}"),
        Locale::ZhTw => format!("讀取確認輸入失敗：{err}"),
        Locale::En => format!("Failed to read confirmation input: {err}"),
    }
}

pub fn format_repl_help(locale: Locale) -> String {
    [
        CliMsg::ReplHelpHeading.get(locale).to_string(),
        format!(
            "  \\conn [ls | use <conn> | info [conn] | test [conn]]  {}",
            CliMsg::ReplHelpConn.get(locale)
        ),
        format!(
            "  \\schema [name | ls | clear]                          {}",
            CliMsg::ReplHelpSchema.get(locale)
        ),
        format!(
            "  \\tables [schema] [keyword]                           {}",
            CliMsg::ReplHelpTables.get(locale)
        ),
        format!(
            "  \\describe <object>   (\\d <object>)                   {}",
            CliMsg::ReplHelpDescribe.get(locale)
        ),
        format!(
            "  \\ddl <object>                                        {}",
            CliMsg::ReplHelpDdl.get(locale)
        ),
        format!(
            "  \\search <keyword>                                    {}",
            CliMsg::ReplHelpSearch.get(locale)
        ),
        format!(
            "  \\format [table|json|ndjson|csv|markdown]             {}",
            CliMsg::ReplHelpFormat.get(locale)
        ),
        format!(
            "  \\tx [begin | status | commit | rollback]             {}",
            CliMsg::ReplHelpTx.get(locale)
        ),
        format!(
            "  \\status                                              {}",
            CliMsg::ReplHelpStatus.get(locale)
        ),
        format!(
            "  sql query|exec|explain <SQL>                         {}",
            CliMsg::ReplHelpSql.get(locale)
        ),
        format!(
            "  <SQL ...;>                                           {}",
            CliMsg::ReplHelpMultiline.get(locale)
        ),
        format!(
            "  \\q | exit                                            {}",
            CliMsg::ReplHelpQuit.get(locale)
        ),
    ]
    .join("\n")
}

pub fn format_repl_selected_conn(
    name: &str,
    id: i64,
    db_type: &str,
    env: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("已选择连接：{name}（#{id}，{db_type}，{env}）"),
        Locale::ZhTw => format!("已選取連線：{name}（#{id}，{db_type}，{env}）"),
        Locale::En => format!("Selected connection: {name} (#{id}, {db_type}, {env})"),
    }
}

pub fn format_repl_active_schema(schema: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("当前 Schema：{schema}"),
        Locale::ZhTw => format!("目前 Schema：{schema}"),
        Locale::En => format!("Active schema: {schema}"),
    }
}

pub fn format_repl_schema_set(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已将当前 Schema 设为 '{name}'。"),
        Locale::ZhTw => format!("已將目前 Schema 設為 '{name}'。"),
        Locale::En => format!("Active schema set to '{name}'."),
    }
}

pub fn format_repl_output_format(fmt: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("当前输出格式：{fmt}"),
        Locale::ZhTw => format!("目前輸出格式：{fmt}"),
        Locale::En => format!("Output format: {fmt}"),
    }
}

pub fn format_repl_output_format_set(fmt: impl Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已将输出格式设为 '{fmt}'。"),
        Locale::ZhTw => format!("已將輸出格式設為 '{fmt}'。"),
        Locale::En => format!("Output format set to '{fmt}'."),
    }
}

pub fn format_repl_tx_started(tx_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("事务已开启：{tx_id}"),
        Locale::ZhTw => format!("交易已開啟：{tx_id}"),
        Locale::En => format!("Transaction started: {tx_id}"),
    }
}

pub fn format_repl_tx_active(
    tx_id: &str,
    statement_count: u64,
    schema: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            format!("活动事务：{tx_id}（已执行语句：{statement_count}，Schema：{schema}）")
        }
        Locale::ZhTw => {
            format!("活動交易：{tx_id}（已執行陳述式：{statement_count}，Schema：{schema}）")
        }
        Locale::En => {
            format!("Active transaction: {tx_id} (statements: {statement_count}, schema: {schema})")
        }
    }
}

pub fn format_repl_tx_committed(tx_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("事务 {tx_id} 已提交。"),
        Locale::ZhTw => format!("交易 {tx_id} 已提交。"),
        Locale::En => format!("Transaction {tx_id} committed."),
    }
}

pub fn format_repl_tx_rolled_back(tx_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("事务 {tx_id} 已回滚。"),
        Locale::ZhTw => format!("交易 {tx_id} 已回滾。"),
        Locale::En => format!("Transaction {tx_id} rolled back."),
    }
}

pub fn format_repl_confirm_prod_notice(expected: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "安全确认：目标连接「{expected}」属于生产环境，请输入完整连接名「{expected}」以继续执行（直接回车取消）。"
        ),
        Locale::ZhTw => format!(
            "安全確認：目標連線「{expected}」屬於正式環境，請輸入完整連線名稱「{expected}」以繼續執行（直接按 Enter 取消）。"
        ),
        Locale::En => format!(
            "Safety confirmation: connection \"{expected}\" is a production environment. Type the exact connection name \"{expected}\" to proceed (press Enter to cancel)."
        ),
    }
}

pub fn format_repl_confirm_prod_prompt(expected: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("确认生产连接名 [{expected}]: "),
        Locale::ZhTw => format!("確認正式連線名稱 [{expected}]: "),
        Locale::En => format!("Confirm production connection [{expected}]: "),
    }
}

pub fn format_repl_confirm_prod_mismatch(expected: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("生产连接确认失败：输入内容与「{expected}」不完全一致，已取消执行。")
        }
        Locale::ZhTw => {
            format!("正式連線確認失敗：輸入內容與「{expected}」不完全一致，已取消執行。")
        }
        Locale::En => format!(
            "Production confirmation mismatch: input did not match \"{expected}\"; execution cancelled."
        ),
    }
}

pub fn format_repl_confirm_prod_non_interactive(expected: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "非交互式 REPL 无法提示生产环境确认。请在交互式终端中运行 REPL，或改用非交互命令并传入 --confirm-prod {expected}。"
        ),
        Locale::ZhTw => format!(
            "非互動式 REPL 無法提示正式環境確認。請在互動式終端機中執行 REPL，或改用非互動命令並傳入 --confirm-prod {expected}。"
        ),
        Locale::En => format!(
            "Cannot prompt for production confirmation in non-interactive REPL. Run REPL in an interactive terminal, or use a non-interactive CLI subcommand with --confirm-prod {expected}."
        ),
    }
}

pub fn format_repl_confirm_unscoped_notice(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "高危变更确认：检测到 {count} 条缺少顶层 WHERE 条件的 UPDATE/DELETE 语句，可能影响整张表："
        ),
        Locale::ZhTw => format!(
            "高風險變更確認：偵測到 {count} 條缺少頂層 WHERE 條件的 UPDATE/DELETE 陳述式，可能影響整張資料表："
        ),
        Locale::En => format!(
            "High-risk mutation confirmation: detected {count} UPDATE/DELETE {} without a top-level WHERE clause:",
            en_plural(count, "statement", "statements")
        ),
    }
}

// ── Diff, Snapshot & SQL Format formatters ───────────────────────────────────

pub fn format_invalid_snapshot_id(raw: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无效的快照 ID '{raw}'（需要正整数）。"),
        Locale::ZhTw => format!("無效的快照 ID '{raw}'（需要正整數）。"),
        Locale::En => format!("Invalid snapshot ID '{raw}' (expected positive integer)."),
    }
}

pub fn format_invalid_dialect(raw: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "不支持的 SQL 方言 '{raw}'（可选：postgresql、mysql、mariadb、sqlite、sqlserver、oracle、dm、oceanbase-mysql、oceanbase-oracle、clickhouse、h2）。"
        ),
        Locale::ZhTw => format!(
            "不支援的 SQL 方言 '{raw}'（可選：postgresql、mysql、mariadb、sqlite、sqlserver、oracle、dm、oceanbase-mysql、oceanbase-oracle、clickhouse、h2）。"
        ),
        Locale::En => format!(
            "Unsupported SQL dialect '{raw}' (expected: postgresql, mysql, mariadb, sqlite, sqlserver, oracle, dm, oceanbase-mysql, oceanbase-oracle, clickhouse, h2)."
        ),
    }
}

pub fn format_snapshot_not_found_for_conn(
    conn: &str,
    schema: Option<&str>,
    locale: Locale,
) -> String {
    match (locale, schema) {
        (Locale::ZhCn, Some(s)) => {
            format!("未找到连接 '{conn}'（Schema: '{s}'）的基线快照，请先运行 `zql snapshot capture`。")
        }
        (Locale::ZhCn, None) => {
            format!("未找到连接 '{conn}' 的基线快照，请先运行 `zql snapshot capture`。")
        }
        (Locale::ZhTw, Some(s)) => {
            format!("找不到連線 '{conn}'（Schema: '{s}'）的基準快照，請先執行 `zql snapshot capture`。")
        }
        (Locale::ZhTw, None) => {
            format!("找不到連線 '{conn}' 的基準快照，請先執行 `zql snapshot capture`。")
        }
        (Locale::En, Some(s)) => format!(
            "No baseline snapshot found for connection '{conn}' (schema '{s}'). Run `zql snapshot capture` first."
        ),
        (Locale::En, None) => format!(
            "No baseline snapshot found for connection '{conn}'. Run `zql snapshot capture` first."
        ),
    }
}

pub fn format_schema_diff_heading(src: &str, dst: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("结构对比：{src} -> {dst}"),
        Locale::ZhTw => format!("結構比對：{src} -> {dst}"),
        Locale::En => format!("Schema Diff: {src} -> {dst}"),
    }
}

pub fn format_data_diff_heading(src: &str, dst: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("数据对比：{src} -> {dst}"),
        Locale::ZhTw => format!("資料比對：{src} -> {dst}"),
        Locale::En => format!("Data Diff: {src} -> {dst}"),
    }
}

pub fn format_snapshot_drift_heading(
    baseline_id: i64,
    schema: &str,
    target_desc: &str,
    locale: Locale,
) -> String {
    let scope = if schema.is_empty() {
        String::new()
    } else {
        format!(" ({schema})")
    };
    match locale {
        Locale::ZhCn => format!("结构漂移：快照 #{baseline_id}{scope} -> {target_desc}"),
        Locale::ZhTw => format!("結構漂移：快照 #{baseline_id}{scope} -> {target_desc}"),
        Locale::En => format!("Schema Drift: Snapshot #{baseline_id}{scope} -> {target_desc}"),
    }
}

pub fn format_diff_changes_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 项差异"),
        Locale::ZhTw => format!("{count} 項差異"),
        Locale::En => format!("{count} {}", en_plural(count, "difference", "differences")),
    }
}

pub fn format_schema_diff_drift_error(changes: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("检测到 {changes} 处结构差异（已启用 --fail-on-drift）。"),
        Locale::ZhTw => format!("偵測到 {changes} 處結構差異（已啟用 --fail-on-drift）。"),
        Locale::En => format!(
            "Schema drift detected: {changes} {} found (--fail-on-drift).",
            en_plural(changes, "difference", "differences")
        ),
    }
}

pub fn format_data_diff_drift_error(changes: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("检测到 {changes} 行数据差异（已启用 --fail-on-drift）。"),
        Locale::ZhTw => format!("偵測到 {changes} 列資料差異（已啟用 --fail-on-drift）。"),
        Locale::En => format!(
            "Data drift detected: {changes} differing {} found (--fail-on-drift).",
            en_plural(changes, "row", "rows")
        ),
    }
}

pub fn format_snapshot_drift_error(baseline_id: i64, changes: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "相对快照 #{baseline_id} 检测到 {changes} 处结构漂移（已启用 --fail-on-drift）。"
        ),
        Locale::ZhTw => format!(
            "相對於快照 #{baseline_id} 偵測到 {changes} 處結構漂移（已啟用 --fail-on-drift）。"
        ),
        Locale::En => format!(
            "Schema drift detected against snapshot #{baseline_id}: {changes} {} found (--fail-on-drift).",
            en_plural(changes, "difference", "differences")
        ),
    }
}

pub fn format_sql_fmt_diff_error(source_label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("SQL 格式不符合规范（{source_label}），请运行 `zql sql fmt` 格式化。")
        }
        Locale::ZhTw => {
            format!("SQL 格式不符合規範（{source_label}），請執行 `zql sql fmt` 格式化。")
        }
        Locale::En => format!(
            "SQL formatting differs from canonical format ({source_label}); run `zql sql fmt` to format."
        ),
    }
}

pub fn format_audit_events_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("关联审计事件：{count} 条"),
        Locale::ZhTw => format!("關聯稽核事件：{count} 筆"),
        Locale::En => format!(
            "Related audit events: {count} {}",
            en_plural(count, "event", "events")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::{assert_messages_valid, contains_cjk, with_locale};

    #[test]
    fn cli_dictionary_is_complete_and_clean() {
        assert_messages_valid(CliMsg::ALL, CliMsg::get);
    }

    #[test]
    fn cli_formatters_produce_valid_trilingual_output() {
        for &loc in Locale::ALL {
            with_locale(loc, || {
                let samples = vec![
                    format_invalid_locale("xx", loc),
                    format_invalid_output_format("yaml"),
                    format_invalid_export_format("parquet"),
                    format_invalid_server_url("bad", loc),
                    format_server_url_scheme_required("ftp://x"),
                    format_tls_ca_read_failed("ca.pem", "io", loc),
                    format_tls_ca_invalid("ca.pem", "pem", loc),
                    format_tls_cert_read_failed("c.pem", "io", loc),
                    format_tls_key_read_failed("k.pem", "io", loc),
                    format_tls_identity_pair_invalid("pem", loc),
                    format_tls_identity_file_invalid("c.pem", "pem", loc),
                    format_http_client_init_failed("tls", loc),
                    format_invalid_backend_url("http://x", loc),
                    format_unexpected_backend_product("http://x", "other", loc),
                    format_endpoint_not_desktop("http://x", "web", loc),
                    format_incompatible_api_version(1, "2.0.0", 2, loc),
                    format_warn_version_mismatch("1.0.3", "1.1.0", loc),
                    format_warn_insecure_http_credentials("http://remote.example.com", loc),
                    format_invalid_server_json(500, "eof", loc),
                    format_invalid_header_name("X Bad", loc),
                    format_invalid_header_value("X-Test", loc),
                    format_missing_basic_auth_env("GW_PASS", loc),
                    format_failed_to_reach("http://x", loc),
                    format_api_path_leading_slash("api/v1", loc),
                    format_json_encode_failed("err", loc),
                    format_request_timeout(30, loc),
                    format_redirect_rejected("http://x", "cross", loc),
                    format_cannot_reach_remote("http://x", "refused", loc),
                    format_http_request_failed(502, loc),
                    format_hint_confirm_prod("prod-db", loc),
                    format_profile_not_found("team"),
                    format_profile_not_found_create_hint("team"),
                    format_profile_parse_failed("p.json", "eof"),
                    format_profile_read_failed("p.json", "io"),
                    format_profile_create_dir_failed("cfg", "io"),
                    format_profile_serialize_failed("err"),
                    format_profile_write_failed("p.json", "io"),
                    format_profile_lock_failed("p.json.lock", "io"),
                    format_empty_env_var_header("env:", loc),
                    format_missing_env_var_header("VAR", "env:VAR", loc),
                    format_invalid_profile_name("a/b"),
                    format_invalid_header_spec("bad"),
                    format_empty_header_name("=val"),
                    format_conflicting_conn_with_target("object"),
                    format_missing_conn_and_target("keyword"),
                    format_connection_not_found("db1", loc),
                    format_ambiguous_connection("db1", "  #1 db1", loc),
                    format_sql_file_read_failed("q.sql", "io"),
                    format_sql_file_empty("q.sql"),
                    format_stdin_sql_read_failed("io"),
                    format_invalid_param_pair("bad"),
                    format_invalid_param_name("a-b"),
                    format_data_file_read_failed("d.json", "io", loc),
                    format_invalid_field_pair("bad", loc),
                    format_empty_field_name("=1", loc),
                    format_encode_fields_failed("err", loc),
                    format_invalid_http_method("TRACE"),
                    format_api_path_no_full_url("https://x"),
                    format_api_path_prefix("/health"),
                    format_api_path_control_chars("/api/a\nb"),
                    format_api_path_backslash(r"/api/a\b"),
                    format_api_path_traversal("/api/../mcp"),
                    format_saved_profile_auth_disabled("team", "http://x", loc),
                    format_stdin_token_read_failed("io", loc),
                    format_prompt_token_read_failed("io", loc),
                    format_logged_in_profile("team", "alice", Some("ADMIN"), loc),
                    format_logged_out_profile("team"),
                    format_active_profile_set("team"),
                    format_removed_profile("team"),
                    format_updated_profile("team"),
                    format_unexpected_export_content("text/html", "csv", loc),
                    format_export_create_dir_failed("out", "io", loc),
                    format_export_create_tmp_failed("io", loc),
                    format_export_sync_failed("io", loc),
                    format_export_move_failed("out.csv", "io", loc),
                    format_export_symlink_failed("out.csv", "io", loc),
                    format_export_symlink_loop("out.csv", loc),
                    format_export_stream_interrupted("eof", loc),
                    format_export_write_failed("io", loc),
                    format_exported_to("csv", "out.csv", loc),
                    format_request_timeout_cancelled(60, loc),
                    format_invalid_tx_uuid("bad", loc),
                    format_script_ended_status("FAILED", loc),
                    format_bg_script_failed("CANCELLED", loc),
                    format_invalid_script_task_id("0", loc),
                    format_script_wait_interrupted(42, loc),
                    format_sql_affected_rows(1, 5, loc),
                    format_sql_affected_rows(3, 5, loc),
                    format_sql_row_count(1, 4, loc),
                    format_sql_row_count(10, 4, loc),
                    format_statement_index(2, loc),
                    format_statement_failed(2, "syntax", loc),
                    format_sql_script_ended_status("FAILED", loc),
                    format_repl_unknown_conn_sub("x"),
                    format_repl_unknown_tx_sub("x"),
                    format_repl_unknown_meta_sub("x"),
                    format_repl_unknown_sql_sub("x"),
                    format_repl_unknown_meta_command("\\x"),
                    format_repl_init_failed("tty", loc),
                    format_repl_confirm_read_failed("eof", loc),
                    format_repl_help(loc),
                    format_repl_selected_conn("pg", 1, "postgresql", "dev", loc),
                    format_repl_active_schema("public", loc),
                    format_repl_schema_set("public", loc),
                    format_repl_output_format("table", loc),
                    format_repl_output_format_set("json", loc),
                    format_repl_tx_started("tx-1", loc),
                    format_repl_tx_active("tx-1", 2, "public", loc),
                    format_repl_tx_committed("tx-1", loc),
                    format_repl_tx_rolled_back("tx-1", loc),
                    format_repl_confirm_prod_notice("prod-pg", loc),
                    format_repl_confirm_prod_prompt("prod-pg", loc),
                    format_repl_confirm_prod_mismatch("prod-pg", loc),
                    format_repl_confirm_prod_non_interactive("prod-pg", loc),
                    format_repl_confirm_unscoped_notice(1, loc),
                    format_repl_confirm_unscoped_notice(2, loc),
                    format_invalid_snapshot_id("abc", loc),
                    format_invalid_dialect("nosql", loc),
                    format_snapshot_not_found_for_conn("prod-pg", Some("public"), loc),
                    format_snapshot_not_found_for_conn("prod-pg", None, loc),
                    format_schema_diff_heading("src", "dst", loc),
                    format_data_diff_heading("src.users", "dst.users", loc),
                    format_snapshot_drift_heading(10, "public", "Live Schema", loc),
                    format_diff_changes_count(1, loc),
                    format_diff_changes_count(3, loc),
                    format_schema_diff_drift_error(1, loc),
                    format_schema_diff_drift_error(4, loc),
                    format_data_diff_drift_error(1, loc),
                    format_data_diff_drift_error(5, loc),
                    format_snapshot_drift_error(10, 2, loc),
                    format_sql_fmt_diff_error("query.sql", loc),
                    format_audit_events_count(1, loc),
                    format_audit_events_count(3, loc),
                ];

                for sample in samples {
                    assert!(
                        !sample.trim().is_empty(),
                        "empty formatted sample for {loc}"
                    );
                    if loc == Locale::En {
                        assert!(
                            !contains_cjk(&sample),
                            "English formatter leaked CJK: {sample:?}"
                        );
                    }
                }
            });
        }
    }
}
