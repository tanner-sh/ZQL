# ADR-0004：按数据库成熟度分级的混合驱动与进程外 JSON-RPC 2.0 代理架构

- **状态**：已采纳（Accepted）
- **日期**：2026-12-20
- **关联文档**：[产品原则](../../PRODUCT.md)、[架构与契约 §4.1](../architecture.md#41-数据库驱动实现矩阵按成熟度分级)、[ADR-0001](0001-pure-rust-gpui-rewrite.md)、[ADR-0003](0003-execution-guard-and-dialect-boundary.md)

## 背景

ZQL 主程序严格遵守纯 Rust、零外部原生编译依赖红线（不引入 OpenSSL、JVM、ODBC/OCI 动态库编译依赖）。在 11 种目标数据库中，PostgreSQL、MySQL/MariaDB/OceanBase-MySQL、SQL Server、SQLite 与 ClickHouse 已具备成熟的纯 Rust 驱动，但 Oracle、OceanBase（Oracle 模式）、达梦 DM8 与嵌入式 H2 缺乏稳定的纯 Rust 协议实现，同时企业环境中老旧 SQL Server（TLS 1.0/1.1 或域认证）也存在原生 `tiberius` 握手兼容边界。

如果通过 FFI 在编译期静态/动态链接 ODPI-C 或系统 unixODBC，会破坏跨平台打包体验、带来 ABI 崩溃风险并抬高用户本机配置门槛；如果放任这些库永久返回 `501`，又无法覆盖常见企业与信创场景。

## 决策

1. **采用按数据库成熟度分级的三层混合驱动策略（`DriverTier`）**：
   - **Tier 1（主进程纯 Rust 内置，`DriverTier::Native`）**：SQLite、PostgreSQL、MySQL / MariaDB / OceanBase-MySQL、SQL Server（`tiberius` + `rustls`）、ClickHouse（HTTP + `rustls`），以及使用 PG 兼容 URL 的 H2。
   - **Tier 2（独立原生二进制 Sidecar 插件位，`DriverTier::SidecarNative`）**：面向 Oracle / OceanBase-Oracle 预留进程外原生二进制扩展位（`<ZQL_HOME>/drivers/agents/zql-agent-<db>` 或 `ZQL_AGENT_BIN_<DB>`）；未部署独立原生 Agent 时平滑回退至 Tier 3 通用 JDBC Agent。后续官方纯 Rust 驱动成熟并通过实库回归后可直接升入 Tier 1。
   - **Tier 3（通用可选 JDBC 代理，`DriverTier::JdbcAgent`）**：在仓内独立目录 `agents/jdbc-agent/` 维护零第三方运行时依赖的 `zql-jdbc-agent.jar`（不纳入 Rust `Cargo.toml` 构建链），运行时动态扫描 `<ZQL_HOME>/drivers/jdbc/*.jar` 加载厂商驱动，一次性承接 Oracle、OceanBase-Oracle、达梦 DM8、嵌入式 H2，以及老旧 SQL Server 等兼容降级场景。
2. **连接级可选驱动模式（`DriverMode`）与统一进程外 `AgentSession`**：
   - 连接配置新增 `driver_mode`（`auto` / `native` / `external-agent` / `jdbc-agent`，默认 `auto`），在 `zql-store` SQLite 迁移 v3 持久化，缺省字段使用产品默认值。
   - `zql-engine` 新增 `AgentSession` 实现统一的 `DbSession` trait，通过 `stdin`/`stdout` 换行分隔 JSON-RPC 2.0（NDJSON）与子进程通信，标准错误安全转发至 `tracing`；单子进程按会话池化复用并在崩溃时自动剔除重建。
   - 安全与隧道边界不变：`ExecutionGuard`、审计哈希链与 `russh` SSH 隧道端口重写仍在 `zql-engine` 主进程强制执行；连接凭据仅经 `stdin` 传递，禁止写入命令行参数或日志。
3. **补强内置驱动健壮性**：
   - `MySqlSession` 取消/超时时在后台通过独立短连接发送 `KILL QUERY <connection_id>` 真实终止远端慢查询。
   - `MsSqlSession` TDS 握手失败时提示老旧 TLS/域认证场景可切换 `jdbc-agent` 兼容模式。
   - `zql-jdbc-agent` 采用容错且防静默截断的列解码器（精确 `DECIMAL` 字符串、未知专有类型回退文本；完整读取 `BLOB`/`CLOB`/`NCLOB` 与二进制列，单值超过 `16 MiB` 二进制或 `16 × 1024 × 1024` 字符时明确返回超限错误，禁止静默截断或将预览写入备份，详见[架构与契约 §4.1.1](../architecture.md#411-agent-组件准备与导入)）。

## 后果

- **主程序红线零妥协**：`cargo build`、`cargo test` 与桌面安装包依旧 100% 纯 Rust、零 JVM/ODBC/OCI 编译依赖；未配置外置 Agent 或厂商 JAR 时仍返回清晰可操作的 HTTP `501` 诊断。
- **扩展与运维成本可控**：新增厂商或信创数据库只需放入对应官方 JDBC JAR，并结合 `zql-dialects` 即可工作；单驱动进程崩溃或内存占用与 GPUI 主窗口完全隔离。
- **额外复杂度**：需维护 Rust `AgentSession` 与外部 Agent 的 JSON-RPC 2.0 帧契约及运行时探测接口（`GET /api/system/drivers` 与桌面「驱动运行时」面板）。
