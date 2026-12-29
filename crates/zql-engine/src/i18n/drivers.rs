//! Trilingual message catalog and formatters for drivers, agents, SSH tunnels, and connection pools.
#![cfg_attr(
    not(all(
        feature = "driver-postgres",
        feature = "driver-mysql",
        feature = "driver-mssql",
        feature = "driver-clickhouse"
    )),
    allow(dead_code)
)]

use std::fmt::Display;
use zql_core::DbType;
use zql_core::i18n::{Locale, current_locale, en_plural};

zql_core::define_messages! {
    /// Static trilingual message keys for driver runtime, agents, components, SSH, and pooling.
    pub enum DriverMsg {
        // Common execution cancel
        SqlCancelled => (
            "SQL 执行已被取消。",
            "SQL 執行已取消。",
            "SQL execution was cancelled."
        ),

        // Component manifest & labels
        MavenArtifactMismatch => (
            "该驱动与 ZQL 内置的版本或校验值不符",
            "該驅動程式與 ZQL 內建的版本或驗證值不符",
            "This driver does not match ZQL's pinned version or checksum"
        ),
        JdbcDriverLabel => (
            "JDBC 驱动",
            "JDBC 驅動程式",
            "JDBC driver"
        ),
        JavaRuntimeLabel => (
            "Java 运行时",
            "Java 執行階段",
            "Java runtime"
        ),
        VendorLicense => (
            "厂商许可证",
            "廠商授權條款",
            "Vendor License"
        ),
        ReusedLocalJdbcDriver => (
            "已复用本地 JDBC 驱动",
            "已重複使用本機 JDBC 驅動程式",
            "Reused local JDBC driver"
        ),
        ReusedLocalCharsetExt => (
            "已复用本地字符集扩展组件",
            "已重複使用本機字元集擴充元件",
            "Reused local charset extension component"
        ),

        // JRE extraction & download
        JreUnsafeArchivePath => (
            "JRE 压缩包包含不安全路径",
            "JRE 壓縮檔包含不安全路徑",
            "JRE archive contains an unsafe path"
        ),
        JreArchiveFormatUnsupported => (
            "JRE 组件仅支持 ZIP 或 TAR.GZ 格式",
            "JRE 元件僅支援 ZIP 或 TAR.GZ 格式",
            "JRE component archives must be in ZIP or TAR.GZ format"
        ),
        JreArchiveTooLarge => (
            "JRE 压缩包超过 300 MiB 导入限制",
            "JRE 壓縮檔超過 300 MiB 匯入限制",
            "JRE archive exceeds the 300 MiB import limit"
        ),
        JreExtractedTooLarge => (
            "JRE 解压或复制后的体积超过 1 GiB 安全上限",
            "JRE 解壓縮或複製後的容量超過 1 GiB 安全上限",
            "Extracted or copied JRE exceeds the 1 GiB safety limit"
        ),
        JreTooManyEntries => (
            "JRE 包含的文件数量超过安全上限（30,000）",
            "JRE 包含的檔案數量超過安全上限（30,000）",
            "JRE contains more than the safety limit of 30,000 entries"
        ),
        JreSelectArchiveFile => (
            "请选择有效的 JRE/JDK 压缩包（.tar.gz / .tgz / .zip）",
            "請選擇有效的 JRE/JDK 壓縮檔（.tar.gz / .tgz / .zip）",
            "Please select a valid JRE/JDK archive (.tar.gz / .tgz / .zip)"
        ),
        JreSelectDirectory => (
            "请选择已解压的 JRE/JDK 目录",
            "請選擇已解壓縮的 JRE/JDK 目錄",
            "Please select an extracted JRE/JDK directory"
        ),
        JreDirectoryCannotContainDriversDir => (
            "所选目录包含 ZQL 驱动目录自身，请选择具体的 JRE/JDK 目录",
            "所選目錄包含 ZQL 驅動程式目錄本身，請選擇具體的 JRE/JDK 目錄",
            "Selected directory contains ZQL's own drivers directory; please select a specific JRE/JDK folder"
        ),
        JreSelectedBinDirInsteadOfRoot => (
            "检测到您选择了 bin 目录，请改选上一级 JRE/JDK 根目录（需同时包含 bin 与 lib）",
            "偵測到您選擇了 bin 目錄，請改選上一層 JRE/JDK 根目錄（需同時包含 bin 與 lib）",
            "You selected a `bin` directory directly; please select its parent JRE/JDK root directory (containing both `bin` and `lib`)"
        ),
        JreDirectoryMissingExecutable => (
            "所选目录中未找到 bin/java 可执行文件，请确认选择了正确的 JRE/JDK 根目录",
            "所選目錄中找不到 bin/java 執行檔，請確認已選擇正確的 JRE/JDK 根目錄",
            "Could not find `bin/java` in the selected directory; please verify you chose a valid JRE/JDK root folder"
        ),
        JreCopyingDirectory => (
            "正在复制本地 JRE 目录…",
            "正在複製本機 JRE 目錄…",
            "Copying local JRE directory..."
        ),
        JreExtractingArchive => (
            "正在解压本地 JRE 压缩包…",
            "正在解壓縮本機 JRE 壓縮檔…",
            "Extracting local JRE archive..."
        ),
        JreVerifyingJava17 => (
            "正在验证 Java 17+ 运行时…",
            "正在驗證 Java 17+ 執行階段…",
            "Verifying Java 17+ runtime..."
        ),
        ImportedPrivateJavaRuntimeArchive => (
            "已从本地压缩包导入 ZQL 私有 Java 运行时",
            "已從本機壓縮檔匯入 ZQL 私有 Java 執行階段",
            "Imported ZQL private Java runtime from local archive"
        ),
        ImportedPrivateJavaRuntimeDirectory => (
            "已从本地目录导入 ZQL 私有 Java 运行时",
            "已從本機目錄匯入 ZQL 私有 Java 執行階段",
            "Imported ZQL private Java runtime from local directory"
        ),
        JreImportCancelled => (
            "已取消导入 Java 运行时",
            "已取消匯入 Java 執行階段",
            "Java runtime import cancelled"
        ),
        FetchingJava17Runtime => (
            "正在获取 Java 17 运行时…",
            "正在取得 Java 17 執行階段…",
            "Fetching Java 17 runtime..."
        ),
        JavaSourceMissingPackage => (
            "Java 运行时源没有返回安装包",
            "Java 執行階段來源未回傳安裝套件",
            "Java runtime source did not return a package"
        ),
        JavaDownloadUntrustedDomain => (
            "Java 运行时下载地址不在受信任域名",
            "Java 執行階段下載位址不在受信任網域",
            "Java runtime download URL is not on a trusted domain"
        ),
        JavaSourceMissingSha256 => (
            "Java 运行时源没有返回 SHA-256",
            "Java 執行階段來源未回傳 SHA-256",
            "Java runtime source did not return a SHA-256 checksum"
        ),
        JavaVersionInvalid => (
            "Java 运行时版本无效",
            "Java 執行階段版本無效",
            "Invalid Java runtime version"
        ),
        VerifyingAndInstallingJavaRuntime => (
            "正在校验并安装 Java 运行时…",
            "正在驗證並安裝 Java 執行階段…",
            "Verifying and installing Java runtime..."
        ),
        JavaArchiveMissingExecutable => (
            "Java 运行时包中没有找到 java 可执行文件",
            "Java 執行階段套件中找不到 java 執行檔",
            "Java executable was not found in the Java runtime archive"
        ),
        JavaExecutableMissingAfterInstall => (
            "Java 运行时安装后未找到可执行文件",
            "Java 執行階段安裝後找不到執行檔",
            "Java executable was not found after installing the Java runtime"
        ),

        // Component file verification & import
        ComponentSha256InvalidFormat => (
            "组件 SHA-256 必须是 64 位十六进制字符串",
            "元件 SHA-256 必須為 64 位十六進位字串",
            "Component SHA-256 must be a 64-character hexadecimal string"
        ),
        ComponentMissingFileName => (
            "组件文件缺少文件名",
            "元件檔案缺少檔案名稱",
            "Component file is missing a file name"
        ),
        ComponentInvalidFileName => (
            "组件文件名无效",
            "元件檔案名稱無效",
            "Invalid component file name"
        ),
        ComponentMissingParentDir => (
            "组件目标路径缺少父目录",
            "元件目標路徑缺少上層目錄",
            "Component destination path is missing a parent directory"
        ),
        SelectJdbcJarFile => (
            "请选择 JDBC 驱动 JAR 文件",
            "請選擇 JDBC 驅動程式 JAR 檔案",
            "Please select a JDBC driver JAR file"
        ),
        SelectedFileNotValidJar => (
            "所选文件不是有效的 JAR 包",
            "所選檔案不是有效的 JAR 套件",
            "The selected file is not a valid JAR archive"
        ),
        NoSupportedJdbcDriverClass => (
            "未找到支持的 JDBC 驱动类，请选择厂商发布的驱动 JAR",
            "找不到支援的 JDBC 驅動程式類別，請選擇廠商發佈的驅動程式 JAR",
            "No supported JDBC driver class found; please select an official vendor driver JAR"
        ),
        JdbcDriverMustBeJar => (
            "JDBC 驱动文件必须是 .jar",
            "JDBC 驅動程式檔案必須為 .jar",
            "JDBC driver file must have a .jar extension"
        ),
        JdbcDriverNotValidZipJar => (
            "JDBC 驱动不是有效的 ZIP/JAR 文件",
            "JDBC 驅動程式不是有效的 ZIP/JAR 檔案",
            "JDBC driver is not a valid ZIP/JAR file"
        ),
        ComponentFileNotFoundShort => (
            "组件文件不存在",
            "元件檔案不存在",
            "Component file does not exist"
        ),
        ComponentDownloadMustUseHttps => (
            "组件下载地址必须使用 HTTPS",
            "元件下載位址必須使用 HTTPS",
            "Component download URL must use HTTPS"
        ),
        ComponentManifestUnverified => (
            "组件清单缺少 SHA-256 或签名，拒绝下载未认证组件",
            "元件清單缺少 SHA-256 或簽章，拒絕下載未驗證元件",
            "Component manifest is missing SHA-256 or signature; refusing to download unverified component"
        ),
        DriverComponentExceeds128MiB => (
            "驱动组件超过 128 MiB 限制",
            "驅動程式元件超過 128 MiB 限制",
            "Driver component exceeds the 128 MiB size limit"
        ),

        // Driver bootstrap & registry
        MissingBundledJdbcAgent => (
            "缺少内置 JDBC Agent，请重新安装 ZQL",
            "缺少內建 JDBC Agent，請重新安裝 ZQL",
            "Bundled JDBC Agent is missing; please reinstall ZQL"
        ),
        InstalledPrivateJavaRuntime => (
            "已安装 ZQL 私有 Java 运行时",
            "已安裝 ZQL 私有 Java 執行階段",
            "Installed ZQL private Java runtime"
        ),
        UnexpectedJdbcAgentRoute => (
            "意外的 JDBC Agent 路由类型。",
            "未預期的 JDBC Agent 路由類型。",
            "Unexpected JDBC Agent route type."
        ),

        // Recommended JDBC JAR hints
        JarHintOracle => (
            "ojdbc11.jar / ojdbc8.jar（非 UTF-8 字符集如 ZHS16GBK 需搭配 orai18n.jar）",
            "ojdbc11.jar / ojdbc8.jar（非 UTF-8 字元集如 ZHS16GBK 需搭配 orai18n.jar）",
            "ojdbc11.jar / ojdbc8.jar (orai18n.jar required for non-UTF-8 charsets such as ZHS16GBK)"
        ),
        JarHintH2 => (
            "h2-*.jar（如使用 PG 协议模式则无需 JAR）",
            "h2-*.jar（如使用 PG 協定模式則無需 JAR）",
            "h2-*.jar (not needed when using PostgreSQL compatibility mode)"
        ),
        JarHintSqlServer => (
            "mssql-jdbc-*.jar 或 jtds-1.3.1.jar（老版本降级）",
            "mssql-jdbc-*.jar 或 jtds-1.3.1.jar（舊版本相容降級）",
            "mssql-jdbc-*.jar or jtds-1.3.1.jar (legacy fallback)"
        ),
        JarHintPostgreSql => (
            "postgresql-*.jar（仅 JDBC 兼容模式需要）",
            "postgresql-*.jar（僅 JDBC 相容模式需要）",
            "postgresql-*.jar (only needed for JDBC compatibility mode)"
        ),
        JarHintMySql => (
            "mysql-connector-j-*.jar（仅 JDBC 兼容模式需要）",
            "mysql-connector-j-*.jar（僅 JDBC 相容模式需要）",
            "mysql-connector-j-*.jar (only needed for JDBC compatibility mode)"
        ),
        JarHintMariaDb => (
            "mariadb-java-client-*.jar（仅 JDBC 兼容模式需要）",
            "mariadb-java-client-*.jar（僅 JDBC 相容模式需要）",
            "mariadb-java-client-*.jar (only needed for JDBC compatibility mode)"
        ),
        JarHintSqlite => (
            "sqlite-jdbc-*.jar（仅 JDBC 兼容模式需要）",
            "sqlite-jdbc-*.jar（僅 JDBC 相容模式需要）",
            "sqlite-jdbc-*.jar (only needed for JDBC compatibility mode)"
        ),
        JarHintClickHouse => (
            "clickhouse-jdbc-*.jar（仅 JDBC 兼容模式需要）",
            "clickhouse-jdbc-*.jar（僅 JDBC 相容模式需要）",
            "clickhouse-jdbc-*.jar (only needed for JDBC compatibility mode)"
        ),

        // Driver runtime overview summaries & hints
        SummaryNativeSqlServer => (
            "内置纯 Rust 驱动（tiberius + rustls）；老旧 TLS/域认证可按需切换 JDBC Agent 降级",
            "內建純 Rust 驅動程式（tiberius + rustls）；舊版 TLS/網域驗證可按需切換 JDBC Agent 降級",
            "Built-in pure Rust driver (tiberius + rustls); switch to JDBC Agent if legacy TLS or domain auth is needed"
        ),
        SummaryNativeClickHouse => (
            "内置纯 Rust HTTP 驱动（reqwest + rustls）",
            "內建純 Rust HTTP 驅動程式（reqwest + rustls）",
            "Built-in pure Rust HTTP driver (reqwest + rustls)"
        ),
        SummaryNativeSqlite => (
            "内置零依赖 SQLite（rusqlite bundled）",
            "內建零相依 SQLite（rusqlite bundled）",
            "Built-in zero-dependency SQLite (rusqlite bundled)"
        ),
        SummaryNativePostgreSql => (
            "内置纯 Rust 驱动（tokio-postgres + rustls）",
            "內建純 Rust 驅動程式（tokio-postgres + rustls）",
            "Built-in pure Rust driver (tokio-postgres + rustls)"
        ),
        SummaryNativeMySql => (
            "内置纯 Rust MySQL 协议驱动（mysql_async + rustls）",
            "內建純 Rust MySQL 協定驅動程式（mysql_async + rustls）",
            "Built-in pure Rust MySQL protocol driver (mysql_async + rustls)"
        ),
        SummaryH2MissingRuntime => (
            "PG 兼容 URL 可直连内置驱动；嵌入式 H2 需 Java + JDBC Agent",
            "PG 相容 URL 可直連內建驅動程式；嵌入式 H2 需 Java + JDBC Agent",
            "PG-compatible URLs connect directly via the built-in driver; embedded H2 requires Java + JDBC Agent"
        ),
        SummaryGenericMissingRuntime => (
            "当前通过通用 JDBC Agent 承接（预留独立原生 Agent 插件位），未检测到 Java 运行时",
            "目前透過通用 JDBC Agent 承接（預留獨立原生 Agent 外掛位），未偵測到 Java 執行階段",
            "Handled via Generic JDBC Agent (standalone native agent slot reserved); Java runtime not detected"
        ),
        ActionHintAutoDownloadOrManage => (
            "首次连接时自动下载所需组件，也可在驱动管理中提前安装或离线导入本地 JRE / JAR",
            "首次連線時自動下載所需元件，亦可在驅動程式管理中提前安裝或離線匯入本機 JRE / JAR",
            "Required components are downloaded automatically on first connect, or can be pre-installed / imported offline (JRE & JAR) in Driver Management"
        ),
        SummaryMissingAgentJar => (
            "已检测到 Java，但缺少通用代理包 zql-jdbc-agent.jar",
            "已偵測到 Java，但缺少通用代理套件 zql-jdbc-agent.jar",
            "Java detected, but the generic agent package zql-jdbc-agent.jar is missing"
        ),
        ActionHintRepairBundledAgent => (
            "应用资源缺少 ZQL 自带代理，请修复或重新安装 ZQL",
            "應用程式資源缺少 ZQL 內附代理，請修復或重新安裝 ZQL",
            "Application resources are missing the bundled ZQL agent; please repair or reinstall ZQL"
        ),
        SummaryH2MissingDriverJar => (
            "JDBC Agent 已就绪；PG 兼容 URL 可直连，嵌入式 H2 驱动尚未安装",
            "JDBC Agent 已就緒；PG 相容 URL 可直連，嵌入式 H2 驅動程式尚未安裝",
            "JDBC Agent is ready; PG-compatible URLs connect directly, while the embedded H2 driver is not yet installed"
        ),
        SummaryGenericMissingDriverJar => (
            "JDBC Agent 已就绪，厂商 JDBC 驱动尚未安装",
            "JDBC Agent 已就緒，廠商 JDBC 驅動程式尚未安裝",
            "JDBC Agent is ready; vendor JDBC driver is not yet installed"
        ),

        // Unsupported native driver diagnostics
        NativeHintOracle => (
            "当前已指定「纯 Rust 原生」模式，内置引擎未直接捆绑 Oracle 协议驱动。请切换驱动模式为「自动」或「通用 JDBC Agent」，并将厂商驱动 JAR 放入 `<ZQL_HOME>/drivers/jdbc/`（或部署独立原生 Agent `zql-agent-oracle`）。",
            "目前已指定「純 Rust 原生」模式，內建引擎未直接隨附 Oracle 協定驅動程式。請切換驅動程式模式為「自動」或「通用 JDBC Agent」，並將廠商驅動程式 JAR 放入 `<ZQL_HOME>/drivers/jdbc/`（或部署獨立原生 Agent `zql-agent-oracle`）。",
            "Pure Rust Native mode is selected, and the built-in engine does not bundle an Oracle protocol driver. Switch driver mode to \"Auto\" or \"Generic JDBC Agent\" and place the vendor driver JAR in `<ZQL_HOME>/drivers/jdbc/` (or deploy the standalone native agent `zql-agent-oracle`)."
        ),
        NativeHintDameng => (
            "达梦（DM）使用专有网络协议，当前已指定「纯 Rust 原生」模式。请切换驱动模式为「自动」或「通用 JDBC Agent」，并将 `DmJdbcDriver18.jar` 放入 `<ZQL_HOME>/drivers/jdbc/`。",
            "達夢（DM）使用專有網路協定，目前已指定「純 Rust 原生」模式。請切換驅動程式模式為「自動」或「通用 JDBC Agent」，並將 `DmJdbcDriver18.jar` 放入 `<ZQL_HOME>/drivers/jdbc/`。",
            "Dameng (DM) uses a proprietary network protocol while Pure Rust Native mode is selected. Switch driver mode to \"Auto\" or \"Generic JDBC Agent\" and place `DmJdbcDriver18.jar` in `<ZQL_HOME>/drivers/jdbc/`."
        ),
        NativeHintDisabled => (
            "该数据库驱动在当前构建中未启用。",
            "該資料庫驅動程式在目前建置中未啟用。",
            "This database driver is not enabled in the current build."
        ),

        // ClickHouse / MSSQL / MySQL / PostgreSQL / SQLite static errors
        ClickHouseManualTxUnsupported => (
            "ClickHouse HTTP 协议暂不支持跨语句手动事务。",
            "ClickHouse HTTP 協定暫不支援跨陳述式手動交易。",
            "ClickHouse HTTP protocol does not support multi-statement manual transactions."
        ),
        MsSqlConnectTimeout => (
            "SQL Server 连接超时。",
            "SQL Server 連線逾時。",
            "SQL Server connection timed out."
        ),
        MsSqlSwitchSchemaUnsupported => (
            "SQL Server 不支持切换当前用户的默认 Schema，请使用限定表名。",
            "SQL Server 不支援切換目前使用者的預設 Schema，請使用限定資料表名稱。",
            "SQL Server does not support switching the current user's default schema; use qualified table names instead."
        ),
        MySqlConnectTimeout => (
            "MySQL 连接超时。",
            "MySQL 連線逾時。",
            "MySQL connection timed out."
        ),
        MySqlTlsConnectTimeout => (
            "MySQL TLS 连接超时。",
            "MySQL TLS 連線逾時。",
            "MySQL TLS connection timed out."
        ),
        PgNumericEmpty => (
            "空数值无法编码为 PostgreSQL NUMERIC",
            "空數值無法編碼為 PostgreSQL NUMERIC",
            "Cannot encode an empty value as PostgreSQL NUMERIC"
        ),
        PgNumericScaleTooLong => (
            "NUMERIC 小数位过长",
            "NUMERIC 小數位數過長",
            "NUMERIC fractional scale is too long"
        ),
        PgNumericWeightOutOfRange => (
            "NUMERIC 权重越界",
            "NUMERIC 權重超出範圍",
            "NUMERIC weight is out of range"
        ),
        PgNumericTooManyDigits => (
            "NUMERIC 位数过多",
            "NUMERIC 位數過多",
            "NUMERIC has too many digits"
        ),
        PgTargetSchemaInvalidOrDenied => (
            "目标 Schema 不存在或无访问权限。",
            "目標 Schema 不存在或無存取權限。",
            "Target schema does not exist or permission was denied."
        ),
        SqliteWorkerExited => (
            "SQLite 工作线程意外退出。",
            "SQLite 背景工作執行緒意外結束。",
            "SQLite worker thread exited unexpectedly."
        ),
        SqliteSessionClosed => (
            "SQLite 会话已关闭。",
            "SQLite 工作階段已關閉。",
            "SQLite session is closed."
        ),
        SqlitePingChannelClosed => (
            "SQLite ping 通道中断",
            "SQLite ping 通道中斷",
            "SQLite ping channel closed"
        ),
        SqliteChannelClosed => (
            "SQLite 通道中断",
            "SQLite 通道中斷",
            "SQLite channel closed"
        ),
        SqliteQueryChannelClosed => (
            "SQLite 查询通道中断",
            "SQLite 查詢通道中斷",
            "SQLite query channel closed"
        ),
        SqliteUpdateChannelClosed => (
            "SQLite 更新通道中断",
            "SQLite 更新通道中斷",
            "SQLite update channel closed"
        ),
        SqliteTxChannelClosed => (
            "SQLite 事务通道中断",
            "SQLite 交易通道中斷",
            "SQLite transaction channel closed"
        ),
        SqliteSwitchNamespaceUnsupported => (
            "SQLite 不支持切换默认命名空间，请使用限定表名。",
            "SQLite 不支援切換預設命名空間，請使用限定資料表名稱。",
            "SQLite does not support switching the default namespace; use qualified table names instead."
        ),

        // SSH & Pool static errors
        SshHostEmpty => (
            "SSH 跳板机地址不能为空。",
            "SSH 跳板機位址不能為空。",
            "SSH bastion host cannot be empty."
        ),
        SshFingerprintRequired => (
            "已开启 SSH 主机指纹校验，请填写服务器 SHA256 指纹，或显式勾选跳过主机密钥校验。",
            "已開啟 SSH 主機指紋驗證，請填寫伺服器 SHA256 指紋，或明確勾選略過主機金鑰驗證。",
            "SSH host fingerprint verification is enabled; provide the server SHA-256 fingerprint or explicitly enable skipping host key checks."
        ),
        SshAuthTimeout => (
            "SSH 跳板机认证超时。",
            "SSH 跳板機驗證逾時。",
            "SSH bastion authentication timed out."
        ),
        SshAuthRejected => (
            "SSH 跳板机认证被拒绝，请检查用户名、口令或私钥。",
            "SSH 跳板機驗證遭到拒絕，請檢查使用者名稱、密碼或私鑰。",
            "SSH bastion authentication was rejected; check the username, password, or private key."
        ),
        PoolConfigChangedReconnect => (
            "连接配置已变更，请重新连接后再执行。",
            "連線設定已變更，請重新連線後再執行。",
            "Connection configuration has changed; reconnect before executing."
        ),
        MsSqlHandshakeTimeout => (
            "SQL Server TDS 握手超时。",
            "SQL Server TDS 交握逾時。",
            "SQL Server TDS handshake timed out."
        ),
    }
}

