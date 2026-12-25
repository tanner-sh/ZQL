# ZQL 待办

2026-12-25 · ZQL 产品工作树 · [产品原则](PRODUCT.md) · [文档索引](docs/README.md)

仅保留尚未关闭的事项。完成时先在对应文档记录基线提交、实测环境、验证证据与未覆盖范围，再从本列表移除；未验证项继续保留。

## 待实现

- [ ] **CI 自动化工作流建设**。建立 `.github/workflows/ci.yml`，覆盖 `cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings` 及跨平台构建基线；落地后在 [验证矩阵](docs/agents/verification.md) 补充 CI 排查章节。
- [ ] **消除 `tiberius` 间接拉入的 `aws-lc-rs`/`cmake` 依赖（`BUG-26`）**。当前 `tiberius 0.13.0` 的 `rustls` / `rustls-webpki-roots` 特性链路间接启用了 `tokio-rustls` 默认特性，经 Cargo 特性统一向全工作区拉入 `aws-lc-rs` / `aws-lc-sys` / `cmake`，与其余依赖锁定的 `rustls + ring` 并存（历史基线见 [2026-12-20 全栈验收报告](docs/reviews/full-qa-report-2026-12-20.md) `BUG-26`）；待上游 `tiberius` 支持纯 `ring` 特性（关闭 `tokio-rustls` 默认特性）或完成替代方案评估后移除 `aws-lc-rs`/`cmake`，使全工作区完全收敛为单一 `rustls + ring` 零 `CMake` 构建链。
- [ ] **Tier 2/3 专有数据库真库联调与原生升级评估**。分层驱动路由、进程外 JSON-RPC 2.0 `AgentSession`、独立通用 JDBC Agent（`agents/jdbc-agent/`）、原生外置 Agent（`agents/native-agent/`，含 `oci`/`dpi` 条件编译）与嵌入式 H2 端到端测试，以及三语诊断与 `params.locale`/`ZQL_LANG` 透传均已落地；后续需在真实 Oracle（含 Instant Client `libclntsh`）、OceanBase-Oracle、达梦 DM8（含 DPI `libdmdpi`）动态库与真库实例上完成运行态实测，并评估 Oracle 官方纯 Rust `oracledb` 或独立原生二进制 Agent（`zql-agent-oracle`）平滑升入 Tier 1/2。[ADR-0004](docs/adr/0004-tiered-driver-and-agent-architecture.md)
- [ ] **Agent 组件源生产化**。已支持桌面按库下载安装、取消和重试、按驱动类导入 JAR、Maven Central 固定版本与内置 SHA-256 校验、原子安装和 Adoptium Java 17 JRE 自动准备。待接入 ZQL 签名清单、正式组件镜像、许可证确认和 Oracle/达梦厂商授权源，并完成跨平台真实下载回归。
- [ ] **补齐 `zql-app` 跨平台发行流程**。全平台产品图标资产（`assets/icons/` 含 SVG/PNG/`.icns`/`.ico` 及 `scripts/generate_icons.py`）、分层 `[profile.release]` 优化配置及 macOS 打包脚本（`scripts/package_macos.sh`，已完成 arm64 实测、签名校验及 `CFBundleLocalizations` / `zh-Hans`/`zh-Hant`/`en.lproj` 本地化元数据补齐，详见[体积与性能报告](docs/reviews/2026-12-20-package-size-and-performance.md)）已就绪；待补齐 macOS x64 交叉验证及 Windows、Linux 打包脚本。

## 待验证

