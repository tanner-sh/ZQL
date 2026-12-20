# ADR-0001：纯 Rust + GPUI 重写与零外部原生依赖约束

- **状态**：已采纳（Accepted）
- **日期**：2026-12-20
- **关联文档**：[架构与契约](../architecture.md)、[原版基线参考](../reviews/legacy-mydatadev-baseline.md)

## 背景

前代原型 `MyDataDev`（v1.0.3）采用 Java 17 / Spring Boot + React / Ant Design + Electron + Node.js CLI 四栈组合，桌面发行需捆绑 JRE 与 Chromium，内存占用、冷启动时间与跨栈维护成本较高，且前后端通过本地 HTTP 中转所有交互。

同时，前代项目已在最终演进中移除了内置 AI 助手（仅保留 MCP Server 对外提供 AI 协作能力）。

## 决策

1. **采用纯 Rust（Edition 2024）+ GPUI（`gpui-kit 1.0.0`）单语言重塑全栈**：
   - 将领域模型、方言引擎、本地存储、驱动池、运维任务、嵌入式服务端、CLI 与原生桌面界面收敛为 12 个无环工作区 crate。
   - 启用 `gpui-kit` 的 `gpui-pre`、`component`、`assets`、`tree-sitter-sql` 特性，依赖内置 `runtime_shaders`，保证 macOS 仅需 Command Line Tools 即可编译，无需完整 Xcode 或 CMake。
2. **严守零外部 C / OpenSSL / JVM / Node 原生依赖红线**：
   - 全链路 TLS 统一使用 `rustls` + `ring`（覆盖 PostgreSQL、MySQL、SQL Server、ClickHouse、FTPS、HTTP 客户端与 SSH 隧道）。
   - 本地元数据库采用 `rusqlite` 的 `bundled` 特性内嵌 SQLite。
   - Oracle、OceanBase Oracle 模式、达梦 DM8 与嵌入式 JVM H2 不在默认纯 Rust 构建中强塞专有 C/JVM 依赖；在保留完整方言能力的前提下，对未就绪驱动返回可操作的 HTTP `501` 诊断说明。
3. **永久不恢复已淘汰的内置 AI 助手**：
   - 不在 `zql-store` 与界面中重建内置 AI 聊天面板或相关数据表；所有外部 AI 协作统一经由标准 MCP Server 接入。

## 后果

- **正面**：桌面应用摆脱 JRE 与 Electron 开销，启动更快、内存更低、构建链路单一且跨端复用同一份安全门禁与方言实现。
- **权衡**：Oracle / 达梦原生直连与 SMB/NFS 原生协议客户端需通过后续可选特性或操作系统挂载点补齐，并已在驱动/存储矩阵中明确边界。