// ── Common SQL timeout ───────────────────────────────────────────────────────

pub(crate) fn format_sql_timeout(timeout_secs: u64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("SQL 执行超时（超过 {timeout_secs} 秒）。"),
        Locale::ZhTw => format!("SQL 執行逾時（超過 {timeout_secs} 秒）。"),
        Locale::En => format!(
            "SQL execution timed out (exceeded {timeout_secs} {}).",
            en_plural(timeout_secs, "second", "seconds")
        ),
    }
}

// ── Agent process & JSON-RPC formatters ──────────────────────────────────────

pub(crate) fn format_agent_spawn_failed(
    driver_label: &str,
    program: impl Display,
    err: impl Display,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!("启动外部驱动代理 {driver_label} 失败（{program}）：{err}"),
        Locale::ZhTw => format!("啟動外部驅動程式代理 {driver_label} 失敗（{program}）：{err}"),
        Locale::En => {
            format!("Failed to start external driver agent {driver_label} ({program}): {err}")
        }
    }
}

pub(crate) fn format_agent_missing_stdin(driver_label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("外部驱动代理 {driver_label} 缺少 stdin 管道"),
        Locale::ZhTw => format!("外部驅動程式代理 {driver_label} 缺少 stdin 管道"),
        Locale::En => format!("External driver agent {driver_label} is missing stdin pipe"),
    }
}

