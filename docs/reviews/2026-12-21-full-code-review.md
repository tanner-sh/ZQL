# ZQL 全仓代码审查 · 2026-12-21

基线为 `main` 的 `2ba0cf37dbc42b02812ab12e2e7e09f045cad93f`。本轮在本地分支 `review/full-20261221` 审查 12 个工作区 crate、独立代理及安装脚本。按数据流抽查高风险路径，未逐行覆盖所有文件。本文保留修复前的发现与行号。后续处理、回归证据及验证边界见[逐项修复记录](2026-12-21-review-fixes.md)。

**建议先阻断四条可能误删数据或写错目标的路径，再处理备份可靠性和事务隔离。** 常规测试与严格 Clippy 均通过，但隔离实测证明迁移、恢复、备份和脚本的成功状态有时与落库结果相反。验收应同时检查原库、目标库和实际产物。

| 优先级 | 数量 | 处理建议 |
| --- | ---: | --- |
| P0 | 4 | 直接造成数据丢失或目标错误，建议作为发布阻断项 |
| P1 | 14 | 涉及数据完整性、安全门禁、事务或未保存工作，建议在相关功能继续交付前修复 |
| P2 | 14 | 涉及结果准确性、可用性及特定环境下的行为，建议分模块补回归 |

**修复前的使用建议**　避免对可能指向同一对象的连接做覆盖迁移。恢复先选空库并独立核对表名和数据。覆盖导入配置后先重启并用只读查询核对目标。对关键写入使用明确限定的表名。另存最近一次已实际恢复验证的备份，避免受自动清理影响。

“实测”表示在临时环境通过当前代码得到记录中的结果。“静态”表示核对过调用链，尚未完整运行该场景。“部分实测”明确列出实测到哪一层。源码链接与行号均对应上述基线。

## P0 · 四项发布风险

### 01 同源迁移先清空源表，随后校验空表通过

**SQLite 实测。** 临时库只有一张含 1 行的表。源和目标使用同一个连接，两个 Schema 与表清单都留空，选择“清空重写”和 L3 全量校验。结果为 `COMPLETED`、`PASSED`、迁移 0 行，原表实查也为 0 行。

