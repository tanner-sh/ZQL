# 开发、打包与高级配置指南

本文档面向 ZQL 的开发者、自编译用户与企业内网管理员，汇总源码构建、发行打包、环境变量与存储协议进阶配置。产品功能介绍与标准安装体验请直接阅读根目录 [README.md](../README.md)。

---

## 1. 从源码构建与运行

构建需要 Git 与支持 **Rust Edition 2024** 的稳定版工具链。当前验证环境为 **macOS Apple Silicon**，安装 Command Line Tools 即可完成编译，无需完整 Xcode、JVM、Node.js 或系统 OpenSSL。

### 启动桌面端

```sh
git clone https://github.com/tanner-sh/ZQL.git
cd ZQL
cargo run --locked -p zql-app
```

> 从源码直接运行时不会自动附带 `zql-jdbc-agent.jar`；如需在源码模式下连接 Oracle、达梦 DM8 或嵌入式 H2，请先构建 [JDBC 代理](../agents/jdbc-agent/)（`sh agents/jdbc-agent/build.sh`）。

### 使用或安装 `zql` CLI 与独立 `zql-web`

保持桌面应用运行，在仓库根目录另开终端即可直接调试 `zql` CLI（默认自动发现本机桌面服务）：

```sh
cargo run --locked -p zql-cli -- status
cargo run --locked -p zql-cli -- conn ls
cargo run --locked -p zql-cli -- --format table sql query demo -c "SELECT 'ZQL' AS app, sqlite_version() AS version;"
```

如需将 CLI 安装到本机 `PATH`：

```sh
cargo install --locked --path crates/zql-cli
zql --help
zql repl
```

- 全局语种参数：`zql` 支持 `--lang <zh-CN|zh-TW|en|system>` 与环境变量 `ZQL_LANG`，并在全部请求中自动附带 `X-Zql-Lang` 与 `Accept-Language` 请求头（子命令、选项与 JSON/NDJSON/CSV 字段名保持稳定）。
- 目标实例优先级：`--profile`、`--server`、`ZQL_SERVER` 与默认配置文件均高于桌面端自动发现。自定义 `ZQL_HOME` 时，桌面端与 CLI 需指向同一目录。
- 独立 Web 服务端 `zql-web` 同样支持 `--lang` / `ZQL_LANG`，可通过 `cargo run --locked -p zql-server --bin zql-web` 启动（未指定静态目录时默认提供内置零构建三语 Web 控制台）。

### 构建并运行 GPUI-on-WASM 完整 Web 工作台（纯 Rust、零 Node）

ZQL Web 前端由与桌面端共享的 `zql-ui-workbench` + `zql-web-app` 编译为 `wasm32-unknown-unknown`，全程无需 Node.js、npm 或任何 JS 打包器：

```sh
# 一次性准备工具链（wasm-bindgen-cli 版本须与 Cargo.lock 中 wasm-bindgen 一致）
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --locked --version 0.2.132

# 可选：安装 binaryen (wasm-opt) 与 brotli 以进一步压缩传输体积
# 构建 dist/web/（含 8 位内容哈希 .js/.wasm、assets/fonts/*.ttf 及 .br/.gz 伴随文件）
./scripts/build_web_ui.sh

# 使用隔离目录启动 zql-web 托管 dist/web/
tmp_home=$(mktemp -d)
ZQL_HOME="$tmp_home" ZQL_MASTER_KEY="zql-web-dev-key" \
  cargo run --locked -p zql-server --bin zql-web -- --static-dir dist/web --host 127.0.0.1 --port 15173
```

`zql-web` 按 `--static-dir` → `ZQL_WEB_STATIC_DIR` → `<exe_dir>/web-dist` → `<exe_dir>/../share/zql/web-dist` 顺序自动发现含 `index.html` 的静态目录，均不存在时自动回退内置零构建控制台。

---

## 2. 跨平台打包与 CI/CD 自动发版