pub(crate) fn format_agent_missing_stdout(driver_label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("外部驱动代理 {driver_label} 缺少 stdout 管道"),
        Locale::ZhTw => format!("外部驅動程式代理 {driver_label} 缺少 stdout 管道"),
        Locale::En => format!("External driver agent {driver_label} is missing stdout pipe"),
    }
}

pub(crate) fn format_agent_unexpected_exit(driver_label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("外部驱动代理 {driver_label} 进程意外退出"),
        Locale::ZhTw => format!("外部驅動程式代理 {driver_label} 程序意外結束"),
        Locale::En => format!("External driver agent {driver_label} process exited unexpectedly"),
    }
}

pub(crate) fn format_agent_exited_retry(driver_label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("外部驱动代理 {driver_label} 已退出，请重试以自动拉起。"),
        Locale::ZhTw => format!("外部驅動程式代理 {driver_label} 已結束，請重試以自動重新啟動。"),
        Locale::En => {
            format!(
                "External driver agent {driver_label} has exited; retry to restart it automatically."
            )
        }
    }
}

pub(crate) fn format_agent_serialize_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("序列化驱动代理请求失败：{err}"),
        Locale::ZhTw => format!("序列化驅動程式代理請求失敗：{err}"),
        Locale::En => format!("Failed to serialize driver agent request: {err}"),
    }
}

