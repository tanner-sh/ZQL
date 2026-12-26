# ZQL 全仓代码审查 · 2026-12-26

基线为 `main` 分支的 `0b75d6e`。审查开始时工作树干净。范围包括 12 个工作区 crate、两个独立 Agent、嵌入式 Web 控制台、测试、构建与打包脚本、本地依赖补丁、资源和文档。本次只归档审查结果，未修改产品代码、测试或依赖。文中路径均相对仓库根目录，行号指向该基线。

## 发布判断

**建议暂缓涉及数据变更、备份恢复和迁移的发布，先处理 13 项 P1。** 最急的是三个已经复现的问题。等待中的传输会写入后来换上的数据库，恢复任务报失败时可能已经提交部分数据，备份清理会提前删除仍在任务保留期内的文件。成功状态也有盲点，SQLite 逻辑恢复和直接迁移都可能缺失独立唯一索引。

| 优先级 | 数量 | 判断依据 |
| --- | ---: | --- |
| P1 | 13 | 有写错目标、丢失文件或约束、静默修改数据、误报提交结果或沿用失效确认的风险 |
| P2 | 19 | 结果不完整、错误报告、任务阻塞、兼容性、资源消耗或测试隔离问题 |
| P3 | 2 | 格式基线和构建文档不一致 |

共 34 项。`复现` 指在隔离环境观察到结果，`静态` 指代码分支可达，尚未实际触发对应场景。临时测试程序独立于仓库测试，28 个针对边界的断言对应 27 项问题，其中传输与导入的两条计数用例合并为第 18 项。另有 4 项静态发现和 3 项直接来自仓库检查的发现。每项都给出了复测条件。这里的数量不代表抽样故障率。

附 [28 个隔离回归用例](2026-12-26-regressions.patch)。用例名中的两位数字对应下文编号。补丁只新增两个测试文件，未在当前工作树应用。报告末尾给出在基线副本中复跑的方法。

## P1 · 数据完整性、确认与提交结果

### 01　传输在等待时可能换到另一个目标库　｜　复现

