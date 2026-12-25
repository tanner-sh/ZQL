# ZQL 架构与跨 Crate 契约

> 对照基线为 `2ba0cf3` 及[本轮审查修复](reviews/2026-12-21-review-fixes.md) · 面向 ZQL 12-crate 工作区的现行架构约束与跨边界协议说明。
>
> 结构体字段与建表 SQL 细节以对应源码为单一事实源，本文只固化**依赖方向、不变量、字节级编码协议、能力矩阵与接口契约**。

---

## 1. 工作区拓扑与严格无环依赖

全仓统一使用 **Rust Edition 2024**，界面依赖统一通过根 `Cargo.toml` 锁定 `gpui-kit = "1.1.0"`（启用 `gpui-pre`、`component`、`assets`、`tree-sitter`；JSON 高亮与诊断状态色复用内置 `tree-sitter` 子模块，SQL 语法高亮由 `zql-ui-shell::sql_highlighter` 纯 Rust 11 方言增量状态机提供，不引入 `tree-sitter-sequel` 静态语法表）。以下依赖表已逐项核对各 crate 的 `Cargo.toml`：

| Crate | 允许依赖的工作区 Crate | 核心职责与主要导出 |
| --- | --- | --- |
| `zql-core` | *(无)* | 零 I/O 领域模型、93 个 `ErrorCode`、`ZqlError`/`ZqlResult`、`ExecutionGuard`、HMAC 行定位与游标编解码、外键拓扑排序、JOIN 推断、未知对象检测、ER 布局、6 格式导出 |
| `zql-store` | `zql-core` | 本地 SQLite WAL 仓库（34 张业务表 + 1 张 `schema_migrations`）、`CryptoService`、`ConfigArchiveCrypto`、`AuditChain`、`AuditAlertDispatcher`、`PreferencesStore`、`AppHome` |
| `zql-dialects` | `zql-core` | `DatabaseDialect`、`SchemaObjectSql`、`DialectRegistry`、11 种方言 + `DefaultDialect`、SQL 拆分/分类/格式化、`:param` 绑定、结果下推改写、JOIN 挖掘、跨方言类型映射 |
| `zql-engine` | `zql-core`, `zql-store`, `zql-dialects` | `EngineHub`、数据库驱动工厂（`open_session`）、连接池、`russh` SSH 隧道、`moka` 元数据缓存，以及 SQL、事务、数据编辑、导入、表设计、可编程对象、会话服务 |
| `zql-ops` | `zql-core`, `zql-store`, `zql-dialects`, `zql-engine` | `AppServices`、`OpsHub`、`BackgroundCoordinator`（RAII 守卫）、备份存储适配器、备份/恢复、流式 SQL 文件执行、定时查询、结构/数据对比、快照、检索、传输、`.zqlpkg` 迁移引擎 |
| `zql-server` | `zql-core`, `zql-store`, `zql-dialects`, `zql-engine`, `zql-ops` | `ZqlServer`、`ZqlServerConfig`、`/api/*` REST 路由、`/mcp` Streamable HTTP（20 工具）、会话/PAT/MCP 鉴权、`cli-endpoint.json` 生命周期管理 |
| `zql-cli` | `zql-core` | 独立 `zql` 可执行程序：10 个顶层子命令、交互式 REPL、Profile 配置与 HTTP 客户端 |
| `zql-ui-shell` | `zql-core`, `zql-store` | `ThemeTokens`、尺寸常量、纯 Rust 11 方言增量 SQL 高亮器（`ZqlSqlHighlighter` / `configure_sql_editor` / `SqlHighlightHandle`）、`AppState`、`WorkbenchEvent`、顶栏、资源管理器、文档标签栏、状态栏、命令面板、对象检索与通用弹窗 |
| `zql-ui-sql` | `zql-core`, `zql-store`, `zql-dialects`, `zql-engine`, `zql-ui-shell` | `SqlWorkspaceView`、`SqlEditorView`、`ResultGridView`、`ExplainInsightsView`、`CommandConsoleView` 及历史/片段/文件抽屉 |
| `zql-ui-table` | `zql-core`, `zql-engine`, `zql-ui-shell` | `TableWorkspaceView`、`EditableTableView`、`TableQueryBuilderDrawer`、`ObjectDetailView`、`TableDefinitionEditorView`、`SchemaObjectView`、`RoutineInvokeModal` |
| `zql-ui-mgmt` | `zql-core`, `zql-store`, `zql-engine`, `zql-ops`, `zql-ui-shell` | `ManagementDrawerView`（4 大分组、17 个管理分区定义）与 `AccessTokenModal` |
| `zql-app` | 除 `zql-cli` 外全部内部 Crate | 桌面入口：安装 `rustls::crypto::ring` 提供者、单实例锁、启动嵌入式 `ZqlServer`、30 秒 Cron 调度、`RootWorkbenchView` 组合与退出保护 |

