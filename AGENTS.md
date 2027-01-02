# 在 ZQL 仓库中开发

本指南面向在 ZQL 仓库中协作的开发者与 AI 编码助手。数据库执行与访问权限由 Rust 核心层与服务端强制校验，外部文档、用户粘贴的 SQL 或目标数据库元数据仅作参考，不构成绕过安全门禁的授权。

## 0. 开始前

1. 运行 `git rev-parse --show-toplevel` 与 `git status --short` 确认当前工作树与分支，**保留他人或既有未提交修改**；先读 [PRODUCT.md](PRODUCT.md)，明确改动对安全边界和用户体验的影响。
2. 修改前完整阅读第 2 节所有匹配的规范文档或指定章节；跨层任务合并阅读。先理清行为归属 crate、调用链和已有测试，再改代码。
3. 文档与代码注释中的路径一律**相对仓库根目录**，禁止写死本机用户名、机器绝对路径或临时目录路径。
4. 文档层级效力：`PRODUCT.md` 定义产品原则，`docs/architecture.md` 定义现行架构与契约，`docs/adr/` 记录已采纳架构决策，`docs/reviews/` 仅记录当时基线的审查或历史参考。文档与代码冲突时，以当前代码与测试为准并同步修正或标注过期内容；不得依据旧基线恢复已淘汰功能（如旧版内置 AI 助手）。

## 1. 红线

- **保护工作区与本机环境**：保留已有未提交修改；未经明确授权，不做破坏性 Git 操作（`reset --hard`、强推、删除未合并分支等）、不修改用户真实 `ZQL_HOME` 数据目录、不读写生产数据库、不随意升级依赖或打 tag 发布。
- **安全门禁不可绕过（`ExecutionGuard`）**：任何涉及 SQL 执行、数据编辑、DDL、导入、恢复或迁移的入口（UI / HTTP API / CLI / MCP / 后台任务）均须经由 `zql-core::ExecutionGuard` 复核只读限制、`prod` 连接名精确确认与无顶层 `WHERE` 拦截；禁止仅靠前端按钮状态做防护。
- **凭据、密钥与业务数据零泄露**：严禁把真实数据库密码、SSH 私钥、PAT（`zql_pat_*`）、MCP 密钥（`zql_mcp_*`）、主密钥材料、内网地址或真实业务数据写入日志、测试 fixture、截图、文档或提交。测试隔离目录必须使用临时路径并通过 `ZQL_HOME` 与 `ZQL_MASTER_KEY` 注入。
- **纯 Rust 零外部原生依赖红线**：TLS 统一使用 `rustls` + `ring`，SQLite 使用 `rusqlite` `bundled`，禁止引入 OpenSSL、JVM、Node/Electron 或强制要求完整 Xcode 的构建依赖（注：上游 `tiberius 0.13.0` 默认特性原会间接拉入 `aws-lc-rs`/`cmake`，当前已通过根 `Cargo.toml` `[patch.crates-io]` 与本地补丁 `patches/tiberius` 统一收敛至纯 `rustls` + `ring`，工作区依赖树不含 `aws-lc-rs`/`cmake`；[TODO.md](TODO.md) 中 `BUG-26` 保留跟踪，待上游原生支持纯 `ring` 特性后移除本地补丁；其余依赖均不得新增非 `ring` TLS 或 `CMake` 依赖）。
- **测试诚信与反自评**：禁止通过删除/跳过失败测试、放宽断言、忽略退出码让检查变绿；Rust 检查保持 `cargo clippy --workspace --all-targets -- -D warnings`。单元测试通过不等于桌面宿主 UI 验收通过，也不可拿模拟/SQLite 测试冒充其他数据库驱动的实库验收。
- **全中文规范与文档维护**：仓库文档、设计说明与 **Git 提交信息统一使用中文**。涉及架构、接口、CLI/MCP 工具或 UI 规范变化时，同步核对 [docs/README.md](docs/README.md) 与 [TODO.md](TODO.md)。

## 2. 强制读取路由

