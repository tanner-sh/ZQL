# ADR-0002：桌面进程内直调与本地回环 HTTP / MCP 双入口

- **状态**：已采纳（Accepted）
- **日期**：2026-12-20
- **关联文档**：[架构与契约 §5](../architecture.md#5-嵌入式服务端mcp-与-cli-契约)

## 背景

ZQL 同时面向三类调用方：原生 GPUI 桌面用户、终端开发者（`zql` CLI / REPL）以及外部 AI 代理（Streamable HTTP MCP 客户端）。如果让桌面界面像 Electron 架构一样经 HTTP JSON 序列化调用本地后端，会带来无谓的序列化和网络开销；而如果让 `zql` CLI 直接打开本地 SQLite 与钥匙串，则容易引发并发竞争、连接池无法复用及跨二进制钥匙串重复授权弹窗。

## 决策

1. **桌面 UI 进程内直调 `AppServices`**：
   - `zql-app` 在进程内构建单一 `Arc<AppServices>`，直接注入各 GPUI 工作区视图，无本地 HTTP 序列化损耗。
2. **嵌入式回环 HTTP + MCP 服务端（`zql-server`）**：
   - `zql-app` 启动时在同一进程内拉起 Axum 服务，默认绑定 `127.0.0.1:15173`（可通过 `ZQL_PORT` 覆写，端口冲突时自动回退临时端口），同时暴露 `/api/*` 与 `/mcp`（Streamable HTTP，20 个工具）。
   - 绑定成功后以 `0600` 权限原子写入 `<ZQL_HOME>/runtime/cli-endpoint.json`，退出或句柄释放时自动删除。
3. **统一后端复核与入口权限隔离**：
   - CLI 与 MCP 共用同一套 `AppServices`、`ExecutionGuard` 与 SHA-256 审计哈希链。
   - MCP 强制校验 Agent Bearer Key、`Origin` 白名单、每 Agent 连接权限级别（`READ_ONLY` / `DATA_WRITE` / `FULL`）与会话 TTL，且响应显式保留全部 `null` 字段。
   - CLI 通过 `--server` 显式覆盖目标地址时，绝不隐式携带命名 Profile 中的保存凭据；PAT 禁止调用管理员与令牌管理接口。

## 后果

- 桌面界面获得零拷贝/低延迟的原生响应，同时 `zql` CLI 与外部 MCP 客户端能零配置自动发现并复用桌面端的连接池、密钥链与审计能力。
- 退出流程必须由 `EndpointFileGuard` 与单实例锁妥善收尾，避免残留失效的 `cli-endpoint.json`。
