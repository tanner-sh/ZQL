# ZQL 架构与跨 Crate 契约

> 对照基线为 `2ba0cf3`、[本轮审查修复](reviews/2026-12-21-review-fixes.md)、多语言（`zh-CN` / `zh-TW` / `en`）全栈改造及 GPUI-on-WASM 跨端重构 · 面向 ZQL 16-crate 工作区的现行架构约束与跨边界协议说明。
>
> 结构体字段与建表 SQL 细节以对应源码为单一事实源，本文只固化**依赖方向、不变量、字节级编码协议、能力矩阵与接口契约**。

---

## 1. 工作区拓扑与严格无环依赖

全仓统一使用 **Rust Edition 2024**，界面依赖统一通过根 `Cargo.toml` 锁定 `gpui-kit = "1.1.0"`（根默认特性收敛为跨端纯 Rust 的 `gpui-pre`、`component`、`assets`，桌面原生目标按需附加 `tree-sitter` 与 `x11`；在 `crates/zql-ui-workbench/src/assets.rs` 以跨端全离线 `ZqlAssets` 提供桌面 `Assets` + 45 个 `ZqlExtraIcons` + 12 个 ZQL 品牌/方言 SVG，以及 WASM 静态内嵌的 107 个 `ZqlDefaultWebIcons` + 45 `ZqlExtraIcons` + 12 ZQL SVG，零远程 HTTP 图标拉取；SQL 语法高亮由 `zql-ui-shell::sql_highlighter` 纯 Rust 11 方言增量状态机提供，不引入 `tree-sitter-sequel` 静态语法表）。根 `Cargo.toml` 另提供 `[profile.dist]`（继承 `[profile.release]` 并启用 `lto = "fat"`）供桌面打包使用，以及 `[profile.wasm-release]`（继承 `[profile.release]` 并关闭符号剥离 `strip = false` 以保留 `wasm-bindgen` 自定义段，由 `wasm-opt -Oz --strip-debug` 执行最终裁剪）供 WebAssembly 构建使用；并经 `[patch.crates-io]` 将 `tiberius` 统一至 `patches/tiberius` 纯 Rust `rustls` + `ring` 后端、将 `gpui_platform_web` 指向 `patches/gpui_platform_web` 本地补丁以增强浏览器 IME 光标追踪与组合态稳定性。以下依赖表已逐项核对各 crate 的 `Cargo.toml`：