**依赖边界硬约束**：
- `zql-core` 绝不引入 I/O、网络或异步运行时。
- `zql-ui-sql`、`zql-ui-table`、`zql-ui-mgmt` 之间禁止横向互相依赖，全部通过 `zql-ui-shell` 的 `Entity<AppState>` 与 `WorkbenchEvent` 协作。
- `zql-cli` 不直接依赖本地引擎或数据库驱动，所有操作均经 HTTP 调用 `zql-server`。

---

## 2. 核心领域与安全门禁

本节覆盖 `zql-core` 与 `zql-dialects` 的稳定领域契约。

### 2.1 错误码与核心枚举
- **错误模型**（`crates/zql-core/src/error.rs`）：共定义 **93** 个稳定 `ErrorCode` 变体，统一封装为 `ZqlError { status, code, message, confirmation_text, statements, details }`。变更或新增错误码不得破坏既有错误码枚举名与 HTTP 状态语义。
- **核心枚举**（`crates/zql-core/src/enums.rs`）：涵盖 11 种 `DbType`、3 种 `Environment`（`dev`/`test`/`prod`）、`NamespaceKind`、`SchemaObjectKind`（6 类）、`SchemaObjectOperation`、`ExportFormat`（6 种）、`ImportConflictMode`、`ConnectionPermission`、`McpAccessLevel`、`ManagementSection`（18 项）等。

### 2.2 统一安全门禁 `ExecutionGuard`
位于 `crates/zql-core/src/guard.rs`，所有 SQL 执行、行编辑、DDL、导出/导入、恢复与迁移必须按顺序通过三道校验：
1. **只读阻断（`check_readonly`）**：`connection.readonly == true` 且 `kind != StatementKind::Query` 时，直接返回 `403 ReadonlyConnection`。
2. **生产确认（`check_production`）**：`connection.environment == Environment::Prod` 时，必须传入与 `connection.name` **完全相等**的确认文本，否则返回 `409 ProductionConfirmationRequired` 并附带 `confirmation_text`。
3. **无条件变更拦截（`check_unscoped_mutations`）**：若包含缺少顶层 `WHERE` 的 `UPDATE`/`DELETE` 语句且未显式二次确认，返回 `409 UnscopedMutationConfirmationRequired` 并返回问题语句列表。

### 2.3 行定位与游标编解码
- 行内编辑使用 `RowLocatorCodec` 生成带 HMAC-SHA256 签名的不透明行定位符，防止篡改主键条件；提交时执行乐观并发检查，行内容变化时返回冲突与线上最新数据。
- 表浏览分页使用 `TableCursorCodec` 编码 Keyset 游标。

### 2.4 方言抽象（`zql-dialects`）
所有数据库差异（标识符转义、分页改写、`EXPLAIN`、DDL 生成、多行 `VALUES`、导入冲突子句、活跃/阻塞会话查询、Oracle 编译错误与 `DBMS_OUTPUT`、脚本分隔符、跨方言类型映射）统一收敛于 `DatabaseDialect` 与 `SchemaObjectSql` trait，禁止在引擎或 UI 层散落硬编码 `match db_type` 拼接方言 SQL。

---

## 3. 本地存储、加密与审计哈希链

本节覆盖 `zql-store` 的本地 SQLite 元数据库与加密/审计协议。