pub(crate) fn format_agent_send_failed(driver_label: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("向外部驱动代理 {driver_label} 发送请求失败：{err}"),
        Locale::ZhTw => format!("向外部驅動程式代理 {driver_label} 傳送請求失敗：{err}"),
        Locale::En => {
            format!("Failed to send request to external driver agent {driver_label}: {err}")
        }
    }
}

pub(crate) fn format_agent_response_timeout(driver_label: &str, timeout_secs: u64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("外部驱动代理 {driver_label} 响应超时（超过 {timeout_secs} 秒）。"),
        Locale::ZhTw => {
            format!("外部驅動程式代理 {driver_label} 回應逾時（超過 {timeout_secs} 秒）。")
        }
        Locale::En => format!(
            "External driver agent {driver_label} response timed out (exceeded {timeout_secs} {}).",
            en_plural(timeout_secs, "second", "seconds")
        ),
    }
}

pub(crate) fn format_agent_channel_closed(driver_label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("外部驱动代理 {driver_label} 通道已关闭。"),
        Locale::ZhTw => format!("外部驅動程式代理 {driver_label} 通道已關閉。"),
        Locale::En => format!("External driver agent {driver_label} channel closed."),
    }
}

pub(crate) fn format_agent_parse_ping_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析外部驱动代理 session.ping 能力探测响应失败：{err}"),
        Locale::ZhTw => format!("解析外部驅動程式代理 session.ping 能力探測回應失敗：{err}"),
        Locale::En => {
            format!("Failed to parse external driver agent session.ping probe response: {err}")
        }
    }
}

pub(crate) fn format_agent_build_open_params_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("构造会话参数失败：{err}"),
        Locale::ZhTw => format!("建構工作階段參數失敗：{err}"),
        Locale::En => format!("Failed to build session open parameters: {err}"),
    }
}

pub(crate) fn format_agent_parse_open_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析外部驱动代理 session.open 响应失败：{err}"),
        Locale::ZhTw => format!("解析外部驅動程式代理 session.open 回應失敗：{err}"),
        Locale::En => format!("Failed to parse external driver agent session.open response: {err}"),
    }
}

pub(crate) fn format_agent_parse_method_failed(method: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析外部驱动代理 {method} 响应失败：{err}"),
        Locale::ZhTw => format!("解析外部驅動程式代理 {method} 回應失敗：{err}"),
        Locale::En => format!("Failed to parse external driver agent {method} response: {err}"),
    }
}

// ── Components & JRE lifecycle formatters ────────────────────────────────────

pub(crate) fn format_extension_label(db_type: DbType, artifact_id: &str) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => format!("{db} 扩展组件（{artifact_id}）"),
        Locale::ZhTw => format!("{db} 擴充元件（{artifact_id}）"),
        Locale::En => format!("{db} extension ({artifact_id})"),
    }
}

pub(crate) fn format_maven_driver_installed(db_type: DbType) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => format!("已从 Maven Central 安装 {db} JDBC 驱动"),
        Locale::ZhTw => format!("已從 Maven Central 安裝 {db} JDBC 驅動程式"),
        Locale::En => format!("Installed {db} JDBC driver from Maven Central"),
    }
}

pub(crate) fn format_maven_charset_ext_installed(db_type: DbType, artifact_id: &str) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => format!("已从 Maven Central 安装 {db} 字符集扩展（{artifact_id}）"),
        Locale::ZhTw => format!("已從 Maven Central 安裝 {db} 字元集擴充（{artifact_id}）"),
        Locale::En => {
            format!("Installed {db} charset extension ({artifact_id}) from Maven Central")
        }
    }
}

pub(crate) fn format_no_trusted_download_source(db_type: DbType) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => {
            format!("{db} 暂无受信任的自动下载源，请导入厂商 JDBC 驱动或配置企业镜像")
        }
        Locale::ZhTw => {
            format!("{db} 暫無受信任的自動下載來源，請匯入廠商 JDBC 驅動程式或設定企業鏡像")
        }
        Locale::En => format!(
            "No trusted automatic download source is available for {db}; import the vendor JDBC driver or configure an enterprise mirror"
        ),
    }
}

pub(crate) fn format_jre_create_extract_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建 JRE 解压目录失败：{err}"),
        Locale::ZhTw => format!("建立 JRE 解壓縮目錄失敗：{err}"),
        Locale::En => format!("Failed to create JRE extraction directory: {err}"),
    }
}

pub(crate) fn format_jre_open_archive_failed(path: impl Display, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法打开 JRE 压缩包 {path}：{err}"),
        Locale::ZhTw => format!("無法開啟 JRE 壓縮檔 {path}：{err}"),
        Locale::En => format!("Failed to open JRE archive {path}: {err}"),
    }
}

pub(crate) fn format_jre_invalid_zip(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("JRE ZIP 无效：{err}"),
        Locale::ZhTw => format!("JRE ZIP 無效：{err}"),
        Locale::En => format!("Invalid JRE ZIP archive: {err}"),
    }
}

pub(crate) fn format_jre_read_zip_entry_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取 JRE ZIP 条目失败：{err}"),
        Locale::ZhTw => format!("讀取 JRE ZIP 項目失敗：{err}"),
        Locale::En => format!("Failed to read JRE ZIP entry: {err}"),
    }
}

pub(crate) fn format_jre_create_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建 JRE 目录失败：{err}"),
        Locale::ZhTw => format!("建立 JRE 目錄失敗：{err}"),
        Locale::En => format!("Failed to create JRE directory: {err}"),
    }
}

pub(crate) fn format_jre_create_parent_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建 JRE 父目录失败：{err}"),
        Locale::ZhTw => format!("建立 JRE 上層目錄失敗：{err}"),
        Locale::En => format!("Failed to create JRE parent directory: {err}"),
    }
}

pub(crate) fn format_jre_write_file_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入 JRE 文件失败：{err}"),
        Locale::ZhTw => format!("寫入 JRE 檔案失敗：{err}"),
        Locale::En => format!("Failed to write JRE file: {err}"),
    }
}

pub(crate) fn format_jre_extract_file_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解压 JRE 文件失败：{err}"),
        Locale::ZhTw => format!("解壓縮 JRE 檔案失敗：{err}"),
        Locale::En => format!("Failed to extract JRE file: {err}"),
    }
}

pub(crate) fn format_jre_read_tar_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取 JRE TAR 失败：{err}"),
        Locale::ZhTw => format!("讀取 JRE TAR 失敗：{err}"),
        Locale::En => format!("Failed to read JRE TAR archive: {err}"),
    }
}

pub(crate) fn format_jre_read_tar_entry_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取 JRE TAR 条目失败：{err}"),
        Locale::ZhTw => format!("讀取 JRE TAR 項目失敗：{err}"),
        Locale::En => format!("Failed to read JRE TAR entry: {err}"),
    }
}

pub(crate) fn format_jre_read_path_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取 JRE 路径失败：{err}"),
        Locale::ZhTw => format!("讀取 JRE 路徑失敗：{err}"),
        Locale::En => format!("Failed to read JRE archive path: {err}"),
    }
}

pub(crate) fn format_fetch_java_info_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("获取 Java 运行时信息失败：{err}"),
        Locale::ZhTw => format!("取得 Java 執行階段資訊失敗：{err}"),
        Locale::En => format!("Failed to fetch Java runtime metadata: {err}"),
    }
}

pub(crate) fn format_parse_java_info_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析 Java 运行时信息失败：{err}"),
        Locale::ZhTw => format!("解析 Java 執行階段資訊失敗：{err}"),
        Locale::En => format!("Failed to parse Java runtime metadata: {err}"),
    }
}

pub(crate) fn format_create_java_staging_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建 Java 运行时暂存目录失败：{err}"),
        Locale::ZhTw => format!("建立 Java 執行階段暫存目錄失敗：{err}"),
        Locale::En => format!("Failed to create Java runtime staging directory: {err}"),
    }
}

pub(crate) fn format_create_java_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建 Java 运行时目录失败：{err}"),
        Locale::ZhTw => format!("建立 Java 執行階段目錄失敗：{err}"),
        Locale::En => format!("Failed to create Java runtime directory: {err}"),
    }
}