- [ ] **多语言（`zh-CN` / `zh-TW` / `en`）跨平台桌面与专有驱动真机实测**。全仓 12-crate 三语基础设施（`zql-core::i18n`、三语偏好与 `sys-locale` 探测、审计链语言无关化、`zql-ops` 零 `unsafe` `ScopedLocaleFuture`、`zql-server` 请求级 Locale 中间件与嵌入式 Web 控制台、MCP 契约、`zql-cli` / `zql-web` `--lang`、全部桌面工作区与系统设置 32px 语言下拉、原生菜单/托盘热刷新、`FontFallbacks`）、外置 `native-agent` / `jdbc-agent` 与 macOS 打包本地化均已落地并具备单元/并发隔离/全仓裸中文守卫测试；尚待补齐以下未覆盖实机边界：
  1. **Windows / Linux 真机桌面**：实测 `sys-locale` 探测、系统托盘热刷新、Windows `FontFallbacks`（微软正黑体/微软雅黑）与 Linux Fontconfig 简/繁中字形一致性，以及 3 语种 × 宽/窄窗 × 浅/深双主题视觉回归；
  2. **真实专有驱动库运行态**：在目标环境加载真实 Oracle Instant Client（`libclntsh`）与达梦 DPI（`libdmdpi`）动态库，实测 `agents/native-agent`（`--features oci` / `dpi`）的三语诊断与会话复用；
  3. **嵌入式 Web 控制台真实浏览器兼容性**：在主流桌面浏览器（Safari / Chrome / Firefox）核对三语切换、`localStorage` 持久化与长文案排版。[验证矩阵](docs/agents/verification.md#多语言专项验证矩阵)

- [ ] **审查修复的跨平台复核**。按[逐项修复记录](docs/reviews/2026-12-21-review-fixes.md) 在 Windows 实测同目录双实例和崩溃重启，在真实 SSH 断线后验证连接池重建，并在隔离 MySQL 上核对拒绝原生追加后原表不变。

- [ ] **SMB / NFS 跨平台联调**。本机隔离服务已通过直连读写回归，继续验证 Windows、Linux、实体 NAS、域控及独立 rpcbind/mountd。

- [ ] **Winc 极简 UI 跨平台与异构真库深度实机复核**。macOS arm64 真实 GPUI 窗口已在隔离模拟 SQLite 环境下完成全套视觉刻度升级（`REM_BASE = 16px`、`FONT_MD = 14px`、`xsmall` 淘汰守卫）与全页面宽/窄屏、浅/深双主题实机复核（壳层侧栏/Dock/状态栏、SQL 工作区与各抽屉弹窗、表数据/设计器/生命周期/可编程对象/ER 图及全部 16 个管理分区）；待补齐异构外部真库专有子面板（如 MySQL 表属性实库写回、Oracle 表空间/分区、实时会话阻塞树）与 Windows/Linux 平台窗口控制按钮适配实测。[GPUI 验收规范](docs/agents/gpui.md#3-视觉与交互验收清单)
- [ ] **多数据库真库端到端联调**。在隔离测试实例上分别实测 PostgreSQL、MySQL/MariaDB、SQL Server、ClickHouse 及 SSH 隧道下的元数据浏览、表编辑冲突、备份/恢复与 `.zqlpkg` 异构迁移（当前自动化测试以 SQLite 与本地模拟为主，尚不能替代真库验收）。[验证矩阵](docs/agents/verification.md#2-按改动选择验证范围)
- [ ] **外部 MCP 客户端真机联调**。使用主流 MCP 客户端（如 Claude Code / Codex / Cursor）对接 `http://127.0.0.1:15173/mcp`，核对初始化握手、20 个工具 Schema、Origin 白名单、`ExecutionGuard` 拒绝提示与会话过期续接。

## 待决策

- [ ] **源码中少量历史文档注释路径更新**。当前 `crates/` 中实测有 3 处文档注释仍指向旧大写路径（`crates/zql-store/src/audit.rs`、`crates/zql-store/src/home.rs` 指向 `docs/ARCHITECTURE.md`，`crates/zql-ui-mgmt/src/governance_panels.rs` 指向 `ORIGINAL_SPEC.md`），待主工作区并行改动合入后再统一更新注释，避免合并冲突。