| Crate | 允许依赖的工作区 Crate | 核心职责与主要导出 |
| --- | --- | --- |
| `zql-core` | *(无)* | 零数据库驱动/零网络/零异步运行时领域模型（含 24B `CellValue(Box<str>)` 与扁平连续 `CellRows`）、93 个 `ErrorCode`、`ZqlError`/`ZqlResult`、`ExecutionGuard`、纯零 I/O `CronSchedule`/`CronTimeZone` 抽象、`i18n`（`Locale`/`LanguagePreference`/`define_messages!`/线程局部作用域与词典校验）、HMAC 行定位与游标编解码、外键拓扑排序、物理外键与命名规则 JOIN 推断、未知对象检测、6 格式流式导出（`sql_export.rs` 含纯标准库流式原子写盘辅助） |
| `zql-store` | `zql-core` | 本地 SQLite WAL 仓库（34 张业务表 + 1 张 `schema_migrations`）、`CryptoService`、`ConfigArchiveCrypto`、`AuditChain`、`AuditWebhookService`、`PreferencesStore`（含三语偏好归一化）、`AppHome` |
| `zql-dialects` | `zql-core` | `DatabaseDialect`、`SchemaObjectSql`、`DialectRegistry`、11 种方言 + `DefaultDialect`、SQL 拆分/分类/格式化、`:param` 绑定、结果下推改写、跨方言类型映射 |
| `zql-engine` | `zql-core`, `zql-store`, `zql-dialects` | `EngineHub`、数据库驱动工厂（`open_session`）、连接池、`russh` SSH 隧道、`moka` 元数据缓存，以及 SQL、事务、数据编辑、导入、表设计、可编程对象、会话服务（含外置 Agent `params.locale`/`ZQL_LANG` 与 SQLite 专用线程语种透传） |
| `zql-ops` | `zql-core`, `zql-store`, `zql-dialects`, `zql-engine` | `AppServices`、`OpsHub`、`BackgroundCoordinator`（RAII 守卫）、`timezone`（基于 `jiff` 系统/平台时区库，取代静态 `chrono-tz`）、零 `unsafe` `ScopedLocaleFuture`/`with_locale_async`、备份存储适配器、备份/恢复、流式 SQL 文件执行、定时查询、结构/数据对比、快照、检索、传输、`.zqlpkg` 迁移引擎 |
| `zql-server` | `zql-core`, `zql-store`, `zql-dialects`, `zql-engine`, `zql-ops` | `ZqlServer`、`ZqlServerConfig`、请求级 `locale_middleware`、`/api/*` REST 路由（含 `/api/preferences`、`/api/operations/stream` SSE、`/api/backups/{id}/prune`、`/api/metadata/{conn_id}/objects/relations`）、`/mcp` Streamable HTTP（20 工具）、独立 `zql-web` 入口、`web_static.rs` 静态托管（CSP/MIME/`.br`&`.gz` 预压缩协商与四级静态目录自动发现）、嵌入式零构建三语 Web 控制台、会话/PAT/MCP 鉴权、`cli-endpoint.json` 生命周期管理 |
| `zql-cli` | `zql-core` | 独立 `zql` 可执行程序：13 个顶层子命令（含 `diff` / `snapshot` / `completions` 与 `sql fmt`）、全局 `--format`（含 `markdown`）、`ExitCode::DiffDetected (4)` 门禁、`--lang` / `ZQL_LANG` 与 `X-Zql-Lang` 联动、交互式 REPL、Profile 配置与 HTTP 客户端 |
| `zql-client` | `zql-core`, `zql-dialects` | 跨端（原生 + `wasm32`）客户端与平台契约层：10 领域 API trait 聚合 `WorkbenchClient`、`PlatformBridge`、`PlatformCapabilities`、`HttpWorkbenchClient`（WASM 端基于 `web_sys::fetch` + `EventSource` 自动重连；原生 `http-native` 特性基于纯 Rust `reqwest` + `rustls`/`ring`）、`WebPlatformBridge`（文件选/下载、剪贴板、`navigator.languages`）、跨端单调时钟 `zql_client::time::Instant`（`web-time`） |
| `zql-client-local` | `zql-core`, `zql-dialects`, `zql-store`, `zql-engine`, `zql-ops`, `zql-client` | 桌面进程内直调适配器：`LocalWorkbenchClient`（复用共享 Tokio 运行时卸载 I/O 并捕获 panic，不经过本地 HTTP 回环）与 `DesktopPlatformBridge`（本机文件/目录选择、系统打开、同步落盘偏好与大小受限安全读盘） |
| `zql-ui-shell` | `zql-core`, `zql-client` | `ThemeTokens`、尺寸常量、纯 Rust 11 方言增量 SQL 高亮器（`ZqlSqlHighlighter` / `configure_sql_editor` / `SqlHighlightHandle`）、`AppState`（基于 `WorkbenchClient` + `PlatformBridge`、`AuthState`、250ms 防抖异步偏好保存与 `locale()` / `set_language_preference()`）、`WorkbenchEvent`（含 `LanguageChanged` / `RequestLogout`）、`DockBadgeTone`、跨端快捷键（含 Web 安全备选绑定）、顶栏、资源管理器、文档标签栏、状态栏（含登录用户胶囊与登出槽位）、命令面板、对象检索与通用弹窗 |
| `zql-ui-sql` | `zql-core`, `zql-dialects`, `zql-client`, `zql-ui-shell` | `SqlWorkspaceView`、`SqlEditorView`、`ResultGridView`、`ExplainInsightsView`、`CommandConsoleView` 及历史/片段/文件抽屉（零 `tokio`/`zql-engine`/`std::fs`，全量经 `WorkbenchClient` 与后端签发 `row_locators` 运行） |
| `zql-ui-table` | `zql-core`, `zql-client`, `zql-ui-shell` | `TableWorkspaceView`、`EditableTableView`、`TableQueryBuilderDrawer`、`ObjectDetailWorkspaceView`、`TableDefinitionEditor`、`SchemaObjectManagerView`、`RoutineInvokeModal`、`TableLifecyclePanel`（全量经 `WorkbenchClient` + `PlatformBridge` 运行） |
| `zql-ui-mgmt` | `zql-core`, `zql-dialects`, `zql-client`, `zql-ui-shell` | `ManagementDrawerView`、`WorkspaceToolView`（含「运行诊断」`Sessions` / `ServerInfo` / `Pool` 连接池监控）、系统设置、连接/备份恢复/对比迁移/MCP/审计面板，以及 Web/团队模式 `PersonalTokensPanelView`（PAT）与 `UsersAccessPanelView`（RBAC 用户/组/策略）面板（零 `rusqlite`/`reqwest`/`tokio`） |
| `zql-ui-workbench` | `zql-core`, `zql-dialects`, `zql-client`, `zql-ui-shell`, `zql-ui-sql`, `zql-ui-table`, `zql-ui-mgmt` | 桌面与 Web 共享根工作台：`WorkbenchRootView`、`ZqlAssets`（桌面/WASM 双端全离线图标源）、`WorkbenchHostHooks` / `NoopHostHooks`、`LoginGateView`（Winc 极简登录门控）与 `register_global_workbench_actions`（零告警编译至 `wasm32-unknown-unknown`） |
| `zql-web-app` | `zql-core`, `zql-client`, `zql-ui-shell`, `zql-ui-workbench` | WebAssembly GPUI 薄宿主（`crate-type = ["cdylib", "rlib"]`）：单线程 `WebPlatform`（自动 WebGPU/WebGL2 回退 + `CanvasFontFallback::EmojiAndCjk`）、注册静态 OFL 字体（`assets/fonts/*.ttf`）、挂载同源 `HttpWorkbenchClient` + `WebPlatformBridge` + `WorkbenchRootView`，并在 `window.__ZQL_WEB__` 暴露最小只读零凭据诊断对象 |
| `zql-app` | `zql-core`, `zql-store`, `zql-engine`, `zql-ops`, `zql-server`（关 `web-cli`）, `zql-client`, `zql-client-local`, `zql-ui-shell`, `zql-ui-sql`, `zql-ui-table`, `zql-ui-mgmt`, `zql-ui-workbench` | 桌面薄宿主：安装 `rustls::crypto::ring` 提供者、单实例锁、启动嵌入式 `ZqlServer`、30 秒 Cron 调度、以 `DesktopHostHooks` 与 `DesktopWorkbenchHost` 包裹共享 `WorkbenchRootView`（同时承载桌面基准示例 `examples/perf_desktop.rs`），承接原生 OS 菜单/托盘热刷新、自更新、`ZQL_VISUAL_SCRIPT` 与退出保护 |