pub(crate) fn format_install_java_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("安装 Java 运行时失败：{err}"),
        Locale::ZhTw => format!("安裝 Java 執行階段失敗：{err}"),
        Locale::En => format!("Failed to install Java runtime: {err}"),
    }
}

pub(crate) fn format_jre_java_version_too_old(major: u32, banner: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("检测到 Java {major}（{banner}），ZQL 需要 Java 17 或更高版本"),
        Locale::ZhTw => format!("偵測到 Java {major}（{banner}），ZQL 需要 Java 17 或更高版本"),
        Locale::En => {
            format!("Detected Java {major} ({banner}), but ZQL requires Java 17 or newer")
        }
    }
}

pub(crate) fn format_jre_probe_exec_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("无法执行导入的 java 程序（请检查操作系统与 CPU 架构是否匹配）：{err}")
        }
        Locale::ZhTw => {
            format!("無法執行匯入的 java 程式（請檢查作業系統與 CPU 架構是否相符）：{err}")
        }
        Locale::En => {
            format!("Failed to run imported java executable (verify OS and CPU architecture match): {err}")
        }
    }
}

pub(crate) fn format_jre_probe_unrecognized(detail: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("导入的 java 程序未返回有效的 Java 17+ 版本信息：{detail}"),
        Locale::ZhTw => format!("匯入的 java 程式未回傳有效的 Java 17+ 版本資訊：{detail}"),
        Locale::En => {
            format!("Imported java executable did not report a valid Java 17+ version: {detail}")
        }
    }
}

pub(crate) fn format_jre_copy_dir_failed(path: impl Display, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("复制 JRE 目录条目 {path} 失败：{err}"),
        Locale::ZhTw => format!("複製 JRE 目錄項目 {path} 失敗：{err}"),
        Locale::En => format!("Failed to copy JRE directory entry {path}: {err}"),
    }
}

pub(crate) fn format_jre_write_current_marker_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入 JRE 当前版本标记失败：{err}"),
        Locale::ZhTw => format!("寫入 JRE 目前版本標記失敗：{err}"),
        Locale::En => format!("Failed to write active JRE pointer file: {err}"),
    }
}

pub(crate) fn format_cannot_read_component_file(path: impl Display, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法读取组件文件 {path}：{err}"),
        Locale::ZhTw => format!("無法讀取元件檔案 {path}：{err}"),
        Locale::En => format!("Unable to read component file {path}: {err}"),
    }
}

pub(crate) fn format_read_component_file_failed(path: impl Display, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取组件文件 {path} 失败：{err}"),
        Locale::ZhTw => format!("讀取元件檔案 {path} 失敗：{err}"),
        Locale::En => format!("Failed to read component file {path}: {err}"),
    }
}

pub(crate) fn format_component_checksum_mismatch(expected: &str, actual: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("组件校验失败：期望 SHA-256 {expected}，实际为 {actual}"),
        Locale::ZhTw => format!("元件驗證失敗：預期 SHA-256 {expected}，實際為 {actual}"),
        Locale::En => {
            format!("Component checksum mismatch: expected SHA-256 {expected}, got {actual}")
        }
    }
}

pub(crate) fn format_create_component_dir_failed(
    parent: impl Display,
    err: impl Display,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建组件目录 {parent} 失败：{err}"),
        Locale::ZhTw => format!("建立元件目錄 {parent} 失敗：{err}"),
        Locale::En => format!("Failed to create component directory {parent}: {err}"),
    }
}

pub(crate) fn format_component_file_not_found(source: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("组件文件不存在：{source}"),
        Locale::ZhTw => format!("元件檔案不存在：{source}"),
        Locale::En => format!("Component file does not exist: {source}"),
    }
}

pub(crate) fn format_open_component_file_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("打开组件文件失败：{err}"),
        Locale::ZhTw => format!("開啟元件檔案失敗：{err}"),
        Locale::En => format!("Failed to open component file: {err}"),
    }
}

pub(crate) fn format_create_temp_component_file_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建临时组件文件失败：{err}"),
        Locale::ZhTw => format!("建立暫存元件檔案失敗：{err}"),
        Locale::En => format!("Failed to create temporary component file: {err}"),
    }
}

pub(crate) fn format_copy_component_file_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("复制组件文件失败：{err}"),
        Locale::ZhTw => format!("複製元件檔案失敗：{err}"),
        Locale::En => format!("Failed to copy component file: {err}"),
    }
}

pub(crate) fn format_flush_temp_component_file_failed(
    temp: impl Display,
    err: impl Display,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!("刷新临时组件文件 {temp} 失败：{err}"),
        Locale::ZhTw => format!("重新整理暫存元件檔案 {temp} 失敗：{err}"),
        Locale::En => format!("Failed to sync temporary component file {temp}: {err}"),
    }
}

pub(crate) fn format_write_component_file_failed(
    destination: impl Display,
    err: impl Display,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入组件文件 {destination} 失败：{err}"),
        Locale::ZhTw => format!("寫入元件檔案 {destination} 失敗：{err}"),
        Locale::En => format!("Failed to write component file {destination}: {err}"),
    }
}

pub(crate) fn format_cannot_read_selected_driver(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法读取所选驱动：{err}"),
        Locale::ZhTw => format!("無法讀取所選驅動程式：{err}"),
        Locale::En => format!("Unable to read selected driver: {err}"),
    }
}

pub(crate) fn format_cannot_read_jdbc_driver(source: impl Display, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法读取 JDBC 驱动 {source}：{err}"),
        Locale::ZhTw => format!("無法讀取 JDBC 驅動程式 {source}：{err}"),
        Locale::En => format!("Unable to read JDBC driver {source}: {err}"),
    }
}

pub(crate) fn format_read_jdbc_driver_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取 JDBC 驱动失败：{err}"),
        Locale::ZhTw => format!("讀取 JDBC 驅動程式失敗：{err}"),
        Locale::En => format!("Failed to read JDBC driver: {err}"),
    }
}

pub(crate) fn format_imported_jdbc_driver(db_type: DbType) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => format!("已导入 {db} JDBC 驱动"),
        Locale::ZhTw => format!("已匯入 {db} JDBC 驅動程式"),
        Locale::En => format!("Imported {db} JDBC driver"),
    }
}

pub(crate) fn format_create_component_staging_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建组件暂存目录失败：{err}"),
        Locale::ZhTw => format!("建立元件暫存目錄失敗：{err}"),
        Locale::En => format!("Failed to create component staging directory: {err}"),
    }
}

pub(crate) fn format_verifying_and_installing_component(label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("正在校验并安装{label}…"),
        Locale::ZhTw => format!("正在驗證並安裝{label}…"),
        Locale::En => format!("Verifying and installing {label}..."),
    }
}

pub(crate) fn format_downloading_component(label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("正在下载{label}…"),
        Locale::ZhTw => format!("正在下載{label}…"),
        Locale::En => format!("Downloading {label}..."),
    }
}

pub(crate) fn format_download_component_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("下载组件失败：{err}"),
        Locale::ZhTw => format!("下載元件失敗：{err}"),
        Locale::En => format!("Failed to download component: {err}"),
    }
}

pub(crate) fn format_download_component_http_failed(status: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("下载组件失败，HTTP 状态 {status}"),
        Locale::ZhTw => format!("下載元件失敗，HTTP 狀態 {status}"),
        Locale::En => format!("Failed to download component (HTTP status {status})"),
    }
}

pub(crate) fn format_create_download_staging_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建下载暂存目录失败：{err}"),
        Locale::ZhTw => format!("建立下載暫存目錄失敗：{err}"),
        Locale::En => format!("Failed to create download staging directory: {err}"),
    }
}

pub(crate) fn format_create_download_staging_file_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建下载暂存文件失败：{err}"),
        Locale::ZhTw => format!("建立下載暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to create download staging file: {err}"),
    }
}

pub(crate) fn format_read_download_component_failed(label: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取{label}失败：{err}"),
        Locale::ZhTw => format!("讀取{label}失敗：{err}"),
        Locale::En => format!("Failed to read {label}: {err}"),
    }
}

pub(crate) fn format_write_download_staging_failed(label: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入{label}暂存文件失败：{err}"),
        Locale::ZhTw => format!("寫入{label}暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to write {label} staging file: {err}"),
    }
}

pub(crate) fn format_downloading_component_progress(label: &str, amount: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("正在下载{label} · {amount}"),
        Locale::ZhTw => format!("正在下載{label} · {amount}"),
        Locale::En => format!("Downloading {label} · {amount}"),
    }
}

pub(crate) fn format_flush_download_staging_failed(label: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("刷新{label}暂存文件失败：{err}"),
        Locale::ZhTw => format!("重新整理{label}暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to flush {label} staging file: {err}"),
    }
}

pub(crate) fn format_persist_download_staging_failed(label: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("落盘{label}暂存文件失败：{err}"),
        Locale::ZhTw => format!("寫入磁碟{label}暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to finalize {label} staging file: {err}"),
    }
}

