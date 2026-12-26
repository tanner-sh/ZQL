# ZQL 最近七次提交的修复复核 · 2026-12-26

基线为 `main` 分支的 `0b75d6e` 至 `d89d477`。按用户提供的重评表逐项核对[原审查](2026-12-26-full-code-review.md)的 34 个编号，采用重评后的 9 项 P1、20 项 P2、5 项 P3。下文代码路径均以仓库根目录为准，行号指向 `d89d477`。本次只归档复核结果、[20 个补充对照用例](2026-12-26-fix-recheck.patch)并更新文档索引，未更改工作树的产品代码、现有测试或依赖。

## 发布判断

**建议暂缓发布涉及行编辑和迁移的版本。** 27 项在本次核验范围内未发现原故障，#04 的 SQLite 场景通过，另有 JDBC 异常分支待核。其余 6 个编号有可复现的遗漏或联动问题，其中 #07 原表格错位已修，问题出在迁移。按故障影响，建议将 #20、#22 从截图的 P2 提升到 P1，与 #05、#07 的迁移问题一起先处理。

| 优先处理 | 在 `0b75d6e` 上观察到的结果 | 在 `d89d477` 上观察到的结果 |
| --- | --- | --- |
| #20 并发修改后删除 | 返回冲突，原行保留 | 返回删除 1 行，修改后的行消失 |
| #20 两个不同类型的主键显示相同 | 删错行 | 仍删错行 |
| #22 迁移包改变 SQLite 存储类型和内容 | 值已改变，L3 报失败 | 值仍改变，L3 报通过 |
| #05 指定 `main` 迁移唯一索引 | 普通唯一索引缺失 | 普通索引恢复正常，特殊索引仍会丢失或改变约束范围 |
| #07 直接迁移生成列 | 任务和校验均失败 | 两者都成功，后续插入的行不再计算生成列 |

工作区的常规测试均通过。补充对照用例专门覆盖这些边界，当前版本有 13 个失败断言，分布在 6 个编号下。不能用断言数代替问题数，也不能把所有失败都归为本轮引入的回归。

## 需要继续处理的行为

### 1. #20　SQLite 删除可能命中错误的行或覆盖并发修改

