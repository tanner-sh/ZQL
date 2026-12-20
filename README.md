<p align="left">
  <img src="assets/icons/zql-mark.svg" width="56" height="56" alt="ZQL 产品图标" />
</p>

# ZQL

纯 Rust + GPUI 构建的原生桌面数据库工作台、命令行工具（`zql`）与嵌入式 Streamable HTTP MCP 服务端。基于 **Rust（Edition 2024）+ GPUI（`gpui-kit 1.0.0`）** 从零实现，无 JVM、无 Electron/Node.js、无系统 OpenSSL 依赖。

- **产品原则与安全边界**：[PRODUCT.md](PRODUCT.md)
- **开发与协作规范（含 Agent 指南）**：[AGENTS.md](AGENTS.md)
- **文档总索引**：[docs/README.md](docs/README.md)
- **当前待办**：[TODO.md](TODO.md)

---

## 核心能力

- **多数据库引擎与 11 种 SQL 方言**：
  - **内置纯 Rust 原生驱动**：SQLite（内嵌 `rusqlite`）、PostgreSQL（`tokio-postgres`）、MySQL / MariaDB / OceanBase MySQL 模式（`mysql_async`）、SQL Server（`tiberius`）、ClickHouse（HTTP `reqwest`），全链路基于 `rustls` + `ring`；H2 支持通过 PostgreSQL 兼容协议连接。
  - **方言支持（未内置专有客户端库）**：Oracle、OceanBase Oracle 模式、达梦（DM8）具备完整方言解析与 SQL 生成能力，连接时返回 `501` 明确诊断说明所需外部驱动或兼容网关。
  - 内置 `russh` SSH 隧道、连接池管理与统一安全门禁 `ExecutionGuard`（只读阻断、生产环境连接名精确确认、无顶层 `WHERE` 的 `UPDATE`/`DELETE` 二次确认）。
- **SQL 工作台**：Tree-sitter SQL 语法高亮与元数据补全、4 级智能 `JOIN` 推断、未知表诊断、`:param` 参数绑定、手动事务（`BEGIN` / `COMMIT` / `ROLLBACK` 含 Schema 锁）、多结果集网格、下推分页/排序/筛选、单元格行内编辑、8 色色盲友好柱状/折线/饼图、`EXPLAIN` 视图、命令窗口、SQL 历史与片段库、流式大 SQL 文件执行。
- **表数据、可视化设计与可编程对象**：Keyset 分页可编辑表网格（显式区分 `NULL` 与空串、乐观并发冲突解决弹窗、批量编辑、撤销/重做、6 种格式导出、流式导入）、对象详情与可视化表设计器、可编程对象管理（视图、物化视图、序列、触发器、存储过程、函数）及 GPUI Canvas ER 图（支持导出 SVG）。
- **运维、数据流转与安全治理（统一管理抽屉 18 个分区）**：
  - **运维管理**：连接管理与 PBKDF2/AES-256-GCM 加密配置归档（`zql-config-archive`）、备份（逻辑 SQL + 原生 CLI、本地 / SFTP / FTP / FTPS 以及支持直连和系统挂载的 SMB 2/3 / NFSv3、SHA-256 校验）、流式恢复中心、会话与阻塞/死锁链分析、服务端信息与能力矩阵、连接池监控。
  - **数据与结构**：结构对比、去重结构快照与漂移检测、主键哈希数据对比、外键拓扑导出、Cron 定时导出、跨连接数据迁移、全 Schema 数据检索、表关系管理、异构数据库迁移（在线直连 + `.zqlpkg` v1 二进制包 + `L1`/`L2`/`L3_FULL_HASH` 校验）。
  - **外部集成与治理**：嵌入式 Streamable HTTP MCP 服务端（`/mcp`，20 个工具，支持按 Agent 分配权限与配额）、防篡改 SHA-256 审计哈希链与 Webhook 告警、本地用户（Argon2id + 锁定策略）、用户组、连接访问策略与个人访问令牌（`zql_pat_*`）。

