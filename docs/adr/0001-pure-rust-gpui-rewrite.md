# ADR-0001：纯 Rust + GPUI 产品架构与零外部原生依赖约束

- **状态**：已采纳（Accepted）
- **日期**：2026-12-20
- **关联文档**：[架构与契约](../architecture.md)

## 背景

ZQL 面向数据库研发与运维场景，需要在桌面端、CLI、HTTP API 和 MCP 入口之间共享同一套领域模型、安全门禁与审计能力。产品发行需要保持构建链路单一，避免把 JVM、Node 或浏览器运行时带入主程序。

## 决策

1. **采用纯 Rust（Edition 2024）+ GPUI（`gpui-kit 1.0.0`）构建全栈**：
   - 将领域模型、方言引擎、本地存储、驱动池、运维任务、嵌入式服务端、CLI 与原生桌面界面收敛为 12 个无环工作区 crate。
   - 启用 `gpui-kit` 的 `gpui-pre`、`component`、`assets`、`tree-sitter` 特性（后续优化已用 `zql-ui-shell::sql_highlighter` 纯 Rust 11 方言增量状态机替代 `tree-sitter-sql` / `tree-sitter-sequel` 静态 C 语法表），依赖内置 `runtime_shaders`，保证 macOS 仅需 Command Line Tools 即可编译，无需完整 Xcode 或 CMake。
2. **严守零外部 C / OpenSSL / JVM / Node 原生依赖红线**：
   - 全链路 TLS 统一使用 `rustls` + `ring`（覆盖 PostgreSQL、MySQL、SQL Server、ClickHouse、FTPS、HTTP 客户端与 SSH 隧道）。
   - 本地元数据库采用 `rusqlite` 的 `bundled` 特性内嵌 SQLite。
   - Oracle、OceanBase Oracle 模式、达梦 DM8 与嵌入式 JVM H2 不在默认纯 Rust 构建中强塞专有 C/JVM 依赖；在保留完整方言能力的前提下，对未就绪驱动返回可操作的 HTTP `501` 诊断说明。
3. **外部 AI 协作统一经由标准 MCP Server 接入**：
   - 不在 `zql-store` 与桌面界面中增加内置聊天面板或独立 AI 数据表。

## 后果

- **正面**：桌面应用摆脱 JRE 与 Electron 开销，启动更快、内存更低、构建链路单一且跨端复用同一份安全门禁与方言实现。
- **权衡**：Oracle / 达梦原生直连与 SMB/NFS 原生协议客户端需通过后续可选特性或操作系统挂载点补齐，并已在驱动/存储矩阵中明确边界。
