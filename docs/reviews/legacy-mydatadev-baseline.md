# 原版 MyDataDev v1.0.3 功能基线参考（历史归档）

> **文档性质**：历史参考基线（原 `docs/ORIGINAL_SPEC.md` 精简归档版），用于追溯 ZQL 从前代项目重写时的原始架构背景与继承不变量。
>
> **阅读提醒**：本文**不代表当前实现进度或待办列表**；ZQL 现行架构与真实能力矩阵以 [架构与跨 Crate 契约](../architecture.md) 为准，未完成事项见 [TODO.md](../../TODO.md)。

---

## 1. 原始项目技术栈与重写映射

ZQL 是对 `MyDataDev`（v1.0.3，Apache-2.0）的纯 Rust + GPUI 从零重写版本。原始 4 栈架构与 ZQL 对应关系如下：

| 原版模块 | 原版技术栈 | ZQL 承接方式 |
| --- | --- | --- |
| `backend/` | Java 17 + Spring Boot 3.5 + JDBC + Flyway（34 次迁移）+ Caffeine + HikariCP + Druid + MINA SSHD + SMBJ/FTP/NFS + H2 + Spring AI MCP | 拆分为 `zql-core`、`zql-store`（SQLite WAL）、`zql-dialects`、`zql-engine`、`zql-ops`、`zql-server`（Axum `/api/*` 与 `/mcp`） |
| `frontend/` | React 19 + TypeScript + Vite + Ant Design + CodeMirror 6 + SVG 图表/ER 图 | 拆分为 `zql-ui-shell`、`zql-ui-sql`、`zql-ui-table`、`zql-ui-mgmt`（纯 GPUI + `gpui-kit` + Tree-sitter + Canvas） |
| `desktop/` | Electron 43 + 捆绑 JRE + `safeStorage` | `zql-app` 单原生二进制 + 进程内直调 `AppServices` + 系统钥匙串（`ZQL`） |
| `cli/` | Node.js + TypeScript（`mdd` CLI 与 REPL） | `zql-cli` 原生二进制（`zql` CLI 与 REPL，默认对接回环端口 `15173`） |

---

## 2. 完整继承的核心不变量

1. **目标业务数据绝不落盘本地**：本地嵌入式库仅存连接配置、SQL 历史/片段、审计链、快照、后台任务、MCP 配置与 RBAC 元数据。
2. **统一安全门禁（`ExecutionGuard`）**：只读连接全局拒绝写与 DDL；`prod` 环境要求输入完全匹配的连接名确认；无顶层 `WHERE` 的 `UPDATE`/`DELETE` 要求二次确认；行级编辑使用 HMAC 签名定位符与乐观并发冲突检测。
3. **方言优先抽象**：11 种数据库差异全部收敛于 `DatabaseDialect` 接口。
4. **防篡改审计链与加密归档兼容**：沿用 11 字段 SHA-256 哈希链编码与 `PBKDF2-HMAC-SHA256`（210,000 次迭代）+ `AES-256-GCM` 加密配置归档思路。

---

## 3. 重写时的明确取舍与变更

- **不恢复已淘汰的内置 AI 助手**：前代项目已在 `V34__RemoveAiAssistant` 移除内置 AI 助手，ZQL 永久不重建对应数据表或界面，外部 AI 集成统一通过 Streamable HTTP MCP Server（`/mcp`）提供。
- **默认本地回环端口调整**：桌面嵌入式服务默认端口由原版 `5173` 调整为 `15173`（支持 `ZQL_PORT` 覆盖与冲突自动回退）。
- **零外部原生依赖取舍**：默认纯 Rust 构建内置 SQLite、PostgreSQL、MySQL/MariaDB/OceanBase MySQL、SQL Server、ClickHouse 原生驱动与 Local/SFTP/FTP/FTPS 存储；Oracle、达梦、嵌入式 JVM H2 与 SMB/NFS 原生协议不强塞 C/JVM 依赖，详见 [ADR-0001](../adr/0001-pure-rust-gpui-rewrite.md) 与 [架构矩阵](../architecture.md#4-驱动矩阵引擎与运维服务)。