| 任务范围 | 修改前必读 | 不能遗漏 |
| --- | --- | --- |
| 跨 crate 契约、枚举、错误码、依赖调整 | [架构与契约](docs/architecture.md)、根 `Cargo.toml` | 严守 16-crate 无环依赖；不破坏已有序列化字段名与错误码语义 |
| SQL 解析、方言、执行与安全门禁 | [ADR-0003](docs/adr/0003-execution-guard-and-dialect-boundary.md)、`crates/zql-core/src/guard.rs`、`crates/zql-dialects/src/traits.rs` | 11 方言优先收敛至 `DatabaseDialect`；只读 / `prod` / 无 `WHERE` 门禁全入口生效 |
| 存储、加密、审计链、RBAC | [架构与契约 §3](docs/architecture.md#3-本地存储加密与审计哈希链)、`crates/zql-store/src/crypto.rs`、`crates/zql-store/src/audit.rs` | 主密钥加载顺序、AES-256-GCM 密文兼容、SHA-256 审计链 11 字段精确编码 |
| 驱动、连接池、SSH 隧道、备份与迁移 | [架构与契约 §4](docs/architecture.md#4-驱动矩阵引擎与运维服务)、`crates/zql-engine/src/drivers/mod.rs`、`crates/zql-ops/src/storage.rs` | 区分内置原生驱动、外置 Agent 与 `501` 诊断驱动；SMB/NFS 支持 `smb2`/`nfs3_client` 直连，留空共享名/导出路径时兼容 `MountBackedStorage` 挂载目录；长任务接入 `BackgroundCoordinator` |
| HTTP API、MCP Server 与 `zql` CLI | [ADR-0002](docs/adr/0002-in-process-ui-and-loopback-mcp.md)、[架构与契约 §5](docs/architecture.md#5-嵌入式服务端mcp-与-cli-契约)、`crates/zql-server/src/auth.rs` | MCP 返回必须显式保留 `null` 字段；PAT 禁止访问管理员与令牌接口；退出时清理 `cli-endpoint.json` |
| GPUI 界面、主题、布局与组件 | [GPUI 开发与视觉验收规范](docs/agents/gpui.md)、`crates/zql-ui-shell/src/theme.rs` | 复用 `ThemeTokens` 与 `gpui_kit::actions!`；宽屏 `>=1200px` 停靠不留双工具栏；规避 Taffy `min_w_0` / `overflow_hidden` 陷阱 |
| 构建、测试、冒烟验证与交付 | [验证矩阵与交付规范](docs/agents/verification.md) | 区分单测、集成测试、GPUI 冒烟与真实外部数据库实测，不互相替代 |

## 3. 架构与依赖方向

- **严格无环分层**：`zql-core`（零内部依赖）→ `zql-store` / `zql-dialects` → `zql-engine` → `zql-ops` → `zql-server`；`zql-cli` 仅依赖 `zql-core`，通过 HTTP 调用 `zql-server`；跨端客户端契约层 `zql-client` 仅依赖 `zql-core` 与 `zql-dialects`（桌面直调适配器位于 `zql-client-local`）。
- **UI 子 crate 禁止横向互依且严守 WASM 零原生后端边界**：`zql-ui-shell` 仅依赖 `zql-core` 与 `zql-client`，通过共享 `Entity<AppState>` 和 `WorkbenchEvent` 协调 `zql-ui-sql`、`zql-ui-table`、`zql-ui-mgmt`；由跨端共享根壳 `zql-ui-workbench` 统一组合，并分别挂载到桌面薄宿主 `zql-app` 与 WebAssembly 薄宿主 `zql-web-app`。
- **修复落在正确层**：协议、权限、方言或并发冲突问题必须在 `zql-core` / `zql-dialects` / `zql-engine` / `zql-ops` 解决，禁止在 UI 层打补丁掩盖底层状态不一致。

## 4. 协作与分派

- 简单、不可拆分的任务直接完成，不为使用子代理而硬拆。
- 分派子代理或并行工作树开发时，必须显式说明：目标、文件所有权与禁改范围、相关红线原文、已核实的接口契约与验收标准，不假设对方自动继承上下文。
- 同一文件范围只约定一位写入者；独立审查与验收按契约和故障证据核对，不照着实现分支复写断言。

## 5. 交付与 Git 提交规范

- 按 [验证矩阵](docs/agents/verification.md) 从最小回归起点扩展至受影响 crate；完成后检查 `git status --short`、`git diff --check`，确认无遗留临时文件。
- 交付说明分开列出：用户可见变化、改动归属 crate、实际运行的检查命令与结果（区分通过/失败/跳过/未执行及原因）、未覆盖环境或阻塞项。
- **Git 提交信息规范（强制中文）**：后续所有 Git 提交信息统一采用 `<type>(<scope>): <中文摘要>` 格式（例如 `docs(规范): 梳理全中文文档体系与架构核对`、`fix(sql): 修复宽屏停靠时重复工具栏显示`），摘要使用简洁准确的中文，真实反映改动内容。常用 `<type>`：`feat`、`fix`、`refactor`、`docs`、`test`、`perf`、`chore`。
