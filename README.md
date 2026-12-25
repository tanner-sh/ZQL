<p align="center">
  <img src="assets/icons/zql-mark-128.png" width="88" height="88" alt="ZQL 图标" />
</p>

<h1 align="center">ZQL</h1>

<p align="center">
  用 Rust 和 GPUI 构建的原生桌面数据库工作台<br />
  在桌面写 SQL、编辑数据和迁移数据库，用命令行和 MCP 复用同一套连接与权限。
</p>

<p align="center">
  <a href="#快速开始">快速开始</a> ·
  <a href="#数据库支持">数据库支持</a> ·
  <a href="#命令行">命令行</a> ·
  <a href="#接入-mcp">接入 MCP</a> ·
  <a href="docs/README.md">文档</a> ·
  <a href="LICENSE">Apache-2.0</a>
</p>

## 快速开始

从源码运行需要 Git 和支持 Edition 2024 的 Rust 稳定版。当前验证环境为 **macOS Apple Silicon**，安装 Command Line Tools 即可构建，无需完整 Xcode、JVM、Node.js 或系统 OpenSSL。

```sh
git clone https://github.com/tanner-sh/ZQL.git
cd ZQL
cargo run --locked -p zql-app
```

### 用 SQLite 跑第一条查询

SQLite 已随应用内置。下面的示例使用内存数据库，无需安装数据库服务或准备数据文件。

1. 打开「连接管理 → 新建连接」，选择 **SQLite**，连接名称填 `demo`。
2. 在「原始连接 URL」中填入 `jdbc:sqlite::memory:`，用户名和密码留空。选择开发环境，启用只读，点击「保存连接」。
3. 切换到 `demo`，在 SQL 标签页粘贴下面的语句，按 `⌘ Enter` 执行。

```sql
SELECT 'ZQL' AS app, sqlite_version() AS version;
```

结果应有一行，`app` 为 `ZQL`，`version` 为内置 SQLite 版本。内存数据库的数据随连接关闭而消失。要持久保存数据，请改用 SQLite 文件。

## 数据库支持