### 3.1 元数据库边界（`data/zql.db`）
本地 SQLite 以 WAL 模式运行，由 `crates/zql-store/src/migrations.rs` 管理 **34 张业务表**（外加 1 张内部 `schema_migrations`），按领域分为：
- **连接与连接池（2）**：`db_connection`、`remote_pool_settings`
- **SQL 开发与关系（6）**：`sql_history`、`sql_snippet`、`sql_file_execution`、`sql_command_job`、`sql_command_log`、`table_relation`
- **备份、恢复与定时任务（8）**：`storage_profile`、`backup_task`、`backup_task_table`、`backup_history`、`restore_upload`、`restore_job`、`scheduled_query`、`scheduled_query_run`
- **快照与异构迁移（5）**：`schema_snapshot`、`schema_snapshot_target`、`migration_artifact`、`migration_job`、`migration_item`
- **MCP 治理（4）**：`mcp_settings`、`mcp_agent`、`mcp_agent_connection`、`mcp_allowed_origin`
- **用户、权限与访问令牌（7）**：`app_user`、`app_user_group`、`app_user_group_member`、`connection_access_policy`、`connection_access_grant`、`app_access_token`、`app_access_token_connection`
- **防篡改审计（2）**：`audit_log`、`audit_chain_state`

> 严禁在本地元数据库中持久化目标业务表数据。

### 3.2 主密钥与加密协议（`crates/zql-store/src/crypto.rs`）
- **主密钥派生**：`key = SHA-256(master_key_material.as_bytes())`（32 字节），密文采用 12 字节随机 IV + `AES-256-GCM` → `Base64(IV || ciphertext || tag)`。
- **主密钥加载优先级**：
  1. 环境变量 `ZQL_MASTER_KEY`（非空时优先，适用于无头/隔离测试）；
  2. `<home>/secrets/zql-master.key`；
  3. 系统钥匙串（服务名 `"ZQL"`，账号 `"master-key"`，当启用钥匙串时）；
  4. 生成 32 字节随机十六进制密钥，尽力写入钥匙串并落盘 `<home>/secrets/zql-master.key`。
- **加密配置归档（`ConfigArchiveCrypto`）**：格式 `"zql-config-archive"` v1，`PBKDF2-HMAC-SHA256`（210,000 次迭代，16 字节盐，口令至少 12 位）+ `AES-256-GCM`（序列化头部作为 AAD）。

### 3.3 防篡改审计哈希链（`crates/zql-store/src/audit.rs`）
每条审计事件哈希为 `hex(SHA-256(field_0 || ... || field_10))`，按固定顺序编码 11 个可选 UTF-8 字段：
`[previous_hash, actor, action, connection_id, target, detail, remote_address, forwarded_for, user_agent, request_id, created_at_ms]`。
- `None` → 单字节 `0xFF`
- `Some(s)` → 大端 `u32` 字节长度（`(len as u32).to_be_bytes()`）后接 `s.as_bytes()`

该二进制编码与历史审计链保持字节级一致，**修改字段顺序或编码格式属于破坏性变更**。

---

## 4. 驱动矩阵、引擎与运维服务

本节覆盖 `zql-engine` 与 `zql-ops` 的驱动、连接池、存储适配器与后台任务契约。

### 4.1 数据库驱动实现矩阵（按成熟度分级）

驱动路由与运行时探测源码位于 `crates/zql-engine/src/drivers/mod.rs`、`registry.rs` 与 `agent.rs`（决策见 [ADR-0004](adr/0004-tiered-driver-and-agent-architecture.md)）。主程序构建期始终保持 100% 纯 Rust 零外部编译依赖；外置代理与厂商 JAR 存放于 `<ZQL_HOME>/drivers/agents/` 与 `<ZQL_HOME>/drivers/jdbc/`，连接可通过 `driverMode`（`auto` / `native` / `external-agent` / `jdbc-agent`）覆盖路由：

