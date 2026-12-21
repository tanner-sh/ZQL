# 验证矩阵与交付规范

**触发条件：运行测试、静态检查、桌面冒烟启动、多库联调或准备交付汇报。** 按根 [AGENTS.md](../../AGENTS.md) 顺序在操作前读取；本流程与根指南同等效力，不得降低根红线。所有命令默认从仓库根目录执行。

---

## 1. 工具链与隔离测试基线

- **工具链**：Rust 稳定版（Edition `2024`；当前基线验证于 macOS arm64 / `rustc 1.100.1`），仅需 Command Line Tools，无需完整 Xcode、CMake 或系统 OpenSSL。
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
| `zql-server` / `zql-cli` | `cargo test -p zql-server -p zql-cli` | 改动 `/mcp` 工具 Schema、鉴权或 REST 路由时，补测 `cli-endpoint.json` 发现、PAT 限制与 `ExecutionGuard` 拒绝路径 |
| `zql-ui-*` / `zql-app` | `cargo test -p zql-ui-shell -p zql-ui-sql -p zql-ui-table -p zql-ui-mgmt -p zql-app` | 涉及视觉、布局、主题或交互改动时，按 [GPUI 验收规范](gpui.md#3-视觉与交互验收清单) 启动真实桌面窗口核验，并可配合 `ZQL_QUIT_AFTER_MS=2000` 做启动冒烟 |

### 全仓回归与零告警检查

提交代码改动前执行全仓测试与严格 Clippy 检查：

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

### 桌面端无交互启动冒烟（含浅/深色与指定抽屉）

```sh
tmp_home=$(mktemp -d)
ZQL_HOME="$tmp_home" \
ZQL_MASTER_KEY="zql-smoke-key" \
ZQL_PORT=0 \
ZQL_THEME=dark \
ZQL_OPEN_MGMT=connections \
ZQL_QUIT_AFTER_MS=2500 \
cargo run -p zql-app
```

### 视觉验收脚本（`ZQL_VISUAL_SCRIPT`）

无法模拟鼠标点击时（例如未授权辅助功能的自动化环境），可用 `ZQL_VISUAL_SCRIPT` 在启动后按顺序到达指定页面状态，再配合系统截图（macOS 可用 `screencapture -l <窗口号>` 仅截取 ZQL 窗口）逐屏核对。步骤以 `;` 分隔，每步间隔 `ZQL_VISUAL_STEP_MS`（默认 `900`）：`table:<表>`、`object:<表>`、`er`、`sql:<SQL>`、`cmd:<命令 id>`、`mgmt:<分区>`、`palette`、`objsearch`、`sidebar`、`wait:<毫秒>`。脚本只复用既有 `AppState` 入口与命令面板命令，`cmd:sql.execute` 与界面执行路径完全一致、仍经由 `ExecutionGuard`。

```sh
tmp_home=$(mktemp -d)
ZQL_HOME="$tmp_home" ZQL_MASTER_KEY="zql-smoke-key" ZQL_PORT=0 \
ZQL_WINDOW_SIZE=1440x900 \
ZQL_VISUAL_SCRIPT="sql:SELECT 1;cmd:sql.execute;wait:1500" \
cargo run -p zql-app
```

截图只使用隔离 `ZQL_HOME` 与模拟 SQLite 数据，每轮至少覆盖宽屏（`>=1200px`）与窄窗（`<1200px`）、浅色与深色。

---

## 3. 证据边界与反自评规则

- **单测 ≠ 桌面宿主验收**：`zql-ui-*` 单元测试通过不代表 GPUI 渲染无裁切、无错位或快捷键正常。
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