pub(crate) fn format_sync_download_staging_failed(label: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("同步{label}暂存文件失败：{err}"),
        Locale::ZhTw => format!("同步{label}暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to sync {label} staging file: {err}"),
    }
}

pub(crate) fn format_labeled_sha256_mismatch(label: &str, expected: &str, actual: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("{label} SHA-256 校验失败：期望 {expected}，实际为 {actual}"),
        Locale::ZhTw => format!("{label} SHA-256 驗證失敗：預期 {expected}，實際為 {actual}"),
        Locale::En => {
            format!("{label} SHA-256 checksum mismatch: expected {expected}, got {actual}")
        }
    }
}

// ── Driver routing, registry & unsupported diagnostics ───────────────────────

pub(crate) fn format_create_download_client_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建驱动组件下载客户端失败：{err}"),
        Locale::ZhTw => format!("建立驅動程式元件下載用戶端失敗：{err}"),
        Locale::En => format!("Failed to create driver component download client: {err}"),
    }
}

pub(crate) fn format_endpoint_note(host: &str, port: u16) -> String {
    match current_locale() {
        Locale::ZhCn => format!("（目标端点 {host}:{port}）"),
        Locale::ZhTw => format!("（目標端點 {host}:{port}）"),
        Locale::En => format!(" (target endpoint {host}:{port})"),
    }
}

pub(crate) fn format_component_prepare_failed(
    db_type: DbType,
    endpoint: &str,
    err_msg: &str,
) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => format!("{db}{endpoint} 连接组件准备失败：{err_msg}"),
        Locale::ZhTw => format!("{db}{endpoint} 連線元件準備失敗：{err_msg}"),
        Locale::En => {
            format!("Failed to prepare connection components for {db}{endpoint}: {err_msg}")
        }
    }
}

pub(crate) fn format_init_sql_failed(err_msg: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("初始化 SQL 执行失败：{err_msg}"),
        Locale::ZhTw => format!("初始化 SQL 執行失敗：{err_msg}"),
        Locale::En => format!("Initialization SQL execution failed: {err_msg}"),
    }
}

pub(crate) fn format_jdbc_missing_java(db_type: DbType, endpoint: &str) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => format!(
            "{db}{endpoint} 的 JDBC 连接组件尚未准备好 Java 17+ 运行时。请在驱动管理中安装所需组件。"
        ),
        Locale::ZhTw => format!(
            "{db}{endpoint} 的 JDBC 連線元件尚未備妥 Java 17+ 執行階段。請在驅動程式管理中安裝所需元件。"
        ),
        Locale::En => format!(
            "Java 17+ runtime is not ready for {db}{endpoint} JDBC connection components. Install the required components in Driver Management."
        ),
    }
}

pub(crate) fn format_jdbc_missing_bundled_agent(db_type: DbType, endpoint: &str) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => format!(
            "{db}{endpoint} 路由至通用 JDBC Agent，但应用资源中缺少 ZQL 自带的代理组件。请修复或重新安装 ZQL。"
        ),
        Locale::ZhTw => format!(
            "{db}{endpoint} 路由至通用 JDBC Agent，但應用程式資源中缺少 ZQL 內附的代理元件。請修復或重新安裝 ZQL。"
        ),
        Locale::En => format!(
            "{db}{endpoint} routes to the Generic JDBC Agent, but the bundled ZQL agent component is missing from application resources. Please repair or reinstall ZQL."
        ),
    }
}

pub(crate) fn format_external_agent_not_found(
    db_type: DbType,
    agents_dir: impl Display,
    db_code: &str,
    env_suffix: &str,
) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => format!(
            "{db} 已选择「独立原生 Agent」模式，但在 `{agents_dir}` 下未找到 `zql-agent-{db_code}`（亦可通过环境变量 `ZQL_AGENT_BIN_{env_suffix}` 指定路径）。若暂未部署独立原生 Agent，可切换为「自动」或「通用 JDBC Agent」。"
        ),
        Locale::ZhTw => format!(
            "{db} 已選擇「獨立原生 Agent」模式，但在 `{agents_dir}` 下找不到 `zql-agent-{db_code}`（亦可透過環境變數 `ZQL_AGENT_BIN_{env_suffix}` 指定路徑）。若尚未部署獨立原生 Agent，可切換為「自動」或「通用 JDBC Agent」。"
        ),
        Locale::En => format!(
            "{db} is configured for Standalone Native Agent mode, but `zql-agent-{db_code}` was not found under `{agents_dir}` (you may also set `ZQL_AGENT_BIN_{env_suffix}`). If no standalone native agent is deployed, switch to \"Auto\" or \"Generic JDBC Agent\"."
        ),
    }
}

pub(crate) fn format_h2_pg_compat_hint(base_msg: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "{base_msg}（如改用 H2 PostgreSQL 兼容模式 `jdbc:postgresql://host:5435/db` 可直连内置驱动）"
        ),
        Locale::ZhTw => format!(
            "{base_msg}（若改用 H2 PostgreSQL 相容模式 `jdbc:postgresql://host:5435/db` 可直連內建驅動程式）"
        ),
        Locale::En => format!(
            "{base_msg} (or use H2 PostgreSQL compatibility mode `jdbc:postgresql://host:5435/db` to connect directly via the built-in driver)"
        ),
    }
}

pub(crate) fn format_summary_external_agent_detected(name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("已检测到独立原生 Agent：{name}"),
        Locale::ZhTw => format!("已偵測到獨立原生 Agent：{name}"),
        Locale::En => format!("Standalone native agent detected: {name}"),
    }
}

pub(crate) fn format_action_hint_prepare_or_import_jar(jar_hint: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("可自动准备 {jar_hint}，也可以通过导入 JAR 安装"),
        Locale::ZhTw => format!("可自動準備 {jar_hint}，亦可透過匯入 JAR 安裝"),
        Locale::En => format!("Can auto-install {jar_hint}, or install via Import JAR"),
    }
}

pub(crate) fn format_summary_jdbc_missing_companions(loaded: &str, missing: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("通用 JDBC Agent 已就绪（已加载：{loaded}），缺少字符集扩展组件（{missing}）")
        }
        Locale::ZhTw => {
            format!("通用 JDBC Agent 已就緒（已載入：{loaded}），缺少字元集擴充元件（{missing}）")
        }
        Locale::En => format!(
            "Generic JDBC Agent ready (loaded: {loaded}); missing charset extension ({missing})"
        ),
    }
}

pub(crate) fn format_action_hint_missing_companions(missing: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("建议补全 {missing} 以支持 ZHS16GBK 等非 UTF-8 字符集，也可以通过导入 JAR 安装")
        }
        Locale::ZhTw => {
            format!("建議補齊 {missing} 以支援 ZHS16GBK 等非 UTF-8 字元集，亦可透過匯入 JAR 安裝")
        }
        Locale::En => format!(
            "Install {missing} to support non-UTF-8 charsets such as ZHS16GBK, or install via Import JAR"
        ),
    }
}

pub(crate) fn format_summary_jdbc_ready(loaded: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("通用 JDBC Agent 已就绪（已加载：{loaded}）"),
        Locale::ZhTw => format!("通用 JDBC Agent 已就緒（已載入：{loaded}）"),
        Locale::En => format!("Generic JDBC Agent ready (loaded: {loaded})"),
    }
}

pub(crate) fn format_driver_summary_probe_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("驱动摘要探测任务失败：{err}"),
        Locale::ZhTw => format!("驅動程式摘要探測任務失敗：{err}"),
        Locale::En => format!("Driver summary probe task failed: {err}"),
    }
}

pub(crate) fn format_endpoint_parsed(host: &str, port: u16, database: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("目标端点 {host}:{port}（库/服务：{database}）已解析。"),
        Locale::ZhTw => format!("目標端點 {host}:{port}（資料庫/服務：{database}）已解析。"),
        Locale::En => {
            format!("Parsed target endpoint {host}:{port} (database/service: {database}).")
        }
    }
}

pub(crate) fn format_endpoint_unrecognized(jdbc_url: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("连接地址「{jdbc_url}」格式未识别。"),
        Locale::ZhTw => format!("連線位址「{jdbc_url}」格式無法識別。"),
        Locale::En => format!("Unrecognized connection URL format \"{jdbc_url}\"."),
    }
}

pub(crate) fn format_driver_not_ready(db_type: DbType, endpoint_note: &str, hint: &str) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => format!("{db} 驱动未就绪：{endpoint_note} {hint}"),
        Locale::ZhTw => format!("{db} 驅動程式未就緒：{endpoint_note} {hint}"),
        Locale::En => format!("{db} driver is not ready: {endpoint_note} {hint}"),
    }
}