[`crates/zql-ops/src/data_transfer.rs:675-745`](../../crates/zql-ops/src/data_transfer.rs#L675-L745)、[`crates/zql-engine/src/pool.rs:397-456`](../../crates/zql-engine/src/pool.rs#L397-L456)、[`crates/zql-server/src/api.rs:1676-1690`](../../crates/zql-server/src/api.rs#L1676-L1690)

传输读取源、目标配置并经过门禁，随后等待元数据，直到等待结束才注册任务。打开写会话时按连接 ID 重新取配置。连接池检查的是新读到的配置，未与最初确认的目标比对。

用三个临时开发库，源池上限为 1，先占住唯一会话。启动传输并确认已进入等待、目标还未登记活动任务。把目标连接改到有同名空表的第三个库，再释放源会话。传输返回成功，第三个库多出 1 行。没有访问生产库。

**回归条件**　在异步工作前登记两端，取得实际会话后用最初的配置快照复核两端。任一配置变化都应在首次写入前明确失败，两个目标均保持空表。暂存入口 [`crates/zql-ops/src/data_transfer.rs:303-351`](../../crates/zql-ops/src/data_transfer.rs#L303-L351) 和 `436` 也要复核。

### 02　恢复报失败后，前一部分写入已经提交　｜　复现

[`crates/zql-ops/src/restore.rs:537-551`](../../crates/zql-ops/src/restore.rs#L537-L551)、`989-1059`、`1164-1176`、`1390-1434`

SQLite 的 `SAFE` 恢复在托管事务里继续执行脚本自带的提交语句。向空表写入主键 1，脚本提交后再次写入相同主键。作业状态是 `FAILED`，从独立查询仍能读到第一行。回滚路径忽略了回滚本身的错误。

**回归条件**　在任何写入和覆盖删除前检查全脚本的事务边界，可复用 [`crates/zql-ops/src/sql_file.rs:1944`](../../crates/zql-ops/src/sql_file.rs#L1944) 的托管事务检查。拒绝冲突脚本时目标应保持原状。回滚失败或方言存在隐式提交时要交代已经生效或无法确认的部分。

### 03　全局保留期覆盖了任务设置，提前删除备份　｜　复现

[`crates/zql-ui-mgmt/src/backup_panel.rs:149-181`](../../crates/zql-ui-mgmt/src/backup_panel.rs#L149-L181)、`1733-1740`、`1833-1847`，[`crates/zql-ops/src/backup.rs:354-362`](../../crates/zql-ops/src/backup.rs#L354-L362)，[`crates/zql-app/src/runtime.rs:899`](../../crates/zql-app/src/runtime.rs#L899)，[`crates/zql-server/src/scheduler.rs:279`](../../crates/zql-server/src/scheduler.rs#L279)

界面把任务天数存在 `backup-retention-days.json`，按任务优先、环境变量兜底解析。服务完成备份时直接用全局天数清理。桌面随后再清理一次，调度器只执行服务端清理。

按界面格式保存任务 30 天，环境设为 7 天，关闭份数限制。放入一条距今 14 天、带真实临时文件的成功记录。执行调度路径后，新备份成功，旧文件和历史均被删除。

**回归条件**　把策略读取和生效顺序放到服务层，每次只清理一次。覆盖手动、调度、未设置全局值和任务天数长短两种方向。此例应保留旧文件及记录。

### 04　逻辑备份恢复后丢失 SQLite 独立唯一索引　｜　复现

[`crates/zql-ops/src/backup.rs:378-391`](../../crates/zql-ops/src/backup.rs#L378-L391)、`504-521`，[`crates/zql-engine/src/metadata.rs:908-918`](../../crates/zql-engine/src/metadata.rs#L908-L918)，[`crates/zql-engine/src/drivers/sqlite.rs:386-398`](../../crates/zql-engine/src/drivers/sqlite.rs#L386-L398)

数据库范围只枚举表。原生 DDL 直接返回建表语句，另建的索引拥有单独的元数据记录。在 `users(code)` 上单独创建唯一索引，执行逻辑备份、文件校验、预检，再恢复到空库，均成功。目标索引数由 1 变成 0，已失去拒绝重复值的约束。文件校验只能说明备份文件内容未变。

**回归条件**　枚举并恢复独立索引，避免重复创建表约束自带的索引。恢复后同时检查索引定义和重复值拒绝行为，覆盖复合索引、部分索引和表达式索引。

### 05　明确要求迁移索引，建索引失败仍显示完成　｜　复现

[`crates/zql-ops/src/migration/mod.rs:2132-2135`](../../crates/zql-ops/src/migration/mod.rs#L2132-L2135)、`2451-2474`

源和目标均为 SQLite，显式指定 `main`，启用 `createIndexes` 和 `L3_FULL_HASH`。独立唯一索引未出现在目标，任务却为 `COMPLETED`，校验为 `PASSED`。当前 SQL 将模式名加在表名一侧，SQLite 在这条建索引语法中要求限定索引名。执行器又丢弃了建索引返回的错误。L3 比较行数据，无法替代结构核对。

**回归条件**　由方言生成索引 DDL。每条请求创建的索引都应有结果，唯一索引失败须明确阻止成功结论。显式与省略 `main` 时都要验证写入重复值会失败。

### 06　定时查询沿用重命名前的生产确认　｜　复现

[`crates/zql-ops/src/scheduled_query.rs:84-115`](../../crates/zql-ops/src/scheduled_query.rs#L84-L115)、`149-192`，[`crates/zql-store/src/ops_repo.rs:1571-1621`](../../crates/zql-store/src/ops_repo.rs#L1571-L1621)，[`crates/zql-store/src/connections.rs:399`](../../crates/zql-store/src/connections.rs#L399)

任务只持久化布尔值，运行时用届时的连接名生成确认文本。对隔离 SQLite 配置使用测试用 `Prod` 标记，按原名确认只读常量查询，随后重命名连接、重新读取任务。任务保持启用，旧确认仍为真，按新名字运行成功。这里验证的是本地配置变更，不涉及真实生产数据。

**回归条件**　让授权绑定当时确认的连接身份和配置版本。连接改名、重定向或环境变化后暂停受影响任务，明确提示重新确认。相同配置下的正常调度不应被打断。

### 07　SQLite 生成列让表格把值显示到错误列　｜　复现

[`crates/zql-engine/src/drivers/sqlite.rs:406-431`](../../crates/zql-engine/src/drivers/sqlite.rs#L406-L431)、[`crates/zql-engine/src/data_edit.rs:300-343`](../../crates/zql-engine/src/data_edit.rs#L300-L343)、`446-450`，[`crates/zql-server/src/api/table.rs:4-16`](../../crates/zql-server/src/api/table.rs#L4-L16)，[`crates/zql-ui-table/src/editable_table.rs:294-309`](../../crates/zql-ui-table/src/editable_table.rs#L294-L309)

表按顺序包含 `id`、虚拟生成列 `calc = id + 10`、普通列 `val`。写入 `id=1, val=92` 后，懒加载浏览返回 2 个列头和 3 个单元格，按 `val` 的列号取值为 11。`table_info` 省略生成列，`SELECT *` 却返回它。HTTP 路径按位置压合时还会丢掉最后一个值。已复现引擎返回错位，未操作桌面提交错误编辑。

**回归条件**　用 `table_xinfo` 识别生成列和隐藏列，以统一投影产生表头、值和定位信息。禁止编辑生成列。虚拟和存储生成列出现在表中间时，各入口的 `val` 都应为 92。

### 08　重复源列映射到同一目标列，传输成功但只保留一个值　｜　复现

[`crates/zql-ops/src/data_transfer.rs:161-185`](../../crates/zql-ops/src/data_transfer.rs#L161-L185)、`483-489`、`903-911`

源查询把值为 1 和 2 的两列都命名为 `id`，目标只有一个 `id`。匹配结果为两个 `id`、零跳过列。SQLite 接受重复目标列，实际落库为 2，传输报告成功。该路径没有说明第一个值被舍弃。

**回归条件**　生成语句前检查映射是否一对一。遇到同名、大小写折叠后重名或多列争用同一目标时，要求显式映射或返回错误，直接传输和暂存都不得写入。

### 09　大整数经 JSON 导入时静默丢失精度　｜　复现

[`crates/zql-engine/src/import.rs:587-595`](../../crates/zql-engine/src/import.rs#L587-L595)、[`crates/zql-ui-table/src/editable_table.rs:2086-2095`](../../crates/zql-ui-table/src/editable_table.rs#L2086-L2095)

向 SQLite 文本列导入数值 `18446744073709551615`。SQL 预览已变为 `18446744073709552000`，回读为 `1.84467440737096e+19`。超过 `i64` 的整数被转换为 `f64`。桌面小文件暂存也有相同转换顺序。

**回归条件**　先处理无符号整数或原始十进制文本，再处理浮点数。超出目标范围时给出行列错误。统一预览、暂存和直接导入的解析，文本列应逐位一致。

### 10　Excel 1904 日期系统的导入值偏移 1462 天　｜　复现

[`crates/zql-core/src/xlsx.rs:326-354`](../../crates/zql-core/src/xlsx.rs#L326-L354)、`413-427`、`715-729`、`866-873`，[`crates/zql-engine/src/import.rs:308`](../../crates/zql-engine/src/import.rs#L308)

构造两份相同日期样式的工作簿。1900 日期系统的序号 45292 正确读为 `2024-01-01`，`workbookPr date1904="1"` 的序号 43830 被读为 `2019-12-31`。当前读取工作簿时只解析工作表关联，日期转换固定使用 1900 起点。

**回归条件**　解析日期系统标志并传给单元格转换。两份文件都应读为 `2024-01-01`，另覆盖含时分秒的值、纯时间和 1900 年边界。测试使用合成工作簿，未启动 Excel。

### 11　SQL 文件已经提交，任务和审计仍记录取消　｜　复现

[`crates/zql-ops/src/sql_file.rs:1289-1357`](../../crates/zql-ops/src/sql_file.rs#L1289-L1357)、[`crates/zql-server/src/api/files.rs:982-1020`](../../crates/zql-server/src/api/files.rs#L982-L1020)

用另一个 SQLite 读事务暂时阻挡提交。文件按脚本事务写入一行，提交等待期间发出取消，再释放读锁。回读确实多出一行，任务同时给出 `transaction_outcome=COMMITTED` 和 `status=CANCELLED`。审计动作跟随最终状态，用户按取消结果重试可能重复写入。服务层复现，HTTP 文件路径存在同样的终态判定。

**回归条件**　参考 [`crates/zql-ops/src/restore.rs:1153-1179`](../../crates/zql-ops/src/restore.rs#L1153-L1179) 的提交阶段交接，明确取消截止点。提交前取消应回滚，提交后以真实结果为准，结果不确定时单独标记。

### 12　取消覆盖导出可能让新旧文件都消失　｜　静态

[`crates/zql-ui-sql/src/export_modal.rs:481-490`](../../crates/zql-ui-sql/src/export_modal.rs#L481-L490)、`622-666`，[`crates/zql-core/src/sql_export.rs:200-229`](../../crates/zql-core/src/sql_export.rs#L200-L229)

导出选中行或已加载结果时，后台写入先把临时文件重命名到目标。若写入期间用户取消，回调看到取消标志后又删除最终路径。在允许原子替换已有文件的平台上，原文件已被替换，新文件也被删除。未对用户文件做覆盖实验。

**回归条件**　把取消决策放到发布临时文件之前，只清理本次创建的临时文件。提交完成后返回已完成。用带已知原内容的临时目标，在重命名前后分别触发取消，最终至少保留完整的旧版或新版。

### 13　导出的迁移包能通过文件校验，却无法读取数据　｜　复现

[`crates/zql-ops/src/migration/package.rs:58-67`](../../crates/zql-ops/src/migration/package.rs#L58-L67)、`352-364`、`404-440`、`555-584`，[`crates/zql-ops/src/migration/mod.rs:926-937`](../../crates/zql-ops/src/migration/mod.rs#L926-L937)、`1081-1084`

从 SQLite 导出一个 67,108,865 字节的可压缩文本单元格。任务为 `COMPLETED`，包校验通过。由同版本读取该表时，因解压后超过单格 64 MiB 上限而失败。写入端允许生成读取端必然拒绝的内容。

**回归条件**　保留读取上限，写入时同步校验原始单元格、单个分片解压总量及列数。超限应在发布成品前给出表、列与限制。覆盖边界前后各 1 字节，所有成功导出的包均需能逐行读完。

## P2 · 结果完整性、执行与可维护性

### 14　MCP 裁剪结果后，下一页跳过尚未交付的行　｜　复现

[`crates/zql-server/src/mcp.rs:969-979`](../../crates/zql-server/src/mcp.rs#L969-L979)、`1011-1021`、`1208-1241`，[`crates/zql-engine/src/data_edit.rs:421`](../../crates/zql-engine/src/data_edit.rs#L421)

通过本机回环服务调用 `db_browse_table`。表有 4 行、2 列，页大小为 3，单次最多 4 个单元格。第一页实际只发送 1、2，下一页沿用原来第 3 行之后的游标，结果只收到 `[1, 2, 4]`。末页发生同类裁剪时还可能直接没有下一页。

**回归条件**　按实际交付的最后一行推进游标，区分单元格文本截断和整行被省略。正反向遍历、末页裁剪都要验证无遗漏且无重复。预算连一行都放不下时返回可处理的明确提示。

### 15　MCP 首行能超过总字符配额，中文按字节计入总量　｜　复现

[`crates/zql-server/src/mcp.rs:960-962`](../../crates/zql-server/src/mcp.rs#L960-L962)、`982-1019`、`1324-1335`

把总字符数和单格上限都设为 3。单行包含数字 1 和文本 `abc`，合计 4 个字符，仍完整返回且 `truncated=false`。原因是总量判断要求已经有输出行。另从代码确认单格按字符截取，累计却使用 UTF-8 字节数，中文会比同长度 ASCII 更早触发裁剪。

**回归条件**　统一计量单位，首行同样受限。覆盖中英文、表情、首行超限和单格已截断的组合，确保截断原因正确并能与第 14 项分页规则协作。

### 16　大表暂存遇到列不匹配时卡住　｜　复现

[`crates/zql-ops/src/data_transfer.rs:438-466`](../../crates/zql-ops/src/data_transfer.rs#L438-L466)、`532-534`，[`crates/zql-engine/src/drivers/sqlite.rs:611-619`](../../crates/zql-engine/src/drivers/sqlite.rs#L611-L619)、`736-752`

源表只有列 `a` 和 7000 行数据，目标只有列 `b`。直接传输迅速返回 `BadRequest`，暂存传输 2 秒内没有返回。消费者在首批匹配失败时退出，接收端仍在外层存活，生产者填满容量为 4 的通道后等待发送，`join!` 又在等待生产者结束。2 秒是测试观察上限，未等待完整驱动超时。

**回归条件**　让消费者持有接收端，出错时关闭通道并通知生产者，再等待清理。错误应立即返回且不残留会话和暂存文件。[`crates/zql-ops/src/backup.rs:581-597`](../../crates/zql-ops/src/backup.rs#L581-L597)、`646-677` 有类似结构，需另测磁盘写入失败。

### 17　跨库列名忽略大小写匹配，却用源列拼写写入 H2　｜　复现

[`crates/zql-ops/src/data_transfer.rs:161-185`](../../crates/zql-ops/src/data_transfer.rs#L161-L185)、`483-489`、`902-911`

SQLite 源列为小写 `id, name`，JDBC H2 目标为未加引号创建的 `ID, NAME`。匹配按小写比较，保留的却是源标签。给目标生成带引号的小写列名后，H2 报找不到 `id`，目标为空。此项在真实本地 H2 2.3.232 上复现。

**回归条件**　匹配结果同时保存源索引和目标元数据原名。先精确匹配，只有折叠后唯一时才允许回退。与第 08 项一同覆盖冲突策略及暂存 SQL。

### 18　冲突跳过模式把输入行数当成实际写入数　｜　复现两条路径

[`crates/zql-ops/src/data_transfer.rs:840-844`](../../crates/zql-ops/src/data_transfer.rs#L840-L844)、`936-946`、`1021`，[`crates/zql-engine/src/import.rs:416-450`](../../crates/zql-engine/src/import.rs#L416-L450)

目标已有主键 1，分别通过数据传输与 JSON 导入送入主键 1、2，冲突模式为 `SKIP`。两次独立实验中，数据库都只增加 1 行，`rows_transferred` 和 `rows_imported` 却分别为 2。传输按批长度累加，导入直接返回输入行数，审计也使用该数字。

**回归条件**　区分读取、实际写入和跳过数量。可准确报告受影响行数的驱动应返回新增 1、跳过 1。其他驱动明确标注统计口径，避免将不同方言的更新计数直接解释成新增数。

### 19　同库 SQLite 传输会给已有分页的查询再加一层 LIMIT　｜　复现

[`crates/zql-ops/src/data_transfer.rs:103-111`](../../crates/zql-ops/src/data_transfer.rs#L103-L111)、`758-773`，[`crates/zql-dialects/src/traits.rs:217-221`](../../crates/zql-dialects/src/traits.rs#L217-L221)

同一个 SQLite 连接中从来源表向另一张表传输，用 `SELECT id FROM items ORDER BY id LIMIT 1` 作为来源。分页分支又追加 `LIMIT 1000 OFFSET 0`，数据库返回语法错误。

**回归条件**　将用户查询作为完整子查询再做外层分页，保留原有排序与限制。覆盖原查询已有偏移量、仅一页以及跨多页的情况，目标行集应与独立执行源查询一致。

### 20　未变化的 SQLite BLOB 会触发删除并发冲突　｜　复现

[`crates/zql-engine/src/drivers/sqlite.rs:170-190`](../../crates/zql-engine/src/drivers/sqlite.rs#L170-L190)、[`crates/zql-engine/src/data_edit.rs:719-752`](../../crates/zql-engine/src/data_edit.rs#L719-L752)、`2507-2536`，[`crates/zql-ui-table/src/editable_table.rs:1323-1334`](../../crates/zql-ui-table/src/editable_table.rs#L1323-L1334)

浏览含主键和二进制值 `X'ABCD'` 的一行，使用返回的行定位符及全部原值提交删除，没有并发写入，却得到 `DataEditConflict`。二进制值在读取时成为十六进制显示文本，写回乐观并发条件时按文本绑定，不能与原始 BLOB 相等。

**回归条件**　为原值保留类型和字节语义。未修改时删除应成功，同一行二进制内容真的变过时仍要拦截。另测普通文本恰好以 `0x` 开头，不能误判成 BLOB。

### 21　异构主键让相同记录生成互相冲突的同步语句　｜　复现

[`crates/zql-ops/src/diff.rs:747-766`](../../crates/zql-ops/src/diff.rs#L747-L766)、`820-846`、`904-924`、`1082-1090`

源表整型主键为 1，目标文本主键为 `"1"`，其他值相同。比较器直接序列化带类型的键，判断源独有和目标独有各 1 条，警告为空。开启 `include_delete` 后，建议脚本先插入再删除这一逻辑键。SQLite 目标的文本亲和性会让插入与已有键冲突。只检查了生成结果，未执行该脚本。

**回归条件**　根据目标键的比较语义检查类型兼容性与映射唯一性。无法无损比较时停止生成自动同步语句，明确提示原因。保留有意义的前导零，避免把所有键简单转为数字。

### 22　迁移包中的二进制值会让 L3 误报不一致　｜　复现

[`crates/zql-ops/src/migration/package.rs:200-219`](../../crates/zql-ops/src/migration/package.rs#L200-L219)、[`crates/zql-ops/src/migration/mod.rs:1772-1779`](../../crates/zql-ops/src/migration/mod.rs#L1772-L1779)、`3373-3411`，[`crates/zql-engine/src/drivers/sqlite.rs:190`](../../crates/zql-engine/src/drivers/sqlite.rs#L190)

将含 `X'ABCD'` 的 SQLite 表导出为迁移包，导入另一空库并执行 L3。源端和目标端的 `typeof` 及 `hex` 查询结果完全相同，导入为 `COMPLETED`，校验却为 `FAILED`。包侧把二进制转换为 Base64 文本，目标侧使用十六进制显示文本，校验比较了表现形式。

**回归条件**　按列类型将真正的二进制值还原到同一字节表示再比较。空 BLOB、非空 BLOB、空值和看似编码的普通文本分别测试，改变一个实际字节必须能发现差异。

### 23　省略迁移选项和传空对象的索引默认值相反　｜　复现

[`crates/zql-ops/src/migration/mod.rs:123-159`](../../crates/zql-ops/src/migration/mod.rs#L123-L159)、`235-246`

对同一个 `DirectMigrationRequest` 进行两次 JSON 反序列化。省略 `options` 时 `create_indexes=true`，传入 `options={}` 时变成 `false`。前者走结构体默认值，后者走布尔字段的默认值。只修改并发数的调用方也可能意外关闭索引创建。

**回归条件**　统一反序列化默认值。省略选项、空对象及只传其他字段时行为一致，显式传 `false` 时才关闭。覆盖直接迁移、包导入与评估请求。

### 24　脚本遇错即停时，未执行语句被统计为失败　｜　复现

[`crates/zql-server/src/api.rs:2609-2627`](../../crates/zql-server/src/api.rs#L2609-L2627)、`2757-2759`、`2891-2914`，[`crates/zql-server/src/api/files.rs:59-61`](../../crates/zql-server/src/api/files.rs#L59-L61)，[`crates/zql-cli/src/commands/sql.rs:726-750`](../../crates/zql-cli/src/commands/sql.rs#L726-L750)

从本机 HTTP 提交 4 条语句，`STOP` 模式下第 1 条成功，第 2 条主键重复，后两条没有执行。状态接口返回总数 4、成功 1、失败 3。服务使用总数减成功数推算失败数，CLI 直接展示该字段。

**回归条件**　分别统计已尝试、成功、失败及未执行。本例应有 1 条失败、2 条未执行。继续执行、取消和事务回滚也要核对实际尝试数及持久化结果。

### 25　取消等待连接的异步操作会留下虚假的等待者　｜　复现

[`crates/zql-engine/src/pool.rs:327-335`](../../crates/zql-engine/src/pool.rs#L327-L335)、`643-648`、`659-665`

池大小设为 1，持有唯一会话，第二次借用由外层 70 毫秒超时取消。释放会话后池概览仍为 `waiting=1`。计数在等待前增加，只在正常恢复执行后递减。空闲回收的两次检查都要求等待数为零，可能因此长期保留空池。

**回归条件**　用析构守卫覆盖正常、超时和任务被丢弃的路径。重复取消后计数应回零，空闲池可正常回收。该实验观察到计数泄漏，未发现信号量许可泄漏。

### 26　备份清理永远看不到第 1000 条之后的旧记录　｜　复现

[`crates/zql-ops/src/backup.rs:1059-1075`](../../crates/zql-ops/src/backup.rs#L1059-L1075)，[`crates/zql-store/src/ops_repo.rs:879-885`](../../crates/zql-store/src/ops_repo.rs#L879-L885)、`918-939`

放入一条已过期且存在文件的成功记录，再插入 1000 条未过期的失败记录。按 30 天保留执行清理，报告删除 0 条，旧文件与记录都还在。查询按 ID 倒序只读第一页。只要前面一直有 1000 条符合保留条件的记录，旧记录就会持续遗漏。

**回归条件**　按稳定 ID 游标分批向更早的记录扫描，删除期间避免偏移跳行，跨页累计可恢复的成功份数。测试混合运行中、上传失败和正常成功记录。

### 27　删除备份文件失败仍移除历史并计为已清理　｜　静态

[`crates/zql-ops/src/backup.rs:1104-1143`](../../crates/zql-ops/src/backup.rs#L1104-L1143)

远端删除失败只写警告，加载存储配置、密钥或适配器失败时直接跳过删除。随后仍删除历史记录并增加成功计数。本地文件删除错误也未传回。结果是存储中可能留下没有索引、无法由原任务重试清理的备份。未在真实远端存储上注入故障。

**回归条件**　为可重试失败保留历史和状态，区分已不存在、无访问权和网络失败。只在所有关联产物均处理完毕后计为成功，重试应幂等。

### 28　审计明细随界面语言变化　｜　复现

[`docs/architecture.md:98`](../../docs/architecture.md#L98)，[`crates/zql-ops/src/scheduled_query.rs:220-231`](../../crates/zql-ops/src/scheduled_query.rs#L220-L231)、`258-268`，[`crates/zql-store/src/audit.rs:127-209`](../../crates/zql-store/src/audit.rs#L127-L209)

同一只读定时任务在简体中文、繁体中文和英文作用域下各执行一次。保存的 `SCHEDULED_QUERY_RUN` 明细是本地化消息，例如 `已导出 1 行` 与 `Exported 1 row`。SQL 文件路径 [`crates/zql-ops/src/sql_file.rs:1347-1358`](../../crates/zql-ops/src/sql_file.rs#L1347-L1358) 也拷贝显示消息。此处违反审计机器字段的语言无关契约，没有观察到历史链校验失败。

**回归条件**　新事件存稳定的动作、结果码、数量和必要参数，展示时本地化。不要回写既有事件。不同语言下对同一事件比较稳定字段，并继续执行现有审计链校验。

### 29　XML 导出会生成无法解析的文件，并让中文列名碰撞　｜　复现

[`crates/zql-core/src/sql_export.rs:314-341`](../../crates/zql-core/src/sql_export.rs#L314-L341)、`877-890`、`1006-1029`，[`crates/zql-engine/src/data_edit.rs:1919-1941`](../../crates/zql-engine/src/data_edit.rs#L1919-L1941)

使用两列中文标签“姓名”“地址”，单元格含控制字符 `U+0001`。核心导出保留了 XML 1.0 不接受的字符，标准 XML 解析器在第 4 行报错。两个标签还都被转成 `__`，无法按名称区分。引擎流式导出另有一份相同逻辑。

**回归条件**　统一 XML 编码实现，复用 [`crates/zql-core/src/xlsx.rs:274-307`](../../crates/zql-core/src/xlsx.rs#L274-L307) 的合法字符处理或明确拒绝不能表示的值。保留合法 Unicode 名称或用稳定列键和原名属性。内存、文件和流式输出都要过解析及列映射测试。

### 30　部分驱动的“分批”备份和传输仍会先加载整表　｜　静态

[`crates/zql-engine/src/drivers/mod.rs:787-826`](../../crates/zql-engine/src/drivers/mod.rs#L787-L826)、[`crates/zql-engine/src/drivers/agent.rs:1055-1076`](../../crates/zql-engine/src/drivers/agent.rs#L1055-L1076)、[`crates/zql-engine/src/drivers/clickhouse.rs:766-785`](../../crates/zql-engine/src/drivers/clickhouse.rs#L766-L785)，[`agents/jdbc-agent/src/main/java/dev/zql/agent/JdbcSessionManager.java:1519-1532`](../../agents/jdbc-agent/src/main/java/dev/zql/agent/JdbcSessionManager.java#L1519-L1532)

逻辑备份和跨库传输传入无限行数，再调用默认的 `query_batches`。默认实现先执行完整查询，再拆成批次。JDBC 会累积行列表，ClickHouse 会解析完整响应。后续通道有界仍无法限制前面的内存峰值。未进行大库耗尽内存试验。

**回归条件**　[`crates/zql-ops/src/backup.rs:585`](../../crates/zql-ops/src/backup.rs#L585) 和 [`crates/zql-ops/src/data_transfer.rs:439`](../../crates/zql-ops/src/data_transfer.rs#L439)、`856` 应像 [`crates/zql-ops/src/migration/mod.rs:901`](../../crates/zql-ops/src/migration/mod.rs#L901)、`2545` 一样检查流式能力，对不支持的驱动采用稳定分页或明确的容量限制。用逐级增大的结果集验证首批延迟和峰值内存。

### 31　Web 控制台可能展示旧请求的结果，也未提示截断　｜　静态

[`crates/zql-server/src/web_ui/index.html:621`](../../crates/zql-server/src/web_ui/index.html#L621)、`697-708`、`897-926`、`1016-1017`，[`crates/zql-server/src/api.rs:1838-1855`](../../crates/zql-server/src/api.rs#L1838-L1855)

请求结束后无条件覆盖唯一的 `lastSqlResult`。先发慢请求，再切换连接并发快请求，慢请求最后返回时会覆盖较新的结果。查询失败也只更新消息。表格摘要只展示已收到的行数，没有使用服务端给出的 `truncated`。未运行浏览器交互验收。

**回归条件**　用连接 ID 和请求序号核对返回值，切换或失败时清除或标明旧结果来源，明确展示截断。回归测试应控制两次响应倒序到达。

### 32　安装了 JDBC Agent 后，工作区测试的前提互相冲突　｜　仓库检查

[`crates/zql-engine/src/lib.rs:1186-1200`](../../crates/zql-engine/src/lib.rs#L1186-L1200)、`1234-1260`，[`crates/zql-engine/tests/jdbc_agent_h2_integration.rs:69-113`](../../crates/zql-engine/tests/jdbc_agent_h2_integration.rs#L69-L113)，[`crates/zql-ops/tests/ops_integration/data_safety.rs:506-516`](../../crates/zql-ops/tests/ops_integration/data_safety.rs#L506-L516)、[`crates/zql-ops/tests/ops_integration/runtime_regressions.rs:190-201`](../../crates/zql-ops/tests/ops_integration/runtime_regressions.rs#L190-L201)

只指定 H2 驱动时，两个运维集成测试找不到 Agent。两个 JAR 都指定后，另外 3 项依赖“组件不存在”的测试失败。有的测试实际进入组件准备或网络连接分支，不能稳定得到缺组件诊断。两者都不指定时，部分测试通过提前返回结束，测试框架仍将其计入通过数。

**回归条件**　把缺组件、已有组件、允许下载和真实 H2 测试拆成独立环境。普通单测禁止意外联网，用显式隔离的状态和传输替身测试诊断。H2 专项须对前置条件给出可见结果。保留现有断言强度。

## P3 · 工程基线

### 33　工作区格式检查失败　｜　仓库检查

`cargo fmt --all -- --check` 退出码为 1。将输出路径规范化并去重，12 个 crate 合计 222 个 Rust 文件出现差异，包含示例引用同一源码的情况。此次未重新格式化。建议单独安排格式归一提交，与行为修复分开评审。

### 34　构建规范仍将已规避的依赖列为当前强制要求　｜　仓库检查

[`AGENTS.md:17`](../../AGENTS.md#L17)、[`TODO.md:10`](../../TODO.md#L10)、[`docs/agents/verification.md:9`](../../docs/agents/verification.md#L9) 与 [`Cargo.toml:109-111`](../../Cargo.toml#L109-L111)、[`patches/tiberius/Cargo.toml:233`](../../patches/tiberius/Cargo.toml#L233)、[`patches/tiberius/src/client/tls_stream/rustls_tls_stream.rs:287`](../../patches/tiberius/src/client/tls_stream/rustls_tls_stream.rs#L287) 的状态不一致。

当前锁定依赖使用仓库补丁。对比本机缓存的上游同版本，`src` 下只有 TLS 适配文件不同。当前宿主的普通及构建依赖树未包含 `aws-lc-rs`、`aws-lc-sys`、`cmake`、`openssl-sys`。建议将 `BUG-26` 标明为本地补丁已规避、等待上游后移除补丁，并保留依赖树检查。该结论限于本次核验的目标和特性。

## 覆盖范围与证据

### 审查方式

以 `git ls-files` 的 454 个跟踪文件建立清单，逐文件统计源码和资源，使用 `cargo metadata` 核对 workspace 边界，沿入口、门禁、连接借用、读写、终态、审计和用户显示追踪关键调用链。复核了 `PRODUCT.md`、架构契约、相关 ADR、GPUI 与验证规范。历史审查只作参考，本报告按本次基线定位。

全仓共有 372 个 Rust 文件、336,209 行。其中 262 个在工作区、13 个在原生 Agent、97 个在本地依赖补丁。另有 6 个 Java 文件、嵌入式 HTML、3 个 Shell 脚本和 1 个 Python 脚本。下表的文件数按基线 Rust 源文件统计，含测试、示例。通过数为默认配置下 Cargo 的报告值，含提前返回的条件分支。

| 模块 | Rust 文件 | 默认通过数 | 核对重点 |
| --- | ---: | ---: | --- |
| `zql-core` | 17 | 63 | 执行门禁、单元格表示、SQL 和文件导出、工作簿读取 |
| `zql-store` | 14 | 45 | 连接更新、审计事件、任务状态、备份历史与分页 |
| `zql-dialects` | 13 | 72 | 分类、标识符引用、分页、DDL 和类型映射 |
| `zql-engine` | 29 | 123 | 元数据、驱动批量查询、会话生命周期、导入、并发编辑 |
| `zql-ops` | 32 | 100 | 恢复、备份、存储、迁移包、传输、差异、调度和 SQL 文件 |
| `zql-server` | 30 | 63 | HTTP、身份与权限边界、MCP 配额和游标、脚本状态、Web 控制台 |
| `zql-cli` | 22 | 44 | 实例发现、SQL 与脚本命令、退出码、输出与导出 |
| `zql-ui-shell` | 26 | 105 | 共享状态、主题、快捷键、浮层及语言切换 |
| `zql-ui-sql` | 21 | 83 | 编辑与结果状态、选区导出、取消时序 |
| `zql-ui-table` | 22 | 53 | 结果投影、定位符、变更批次、暂存解析 |
| `zql-ui-mgmt` | 23 | 78 | 连接与任务表单、保留策略持久化和清理入口 |
| `zql-app` | 13 | 52 | 生命周期、调度、退出清理、工作台组合和全仓多语言守卫 |
| 合计 | 262 | 881 | 另有 7 项由仓库标记忽略 |

补丁范围通过本机同版本源树差异和依赖特性复核，未逐行重新审计上游实现。资产检查包括 14 个 SVG 的 XML 解析、打包资源及应用清单检查。全仓清点和自动扫描覆盖所有跟踪文件，人工深读集中于上述调用链，不能据此断言每一行或每一种运行环境均已验证。

### 命令与结果

环境为 macOS arm64，`rustc 1.100.1`、`cargo 1.100.1`。所有涉及桌面或数据库的检查均使用隔离目录、临时密钥和合成数据。未使用用户实际数据目录，未连接生产库。脚本中涉及路径的环境变量仅列名称。

| 检查 | 实际执行 | 结果 |
| --- | --- | --- |
| 工作树和依赖 | `git rev-parse --show-toplevel`、`git status --short`、`cargo metadata --locked --no-deps --format-version 1`、`cargo tree --workspace --locked -e normal,build`、`cargo tree --workspace --locked -e features -i tokio-rustls` | 通过。12 个工作区 crate，依赖补丁见第 34 项 |
| Rust 静态检查 | `cargo clippy --workspace --all-targets -- -D warnings`、`cargo check -p zql-engine --no-default-features --locked` | 均通过 |
| 默认工作区 | 未指定两个 JAR 变量，`cargo test --workspace --no-fail-fast` | 881 通过、0 失败、7 忽略。含 4 个全仓多语言守卫测试 |
| 仅指定 H2 | 设置 `ZQL_TEST_H2_JAR` 后执行 `cargo test --workspace` | 退出码 101。停止前 452 通过、2 失败、2 忽略，两个运维 H2 用例缺少 Agent |
| 同时指定两个 JAR | 设置 `ZQL_TEST_H2_JAR` 和 `ZQL_JDBC_AGENT_JAR` 后执行 `cargo test --workspace --no-fail-fast` | 退出码 101。878 通过、3 失败、7 忽略，详见第 32 项 |
| 真实 H2 专项 | 两个 JAR 均指定，`cargo test -p zql-engine --test jdbc_agent_h2_integration jdbc_agent_real_h2_end_to_end_query_metadata_tx_and_guard`、`cargo test -p zql-ops --test ops_integration jdbc_h2` | 分别 1 和 2 项通过，覆盖查询、元数据、事务、门禁、选定模式写入及备份恢复。第 17 项为独立新增场景 |
| 原生 Agent | 在 `agents/native-agent` 执行 `cargo clippy --all-targets -- -D warnings`、`cargo test`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo test --all-features` | 两种配置的 Clippy 均通过，测试分别 30、32 项通过，包含重复用例 |
| JDBC Agent | 在 `agents/jdbc-agent` 执行 `sh build.sh`、`mvn test` | 构建通过，16 项通过，0 跳过 |
| 格式与脚本 | `cargo fmt --all -- --check`、`bash -n scripts/package_macos.sh`、`bash -n agents/install_agents.sh`、`sh -n agents/jdbc-agent/build.sh`、Python `ast.parse` 检查 `scripts/generate_icons.py` | 格式失败，见第 33 项。其余语法检查通过 |
| 隔离边界实验 | `cargo test --workspace --no-run --message-format json` 获取构建产物，使用 `rustc --edition=2024 --test` 在工作树外编译临时测试，串行运行并记录每条断言 | 28 个边界断言暴露 27 项问题，退出码 101。临时测试不计入 Cargo 原有套件，文内提供输入、实际结果与期望行为 |
| 桌面宿主 | `cargo run -p zql-app` 及 `target/debug/zql-app`，随机回环端口、自动退出。简中浅色 1440×900，英文深色 1080×760 打开连接管理 | 两次正常退出，端点和锁文件清理通过。调试链接出现 `__eh_frame` 超出紧凑展开表编码范围的非致命警告 |
| macOS 开发版打包 | `cargo build --locked -p zql-cli -p zql-app`、`bash scripts/package_macos.sh --profile dev --skip-build --out-dir "$OUT_DIR"`，输出位置以变量代称 | 使用本轮构建产物，临时签名。`plutil -lint`、`codesign --verify --strict`、`shasum -a 256 -c SHA256SUMS.txt` 和 `hdiutil verify` 均通过 |
| 打包后联通 | 1200×800 繁中深色启动，`ZQL_VISUAL_SCRIPT` 切换三种语言、连接管理、侧栏、命令面板。运行 `zql --format json status`、`zql --format json conn ls` | 两条命令返回可解析 JSON，连接数为 0，正常退出后端点与锁文件均清理。初次误用 `conn list` 被参数解析器拒绝，按帮助改用 `conn ls` 后重跑通过 |

三个受组件安装状态影响的失败用例为 `proprietary_drivers_return_clear_actionable_diagnostics`、`prepare_driver_components_is_idempotent_for_native_and_clear_when_agent_missing` 和 `jdbc_agent_reports_actionable_501_when_vendor_jar_missing`。H2 专项与默认套件分别列出，避免把重复用例累加成独立覆盖。

### 重跑归档用例

本次从 `0b75d6e` 单独导出副本，实际应用 [回归补丁](2026-12-26-regressions.patch)，重跑后再次观察到全部 28 个失败断言。其中 `zql-core` 2 项、`zql-server` 26 项，退出码为 101。该结果重复验证前述 27 项发现，不重复计数。补丁通过 `git apply --check --whitespace=error`、新增文件的 `rustfmt --edition 2024 --check` 和 `cargo clippy --locked --offline -p zql-core -p zql-server --test review_20261226 -- -D warnings`。回环客户端与现有服务端测试使用相同的 ring 提供器，针对锁定版本的弃用提示仅在该初始化语句使用 `#[expect(deprecated)]`。没有跳过测试或更改工作区的检查参数。

在仓库根目录运行下列命令。前提是 Cargo 依赖已在本机缓存，已安装 Java 17 或更高版本，已构建 JDBC Agent，且 `ZQL_TEST_H2_JAR` 指向本地 H2 2.3.232 的完整文件路径。测试不包含任何驱动二进制。第 13 项生成约 64 MiB 的合成数据，第 01、11、16、25 项涉及等待或取消，建议串行执行。命令在独立临时副本内应用补丁，结束时删除该副本并保留测试退出码。

```sh
(
  set -eu
  : "${ZQL_TEST_H2_JAR:?请指定本地 H2 驱动文件}"
  export ZQL_JDBC_AGENT_JAR="$PWD/agents/jdbc-agent/target/zql-jdbc-agent.jar"
  test -f "$ZQL_TEST_H2_JAR"
  test -f "$ZQL_JDBC_AGENT_JAR"
  review_dir="$(mktemp -d)"
  trap 'rm -rf -- "$review_dir"' EXIT
  mkdir -p "$review_dir/source" "$review_dir/home"
  git archive --format=tar -o "$review_dir/source.tar" 0b75d6e
  tar -xf "$review_dir/source.tar" -C "$review_dir/source"
  git -C "$review_dir/source" apply --whitespace=error "$PWD/docs/reviews/2026-12-26-regressions.patch"
  export ZQL_HOME="$review_dir/home"
  export ZQL_MASTER_KEY="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"
  export ZQL_BACKUP_RETENTION_DAYS=7
  export CARGO_TARGET_DIR="$review_dir/target"
  cd "$review_dir/source"
  cargo test --offline --locked -p zql-core -p zql-server --test review_20261226 --no-fail-fast -- --test-threads=1
)
```

修复后复测时将 `git archive` 的基线替换为待验证的提交。核对失败信息是否与报告相符，缺少依赖、编译失败及环境超时都不能直接算作复现。补丁记录的是本次具体场景，若后续产品明确选择在输入阶段拒绝超限数据等行为，还需按新的契约验证拒绝时机、诊断信息与无副作用。

### 未覆盖范围

- 仓库显式忽略的 7 项包括 2 项真实 SMB/NFS 集成测试及 5 项发行版性能基准。未配置隔离网络文件服务，未执行发行性能测试。没有改动测试标记、断言或退出码。
- 实际数据库验证限于隔离 SQLite 和本地 JDBC H2。未做其他数据库实库、OCI/DPI 客户端、真实 SSH 隧道及远程存储端到端验收。驱动编译和替身测试不能证明这些环境可用。
- 桌面验证覆盖真实宿主启动、脚本运行、CLI 联通和退出。未逐屏量测布局、核对全部语言与主题组合、执行鼠标竞态或浏览器交互。MCP 使用本机协议客户端，未接入第三方客户端。
- 打包验证限于 macOS arm64 开发配置。未做发行优化构建、开发者证书签名、公证、Windows 和 Linux 运行验证。

## 建议修复顺序

1. **先固定执行目标和事务终态。** 优先处理 01、02、06、11，加入可控的连接等待、配置变更、提交阻塞与取消回归。
2. **保住可恢复的数据。** 处理 03、04、05、12、13，同时覆盖 22、23、26、27。验收应重新打开产物，检查数据、结构和约束行为。
3. **核对用户实际拿到的值。** 处理 07–10、14–21 和 29，逐列、逐行、逐页对照来源与结果，再检查统计。
4. **补齐可观测性和工程检查。** 处理其余任务计数、回收、审计、内存、Web 展示和环境隔离问题。修复后分别重跑默认、组件已安装和真实 H2 专项，保留独立的格式与构建文档变更。