ZQL 提供 **11 种数据库方言**。下表区分当前构建可用的连接方式，具体驱动见[驱动矩阵](docs/architecture.md#41-数据库驱动实现矩阵按成熟度分级)。

| 数据库 | 连接方式 |
| --- | --- |
| SQLite | 内置 SQLite，支持文件和内存数据库 |
| PostgreSQL | 内置 PostgreSQL 驱动 |
| MySQL、MariaDB、OceanBase MySQL 模式 | 内置 MySQL 协议驱动 |
| SQL Server | 内置 TDS 驱动 |
| ClickHouse | 通过 HTTP 接口连接 |
| H2 | 嵌入式 H2 使用 JDBC 代理。启用 PostgreSQL 兼容协议后也可用 `postgresql://` 或 `jdbc:postgresql:` 直连 |
| Oracle、OceanBase Oracle 模式 | 优先使用已安装的独立原生代理，缺省使用 JDBC 代理 |
| 达梦 DM8 | 使用 JDBC 代理 |

标准桌面安装包内置 ZQL 的 JDBC 代理。首次使用 JDBC 连接时，ZQL 会复用可用的 Java 17+ 和驱动，缺少时按需下载到应用私有目录，不修改系统环境变量。从源码运行时需另行提供 [JDBC 代理](agents/jdbc-agent/)。

在「连接管理 → 驱动管理」中可提前下载 H2、Oracle、达梦、OceanBase Oracle 模式和 SQL Server 的 JDBC 驱动，查看进度、取消或重试。也可以用「导入 JAR」选择本地厂商驱动。SQL Server 默认使用内置 TDS 驱动，无需安装 JDBC。

## 桌面工作台

| 任务 | 可以做什么 |
| --- | --- |
| 编写与分析 SQL | 使用语法高亮、元数据补全、JOIN 推断、命名参数和手动事务，查看多结果集、图表与执行计划 |
| 浏览与编辑数据 | 筛选、排序、分页和批量编辑，区分 `NULL` 与空串。遇到并发修改时，对照最新数据处理冲突 |
| 设计与对比结构 | 可视化设计表、管理视图与存储过程、导出 ER 图，对比结构快照并追踪变更 |
| 迁移与校验 | 按主键对比数据，跨连接迁移或通过 `.zqlpkg` 离线传输，选择行数或完整哈希等校验方式 |
| 运维与备份 | 管理 SSH 隧道和连接池，排查阻塞会话，定时导出，执行备份、校验与恢复 |
| 多语言界面 | 支持**简体中文 / 繁體中文 / English** 与「跟随系统」自动探测，在「系统设置 → 通用 → 界面语言」下拉即时切换，原生菜单、系统托盘、全部桌面工作区与嵌入式 Web 控制台无需重启即生效 |

### 备份到文件服务

在「备份与恢复 → 文件服务」中配置本地目录、SFTP、FTP、FTPS、SMB 或 NFS。

- **SMB 2/3** 填写共享名 `smbShare` 即可直连，默认端口为 `445`。
- **NFSv3** 填写绝对导出路径 `nfsExportPath` 即可直连，默认端口为 `2049`。使用 AUTH_SYS 和非特权源端口，适合可信网络。
- **已有系统挂载** 请将对应的共享名或导出路径留空，把本机已挂载目录填入 `basePath`。

> [!IMPORTANT]
> 升级前请检查旧的 SMB/NFS 配置。填了共享名或导出路径就会走直连，此时 `basePath` 表示远端子目录。直连失败时不会改写到本地。详见[备份存储配置](docs/architecture.md#43-备份存储适配器矩阵)。

## 命令行

保持桌面应用运行，在仓库根目录另开终端。首次使用时，`zql` 会自动发现本机的桌面服务。先用 `status` 确认目标实例，再查询上面创建的 `demo` 连接。

```sh
cargo run --locked -p zql-cli -- status
cargo run --locked -p zql-cli -- conn ls
cargo run --locked -p zql-cli -- --format table sql query demo -c "SELECT 'ZQL' AS app, sqlite_version() AS version;"
```

示例输出（SQLite 版本可能不同）

```text
┌─────┬─────────┐
│ app │ version │
├─────┼─────────┤
│ ZQL │ 3.49.1  │
└─────┴─────────┘
```

常用命令可以通过 Cargo 安装到本机。交互式终端支持 SQL 和元数据查询，脚本可以用 `--format` 选择 JSON、NDJSON 或 CSV，并用全局 `--lang <zh-CN|zh-TW|en|system>`（或环境变量 `ZQL_LANG`）切换帮助、交互表格与提示语种；所有请求自动向服务端附带 `X-Zql-Lang` 与 `Accept-Language` 请求头（子命令、标志与 JSON/NDJSON/CSV 字段名保持稳定）。独立 Web 服务端 `zql-web` 同样支持 `--lang` / `ZQL_LANG`，其内置 Web 控制台顶栏与登录页均提供三语即时切换。

```sh
cargo install --locked --path crates/zql-cli
zql --help
zql repl
```

如果 CLI 连到了其他实例，请检查 `--profile`、`--server`、`ZQL_SERVER` 和默认配置。它们的优先级都高于桌面自动发现。自定义 `ZQL_HOME` 时，两个终端需指向同一目录。

## 接入 MCP

桌面应用内置 Streamable HTTP MCP 服务，提供 20 个工具，覆盖元数据检索、查询、导出和受控写入等操作。

1. 在「管理 → 外部集成 → MCP Server」中为客户端创建 Agent，限定可用连接、权限、来源与配额。首次试用建议只授予只读权限。
2. 将 MCP 客户端的服务地址设为 `http://127.0.0.1:15173/mcp`，使用该 Agent 的密钥进行身份验证。
3. 若默认端口被占用，应用会改用可用端口。查看 `<ZQL_HOME>/runtime/cli-endpoint.json` 的 `url` 字段，在其后加上 `/mcp`。

完整工具清单与授权方式见[嵌入式服务端、MCP 与 CLI 契约](docs/architecture.md#5-嵌入式服务端mcp-与-cli-契约)。

## 数据与操作安全

- Rust 核心层统一检查写入、结构变更、导入、恢复与迁移。只读连接拒绝变更，生产环境（`prod`）要求精确输入连接名，缺少顶层 `WHERE` 的 `UPDATE` 和 `DELETE` 需要额外确认。
- 本地元数据库保存连接配置、SQL 历史、片段、审计和任务记录。连接密码使用 AES-256-GCM 加密。查询结果不会自动缓存到元数据库。
- HTTP 和 MCP 服务仅监听本机回环地址。个人访问令牌（PAT）无法访问管理员或令牌管理接口。请勿将密钥、连接凭据或包含业务数据的日志提交到仓库。

<details>
<summary><strong>运行配置与环境变量</strong></summary>

| 变量 | 说明 |
| --- | --- |
| `ZQL_HOME` | 应用数据根目录，包含元数据库、备份、导出、迁移、日志与运行时文件。macOS 默认为 `~/Library/Application Support/ZQL`，Windows 为 `%LOCALAPPDATA%\ZQL`，Linux 为 `$XDG_DATA_HOME/zql` 或 `~/.local/share/zql` |
| `ZQL_MASTER_KEY` | 显式指定主密钥，适用于隔离测试。默认使用系统钥匙串或应用数据目录下的密钥文件 |
| `ZQL_PORT` | 默认 `15173`，设为 `0` 让系统分配端口 |
| `ZQL_SERVER`、`ZQL_TOKEN` | 显式指定目标服务与 PAT。显式地址不继承配置文件中的凭据，单独设置令牌需配合 `--server` |
| `ZQL_CONFIG` | CLI 配置文件路径，默认使用 `$XDG_CONFIG_HOME/zql/profiles.json` 或 `~/.config/zql/profiles.json` |
| `ZQL_LOG` | 日志过滤规则，例如 `debug,zql_app=trace` |
| `ZQL_THEME`、`ZQL_TRAY` | 启动主题选 `light` 或 `dark`。设 `ZQL_TRAY=0` 可关闭托盘功能 |
| `ZQL_LANG` | 指定初始显示语言（`zh-CN` / `zh-TW` / `en` / `system`，兼容 BCP-47 别名；非中/英文兜底 `en`），适用于桌面端、CLI、独立 `zql-web` 与外置驱动 Agent |
| `ZQL_UPDATE_URL` | 可选的 HTTPS 更新源，使用 GitHub Releases 响应格式。默认不联网检查更新 |
| `ZQL_OPEN_MGMT`、`ZQL_QUIT_AFTER_MS` | 启动时打开指定管理分区，或在指定毫秒数后自动退出，便于桌面冒烟测试 |
| `ZQL_WINDOW_SIZE`、`ZQL_VISUAL_SCRIPT`、`ZQL_VISUAL_STEP_MS` | 视觉验收用：指定初始窗口尺寸（如 `1440x900`），并按脚本依次打开表、SQL、管理/设置分区、切换语言（`lang:<tag>`）或执行命令面板命令，详见[验证规范](docs/agents/verification.md) |
| `ZQL_ALLOW_MULTI_INSTANCE` | 设为 `1` 可跳过同一数据目录的单实例锁 |
| `ZQL_AUDIT_ALERT_ENABLED` | 设为 `true` 并重启以启用审计告警，默认关闭 |
| `ZQL_AUDIT_ALERT_WEBHOOK_URL`、`ZQL_AUDIT_ALERT_SIGNING_SECRET` | 告警接收地址与可选签名密钥。建议使用 HTTPS，接收地址不能重定向 |
| `ZQL_AUDIT_ALERT_COOLDOWN_SECONDS`、`ZQL_AUDIT_ALERT_MAX_EVENTS_PER_MINUTE`、`ZQL_AUDIT_ALERT_QUEUE_CAPACITY` | 告警冷却秒数、每分钟上限和队列容量，默认分别为 `30`、`60`、`100` |

</details>

## 参与开发

工作区由 12 个 Rust crate 组成。先阅读[产品原则](PRODUCT.md)和[协作指南](AGENTS.md)，再按[架构与契约](docs/architecture.md)定位代码。可从[当前待办](TODO.md)挑选任务。

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

桌面冒烟、外部数据库和文件服务需要单独验证。请参考[验证矩阵](docs/agents/verification.md)和[文档索引](docs/README.md)。提交问题时请附上系统与工具链版本、复现步骤、预期和实际结果，并对日志及截图脱敏。

## 许可证

ZQL 采用 [Apache License 2.0](LICENSE)。
