# ZQL 文档索引

产品原则见根目录 [PRODUCT.md](../PRODUCT.md)，仓库开发与 Agent 规范见 [AGENTS.md](../AGENTS.md)，面向使用者的产品介绍与下载上手见 [README.md](../README.md)，源码构建、发行打包与环境变量配置见 [开发、打包与高级配置指南](development.md)，动态事项见 [TODO.md](../TODO.md)。

> **阅读与证据规则**：代码实现状态、自动化单测/集成测试结果、真实桌面窗口或外部数据库实测属于三类不同结论；历史基线与审查文档不代表当前工作树已全部验收。文档与实现冲突时，以当前代码与测试为准，并同步修正或标明过期内容。

## 架构契约与决策记录

- [架构与跨 Crate 契约](architecture.md)：16-crate 精确依赖图、安全门禁与[多语言核心与并发作用域](architecture.md#25-多语言核心与并发作用域)、存储/审计哈希链与三语偏好协议、[驱动组件准备与导入](architecture.md#411-agent-组件准备与导入)、外置 Agent 语种透传、[存储实现矩阵与 SMB/NFS 配置](architecture.md#43-备份存储适配器矩阵)、MCP 20 工具、CLI 13 顶层子命令与漂移门禁、HTTP 请求级 Locale 中间件、`zql-web` 静态托管与四级自动发现、`zql-client` / `zql-ui-workbench` / `zql-web-app` GPUI-on-WASM 跨端工作台架构及 UI 状态热切换边界。
- [ADR-0001：纯 Rust + GPUI 产品架构与零外部原生依赖约束](adr/0001-pure-rust-gpui-rewrite.md)：ZQL 的技术边界、工具链约定与内置能力范围。
- [ADR-0002：桌面进程内直调与本地回环 HTTP / MCP 双入口](adr/0002-in-process-ui-and-loopback-mcp.md)：桌面 UI 直调 `AppServices`、回环 `127.0.0.1:15173` 服务 `zql` CLI 与 Streamable HTTP `/mcp` 的运行模型与鉴权边界。
- [ADR-0003：统一安全门禁 `ExecutionGuard` 与 11 方言抽象边界](adr/0003-execution-guard-and-dialect-boundary.md)：全入口只读/生产/无 `WHERE` 拦截、行级乐观并发校验与 `DatabaseDialect` 隔离原则。
- [ADR-0004：按数据库成熟度分级的混合驱动与进程外 JSON-RPC 2.0 代理架构](adr/0004-tiered-driver-and-agent-architecture.md)：Tier 1 纯 Rust 内置 / Tier 2 独立原生插件位 / Tier 3 通用可选 JDBC 代理的分层策略、安全边界与 `AgentSession` 协议。

## 开发与验收规范（`docs/agents/`）

- [GPUI 开发、API 避坑与视觉验收规范](agents/gpui.md)：`gpui-kit 1.1.0`（`gpui 0.3.0`）高频 API 备忘、版本破坏性变更、`zql-ui-shell` 统一规范组件层（含双轨下拉体系与 6 处浮层 `guard_overlay_backdrop` 单层关闭守卫）与单轨浮层规则、`ThemeTokens` 约束、多语言分域词典 / `Esc` 键位分层 / `FontFallbacks` / 英文防溢出规范、Taffy 布局陷阱与可量测视觉验收清单。
- [验证矩阵与交付规范](agents/verification.md)：按改动分层的最小验证起点、隔离测试环境约定、桌面冒烟与 `ZQL_VISUAL_SCRIPT`（含 `lang:<tag>`）、纯 Rust GPUI-on-WASM 构建与真浏览器端到端验收矩阵、多语言专项验证矩阵（全仓 16-crate 裸中文守卫、并发 Locale 隔离、外置 Agent 测试）与交付报告格式。

## 审查与历史基线

以下记录对应特定提交基线的历史上下文或阶段审计，不替代当前工作树的实时核验：

- [2026-12-26 修复复核](reviews/2026-12-26-fix-recheck.md) 对比 `0b75d6e` 与 `d89d477`，按重评级别核对 34 项，附 [20 个补充对照用例](reviews/2026-12-26-fix-recheck.patch)。
- [2026-12-26 全仓代码审查](reviews/2026-12-26-full-code-review.md) 记录基线 `0b75d6e` 的 34 项发现、验证结果和未覆盖环境，附 [28 个隔离回归用例](reviews/2026-12-26-regressions.patch)。
- [2026-12-22 工作台性能优化与复测](reviews/2026-12-22-workbench-optimized.md) 对比合入主线后的 `153c26e` 与优化版，覆盖多标签、宽表、暂存、结果筛选排序和驱动摘要，附逐轮数据。
- [2026-12-22 工作台与全栈性能实测](reviews/2026-12-22-workbench-performance.md) 记录基线 `7430553` 的多标签 SQL 输入、宽表滚动、暂存编辑、启动与后端测试，附逐轮数据和临时副本的对照实验。
- [2026-12-21 全仓代码审查](reviews/2026-12-21-full-code-review.md)：基线 `2ba0cf3`，记录 32 项原始问题、源码位置及回归条件。
- [2026-12-21 全仓审查修复与回归](reviews/2026-12-21-review-fixes.md) 逐项对应原报告，列出行为变更、实测范围与限制。
- [2026-12-20 产品安装包体积构成分析与全栈性能测试报告](reviews/2026-12-20-package-size-and-performance.md)：对照基线 `1c0da29` 的 macOS arm64 打包体积构成剖析、分层 `[profile.release]` 与 `scripts/package_macos.sh` 落地对比，以及核心计算、存储/加密/审计、SQLite 驱动、`.zqlpkg` 与 HTTP/MCP 并发性能实测。
- [2026-12-20 全栈多轮测试、缺陷修复与独立回归验收报告](reviews/full-qa-report-2026-12-20.md)：对照起点基线 `0f7b609` 完成的三轮全栈实测与 35/36 缺陷修复闭环验收（后端静态与 205 单测、6 真库 + SSH/SFTP 运维、HTTP/RBAC/审计、MCP 20 工具、CLI 10 命令与 GPUI 桌面宽窄屏双主题实机验收）。
- [2026-12-20 UI 布局差异审查与对齐记录](reviews/2026-12-20-ui-layout-audit.md)：早期布局审查与代码落地记录。

## 文档维护规则

- **全中文与相对路径**：本仓库所有文档、设计说明与 **Git 提交信息**（`<type>(<scope>): <中文摘要>`）均使用中文；文档链接一律采用仓库相对路径，禁止写死本机用户名或绝对路径。
- **单一事实源**：不在文档中整段复制 `Cargo.toml` 依赖清单或源码逐字段定义，结构体与建表细节以源码为准，文档聚焦架构边界、协议不变量与状态矩阵。
- **同步更新索引**：新增架构决策、开发指南或审查归档时同步更新本索引，并在归档文首标注基线提交与核验范围。
