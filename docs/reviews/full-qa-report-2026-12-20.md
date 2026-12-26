# ZQL 全栈多轮测试、缺陷修复与独立回归验收报告

> **测试日期**：2026-12-20 · **对照基线与工作分支**：起点基线 `0f7b609` → 修复与三轮验收分支 `qa/full-stack-testing`（独立 Git Worktree，主仓库与本机默认 `ZQL_HOME` 全程零触碰）
>
> **核验范围**：后端 12-crate 静态检查与自动化测试、6 种异构真实数据库（PostgreSQL / MySQL / MariaDB / ClickHouse / SQL Server / SQLite）+ OpenSSH/SFTP 运维实测、嵌入式 HTTP API / 鉴权 / RBAC / 审计链、MCP Server 全 20 工具、`zql` CLI 全 10 子命令，以及 GPUI 桌面端代码审计与真实窗口宽/窄屏双主题实机视觉验收。
>
> **证据原则**：本报告严格区分「自动化单测」「真实外部数据库实测」「真实桌面窗口视觉实测」与「静态代码审查」，严禁以单测替代桌面视觉验收，严禁以 SQLite 替代异构真库验收；所有关键结论均经独立验证员（Verifier）交叉复核或实弹复现，反自评检出的残缺修复与误报均如实记录，未覆盖项均如实标注。

---

## 1. 测试基线、隔离环境与三轮测试演进

### 1.1 运行环境与隔离基线
- **平台与工具链**：macOS arm64，Rust Edition 2024（无外部原生 OpenSSL 依赖，`rusqlite` 使用 `bundled`）。
- **隔离措施**：全部构建、单测、真库联调与桌面端实机截屏均在独立 Worktree 与独立 `<隔离临时目录>` 中运行，通过环境变量独立注入 `ZQL_HOME`、`ZQL_MASTER_KEY`、`ZQL_PORT` 及独立 `CARGO_TARGET_DIR`，未触碰主仓库工作区或用户真实数据目录；测试产生的临时真库对象与后台进程均已清理。
- **真实数据库与运维沙箱（Docker 隔离网络，仅监听 `127.0.0.1` 非冲突端口，使用脱敏测试专用凭据）**：
  - `PostgreSQL 16.16`（`postgres:16-alpine`，双 schema `public` / `analytics`，7 表 + 2 视图 + 触发器 + 函数 + 复合主键/外键/JSONB/中文/Emoji/大文本/BYTEA）
  - `MySQL 8.4.13`（`mysql:8.4`，双库 `zql_shop` / `zql_analytics`，7 表 + 2 视图 + 触发器 + 函数 + 存储过程）
  - `MariaDB 11.8.10`（`mariadb:11`，同上完整业务表与可编程对象）
  - `ClickHouse 26.12.1`（`clickhouse/clickhouse-server:latest`，`zql_analytics`，4 张 MergeTree/ReplacingMergeTree/SummingMergeTree 表 + 物化视图 + 视图）
  - `SQL Server 15.0`（`mcr.microsoft.com/azure-sql-edge:latest`，原生 arm64 替代无 arm64 镜像的 `mssql/server:2022-latest`，`zql_shop.dbo`，6 表 + 视图 + 存储过程）
  - `SQLite 3.49.1`（`rusqlite` bundled，独立复制样本库）
  - `OpenSSH + SFTP` 隔离容器（密码与 ED25519 私钥双认证、SSH 主机指纹校验与 SFTP 备份目录）

### 1.2 三轮全栈测试与修复闭环演进
1. **Round 1（基线 `0f7b609` 只读全栈普查）**：完成全仓 `clippy` / `cargo test --workspace`（158 passed）、6 真库 + SSH/SFTP 实测、HTTP/Auth/MCP 20 工具/CLI 10 命令实测、GPUI 5-crate 规范审计与 18 张桌面实机截屏审查；独立验证员去重定级并输出 Round 2 补盲清单。
2. **Round 2（基线 `0f7b609` 只读实弹深测与补盲）**：针对 Round 1 静态推测与高危假设逐一开展实弹复现（全部高危风险获真库/黑盒实证，同时反证排除 1 项误报 `FP-01`），补齐 11 方言矩阵、`zql-cli` 源码安全审计、`ConfigArchiveCrypto` / 并发 `AuditChain` / `AuditWebhookService` 测试、MCP 真实 TTL 到期与 7 项配额上限、CLI 扩展至 MariaDB/ClickHouse/MSSQL、全 6 真库桌面连通与 18/18 管理抽屉截屏、8 并发池压测与 12,000 行导出基准；收敛形成 **36 项有效缺陷（P0×5、P1×15、P2×16）**。
3. **全量修复与 Round 3（全栈回归与反自评二次闭环）**：在独立 Worktree 按所有权分 4 路并行完成 77 个源码与测试文件修复（严守无跨层越界、无依赖擅自升级），通过全仓集成编译后执行 Round 3 全栈回归：
   - 期间反自评拆包检查精准截获 **`BUG-09`（SQL Server `EXPLAIN`）初修残缺**（消除 `GO` 语法错但返回业务数据行而非 XML 执行计划），随即在引擎层补强接入 `SET SHOWPLAN_XML ON/OFF` 独立会话批次与断连保护，再经真库 **7/7** 实弹复验与全仓 **205/205** 回归彻底闭环；
   - 同步借助 `ZQL_WINDOW_SIZE=1080x760` 首次完成 `<1200px` 窄屏双主题实机截屏，正式解除 Round 1/2 的窄屏视觉盲区。