**依赖边界硬约束**：
- `zql-core` 保持零内部依赖、零数据库驱动、零网络与零异步运行时（仅 `sql_export.rs` 包含基于 `std::fs` 的纯标准库流式原子写盘导出辅助；`cron_eval.rs`、`ExecutionGuard`、领域模型与 `i18n` 子模块均保持纯内存零 I/O，运行时 IANA 时区解析位于 `zql-ops::timezone`）。
- `zql-client` 与全部 UI 层 Crate（`zql-ui-shell`、`zql-ui-sql`、`zql-ui-table`、`zql-ui-mgmt`、`zql-ui-workbench`、`zql-web-app`）的正常 `[dependencies]` **严禁依赖** `tokio`、`rusqlite`、`reqwest`、`zql-store`、`zql-engine`、`zql-ops`、`zql-server`、`openssl-sys`、`aws-lc-rs` 或 `cmake`，确保 `wasm32-unknown-unknown` 目标零告警纯净编译。
- `zql-ui-sql`、`zql-ui-table`、`zql-ui-mgmt` 之间禁止横向互相依赖，全部通过 `zql-ui-shell` 的 `Entity<AppState>` 与 `WorkbenchEvent` 协作，最终由 `zql-ui-workbench` 统一组合。
- `zql-cli` 不直接依赖本地引擎或数据库驱动，所有操作均经 HTTP 调用 `zql-server`。

---

## 2. 核心领域与安全门禁

本节覆盖 `zql-core` 与 `zql-dialects` 的稳定领域契约。

### 2.1 错误码与核心枚举
- **错误模型**（`crates/zql-core/src/error.rs`）：共定义 **93** 个稳定 `ErrorCode` 变体，统一封装为 `ZqlError { status, code, message, confirmation_text, statements, details }`。变更或新增错误码不得破坏既有错误码枚举名与 HTTP 状态语义。
- **核心枚举**（`crates/zql-core/src/enums.rs`）：涵盖 11 种 `DbType`、3 种 `Environment`（`dev`/`test`/`prod`）、`NamespaceKind`、`SchemaObjectKind`（6 类）、`SchemaObjectOperation`、`ExportFormat`（6 种）、`ImportConflictMode`、`ConnectionPermission`、`McpAccessLevel`、`ManagementSection`（17 项）等。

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

### 2.5 多语言核心与并发作用域
- **零 I/O 多语言原语（`crates/zql-core/src/i18n/mod.rs`）**：`i18n` 子模块自身保持零内部依赖、零磁盘 I/O、零异步运行时与零系统语种探测（与 `zql-core` 中 `sql_export.rs` 的纯标准库导出写盘辅助边界分离），定义 3 种受支持语种 `Locale`（`#[repr(u8)]`：`ZhCn = "zh-CN"` / `ZhTw = "zh-TW"` / `En = "en"`，内名 `"简体中文"` / `"繁體中文"` / `"English"`）与持久化偏好 `LanguagePreference`（`System` / `ZhCn` / `ZhTw` / `En`）。
- **BCP-47 归一化与权重解析**：`Locale::from_bcp47_tag` 忽略大小写并剥离 `.UTF-8` / `@variant`，将 `zh-TW`/`zh-HK`/`zh-MO`/`zh-Hant` 归入 `ZhTw`，`zh`/`zh-CN`/`zh-SG`/`zh-Hans` 归入 `ZhCn`，`en`/`en-*` 归入 `En`；系统探测（`resolve_system_tags`）未命中中/英文时统一兜底 `Locale::En`。另提供 RFC 9110 `Accept-Language` `q=` 权重解析（`Locale::from_accept_language`）、英文单复数辅助（`en_plural`）及字典质量校验（`contains_cjk`、`assert_messages_valid`）。
- **分层分域编译期静态目录**：各 crate 在自身 `src/i18n/`（或 `src/i18n.rs`）使用 `zql_core::define_messages!` 声明强类型枚举词典，编译期穷举 `(zh-CN, zh-TW, en)` 三元组，零运行时磁盘 IO；核心枚举（如 `DbType`、`Environment`、`SchemaObjectKind`、`ManagementSection` 等）与 `audit_action_meta_for` 提供 `*_for(Locale)` 方法，原有 `.label()`/`audit_action_meta()` 委托 `current_locale()` 保持兼容。
- **并发安全作用域**：进程级默认语种存放于 `AtomicU8`（`default_locale` / `set_default_locale`，测试默认基线 `Locale::ZhCn`），线程级覆盖存放于 `thread_local!`（`scoped_locale` / `current_locale`）；`enter_locale(Locale)` 返回 `!Send` RAII `LocaleGuard`（`Drop` 自动恢复前值，`with_locale` 兼顾 panic 恢复），在编译期阻止跨越 `.await` 泄漏。
- **零 `unsafe` 异步透传（`crates/zql-ops/src/i18n/mod.rs`）**：提供 `ScopedLocaleFuture`、`with_locale_async` 与 `spawn_with_current_locale`，在每轮 `Future::poll` 内同步创建并释放 `LocaleGuard`，确保并发 HTTP 请求与 `tokio::spawn` 后台任务严格隔离语种、互不串扰。

---

## 3. 本地存储、加密与审计哈希链

本节覆盖 `zql-store` 的本地 SQLite 元数据库与加密/审计协议。

### 3.1 元数据库边界（`data/zql.db`）
本地 SQLite 以 WAL 模式运行，由 `crates/zql-store/src/migrations.rs` 管理 **34 张业务表**（外加 1 张内部 `schema_migrations`），按领域分为：
- **连接与连接池（2）**：`db_connection`、`remote_pool_settings`
- **SQL 开发（5 张活跃表 + 1 张迁移 v1 历史兼容保留表）**：`sql_history`、`sql_snippet`、`sql_file_execution`、`sql_command_job`、`sql_command_log`（以及迁移 v1 为兼容旧库保留的未启用表 `table_relation`）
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

- **多语言无关性红线**：11 字段哈希链的全部原始入库字段（含 `action`、`target`、`detail` 等）严格不受界面语言或 HTTP 请求头（`X-Zql-Lang` / `Accept-Language`）影响。`audit_log.detail` 统一写入语言无关的稳定 ASCII 机器码（如 `reason=pat_forbidden`、`reason=admin_required`、`reason=initial_admin_bootstrap`），保证同一审计事件在任意语种下生成的 SHA-256 哈希完全一致；界面仅在展示层经 `zql_core::audit_action_meta_for(action, locale)` 本地化动作名称与分组（校验结果描述如 `AuditChainVerification.message` 则按当前作用域语种生成）。

