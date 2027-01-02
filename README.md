<p align="center">
  <img src="assets/icons/zql-256.png" width="96" height="96" alt="ZQL Logo" />
</p>

<h1 align="center">ZQL</h1>

<p align="center">
  <strong>原生多数据库桌面工作台</strong><br />
  轻量极速 · 生产安全 · 桌面、命令行与 AI（MCP）共享同一套连接与权限
</p>

<p align="center">
  <a href="https://github.com/tanner-sh/ZQL/releases/latest">
    <img src="https://img.shields.io/github/v/release/tanner-sh/ZQL?style=flat-square&label=%E6%9C%80%E6%96%B0%E7%89%88%E6%9C%AC&color=1f5eff" alt="最新版本" />
  </a>
  <a href="#支持-11-种主流数据库">
    <img src="https://img.shields.io/badge/%E6%95%B0%E6%8D%AE%E5%BA%93-11%20%E7%A7%8D%E6%96%B9%E8%A8%80-0d743e?style=flat-square" alt="11 种数据库方言" />
  </a>
  <a href="#桌面工作台体验">
    <img src="https://img.shields.io/badge/%E7%95%8C%E9%9D%A2%E8%AF%AD%E8%A8%80-%E7%AE%80%20%C2%B7%20%E7%B9%81%20%C2%B7%20EN-4b5563?style=flat-square" alt="简繁英三语" />
  </a>
  <a href="https://github.com/tanner-sh/ZQL/releases/latest">
    <img src="https://img.shields.io/badge/%E5%B9%B3%E5%8F%B0-macOS%20%C2%B7%20Windows%20%C2%B7%20Linux-18191c?style=flat-square" alt="macOS · Windows · Linux" />
  </a>
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/License-Apache--2.0-374151?style=flat-square" alt="Apache-2.0" />
  </a>
</p>

<p align="center">
  <a href="#核心特点">核心特点</a> ·
  <a href="#支持-11-种主流数据库">数据库支持</a> ·
  <a href="#桌面工作台体验">工作台体验</a> ·
  <a href="#命令行与-mcp-协同">命令行与 MCP</a> ·
  <a href="#安装与快速开始">安装与上手</a> ·
  <a href="#数据与隐私安全">隐私安全</a> ·
  <a href="docs/development.md">开发者指南</a>
</p>

<br />

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/workbench-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="assets/screenshots/workbench-light.png" />
    <img src="assets/screenshots/workbench-light.png" width="100%" alt="ZQL SQL 工作台界面预览（自动适配浅色与深色主题）" />
  </picture>
</p>

<p align="center">
  <sub>极简浮层双面板 · 11 种方言 SQL 高亮与补全 · 宽屏自适应无冗余工具栏（随 GitHub 明暗主题自动切换预览）</sub>
</p>

---

## 核心特点

ZQL 面向需要高频查阅结构、编写 SQL、安全修改数据与执行库级运维的研发工程师和 DBA，专注打造**克制、流畅且不可绕过安全边界**的日常数据库体验。

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>原生轻量，启动即用</h3>
      <p>采用原生桌面界面引擎渲染，告别浏览器内核与重型虚拟机带来的内存膨胀与掉帧。支持浅色 / 深色 / 跟随系统主题，以及简体中文、繁體中文、English 无重启即时切换。</p>
    </td>
    <td width="50%" valign="top">
      <h3>为生产安全而生</h3>
      <p>内置统一安全护栏：只读连接硬性拒绝写入、生产环境（<code>PROD</code>）醒目红线警示并要求输入连接名二次确认、缺少 <code>WHERE</code> 的更新/删除自动拦截，桌面、命令行与 AI 工具全入口生效。</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>一套连接，三端复用</h3>
      <p>图形工作台、终端命令行 <code>zql</code> 与内置 MCP Server 共用同一份加密连接、权限策略与审计记录。无需把数据库密码分散复制到脚本或各类 AI 工具配置文件中。</p>
    </td>
    <td width="50%" valign="top">
      <h3>全链路运维与离线友好</h3>
      <p>覆盖表结构设计、在线或 <code>.zqlpkg</code> 离线异构迁移、结构/数据漂移对比、SSH 隧道、多协议备份恢复，以及离线内网一键导入本地驱动与运行环境。</p>
    </td>
  </tr>
