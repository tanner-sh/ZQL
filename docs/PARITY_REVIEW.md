# ZQL 与 MyDataDev 对齐审查

审查基线是 `/Users/tanner/Documents/projects/MyDataDev` 的 v1.0.3，审查对象是当前 ZQL 工作区。审查范围覆盖源码、路由、功能规格、依赖、测试和关键安全路径。

## 验证结果

- `cargo check --workspace` 通过
- `cargo test --workspace` 通过，共 158 个测试用例及文档测试
- `cargo clippy --workspace --all-targets -- -D warnings` 通过
- `git diff --check` 通过
- 工作区整体 `cargo fmt --all -- --check` 仍失败。原因是仓库已有大量格式差异，本次没有用全量格式化重写无关文件

## 对齐结论

ZQL 的核心 Rust 引擎、GPUI 桌面工作区、CLI、MCP、安全门禁、审计、元数据、表格编辑、备份恢复、迁移和后台任务已经形成完整骨架，已有测试覆盖的主链路较稳定。对齐程度较高的部分集中在桌面内置调用和核心服务层。

仍未达到原版本范围的内容主要集中在远程 REST 契约、数据库驱动、系统集成和若干明确写入规格的高级能力。它们会影响 Web 客户端、第三方 API 调用和部分生产环境部署。

## 未对齐项

### P0 远程 REST API 契约缺口

ZQL 当前路由集中在连接、SQL 执行、少量元数据、导出和活动任务，见 `crates/zql-server/src/api.rs`。原版本前端和后端还使用了以下接口族，当前没有等价路由或只提供了不完整替代。

- 管理访问控制、用户组、权限模板和管理员令牌
- 审计查询、审计导出和审计完整性操作
- 备份、恢复、存储配置和原生工具
- 数据表查询、提交、预览、冲突行和参数化导出
- 完整元数据详情、表属性、表关系、Oracle 存储、行数和补全目录
- 迁移、Schema Diff、Schema Snapshot
- 会话与锁诊断
- 定时查询及其状态流
- SQL 历史、统计、参数、分页和参数化导出
- SQL 文件上传、CSV/XLSX 导入和执行日志
- SQL 片段和 MCP 配置管理

桌面 GPUI 目前能通过进程内服务绕开其中一部分，所以核心桌面路径可以运行。远程 Web 客户端、旧版 API 调用方和依赖这些路由的第三方集成无法按原协议工作。建议优先建立 API 兼容层，再逐项补齐响应结构和 SSE 流。

### P0 数据库驱动没有覆盖原版本的 11 种类型

`crates/zql-engine/src/drivers/mod.rs` 的实际连接分支可用类型是 SQLite、PostgreSQL、MySQL/MariaDB/OceanBase MySQL、SQL Server、ClickHouse，以及有限的 H2 URL 兼容路径。Oracle、OceanBase Oracle、Dameng 会进入明确的 unsupported 诊断分支。

`zql-dialects` 虽然注册了 11 种方言，因此方言测试通过并不等于连接驱动已经对齐。README 中的“支持 11 种数据库”容易造成过度承诺。建议将产品能力拆成“方言支持”和“可连接驱动支持”，并优先补齐 Oracle、Dameng、OceanBase Oracle 的连接、元数据、事务和导入导出测试。

### P1 OIDC 与原版本认证模式缺口

`crates/zql-server/src/auth.rs` 的 `AuthMode` 只有 `Disabled` 和 `Local`。原版本包含 OAuth2/OIDC 登录和组织级 SSO 配置。当前本地认证和 PAT/MCP 权限路径已有实现，但无法替代 OIDC 的发现、回调、令牌刷新、用户映射和登出语义。

### P1 SMB/NFS 原生存储缺口

`crates/zql-ops/src/storage.rs` 的本地存储使用操作系统目录，SFTP 路径有独立实现。原版本还提供 SMB 2/3 和 NFSv3 客户端能力。把网络共享先挂载到操作系统再使用可以作为部署方案，但不满足原版本的存储配置、连接测试和跨平台错误处理契约。

### P1 桌面托盘和更新检查缺口

`zql-app` 当前提供窗口菜单、数据目录、日志目录和 CLI 安装入口。与原 Electron 桌面集成相比，未发现系统托盘、隐藏到托盘、托盘菜单、版本更新检查和更新状态提示的等价实现。

### P1 分页实现仍以 offset 为主

`SqlPageRequest` 和 `DataEditService` 的 cursor payload 都保存 offset。原规格要求表浏览优先使用 Keyset Cursor，并保留 offset 作为回退方案。当前服务端查询、排序和过滤存在，深分页场景仍会受到 offset 扫描成本和数据变化导致的重复或跳过影响。

### P2 调度状态持久化风险

备份、定时查询和快照调度记录包含 `last_run_at` 类字段，但当前调度执行链没有看到每次成功或失败后持久化更新这些字段的完整路径。长时间运行、重启恢复或固定时间调度可能重复执行任务。建议为每类调度记录补齐原子状态更新、运行锁、失败重试和审计事件，并增加跨重启测试。

## 本次代码审查修复

### SQL 执行注册表泄漏

修复了获取连接池、打开专用会话或开始脚本事务失败时没有注销 execution token 的问题。现在失败路径会清理注册表，避免后续取消请求指向已结束执行。

涉及 `crates/zql-engine/src/sql.rs` 的单条执行、脚本执行和分页查询路径。

### 手动事务提交失败后的事务丢失

原逻辑会在调用数据库 COMMIT 或 ROLLBACK 前移除事务。数据库操作失败后，事务无法再次处理。现在事务会在成功结束后才从注册表移除，失败时保留并允许重试，同时阻止并发结束同一事务。

涉及 `crates/zql-engine/src/sql.rs` 的 `finish_transaction`。

### MCP 取消请求跨代理串扰

原逻辑只用 JSON-RPC request id 作为取消键。不同 MCP agent 或 session 使用相同 id 时可能互相取消请求。现在取消键包含 agent、session 和 request id，并对带 session 的取消通知执行会话归属校验。

涉及 `crates/zql-server/src/mcp.rs`。

### SQL 编辑器会话保存不完整

原逻辑只保存 `dirty` 标志，编辑器内容没有回写到会话恢复字段，重启后会恢复到打开时的旧 SQL。现在观察编辑器变更并同步保存实际缓冲区内容。

涉及 `crates/zql-ui-sql/src/workspace.rs` 和 `crates/zql-ui-shell/src/state.rs`。当前实现会在编辑变更时持久化偏好，后续可增加防抖以降低高频磁盘写入。

### 本地备份路径穿越

原本地存储会直接拼接上传文件名，也会直接使用下载和删除传入路径。现在上传只允许普通文件名，读取和删除会 canonicalize 并校验路径位于配置的本地存储目录内。

涉及 `crates/zql-ops/src/storage.rs`。

## 建议实施顺序

1. 补齐 REST 兼容层和响应结构，先覆盖数据编辑、元数据详情、备份恢复、调度、审计和 SQL 历史
2. 补齐 Oracle、Dameng、OceanBase Oracle 驱动，并为每个驱动建立连接、元数据、事务和导入导出验收矩阵
3. 增加 OIDC、SMB/NFS、托盘和更新检查
4. 将表浏览升级为 keyset 优先，并补充大表、排序键不唯一和并发修改场景
5. 修复调度 `last_run_at` 持久化和重启恢复语义
6. 为编辑器会话保存加入防抖，并增加“输入后重启恢复原文”的回归测试