---

## 工程结构（12 个 Crate）

| Crate | 职责 |
| --- | --- |
| [`crates/zql-core`](crates/zql-core) | 零 I/O 领域模型、93 个 `ErrorCode`、`ExecutionGuard`、HMAC 行定位与游标编解码、外键拓扑排序、JOIN 推断、ER 布局、图表模型、6 格式导出 |
| [`crates/zql-dialects`](crates/zql-dialects) | 11 种数据库方言 + `DefaultDialect`、词法/AST 分类器、语句拆分、格式化、`:param` 绑定、结果下推改写、跨方言类型映射 |
| [`crates/zql-store`](crates/zql-store) | 内嵌 SQLite WAL 元数据库（`data/zql.db`，34 张业务表 + 1 张迁移表）、AES-256-GCM + 系统钥匙串（`ZQL`）主密钥、加密配置归档、SHA-256 审计哈希链、RBAC/PAT/MCP 与偏好存储 |
| [`crates/zql-engine`](crates/zql-engine) | 异步数据库驱动、`russh` SSH 隧道、连接池、`moka` 元数据缓存，以及 SQL、事务、数据编辑、导入、表设计、可编程对象、会话服务 |
| [`crates/zql-ops`](crates/zql-ops) | `AppServices` 与 `OpsHub`、后台任务协调器、存储适配器、备份/恢复、流式 SQL 文件执行、结构/数据对比、快照、检索、传输与 `.zqlpkg` 迁移引擎 |
| [`crates/zql-server`](crates/zql-server) | 嵌入式 Axum HTTP REST（`/api/*`）与 Streamable HTTP MCP 服务端（`/mcp`，20 个工具）、会话/PAT/MCP 鉴权与 `cli-endpoint.json` 本地发现 |
| [`crates/zql-cli`](crates/zql-cli) | 独立 `zql` 命令行与交互式 REPL（`repl`、`status`、`login`、`logout`、`profile`、`conn`、`sql`、`meta`、`export`、`api`） |
| [`crates/zql-ui-shell`](crates/zql-ui-shell) | 浅/深色 `ThemeTokens`、`AppState`、顶栏、资源管理器、文档标签栏、状态栏、命令面板（`⌘K`）、对象检索（`⌘P`）与通用弹窗 |
| [`crates/zql-ui-sql`](crates/zql-ui-sql) | SQL 工作台、Tree-sitter 编辑器、虚拟化结果网格、GPUI Canvas 图表、执行计划面板、命令控制台及历史/片段/文件抽屉 |
| [`crates/zql-ui-table`](crates/zql-ui-table) | 可编辑表数据网格、查询构造器、并发冲突弹窗、对象详情与表设计器、可编程对象管理、存储过程调用弹窗、GPUI Canvas ER 图 |
| [`crates/zql-ui-mgmt`](crates/zql-ui-mgmt) | 1100px 统一管理抽屉，覆盖全部 18 个运维、数据、MCP 与安全治理面板及访问令牌弹窗 |
| [`crates/zql-app`](crates/zql-app) | 原生桌面入口：GPUI 启动、系统菜单、单实例锁、退出保护、嵌入式 `ZqlServer` 与 30 秒 Cron 调度器 |

---

## 环境要求与常用命令

- **Rust 工具链**：Rust 稳定版（Edition 2024；当前基线验证于 macOS arm64 / `rustc 1.100.1`，仅需 Command Line Tools，无需完整 Xcode、CMake 或 OpenSSL）。

```sh
# 运行全仓 12 个 crate 的单元与集成测试
cargo test --workspace

# 运行严格 Clippy 静态检查（零告警）
cargo clippy --workspace --all-targets -- -D warnings

# 启动原生 GPUI 桌面工作台
cargo run -p zql-app

# 运行独立命令行工具 zql
cargo run -p zql-cli -- --help
cargo run -p zql-cli -- status
```

---

## 嵌入式服务、CLI 与环境变量