### 1.3 未覆盖项与环境边界声明（诚实标注）
| 未覆盖 / 边界项 | 原因与边界说明 |
| --- | --- |
| 真实 Oracle / OceanBase-Oracle / 达梦 DM8 实例 | 纯 Rust 默认构建未内置专有 C/ODBC 驱动，本次按 [docs/architecture.md](../architecture.md#41-数据库驱动实现矩阵按成熟度分级) 实测了 HTTP `501` 诊断路径，未连接真实商业库 |
| 真实 FTPS 服务与操作系统已挂载 SMB/NFS 卷 | 未部署外部 FTPS/SMB/NFS 服务，本次仅实测了未挂载 SMB/NFS 返回 HTTP `501` 与真实 SFTP/LOCAL 存储闭环 |
| macOS 实时 GUI 键鼠自动化回放 | 测试宿主终端未获得 macOS 辅助功能（Accessibility）权限（`System Events` error 1002），严守安全红线未绕过；`<1200px` 窄屏视觉已通过 `ZQL_WINDOW_SIZE=1080x760` 实机双主题截屏闭环，但实时键鼠驱动的浮层焦点切换、行内编辑冲突弹窗与图表 Canvas 8 色绘图实拍仍以自动化单测与静态源码审计覆盖 |
| `AuthMode::Local` 经 `zql-app` 桌面二进制启动 | `zql-app` 当前固定以 `AuthMode::Disabled` 启动嵌入式服务，`AuthMode::Local` 全链路通过独立测试 harness 调用 `zql-server::ZqlServer::start_with_config(Web, Local)` 启动真实 TCP 服务端实测 |
| PostgreSQL 强制 TLS（`sslmode=require`）超时取消、ClickHouse/SQL Server 目标库完整恢复 | 沙箱 PG 容器默认非 TLS；ClickHouse 不支持跨语句事务，SQL Server 恢复未在目标库展开（两库已验证备份生成与校验） |

---

## 2. 总结结论与六大维度质量门禁判定

**最终质量门禁结论：有条件通过（可进入合入评审）**。

- **发布阻断已全部清零**：全部 **5/5 P0 缺陷**与 **15/15 P1 缺陷**、以及 **15/16 P2 缺陷**（累计 **35/36**）与 3 项关键 P3 体验问题均已完成修复并在 Round 3 获实弹回归闭环（**0 failed**）；全仓 `cargo clippy --workspace --all-targets --locked -- -D warnings` 保持 **0 warning**，`cargo test --workspace --locked` 提升至 **205 passed / 0 failed / 0 ignored**（较基线 158 净增 **+47** 项回归用例，经 diff 审计 0 处删除测试、0 处新增 ignore、0 处断言放宽）。
- **唯一保留 P2 项**：`BUG-26`（`tiberius 0.13.0` 默认特性间接拉入 `aws-lc-rs`/`cmake`）属上游依赖特性约束，遵循 [AGENTS.md](../../AGENTS.md) 不擅自升级依赖红线未改动 `Cargo.toml`/`Cargo.lock`，如实保留待后续专项评估。

| 测试维度 | Round 1（基线 `0f7b609`） | Round 2（深测与补盲） | Round 3（修复后全栈回归） | 最终判定 |
| --- | --- | --- | --- | --- |
| **1. 后端代码与静态检查** | Clippy 0 告警、158/158 通过；审计检出多项 P0/P1 | 实弹证实 4 处中文 panic、`.zqlb` 炸弹、`SqlFormatter` 破语法、Webhook SSRF | Clippy 0 告警、**205/205**（+47）、12-crate 无环、8 组黑盒复验全通 | **通过**（保留上游 `BUG-26` 声明） |
| **2. 真实数据库矩阵与 Ops** | 6 真库实测检出 PG/MSSQL 类型变 `Null` 与 3 条门禁绕过 | 实弹证实 `SqlResultPushdown`/注入/导入绕过/污池/12k 行导出与 8 并发；反证 `FP-01` | **17/17 组（含 `BUG-09` 二次补强 7/7）全量真库实弹通过**，`data/zql.db` 零泄露 | **通过** |
| **3. HTTP API / 鉴权 / 审计** | 端点/PAT 19/19 通过；复现 RBAC 失效、CSRF 遗漏与任务泄露 | 实弹证实受限 PAT 跨连接强杀 PG 查询；8 线程 200 条审计链连续有效 | RBAC（`VIEWER`/`RESTRICTED`）、CSRF、PAT 活动任务/SSE 与 `/api/sql/cancel` 全通 | **通过** |
| **4. MCP Server 20 工具** | 20 工具与 `null` 契约通过；复现 2 条只读绕过与省略会话头放行 | 实测 1 分钟 TTL 真实到期返 `404`、`notifications/cancelled` 隔离与 7 项配额通过 | 省略 `Mcp-Session-Id` 5/5 返 `404`、20/20 工具全通、`EXPLAIN ANALYZE` 与 `DO $$` 全拒 | **通过** |
| **5. `zql` CLI 10 命令** | 10 子命令与 6 项 `--server` 凭据隔离全通（44/44） | 扩展覆 MariaDB/CH/MSSQL、8 并发 8/8、6 类退出码；检出 `--param` 注入等 | **34/34（含 HTTP/MCP/CLI）全通**，`--param` 零注入、`env:VAR`/穿越/`history 0600` 全闭环 | **通过** |
| **6. GPUI 前端代码与桌面实机** | 42/42 单测；18 张截屏检出深色按钮白底白字等；窄屏/键鼠阻塞 | 覆全 6 真库与 18/18 抽屉；单实例/容错 4/4；检出 `ErrorBanner`/缺 `VIEWER`/幽灵标签 | **52/52 单测**（+10）、双主题 + **`1080x760` 窄屏实机截屏 15 张全过**，视觉缺陷全清零 | **通过**（键鼠自动回放边界已声明） |

---

## 3. 统一缺陷总账与全生命周期追踪表（36 项有效缺陷 + 1 项误报排除）

### 3.1 P0 缺陷（5/5 已修复并实弹闭环）

| 缺陷 ID | 归属 Crate | 文件与行号 | 缺陷摘要与复现路径 | Round 1 / Round 2 检出证据 | Round 3 实弹回归证据 | 最终状态 |
| --- | --- | --- | --- | --- | --- | --- |
| **BUG-01** | `zql-dialects` | `crates/zql-dialects/src/classifier.rs#L121,L232` | `EXPLAIN ANALYZE <DML>` 绕过 `ExecutionGuard` 与 MCP `READ_ONLY`（AST 与词法均恒判 `Query`） | R1：MCP `READ_ONLY` 与只读 PG 实删整表（`2 -> 0`） | R3：PG 只读连接与 MCP `READ_ONLY` 对 `EXPLAIN ANALYZE DELETE` / `EXPLAIN (ANALYZE true) DELETE` 均返 `403`/`READONLY_QUERY_REQUIRED`，零删数；`ANALYZE false` 放行 | **已闭环** |
| **BUG-02** | `zql-dialects`、`zql-engine` | `crates/zql-dialects/src/{splitter.rs#L239,classifier.rs#L97,L232}`、`crates/zql-engine/src/sql.rs#L241` | SQL Server 及未拆分多语句经词法回退绕过 `ExecutionGuard`（`SELECT 1; DELETE ...` 误判 `Query`） | R1：只读 SQL Server 实弹删空整表（`2 -> 0`） | R3：方言多语句合并分类 + 引擎层 `classify_sql_batch` 双防线生效；只读 MSSQL 查/写通道均返 `403`，表保持 2 行；CTE DML 同步拦截 | **已闭环** |
| **BUG-03** | `zql-server` | `crates/zql-server/src/api.rs#L1321-L1335` | 后台脚本 `spawn_background_script` 漏检 `StatementKind::Unknown`（`DO $$ ... $$`、`CALL`）绕过只读门禁 | R1：MCP `db_execute_script` 与 `/api/sql-file-executions/scripts` 在只读 PG 实增/实删数据 | R3：MCP 与 HTTP 在只读 PG 提交 `DO $$ ... $$` 均返 `403 READONLY_CONNECTION`，PG 目标表零写入/零删数 | **已闭环** |
| **BUG-04** | `zql-server` | `crates/zql-server/src/auth.rs#L256-L274`、`crates/zql-server/src/api.rs` | `zql-server` REST API 未接入 RBAC 权限矩阵（`VIEWER` 可写、`RESTRICTED` 策略失效） | R1：`AuthMode::Local` 实测 `VIEWER` 可见受限连接且 `CREATE TABLE` 返 `200` | R3：`AuthMode::Local` 实测 `VIEWER` 不可见且不可访问 `RESTRICTED`（`403`），在 `OPEN` 连接写 DML/DDL/事务/导出/备份/脚本 7/7 返 `403`；授权 `OPERATOR` 与 `ADMIN` 正常；PAT 禁访管理接口 5/5 仍 `403` | **已闭环** |
| **BUG-05** | `zql-engine` | `crates/zql-engine/src/drivers/{postgres.rs#L146-L175,mssql.rs#L185-L206}` | PG 8 类常用类型与 SQL Server 6 类日期时间类型查询静默返 `Null`，破坏导出/备份与跨库 `L3` 迁移 | R1：PG 8 类与 MSSQL 6 类全返 `Null`，`MySQL -> PG` `L3_FULL_HASH` 失败 | R3：PG `numeric/date/time/timestamp/timestamptz/uuid/_int4/inet` 与 MSSQL 6 类时间类型全量精准解码非空；`MySQL -> PG` 含 `DECIMAL`+`DATETIME` 迁移 `L3_FULL_HASH PASSED` | **已闭环** |

### 3.2 P1 缺陷（15/15 已修复并实弹闭环）

| 缺陷 ID | 归属 Crate | 文件与行号 | 缺陷摘要与复现路径 | Round 1 / Round 2 检出证据 | Round 3 实弹回归证据 | 最终状态 |
| --- | --- | --- | --- | --- | --- | --- |
| **BUG-06** | `zql-engine` | `crates/zql-engine/src/drivers/postgres.rs#L117-L132` | PG `PgBind::Int(i64)` 绑定 `int4`/`int2` 序列化失败，致 `:param` 与 `INT`/`SERIAL` 表行内编辑不可用 | R1：报 `error serializing parameter N`；R2：`BIGINT` 复合主键通过锁定根因 | R3：先 `prepare` 匹配参数类型；PG `INT4` `:param` 返 5 行，`SERIAL`+`INT4`+`NUMERIC` 表完整 CRUD(1/1/1) + 乐观并发 `409` + `fetch_conflict_row` 全通 | **已闭环** |
| **BUG-07** | `zql-engine` | `crates/zql-engine/src/drivers/mssql.rs#L365-L374` | SQL Server `BEGIN/COMMIT/ROLLBACK` 经 `sp_executesql` 触发错误 266，致事务与行内编辑全不可用 | R1：MSSQL 实测报 TDS code `266` | R3：改用 `simple_query`；MSSQL 手动事务（`ROLLBACK`/`COMMIT`/禁 DDL）与行内编辑 HMAC 防篡改 + CRUD(1/1/1) + `409` 冲突全通 | **已闭环** |
| **BUG-08** | `zql-ops`、`zql-dialects` | `crates/zql-ops/src/data_search.rs#L179-L180`、`crates/zql-dialects/src/pushdown.rs#L150-L165` | `DataSearchService` 与 `SqlResultPushdown` 硬编码 `LIKE ? ESCAPE '\'` 致 MySQL/MariaDB/CH 语法报错 | R1：三库检索 0/N 全败；R2：三库 4 类表模糊筛选 0/4 全败 | R3：按方言适配 `ESCAPE '!'`（MySQL 系）与原生转义（CH）；6 真库 `DataSearchService` 全命中、`SqlResultPushdown` **24/24 全通** | **已闭环** |
| **BUG-09** | `zql-dialects`、`zql-engine` | `crates/zql-dialects/src/{dialects.rs#L886,traits.rs}`、`crates/zql-engine/src/{sql.rs,drivers/mssql.rs}` | SQL Server `EXPLAIN` 拼入非法 `GO` 报错 102 | R1/R2：真库与 CLI 均报 `Incorrect syntax near 'GO'` (code 102) | **两阶段闭环**：R3 初次回归反自评检出虽消 102 错但返回业务数据行（引擎未调 `explain_setup_sql`）；引擎补强接入 `SET SHOWPLAN_XML ON/OFF` 与断连保护后，真库复验 **7/7 通过**（返真实 `3571B` `<ShowPlanXML>` + 提取全表扫描洞察、后续正常/异常查询均不污池且关联无回归） | **已闭环** |
| **BUG-10** | `zql-engine` | `crates/zql-engine/src/drivers/mysql.rs#L70-L165` | MySQL/MariaDB 文本协议全量返 `CellValue::String`，破坏跨库 `DataDiffService` 主键匹配 | R1：跨库 `DataDiffService` 误报 `0/0/3/3`；MCP/CLI 整型返字符串 `'1'` | R3：按 `ColumnType` 精确还原 `Int`/`Float`/`Bool`（保留 `DECIMAL` 精确串）；跨库 PG vs MySQL `DataDiffService` 精准返 `1/1/1/1`；MCP/CLI 均返原生 JSON 整数 `1` | **已闭环** |
| **BUG-11** | `zql-dialects`、`zql-ops` | `crates/zql-dialects/src/{splitter.rs#L224,dialects.rs#L408}`、`crates/zql-ops/src/{sql_file.rs#L280,restore.rs#L367}` | 中文 UTF-8 多字节字符在 4 处触发字节边界切片 `panic!` | R1：源码核实；R2：4 处全部实弹触发 `not a char boundary` panic | R3：4 处黑盒实弹复跑全部零 panic，且 `RestoreService` 字面量内 `"public".` 保持原样未误改 | **已闭环** |
| **BUG-12** | `zql-engine` | `crates/zql-engine/src/drivers/clickhouse.rs#L331,L352`、`crates/zql-engine/src/design.rs#L213-L225` | ClickHouse 元数据查询与 MySQL 表属性修改存在反斜杠/标识符 SQL 注入 | R2：真库实弹注入成功（CH 注释 `FORMAT`、MySQL `engine` 注入 `table_comment`） | R3：CH 传注入 payload 安全返 `Ok([])` 零逃逸；MySQL `engine` 白名单拒绝注入，尾部反斜杠 `comment` 安全写入并完整回读 | **已闭环** |
| **BUG-13** | `zql-engine` | `crates/zql-engine/src/import.rs#L156-L164` | `DataImportService` SQL 导入绕过无 `WHERE` 门禁且执行 DDL 后元数据缓存不失效 | R2：PG/MySQL/SQLite 三库实删无 409 且新建表缓存返 `total=0` | R3：三库实测均返 `409 UnscopedMutationConfirmationRequired` 且表保持 2 行；DDL 后缓存即时失效查得 `total=1` | **已闭环** |
| **BUG-14** | `zql-engine` | `crates/zql-engine/src/drivers/{postgres.rs,sqlite.rs}`、`crates/zql-engine/src/pool.rs#L79-L96` | `PostgresSession`/`SqliteSession` 未实现 `is_broken()` 致事务超时脏连接污池；`PooledSession::drop` 并发隐患 | R2：PG 事务超时归池后下一借用者立报 `25P02` | R3：PG 事务超时后 `is_broken()==true` 直接丢弃断连，下一借用者 `SELECT 1` 正常返 `[Int(1)]`；`PooledSession::drop` 持有 permit 入池且非 runtime 安全丢弃 | **已闭环** |
| **BUG-15** | `zql-ops` | `crates/zql-ops/src/migration/mod.rs#L434,L689,L907` | 异构迁移 `LOCAL` 存储传 `migrations/<name>` 必被拒；对 `prod` 源连接漏检 `check_production` | R1：真库复现两项缺陷 | R3：`PG-Prod` 源连接缺确认均返 `409 ProductionConfirmationRequired`；`LOCAL` 存储 `.zqlpkg`（1458B）成功上传并通过校验 | **已闭环** |
| **BUG-16** | `zql-ui-shell` | `crates/zql-ui-shell/src/{theme.rs#L193,header.rs#L335}` | 深色模式主按钮「▶ 执行 ⌘↵」白底白字不可读，全仓 `.primary()` 浅黑深白 | R1/R2：多张实机截图 + Verifier 审图核实 | R3：浅 `#2769d3`/白（5.19:1）、深 `#69a1ff`/深（7.26:1）全态 `>=4.5:1`，`r3-01`~`r3-04`/`r3-14` 实机截图 + Verifier 复审锐利清晰 | **已闭环** |
| **BUG-17** | `zql-ui-shell`、`zql-app`、`zql-ui-sql`、`zql-ui-table` | `crates/zql-ui-shell/src/state.rs#L581`、`crates/zql-app/src/workbench.rs#L480,L748`、`crates/zql-ui-sql/src/command_console.rs` 等 | 关活动标签后 `HeaderDock` 残留失效按钮；`CommandConsoleView` 丢弃 `initial_sql` 且双工具栏 | R1/R2：源码审计并补齐 `routine_invoke`/`object_detail` 同源点 | R3：新增回归单测通过；`close_tab` 同步连接并 emit `ActivateTab` / 清空空 dock；`CommandConsoleView` 接入 `initial_sql` 并宽屏停靠单工具栏 | **已闭环** |
| **BUG-18** | `zql-ui-shell`、`zql-app` | `crates/zql-ui-shell/src/state.rs#L601`、`crates/zql-app/src/workbench.rs#L222` | 首开 `SQL 1` 未编辑即标脏且永不清零，误触发 Quit Guard 阻断正常关窗 | R1：首开截图命中假橙点 + 源码核实 | R3：`r3-03` 首开默认 `SQL 1` 零橙点；引入 `saved_sql_baselines` 与 `⌘S` 清脏逻辑，回归单测通过 | **已闭环** |
| **BUG-19** | `zql-dialects` | `crates/zql-dialects/src/formatter.rs#L145-L154` | `SqlFormatter::format` 将 `>=`/`<=`/`<>` 拆为 `> =`/`< =`/`< >` 破坏合法 SQL | R2：实弹复现非法输出 + 源码核实 | R3：黑盒复跑 `>=`/`<=`/`<>`/`!=`/`::` 完整保留并补齐多方言词法跳过，单测全绿 | **已闭环** |
| **BUG-20** | `zql-cli` | `crates/zql-cli/src/commands/{mod.rs#L334,sql.rs#L35}` | `zql-cli --param` 客户端拼接未转义反斜杠致 MySQL/MariaDB/CH SQL 注入 | R2：实弹生成注入串 + 源码核实 | R3：`query`/`exec` 改走结构化 JSON `params`，回退路径转义 `\` 与 `'`；MySQL/CH 传入 `a\' OR 1=1 -- ` 均返 0 行零注入且原样写入 | **已闭环** |

### 3.3 P2 缺陷（15/16 已修复并闭环，1 项上游依赖约束如实保留）

| 缺陷 ID | 归属 Crate | 文件与行号 | 缺陷摘要 | Round 3 实弹回归证据 | 最终状态 |
| --- | --- | --- | --- | --- | --- |
| **BUG-21** | `zql-server` | `crates/zql-server/src/mcp.rs#L249` | MCP 省略 `Mcp-Session-Id` 头跳过会话校验直接返 `200` | R3：省略头调 `ping`/`tools/list`/`tools/call`/`notifications/initialized`/`DELETE` 5/5 返 `404 SESSION_REQUIRED`；合法会话 20/20 全通 | **已闭环** |
| **BUG-22** | `zql-server` | `crates/zql-server/src/api.rs#L256,L551,L971,L1961` | 两路由漏 CSRF；受限 PAT 泄露他连接活动任务/SSE；`/api/sql/cancel` 跨连接强杀他连接查询 | R3：两路由缺 CSRF 均返 `403`；受限 PAT 查活动任务与 SSE 均 `total=0`；受限 PAT 取消 PG 慢查询返 `403`，PG 正常跑完 2.54s | **已闭环** |
| **BUG-23** | `zql-engine` | `crates/zql-engine/src/drivers/{postgres,mysql,mssql,clickhouse}.rs` | 4 真库 0 行查询丢列元信息；CH 字面量 `FORMAT ` 误判、超时错返 `502`、`browse_table` 误标可编辑 | R3：6 真库 `WHERE 1=0` 均保留全部 10 列；CH 字面量正常、超时返 `408 SqlTimeout`、`browse_table` 返 `editable=false` | **已闭环** |
| **BUG-24** | `zql-engine`、`zql-ops` | `crates/zql-engine/src/drivers/mssql.rs`、`crates/zql-ops/src/backup.rs` | MSSQL 视图 DDL 误返 `CREATE TABLE`；PG `SERIAL` 备份缺 `CREATE SEQUENCE` 恢复报 `42P01` | R3：MSSQL 视图返真实 `CREATE VIEW`；PG `SERIAL` 备份自动含 `CREATE SEQUENCE IF NOT EXISTS`，映射恢复至新 schema `SUCCESS`（8 行完整） | **已闭环** |
| **BUG-25** | `zql-engine`、`zql-ops` | `crates/zql-engine/src/{sql,routines}.rs`、`crates/zql-ops/src/{sql_file,migration/package}.rs` | 取消表早退泄漏；事务 TOCTOU 并发全开与 `try_lock` 误判；`sql_file` 僵尸 `RUNNING` 与延迟拦截；`.zqlb` OOM/GZIP 炸弹 | R3：PG/MySQL 8 并发严格 `1/7`、SQLite 4 并发 `1/3`，忙态 `active_transaction` 返 `Some`；`sql_file` 建连失败落盘 `FAILED`、无 `WHERE` 预检返 `409` 零落库；256MiB 畸形包与 70MiB GZIP 炸弹均拒绝 | **已闭环** |
| **BUG-26** | `zql-engine` | `Cargo.lock`、`crates/zql-engine/Cargo.toml` | `tiberius 0.13.0` 默认特性间接拉入 `aws-lc-rs` + `cmake`，偏离纯 `rustls+ring` 零 CMake 声明 | 遵循不擅自升级/替换依赖红线未修改 `Cargo.toml`/`Cargo.lock`，如实保留待后续评估 | **已知上游约束（未改）** |
| **BUG-27** | `zql-dialects` | `crates/zql-dialects/src/pushdown.rs` | MSSQL `query_page` 派生表含顶层 `ORDER BY` 报错误 `1033` | R3：MSSQL 含中文与 `ORDER BY id` 的分页无论是否带外层排序均正常返 5 行 | **已闭环** |
| **BUG-28** | `zql-dialects`、`zql-engine` | `crates/zql-dialects/src/{type_mapping,object_sql,dialects}.rs`、`crates/zql-engine/src/{sql,data_edit}.rs` | CH `Nullable`/`LowCardinality` 与 MySQL `UNSIGNED` 迁移退化 `TEXT`；Oracle `ALL_SOURCE` 缺 `TYPE`；H2-PG 未认 `$1` | R3：4 类类型映射全部准确；`ALL_SOURCE` 补 `TYPE` 过滤；真库 `DbType::H2` 传 `jdbc:postgresql://` `:param` 查询与模糊筛选全通 | **已闭环** |
| **BUG-29** | `zql-cli` | `crates/zql-cli/src/{repl,client,config/profiles,commands/{auth,api}}.rs` | `history.txt` `0644`、回显 PAT、`env:VAR` 缺失静默发空、`basic_auth+PAT` 覆盖、`/api/../mcp` 穿越 | R3：缺失变量返 `MISSING_ENV_VAR`、`basic_auth+PAT` 返 `CONFLICTING_AUTH_HEADERS`、原始/编码 `..` 返 `INVALID_API_PATH`、`history.txt` 实测 `0o600`、`stty -echo` 关回显 | **已闭环** |
| **BUG-30** | `zql-cli` | `crates/zql-cli/src/repl.rs#L279-L374` | REPL `sql_statement_complete` 与 `is_readonly_sql_statement` 误判 `$$...$$`/CTE DML/前导注释 | R3：黑盒复跑 `$$...$$`、前导 `--` 注释放行及 CTE `DELETE`/`EXPLAIN ANALYZE DELETE` 拦截全通 | **已闭环** |
| **BUG-31** | `zql-store` | `crates/zql-store/src/{audit,connections}.rs` | `AuditWebhookService` SSRF/重定向/队列满毒化冷却/内存增长；`import_config_archive` 非单事务缺审计 | R3：拒绝 `169.254.169.254`/`127.0.0.1`/`file://`、禁重定向、队列满不毒化冷却；`import_config_archive` 失败整体回滚、成功写 `CONFIG_ARCHIVE_IMPORT` 且审计链 `Valid` | **已闭环** |
| **BUG-32** | `zql-ui-*`、`zql-app` | `crates/zql-ui-mgmt/src/drawer.rs`、`crates/zql-ui-shell/src/{modals,palettes}.rs`、`crates/zql-app/src/workbench.rs` 等 | 管理抽屉按 `Esc` 误关抽屉留悬空弹窗；16/19 自绘浮层缺 `Esc`；面板双重 Enter | R3：全仓静态重扫 19/19 自绘 `inset_0()` 浮层全接 `CloseModal`/`Esc`/`stop_propagation`；z-order 逐层关闭、面板单入口 Enter | **已闭环** |
| **BUG-33** | `zql-ui-shell`、`zql-ui-table`、`zql-ui-mgmt` | `crates/zql-ui-shell/src/{tab_strip,status_bar,modals}.rs`、`crates/zql-ui-table/src/editable_table.rs`、`crates/zql-ui-mgmt/src/*.rs` | 多连接超长名标签溢出、13 处滚动缺 `min_h_0()`、`10px` 中文徽章、单屏 5 个 `.primary()` 与无标签输入框 | R3：`r3-07`/`r3-10`/`r3-12`/`r3-14` 实机复审：长名截断、每表单单蓝主按钮且补中文标签；中文 `<11px` 与缺 `min_h_0()` 静态重扫均归零 | **已闭环** |
| **BUG-34** | `zql-app`、`zql-ui-shell`、`zql-ui-sql` | `crates/zql-app/src/workbench.rs`、`crates/zql-ui-shell/src/explorer.rs`、`crates/zql-ui-sql/src/result_grid.rs` | 首连 `SQL 1` 顶栏 Schema 显示「默认」不同步；右键对视图/函数显表操作；`ResultGridView` 缺冲突弹窗 | R3：`r3-03` 首开同步显示 `Schema main`；对象类型右键过滤单测通过；`result_grid.rs` 补齐 3 列冲突对比弹窗 | **已闭环** |
| **BUG-35** | `zql-ui-shell` | `crates/zql-ui-shell/src/primitives.rs#L186-L208` | 资源管理器 `ErrorBanner` 长报错文本穿透重叠「重试」按钮并冲出边框 | R3：`r3-08` 实机截屏 + Verifier 复审：左侧报错干净截断，右侧「↻ 重试」独立清晰零重叠 | **已闭环** |
| **BUG-36** | `zql-ui-mgmt`、`zql-ui-shell` | `crates/zql-ui-mgmt/src/governance_panels.rs#L542`、`crates/zql-ui-shell/src/{state,explorer}.rs` | 用户管理缺 `VIEWER` 角色；失效 `connectionId` 留幽灵标签；`180px` 侧栏空态 CTA 裁切 | R3：`r3-13` 显示 `VIEWER/OPERATOR/ADMIN`；`r3-15` 失效连接幽灵标签清除恢复欢迎态，`200px` 侧栏 CTA 居中双行零裁切 | **已闭环** |

### 3.4 P3 轻微瑕疵状态（3 项已闭环 / 7 项保留跟踪）
- **已闭环（3 项）**：`x-export-truncated` 动态响应头（R3 实测截断返 `"true"`、未截断返 `"false"`）；深色模式 macOS 原生标题栏随主题暗化同步（`r3-02`/`04`/`06`/`14` 实拍确认）；SQLite 连接卡片省略空用户名尾部孤立 `· 用户: `（`r3-09` 实拍确认）。另 `parameters.rs` 已同步修复跳过 PG `$tag$` 与 MySQL `\'`。
- **保留跟踪（7 项低优先级瑕疵）**：`incoming_foreign_keys` 恒为空（`crates/zql-engine/src/metadata.rs`）；`data_transfer.rs` 布尔转 `'1'`/`'0'` 跨方言差异；PG `pg_terminate_backend` 返 `false` 未报错（`crates/zql-engine/src/sessions.rs`）；达梦方言缺活跃/阻塞会话与编译错误 SQL；表关系空态缺引导提示；启动日志打印 `gpui-kit-font-that-is-not-installed` 告警；`header.rs` 纯符号 keycap 字号 `10px`。

### 3.5 反证与误报排除记录（反自评实证）
- **FP-01（排除原 Round 1 静态推测「迁移至 ClickHouse 缺 `ENGINE` 必失败」）**：Round 1 静态审计认为 `crates/zql-ops/src/migration/mod.rs` 手拼 `CREATE TABLE` 将致迁移至 ClickHouse 必失败；经 Round 1（有主键表）与 Round 2（无主键表）两轮真实 ClickHouse 26.12 在线迁移实弹验证，系统自动生成合规 `ENGINE = MergeTree PRIMARY KEY (id) ORDER BY (id)` 与 `ENGINE = MergeTree ORDER BY tuple()` 且均通过 `L3_FULL_HASH`，正式判定为误报并排除。

---

## 4. Round 3 六大维度最终回归实测矩阵

### 4.1 后端静态门禁与全仓自动化测试
- **静态检查**：`cargo clippy --workspace --all-targets --locked -- -D warnings` → **通过（0 warning）**；`git diff --check` → **通过**；12-crate 无环依赖校验 → **通过**。
- **全仓测试**：`cargo test --workspace --locked` → **205 passed / 0 failed / 0 ignored**（较基线 158 净增 **+47**）：
  - `zql-core`: 32 | `zql-dialects`: 35 (+13) | `zql-store`: 17 (+2) | `zql-engine`: 21 (+9) | `zql-ops`: 17 (+4) | `zql-server`: 12 (+5) | `zql-cli`: 19 (+4) | `zql-ui-shell`: 13 (+6) | `zql-ui-sql`: 5 | `zql-ui-table`: 17 | `zql-ui-mgmt`: 11 (+2) | `zql-app`: 6 (+2)。

### 4.2 真实数据库矩阵与运维最终状态（Round 3 回归后）

| 能力维度 | PostgreSQL 16.16 | MySQL 8.4.13 | MariaDB 11.8.10 | ClickHouse 26.12 | SQL Server 15.0 | SQLite 3.49.1 |
| --- | --- | --- | --- | --- | --- | --- |
| 连接/加密落盘/正负测连 | 通过 | 通过 | 通过 | 通过 | 通过 | 通过 |
| 元数据/复合PK/FK/索引/ER | 通过 | 通过 | 通过 | 通过 | 通过 | 通过 |
| DDL 探测（表 / 视图） | 通过 | 通过 | 通过 | 通过 | **通过（视图已修复）** | 通过 |
| 0 行查询保留全部 10 列元信息 | **通过** | **通过** | **通过** | 通过 | **通过** | 通过 |
| 边界类型精度（含数值/时间/UUID） | **通过（8 类已修复）** | **通过（整型已还原）** | **通过（整型已还原）** | 通过 | **通过（6 类已修复）** | 通过 |
| `:param` 参数化查询 | **通过（INT4 已修复）** | 通过 | 通过 | 通过 | 通过 | 通过 |
| `EXPLAIN` + 洞察 | 通过 | 通过 | 通过 | 通过 | **通过（ShowPlanXML 已闭环）** | 通过 |
| 安全门禁（含绕过用例实弹拦截） | **通过（`BUG-01`/`03` 已闭环）** | 通过 | 通过 | 通过 | **通过（`BUG-02` 已闭环）** | 通过 |
| 行内编辑（CRUD + HMAC + 并发 409） | **通过（`SERIAL`/`INT4` 已修复）** | 通过 | 通过 | 正确返 `editable=false` | **通过（`BUG-07` 已修复）** | 通过 |
| 手动事务（含 8 并发严格单活） | **通过（1/7）** | **通过（1/7）** | 通过 | 显式拒（通过） | **通过** | **通过（1/3）** |
| 全库检索 `DataSearchService` | 通过 (7/7) | **通过 (7/8, 2 hits)** | **通过 (7/7, 2 hits)** | **通过 (4/4, 1 hit)** | 通过 (6/6) | 通过 (7/7) |
| 表模糊筛选 `SqlResultPushdown` | 通过 (4/4) | **通过 (4/4)** | **通过 (4/4)** | **通过 (4/4)** | **通过（含 `ORDER BY` 分页）** | 通过 (4/4) |
| 备份/恢复、SSH/SFTP、迁移 `L3` | **通过（`SERIAL` 恢复与 `MySQL->PG` L3 全通）** | 通过 | 通过 | 备份过 / `PG->CH` L3 通 | 备份过 / 恢复未测 | 通过 |
| 8 并发池 / 12,000 行 6 格式导出 | 通过（72ms / 26–213ms） | 通过（34ms / 32–294ms） | — | — | — | — |

- 跨库与隔离复验：Oracle/OB-Oracle/DM8/嵌入式 H2 与未挂载 SMB/NFS 均返 `501`；H2-PG 协议参数查询与模糊筛选通过；SSH 隧道与 SFTP 测连通过；本地 `data/zql.db` 逐表扫描零业务文本、零明文凭据，审计哈希链 `Valid`。

### 4.3 HTTP API / RBAC / MCP 20 工具 / `zql` CLI 10 命令
- Round 3 全量实测 **34/34 通过（0 failed）**：端点发现（`0o600` + 端口回退 + `SIGTERM` 清理）、`AuthMode::Local` RBAC（`VIEWER`/`OPERATOR`/`ADMIN`/`RESTRICTED`）、PAT 禁访管理接口与跨连接取消/任务隔离、全路由 CSRF、MCP 强制 `Mcp-Session-Id` 校验与全 20 工具显式 `null` 契约 + 7 项配额 + 真实 1 分钟 TTL 到期、`zql` CLI 全 10 命令 + `--param` 零注入 + `--server` 凭据隔离 + `history.txt` `0o600` + 6 类退出码与 8 并发稳定性全部通过。

### 4.4 GPUI 桌面端实机视觉与宽窄屏回归
- UI 5-crate **52/52 单测通过**；独立静态重扫确认中文 `<11px` 字号归零、非 `theme.rs` 硬编码 `0xffffff` 归零、滚动容器缺 `min_h_0()` 归零、19/19 自绘浮层均补齐 `Esc`/`CloseModal`/`stop_propagation`。
- 真实 `zql-app` 桌面实机截屏 15 张并经独立验证员复审：浅/深双主题 `.primary()` 全部恢复 ZQL 品牌蓝（深色「▶ 执行 ⌘↵」高对比可读且原生标题栏暗色统一）、首开 `SQL 1` 无假橙点且顶栏 `Schema main` 同步、多连接超长 prod 徽章截断、不可达 `ErrorBanner` 与「重试」零重叠、管理抽屉单表单单主按钮与清晰数值标签、用户管理出现 `VIEWER`、失效连接幽灵标签清理且 `200px` 侧栏 CTA 零裁切；并通过 `ZQL_WINDOW_SIZE=1080x760` 首次实机验证 `<1200px` 窄屏浅/深双主题平滑回退至单行行内工具栏、无双工具栏与布局塌陷。

---

## 5. 后续跟进建议

1. **上游依赖评估（`BUG-26`）**：后续在依赖升级窗口评估 `tiberius` 或其 TLS 特性配置，确认能否在零外部原生 CMake 依赖前提下统一收敛至 `rustls + ring`。
2. **CI 自动化建设**：将本报告沉淀的回归测试集纳入 CI（见 [TODO.md](../../TODO.md)），并考虑在具备 Docker 的 CI Runner 中增加 PostgreSQL / MySQL / MariaDB / ClickHouse / SQL Server 定时真库集成流水线。
3. **GUI 键鼠交互补验**：在具备 macOS 辅助功能权限的交互宿主上，抽测一轮实时键鼠驱动的 `⌘K`/`⌘P`/`Esc` 焦点恢复、行内编辑并发冲突弹窗操作及图表 8 色 Canvas 实拍，补齐最后一块交互实机证据。
