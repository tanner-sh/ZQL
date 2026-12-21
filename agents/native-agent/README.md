# ZQL Tier 2 独立原生数据库驱动代理（`agents/native-agent`）

本目录是完全独立的 Rust Cargo 工作区（内置独立 `[workspace]`），**严禁纳入根目录 `Cargo.toml`**，从而保证 ZQL 主程序始终满足 100% 纯 Rust、零外部 C/OCI/DPI/JVM 编译依赖红线。

## 产出的独立代理二进制

编译后可按 [ADR-0004](../../docs/adr/0004-tiered-driver-and-agent-architecture.md) 规范安装至 `<ZQL_HOME>/drivers/agents/`：

| 二进制名称 | 适用数据库 | 核心能力与后端模式 |
| --- | --- | --- |
| `zql-agent-oracle` | `oracle`、`oceanbase-oracle` | 默认编译自带纯 Rust Oracle TNS 协议握手探测（`CONNECT`/`ACCEPT`/`REFUSE`/`REDIRECT`/`RESEND`）与 OCI 运行时库自动发现；开启 `--features oci` 后在隔离进程内通过 `libloading` 动态加载 Oracle Instant Client（`libclntsh`）直接执行 SQL/元数据/例程，无需在编译期链接 C 头文件 |
| `zql-agent-dm` | `dm`（达梦 DM8） | 默认编译提供达梦 URL 解析、TCP 探测与 DPI 运行时库发现；开启 `--features dpi` 后在隔离进程内通过 `libloading` 动态加载达梦原生 `libdmdpi` 库，缺失动态库时给出结构化 `501` 诊断并引导 `DmJdbcDriver18.jar` |
| `zql-agent-h2` | `h2` | 默认内置 `tokio-postgres` 实连 H2 PostgreSQL Wire Server（`jdbc:postgresql://...` / `postgres://...` / `jdbc:h2:pg://...`），支持真取消（`CancelToken`）；检测到嵌入式 URL（`jdbc:h2:mem:` / `file:`）或原生 TCP 模式时返回清晰 `501` 引导 |

## 构建、测试与安装

```sh
# 1. 默认模式测试与零告警检查（无需安装 OCI / DM 客户端）
cd agents/native-agent
cargo test
cargo clippy --all-targets -- -D warnings

# 2. 开启 OCI / DPI 动态加载特性检查与构建
cargo test --all-features
cargo clippy --all-targets --all-features -- -D warnings
cargo build --release --features full

# 3. 默认安装 H2 原生代理和可构建的 JDBC 代理
cd ../..
./agents/install_agents.sh

# 4. 如需同时安装 Oracle 和达梦原生代理，显式启用对应特性
./agents/install_agents.sh --features full
```

缺少 `oci` 或 `dpi` 特性时，脚本会跳过相应的诊断代理，避免影响 JDBC 自动选择。脚本保留此前安装的二进制文件。如原有诊断代理仍被优先选中，可在连接中显式选择 JDBC 代理。

> 安全约束：所有数据库凭据仅通过 `stdin` NDJSON 请求体传递，禁止写入命令行参数或 `stderr` 日志；`ExecutionGuard` 与审计哈希链仍由 ZQL 主进程统一强制校验。

## JSON-RPC 2.0 通信协议

所有代理通过 `stdin`/`stdout` 换行分隔 JSON-RPC 2.0（NDJSON）通信，与 `crates/zql-engine/src/drivers/agent.rs` 字节级兼容，并同时支持规范 `session.*` 方法名与短驼峰别名：

- 会话生命周期：`session.open`（`open`）、`session.close`（`close`）、`session.ping`（`ping`，不传 `sessionId` 时返回代理能力探测）、`session.server_info`（`serverInfo`）
- 查询与执行：`session.query` / `session.multi_query`（`query` / `executeQuery` / `executeMultiQuery`，返回 `extraResultSets` 与 `warnings`）、`session.update`（`update` / `execute`）、`session.batch`（`batch`）、`session.cancel`（`cancel`）
- 事务：`session.tx_begin`（`beginTx`）、`session.tx_commit`（`commit`）、`session.tx_rollback`（`rollback`）
- 命名空间与结构元数据：`session.current_namespace`、`session.activate_namespace`、`session.list_namespaces`、`session.list_objects`、`session.inspect_columns`、`session.inspect_indexes`、`session.inspect_foreign_keys`、`session.inspect_ddl`
- 例程调用与参数自省：`session.invoke_routine`（`invokeRoutine`）、`session.inspect_routine_parameters`（`inspectRoutineParameters`）