### 3.4 本地偏好与语言设置（`preferences.json`）
- `<home>/preferences.json`（`crates/zql-store/src/preferences.rs`，`version = 3`）中的 `language` 字段持久化用户语言偏好，支持规范值 `"system" | "zh-CN" | "zh-TW" | "en"`。
- 加载归一化（`UserPreferences::normalize` → `LanguagePreference::parse`）兼容 `"auto"` 与常见 BCP-47 / POSIX 别名，无法识别的值安全回退 `"system"`。
- 存量或默认 `"system"` 真实跟随操作系统语言：由 `zql-ui-shell` 与 `zql-cli` 通过根 `Cargo.toml` 锁定的纯 Rust `sys-locale = "0.3.2"`（`sys_locale::get_locales()`）探测系统语种列表，并经 `Locale::resolve_system_tags` 归一化，非中/英文系统统一兜底 `en`。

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

> 进程外代理统一通过 `stdin`/`stdout` 换行分隔 JSON-RPC 2.0 协议通信，凭据仅经 `stdin` 传递；`ExecutionGuard`、审计链与 `russh` SSH 隧道端口重写仍在 `zql-engine` 主进程统一强制执行。独立代理源码位于 `agents/jdbc-agent/`（Java 17）与 `agents/native-agent/`（独立 Rust crate，单二进制 `zql-native-agent` 通过 `argv[0]` 软链或子命令分派 `oracle`/`dm`/`h2`，支持 `h2`/`oci`/`dpi`/`full` 特性，均未纳入主 Rust Workspace 构建）。`zql-engine` 另提供可选原生驱动 Cargo features（默认全开：`driver-postgres`、`driver-mysql`、`driver-mssql`、`driver-clickhouse`）；按需裁剪关闭某驱动特性后，该 `DbType` 路由返回结构化 `501` 诊断（SQLite 始终内置）。
>
> **外置 Agent 三语协议**：`jdbc-agent` 与 `native-agent` 均支持在任意 JSON-RPC 2.0 请求中附带可选 `params.locale`（兼容顶层 `locale`；解析优先级：`params.locale` → 顶层 `locale` → `session.open` 缓存的会话语种 → 进程启动环境变量 `ZQL_LANG` → 兜底 `en`），省略、`null` 或空值完全向后兼容，所有既有 JSON-RPC 错误码（`-32600`..`-32009`）及 `data.httpStatus`/`data.details` 保持不变。`crates/zql-engine/src/drivers/agent.rs` 在 `AgentProcess::request_raw` 自动注入 `params["locale"] = current_locale().code()`，启动子进程时附带 `ZQL_LANG` 且不纳入进程池指纹 `env_fingerprint`（切换语言无需重建子进程）；专用 SQLite 工作线程（`crates/zql-engine/src/drivers/sqlite.rs`）通过 `ScopedSqliteCmd` 同步透传调用方 `Locale`。

#### 4.1.1 Agent 组件准备与导入

标准安装包内置 ZQL 自有的 `zql-jdbc-agent.jar`。连接需要 JDBC 代理时，ZQL 在 `<ZQL_HOME>/drivers/` 内按需管理 Java 17 JRE 与厂商 JDBC JAR，优先使用已安装组件，缺少时通过受控 HTTPS 组件源自动下载。H2、Oracle（含 `orai18n` 字符集扩展以支持 `ZHS16GBK` 等非 UTF-8 字符集）、OceanBase Oracle 模式、达梦和 SQL Server 的 JDBC 驱动从 Maven Central 下载，坐标、版本与 SHA-256 固定在 `crates/zql-engine/src/drivers/components.rs`。内置原生连接不触发组件下载。

连接表单只显示模式选择与管理入口。桌面「驱动管理」按数据库显示可安装版本或已安装文件。手动安装以 `OperationKind::DriverInstall` 注册后台任务，支持查看进度、取消和重试。手动安装和首次连接共用引擎中的安装锁，锁内重新检测并复用组件。安装结束后刷新管理页，返回连接表单时保留草稿。

桌面「导入 JAR」用系统文件选择器读取本地文件，根据包内驱动类识别厂商，文件名无法匹配时使用驱动前缀和摘要生成安装名。未识别到支持的驱动类时拒绝导入。仅应导入可信来源的驱动。

离线环境下，桌面「驱动管理 → Java 运行时」支持「导入 JRE 压缩包」（`.tar.gz` / `.tgz` / `.zip`，上限 `300 MiB`，兼容完整 JDK 17+ 包）与「导入 JRE 目录」（支持 `<dir>/bin/java`、macOS `Contents/Home/bin/java` 及单层解包目录，拒绝直接选择 `bin/` 或包含驱动目录自身的祖先目录）。导入过程复用与自动下载共享的引擎安装锁并以 `OperationKind::DriverInstall` 登记后台任务（支持取消），在暂存目录完成受限配额（总计 `<= 1 GiB`、`<= 30,000` 条目、防路径穿越与越界软链、修复 ZIP 在 Unix 下丢失可执行位）解压或复制，并实测 `java -version` 为 Java 17+ 后再原子移入 `<ZQL_HOME>/drivers/jre/` 并更新 `current` 激活指针，随后自动失效驱动摘要缓存。