仓库通过 GitHub Actions 维护持续集成与跨平台发布流水线，并保留本地打包脚本供离线或自定义构建使用：

### GitHub Actions 流水线

- **持续集成（[`.github/workflows/ci.yml`](../.github/workflows/ci.yml)）**：推送或 PR 到 `main` 时自动在 macOS、Linux（无 OpenSSL 依赖）、Windows 上运行 `cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo test --workspace --locked`、`agents/native-agent` 与 `agents/jdbc-agent` 测试，并检查纯 Rust `ring` 依赖树红线。
- **跨平台 CD 发布（[`.github/workflows/release.yml`](../.github/workflows/release.yml)）**：推送 `vX.Y.Z` 标签或手动触发 `workflow_dispatch` 后自动执行：
  1. 校验标签版本与根 `Cargo.toml`、`agents/native-agent/Cargo.toml`、`agents/jdbc-agent/pom.xml` 一致，并构建/测试一次通用 `zql-jdbc-agent.jar`；
  2. 并行打包 **macOS (`arm64` + `x64`)**、**Windows (`x64`)** 与 **Linux (`x64`)** 产物；
  3. 汇总全部平台产物生成统一 `SHA256SUMS.txt` 并自动创建或更新 GitHub Release（与内置升级器无缝对接）。
  - 如需启用 macOS 正式开发者签名，可在仓库 Secrets 中配置 `MACOS_CERTIFICATE_BASE64`、`MACOS_CERTIFICATE_PASSWORD` 与 `MACOS_CODESIGN_IDENTITY`；未配置时自动降级为 ad-hoc 签名。

### 本地手动打包脚本

均使用根 `Cargo.toml` 的 `[profile.dist]`（全程序 LTO 优化）独立构建 `zql-app` 与 `zql` CLI 并内嵌 `zql-jdbc-agent.jar`：

```sh
# 1. 构建通用 JDBC 代理（需要 JDK 17+）
sh agents/jdbc-agent/build.sh

# 2. macOS（输出 dist/macos/：ZQL.app、.dmg、.zip 与 SHA256SUMS.txt）
./scripts/package_macos.sh --zip

# 3. Linux（输出 dist/linux/：.tar.gz 与 SHA256SUMS.txt）
./scripts/package_linux.sh
```

```powershell
# Windows PowerShell（输出 dist/windows/：.zip 与 SHA256SUMS.txt）
pwsh -File scripts/package_windows.ps1
```

---

## 3. 环境变量与运行配置

### 常用运行与定制变量

| 变量 | 说明 |
| --- | --- |
| `ZQL_HOME` | 应用数据根目录（元数据库、备份、导出、迁移、更新缓存、日志与运行时文件）。macOS 默认为 `~/Library/Application Support/ZQL`，Windows 为 `%LOCALAPPDATA%\ZQL`，Linux 为 `$XDG_DATA_HOME/zql` 或 `~/.local/share/zql` |
| `ZQL_PORT` | 本地回环服务端口，默认 `15173`，设为 `0` 由系统分配可用端口 |
| `ZQL_LANG` | 指定初始界面语种（`zh-CN` / `zh-TW` / `en` / `system`，兼容 BCP-47 别名；非中/英文兜底 `en`），适用于桌面端、CLI、独立 `zql-web` 与外置驱动 Agent |
| `ZQL_THEME`、`ZQL_TRAY` | 启动主题选 `light` 或 `dark`；设 `ZQL_TRAY=0` 可关闭系统托盘图标 |
| `ZQL_UPDATE_URL` | 内置升级检查源。默认使用官方 GitHub Releases API；可覆盖为企业内网兼容 GitHub Releases 响应格式的 HTTPS 地址，或设为 `off` / `0` 禁用联网更新检查 |
| `ZQL_SERVER`、`ZQL_TOKEN` | 显式指定 CLI 目标服务地址与 PAT（显式地址不继承配置文件中的保存凭据，单独设置令牌需配合 `--server`） |
| `ZQL_WEB_STATIC_DIR` | 指定 `zql-web` 托管的 GPUI-on-WASM 静态目录（优先级低于 CLI `--static-dir`，高于发行目录自动探测） |
| `ZQL_CONFIG` | CLI 配置文件路径，默认 `$XDG_CONFIG_HOME/zql/profiles.json` 或 `~/.config/zql/profiles.json` |
| `ZQL_LOG` | 日志过滤规则，例如 `debug,zql_app=trace` |
| `ZQL_ALLOW_MULTI_INSTANCE` | 设为 `1` 可跳过同一数据目录的单实例锁 |

