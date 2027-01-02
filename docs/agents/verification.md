# 验证矩阵与交付规范

**触发条件：运行测试、静态检查、桌面冒烟启动、多库联调或准备交付汇报。** 按根 [AGENTS.md](../../AGENTS.md) 顺序在操作前读取；本流程与根指南同等效力，不得降低根红线。所有命令默认从仓库根目录执行。

---

## 1. 工具链与隔离测试基线

- **工具链**：Rust 稳定版（Edition `2024`；当前基线验证于 macOS arm64 / `rustc 1.100.1`），仅需 Command Line Tools，无需完整 Xcode、系统 OpenSSL 或 `cmake`（注：上游 `tiberius 0.13.0` 原会间接拉入 `aws-lc-rs`/`cmake`，当前已通过根 `Cargo.toml` `[patch.crates-io]` 与 `patches/tiberius` 本地补丁规避，全工作区依赖树已为纯 `rustls` + `ring`；[TODO.md](../../TODO.md) 中 `BUG-26` 保留跟踪待上游原生支持后移除补丁，必要时可用 `cargo tree --workspace --locked -e normal,build` 复核依赖树）。
- **测试隔离红线**：任何需要读写本地元数据库、密钥或启动嵌入式服务的手动验证或冒烟命令，必须通过独立临时目录隔离，**禁止触碰用户真实默认 `ZQL_HOME`**：

```sh
tmp_home=$(mktemp -d) && printf '隔离目录: %s\n' "$tmp_home"
ZQL_HOME="$tmp_home" ZQL_MASTER_KEY="zql-dev-smoke-key" ZQL_PORT=0 cargo run -p zql-app
```

---

## 2. 按改动选择验证范围

从最小回归起点出发，跨层改动合并对应行；每层检查结果分开报告，不互相替代。