</table>

---

## 支持 11 种主流数据库

无需额外安装 JVM 或复杂客户端即可直连主流开源与商业数据库；Oracle、达梦等专有数据库由隔离代理进程承接，按需自动准备组件，不修改系统环境变量。

### 开箱直连（内置原生驱动）

| 数据库 | 说明 |
| --- | --- |
| <img src="assets/icons/db/sqlite.svg" width="18" height="18" align="absmiddle" /> **SQLite** | 随应用内置，支持本地文件与内存数据库，打开即用 |
| <img src="assets/icons/db/postgresql.svg" width="18" height="18" align="absmiddle" /> **PostgreSQL** | 原生 TLS、查询取消与 SSH 隧道直连 |
| <img src="assets/icons/db/mysql.svg" width="18" height="18" align="absmiddle" /> **MySQL** · <img src="assets/icons/db/mariadb.svg" width="18" height="18" align="absmiddle" /> **MariaDB** · <img src="assets/icons/db/oceanbase_mysql.svg" width="18" height="18" align="absmiddle" /> **OceanBase (MySQL)** | 原生协议直连，支持安全中断慢查询与多结果集 |
| <img src="assets/icons/db/sqlserver.svg" width="18" height="18" align="absmiddle" /> **SQL Server** | 原生协议直连，老旧认证环境亦支持按需切换 JDBC 兼容模式 |
| <img src="assets/icons/db/clickhouse.svg" width="18" height="18" align="absmiddle" /> **ClickHouse** | 通过 HTTP(S) 接口原生直连分析查询 |

### 按需扩展（内置驱动管理 · 支持离线导入）

| 数据库 | 说明 |
| --- | --- |
| <img src="assets/icons/db/oracle.svg" width="18" height="18" align="absmiddle" /> **Oracle** · <img src="assets/icons/db/oceanbase_oracle.svg" width="18" height="18" align="absmiddle" /> **OceanBase (Oracle)** | 应用内一键准备驱动，自动适配非 UTF-8 字符集，支持原生扩展代理 |
| <img src="assets/icons/db/dameng.svg" width="18" height="18" align="absmiddle" /> **达梦 DM8** | 经隔离 JDBC 代理连接，支持在线下载或导入本地厂商 JAR |
| <img src="assets/icons/db/h2.svg" width="18" height="18" align="absmiddle" /> **H2** | 支持嵌入式文件/内存连接，亦兼容 PostgreSQL 协议模式直连 |

> [!TIP]
> 在 **「连接管理 → 驱动管理」** 中可以提前下载所需驱动、查看进度或随时取消重试；处于内网离线环境时，可直接点击 **「导入 JAR」** 与 **「导入 JRE」** 加载本地文件。

---

## 桌面工作台体验

### 1. 智能 SQL 编辑与多标签并行

- **精准补全与格式化**：针对 11 种方言提供语法高亮、元数据自动补全、外键 JOIN 推荐与可配置 SQL 格式化（支持设置页实时预览）。
- **多标签独立连接上下文**：每个 SQL 标签页可绑定不同连接与 Schema，同一窗口内同时排查生产只读库、编辑开发库，互不串库。
- **高效分析与键盘优先**：支持命名参数、手动事务控制、多结果集、图表与执行计划；高频路径全程快捷键直达（`⌘↵` 执行、`⌘⇧F` 格式化、`⌘K` 命令面板、`⌘P` 对象检索、`⌘B` 侧栏切换）。

### 2. 数据浏览、外键跳转与并发安全编辑

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/table-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="assets/screenshots/table-light.png" />
    <img src="assets/screenshots/table-light.png" width="100%" alt="ZQL 表数据浏览与安全编辑视图" />
  </picture>
</p>

- **清晰的数据可读性**：主键（`PK`）与外键（`FK`）显式标识、点击外键一键跳转关联记录、严格区分 `NULL` 与空字符串、数值列自动右对齐。
- **防覆盖的行内编辑**：支持筛选、排序、分页、单元格快速编辑与批量增删改；提交前执行乐观并发校验，如发现他人已修改同一行，自动并排展示线上最新数据由你决定保留或合并。
- **可视化结构管理**：内置可视化表设计器、对象详情与出入向物理外键查看，以及视图/触发器/存储过程管理。