| `DbType` | 分级（`DriverTier`） | 方言支持 | 默认驱动路由与降级说明 |
| --- | --- | --- | --- |
| `sqlite` | Tier 1（`native`） | 完整 | 原生内置（`rusqlite` bundled），零外部依赖 |
| `postgresql` | Tier 1（`native`） | 完整 | 原生内置（`tokio-postgres` + `rustls`），支持 TLS、`CancelToken` 与 SSH 隧道 |
| `mysql` / `mariadb` / `oceanbase-mysql` | Tier 1（`native`） | 完整 | 原生内置（`mysql_async` + `rustls`），取消/超时时触发 `KILL QUERY` |
| `sqlserver` | Tier 1（`native`） | 完整 | 原生内置（`tiberius` + `rustls`）；老旧 TLS/域认证可按需切换 `jdbc-agent` 兼容降级 |
| `clickhouse` | Tier 1（`native`） | 完整 | 原生内置（HTTP `reqwest` + `rustls`） |
| `oracle` / `oceanbase-oracle` | Tier 2（`sidecar-native`） | 完整 | `auto` 优先检测独立原生二进制 Agent（`zql-agent-oracle` 插件位），未部署时自动路由至通用 JDBC Agent（按需准备厂商 JAR）；均未就绪时返回 `501` 诊断 |
| `dm`（达梦 DM8） | Tier 3（`jdbc-agent`） | 完整 | 经隔离进程 `zql-jdbc-agent.jar` 动态加载 `DmJdbcDriver18.jar`；未就绪时返回 `501` 诊断 |
| `h2` | Tier 3（`jdbc-agent`） | 完整 | 传入 `postgresql://` 或 `jdbc:postgresql:` 时复用 Tier 1 PostgreSQL 驱动；嵌入式 URL（`jdbc:h2:mem:` / `file:`）自动路由至通用 JDBC Agent（加载 `h2-*.jar`），未就绪返回 `501` 诊断 |

> 进程外代理统一通过 `stdin`/`stdout` 换行分隔 JSON-RPC 2.0 协议通信，凭据仅经 `stdin` 传递；`ExecutionGuard`、审计链与 `russh` SSH 隧道端口重写仍在 `zql-engine` 主进程统一强制执行。独立通用代理源码位于 `agents/jdbc-agent/`（未纳入 Rust Workspace 构建）。

#### 4.1.1 Agent 组件准备与导入

标准安装包内置 ZQL 自有的 `zql-jdbc-agent.jar`。连接需要 JDBC 代理时，ZQL 在 `<ZQL_HOME>/drivers/` 内按需管理 Java 17 JRE 与厂商 JDBC JAR，优先使用已安装组件，缺少时通过受控 HTTPS 组件源自动下载。H2、Oracle（含 `orai18n` 字符集扩展以支持 `ZHS16GBK` 等非 UTF-8 字符集）、OceanBase Oracle 模式、达梦和 SQL Server 的 JDBC 驱动从 Maven Central 下载，坐标、版本与 SHA-256 固定在 `crates/zql-engine/src/drivers/components.rs`。内置原生连接不触发组件下载。

连接表单只显示模式选择与管理入口。桌面「驱动管理」按数据库显示可安装版本或已安装文件。手动安装以 `OperationKind::DriverInstall` 注册后台任务，支持查看进度、取消和重试。手动安装和首次连接共用引擎中的安装锁，锁内重新检测并复用组件。安装结束后刷新管理页，返回连接表单时保留草稿。

桌面「导入 JAR」用系统文件选择器读取本地文件，根据包内驱动类识别厂商，文件名无法匹配时使用驱动前缀和摘要生成安装名。未识别到支持的驱动类时拒绝导入。仅应导入可信来源的驱动。

用户也可以通过 `/api/system/drivers/import` 导入 JDBC JAR。导入文件先写入暂存目录，校验 JAR 格式与可选 SHA-256 后原子安装到 ZQL 驱动目录。Java 可执行文件通过绝对路径传给外置 Agent，JDBC 目录通过 `--drivers-dir` 传入，禁止修改 `PATH`、`JAVA_HOME` 或 `CLASSPATH`。

组件下载与导入失败时保留既有版本，不得静默切换到系统目录或未校验的任意 JAR。Oracle、达梦等厂商驱动的自动来源必须具备合法分发授权或企业镜像配置。

安装脚本 `agents/install_agents.sh` 默认跳过未启用 OCI、DPI 的诊断代理，保留既有安装。显式选择原生代理仍按既有路径解析。JDBC 热重载将打开中的会话计入引用。代理完整读取 BLOB、CLOB、NCLOB，单值超过 16 MiB 二进制或 16 × 1024 × 1024 个字符时返回错误，不将预览写入备份。

