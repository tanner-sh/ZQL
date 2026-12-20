# ADR-0003：统一安全门禁 `ExecutionGuard` 与 11 方言抽象边界

- **状态**：已采纳（Accepted）
- **日期**：2026-12-20
- **关联文档**：[产品原则](../../PRODUCT.md)、[架构与契约 §2](../architecture.md#2-核心领域与安全门禁)

## 背景

数据库工具面向多种异构引擎（PostgreSQL、MySQL/MariaDB、Oracle、达梦、OceanBase、SQL Server、SQLite、ClickHouse、H2），且高危操作入口众多（SQL 编辑器、表数据行内编辑、可视化表设计器、导入/恢复、异构迁移、CLI、MCP）。如果安全校验散落在前端按钮或各业务服务中，极易在某条次级路径被绕过；如果方言 SQL 拼接散落在引擎与 UI 层，后续扩展或修复将产生大量重复与分歧。

## 决策

1. **将安全门禁下沉至零 I/O 核心层 `zql-core::ExecutionGuard`**：
   - 统一强制三道闸门：只读连接拒绝所有非 `Query` 操作（`403`）；`prod` 环境要求传入与连接名完全一致的确认字符串（`409`）；任何缺少顶层 `WHERE` 的 `UPDATE`/`DELETE` 要求二次确认（`409` 并列出命中的语句）。
   - 行内编辑额外引入 HMAC-SHA256 签名的 `RowLocatorCodec` 与乐观并发检查，冲突时返回线上最新行数据由用户决定，不静默覆盖。
   - UI、HTTP REST、CLI、MCP、后台任务全部复用 `ExecutionGuard`，前端禁用按钮仅作体验提示，不视为安全边界。
2. **以 `zql-dialects::DatabaseDialect` 作为唯一方言抽象层**：
   - 所有 11 种数据库及 `DefaultDialect` 的语法差异、标识符转义、分页下推、DDL 生成、`EXPLAIN`、冲突导入语句、可编程对象元数据查询、活跃/阻塞会话 SQL 与跨方言类型映射，统一通过 `DatabaseDialect` / `SchemaObjectSql` 提供并按确定优先级解析。

## 后果

- 新增任何操作入口（例如新 MCP 工具或 CLI 子命令）都天然继承完整的生产保护与只读限制，并能用纯单元测试在 `zql-core` / `zql-dialects` 快速覆盖边界条件。
- 代价是所有写入路径的请求与错误协议必须透传 `production_confirmation` 与 `unscoped_mutation_confirmed` 字段，并正确处理 `409` 二次确认回环。