[迁移向导](../../crates/zql-ui-mgmt/src/migration_panel.rs#L119)默认将两端设为当前连接。默认冲突策略是失败，用户改选清空或重建后，[桌面执行](../../crates/zql-ui-mgmt/src/migration_panel.rs#L315)和[直迁接口](../../crates/zql-server/src/api.rs#L1004)均直达服务。[迁移准备](../../crates/zql-ops/src/migration/mod.rs#L571)在[读源数据](../../crates/zql-ops/src/migration/mod.rs#L2192)前[清空或重建目标](../../crates/zql-ops/src/migration/mod.rs#L1849)。[计划接口的检查](../../crates/zql-server/src/api/migration.rs#L139)未覆盖这些入口。

**修复与验收**　在服务层解析两端实际数据库、默认命名空间和映射后表名，在任何目标变更前拒绝与源对象重叠的计划。重试也要检查。覆盖同一连接、两个配置指向同一文件、空 Schema 与显式默认 Schema，并验证原始行完整。同库不同表的合法场景应保留。

### 02 覆盖恢复会删除名称仅为前缀的另一张表

**SQLite 实测。** 目标已有一行的 `orders` 表，上传内容仅为 `CREATE TABLE "orders archive" (id INTEGER);`。选择 `OVERWRITE` 后任务返回 `SUCCESS`，查询系统目录只剩 `orders archive`，原表消失。

[提取表名](../../crates/zql-ops/src/restore.rs#L1142)先按空白和左括号切分，再去掉引号，误把目标识别为 `orders`。[预删除阶段](../../crates/zql-ops/src/restore.rs#L899)据此删表，之后执行的却是完整原文。

**修复与验收**　用方言解析器保留带引号的限定标识符，预检和执行共享解析结果。无法可靠解析时拒绝自动删除。覆盖空格、点号、转义引号、同名跨 Schema，逐个核对非目标表及其内容未变。

### 03 覆盖导入连接归档后仍访问旧库

**SQLite 实测。** 预先导出指向 B 的配置，再把同名连接改指 A 并查询预热。覆盖导入归档后，配置项的 URL 已指向 B，普通查询仍返回 A 独有的表。实验只读取表目录，普通写入共用相同借用路径。

[归档导入](../../crates/zql-ops/src/lib.rs#L532)直接调用 [Store 覆盖原记录](../../crates/zql-store/src/connections.rs#L927)，保留连接 ID。与[常规修改](../../crates/zql-engine/src/lib.rs#L241)不同，未逐出连接池和元数据。[按 ID 取池](../../crates/zql-engine/src/pool.rs#L287)仍会命中旧配置，即使重开物理会话也可能复用旧参数。

**修复与验收**　归档事务提交后统一失效受影响的连接池、元数据和关系缓存，借用时校验配置版本。验证桌面、HTTP 两种覆盖入口的下一次查询与独立会话只见 B，失败导入不影响 A。

### 04 切换 Schema 失败后继续在默认 Schema 写入

**嵌入式 H2 经 JDBC 实测。** 在默认 `PUBLIC` 建表，再指定一个不存在的 Schema 执行未限定表名的插入。接口返回影响 1 行，`PUBLIC` 的表实际新增 1 行。

[JDBC 代理](../../agents/jdbc-agent/src/main/java/dev/zql/agent/JdbcSessionManager.java#L1857)忽略两次切换异常。[普通 SQL](../../crates/zql-engine/src/sql.rs#L605)、[脚本](../../crates/zql-engine/src/sql.rs#L787)、[开启手动事务](../../crates/zql-engine/src/sql.rs#L1262)也丢弃驱动切换错误。[MySQL 驱动](../../crates/zql-engine/src/drivers/mysql.rs#L565)会返回切换失败，但调用方仍继续。后者仅静态核对。

**修复与验收**　显式选择的命名空间必须在操作前成功生效，切换失败应终止，归还前恢复失败应丢弃会话。用同名表验证切换成功、目标不存在和无权切换，后两种情况下默认表必须保持原样。

## P1 · 备份、恢复与迁移

### 05 失败备份挤掉唯一成功的副本

**SQLite 实测。** 按表备份，保留 1 份。首次成功后让下一次运行找不到测试表，第二次返回 `FAILED`。第一份文件和历史记录均已消失。[任务结束](../../crates/zql-ops/src/backup.rs#L288)无论成功与否都会清理，[倒序历史](../../crates/zql-store/src/ops_repo.rs#L799)中[除运行和排队外都计入保留份数](../../crates/zql-ops/src/backup.rs#L755)。

只用可恢复的成功产物计算保留份数，失败与取消历史独立清理。连续失败、取消和上传失败后，仍应能下载并恢复上一次有效副本。

### 06 本地备份目标与暂存目录相同会删除刚完成的文件

**SQLite 与 LOCAL 实测。** 将本地存储设为隔离环境的默认备份目录，任务显示 `SUCCESS / UPLOADED`，返回路径却已不存在。[上传](../../crates/zql-ops/src/storage.rs#L138)将临时文件改名覆盖源路径，[成功清理](../../crates/zql-ops/src/backup.rs#L262)随后删除同一路径。

在首次上传及[重试](../../crates/zql-ops/src/backup.rs#L672)前识别同一文件和目录别名。同址时直接保留已完成的产物，或提前拒绝配置。验收要实际打开并校验文件。

### 07 SQLite 二进制数据在逻辑备份恢复后变成文本

**SQLite 实测。** 源行的 `typeof` 和 `hex` 为 `blob / 00FF`，恢复成功后为 `text / 307830306666`。驱动[把 BLOB 转成十六进制显示字符串](../../crates/zql-engine/src/drivers/sqlite.rs#L138)，[逻辑备份](../../crates/zql-ops/src/backup.rs#L409)按[普通文本字面量](../../crates/zql-dialects/src/traits.rs#L184)写入。

保留值的二进制类型，使用对应方言的二进制字面量。回归应同时包含空 BLOB、含零字节和非 UTF-8 的值、形如 `0x00ff` 的真实文本，逐项比较存储类型和原始字节。

### 08 JDBC 大字段只保存预览，逻辑备份仍标成功

**嵌入式 H2 经 JDBC 实测。** 合成 CLOB 在库内长度为 262145，驱动读出 262144，逻辑备份文件内也只有 262144 个连续原字符，任务返回 `SUCCESS`。[解码器](../../agents/jdbc-agent/src/main/java/dev/zql/agent/JdbcSessionManager.java#L1727)对 CLOB 限长，对超过 65536 字节的 BLOB 拼接预览说明。[备份](../../crates/zql-ops/src/backup.rs#L396)和[迁移打包](../../crates/zql-ops/src/migration/mod.rs#L878)都复用该结果。BLOB 和迁移分支仅静态核对。

区分预览与完整读取。可恢复产物应流式保留原值，不能完整获取时明确失败。对两个阈值分别测试前一位、等于及超一位，并比较还原后的长度和内容。

### 09 某表读取失败后仍发布不完整的迁移包

**静态。** [导出循环](../../crates/zql-ops/src/migration/mod.rs#L901)在读取出错后仍调用表流的 `finish`，将该项标为失败。只要没有取消，就会[封包、上传并登记](../../crates/zql-ops/src/migration/mod.rs#L924)。[表清单](../../crates/zql-ops/src/migration/package.rs#L915)只有已读部分，后续导入可能把残缺数据当成完整来源。

模拟第二页读取失败，确认失败作业不会发布普通可导入产物。若保留诊断文件，需要显式记录不完整状态并阻止其覆盖目标表。

### 10 原生 MySQL 追加恢复仍把完整 DDL 交给客户端

**静态。** [预检](../../crates/zql-ops/src/restore.rs#L328)提示追加会跳过建表语句。[原生执行](../../crates/zql-ops/src/restore.rs#L696)仅添加 `--force`，直接把原文件接到标准输入。文件中的删表、重建语句未经过[流式恢复的过滤](../../crates/zql-ops/src/restore.rs#L948)。

在接入原生工具前落实相同语句策略，无法保证时拒绝追加模式。用记录输入的模拟客户端检查含 DDL 的文件，再用隔离 MySQL 验证原行未丢失。

## P1 · SQL 执行与桌面编辑

### 11 托管脚本已提交数据却报告已回滚

**SQLite 实测。** 空表上使用整段事务，文件结束动作选回滚。脚本先插入一行，再显式提交。响应为 `SUCCESS / ROLLED_BACK`，重新查询仍有 1 行。[脚本执行器](../../crates/zql-engine/src/sql.rs#L791)允许脚本改变托管事务边界，[结束时](../../crates/zql-engine/src/sql.rs#L869)忽略回滚错误。[大文件](../../crates/zql-ops/src/sql_file.rs#L907)和[后台脚本](../../crates/zql-server/src/api.rs#L2433)也有同样的错误处理，后两条为静态证据。

托管模式执行前拒绝冲突的事务边界，区分保存点操作。只有数据库确认回滚后才能记录已回滚。对三条入口同时检查终态和独立会话读到的行数。

### 12 普通执行通道把未结束的事务放回公共连接池

**SQLite 实测。** 使用同一连接、清空旧池后，调用方 A 通过普通单句执行开启事务，B 插入一行并收到成功，A 再回滚。回滚后查询行数与 B 插入前相同。加入额外查询后还观察到回滚落在另一个会话，SQLite 报没有活动事务。

[单句执行](../../crates/zql-engine/src/sql.rs#L604)使用借用会话，事务控制语句也走普通更新分支。[归还逻辑](../../crates/zql-engine/src/pool.rs#L165)未检查事务状态。[CLI 的拦截](../../crates/zql-cli/src/commands/sql.rs#L208)未覆盖[桌面](../../crates/zql-ui-sql/src/workspace.rs#L590)和[HTTP](../../crates/zql-server/src/api.rs#L1684)。

在引擎普通池化入口拒绝直接改变事务边界的语句，或转入绑定所有者的专用会话。用两个调用方和不同池大小验证一个调用方无法回滚另一个已成功的操作。

### 13 活动事务未响应连接变为只读

**SQLite 实测。** 在可写连接开启手动事务，再通过引擎将同一个连接改为只读。旧事务中的插入仍返回 `SUCCESS`，提交后行数增加 1。[开始事务](../../crates/zql-engine/src/sql.rs#L1235)会检查只读和生产环境。[执行时](../../crates/zql-engine/src/sql.rs#L1362)虽重读配置，却只复核无条件变更。[修改连接](../../crates/zql-engine/src/lib.rs#L241)也不会处理专用事务会话。

事务应绑定配置版本。配置、目标或权限变化后拒绝继续写入，保留清晰的回滚路径。覆盖可写转只读、开发转生产、改目标和删除连接等场景。

### 14 初始化 SQL 未纳入统一门禁

**静态。** [连接配置](../../crates/zql-store/src/connections.rs#L313)保存初始化 SQL，[建连参数](../../crates/zql-engine/src/pool.rs#L438)原样传递，[每次打开物理会话](../../crates/zql-engine/src/drivers/mod.rs#L555)拆分后直接执行。普通查询的检查只覆盖请求 SQL，无法约束这批额外语句。把已有连接改为只读后，原有写入型初始化语句仍会在重新建连时触发。

应明确允许自动执行的会话设置范围，其余语句按实际配置和 `ExecutionGuard` 策略处理。验证只读和生产连接首次借用、重连与专用会话均不产生未经确认的数据变更，同时保持现有会话设置可用。

### 15 大文件执行丢失当前 SQL 标签选择的 Schema

**静态。** [文件抽屉](../../crates/zql-ui-sql/src/drawers.rs#L1003)提交时包含 `schema_name`，[桌面组装请求](../../crates/zql-app/src/workbench.rs#L583)时丢弃。[运维请求](../../crates/zql-ops/src/sql_file.rs#L24)没有对应字段，[独立会话](../../crates/zql-ops/src/sql_file.rs#L783)使用连接默认值。这与第 04 项不同，即使目标 Schema 存在也可能写错位置。

透传并显示有效命名空间，执行前校验激活结果。用默认 A、标签 B、两侧同名表的场景核对大文件和编辑器执行均只修改 B。

### 16 翻页或关闭表标签会丢失未提交编辑

**静态。** [下一页](../../crates/zql-ui-table/src/table_workspace.rs#L2537)直接发起加载，[加载成功](../../crates/zql-ui-table/src/table_workspace.rs#L642)后[清空增删改及撤销记录](../../crates/zql-ui-table/src/editable_table.rs#L122)。[关闭标签](../../crates/zql-app/src/workbench.rs#L494)只检查 SQL 事务和运行状态，未使用[退出保护](../../crates/zql-app/src/workbench.rs#L218)已有的脏标记。

翻页、排序、刷新、关闭单个或多个标签前统一询问是否提交或放弃。选择取消时保留当前页、筛选条件、暂存和撤销记录。用新增、修改、删除三种操作分别验收。

### 17 点击取消后，事务语句、分页和执行计划仍可能继续

**静态。** [工作区生成执行编号](../../crates/zql-ui-sql/src/workspace.rs#L523)，[事务分支](../../crates/zql-ui-sql/src/workspace.rs#L561)没有传入该编号，引擎[改用事务 ID 注册](../../crates/zql-engine/src/sql.rs#L1386)。[分页](../../crates/zql-ui-sql/src/workspace.rs#L899)和[执行计划](../../crates/zql-ui-sql/src/workspace.rs#L799)也未绑定前端可取消的编号。[取消操作](../../crates/zql-ui-sql/src/workspace.rs#L980)忽略结果，立即清除运行状态。旧请求稍后仍可更新视图。

各入口使用同一执行编号，收到终态前维持取消中状态，忽略过期回调。延迟驱动测试应同时检查后台任务终止、事务不能提前提交和新结果不被旧回调覆盖。

### 18 导出已截断，多个入口仍把产物当成完整结果

**引擎实测，消费端静态。** 以 100001 行 SQLite 查询导出 CSV，请求上限 100000，实际得到 100000 行且[引擎返回](../../crates/zql-engine/src/data_edit.rs#L827) `truncated=true`。[桌面完整导出](../../crates/zql-ui-sql/src/export_modal.rs#L195)仍提示完整导出完成，[定时导出](../../crates/zql-ops/src/scheduled_query.rs#L185)仍记成功并清理旧文件，[MCP 导出](../../crates/zql-server/src/mcp.rs#L1075)只返回行数和文件内容，未说明是否还有数据。

完整导出应分批读取或明确失败。限量导出需显式传递截断状态与上限，更新 MCP 工具结构。定时任务不应让截断文件替换最后完整结果。分别以恰好达到上限和多一行测试。

## P2 · 客户端、连接池与驱动

### 19 CLI 默认分页每两页重叠 100 行

**CLI 与本机 HTTP 实测。** 按连续主键排序，只传 `--page 0` 和 `--page 1`，未传页大小。两页分别为 1–200 和 101–300。[CLI](../../crates/zql-cli/src/commands/sql.rs#L183)按 100 计算偏移，[服务端](../../crates/zql-server/src/api.rs#L1620)按 200 取数。建议仅传页码由服务端统一计算，回归要验证默认与显式页大小下相邻页无重叠、无缺行。

### 20 CLI 等待脚本完成时把部分失败作为成功退出

**CLI 与本机 HTTP 实测。** 提交三条查询，中间一条引用不存在的表。使用 `--on-error continue --wait`，结果为 `PARTIAL_SUCCESS`、`failedCount=1`，进程退出码却是 0。[服务端终态](../../crates/zql-server/src/api.rs#L2444)在[提交等待](../../crates/zql-cli/src/commands/sql.rs#L597)和[状态等待](../../crates/zql-cli/src/commands/sql.rs#L526)中都未纳入失败判断。建议等待模式对部分失败返回非零并保留结构化明细，防止自动化脚本误判。

### 21 单连接池中的逻辑备份会等待自己释放连接

**SQLite 实测。** 池上限设为 1，仅备份一张表，无其他并发请求。约 10 秒后任务报连接池已满。[备份](../../crates/zql-ops/src/backup.rs#L371)持有数据会话，又为[读取 DDL](../../crates/zql-engine/src/metadata.rs#L353)向同一池借用，耗尽[等待时限](../../crates/zql-engine/src/pool.rs#L222)。建议复用已借会话或分阶段获取资源。回归时单连接应能完成备份，并核查第 05 项的失败清理不会扩大损失。

### 22 SSH 断开后的建池路径可能自锁

**锁语义实测，SSH 路径静态。** [池查找](../../crates/zql-engine/src/pool.rs#L288)在 `if let` 命中分支持有临时读锁，[隧道失效](../../crates/zql-engine/src/ssh.rs#L63)时又等待同一把写锁。用相同结构的 Tokio 读写锁验证，进入分支后 `try_write` 仍失败。[借用超时](../../crates/zql-engine/src/pool.rs#L220)在该步骤之后才开始。

先在独立作用域克隆池条目并释放读锁，再按对象身份检查和移除。模拟失效隧道，限时验证重建能结束且其他连接仍可借用。

### 23 查询结果标记可编辑，但所有列均不可编辑

**SQLite 引擎实测，界面静态。** 对带主键的简单单表查询，结果 `editable=true`、行定位符存在，但两列的 `editable` 均为 `false`。[驱动初值](../../crates/zql-engine/src/drivers/sqlite.rs#L375)没有被[结果解析](../../crates/zql-engine/src/sql.rs#L690)更新，[网格](../../crates/zql-ui-sql/src/result_grid.rs#L300)要求两层标志都为真。应根据真实投影来源设置可编辑列，不能只用别名推断。回归验证普通列可改，计算列、主键别名和不确定来源仍受限。

### 24 驱动热重载可能终止正在打开的 JDBC 会话

**静态。** [进程池](../../crates/zql-engine/src/drivers/agent.rs#L359)在 JAR 指纹变化且活跃会话数为零时关闭旧进程。但[新会话](../../crates/zql-engine/src/drivers/agent.rs#L759)要等 `session.open` 返回并解析后才加计数。首次打开期间恰好装入新 JAR 并发起第二次连接，可能终止第一条请求。应在锁内预留会话，失败和取消时自动释放。用延迟打开的模拟代理验证安装与连接并发。

### 25 默认安装的诊断代理会抢占可执行的 JDBC 路由

**静态。** [安装脚本](../../agents/install_agents.sh#L77)通常构建并安装未启用 OCI、DPI 的二进制。[Oracle](../../agents/native-agent/src/oracle_backend.rs#L126)与[达梦](../../agents/native-agent/src/dm_backend.rs#L115)在这种构建下只能返回诊断。[自动路由](../../crates/zql-engine/src/drivers/registry.rs#L497)按二进制是否存在优先选择它们。应探测实际执行能力，或将仅诊断代理排除在默认安装之外。验证默认安装和 JDBC 已就绪同时出现时的自动选择，不改变显式选择原生代理的语义。

### 26 Windows 单实例保护会把活跃实例当成已退出

**静态。** [非 Unix 分支](../../crates/zql-app/src/runtime.rs#L191)固定返回进程不存在，[锁获取](../../crates/zql-app/src/runtime.rs#L93)随即移除旧锁。第二个实例可能进入[中断任务回收](../../crates/zql-app/src/runtime.rs#L231)并启动重复调度。建议用系统级进程持有的文件锁。Windows 上用同一隔离目录打开两个实例，第二个必须被拒绝，首实例异常退出后应可重新启动。

## P2 · 桌面状态与运维契约

### 27 主面板生产告警可能与当前执行目标不一致

**静态。** 打开生产连接 A 的 SQL 标签，再从侧栏选择测试连接 B。[全局连接状态](../../crates/zql-ui-shell/src/state.rs#L748)变为 B，[有标签时不切换当前页](../../crates/zql-app/src/workbench.rs#L1001)。[主面板描边](../../crates/zql-app/src/workbench.rs#L1609)和[状态栏](../../crates/zql-ui-shell/src/status_bar.rs#L72)读取 B，[SQL 工作区](../../crates/zql-ui-sql/src/workspace.rs#L537)仍向 A 提交。核心生产确认仍在。建议执行区域始终按活动标签显示环境、只读和 Schema，侧栏可独立浏览。切换顺序反过来也应一致。

### 28 迁移校验还在运行，后台任务已结束

**静态。** [直迁](../../crates/zql-ops/src/migration/mod.rs#L664)和[迁移包导入](../../crates/zql-ops/src/migration/mod.rs#L1230)先结束协调器守卫，再进入 `VERIFY`。[写校验报告](../../crates/zql-ops/src/migration/mod.rs#L1568)只更新校验结果，没有恢复终态阶段。应让登记和取消令牌覆盖校验全过程。延迟 L3 校验时检查退出提示、取消、任务数及最终阶段。

### 29 小文件暂存忽略用户选择的导入冲突策略

**静态。** [对话框](../../crates/zql-ui-table/src/table_workspace.rs#L2086)允许选择 `SKIP` 或 `UPSERT`，小文件暂存默认开启。[暂存分支](../../crates/zql-ui-table/src/table_workspace.rs#L1398)仅加入待新增行，后续[批量提交](../../crates/zql-engine/src/data_edit.rs#L530)按普通插入执行。应仅在普通插入时允许该路径，或把策略保存到提交阶段。用包含已有主键的 CSV 和 JSON 比较暂存与直接导入结果。

### 30 源与目标生产确认共用一个字段

**静态。** [HTTP 层](../../crates/zql-server/src/api/migration.rs#L302)先核对源名称，直迁时只将目标名称传入请求。[迁移服务](../../crates/zql-ops/src/migration/mod.rs#L455)用同一个值复核两端，不同名的两个生产连接无法同时通过。[桌面向导](../../crates/zql-ui-mgmt/src/migration_panel.rs#L275)也只询问目标，导出迁移包时缺少生产源确认入口。

分别传递和精确复核源与目标确认。用仅带模拟环境标签的隔离连接覆盖单端生产、双端不同名、源端导出，逐一验证两端正确、缺失及错填时的结果。

### 31 表修改提交成功后，刷新失败可能导致重复提交

**静态。** [成功回调](../../crates/zql-ui-table/src/table_workspace.rs#L971)关闭弹窗并发起刷新，依赖[下一次加载成功](../../crates/zql-ui-table/src/table_workspace.rs#L642)清空已提交的批次。如果刷新失败，旧的新增项仍在暂存区。对自增主键且普通列没有唯一约束的表，再按提交可能生成重复行。

确认提交后立即移除本批次，单独呈现刷新失败。模拟提交成功且随后读取失败，验证重试只刷新、不重复插入，并保留提交后新增的修改。

### 32 脚本失败仍显示绿色完成状态

**静态。** [引擎遇错](../../crates/zql-engine/src/sql.rs#L853)把失败语句加入结果并中止，返回[包含失败状态的正常响应](../../crates/zql-engine/src/sql.rs#L896)。[桌面回调](../../crates/zql-ui-sql/src/workspace.rs#L645)未检查该状态，直接显示成功。若前一条产生结果，[结果网格](../../crates/zql-ui-sql/src/result_grid.rs#L1263)还会优先展示该结果。

应按脚本状态显示失败语句位置、成功数和回滚情况。用第一条成功、第二条失败、第三条未执行的脚本验证，失败位置应无需切换子标签即可看到。

## 本轮验证记录

环境为 macOS arm64、Rust 1.100.1。测试与冒烟使用新建临时目录，注入隔离的 `ZQL_HOME`、`ZQL_MASTER_KEY`，本地服务用临时端口。构建产物放在独立的 `CARGO_TARGET_DIR`，开发与测试配置关闭调试信息。所有数据均为合成数据。

| 检查 | 结果与证据范围 |
| --- | --- |
| `cargo test -p zql-core -p zql-dialects --locked` | 89 项通过，已包含在全仓计数内 |
| `cargo test --workspace --locked` | 测试框架报告 342 项通过、0 失败、2 忽略。忽略项为需独立服务的 `live_smb`、`live_nfs`。包含 PAT、MCP 20 工具、门禁及端点生命周期的自动化测试 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 通过 |
| `cargo test --manifest-path agents/native-agent/Cargo.toml --locked --offline` | 独立工作区 6 项通过，含模拟协议测试 |
| `sh agents/jdbc-agent/build.sh`，在临时副本中执行 | 用 JDK 21 编译 Java 17 目标，通过。工作区 JDBC 测试在缺少 JAR 时可能提前返回，未把首次结果作为真实 H2 验收 |
| `cargo test --locked -p zql-engine --test jdbc_agent_h2_integration jdbc_agent_real_h2_end_to_end_query_metadata_tx_and_guard -- --exact` | 显式指定构建的代理及本机已有 H2 2.3.232 JAR 后，1 项通过，另 1 项按名称过滤。另行通过 JDBC 读取和备份真实嵌入式 H2 数据，见 04、08 |
| `cargo run --locked -p zql-app` | 深色、1360×840、连接管理、禁用托盘、2 秒自动退出。进程正常结束，锁和端点文件均已清理。调试构建时链接器提示 `__eh_frame` 超过 16 MB，可能影响异常处理性能 |
| `cargo run --offline --quiet` 与 `cargo run --offline --quiet --bin h2` | 临时 Rust 验证程序通过本地路径依赖调用当前工作树，执行 SQLite、回环 HTTP 和 CLI、Tokio 锁及嵌入式 H2 实验。上述“实测”是行为观察，程序正常退出不代表缺陷已修复。临时程序未纳入仓库 |

**边界**　本轮没有逐屏操作 GPUI，也未验证 Windows、Linux、外部 MCP 客户端、外部数据库实例、真实 SSH 隧道、远程存储及原生数据库恢复工具。H2 实测仅覆盖嵌入式 JDBC。未连接生产数据库，未修改用户数据目录，未升级依赖。历史审查中的环境与结果未计入本轮。