### 4.2 连接池、SSH 隧道与会话生命周期
- 归档覆盖在存储事务提交后按连接 ID 逐出旧池，并清理元数据、关系缓存。运行时的 `AppServices::import_config_archive*` 为异步调用。连接借用和事务执行均复核配置，旧事务不得继续执行或提交，仍可回滚。
- 初始化 SQL 限于 `crates/zql-engine/src/execution_policy.rs` 列明的会话设置。切换命名空间失败则停止执行，未能恢复命名空间的会话退出连接池。
- 普通池化执行拒绝事务控制。整段托管脚本允许保存点，拒绝改变外层事务边界的语句。提交和回滚以驱动确认结果为准。后台托管脚本遇错即停止，避免数据库自动回滚后在事务外继续写入。`CONTINUE` 仅适用于自动提交。
- SSH 隧道基于纯 Rust `russh`，绑定到连接池条目生命周期；开启隧道后自动重写目标连接串 `host:port` 为本地回环临时端口。
- 会话若因取消或超时导致线协议不同步（`DbSession::is_broken() == true`），必须直接丢弃，禁止归还空闲池。

### 4.3 备份存储适配器矩阵

适配器源码位于 `crates/zql-ops/src/storage.rs`：

| 存储类型 | 实现类 | 真实行为 |
| --- | --- | --- |
| `LOCAL` | `LocalBackupStorage` | 本地目录原子上传/下载/列举/删除 |
| `SFTP` | `SftpBackupStorage` | 原生 `russh-sftp` |
| `FTP` / `FTPS` | `FtpBackupStorage` | 原生 `suppaftp`（`tokio-rustls-ring`） |
| `SMB` | `NetworkStorage` + `smb2` | 填写 `smbShare` 后直连 SMB 2/3，默认 TCP 445。支持用户名、密码和可选 `smbDomain`，关闭 DFS 转介 |
| `NFS` | `NetworkStorage` + `nfs3_client` | 填写绝对导出路径 `nfsExportPath` 后直连 NFSv3，默认 TCP 2049。通过 TCP 111 的 rpcbind 发现 mountd，也支持同端口 MOUNT |
| `SMB` / `NFS` 挂载兼容 | `MountBackedStorage` | 对应共享名或导出路径留空时，使用已有本机绝对目录。用户负责确认目录已挂载，目录不可用返回 `501` |

在「备份与恢复 → 文件服务」配置直连时，`basePath` 是共享或导出内已有的子目录。留空或填写 `/` 访问根目录。即使同名本机目录存在也只访问远端。**旧挂载配置若同时填写了共享名或导出路径，升级前请清空对应字段以继续使用挂载目录。**

- NFS 使用非特权源端口和 AUTH_SYS。默认 `nfsUid`、`nfsGid` 均为 65534，`nfsGroups` 可传最多 16 个附加组。仅在可信网络使用，服务端需允许该客户端及源端口。要求保留端口或其他认证方式的环境可沿用系统挂载。
- 直连只接受普通文件名。上传分块写入同目录的唯一暂存文件，完成后原子改名，下载先写本机临时文件。连接失败不会切换成本机写入。连接测试检查目录可读性，写入权限由实际上传验证。
- 桌面日志屏蔽 `smb2` 底层原始记录，保留适配器的脱敏错误。GPUI 仅过滤 `gpui-component` 探测虚构等宽字体产生的特定警告，真实字体加载错误仍可见。

### 4.4 后台任务与迁移引擎
- 按份数保留备份时只计具备产物的成功记录。同址上传不删除最终文件。逻辑覆盖恢复解析完整限定名，不能确定目标时拒绝自动删表。原生 MySQL 客户端不支持追加模式。
- 在线直迁和重试在修改目标前比较源表集合和映射后的目标表集合。校验阶段仍登记在后台协调器中。读取失败的迁移包不发布。源与目标的生产连接名分别核对，确认值不写入任务选项。
- 大文件执行接收可选 `schemaName`，先激活命名空间再执行。定时查询和桌面完整导出上限为 100000 行，超限不写文件，不清理旧产物。
- 所有长耗时操作（备份、恢复、大 SQL 文件执行、数据导出/传输、异构迁移）均通过 `BackgroundCoordinator` 登记并配合 `CancellationToken` 与 RAII 守卫管理活跃状态，供状态栏与退出保护查询。
- 异构迁移支持在线直连与 `.zqlpkg` v1 二进制归档，支持 `L1` / `L2` / `L3_FULL_HASH` 分级校验。