pub(crate) fn format_h2_embedded_diagnostic(jdbc_url: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "H2 嵌入式地址「{jdbc_url}」依赖 JVM 引擎。纯 Rust 版本支持通过 H2 PostgreSQL 兼容协议连接（`jdbc:postgresql://host:5435/db`），或改用内置零依赖的 SQLite（`jdbc:sqlite::memory:`）。"
        ),
        Locale::ZhTw => format!(
            "H2 嵌入式位址「{jdbc_url}」相依於 JVM 引擎。純 Rust 版本支援透過 H2 PostgreSQL 相容協定連線（`jdbc:postgresql://host:5435/db`），或改用內建零相依的 SQLite（`jdbc:sqlite::memory:`）。"
        ),
        Locale::En => format!(
            "Embedded H2 URL \"{jdbc_url}\" requires a JVM runtime. Pure Rust mode supports connecting via H2's PostgreSQL compatibility protocol (`jdbc:postgresql://host:5435/db`), or using built-in zero-dependency SQLite (`jdbc:sqlite::memory:`)."
        ),
    }
}

// ── ClickHouse / MSSQL / MySQL / PostgreSQL / SQLite formatters ──────────────

pub(crate) fn format_clickhouse_parse_url_failed(jdbc_url: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法解析 ClickHouse 地址：{jdbc_url}"),
        Locale::ZhTw => format!("無法解析 ClickHouse 位址：{jdbc_url}"),
        Locale::En => format!("Unable to parse ClickHouse URL: {jdbc_url}"),
    }
}

pub(crate) fn format_init_http_client_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("初始化 HTTP 客户端失败：{err}"),
        Locale::ZhTw => format!("初始化 HTTP 用戶端失敗：{err}"),
        Locale::En => format!("Failed to initialize HTTP client: {err}"),
    }
}

pub(crate) fn format_clickhouse_sql_timeout(timeout_secs: u64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("ClickHouse SQL 执行超时（超过 {timeout_secs} 秒）。"),
        Locale::ZhTw => format!("ClickHouse SQL 執行逾時（超過 {timeout_secs} 秒）。"),
        Locale::En => format!(
            "ClickHouse SQL execution timed out (exceeded {timeout_secs} {}).",
            en_plural(timeout_secs, "second", "seconds")
        ),
    }
}

pub(crate) fn format_clickhouse_http_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("ClickHouse HTTP 请求失败：{err}"),
        Locale::ZhTw => format!("ClickHouse HTTP 請求失敗：{err}"),
        Locale::En => format!("ClickHouse HTTP request failed: {err}"),
    }
}

pub(crate) fn format_clickhouse_read_timeout(timeout_secs: u64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("ClickHouse 响应读取超时（超过 {timeout_secs} 秒）。"),
        Locale::ZhTw => format!("ClickHouse 回應讀取逾時（超過 {timeout_secs} 秒）。"),
        Locale::En => format!(
            "ClickHouse response read timed out (exceeded {timeout_secs} {}).",
            en_plural(timeout_secs, "second", "seconds")
        ),
    }
}

pub(crate) fn format_clickhouse_read_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取 ClickHouse 响应失败：{err}"),
        Locale::ZhTw => format!("讀取 ClickHouse 回應失敗：{err}"),
        Locale::En => format!("Failed to read ClickHouse response: {err}"),
    }
}

pub(crate) fn format_clickhouse_http_status(status: impl Display, body: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("ClickHouse 返回 HTTP {status}：{body}"),
        Locale::ZhTw => format!("ClickHouse 回傳 HTTP {status}：{body}"),
        Locale::En => format!("ClickHouse returned HTTP {status}: {body}"),
    }
}

pub(crate) fn format_clickhouse_missing_param(needed_1based: usize, provided: usize) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!(
                "ClickHouse 参数数量不足：需要第 {needed_1based} 个参数，仅提供 {provided} 个。"
            )
        }
        Locale::ZhTw => {
            format!(
                "ClickHouse 參數數量不足：需要第 {needed_1based} 個參數，僅提供 {provided} 個。"
            )
        }
        Locale::En => format!(
            "Insufficient ClickHouse parameters: parameter #{needed_1based} required, only {provided} provided."
        ),
    }
}

pub(crate) fn format_clickhouse_parse_json_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析 ClickHouse JSONCompact 响应失败：{err}"),
        Locale::ZhTw => format!("解析 ClickHouse JSONCompact 回應失敗：{err}"),
        Locale::En => format!("Failed to parse ClickHouse JSONCompact response: {err}"),
    }
}

pub(crate) fn format_mssql_parse_url_failed(jdbc_url: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法解析 SQL Server 连接地址：{jdbc_url}"),
        Locale::ZhTw => format!("無法解析 SQL Server 連線位址：{jdbc_url}"),
        Locale::En => format!("Unable to parse SQL Server connection URL: {jdbc_url}"),
    }
}

pub(crate) fn format_mssql_tcp_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("SQL Server TCP 连接失败：{err}"),
        Locale::ZhTw => format!("SQL Server TCP 連線失敗：{err}"),
        Locale::En => format!("SQL Server TCP connection failed: {err}"),
    }
}

pub(crate) fn format_mssql_tds_handshake_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "SQL Server TDS 握手失败：{err}（若目标为旧版 TLS/域认证实例，可在连接设置中将驱动模式切换为「通用 JDBC Agent」并放入 mssql-jdbc 或 jTDS JAR）"
        ),
        Locale::ZhTw => format!(
            "SQL Server TDS 交握失敗：{err}（若目標為舊版 TLS/網域驗證執行個體，可在連線設定中將驅動程式模式切換為「通用 JDBC Agent」並放入 mssql-jdbc 或 jTDS JAR）"
        ),
        Locale::En => format!(
            "SQL Server TDS handshake failed: {err} (for legacy TLS or domain-authenticated instances, switch driver mode to \"Generic JDBC Agent\" and install an mssql-jdbc or jTDS JAR)"
        ),
    }
}

pub(crate) fn format_mssql_exec_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("SQL Server 执行失败：{err}"),
        Locale::ZhTw => format!("SQL Server 執行失敗：{err}"),
        Locale::En => format!("SQL Server execution failed: {err}"),
    }
}

pub(crate) fn format_mysql_parse_url_failed(jdbc_url: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法解析 MySQL 连接地址：{jdbc_url}"),
        Locale::ZhTw => format!("無法解析 MySQL 連線位址：{jdbc_url}"),
        Locale::En => format!("Unable to parse MySQL connection URL: {jdbc_url}"),
    }
}

pub(crate) fn format_mysql_connect_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("MySQL 连接失败：{err}"),
        Locale::ZhTw => format!("MySQL 連線失敗：{err}"),
        Locale::En => format!("MySQL connection failed: {err}"),
    }
}

pub(crate) fn format_mysql_tls_connect_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("MySQL TLS 连接失败：{err}"),
        Locale::ZhTw => format!("MySQL TLS 連線失敗：{err}"),
        Locale::En => format!("MySQL TLS connection failed: {err}"),
    }
}

pub(crate) fn format_mysql_exec_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("MySQL 执行失败：{err}"),
        Locale::ZhTw => format!("MySQL 執行失敗：{err}"),
        Locale::En => format!("MySQL execution failed: {err}"),
    }
}

pub(crate) fn format_init_tls_config_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("初始化 TLS 配置失败：{err}"),
        Locale::ZhTw => format!("初始化 TLS 設定失敗：{err}"),
        Locale::En => format!("Failed to initialize TLS configuration: {err}"),
    }
}

pub(crate) fn format_pg_parse_url_failed(jdbc_url: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法解析 PostgreSQL 连接地址：{jdbc_url}"),
        Locale::ZhTw => format!("無法解析 PostgreSQL 連線位址：{jdbc_url}"),
        Locale::En => format!("Unable to parse PostgreSQL connection URL: {jdbc_url}"),
    }
}

pub(crate) fn format_pg_tls_connect_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("PostgreSQL TLS 连接失败：{err}"),
        Locale::ZhTw => format!("PostgreSQL TLS 連線失敗：{err}"),
        Locale::En => format!("PostgreSQL TLS connection failed: {err}"),
    }
}

pub(crate) fn format_pg_connect_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("PostgreSQL 连接失败：{err}"),
        Locale::ZhTw => format!("PostgreSQL 連線失敗：{err}"),
        Locale::En => format!("PostgreSQL connection failed: {err}"),
    }
}

pub(crate) fn format_pg_cancelled_or_timeout(msg: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("PostgreSQL 语句已取消或超时：{msg}"),
        Locale::ZhTw => format!("PostgreSQL 陳述式已取消或逾時：{msg}"),
        Locale::En => format!("PostgreSQL statement cancelled or timed out: {msg}"),
    }
}

pub(crate) fn format_pg_db_error(code: &str, msg: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("PostgreSQL 错误 [{code}]：{msg}"),
        Locale::ZhTw => format!("PostgreSQL 錯誤 [{code}]：{msg}"),
        Locale::En => format!("PostgreSQL error [{code}]: {msg}"),
    }
}

pub(crate) fn format_pg_exec_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("PostgreSQL 执行失败：{err}"),
        Locale::ZhTw => format!("PostgreSQL 執行失敗：{err}"),
        Locale::En => format!("PostgreSQL execution failed: {err}"),
    }
}