### 3. 迁移、对比、备份与运维工具

- **结构与数据对比**：保存结构快照追踪 Schema 漂移；按主键对比跨库数据差异并生成变更脚本。
- **在线与离线迁移**：支持跨数据库类型在线直迁，也可打包为 `.zqlpkg` 离线传输包跨网络导入，提供行数或完整内容哈希等多级校验。
- **备份与日常运维**：内置 SSH 隧道、「运行诊断（Diagnostics）」工作区（整合活跃/阻塞会话、服务器信息与连接池实时监控，支持全局单池上限调整、过期空闲清理及带生产确认的安全回收）与定时查询导出；备份支持本地目录、SFTP、FTP/FTPS、SMB 2/3 与 NFSv3。

---

## 命令行与 MCP 协同

ZQL 在后台运行仅监听本机的轻量服务，让图形界面、终端命令行与各类 AI 编程助手共用同一套连接配置与安全门禁：

```mermaid
flowchart LR
    UI["ZQL 桌面工作台"] --> Guard
    CLI["zql 命令行 / REPL"] --> Guard
    AI["AI 工具（Cursor · Claude Code · Codex 等）"] -->|"MCP (Streamable HTTP)"| Guard
    subgraph Local["本机统一安全层"]
      Guard["统一安全门禁 · 细粒度权限配额 · 防篡改审计链"]
    end
    Guard --> DB["11 种数据库（原生直连 / SSH 隧道 / 隔离代理）"]
```

### 一键接入主流 AI 工具（内置 MCP Server）

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/mcp-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="assets/screenshots/mcp-light.png" />
    <img src="assets/screenshots/mcp-light.png" width="100%" alt="ZQL 嵌入式 MCP Server 配置界面" />
  </picture>
</p>

- **开箱即用，一键配置**：进入 **「系统设置 → MCP Server」**，自动检测本机已安装的 **Cursor、Claude Code、Claude Desktop、Codex CLI、Windsurf、VS Code / Copilot、Gemini CLI、Antigravity、DeepSeek Harness** 等客户端并一键安全写入配置（自动备份原有文件，不覆盖其他 MCP 服务）。
- **最小权限隔离**：提供 20 个标准数据库工具（元数据检索、查询、执行计划、导出与受控写入），可按 Agent 精细限定可访问连接、只读/写权限、行数上限与并发配额，并全程写入审计日志。

### 终端命令行 `zql` 与独立 Web 控制台 `zql-web`

macOS 安装包已内置 `zql` 命令行工具，可在菜单栏点击 **「ZQL → 安装 zql CLI」** 一键链接到系统路径。桌面端运行时 `zql` 会自动发现本机实例，无需重复登录；支持 `table` / `json` / `ndjson` / `csv` / `markdown`（适合直接贴入 CI/PR 评论）5 种输出格式，提供结构/数据漂移门禁与 SQL 格式化校验（检测到差异时返回退出码 `4`，一致返回 `0`）以及主流 Shell 自动补全：

```sh
# 检查本机桌面服务与可用连接
zql status
zql conn ls

# 在终端直接执行查询（支持 table / json / ndjson / csv / markdown 输出）
zql --format table sql query demo -c "SELECT 'ZQL' AS app, sqlite_version() AS version;"

# CI/CD 结构与数据漂移门禁、快照比对与 SQL 格式只读校验（有差异返回退出码 4）
zql --format markdown diff schema --source dev --target prod --ddl --fail-on-drift
zql --format markdown diff data --source dev --target staging --table users --fail-on-drift
zql snapshot capture prod --label v1.0.0
zql --format markdown snapshot drift --connection prod --fail-on-drift
zql sql fmt -f migrations/001.sql --dialect postgresql --check

# 生成并启用 Shell 自动补全（支持 bash / zsh / fish / powershell）
eval "$(zql completions zsh)"

# 进入交互式 SQL / 元数据终端
zql repl
```

```text
┌─────┬─────────┐
│ app │ version │
├─────┼─────────┤
│ ZQL │ 3.49.1  │
└─────┴─────────┘
```