---

## 5. 嵌入式服务端、MCP 与 CLI 契约

本节覆盖 `zql-server` 与 `zql-cli` 的通信与鉴权契约。

### 5.1 本地端点发现（`<home>/runtime/cli-endpoint.json`）
`zql-server` 绑定 `127.0.0.1:<port>`（默认 `15173`，端口被占时回退临时端口）后以 `0600` 权限原子写入：
```json
{ "pid": 12345, "port": 15173, "version": "1.0.3", "startedAt": "2026-12-20T00:00:00Z" }
```
服务关闭或句柄 `Drop` 时由 `EndpointFileGuard` 清理该文件。

### 5.2 鉴权模型（`crates/zql-server/src/auth.rs`）
- 支持桌面无鉴权模式（`AuthMode::Disabled`）与本地账号模式（`AuthMode::Local`）。
- 凭证类型包括 Web 会话 Cookie（`zql_session` + `x-csrf-token`，默认 12 小时 TTL）、个人访问令牌（`zql_pat_*`）与 MCP Agent 密钥（`zql_mcp_*`）。
- **硬性隔离**：PAT 严禁访问管理员与令牌管理接口（`AuthContext::require_non_pat` 返回 `403`）。

### 5.3 嵌入式 MCP Server（`/mcp`，Streamable HTTP）
- 鉴权：`Authorization: Bearer <agent_api_key>` 核对 `mcp_agent.key_hash`，并校验 `Origin` 白名单与会话 TTL（过期返回 `404 SessionRequired` 要求重新 `initialize`）。
- **协议约束**：结构化工具响应必须显式序列化所有字段（包含 `null`，禁止省略 `None` 键）；失败统一返回 `[ERROR_CODE] 中文说明`。
- **完整 20 个工具清单**（以 `crates/zql-server/src/mcp.rs` 为准）：
  - **连接与元数据只读（11）**：`db_list_connections`、`db_list_namespaces`、`db_search_objects`、`db_describe_object`、`db_get_object_ddl`、`db_browse_table`、`db_query`、`db_explain`、`db_export_query`、`db_list_schema_objects`、`db_get_schema_object`
  - **执行与后台脚本（5）**：`db_execute`、`db_execute_script`、`db_list_script_tasks`、`db_script_status`、`db_cancel_script`（写入/取消要求 `DATA_WRITE` 或 `FULL`，并经过 `ExecutionGuard`）
  - **连接管理（4）**：`db_test_connection`、`db_create_connection`、`db_update_connection`、`db_delete_connection`（要求开启 `allowConnectionManagement`）

- `db_export_query` 在结果及输出 Schema 中声明 `truncated` 与 `rowLimit`。行数限制按引擎实际值返回，缺失时显式返回 `null`。

### 5.4 `zql` CLI 与 REST 契约
- `sql query --page` 与单条 `sql exec --page` 使用只读分页入口。页码从 0 开始，由服务端先将页大小限定到 1–10000（默认 200），再计算偏移。显式 HTTP `offset` 仍优先。
- `sql script submit --wait` 和 `sql script status --wait` 对 `PARTIAL_SUCCESS`、`FAILED` 和 `CANCELLED` 返回退出码 1，并保留任务明细。
- 计划执行和重试请求分别传 `sourceProductionConfirmation` 和 `targetProductionConfirmation`。直迁请求的 `options` 使用 `sourceProductionConfirmation` 和原有的 `productionConfirmation`（目标）。
- `zql-server` 提供 `/api/system/info`、`/api/system/drivers`、`/api/auth/*`、`/api/tokens*`、`/api/connections*`、`/api/sql/*`、`/api/sql-file-executions/*`、`/api/metadata/*`、`/api/data/table/export` 等 REST 端点。
- `/api/system/info` 的 `driverRuntime` 只返回 JDBC 代理就绪状态、JDBC JAR 数和外部代理数。每个 `EngineHub` 对相同目录和配置复用摘要 5 秒，并发请求共用一次探测。进程内组件安装或导入成功后，下次请求立即重新探测。手动修改目录中的文件可能在下一次过期刷新后才反映到摘要。驱动详情接口和实际连接仍实时检查。
- `zql` CLI（`crates/zql-cli/src/cli.rs`）提供 10 个顶层子命令：`repl`、`status`、`login`、`logout`、`profile`、`conn`、`sql`、`meta`、`export`、`api`。当显式传入 `--server` / `ZQL_SERVER` 时，仅可搭配 `ZQL_TOKEN`，**绝不继承命名 Profile 的保存凭据**。