### 审计告警与隔离测试变量

| 变量 | 说明 |
| --- | --- |
| `ZQL_MASTER_KEY` | 显式指定主密钥材料，适用于自动化或隔离环境测试；默认使用系统钥匙串或 `<ZQL_HOME>/secrets/zql-master.key` |
| `ZQL_AUDIT_ALERT_ENABLED` | 设为 `true` 并重启以启用审计告警 Webhook，默认关闭 |
| `ZQL_AUDIT_ALERT_WEBHOOK_URL`、`ZQL_AUDIT_ALERT_SIGNING_SECRET` | 审计告警接收地址（建议使用 HTTPS 且禁止重定向）与可选签名密钥 |
| `ZQL_AUDIT_ALERT_COOLDOWN_SECONDS`、`ZQL_AUDIT_ALERT_MAX_EVENTS_PER_MINUTE`、`ZQL_AUDIT_ALERT_QUEUE_CAPACITY` | 告警冷却秒数、每分钟事件上限与队列容量，默认分别为 `30`、`60`、`100` |
| `ZQL_OPEN_MGMT`、`ZQL_QUIT_AFTER_MS` | 桌面启动冒烟辅助：启动时打开指定管理分区，或在指定毫秒数后自动退出 |
| `ZQL_WINDOW_SIZE`、`ZQL_VISUAL_SCRIPT`、`ZQL_VISUAL_STEP_MS` | 视觉验收脚本：指定初始窗口尺寸（如 `1440x900`），按步骤打开表、SQL、管理/设置分区、切换语言（`lang:<tag>`）或执行命令，详见[验证规范](agents/verification.md) |

---

## 4. 备份文件服务协议配置注意

在「备份与恢复 → 文件服务」中配置 SMB 或 NFS 时：

- **SMB 2/3 直连**：填写共享名 `smbShare` 即可直连，默认端口 `445`。
- **NFSv3 直连**：填写绝对导出路径 `nfsExportPath` 即可直连，默认端口 `2049`（使用 AUTH_SYS 与非特权源端口，适合可信内网）。
- **已有系统挂载**：将共享名或导出路径留空，并把本机已挂载目录填入 `basePath`。

> [!IMPORTANT]
> 填了共享名或导出路径时走远端协议直连，`basePath` 表示远端子目录，直连失败不会静默改写到本地目录。详细行为与特性开关见[备份存储适配器矩阵](architecture.md#43-备份存储适配器矩阵)。

---

## 5. 参与开发与代码质量检查

工作区由 16 个严格无环分层的 Rust crate 组成。修改代码前建议按顺序阅读：

1. [产品原则](../PRODUCT.md) — 了解默认体验与安全红线；
2. [仓库协作规范](../AGENTS.md) — 了解红线、阅读路由与中文提交规范；
3. [架构与跨 Crate 契约](architecture.md) — 定位模块边界与接口协议；
4. [当前待办](../TODO.md) 与 [文档索引](README.md) — 了解未完成事项与专项规范。

提交代码前请运行全仓测试与零告警静态检查：

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

桌面冒烟、多语言专项与真实外部数据库联调请参考[验证矩阵与交付规范](agents/verification.md)。提交 Issue 时请附上系统版本、复现步骤、预期与实际结果，并确保日志和截图已脱敏。