> 如需在无桌面环境下提供浏览器访问，可启动独立 `zql-web` 服务端：默认内置零构建三语 Web 控制台，亦可通过 `./scripts/build_web_ui.sh` 构建与桌面端共享代码的纯 Rust GPUI WebAssembly 工作台（`zql-web --static-dir dist/web`），完整支持全部 **11 种数据库方言**（含 OceanBase MySQL / Oracle 模式与达梦 DM8）及统一权限安全门禁，详见 [开发、打包与高级配置指南](docs/development.md)。

---

## 安装与快速开始

### 下载安装包

前往 [**GitHub Releases**](https://github.com/tanner-sh/ZQL/releases/latest) 下载对应平台的最新版本安装包（均内置 `zql` 命令行工具与通用 JDBC 代理，并附带 `SHA256SUMS.txt` 校验清单）：

- **macOS (Apple Silicon / Intel)**：下载 `ZQL-0.1.2-macos-arm64.dmg`（M 系列）或 `ZQL-0.1.2-macos-x64.dmg`（Intel），双击打开并将 **ZQL.app** 拖入 `Applications` 即可使用。
- **Windows (x64)**：下载 `ZQL-0.1.2-windows-x64.zip`，解压后直接运行 `zql-app.exe`（同目录附带 `zql.exe`）。
- **Linux (x64)**：下载 `ZQL-0.1.2-linux-x64.tar.gz`，解压后运行 `./install.sh` 安装至 `~/.local`，或直接运行 `bin/zql-app`（支持 X11 与 Wayland）。
- **内置在线升级**：打开 **「系统设置 → 关于」** 或菜单栏 **「检查更新…」**，应用会自动向 GitHub Releases 检查稳定版更新，支持 `SHA-256` 完整性校验、macOS 一键替换重启与其他平台下载打开安装包。

> [!NOTE]
> 当前 `v0.1.2` macOS 安装包尚未进行 Apple 开发者公证。首次打开若系统提示无法验证开发者，请在「应用程序」中右键点击 **ZQL.app** 选择 **「打开」**，或在「系统设置 → 隐私与安全性」中允许运行。需要自行编译或自定义打包请参阅 [开发与打包指南](docs/development.md)。

### 1 分钟零配置体验（内置 SQLite）

无需安装任何外部数据库，打开 ZQL 即可用内置 SQLite 内存库跑通第一条查询：

1. 打开 **「连接管理 → 新建连接」**，数据库类型选择 **SQLite**，连接名称填写 `demo`。
2. 在连接 URL 中填入 `jdbc:sqlite::memory:`，环境选择 **开发**，点击 **「保存连接」**。
3. 切换到 `demo` 连接，在 SQL 标签页输入以下语句，按 `⌘ Enter` 执行：

```sql
SELECT 'ZQL' AS app, sqlite_version() AS version;
```

> 内存数据库的数据会在连接关闭后清空；如需持久保存，可改选本地 `.db` 文件路径。

---

## 数据与隐私安全

- **全入口强制安全门禁**：只读连接不可变更数据；生产环境（`PROD`）写操作、DDL、导入、恢复与迁移必须精确核对连接名称；缺少顶层 `WHERE` 的 `UPDATE` / `DELETE` 强制二次确认。
- **本地加密、不缓存业务数据**：连接密码使用 AES-256-GCM 与系统钥匙串加密保存；本地元数据库仅保存连接、SQL 历史、片段与防篡改哈希审计日志，目标业务表查询结果绝不擅自落盘缓存。
- **严格回环隔离**：桌面内置 HTTP、Web 控制台与 MCP 服务默认仅监听 `127.0.0.1` 本机回环地址，不对外网暴露；个人访问令牌（PAT）与 MCP Agent 密钥严格隔离管理员权限。

---

## 延伸阅读与开源许可

- 需要从源码构建、自定义环境变量或参与贡献？请查阅 [**开发、打包与高级配置指南**](docs/development.md)。
- 了解设计原则与技术文档：[**产品原则**](PRODUCT.md) · [**文档索引**](docs/README.md) · [**问题反馈**](https://github.com/tanner-sh/ZQL/issues)。
- **开源许可**：ZQL 基于 [**Apache License 2.0**](LICENSE) 开源发布。