---

## 6. GPUI 状态协调与桌面组合

本节覆盖 `zql-ui-shell`、`zql-ui-sql`、`zql-ui-table`、`zql-ui-mgmt` 与 `zql-app`。

- 生产、只读、Schema 标识跟随活动执行标签。未提交表编辑在翻页、刷新、排序与关闭时受确认保护。提交成功即移除已提交批次。小文件本地暂存限普通插入，跳过与更新冲突策略直接交给引擎。
- 每个数据目录由进程持有 `runtime/app.guard` 的系统独占锁。退出保留锁文件，移除 `runtime/app.lock` 中的实例信息。判断实例存活以锁的持有状态为准。
- **单一状态总线**：`zql-ui-shell` 维护共享 `Entity<AppState>`（含当前连接、标签页列表、`HeaderDockState`、抽屉状态、后台任务摘要、主题模式）并通过 `WorkbenchEvent` 在视图间广播事件。
- **7 类文档标签**：`Sql`、`CommandWindow`、`TableData`、`ObjectDetail`、`SchemaObject`、`Tool(WorkspaceToolKind)`（独立运维与数据工具工作区标签，如连接管理/备份/诊断/对比/导出迁移/数据检索/审计，不绑定单一数据库连接）、`Management`（原生系统设置标签，不绑定单一数据库连接），其中 `Sql` 标签各自维护独立的连接（`connection_id`）与 `execution_schema`，新建时继承侧栏连接与 Schema 并支持在标签内修改，与侧栏浏览上下文完全解耦。
- SQL 补全通过 `zql-dialects::SqlSplitter::completion_context` 读取光标所在语句和相对字节偏移，屏蔽注释与字符串，允许引用光标后的表别名。`SqlEditorView` 按查询标签的执行 Schema 选择元数据。当侧栏目录被分页或过滤时，编辑器从引擎获取完整目录。切换 Schema 或元数据失效后，先前发出的目录和字段请求不能覆盖新结果。
- `AppState::apply_set_catalog` 按连接递增目录版本。对象有替换时需通过该方法发布，即使对象总数未变。编辑器在共享状态通知时只比较本连接的方言、目录版本和完整性。输入、激活标签、分隔符变化和元数据失效仍有各自的更新入口。
- 表数据右键菜单通过页版本和行标识读取当前暂存值。换页、提交确认或冲突重定位后旧目标失效。单格编辑的撤销记录保留该列先前的暂存状态，结构和批量操作仍按快照撤销，提交确认使用独立快照。
- **桌面组合（`zql-app`）**：`WorkbenchRootView` 在 `app_bg` 底座上以 `SHELL_INSET = 6px` 间距承托两张圆角浮层面板——左侧资源侧栏（首行 `40px` 内嵌 macOS 红绿灯 + 收起按钮 + 快捷操作，次行 `36px` 全宽连接切换器，可 `⌘B` 收起，进入管理标签页时自动临时收起）与右侧主面板（`40px` 轻胶囊标签栏，宽屏 `>=1200px` 时右侧承接 `HeaderDockView` 工作区主操作），底部为 `28px` 透明状态栏，命令面板/确认弹窗为浮层；不存在通栏标题栏与左侧图标轨。视觉刻度以 `crates/zql-ui-shell/src/theme.rs` 为唯一事实源，gpui-kit rem 基准固定为 `REM_BASE = 16`。启动前先注册 `rustls::crypto::ring::default_provider()`，每 `ZQL_HOME` 持有独立单实例锁并运行 30 秒周期的 Cron 定时导出检查。
- 详细的 GPUI API 用法、布局避坑与视觉变量见 [GPUI 开发与视觉验收规范](agents/gpui.md)。