| 改动范围 | 最小验证起点 | 何时扩大范围 |
| --- | --- | --- |
| 纯文档 | 核对相对路径、链接有效性、命令与源码现状一致，运行 `git status --short` 与 `git diff --check` | 文档提及构建或测试命令不意味着必须跑全仓编译 |
| `zql-core` / `zql-dialects` | `cargo test -p zql-core -p zql-dialects` | 调整枚举、错误码、`ExecutionGuard` 或方言 trait 时，扩至全仓编译与 `cargo test --workspace` |
| `zql-store` | `cargo test -p zql-store`（覆盖加密、迁移、审计链、RBAC） | 改动表结构或密文/哈希协议时，联动验证 `zql-engine`、`zql-ops` 与 `zql-server` |
| `zql-engine` / `zql-ops` | `cargo test -p zql-engine -p zql-ops` | 触及驱动协议、SSH 隧道、存储适配器或 `.zqlpkg` 迁移时，单列真库/远端服务实测边界 |
| `zql-server` / `zql-cli` | `cargo test -p zql-server -p zql-cli` | 改动 `/mcp` 工具 Schema、鉴权、REST/SSE 路由或 `web_static.rs` 静态托管时，补测 `cli-endpoint.json` 发现、PAT 限制、`ExecutionGuard` 拒绝路径与 `zql-client` HTTP 契约测试 |
| `zql-client` / `zql-client-local` | `cargo clippy -p zql-client --target wasm32-unknown-unknown -- -D warnings && cargo test -p zql-client --all-features && cargo test -p zql-client-local` | 变更跨端 trait、DTO、HTTP/SSE 编解码或 `PlatformBridge` 行为时，同步回归受影响 `zql-ui-*` 与 `zql-web-app` |
| `zql-ui-*` / `zql-ui-workbench` / `zql-web-app` / `zql-app` | `cargo clippy -p zql-ui-workbench -p zql-web-app --target wasm32-unknown-unknown -- -D warnings && cargo test -p zql-ui-shell -p zql-ui-sql -p zql-ui-table -p zql-ui-mgmt -p zql-ui-workbench -p zql-web-app -p zql-app` | 涉及视觉、布局、主题、快捷键或跨端交互改动时，按 [GPUI 验收规范](gpui.md#3-视觉与交互验收清单) 启动真实桌面窗口与/或真实浏览器（`dist/web/`）核验，并可配合 `ZQL_QUIT_AFTER_MS=2000` 做启动冒烟 |

### 全仓回归与零告警检查

提交代码改动前执行全仓测试与严格 Clippy 检查：

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

### 桌面端无交互启动冒烟（含浅/深色、语言与指定抽屉）

```sh
tmp_home=$(mktemp -d)
ZQL_HOME="$tmp_home" \
ZQL_MASTER_KEY="zql-smoke-key" \
ZQL_PORT=0 \
ZQL_THEME=dark \
ZQL_LANG=en \
ZQL_OPEN_MGMT=connections \
ZQL_QUIT_AFTER_MS=2500 \
cargo run -p zql-app
```

### 视觉验收脚本（`ZQL_VISUAL_SCRIPT`）

无法模拟鼠标点击时（例如未授权辅助功能的自动化环境），可用 `ZQL_VISUAL_SCRIPT` 在启动后按顺序到达指定页面状态，再配合系统截图（macOS 可用 `screencapture -l <窗口号>` 仅截取 ZQL 窗口）逐屏核对。步骤以 `;` 分隔，每步间隔 `ZQL_VISUAL_STEP_MS`（默认 `900`）：`table:<表>`、`object:<表>`、`sql:<SQL>`、`cmd:<命令 id>`、`mgmt:<分区>`、`settings:<分类>`、`lang:<语种标签>`（如 `lang:zh-CN`、`lang:zh-TW`、`lang:en`、`lang:system`）、`palette`、`objsearch`、`sidebar`、`wait:<毫秒>`。脚本只复用既有 `AppState` 入口与命令面板命令，`cmd:sql.execute` 与界面执行路径完全一致、仍经由 `ExecutionGuard`。

```sh
tmp_home=$(mktemp -d)
ZQL_HOME="$tmp_home" ZQL_MASTER_KEY="zql-smoke-key" ZQL_PORT=0 \
ZQL_WINDOW_SIZE=1440x900 \
ZQL_LANG=zh-CN \
ZQL_VISUAL_SCRIPT="settings:general;wait:800;lang:zh-TW;wait:800;lang:en;sql:SELECT 1;cmd:sql.execute;wait:1500" \
cargo run -p zql-app
```

截图只使用隔离 `ZQL_HOME` 与模拟 SQLite 数据，每轮多语言视觉验收需覆盖 **3 语种（`zh-CN` / `zh-TW` / `en`）× 宽/窄窗（`>=1200px` 与 `<1200px`）× 浅/深双主题（`light` / `dark`）**。

### GPUI-on-WASM Web 工作台构建与真浏览器验收

涉及 `zql-client`、`zql-ui-*`、`zql-ui-workbench`、`zql-web-app`、`patches/gpui_platform_web` 或 `zql-server::web_static` 改动时，执行纯 Rust WASM 门禁与真浏览器端到端验收：

```sh
# 1. wasm32 零告警检查 + 依赖树红线核验
cargo clippy -p zql-ui-workbench -p zql-web-app --target wasm32-unknown-unknown -- -D warnings
cargo tree -p zql-web-app --target wasm32-unknown-unknown -e normal \
  | grep -E "openssl|aws-lc|cmake|tokio|rusqlite|zql-store|zql-engine|zql-ops|zql-server" \
  && exit 1 || true

# 2. 纯 Rust 产物构建（生成 dist/web/ + 8 位哈希资源 + .br/.gz 伴随文件）
./scripts/build_web_ui.sh

# 3. 隔离 ZQL_HOME 启动真实 zql-web 并用真实浏览器访问 http://127.0.0.1:15173
tmp_home=$(mktemp -d)
ZQL_HOME="$tmp_home" ZQL_MASTER_KEY="zql-web-smoke-key" \
  cargo run --locked -p zql-server --bin zql-web -- --static-dir dist/web --host 127.0.0.1 --port 15173
```

真浏览器端到端检查点：
- `window.__ZQL_WEB__` 呈现 `ready === true`、`bootError === null`、`errors.length === 0`、`backend`（`WebGPU` 或 `WebGL2`）及 `startupMs`，且不包含密码、CSRF Token 或业务数据；
- 完整链路：登录门控（`LoginGateView` 401 错误提示 + 正确登录）→ 创建 SQLite 连接 → 左侧对象树展开 → SQL 编辑器中文 IME 输入与 `imeTextareaRect` 光标跟随 + 高亮执行 → 大结果集虚拟滚动 / 表数据行内编辑 / `PROD` 409 二次确认门禁 → 管理面板与 RBAC/PAT 面板 → 浅/深双主题与三语热切换 → 底栏/命令面板登出并回到登录页；
- 网络检查：`/assets/*.wasm` 返回 `application/wasm` + `Content-Encoding: br|gzip` + `immutable` 缓存头，零外部 CDN 或未授权 SVG 请求。

### 多语言专项验证矩阵

涉及词典、热切换、HTTP Locale 路由、CLI / Web 控制台、外置 Agent 或 macOS 打包本地化改动时，除全仓 `cargo test --workspace` 与 `cargo clippy --workspace --all-targets -- -D warnings` 外，按层次补齐以下检查：

| 检查项 | 命令与覆盖范围 | 关键断言 |
| --- | --- | --- |
| 全仓裸中文防漏译守卫 | `cargo test -p zql-app --test i18n_workspace_guard` | 扫描 16 个 crate 的 `crates/*/src/**/*.rs` 生产源码（剔除注释、`#[cfg(test)]` 与 `src/i18n/`、`src/i18n.rs`），剩余裸中文（汉字与中文全角标点）必须为 **0**；校验 `scripts/package_macos.sh` 含 `CFBundleLocalizations`（`zh_CN`/`zh_TW`/`en`）及 `crates/zql-server/src/web_ui/index.html` 含 `X-Zql-Lang`、`<select` 切换器且字典/内名外零裸中文 |
| 词典完整性与英文零 CJK 守卫 | 各 crate `i18n` 单测（含 `cargo test --workspace`） | 全部 `define_messages!` 词典通过 `zql_core::i18n::assert_messages_valid`，全部动态格式化函数在 `Locale::En` 下满足 `!contains_cjk`，测试中通过 `with_locale` / `with_locale_async` 局部隔离，避免污染全局 `default_locale` |
| `zql-server` 并发跨 `.await` 隔离回归 | `cargo test -p zql-server --test server_integration i18n::` | 单线程 Tokio 并发请求跨 `.await` 零语种串扰；`X-Zql-Lang` → `Accept-Language`（`q=` 权重与非中/英文兜底 `en`）→ 模式默认；MCP 20 英文工具、显式 `null`、本地化 `truncationReason` 与 `[ERROR_CODE]` + PAT `403`；审计 `detail` 跨语种不变性与 11 字段哈希链校验；`zql-web --lang`/`ZQL_LANG` 回归 |
| `zql-cli` / `zql-web` 独立 Release 构建 | `cargo build --release -p zql-cli && cargo build --release -p zql-server --bin zql-web` | 验证独立二进制发布产物编译无误，并用 `--lang zh-CN\|zh-TW\|en --help` 与 `ZQL_LANG` 实测帮助、错误提示及 `X-Zql-Lang` 服务端联动 |
| 外置驱动 Agent 三语测试 | `agents/native-agent`：`cargo clippy --all-targets -- -D warnings && cargo test` 及 `--all-features`；`agents/jdbc-agent`：`sh build.sh && mvn test` | 验证 `params.locale`、顶层 `locale`、会话缓存、单次覆写、`ZQL_LANG` 优先级、英文零 CJK 与原 JSON-RPC 错误码兼容（注：`--all-features` 仅覆盖 `oci`/`dpi` 编译期与单测，不等同真实 Oracle Instant Client / 达梦 DPI 动态库实测） |
| macOS 打包本地化检查 | `bash -n scripts/package_macos.sh` 及生成 `Info.plist` 的 `plutil -lint` | 确认 `CFBundleLocalizations`（`zh_CN` / `zh_TW` / `en`）与 `zh-Hans.lproj` / `zh-Hant.lproj` / `en.lproj` 结构有效 |
| 3 语种桌面真机视觉验收 | 隔离 `ZQL_HOME` 启动真实 `zql-app`（配合 `ZQL_LANG` / `ZQL_VISUAL_SCRIPT`） | 覆盖 `zh-CN` / `zh-TW` / `en` × 宽/窄窗 × 浅/深双主题，核验设置页语言下拉与 `Esc` 键位分层、热切换即时生效（原生菜单/托盘/标签/占位符/表格/编辑器）、英文防裁切与繁中字形显示 |

### CI / CD 自动化流水线与排查

- **工作流定义**：
  - [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml)：在 `macos-latest`、`ubuntu-24.04`（不安装 `libssl-dev`，硬验证零 OpenSSL 红线）、`windows-latest` 与 Java 17 环境下自动执行 `clippy -D warnings`、全仓测试、依赖树红线校验与外置代理测试。
  - [`.github/workflows/release.yml`](../../.github/workflows/release.yml)：推送 `v*.*.*` 标签或手动 `workflow_dispatch` 时校验三处版本一致、构建 `zql-jdbc-agent.jar`，并行产出 macOS (`arm64`/`x64`)、Windows (`x64`)、Linux (`x64`) 安装包与统一 `SHA256SUMS.txt` 并发布至 GitHub Releases。
- **常见排查要点**：
  - **工具链升级引发新 `clippy` 告警**：GitHub Actions 使用 `dtolnay/rust-toolchain@stable`，若远端 `rustc` 高于本机版本导致新 lint（如 `unnecessary_lazy_evaluations`、`items_after_test_module`）或 Windows/Linux `#[cfg]` 分支特有的 `needless_return`/`needless_bool`/`collapsible_if`，使用 `gh run view <id> --log-failed` 定位具体文件后直接修复，禁止全局放宽 lint。
  - **macOS 托管 Runner 排队超时**：GitHub 公共 `macos-latest`（Apple Silicon）高峰期可能排队；若 CI 中单 job 出现 `The job was not acquired by Runner`，重新触发 `gh run rerun <id> --failed` 即可，无需切换回已下线的旧标签（如 `macos-14`）。
  - **版本一致性门禁失败**：发版前确认根 `Cargo.toml`、`agents/native-agent/Cargo.toml`、`agents/jdbc-agent/pom.xml` 三者版本号与目标 Git Tag（去 `v` 前缀）完全一致。

---

## 3. 证据边界与反自评规则

- **单测 ≠ 桌面宿主或真实浏览器验收**：`zql-ui-*` / `zql-web-app` 单元测试与 `wasm32` 编译通过不代表桌面窗口或真实浏览器 WebGPU/WebGL2 渲染无裁切、IME 候选框对齐或快捷键正常。
- **SQLite 测试 ≠ 异构真库验收**：内置 SQLite 集成测试通过不代表 PostgreSQL、MySQL、SQL Server、ClickHouse 或 SSH 隧道实机已验证；未实测的数据库须在报告中明确标注「未覆盖」。
- **测试诚信红线**：禁止删除/注释失败用例、放宽断言或忽略非零退出码；遇到失败必须保留首个有效错误并定位根因，修复后重跑受影响回归。

---

## 4. 交付记录与 Git 提交要求

交付说明需清晰列出：
1. **用户可见变化**与**改动归属 crate**；
2. **实际运行的检查命令与结果**，严格区分「通过 / 失败 / 跳过 / 未执行 / 阻塞」及原因；
3. **未覆盖平台、真库环境或前置阻塞**（引用历史验收记录时必须标明原基线提交，不得冒充当前工作树结果）。

示例表格：

| 检查层次 | 命令或观察点 | 结果 |
| --- | --- | --- |
| 静态检查 | `cargo clippy --workspace --all-targets -- -D warnings` | 通过 / 失败 / 未执行（附原因） |
| 自动化测试 | `cargo test --workspace` | 通过（N 项）/ 失败（附首个有效错误） |
| 桌面实机验收 | `zql-app` 宽/窄窗与深/浅主题实测 | 通过 / 未执行（纯文档或无图形环境） |

**Git 提交信息规范（强制中文）**：所有提交统一采用 `<type>(<scope>): <中文摘要>`，例如 `test(server): 补充 MCP 生产环境确认门禁回归用例`。