用户也可以通过 `/api/system/drivers/import` 导入 JDBC JAR，或通过管理员专属流式端点 `POST /api/system/drivers/jre/import`（流式直写暂存文件、`fileName`/`X-File-Name` 与可选 `expectedSha256`/`X-Expected-Sha256`、禁止 PAT 且强制 CSRF，记录 `DRIVER_JRE_IMPORT` 审计事件）导入离线 JRE 压缩包。`GET /api/system/drivers` 返回 `javaSource`（`env-var`/`managed`/`java-home`/`path`）与 `managedJreDir`（非管理员脱敏为 `<redacted>`）。Java 可执行文件通过绝对路径传给外置 Agent，JDBC 目录通过 `--drivers-dir` 传入，禁止修改 `PATH`、`JAVA_HOME` 或 `CLASSPATH`。

组件下载与导入失败时保留既有版本，不得静默切换到系统目录或未校验的任意 JAR。Oracle、达梦等厂商驱动的自动来源必须具备合法分发授权或企业镜像配置。

安装脚本 `agents/install_agents.sh` 默认跳过未启用 OCI、DPI 的诊断代理，保留既有安装。显式选择原生代理仍按既有路径解析。JDBC 热重载将打开中的会话计入引用。代理完整读取 BLOB、CLOB、NCLOB，单值超过 16 MiB 二进制或 16 × 1024 × 1024 个字符时返回错误，不将预览写入备份。

### 4.2 连接池、SSH 隧道与会话生命周期
- 归档覆盖在存储事务提交后按连接 ID 逐出旧池，并清理元数据缓存。运行时的 `AppServices::import_config_archive*` 为异步调用。连接借用和事务执行均复核配置，旧事务不得继续执行或提交，仍可回滚。
- 初始化 SQL 限于 `crates/zql-engine/src/execution_policy.rs` 列明的会话设置。切换命名空间失败则停止执行，未能恢复命名空间的会话退出连接池。
- 普通池化执行拒绝事务控制。整段托管脚本允许保存点，拒绝改变外层事务边界的语句。提交和回滚以驱动确认结果为准。后台托管脚本遇错即停止，避免数据库自动回滚后在事务外继续写入。`CONTINUE` 仅适用于自动提交。
- SSH 隧道基于纯 Rust `russh`，绑定到连接池条目生命周期；开启隧道后自动重写目标连接串 `host:port` 为本地回环临时端口。
- 会话若因取消或超时导致线协议不同步（`DbSession::is_broken() == true`），必须直接丢弃，禁止归还空闲池。

### 4.3 备份存储适配器矩阵