`zql-app` 启动后默认在回环地址 `127.0.0.1:15173` 拉起嵌入式 HTTP + MCP 服务端，并原子写入 `<ZQL_HOME>/runtime/cli-endpoint.json`（权限 `0600`），供 `zql` CLI 自动发现；MCP Streamable HTTP 端点位于 `http://127.0.0.1:<port>/mcp`（在「管理 → 外部集成 → MCP Server」中管理 Agent 密钥、允许来源与连接权限）。

| 环境变量 | 默认值 | 说明 |
| --- | --- | --- |
| `ZQL_HOME` | 系统应用数据目录（macOS `~/Library/Application Support/ZQL`，Windows `%LOCALAPPDATA%\ZQL`，Linux `$XDG_DATA_HOME/zql` 或 `~/.local/share/zql`） | 覆盖数据根目录（含 `data/zql.db`、`backups/`、`exports/`、`migrations/`、`logs/zql.log`、`runtime/`） |
| `ZQL_AUDIT_ALERT_ENABLED` | `false` | 开启服务端审计告警，配置后重启生效 |
| `ZQL_AUDIT_ALERT_WEBHOOK_URL` | 空 | 告警接收地址，生产环境请使用 HTTPS，禁止重定向 |
| `ZQL_AUDIT_ALERT_SIGNING_SECRET` | 空 | 可选签名密钥，签名以 `X-ZQL-Signature` 和 `X-MyDataDev-Signature-256` 两个请求头发送 |
| `ZQL_AUDIT_ALERT_COOLDOWN_SECONDS` / `MAX_EVENTS_PER_MINUTE` / `QUEUE_CAPACITY` | 30 / 60 / 100 | 后两项同样带 `ZQL_AUDIT_ALERT_` 前缀。上述告警配置兼容 `APP_AUDIT_ALERT_` 前缀 |
| `ZQL_MASTER_KEY` | 系统钥匙串（`ZQL`）或 `<home>/secrets/zql-master.key` | 显式指定主加密密钥材料（适合无头测试或隔离环境，避免触发系统钥匙串弹窗） |
| `ZQL_PORT` | `15173`（冲突时回退随机端口） | 嵌入式 HTTP/MCP 服务监听端口（设为 `0` 使用临时回环端口） |
| `ZQL_LOG` | *(未设置)* | Tracing 日志过滤规则（如 `debug,zql_app=trace`） |
| `ZQL_TRAY` | macOS / Windows 开启 | 设为 `0` 禁用。托盘可用时关闭窗口会隐藏应用（Windows 最小化），通过菜单退出可停止后台任务 |
| `ZQL_UPDATE_URL` | 未设置，不联网检查 | GitHub Releases 格式的 HTTPS 发布接口，需返回 `tag_name`、`html_url`。发行构建启动时自动检查，也可在菜单手动检查，确认后打开下载页 |
| `ZQL_THEME` | 持久化用户偏好 | 强制初始主题（`light` 或 `dark`） |
| `ZQL_OPEN_MGMT` | *(未设置)* | 启动时自动打开指定管理分区（如 `connections`、`mcp`、`audit`） |
| `ZQL_ALLOW_MULTI_INSTANCE` | `0` | 设为 `1` 跳过同目录单实例锁 |
| `ZQL_QUIT_AFTER_MS` | *(未设置)* | 启动 N 毫秒后自动退出（用于桌面启动冒烟验证） |
| `ZQL_SERVER` | 自动发现桌面端或当前 Profile | 覆盖 `zql` CLI 的目标服务地址（不继承 Profile 凭据） |
| `ZQL_TOKEN` | 当前 Profile 的 PAT | 覆盖 `zql` CLI 的个人访问令牌（`zql_pat_*`） |
| `ZQL_CONFIG` | `~/.config/zql/profiles.json` | 覆盖 `zql` CLI 配置文件路径 |

---

## 许可证

本项目采用 [Apache-2.0](Cargo.toml) 许可证。
