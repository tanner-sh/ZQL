# ZQL 待办

2026-12-20 · 对照基线 `0497a7c` · [产品原则](PRODUCT.md) · [文档索引](docs/README.md)

仅保留尚未关闭的事项。完成时先在对应文档记录基线提交、实测环境、验证证据与未覆盖范围，再从本列表移除；未验证项继续保留。

## 待实现

- [ ] **原版接口和桌面功能对齐**。按[对齐审查](docs/PARITY_REVIEW.md)逐项核对请求响应、后台任务、OIDC、托盘恢复与正式发布源检查，静态方法和路径已覆盖 194/194，仍需用原版客户端验证行为和字段。

- [ ] **CI 自动化工作流建设**。建立 `.github/workflows/ci.yml`，覆盖 `cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings` 及跨平台构建基线；落地后在 [验证矩阵](docs/agents/verification.md) 补充 CI 排查章节。
- [ ] **Tier 2/3 专有数据库真库联调与原生升级评估**。分层驱动路由、进程外 JSON-RPC 2.0 `AgentSession`、独立通用 JDBC Agent（`agents/jdbc-agent/`）及嵌入式 H2 端到端测试已落地；后续需在真实 Oracle、OceanBase-Oracle、达梦 DM8 实例上完成实库联调，并评估 Oracle 官方纯 Rust `oracledb` 或独立原生二进制 Agent（`zql-agent-oracle`）平滑升入 Tier 1/2。[ADR-0004](docs/adr/0004-tiered-driver-and-agent-architecture.md)
- [ ] **补齐 `zql-app` 跨平台发行流程**。全平台产品图标资产（`assets/icons/` 含 SVG/PNG/`.icns`/`.ico` 及 `scripts/generate_icons.py`）、分层 `[profile.release]` 优化配置及 macOS 打包脚本（`scripts/package_macos.sh`，已完成 arm64 实测与签名校验，详见[体积与性能报告](docs/reviews/2026-12-20-package-size-and-performance.md)）已就绪；待补齐 macOS x64 交叉验证及 Windows、Linux 打包脚本。

## 待验证

- [ ] **SMB / NFS 跨平台联调**。本机隔离服务已通过[直连读写回归](docs/PARITY_REVIEW.md)，继续验证 Windows、Linux、实体 NAS、域控及独立 rpcbind/mountd。

- [ ] **UI 布局对齐实机视觉验收**。在真实 macOS GPUI 桌面窗口逐项核对 [2026-12-20 UI 布局审查归档](docs/reviews/2026-12-20-ui-layout-audit.md) 中于 `2e40fa7` 落地的改动，覆盖 `>=1200px` 宽屏停靠、`<1200px` 窄窗回退、浅色/深色主题、拖拽分栏及管理抽屉 18 个分区。[GPUI 验收规范](docs/agents/gpui.md#3-视觉与交互验收清单)
- [ ] **多数据库真库端到端联调**。在隔离测试实例上分别实测 PostgreSQL、MySQL/MariaDB、SQL Server、ClickHouse 及 SSH 隧道下的元数据浏览、表编辑冲突、备份/恢复与 `.zqlpkg` 异构迁移（当前自动化测试以 SQLite 与本地模拟为主，尚不能替代真库验收）。[验证矩阵](docs/agents/verification.md#2-按改动选择验证范围)
- [ ] **外部 MCP 客户端真机联调**。使用主流 MCP 客户端（如 Claude Code / Codex / Cursor）对接 `http://127.0.0.1:15173/mcp`，核对初始化握手、20 个工具 Schema、Origin 白名单、`ExecutionGuard` 拒绝提示与会话过期续接。

## 待决策

- [ ] **源码中少量历史文档注释路径更新**。当前 `crates/` 中有 5 处文档注释仍指向旧大写路径（`docs/ARCHITECTURE.md`、`docs/ORIGINAL_SPEC.md`），待主工作区并行改动合入后再统一更新注释，避免合并冲突。