pub(crate) fn format_pg_numeric_invalid_exp(raw: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的 NUMERIC 指数：{raw}"),
        Locale::ZhTw => format!("無效的 NUMERIC 指數：{raw}"),
        Locale::En => format!("Invalid NUMERIC exponent: {raw}"),
    }
}

pub(crate) fn format_pg_numeric_invalid_value(raw: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的 NUMERIC 数值：{raw}"),
        Locale::ZhTw => format!("無效的 NUMERIC 數值：{raw}"),
        Locale::En => format!("Invalid NUMERIC value: {raw}"),
    }
}

pub(crate) fn format_pg_param_adapt_failed(idx_1based: usize, msg: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("PostgreSQL 第 {idx_1based} 个参数类型适配失败：{msg}"),
        Locale::ZhTw => format!("PostgreSQL 第 {idx_1based} 個參數型別配接失敗：{msg}"),
        Locale::En => format!("Failed to adapt PostgreSQL parameter #{idx_1based}: {msg}"),
    }
}

pub(crate) fn format_pg_int_out_of_range(n: i64, pg_type: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("整数 {n} 超出 {pg_type} 范围"),
        Locale::ZhTw => format!("整數 {n} 超出 {pg_type} 範圍"),
        Locale::En => format!("Integer {n} is out of range for {pg_type}"),
    }
}

pub(crate) fn format_pg_parse_type_with_err(raw: &str, pg_type: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法将 '{raw}' 解析为 {pg_type}：{err}"),
        Locale::ZhTw => format!("無法將 '{raw}' 解析為 {pg_type}：{err}"),
        Locale::En => format!("Cannot parse '{raw}' as {pg_type}: {err}"),
    }
}

pub(crate) fn format_pg_parse_type_failed(raw: &str, pg_type: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法将 '{raw}' 解析为 {pg_type}"),
        Locale::ZhTw => format!("無法將 '{raw}' 解析為 {pg_type}"),
        Locale::En => format!("Cannot parse '{raw}' as {pg_type}"),
    }
}

pub(crate) fn format_sqlite_open_failed(path: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法打开 SQLite 数据库「{path}」：{err}"),
        Locale::ZhTw => format!("無法開啟 SQLite 資料庫「{path}」：{err}"),
        Locale::En => format!("Failed to open SQLite database \"{path}\": {err}"),
    }
}

pub(crate) fn format_sqlite_spawn_worker_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法启动 SQLite 工作线程：{err}"),
        Locale::ZhTw => format!("無法啟動 SQLite 背景工作執行緒：{err}"),
        Locale::En => format!("Failed to start SQLite worker thread: {err}"),
    }
}

pub(crate) fn format_sqlite_exec_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("SQLite 执行失败：{err}"),
        Locale::ZhTw => format!("SQLite 執行失敗：{err}"),
        Locale::En => format!("SQLite execution failed: {err}"),
    }
}

// ── SSH tunnel, pool & connection test formatters ────────────────────────────

pub(crate) fn format_ssh_connect_timeout(host: &str, port: u16) -> String {
    match current_locale() {
        Locale::ZhCn => format!("连接 SSH 跳板机 {host}:{port} 超时。"),
        Locale::ZhTw => format!("連線 SSH 跳板機 {host}:{port} 逾時。"),
        Locale::En => format!("Timed out connecting to SSH bastion {host}:{port}."),
    }
}

pub(crate) fn format_ssh_connect_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("连接 SSH 跳板机失败（或主机指纹不匹配）：{err}"),
        Locale::ZhTw => format!("連線 SSH 跳板機失敗（或主機指紋不符）：{err}"),
        Locale::En => {
            format!("Failed to connect to SSH bastion (or host fingerprint mismatch): {err}")
        }
    }
}

pub(crate) fn format_ssh_auth_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("SSH 跳板机认证失败：{err}"),
        Locale::ZhTw => format!("SSH 跳板機驗證失敗：{err}"),
        Locale::En => format!("SSH bastion authentication failed: {err}"),
    }
}

pub(crate) fn format_ssh_bind_local_port_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("绑定本地 SSH 隧道监听端口失败：{err}"),
        Locale::ZhTw => format!("繫結本機 SSH 通道監聽連接埠失敗：{err}"),
        Locale::En => format!("Failed to bind local SSH tunnel listening port: {err}"),
    }
}

pub(crate) fn format_ssh_read_local_port_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取本地隧道端口失败：{err}"),
        Locale::ZhTw => format!("讀取本機通道連接埠失敗：{err}"),
        Locale::En => format!("Failed to read local tunnel port: {err}"),
    }
}

pub(crate) fn format_pool_exhausted(conn_name: &str, max_size: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "连接「{conn_name}」的连接池已满（上限 {max_size}），请稍后重试或调大连接池上限。"
        ),
        Locale::ZhTw => format!(
            "連線「{conn_name}」的連線池已滿（上限 {max_size}），請稍後重試或調高連線池上限。"
        ),
        Locale::En => format!(
            "Connection pool for \"{conn_name}\" is exhausted (limit {max_size}); retry later or increase the pool limit."
        ),
    }
}

pub(crate) fn format_max_active_pools_reached(max_pools: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("已达到最大活动连接池数量上限（{max_pools}）。"),
        Locale::ZhTw => format!("已達到最大活動連線池數量上限（{max_pools}）。"),
        Locale::En => format!("Maximum number of active connection pools ({max_pools}) reached."),
    }
}

pub(crate) fn format_ssh_tunnel_parse_url_failed(jdbc_url: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("启用 SSH 隧道时无法解析目标库地址：{jdbc_url}"),
        Locale::ZhTw => format!("啟用 SSH 通道時無法解析目標資料庫位址：{jdbc_url}"),
        Locale::En => format!("Unable to parse target database URL for SSH tunnel: {jdbc_url}"),
    }
}

pub(crate) fn format_connection_test_ok(product_name: &str, product_version: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("连接成功：{product_name} {product_version}"),
        Locale::ZhTw => format!("連線成功：{product_name} {product_version}"),
        Locale::En => format!("Connection succeeded: {product_name} {product_version}"),
    }
}

pub(crate) fn format_agent_send_timeout(driver_label: &str, timeout_secs: u64) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "向外部驱动代理 {driver_label} 写入请求超时（超过 {timeout_secs} 秒），代理进程已回收。"
        ),
        Locale::ZhTw => format!(
            "向外部驅動程式代理 {driver_label} 寫入請求逾時（超過 {timeout_secs} 秒），代理程序已回收。"
        ),
        Locale::En => format!(
            "Timed out writing request to external driver agent {driver_label} (exceeded {timeout_secs} {}); agent process terminated.",
            en_plural(timeout_secs, "second", "seconds")
        ),
    }
}

pub(crate) fn format_clickhouse_response_too_large(max_mib: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "ClickHouse 响应体超过单次查询内存安全上限（{max_mib} MiB），请添加 LIMIT 或缩小查询范围。"
        ),
        Locale::ZhTw => format!(
            "ClickHouse 回應主體超過單次查詢記憶體安全上限（{max_mib} MiB），請加上 LIMIT 或縮小查詢範圍。"
        ),
        Locale::En => format!(
            "ClickHouse response body exceeded the {max_mib} MiB safety limit; add a LIMIT clause or narrow the query."
        ),
    }
}

pub(crate) fn format_oceanbase_mode_mismatch(expected: DbType, detected_mode: &str) -> String {
    let loc = current_locale();
    let exp_label = expected.label_for(loc);
    let suggested = match expected {
        DbType::OceanBaseMySql => DbType::OceanBaseOracle.label_for(loc),
        _ => DbType::OceanBaseMySql.label_for(loc),
    };
    match loc {
        Locale::ZhCn => format!(
            "OceanBase 租户兼容模式不匹配：当前连接配置为「{exp_label}」，但目标租户为 {detected_mode} 模式，请改选「{suggested}」。"
        ),
        Locale::ZhTw => format!(
            "OceanBase 租戶相容模式不符：目前連線設定為「{exp_label}」，但目標租戶為 {detected_mode} 模式，請改選「{suggested}」。"
        ),
        Locale::En => format!(
            "OceanBase tenant compatibility mode mismatch: connection is configured as \"{exp_label}\", but target tenant runs in {detected_mode} mode; select \"{suggested}\" instead."
        ),
    }
}

pub(crate) fn format_pg_timestamptz_missing_tz(raw: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("无法将 '{raw}' 解析为 TIMESTAMPTZ：缺少显式时区偏移（例如 Z 或 +08:00）。")
        }
        Locale::ZhTw => {
            format!("無法將 '{raw}' 解析為 TIMESTAMPTZ：缺少明確時區位移（例如 Z 或 +08:00）。")
        }
        Locale::En => format!(
            "Cannot parse '{raw}' as TIMESTAMPTZ: explicit timezone offset (e.g., Z or +08:00) is required."
        ),
    }
}