适配器源码位于 `crates/zql-ops/src/storage.rs`（默认全开可选远端存储协议 Cargo features：`storage-sftp`、`storage-ftp`、`storage-smb`、`storage-nfs`；裁剪关闭某协议特性时，本地与系统挂载目录模式仍可用，直连该协议返回结构化 `501` 诊断）：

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
{ "url": "http://127.0.0.1:15173", "port": 15173, "pid": 12345, "startedAt": "2026-12-20T00:00:00Z", "version": "0.1.0" }
```
服务关闭或句柄 `Drop` 时由 `EndpointFileGuard` 清理该文件。

### 5.2 鉴权模型（`crates/zql-server/src/auth.rs`）
- 支持桌面无鉴权模式（`AuthMode::Disabled`）与本地账号模式（`AuthMode::Local`）。
- 凭证类型包括 Web 会话 Cookie（`zql_session` + `x-csrf-token`，默认 12 小时 TTL）、个人访问令牌（`zql_pat_*`）与 MCP Agent 密钥（`zql_mcp_*`）。
- **硬性隔离**：PAT 严禁访问管理员与令牌管理接口（`AuthContext::require_non_pat` 返回 `403`）。

### 5.3 嵌入式 MCP Server（`/mcp`，Streamable HTTP）
- 鉴权：`Authorization: Bearer <agent_api_key>` 核对 `mcp_agent.key_hash`，并校验 `Origin` 白名单与会话 TTL（过期返回 `404 SessionRequired` 要求重新 `initialize`）。
- **协议约束**：20 个工具名称、描述与输入/输出 Schema 定义保持英文不变；结构化工具响应必须显式序列化所有字段（包含 `null`，禁止省略 `None` 键）；失败统一返回 `[ERROR_CODE] <本地化说明>`（`[ERROR_CODE]` 机器码前缀保持不变，仅报错说明与 `truncationReason` 随当前请求语种本地化）。
- **完整 20 个工具清单**（以 `crates/zql-server/src/mcp.rs` 为准）：
  - **连接与元数据只读（11）**：`db_list_connections`、`db_list_namespaces`、`db_search_objects`、`db_describe_object`、`db_get_object_ddl`、`db_browse_table`、`db_query`、`db_explain`、`db_export_query`、`db_list_schema_objects`、`db_get_schema_object`
  - **执行与后台脚本（5）**：`db_execute`、`db_execute_script`、`db_list_script_tasks`、`db_script_status`、`db_cancel_script`（写入/取消要求 `DATA_WRITE` 或 `FULL`，并经过 `ExecutionGuard`）
  - **连接管理（4）**：`db_test_connection`、`db_create_connection`、`db_update_connection`、`db_delete_connection`（要求开启 `allowConnectionManagement`）

- `db_export_query` 在结果及输出 Schema 中声明 `truncated` 与 `rowLimit`。行数限制按引擎实际值返回，缺失时显式返回 `null`。
- `db_update_connection` 的输入 Schema 声明可选 `clearPassword`（boolean，显式清空已保存密码，修改 `jdbcUrl`/`username`/`dbType`/`ssh` 时同样满足凭据重填门禁）与 `ssh`（object，完整声明 `SshTunnelConfig` 全部 10 个子字段、6 个必填字段及 `authMode` 枚举 `["PASSWORD", "PRIVATE_KEY"]`；省略或传 `null` 保留既有 SSH 配置与凭据，`enabled = false` 关闭隧道并清空已存 SSH 凭据），保持 `required: ["connectionId"]` 与既有输出显式 `null` 契约不变。
- `db_execute_script` 与后台脚本提交（`POST /api/sql-file-executions/scripts`、`BackgroundScriptSpec`）均支持可选 `schemaName`（自动裁剪空白，未传返回显式 `null`）；`run_script` 在专用会话 `open_dedicated` + `ensure_current` 之后、`begin_transaction` 之前以可取消方式调用 `session.activate_namespace`，切换失败立即终止任务（`FAILED`、`statementDone = 0`），同时保持 `SCRIPT`/`BATCH` 遇错必停与 `ExecutionGuard`（只读 / `prod` / 无 `WHERE`）全入口门禁。

### 5.4 `zql` CLI、`zql-web` 与 REST 契约
- `sql query --page` 与单条 `sql exec --page` 使用只读分页入口。页码从 0 开始，由服务端先将页大小限定到 1–10000（默认 200），再计算偏移。显式 HTTP `offset` 仍优先。
- `sql script submit --wait` 和 `sql script status --wait` 对 `PARTIAL_SUCCESS`、`FAILED` 和 `CANCELLED` 返回退出码 1，并保留任务明细。
- 计划执行和重试请求分别传 `sourceProductionConfirmation` 和 `targetProductionConfirmation`。直迁请求的 `options` 使用 `sourceProductionConfirmation` 和原有的 `productionConfirmation`（目标）。
- `zql-server` 提供 `/api/system/info`、`/api/system/drivers`、`/api/system/drivers/import`、`/api/system/drivers/jre/import`、`/api/auth/*`、`/api/tokens*`、`/api/connections*`、`/api/sql/*`（含 `/api/sql/format`）、`/api/sql-file-executions/*`（含 `/api/sql-file-executions/scripts` 可选 `schemaName`）、`/api/metadata/*`、`/api/schema-diff*`、`/api/schema-snapshots*`、`/api/data/table/export` 等 REST 端点。
- `/api/system/info` 的 `driverRuntime` 只返回 JDBC 代理就绪状态、JDBC JAR 数和外部代理数。每个 `EngineHub` 对相同目录和配置复用摘要 5 秒，并发请求共用一次探测。进程内组件安装或导入成功后，下次请求立即重新探测。手动修改目录中的文件可能在下一次过期刷新后才反映到摘要。驱动详情接口和实际连接仍实时检查。
- `zql` CLI（`crates/zql-cli/src/cli.rs`）提供 **13 个顶层子命令**：`repl`、`status`、`login`、`logout`、`profile`、`conn`、`sql`、`meta`、`export`、`diff`、`snapshot`、`completions`、`api`。当显式传入 `--server` / `ZQL_SERVER` 时，仅可搭配 `ZQL_TOKEN`，**绝不继承命名 Profile 的保存凭据**。
- **CI/CD 漂移门禁、格式化校验、Markdown 输出与 Shell 补全**：
  - `diff schema`（`POST /api/schema-diff`）、`diff data`（`POST /api/schema-diff/data`）与 `snapshot capture|ls|drift`（`/api/schema-snapshots*`）支持 `--fail-on-drift` 门禁；`sql fmt`（别名 `format`，`POST /api/sql/format`）支持 `--check` 规范化只读校验（输出行级 diff 且不改写源文件）。检测到结构/数据漂移或格式不一致时返回 `ExitCode::DiffDetected`（退出码 **`4`**），一致返回 `0`（其余稳定退出码：`1` 执行失败、`2` 用法错误、`3` 鉴权错误、`5` 不可达、`6` 版本不兼容、`130` 中断）。
  - 全局 `--format` 支持 `table | json | ndjson | csv | markdown`（含 `md` 别名），`markdown` 面向 CI/PR 评论输出 GFM 摘要表与可选 SQL / diff 代码块。
  - `completions <bash|zsh|fish|powershell>`（含 `pwsh` 别名）离线基于 `clap` 元数据生成补全脚本，无需连接服务端。
- **`zql` CLI 多语言与请求头联动**：支持全局 `--lang <LANG>` 与环境变量 `ZQL_LANG`（解析优先级：`--lang` → `ZQL_LANG` → `sys-locale` 探测，非中/英文兜底 `en`；无效显式值返回 `[INVALID_LOCALE]` 与退出码 `2`）。`--help`、交互式表格表头、REPL 帮助与二次确认引导随语种切换，子命令、flag、退出码、`[ERROR_CODE]` 与 JSON/NDJSON/CSV 键名保持英文机器契约不变；`ApiClient`（`crates/zql-cli/src/client.rs`）在全部探测、业务与取消请求中自动附带 `X-Zql-Lang` 与 `Accept-Language` 请求头。
- **独立 Web 服务端 `zql-web` 与 GPUI-on-WASM 静态托管**：位于 `crates/zql-server/src/bin/zql-web.rs` 与 `crates/zql-server/src/web_static.rs`，支持全局 `--lang <LANG>` 与 `ZQL_LANG`（兜底 `en`），动态三语化 `--help` 与启动报错，并通过 `ZqlServerOptions.default_locale` 注入 Web 模式默认语种。静态前端目录遵循四级自动发现优先级：
  1. CLI `--static-dir <DIR>`
  2. 环境变量 `ZQL_WEB_STATIC_DIR`
  3. `<exe_dir>/web-dist`（仅当包含 `index.html`）
  4. `<exe_dir>/../share/zql/web-dist`（仅当包含 `index.html`）
  - 未命中外部静态目录时自动回退内置零构建 `EMBEDDED_WEB_INDEX_HTML`（`crates/zql-server/src/web_ui/index.html`），保持单二进制零依赖启动。
  - `web_static.rs` 面向 GPUI-on-WASM 产物提供安全响应头（`DEFAULT_WEB_CSP` 放行 `'wasm-unsafe-eval'` 并锁定 `default-src 'self'`、`object-src 'none'`、`frame-ancestors 'none'`）、完整 MIME 映射（`application/wasm`、`font/ttf`、`font/woff2`、`application/javascript` 等）、遵循 RFC 9110 `q=` 权重的 `.br` / `.gz` 预压缩伴随文件协商（带 `Vary: Accept-Encoding`）、`/assets/*` 路径 `Cache-Control: public, max-age=31536000, immutable`、缺失静态资源严格返回 `404`（防止 WASM/JS/字体误回退 HTML），以及路径穿越与软链逃逸阻断。
  - 新增并打通供 Web 工作台使用的 REST/SSE 契约：`GET/PUT /api/preferences`、`GET /api/operations/stream`（SSE 实时推送活跃任务快照）、`POST /api/backups/{id}/prune`、`GET /api/metadata/{conn_id}/objects/relations`（含入向外键）及 `/api/migrations/artifacts/upload`。

### 5.5 HTTP 请求级 Locale 中间件与嵌入式 Web 工作台
- **请求级 Locale 中间件（`crates/zql-server/src/i18n/mod.rs`）**：`locale_middleware` 复用零 `unsafe` 的 `zql_ops::i18n::with_locale_async` / `ScopedLocaleFuture`，挂载于全部 `/api/*`、`/mcp` 与静态回退路由（CORS `allow_headers` 放行 `X-Zql-Lang` 与 `Accept-Language`）。单次请求按严格优先级解析语种：
  1. `X-Zql-Lang` 请求头（`"system"`/`"auto"` 跳过；显式非中/英文兜底 `en`）；
  2. `Accept-Language` 请求头（经 `Locale::from_accept_language` 解析 `q=` 权重；含显式非中/英文标签且无匹配时兜底 `en`，通配 `*` 走模式默认）；
  3. 模式默认：`ServerMode::Desktop` 取 `default_override` 或进程默认 `zql_core::i18n::default_locale()`；`ServerMode::Web` 取 `ZqlServerOptions.default_locale` → `ZQL_LANG` → 兜底 `en`。
  路由内派生的 `tokio::spawn`、`spawn_blocking` 与 SSE 超时回调均显式捕获并透传当前请求 `Locale`，确保并发请求跨 `.await` 零串扰。
- **嵌入式 Web 控制台（`crates/zql-server/src/web_ui/index.html`）**：采用零构建原生 HTML/CSS/Vanilla JS 内置三语词典（`zh-CN` / `zh-TW` / `en`），在顶栏（`#langSelect`）与登录页（`#loginLangSelect`）同步提供「跟随系统 / 简体中文 / 繁體中文 / English」下拉选择，持久化至 `localStorage`（默认匹配 `navigator.languages`，非中/英文兜底 `en`）；切换后即时刷新 `<html lang>`、页面标题、登录与全部管理标签页，并在 `api()` 封装中自动附带 `X-Zql-Lang` 请求头。连接类型选择（`#cType`）与连接列表/SQL 下拉完整覆盖全部 **11 种 `DbType` 方言**（含 `oceanbase-mysql`、`oceanbase-oracle` 与 `dm`，值与后端 `DbType` 序列化完全一致并三语联动展示标签）。配色、圆角、无边框 `10px` 软卡、中性灰静态导航、次要按钮与控件高度全面对齐桌面端 `ThemeTokens`；主题（`#themeSelect`：跟随系统 / 浅色 / 深色）持久化至 `localStorage` 的 `zql_theme`，默认跟随系统；生产确认输入框仅在选中 `PROD` 连接时显示，切换连接即清空，最终校验始终由服务端 `ExecutionGuard` 完成。

---

## 6. GPUI 状态协调与跨端工作台组合

本节覆盖 `zql-ui-shell`、`zql-ui-sql`、`zql-ui-table`、`zql-ui-mgmt`、`zql-ui-workbench`、`zql-web-app` 与 `zql-app`。

- 生产、只读、Schema 标识跟随活动执行标签。未提交表编辑在翻页、刷新、排序与关闭时受确认保护。提交成功即移除已提交批次。小文件本地暂存限普通插入，跳过与更新冲突策略直接交给引擎。
- 每个数据目录由进程持有 `runtime/app.guard` 的系统独占锁。退出保留锁文件，移除 `runtime/app.lock` 中的实例信息。判断实例存活以锁的持有状态为准。
- **单一状态总线与多语言热切换**：`zql-ui-shell` 维护共享 `Entity<AppState>`（含当前连接、标签页列表、`HeaderDockState`、`header_dock_badge_tone: DockBadgeTone`、抽屉状态、后台任务摘要、主题模式与语种状态）并通过 `WorkbenchEvent` 在视图间广播事件。
  - 启动语种解析（`resolve_startup_locale`）优先级为 `ZQL_LANG` → 非 `System` 的 `preferences.json` 偏好 → `sys-locale` 系统探测（非中/英文兜底 `en`）。
  - `AppState` 提供 `locale()`、`language_preference()`、`system_locale()` 与 `set_language_preference()`；切换语种时同步更新 `zql_core::i18n::set_default_locale` 与上游内置组件语种 `gpui_kit::component::set_locale(locale.code())`，更新非连接类标签标题并持久化 `preferences.json`，同时广播 `WorkbenchEvent::LanguageChanged(Locale)` 实现全局无重启热刷新（驱动所有输入占位符、下拉选项、编辑器诊断/补全、表格委托与资源树缓存失效）。
  - 宽屏停靠徽标通过 `DockBadgeTone`（`Default`/`Running`/`Warning`/`Danger`）与 `set_header_dock_with_tone` 表达语义色，彻底消除依赖中文子串推导状态的耦合。
  - 系统设置「通用 → 界面语言」（`crates/zql-ui-mgmt/src/settings_panels.rs`）采用 `gpui_kit::component::select::Select` + `styled_plain_select` 无边框下拉控件（提供「跟随系统（括号标出 OS 命中语种）/ 简体中文 / 繁體中文 / English」4 项），切换即时生效。
- **7 类文档标签**：`Sql`、`CommandWindow`、`TableData`、`ObjectDetail`、`SchemaObject`、`Tool(WorkspaceToolKind)`（独立运维与数据工具工作区标签，如连接管理/备份/运行诊断/对比/导出迁移/数据检索/审计，不绑定单一数据库连接；其中「运行诊断」`WorkspaceToolKind::Diagnostics` 包含 `Sessions`、`ServerInfo` 与 `Pool` 三个分段子页，`Pool` 挂载 `PoolOverviewPanelView` 连接池实时监控，不依赖活动连接即可通过命令面板 `mgmt.pool`、`ZQL_OPEN_MGMT=pool` 或 `ZQL_VISUAL_SCRIPT="mgmt:pool"` 直达，支持全局上限调整、过期空闲清理与带生产确认/事务门禁的安全回收，宽屏 `>=1200px` 将筛选与刷新停靠至 `HeaderDockView` 并隐藏行内工具栏）、`Management`（原生系统设置标签，不绑定单一数据库连接），其中 `Sql` 标签各自维护独立的连接（`connection_id`）与 `execution_schema`，新建时继承侧栏连接与 Schema 并支持在标签内修改，与侧栏浏览上下文完全解耦。
- SQL 补全通过 `zql-dialects::SqlSplitter::completion_context` 读取光标所在语句和相对字节偏移，屏蔽注释与字符串，允许引用光标后的表别名。`SqlEditorView` 按查询标签的执行 Schema 选择元数据。当侧栏目录被分页或过滤时，编辑器从引擎获取完整目录。切换 Schema 或元数据失效后，先前发出的目录和字段请求不能覆盖新结果。
- `AppState::apply_set_catalog` 按连接递增目录版本。对象有替换时需通过该方法发布，即使对象总数未变。编辑器在共享状态通知时只比较本连接的方言、目录版本和完整性。输入、激活标签、分隔符变化和元数据失效仍有各自的更新入口。
- 表数据右键菜单通过页版本和行标识读取当前暂存值。换页、提交确认或冲突重定位后旧目标失效。单格编辑的撤销记录保留该列先前的暂存状态，结构和批量操作仍按快照撤销，提交确认使用独立快照。
- **跨端共享根壳（`zql-ui-workbench`）与双薄宿主（`zql-app` / `zql-web-app`）**：
  - `zql-ui-workbench::WorkbenchRootView` 在 `app_bg` 底座上以 `SHELL_INSET = 6px` 间距承托两张圆角浮层面板——左侧资源侧栏（首行 `40px` 桌面 macOS 内嵌红绿灯 + 收起按钮 + 快捷操作，Web 端自动省略红绿灯安全区；次行 `36px` 全宽连接切换器，可 `⌘B` 收起，进入管理标签页时自动临时收起）与右侧主面板（`40px` 轻胶囊标签栏，宽屏 `>=1200px` 时右侧承接 `HeaderDockView` 工作区主操作），底部为 `28px` 透明状态栏（Web 认证模式右侧增设用户角色胶囊与登出按钮），命令面板/确认弹窗为浮层；不存在通栏标题栏与左侧图标轨。视觉刻度以 `crates/zql-ui-shell/src/theme.rs` 为唯一事实源，gpui-kit rem 基准固定为 `REM_BASE = 16`。
  - **认证门控与会话生命周期**：`AuthMode::Local` 启动时由 `WorkbenchRootView` 自动探测 `GET /api/auth/status`，未登录时呈现居中 `380px` Winc 软卡 `LoginGateView`（支持右上角即时浅/深主题与三语切换），登录成功或会话复用后拉取 `whoami` 与远端 `preferences` 再接入工作台与 SSE 后台任务流；401 自动退回登录页，登出前触发 `CloseGuard` 保护。
  - **桌面薄宿主（`zql-app`）**：通过 `DesktopHostHooks` 与 `DesktopWorkbenchHost` 包裹 `WorkbenchRootView`，注入 `LocalWorkbenchClient` + `DesktopPlatformBridge`，承接 macOS/Windows 原生菜单与托盘热刷新、自更新、`ZQL_VISUAL_SCRIPT`、每 `ZQL_HOME` 独立单实例锁、嵌入式 `ZqlServer` 与 30 秒周期 Cron 调度；启动前先注册 `rustls::crypto::ring::default_provider()`。
  - **WebAssembly 薄宿主（`zql-web-app`）**：通过 `scripts/build_web_ui.sh`（零 Node 纯 Rust：`cargo --profile wasm-release` + `wasm-bindgen` + `wasm-opt -Oz --strip-debug` + `gzip -9` + `brotli -11`）产出 `dist/web/`（含带 8 位内容哈希的 `/assets/zql_web_app.<hash>.js`/`.wasm` 与 3 份 SIL OFL 1.1 静态字体 `assets/fonts/*.ttf`）。浏览器端以单线程 `WebPlatform`（`WebBackendPreference::Auto` + `CanvasFontFallback::EmojiAndCjk`）配合 `patches/gpui_platform_web` IME 光标追踪补丁启动，注入同源 `HttpWorkbenchClient` + `WebPlatformBridge` + `NoopHostHooks` + 100% 离线 `ZqlAssets`，并在 `window.__ZQL_WEB__` 暴露最小只读零凭据诊断对象（`ready`、`startupMs`、`backend`、`authMode`、`authenticated`、`theme`、`locale`、`imeTextareaRect`、`errors`、`bootError`）。
- 详细的 GPUI API 用法、布局避坑、多语言前端规范与视觉变量见 [GPUI 开发与视觉验收规范](agents/gpui.md)。
