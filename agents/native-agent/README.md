# ZQL Tier 2 独立原生数据库驱动代理（`agents/native-agent`）

本目录是完全独立的 Rust Cargo 工作区（内置独立 `[workspace]`），**严禁纳入根目录 `Cargo.toml`**，从而保证 ZQL 主程序始终满足 100% 纯 Rust、零外部 C/OCI/DPI/JVM 编译依赖红线。

## 单一二进制与 `argv[0]` 多后端路由

为避免 3 个独立可执行文件重复链接 Tokio / Serde / JSON-RPC 运行时，`agents/native-agent` 统一产出**单一二进制 `zql-native-agent`**，并采用与主仓一致的 `[profile.release]`（`opt-level = "z"`、`lto = "thin"`、`codegen-units = 1`、`strip = "symbols"`、`panic = "abort"`）与 `[profile.dist]`（`lto = "fat"`）：

- **自动路由（兼容 `zql-engine` 发现协议）**：将 `zql-agent-oracle` / `zql-agent-dm` / `zql-agent-h2` 作为指向 `zql-native-agent` 的软链接（或同名副本）安装至 `<ZQL_HOME>/drivers/agents/`，进程启动时按 `argv[0]` 文件名自动分派到对应后端。
- **显式调用（便于调试与测试）**：直接运行 `zql-native-agent oracle|dm|h2` 或 `zql-native-agent --backend <oracle|dm|h2>`。

| 软链 / 后端名 | 适用数据库 | 可选 Cargo 特性 | 核心能力与后端模式 |
| --- | --- | --- | --- |
| `zql-agent-oracle`（`oracle`） | `oracle`、`oceanbase-oracle` | `oci` | 默认自带纯 Rust Oracle TNS 协议握手探测与 OCI 运行时库自动发现；开启 `--features oci` 后通过 `libloading` 动态加载 Oracle Instant Client（`libclntsh`）直接执行 SQL/元数据/例程，编译期零 C 头文件依赖 |
| `zql-agent-dm`（`dm`） | `dm`（达梦 DM8） | `dpi` | 默认提供达梦 URL 解析、TCP 探测与 DPI 运行时库发现；开启 `--features dpi` 后通过 `libloading` 动态加载达梦原生 `libdmdpi` 库，缺失动态库时给出结构化 `501` 诊断并引导 `DmJdbcDriver18.jar` |
| `zql-agent-h2`（`h2`） | `h2` | `h2`（默认启用） | 启用 `h2` 特性时仅按需引入 `tokio-postgres` 实连 H2 PostgreSQL Wire Server（`jdbc:postgresql://...` / `postgres://...` / `jdbc:h2:pg://...`），支持真取消（`CancelToken`）；独立编译 Oracle/达梦时可传 `--no-default-features` 彻底剥离 `tokio-postgres` |

## 构建、测试与安装

```sh
# 1. 默认模式（含 h2）测试与零告警检查（无需安装 OCI / DM 客户端）
cd agents/native-agent
cargo test
cargo clippy --all-targets -- -D warnings

# 2. 开启全部特性（h2 + oci + dpi）与无默认特性精简模式检查
cargo test --all-features
cargo clippy --all-targets --all-features -- -D warnings
cargo test --no-default-features
cargo clippy --all-targets --no-default-features -- -D warnings

# 3. 发行构建（默认全功能 / 或仅 Oracle 无 tokio-postgres / 或 fat LTO 最小体积）
cargo build --release --features full
cargo build --release --no-default-features --features oci
cargo build --profile dist --features full

# 4. 默认安装 zql-native-agent + zql-agent-h2 软链与可构建的 JDBC 代理
cd ../..
./agents/install_agents.sh

# 5. 同时安装 Oracle、达梦与 H2 兼容软链（可选加 --dist 启用 fat LTO）
./agents/install_agents.sh --features full
```

缺少 `oci` / `dpi` / `h2` 特性时，`agents/install_agents.sh` 会跳过对应仅诊断模式的兼容软链，避免遮蔽可用的 JDBC 代理自动路由。

> 安全约束：所有数据库凭据仅通过 `stdin` NDJSON 请求体传递，禁止写入命令行参数或 `stderr` 日志；`ExecutionGuard` 与审计哈希链仍由 ZQL 主进程统一强制校验。

## JSON-RPC 2.0 通信协议

所有后端通过 `stdin`/`stdout` 换行分隔 JSON-RPC 2.0（NDJSON）通信，与 `crates/zql-engine/src/drivers/agent.rs` 字节级兼容，并同时支持规范 `session.*` 方法名与短驼峰别名：

- 会话生命周期：`session.open`（`open`）、`session.close`（`close`）、`session.ping`（`ping`，不传 `sessionId` 时返回代理能力探测）、`session.server_info`（`serverInfo`）
- 查询与执行：`session.query` / `session.multi_query`（`query` / `executeQuery` / `executeMultiQuery`，返回 `extraResultSets` 与 `warnings`）、`session.update`（`update` / `execute`）、`session.batch`（`batch`）、`session.cancel`（`cancel`）
- 事务：`session.tx_begin`（`beginTx`）、`session.tx_commit`（`commit`）、`session.tx_rollback`（`rollback`）
- 命名空间与结构元数据：`session.current_namespace`、`session.activate_namespace`、`session.list_namespaces`、`session.list_objects`、`session.inspect_columns`、`session.inspect_indexes`、`session.inspect_foreign_keys`、`session.inspect_ddl`
- 例程调用与参数自省：`session.invoke_routine`（`invokeRoutine`）、`session.inspect_routine_parameters`（`inspectRoutineParameters`）
