# ADR-0001：纯 Rust + GPUI 产品架构与零外部原生依赖约束

- **状态**：已采纳（Accepted）
- **日期**：2026-12-20
- **关联文档**：[架构与契约](../architecture.md)

## 背景

ZQL 面向数据库研发与运维场景，需要在桌面端、CLI、HTTP API 和 MCP 入口之间共享同一套领域模型、安全门禁与审计能力。产品发行需要保持构建链路单一，避免把 JVM、Node 或浏览器运行时带入主程序。

## 决策

1. **采用纯 Rust（Edition 2024）+ GPUI（`gpui-kit 1.1.0`）构建全栈**：
   - 将领域模型、方言引擎、本地存储、驱动池、运维任务、嵌入式服务端、CLI 与原生桌面界面收敛为 12 个无环工作区 crate。
   - 启用 `gpui-kit` 的 `gpui-pre`、`component`、`assets`、`tree-sitter` 特性（后续优化已用 `zql-ui-shell::sql_highlighter` 纯 Rust 11 方言增量状态机替代 `tree-sitter-sql` / `tree-sitter-sequel` 静态 C 语法表），依赖内置 `runtime_shaders`，保证 macOS 仅需 Command Line Tools 即可编译，无需完整 Xcode（GPUI 自身不依赖 CMake；上游 `tiberius 0.13.0` 原间接拉入的 `aws-lc-rs`/`cmake` 当前已由本地补丁 `patches/tiberius` 规避，见下文与 [TODO.md](../../TODO.md) `BUG-26`）。
2. **严守零外部 C / OpenSSL / JVM / Node 原生依赖红线**：
   - 全链路 TLS 统一以 `rustls` + `ring` 为标准（覆盖 PostgreSQL、MySQL、SQL Server、ClickHouse、FTPS、HTTP 客户端与 SSH 隧道）；上游 `tiberius 0.13.0` 原会间接启用 `tokio-rustls` 默认特性拉入 `aws-lc-rs`/`cmake`，当前已通过根 `Cargo.toml` `[patch.crates-io]` 与 `patches/tiberius` 本地补丁收敛至纯 `ring`，[TODO.md](../../TODO.md) 中 `BUG-26` 保留跟踪待上游原生支持纯 `ring` 特性后移除补丁，其余依赖不得新增非 `ring` TLS 或 `CMake` 依赖。
   - 本地元数据库采用 `rusqlite` 的 `bundled` 特性内嵌 SQLite。
   - Oracle、OceanBase Oracle 模式、达梦 DM8 与嵌入式 JVM H2 不在默认纯 Rust 构建中强塞专有 C/JVM 依赖；在保留完整方言能力的前提下，对未就绪驱动返回可操作的 HTTP `501` 诊断说明。
3. **外部 AI 协作统一经由标准 MCP Server 接入**：
   - 不在 `zql-store` 与桌面界面中增加内置聊天面板或独立 AI 数据表。

## 后果

- **正面**：桌面应用摆脱 JRE 与 Electron 开销，启动更快、内存更低、构建链路单一且跨端复用同一份安全门禁与方言实现。
- **权衡与演进**：Oracle / 达梦等专有驱动不在主二进制编译链内引入专有 C/JVM 依赖，现已通过 [ADR-0004](0004-tiered-driver-and-agent-architecture.md) 进程外 Agent 架构承接；备份存储的 SMB/NFS 已在 `zql-ops` 中内置纯 Rust 直连客户端（`smb2 0.44` 与 `nfs3_client 0.10`），留空共享名/导出路径时仍通过 `MountBackedStorage` 兼容既有操作系统挂载目录模式，详见[驱动与存储矩阵](../architecture.md#4-驱动矩阵引擎与运维服务)。