位置见 [SQLite 值转换](../../crates/zql-engine/src/drivers/sqlite.rs#L209)、[主键定位](../../crates/zql-engine/src/data_edit.rs#L862-L885)和[原值比较](../../crates/zql-engine/src/data_edit.rs#L2695-L2755)。四个补充用例均通过浏览接口取得定位符和原值，再调用实际提交接口。

- **本轮回归**。SQLite 的 `BLOB` 列存入文本 `'0xABCD'`。浏览后将该值改为二进制 `X'ABCD'`，再用浏览时的原值删除。旧版返回 `DataEditConflict` 且行数为 1。新版返回 `Ok(1)` 且行数为 0。反过来，保留原文本不改，新版会误报冲突。列声明无法证明该行原值是二进制。
- **原有缺口**。表有 `id BLOB PRIMARY KEY` 和内容相同的普通列，同时放入文本键 `'0x1234'` 和二进制键 `X'1234'`。按主键升序选择第二行即二进制行删除，两个版本都返回删除 1 行，剩下的却是二进制行。驱动将二进制值转成显示字符串，主键条件直接绑定字符串，原值比较又跳过了主键列。
- **H2 实测**。本地 H2 2.3.232 删除未变化的非空 BLOB 行仍返回 `BadRequest`。新版的 [H2 比较表达式](../../crates/zql-engine/src/data_edit.rs#L2784-L2792) 使用 `HEXTORAW(?)`，实际报错为 `BINARY LARGE OBJECT` 与 `CHARACTER VARYING` 不可比较。其他驱动没有做同等实库验证。

建议让定位符与原值快照保留实际存储类型，并在条件中使用对应类型的参数。无法判定类型时应阻止写入并提示重新加载。把文本和字节两种条件用 `OR` 拼接仍可能命中错误记录。更新与删除共用比较函数，回归时应覆盖两条路径。

### 2. #22　迁移包改变原值，L3 仍报告通过

位置见 [迁移包编码](../../crates/zql-ops/src/migration/package.rs#L226-L235)、[二进制解码](../../crates/zql-ops/src/migration/package.rs#L295-L316)、[包内数据校验](../../crates/zql-ops/src/migration/mod.rs#L1868-L1875)和[目标行校验](../../crates/zql-ops/src/migration/mod.rs#L3604-L3628)。

将含文本 `'0xABCD'` 的 SQLite `BLOB` 列导出为迁移包，再导入新 SQLite 库。对源、目标执行 `SELECT typeof(payload), hex(payload) FROM items`，两版都得到下表的差异。

| 位置 | 存储类型 | 十六进制内容 | 结果 |
| --- | --- | --- | --- |
| 源库 | `text` | `307841424344` | 6 个文本字节 |
| 目标库 | `blob` | `ABCD` | 2 个二进制字节 |

原版导入显示 `COMPLETED / FAILED`，新版为 `COMPLETED / PASSED`。普通二进制跨表示形式的误报已消除，但导出时根据列类型和字符串前缀解码，包内数据已发生变化。L3 对比包和目标，只能证明目标符合包内记录。建议导出时保留单元格实际类型，导入时按类型写入。回归同时检查源库、包、目标库，覆盖空字节、空文本、NULL 和看起来像编码的文本。

### 3. #05　未进入建索引计划的约束仍会悄悄消失

位置见 [SQLite 索引元数据](../../crates/zql-engine/src/drivers/sqlite.rs#L339-L368)、[生成索引计划](../../crates/zql-ops/src/migration/mod.rs#L2695-L2719)和[执行建索引](../../crates/zql-ops/src/migration/mod.rs#L2249-L2286)。指定和省略 `main` 的普通唯一索引都已通过。执行阶段也能阻止唯一索引 DDL 失败后继续报完成。下列情况在生成 DDL 前已丢失语义，任务均为 `COMPLETED / PASSED`。

| 源唯一索引 | 目标库实际结果 | 影响 |
| --- | --- | --- |
| `primary_email ON items(code)` | 没有目标唯一索引 | 普通名称含 `primary` 时被当成主键索引 |
| `by_code ON items(lower(code))` | 没有目标唯一索引 | 表达式在 `index_info` 中没有普通列名，过滤后列集合为空 |
| `by_code ON items(code) WHERE id > 0` | 变成全表唯一索引，指定和省略 `main` 均复现 | 本来允许重复的行也被限制 |

建议按元数据的 `primary_key_backing` 区分主键，保留索引定义中的表达式与谓词。源库和目标库不支持等价转换时，评估阶段明确列出受影响的约束，在写入前中止或要求明确处理。行数据 L3 不能替代结构核验。

### 4. #07　表格已对齐，直接迁移仍把生成列变为普通列

[SQLite 元数据](../../crates/zql-engine/src/drivers/sqlite.rs#L486-L514) 已用 `table_xinfo` 区分生成列，原表格错位、主键定位和备份恢复的回归均通过。[迁移建表逻辑](../../crates/zql-ops/src/migration/mod.rs#L2606-L2661) 仍只拼接列名、类型和非空属性。

SQLite 表含 `calc INT GENERATED ALWAYS AS (id+10) VIRTUAL`。现有行迁移后校验通过，在目标再插入 `id=2` 的新行，`calc` 读回 NULL，预期为 12。建议同方言保留表达式并从写入列中排除生成列，无法保留时明确披露并阻止无提示降级。验收必须在迁移完成后插入或更新新数据。

### 5. #08　SQLite 同库直传仍会选错重名列

[分页包装](../../crates/zql-ops/src/data_transfer.rs#L210-L232) 解决了 #19 的双重 LIMIT。SQLite 在子查询中将第二个重名列自动改名，导致[匹配逻辑](../../crates/zql-ops/src/data_transfer.rs#L289-L330) 看不到原始冲突。

同库直传 `SELECT a AS id, b AS id FROM items`，源值为 1 和 2，目标只有 `id`。旧版写入 2，新版将第二列列为跳过的 `id:1` 并写入 1。两个版本都没有拒绝歧义。建议在包装前检查原查询的列标签，避免误判合法的带冒号列名。直传、暂存和跨库都应在写入前给出同样的错误。

### 6. #09　顶层大整数保真，嵌套 JSON 和数值列仍会丢精度

[JSON 转换](../../crates/zql-engine/src/import.rs#L615-L649) 已把超出有符号整数范围的顶层整数字面量保留为十进制文本。原来写入 TEXT 的用例通过。以下两项在两个版本均复现。

- 数值 `18446744073709551615` 写入 SQLite 非主键 INTEGER 列。新版生成的文本字面量是准确的，但 SQLite 按列亲和性转成 `real`，转回文本为 `1.84467440737096e+19`。建议对无法精确容纳的目标类型提前拒绝，并保证不落库。
- 写入 TEXT 的嵌套对象 `{"big":18446744073709551615123}` 被重新解析，读回 `{"big":1.8446744073709552e+22}`。建议复用已验证的原始 JSON 片段或使用能保留精确数值的序列化路径。

### 7. #04　SQLite 恢复通过，JDBC 索引异常仍可能被忽略

SQLite 逻辑备份恢复保留了独立唯一索引，包含表达式和部分条件的复合场景也通过。本地 H2 的 DDL 能看到独立唯一索引。另有一项**静态风险**。JDBC 通用分支在[列举索引失败](../../agents/jdbc-agent/src/main/java/dev/zql/agent/JdbcSessionManager.java#L1068-L1109)后仍返回表 DDL。Oracle 元数据路径在[查询失败](../../agents/jdbc-agent/src/main/java/dev/zql/agent/JdbcSessionManager.java#L1678-L1688)时返回空列表，个别索引 DDL 为空也会直接跳过。这可能把“无法读取”误判为“没有索引”。建议记录可见的不完整状态，并用受限元数据权限的隔离库回归。未连接 Oracle、达梦进行实测。

## 34 项逐项核对

“通过”限定在本行列出的验证范围。“待核”表示有未经过实库核验的错误分支。“部分”表示已修复典型场景但仍有可复现的缺口。“联动”指原入口已修复，受同一项改动影响的另一条路径仍有问题。

| 编号 | 重评级别 | 结论 | 本次核验 |
| ---: | :---: | :---: | --- |
| 01 | P1 | 通过 | 直传及暂存先登记任务。补测占住源连接，在等待期间换目标，任务报错，旧、新两个目标都为 0 行。 |
| 02 | P1 | 通过 | 带显式提交的脚本在写入和覆盖删表前被拒绝。复核回滚失败处理和 H2 隐式 DDL 声明。隐式提交方言的 DDL 仍不能保证整体回滚。 |
| 03 | P1 | 通过 | 任务天数优先于旧文件及全局环境变量。手动及执行后清理走统一解析，覆盖任务周期较长和较短两种情况。 |
| 04 | P1 | 待核 | SQLite 恢复唯一索引及带条件的表达式索引通过。H2 独立索引 DDL 通过。JDBC 元数据异常可能被忽略。 |
| 05 | P1 | 部分 | 显式指定模式名时能正确创建普通唯一索引，建唯一索引失败也会阻止任务报完成。特殊名称、表达式和部分索引的谓词仍可能导致约束变化。 |
| 06 | P2 | 通过 | 本地模拟生产标记，连接改名、URL 重定向、环境变化均使旧确认失效。 |
| 07 | P1 | 联动 | 生成列位于主键前的展示、定位符和备份恢复通过。直接迁移丢生成表达式。 |
| 08 | P2 | 部分 | 跨库直传和暂存能拒绝重复目标映射。同库直传仍可能跳过第二个同名源列后写库。 |
| 09 | P2 | 部分 | 超大整数作为顶层字段写入 TEXT 保真。SQLite INTEGER 和嵌套 JSON 仍可能近似化。 |
| 10 | P2 | 通过 | Excel 1900、1904 日期系统、纯时间与闰日边界测试通过。 |
| 11 | P1 | 通过 | 模拟提交受阻期间取消，SQL 文件、HTTP 文件及后台脚本终态与真实提交结果一致。审计回归通过。 |
| 12 | P1 | 通过 | 选中行及已加载结果均接入可取消写入。重命名前取消只清理临时文件，覆盖导出保留旧版或完整新版。未手动点击桌面取消。 |
| 13 | P1 | 通过 | 64 MiB 单格边界、列数和高压缩率分片测试通过。超出单格 1 字节时报错，成品文件和记录都不存在。写端按 480 MiB 解压体积滚动，读端上限 512 MiB。 |
| 14 | P2 | 通过 | 回环 MCP 正向、反向、末页裁剪及不足一行的配额场景通过。下一页按实际已返回行推进。 |
| 15 | P3 | 通过 | 首行限制和中文、表情符号按字符计数的回环用例通过。 |
| 16 | P2 | 通过 | 7,000 行无匹配列，直传与暂存均在 2 秒测试限时内报错，未遗留暂存文件或挂起任务。 |
| 17 | P2 | 通过 | SQLite 到本地 JDBC H2 实测通过。直接与暂存 SQL 使用目标列的拼写。Oracle、达梦未实测。 |
| 18 | P2 | 通过 | SQLite 导入和传输 SKIP 两条路径均按实际写入计数。受影响行数不可靠的驱动仍应检查精确性标志。 |
| 19 | P2 | 通过 | SQLite 同库已有 LIMIT、OFFSET 及多页读取用例通过。包装引起的标签变化计入 #08。 |
| 20 | P2 | 部分 | 普通 SQLite BLOB 删除通过。混合类型会误删、误报冲突，H2 BLOB 删除仍失败。建议升 P1。 |
| 21 | P2 | 通过 | 异构主键不会生成相互冲突的增删脚本，文本前导零回归通过。 |
| 22 | P2 | 部分 | 真正的二进制、空字节、NULL 及普通文本列回归通过。BLOB 列内文本被改写后仍通过 L3，建议升 P1。 |
| 23 | P2 | 通过 | 省略选项、空对象、只传部分字段时，建索引默认值保持一致。 |
| 24 | P2 | 通过 | STOP 等执行模式区分失败和未执行，回环接口检查任务与命令的统计。 |
| 25 | P2 | 通过 | 取消等待连接的操作后等待数归零。没有连接真实 SSH 跳板机验证回收。 |
| 26 | P3 | 通过 | 以历史 ID 翻页扫描，覆盖超过 1,000 条记录并核对保留条数。 |
| 27 | P2 | 通过 | 删除失败可重试时保留历史，已不存在时可清理。验证使用隔离故障场景，未接真实远端存储。 |
| 28 | P3 | 通过 | 定时查询和 SQL 文件在三种语言下的审计明细一致，链校验通过。另核对备份和例程的明细生成代码。 |
| 29 | P2 | 通过 | 普通和流式 XML 输出均测试中文列名、名称碰撞和非法控制字符。 |
| 30 | P2 | 通过 | 模拟 ClickHouse 与备份驱动确认分页。实测本地 H2 向 SQLite 暂存和直传有序 LIMIT/OFFSET 查询，2,001 行主键范围正确。未测真实 ClickHouse 峰值内存。 |
| 31 | P2 | 通过 | WebKit 加载当前页面，模拟同连接和跨连接响应倒序、切换清空、失败清空、`truncated` 和 `hasMore` 提示。未连接正式服务。 |
| 32 | P2 | 通过 | 默认环境及同时指定两份 JAR 的工作区测试均通过。配置完整时单独确认 JDBC 用例实际运行。仅指定 H2 时两项运维测试打印跳过。 |
| 33 | P3 | 通过 | `cargo fmt --all -- --check` 通过。另有独立的局部 Clippy 失败，见下文。 |
| 34 | P3 | 通过 | 构建指南、根规范、TODO 和 ADR-0001 已记录本地补丁。当前平台普通和构建依赖树未匹配 `aws-lc-rs`、`aws-lc-sys`、`cmake` 或 `openssl-sys`。 |

## 提交对应关系

| 提交 | 复核重点 |
| --- | --- |
| `5f15909` | 导入导出、表格、SQLite 元数据、BLOB 原值比较 |
| `78a5cfe` | 传输、迁移、数据对比、包大小、分页 |
| `e304ca4` | 备份、恢复、清理、任务确认、事务终态、连接池和审计 |
| `facc241` | HTTP、MCP、脚本统计、Web、JDBC 及测试隔离、构建说明 |
| `29797e4` | 生成列与备份、传输的联动和测试调整 |
| `ad5de76` | H2 隐式提交 DDL 与恢复预检 |
| `d89d477` | 工作区 Rust 格式归一 |

以上是按变更内容划分的复核重点。前后对照在两个端点执行，没有逐个签出中间提交定位每个问题首次出现的提交。

## 验证记录

环境为 macOS arm64、Rust 1.100.1、SQLite 和本地 JDBC H2 2.3.232。使用临时数据目录与随机测试密钥。没有使用用户的真实数据库或生产连接。

| 命令或实验 | 结果 |
| --- | --- |
| `git diff --check 0b75d6e..d89d477`、`cargo fmt --all -- --check` | 通过 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 当前工作树、独立提交副本以及应用补充用例的独立副本均通过 |
| `cargo clippy --locked --offline -p zql-server --test server_infra_fixes -- -D warnings` | **失败，退出码 101**。未添加补充测试的提交副本在 [backup.rs 第 1191 行](../../crates/zql-ops/src/backup.rs#L1191-L1197) 触发 `clippy::while_let_loop`。单独指定 `--test recheck_extra` 也在同一处失败。两种检查范围结果不同，未禁用规则。 |
| `cargo test --workspace --locked --no-fail-fast` | 默认环境、显式指定 JDBC Agent 与 H2 两份 JAR 各运行一次。每次均为 930 通过、0 失败、7 忽略。两轮不相加。 |
| `cargo test --locked --offline -p zql-ops --test ops_integration jdbc_h2 -- --nocapture --test-threads=1` | 配齐 JAR 后 2 项实际执行并通过。只指定 H2 JAR 时，2 项打印 `SKIPPED` 后提前返回，Rust 汇总仍计入通过。 |
| `cargo test --locked --offline -p zql-engine --test jdbc_agent_h2_integration -- --nocapture --test-threads=1` | 配齐 JAR 后，真实 H2 端到端及缺驱动诊断两项均执行并通过 |
| 在 `agents/jdbc-agent` 运行 `sh build.sh && mvn -o test` | 构建通过，16 项通过，0 失败、0 跳过 |
| `cargo tree --workspace --locked -e normal,build` | 核对 #34 的本机依赖树 |
| `ZQL_QUIT_AFTER_MS=2500 cargo run --locked --offline -p zql-app` | 隔离启动和退出通过，退出后无残留 `cli-endpoint.json`。调试链接器提示 `__eh_frame` 过大，未阻止启动。 |
| 本机 WebKit 独立页面实验 | 用内存页面替代自动登录引导，模拟请求完成顺序和失败，实际执行页面的查询函数并检查 DOM。六项断言通过，未进行真实服务端浏览器端到端验收。 |

仓库显式忽略的 7 项为真实 SMB、NFS 各 1 项和 5 项发行版性能基准。没有执行其他外部数据库实库、网络存储、SSH、完整 GPUI 交互与视觉矩阵、发行打包或性能压测。没有把模拟客户端、生成 SQL、桌面启动或 SQLite 结果算作这些环境的验收。

### 原审查补丁

在 `d89d477` 的独立副本应用[原 28 个用例](2026-12-26-regressions.patch)，使用 `ZQL_BACKUP_RETENTION_DAYS=7` 和两份本地 JAR，运行 `cargo test --offline --locked -p zql-core -p zql-server --test review_20261226 --no-fail-fast -- --test-threads=1`。26 项通过，2 项失败，退出码 101。原断言和测试内容均未修改。

- #01 的原用例断言等待期间尚无活动任务。新版提前登记，测试在换目标前就停止。补充用例要求先看到任务，再切换目标并分别核对两个库的行数。
- #13 的原用例要求超限单格导出成功，才会继续读取。新版在导出时返回带表、列和大小限制的错误。补充用例检查了错误码、列名、上限、成品目录与记录。

### 补充用例复跑

[补充补丁](2026-12-26-fix-recheck.patch)只增加 `crates/zql-server/tests/recheck_extra.rs`。两端源码使用逐字节相同的用例。`0b75d6e` 为 4 通过、16 失败，`d89d477` 为 7 通过、13 失败，均返回 101。最终补丁通过 `git apply --check --whitespace=error` 和新增文件的 `rustfmt --edition 2024 --check`，在干净的 `d89d477` 副本再次应用后复现同一组失败。

| 当前失败编号 | 用例数 | 对照场景 |
| --- | ---: | --- |
| #05 | 4 | 名称含 primary、表达式、部分索引显式与默认模式 |
| #07 | 1 | 迁移后新行的生成列 |
| #08 | 1 | SQLite 同库重名列 |
| #09 | 2 | INTEGER 目标、嵌套对象 |
| #20 | 4 | 文本未改、并发换类型、主键类型冲突、H2 BLOB |
| #22 | 1 | 迁移包源、目标存储类型和字节 |
| 合计 | 13 | 另有 7 项通过，分别为 #01、#04 两项、#05 两个普通索引对照、#13 和 #30 |

在仓库根目录运行下列命令。需要本地已有 Cargo 依赖缓存、Java 17 或更高版本、可构建 JDBC Agent 的本地环境，并将 `ZQL_TEST_H2_JAR` 设置为本机 H2 2.3.232 驱动文件的完整路径。如要重跑旧版，将 `revision` 改为 `0b75d6e`。脚本只在独立副本应用测试补丁，保留测试退出码。

```sh
(
  set -eu
  revision=d89d477
  test -f "$ZQL_TEST_H2_JAR"
  review_dir="$(mktemp -d)"
  trap 'rm -rf -- "$review_dir"' EXIT
  mkdir -p "$review_dir/source" "$review_dir/home"
  git archive --format=tar -o "$review_dir/source.tar" "$revision"
  tar -xf "$review_dir/source.tar" -C "$review_dir/source"
  git -C "$review_dir/source" apply --whitespace=error "$PWD/docs/reviews/2026-12-26-fix-recheck.patch"
  export ZQL_HOME="$review_dir/home"
  export ZQL_MASTER_KEY="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"
  export ZQL_PORT=0
  export CARGO_TARGET_DIR="$review_dir/target"
  cd "$review_dir/source"
  sh agents/jdbc-agent/build.sh
  export ZQL_JDBC_AGENT_JAR="$PWD/agents/jdbc-agent/target/zql-jdbc-agent.jar"
  test -f "$ZQL_JDBC_AGENT_JAR"
  cargo test --offline --locked -p zql-server --test recheck_extra -- --test-threads=1 --nocapture
)
```

复跑时应核对失败行与实际值。缺少本地驱动、构建中断或等待超时不能直接记为同一故障。
