# GPUI 开发、API 避坑与视觉验收规范

**触发条件：新增或修改 `zql-ui-shell`、`zql-ui-sql`、`zql-ui-table`、`zql-ui-mgmt`、`zql-ui-workbench`、`zql-web-app`、`zql-app` 的视图、主题变量、布局、快捷键、弹窗或交互反馈。** 按根 [AGENTS.md](../../AGENTS.md) 在修改前先读 [PRODUCT.md](../../PRODUCT.md) 与本文；本流程与根指南同等效力，不得降低根红线。

---

## 1. 视觉词汇、设计变量与组件参照

所有颜色、字号与尺寸统一取自 `crates/zql-ui-shell/src/theme.rs`，**禁止硬编码孤立色值、孤立字号或小于 `11px` 的中文字号**；可交互文字（按钮、标签页、菜单、输入框、链接）不得小于 `FONT_SM = 13px`：

| 维度 | ZQL 统一约束与检查点 |
| --- | --- |
| 表面层级 | 窗口底座与透明状态栏 `app_bg`（浅色 `#e3e4e7` / 深色 `#0e0f11`）；主工作区浮层面板 `surface` 与侧栏浮层面板 `panel` 同色（浅色 `#fcfcfd` / 深色 `#17181b`），靠 `SHELL_INSET` 间距分层；表头/子栏/分组卡 `surface_subtle`（浅色 `#f4f4f5` / 深色 `#1d1e21`）；分段控件槽与输入框凹槽 `surface_inset`（浅色 `#ebebed` / 深色 `#111214`）；浮层/命令面板/分段选中块 `surface_raised`（浅色 `#ffffff` / 深色 `#232428`）；无边框键帽 `kbd_bg`；中性灰悬浮 `surface_hover`；中性灰选中 `surface_active`；置灰与装饰分隔 `text_disabled`（**不得**用于需要阅读的文字）；行号统一 `line_number`（对网格与编辑器底色 `>= 3:1`）；浅底栏位（标签栏、子工具栏）上的悬浮统一 `strip_hover_bg()`；隔行斑马纹 `table_stripe`；编辑与对比语义底色 `row_insert_bg`/`row_update_bg`/`row_delete_bg`/`diff_add_bg`/`diff_del_bg` 与脏单元格角标 `cell_dirty_corner` |
| 中性灰约束 | 底色、表面、边框与正文灰阶一律使用中性灰，单个色值 RGB 通道差 `<= 12`（由 `zql-ui-shell` 单测强制）；蓝色只用于主操作、焦点、开关、链接与数据区选中，不得用来染底色 |
| 边框、阴影与分隔 | 面板内分隔用 `border` / `border_subtle` `1px` 发丝线；浮层面板使用 `tokens.panel_shadow()`，弹层与命令面板统一使用单档 `tokens.popover_shadow()`（禁止 `shadow_lg`）；遮罩统一取 `tokens.overlay_scrim()`、透明色取 `ThemeTokens::transparent()`；侧栏与主面板之间通过 `6px` 缝隙拖拽调整（悬停与拖拽高亮 `2px` `primary`），工作区内部继续使用 `PaneResizer` |
| 壳层与控件刻度 | 壳层：`SHELL_INSET = 6px`、`SIDEBAR_HEAD_HEIGHT = 40px`、`SIDEBAR_CONN_ROW_HEIGHT = 36px`、`TAB_STRIP_HEIGHT = 40px`（内嵌 `TAB_PILL_HEIGHT = 28px`）、`STATUS_BAR_HEIGHT = 28px`、`FOOTER_BAR_HEIGHT = 32px`、`BREADCRUMB_HEIGHT = 32px`、`TOOLBAR_HEIGHT = 36px`（窄窗行内工具栏）、`PAGE_HEADER_HEIGHT = 52px`（管理页页头与吸底操作栏）、`WIDE_DOCK_BREAKPOINT = 1200px`；间距 `SPACE_*`：`2/4/6/8/12/16/24px`；图标 `ICON_*`：`12/14/16/20px`（工具栏与状态栏图标统一 `ICON_MD = 16`，行内/树/菜单图标 `ICON_SM = 14`）；徽标与键帽高度：`BADGE_HEIGHT = 18px`、`KBD_HEIGHT = 20px`；行高：`ROW_TREE = 26px`、`ROW_MENU = 30px`、`ROW_LIST = 36px`、`ROW_LIST_TWO_LINE = 52px`、`ROW_GRID = 28px`、设置行 `ROW_SETTING = 44px`（仅标题）/ `ROW_SETTING_TWO_LINE = 56px`（带说明）；控件仅 3 档高度：`CONTROL_SM = 24px`（工具栏/行内/图标按钮、分段控件、工具栏输入框）、`CONTROL_MD = 32px`（表单输入框、下拉框、表单按钮）、列表行 `36px`，**同一行内控件必须等高、等字号** |
| 圆角与弹层宽度 | 5 档圆角：`radius_xs = 3px`（徽标）/ `radius_sm = 4px`（键帽、小按钮）/ `radius_md = 6px`（输入框、按钮、菜单项、胶囊选中行）/ `radius_lg = 8px`（浮层、命令面板、提示框）/ `radius_panel = 10px`（壳层浮层面板、弹窗、无边框分组软卡）；表单抽屉 `460px`、浏览抽屉 `680px`、标准弹窗 `600px`、宽弹窗 `860px` |
| 字号层级 | `FONT_XS = 11`（**仅**徽标、键帽，不得用于可点击文字或正文）/ `FONT_SM = 13`（辅助信息、计数、元信息、行号）/ `FONT_MD = 14`（正文基线：树、菜单、表单、按钮、标签页）/ `FONT_LG = 15`（区块标题、空态主文案）/ `FONT_XL = 18`（管理页页头标题）；等宽 `FONT_MONO = 14`（SQL 编辑器、DDL、命令台，经 `theme.mono_font_size` 与 `active_mono_font()` 统一下发，禁止硬编码 `.font_family("monospace")`）；结果网格与表数据正文 `FONT_GRID = 13`（普通字符串用系统 UI 字体，数值/时间/UUID/JSON 用主题等宽字体）；无边框键帽统一使用系统 UI 字体以保证 `⌘⇧⌥↵` 与字母光学基线一致 |
| gpui-kit rem 基准 | `Root` 每帧以 `Theme::font_size` 重置窗口 `rem_size`，而 gpui-kit 全部内置组件（`Button`/`Input`/`Select`/`Tab`…）以 rem 计尺寸，故 `theme.font_size` **必须保持 `REM_BASE = 16`**，正文字号由工作台根节点 `.text_size(px(FONT_MD))` 显式下发。历史上把 rem 设为 `13` 会让所有内置控件静默缩到 `0.8125` 倍（`xsmall` 按钮仅 `9.75px`），这是旧版「字太小」的根因。尺寸映射：`.small()` = `14px` 文字 / `24px` 高（`CONTROL_SM`）；默认尺寸 = `14px` / `32px`（`CONTROL_MD`）；**`xsmall` 档位已淘汰**（由 `zql-ui-shell` 源码守卫测试强制） |
| 强调色与状态色 | 默认 `ThemeMode::Light`（中性灰底座 + 清透白浮层）+ 完整支持 `ThemeMode::Dark`（中性深灰浮层）；电光钴蓝主强调 `primary` 用于焦点环、主按钮、选中锚条与匹配高亮；6 类对象图标光谱 `object_table`/`object_view`/`object_matview`/`object_routine`/`object_trigger`/`object_sequence`；11 种数据库驱动品牌色 `ThemeTokens::dialect_accent(DbType)`；五维零撞色环境与安全语义 `PROD`（`danger`）/ `STAGING`（标签派生 `warning`）/ `TEST`（`env_test` 青蓝）/ `DEV`（中性灰 + `success` 在线点）/ `RO`（`readonly_accent` 靛紫） |
| 宽屏停靠规则 | 视口 `>= 1200px` 时，SQL、表数据、对象详情与可编程对象工作区将主操作同步到 `AppState::header_dock`，由 `HeaderDockView` 渲染在主面板标签行右侧并**隐藏行内重复工具栏**（次要工具统一纯图标 + Tooltip，主操作与危险操作保留图标 + 短文字）；`< 1200px` 时回退显示 `TOOLBAR_HEIGHT = 36px` 单行行内工具栏 |
| 选中、加载与耗时 | 树、列表与命令面板的选中行统一为 `tokens.selection_bg()`（`primary` 浅底）+ `selection_rail()`（`2px` 竖条，父级须 `.relative()`），**禁止**再叠加描边或阴影；仅选中时才出现的边框必须在常态以透明边框占位，避免 `1px` 抖动；系统设置与 Web 控制台左导航是静态位置列表，选中项仅用 `surface_active` 中性灰底，不加竖条、蓝色图标或加粗；行内/状态栏加载图标统一 `inline_spinner(色值)`，禁止静态 `LoaderCircle`；重新查询与翻页保留旧数据，叠加 `stale_content_overlay`（压暗 + 顶部细进度条 + 屏蔽点击），整页 `PanelLoading` 仅用于首次加载；耗时颜色统一 `elapsed_accent`（`SLOW_QUERY_MS = 1000`，低于为 `success`，达到为 `warning`） |
| 图标语义 | 格式化 `TextAlignStart`、Schema `Database`、表结构/设计器 `TableProperties`、结构对比 `GitCompare`、驱动 `Package`、手动事务 `Lock`；`Layers` 只表示「对象」集合；新增图标须同步登记到 `crates/zql-ui-workbench/src/assets.rs`（桌面 `ZqlExtraIcons` 与 WASM 全离线集合同时受单测扫描守卫） |
| 按钮与危险操作 | 工具栏/Dock/行内/图标按钮与工具栏输入框统一 `.small()`（`24px`）；表单输入框、下拉框与表单按钮使用默认尺寸（`32px`）；一组操作至多一个 `.primary()`；普通次要动作按钮全产品统一使用无边框中性灰填充 `.secondary()`（`button_secondary = surface_active`），`.outline()` 仅保留用于类输入框的下拉触发器（`DropdownSelect`、`connection_select_trigger`、`HeaderDock` 菜单与列选择器）；破坏性操作使用 `.danger()` 并收进 `…` 菜单底部或二次确认，不与「复制」等常用操作紧邻常驻；手动事务的「回滚 / 提交」只在 SQL 工作区横幅出现一处（Dock、行内工具栏与状态栏不再重复，命令面板保留键盘入口）；提交生产/无 `WHERE` 变更时走带 `3px` 顶部危险警示带的 `TypedConfirmationModal` |

### 关键场景参照

| 改动对象 | 现有参照 | 可观察验收条件 |
| --- | --- | --- |
| 浮层双面板与红绿灯定位 | `crates/zql-ui-workbench/src/workbench.rs`、`crates/zql-app/src/app.rs`、`crates/zql-web-app/src/entry.rs` | 无通栏标题栏与左侧图标轨；`app_bg` 底座配 `6px` 间距承托侧栏与主面板（`10px` 圆角、`panel_shadow`）；macOS 桌面红绿灯直嵌侧栏首行（`TRAFFIC_LIGHT_X/Y`），侧栏收起后自动在主面板标签行左侧留出安全区与展开按钮（安全区 `82px` 仅桌面 macOS 生效，非 macOS 与 Web 端由 `traffic_light_safe_width(caps.native_window_controls)` 统一取 `SPACE_MD`）；`PROD` 连接激活时主面板显式 `danger` 描边 + 顶部 `2px` 红线 |
| 侧栏资源树 | `crates/zql-ui-shell/src/explorer.rs`、`header.rs` | 侧栏首行 `40px` 拖拽区含侧栏开关 + 右侧刷新/`…` 对象树视图选项（展开/折叠、仅看收藏、显示注释、快速跳转，新建 SQL 由主标签栏 `+` 承接，全局工具收口至顶部「工具」菜单与 `⌘K`）；次行 `36px` 为数据库产品矢量图标连接切换器 + 右侧「★ 收藏连接」快捷筛选/一键收藏按钮（切换连接时自动切到连接配置默认 Schema）；过滤框与 Schema 下拉同为 `CONTROL_SM` 高；对象树 `26px` 行高（按需顶部「★ 收藏」分组、无前端截断阈值全量共享目录直出、`uniform_list` 虚拟列表渲染、本地过滤 `<= 2,000` 对象 0ms 即时 / `> 2,000` 对象 80ms 防抖、对象注释默认关闭且开启时按需异步回填 `list_object_remarks`、「表」分组右键新建表/刷新、具体表右键直达重命名/删除表、表节点可展开列树、对象名绝对优先于注释、悬浮式快捷操作栏常态零占位、整行 Tooltip 显示全称与注释），点击具体视图/物化视图/序列/触发器/存储过程/函数时聚焦打开对应单对象视图、`6px` 圆角胶囊选中、对象类型图标点缀色、系统 Schema 以 `text_muted` 弱化 |
| 轻胶囊标签栏、极简空态与透明状态栏 | `tab_strip.rs`、`status_bar.rs`、`workbench.rs` | `40px` 主面板顶栏（`surface_subtle` 柔和槽底 + 底边发丝线，标签胶囊高 `TAB_PILL_HEIGHT = 28px`、`FONT_MD`，系统设置与独立工作区工具标签直接展示清晰名称）：轻浮起胶囊标签（激活 `surface_raised` + `thumb_shadow` 6px 圆角、`PROD` 红点+红框警示，各 SQL 标签独立维护连接与 Schema，与侧栏解耦）、常驻 `+`、标签列表下拉 `⌄`、空白处可拖拽窗口、宽屏以 `16px` 发丝竖线衔接右侧 `HeaderDockView`；空态居中 `360px` 单列命令 + `zql_brand_emblem` 纯矢量品牌徽章 + 无边框键帽；底部 `28px` 透明无边线状态栏（左侧 `PROD`/`STAGING`/`TEST` 徽标或静默在线绿点 `DEV` + `RO` + 光标 + 方言 + 纯文字事务指示，右侧只读执行 Schema 指示 + 🔔 通知中心 / 🌙☀️ 深浅色切换 / ⚙ 系统设置直达） |
| 浮层、SQL 结果网格与工作区工具/设置 | `palettes.rs`、`modals.rs`、`result_grid.rs`、`drawer.rs`、`settings_panels.rs`、`connections_panel.rs`、`config_archive_panel.rs` | 所有弹窗、右侧抽屉与底部通知浮层统一经 `window_overlay` 提升至窗口视口顶层（优先级 `OVERLAY_WORKSPACE_PRIORITY < OVERLAY_ROOT_PRIORITY < OVERLAY_CONFIRM_PRIORITY < 100`，带 `125ms` `ease_out_quint` 入场过渡、统一 `guard_overlay_backdrop` 单层关闭守卫与背景 `on_click` 关闭，永不被分栏或标签栏裁切）；命令面板/对象检索宽 `560px`、`radius_lg`、`popover_shadow`（对象检索 `⌘P` 优先当前活动 SQL 页签共享目录、Top-80 缓存、`DropdownSelect::sm()` 类型筛选）；SQL 结果网格与表数据网格统一 `ROW_GRID = 28px`、`1px` 纵向列分隔线、首列常态右对齐等宽行号（悬停/选中平滑显露复选框）、数值列表头随单元格右对齐（`column_values_align_right`）、`NULL` 与布尔值常态为无底色文字（仅暂存修改保留琥珀底色）、底栏统一「左：行数与耗时，右：分页」、无抖动单格聚焦行内编辑（操作收入 `32px` 底栏）；连接管理与运维/数据工具作为独立全宽工作区标签页，系统设置左导航 `184px` 中性灰单层选中、页标题与内容共用 `880px` 居中列左边线，进入时自动收起资源侧栏（离开时恢复，`⌘B` 可随时切换） |

### 1.1 布局原则（所有页面强制）

1. **一个视图一个主操作**：`.primary()` 只出现一次，放在页头右侧或表单吸底操作栏右侧。
2. **页头单行化（无底部分隔线，副标题入 Tooltip）**：系统设置与独立管理工作区页头均只保留一行 `PAGE_HEADER_HEIGHT`（左：`FONT_XL` 标题，说明文字放入标题 Tooltip；右：必要时的活动连接徽标或操作按钮），不再画页头底部分隔线，禁止「标题 + 副标题 + 提示语 + 卡片标题」多层叠加，也不在管理页展示与本页无关的当前连接徽标。
3. **无边框分组软卡与外部静音标题（全产品统一，禁止嵌套套娃）**：全产品设置页、表单页与管理页统一采用无边框 `surface_subtle` + `radius_panel`（`10px`）软卡（`settings_card` / `section_card` / `settings_list`）+ 外部静音分组标题 `section_group` / `settings_group`（分组名为卡片外的 `FONT_SM` `text_muted` 小字，可选辅助说明放在卡片外底部，行间保留单一 `1px` 分隔线，禁止卡片外描边与内部标题底横线），`centered_content` 默认分组间距 `SPACE_2XL`，卡片内部输入框与下拉控件使用对比清晰的输入槽（`control_well_bg`），**禁止在分组卡片内再套带边框的子卡片或给 `Switch` 套输入框外框**；主从分栏两窗格之间只用 `1px` 发丝线。
   - **纯设置行控件细则**：纯设置页（通用 / 外观 / 格式化 / 快捷键 / 关于）与开关行统一使用 `setting_row` / `setting_row_with_action`；设置行下拉使用无边框 `styled_plain_select` + `plain_select_slot`（右对齐文字 + 上下箭头，聚焦或展开时仍显示 `primary` 边框），多列表单下拉使用 `styled_form_select`；「恢复默认」仅在值被修改后出现在标题或分组名旁；说明文字只写用户需要知道的信息，不写「即时生效」之类的默认行为。
4. **表单统一栅格**：label 在上（`FONT_SM` `text_secondary`），控件 `CONTROL_MD`；同一表单统一两列栅格（端口等短字段可占窄列），按「基本 → 连接 → 认证 → 安全 → 组织 → 高级（可折叠）」等语义分区；保存/提交放在**吸底操作栏**（左次要动作，右「取消 + 主操作」），测试/校验结果以内联横幅显示在操作栏上方。
5. **值选择与筛选统一采用 `zql-ui-shell` 双轨下拉体系**：全产品所有值选择、模式切换与筛选控件统一使用下拉菜单，**禁止**使用左右分段、单按钮循环切换或平铺大量文字按钮：
   - **轨道 A（表单 `32px` / 可搜索长列表）**：使用 `gpui_kit::component::select::Select` + `zql_ui_shell::{PlainSelectItem, ToneSelectItem, styled_form_select}`（`CONTROL_MD = 32px`、`FONT_MD = 14px`，暗色模式自动应用 `control_well_bg`，支持 `SelectTone::Danger`/`SemanticDot` 警示色点与危险态红框触发器，默认与触发器等宽不硬编码过窄 `menu_width`，紧邻父容器禁止套 `.overflow_hidden()`）；
   - **轨道 B（紧凑 `24px` 工具栏 / 动态行 / 弹窗 / 宽屏 Dock）**：使用 `zql_ui_shell::DropdownSelect`（声明式无状态，`DropdownSize::Sm = 24px` / `Md = 32px`、`DropdownOption`、`DropdownTone::Normal`/`Accent`/`Danger`/`SemanticDot`/`Tinted`，外包 `min_w_0` 支持 `.full_width()`、`menu_min_width >= 184px` 与文本截断）；宽屏 `HeaderDockView` 通过 `AppState::set_header_dock_with_menus` / `HeaderDockMenuItem` 渲染同款下拉菜单；
   - **`SegmentedControl` 仅保留用于二级子标签页导航**（如管理工作区多子页签、表设计器/对象详情/SQL 结果区/SQL 历史子标签页等），不再用于值选择或筛选。
6. **安全语义显式表达**：环境、只读、生产确认等字段必须有明确 label 与说明文字，开关语义与状态一致（如「只读连接」开关，打开 = 只读），禁止「方框图标 + 允许写入」这类易反读的表达。
7. **行内操作克制**：列表行常态只保留 `…` 菜单与已启用的状态标记（如已收藏星标），高频操作在悬停或选中时以透明度显露（保留占位，避免跳动），其余收进 `…` 菜单；危险操作置于菜单底部并使用 `danger` 色。
8. **同一概念单一可编辑入口**：如执行 Schema 只在面包屑处可编辑，状态栏仅展示；侧栏浏览 Schema 需与执行 Schema 语义区分。
9. **空态与加载态**：空态居中、图标 `ICON_LG` + `FONT_LG` 主文案 + `FONT_SM` 次文案；空结果不占据大面积空白（结果区无结果时收起为引导条）。
10. **文字截断**：长连接名、表名、URL 必须 `.truncate()` 并给出 tooltip；列表副行展示精简信息（如 `类型 · host:port/db`）而非完整 JDBC URL。
11. **快捷键提示取值**：界面上的键帽必须取 `AppState::effective_shortcut_display(id)`（随自定义绑定与平台修饰键变化，空值不渲染），禁止写死 `⌘K` 等字面量。

### 1.2 多语言（i18n）开发、热切换与防溢出规范

1. **三语词典 `src/i18n/` 分域自治**：
   - 每个 UI crate（`zql-ui-shell`、`zql-ui-sql`、`zql-ui-table`、`zql-ui-mgmt`、`zql-ui-workbench`、`zql-web-app`、`zql-app`）在自身 `src/i18n/`（或 `src/i18n.rs`）内使用 `zql_core::define_messages!` 维护分域编译期静态词典，搭配强类型插值与 `zql_core::i18n::en_plural` 复数格式化函数；
   - **禁止拼接零散动词片段**（必须写成完整三语整句，避免英文语序错位）；繁体统一使用台湾技术术语（資料庫、資料表、欄位、資料列、主鍵、外鍵、索引、連線、查詢、交易、匯出、匯入、預存程序、觸發程序、檢視表、唯讀、正式環境、偏好設定等）；
   - 生产源码禁止残留裸中文（由 `assert_messages_valid`、动态格式化函数英文 `!contains_cjk` 单测及全仓裸中文守卫强制检查）；
   - 所有本地化 `InputState` / `TextareaState` 须按 `app_state.read(cx).locale()` 初始化 placeholder 并订阅 `WorkbenchEvent::LanguageChanged(locale)` 调用 `set_placeholder(..., window, cx)` 热更新；自定义 `SelectItem`、表格委托（`SqlResultTableDelegate` / `EditableTableDelegate`）、`HeaderDock`、编辑器诊断/补全与 `ExplorerWatchFingerprint` / `ExplorerTreeCacheKey` 均须感知 `locale` 变化。上游内置控件经 `gpui_kit::component::set_locale(locale.code())` 同步（`gpui-component 1.0.0` 仅 `zh-TW` 下 `Input.Whole Word` 与 `Table.SortPriority` 两项上游回退英文）。
2. **双轨下拉体系、6 处浮层单层关闭守卫与 `Esc` 键位兜底分层**：
   - **双轨下拉落地约束**：
     - 轨道 A 表单下拉（如连接环境/SSH 认证、备份/恢复/迁移策略、表导入格式/冲突策略、大 SQL 文件事务与结束动作等）统一使用 `CONTROL_MD = 32px` 的 `gpui_kit::component::select::Select` + `PlainSelectItem`/`ToneSelectItem` + `styled_form_select`（紧邻父容器**禁止套 `overflow_hidden()`** 防弹层裁切）；各 `SelectState` 须监听 `WorkbenchEvent::LanguageChanged` 刷新三语选项并保持当前选中值；系统设置各下拉使用同一 `Select` 状态，仅触发器换为无边框的 `styled_plain_select`；界面语言按 `LanguagePreference::ALL` 展示 4 项（跟随系统括号内标出 OS 命中语种 + 简体中文 / 繁體中文 / English）。
     - 轨道 B 紧凑/动态行/Dock 下拉（如 `obj-search-filter`、MCP Agent 4 级权限直选、SQL 命令窗口遇错策略、结果网格列筛选逻辑、查询构建器逻辑与排序方向、表设计器/新建表索引类型、可编程对象大类与状态筛选等）统一使用 `DropdownSelect`（`Sm = 24px` / `Md = 32px`，危险项在菜单与触发器均保留 `Danger` 警示）或 `HeaderDockMenuItem`。
   - **统一单层关闭守卫 `guard_overlay_backdrop`（覆盖全部 6 处 `window_overlay`）**：
     - 全仓全部 6 处 `window_overlay` backdrop——① `overlays.rs::ModalShell`、② `overlays.rs::DrawerShell`、③ `status_bar.rs::BackgroundTasksPopoverView`、④ `palettes.rs::ObjectSearchModal`、⑤ `palettes.rs::CommandPaletteModal`、⑥ `modals.rs::TypedConfirmationModal`——均统一接入 `zql_ui_shell::guard_overlay_backdrop`；
     - 守卫通过 `capture_any_mouse_down` 捕获左键按下瞬间的 `GlobalState::is_in_deferred_context(cx)` 快照，并在 `CloseModal` / `"escape"` / backdrop `on_click` 处拦截：保证内层 `Select` / `DropdownSelect` / `PopupMenu` 展开时，首次按 `Esc` 或点击外层遮罩仅收起下拉弹层，再次操作才关闭外层弹窗/抽屉。
   - **`Esc` 键位优先级分层与全局兜底**：`crates/zql-ui-shell/src/shortcuts.rs` 将全局兜底动作 `view.close_modal`（`CloseModal`）归入 `fallback_bindings`（按 `fallback_bindings` → `preserved` → `shell_bindings` 注册）；同时 `crates/zql-ui-workbench/src/workbench.rs::close_topmost_modal` 与 `crates/zql-ui-workbench/src/global_shortcuts.rs` 的全局 `CloseModal` 入口均在首行校验 `if GlobalState::is_in_deferred_context(cx) { return; }`，桌面与 Web 兜底焦点位于浮层 backdrop 之外时按 `Esc` 也不会误关外层弹窗。
3. **严禁中文子串业务逻辑**：
   - 禁止通过展示文案中的中文子串（如 `contains("运行")`、`contains("失败")`、`starts_with("正在")`、中文 `.replace(...)`）推导运行状态、错误分类、徽标语义色或 UI 行为分支；
   - 一律使用显式结构化枚举或机器错误码：`HeaderDock` 使用 `DockBadgeTone` + `set_header_dock_with_tone`，大文件与导出弹窗分别使用 `FileStatusNotice` / `ExportPhase`，断连与 `501` 诊断优先基于 HTTP 状态码与结构化 `ErrorCode` / 原生驱动错误码（如 `ORA-17008`、`08006`）。
4. **英文宽屏 `HeaderDockView` 短动词与窄屏图标收口**：
   - 宽屏（`>= 1200px`）`HeaderDockView` 的英文主操作与危险操作统一使用极短动词（如 `Run`、`Stop`、`Cancel`、`Commit (N)`、`Rollback`、`Discard`、`Save`、`Read-only`）；`badge_text` 保持紧凑格式（如 `Tx (3) · 1.2s`、`Ln 7`）并约束 `max_w(220px)` + `.truncate()` + Tooltip；
   - 窄屏（`< 1200px`）行内工具栏将次要按钮（格式化、历史、片段、执行计划、导出、刷新、导入、表结构、清空日志等）收口为纯图标 + 完整 Tooltip，避免英文按钮在 `overflow_hidden` 内被裁切；
   - 弹出菜单与窄列预留英文宽度：`PopupMenu.min_w` 不低于 `184px`（含快捷键或长项放宽至 `200–320px`）；表设计器/列详情等固定窄列表头英文使用通用缩写（`#` / `PK` / `NN` / `AI` / `NULL`）并补 `.truncate()` 与 Tooltip；状态栏采用紧凑英文格式（`Ln 1, Col 1 (Sel 5)`、`Tx · 3`）。
5. **严禁通过缩小字号迁就英文长度**：
   - 任何界面均**禁止通过调小字号或引入 `.xsmall()` 来塞下长英文文案**（始终守住 `REM_BASE = 16`、`FONT_MD = 14`、可交互文字 `>= FONT_SM = 13`、中文字号 `>= FONT_XS = 11`）；遇到英文偏长时，须通过精简短动词、放宽容器/菜单宽度、收口次要按钮为图标 + Tooltip 或合理 `.truncate()` + Tooltip 解决。
6. **繁中/简中 `FontFallbacks` 跨平台说明（含 Linux Fontconfig 限制）**：
   - `WorkbenchRootView` 根节点按当前生效 `Locale` 注入 `.font_fallbacks(gpui::FontFallbacks::from_fonts(...))`：
     - `Locale::ZhTw`：macOS `["PingFang TC", "Hiragino Sans CNS"]`，Windows `["Microsoft JhengHei UI", "Microsoft JhengHei"]`；
     - `Locale::ZhCn`：macOS `["PingFang SC"]`，Windows `["Microsoft YaHei UI", "Microsoft YaHei"]`；
     - `Locale::En`：沿用默认系统字体回退。
   - **Linux 平台限制**：`gpui 0.3.0` 在 Linux 下的 CJK 字体回退受系统 Fontconfig 规则主导，显式 `FontFallbacks` 无法覆盖宿主缺失的字体或系统级匹配优先级；Linux 下的简/繁中字形一致性需依赖系统正确安装 Noto Sans CJK 等字体并配置 Fontconfig。

---

## 2. `gpui-kit 1.1.0`（`gpui 0.3.0`）跨端避坑、统一规范原语与高频 API 备忘

根 `Cargo.toml` 锁定 `gpui-kit = { version = "1.1.0", default-features = false, features = ["gpui-pre", "component", "assets"] }`（跨端纯 Rust 基线；桌面非 `wasm` 目标按需附加 `tree-sitter` 与 `x11`，WASM 严禁启用 `tree-sitter`/`x11`/`web-threads`；SQL 编辑器统一由纯 Rust `zql_ui_shell::configure_sql_editor` / `SqlHighlightHandle` 提供 11 方言增量高亮，不启用 `tree-sitter-sql`；无头测试用 `features = ["test-support"]`）。

### 2.0a 跨端 WASM 铁律（`zql-ui-shell` / `sql` / `table` / `mgmt` / `workbench` / `web-app`）

- **零原生后端与阻塞 I/O**：全部共享 UI crate 生产源码禁止出现 `tokio::`、`std::time::Instant`、`rusqlite::`、`reqwest::`、`zql_store`、`zql_engine`、`zql_ops` 或 `prompt_for_paths`/`prompt_for_new_path`；`std::fs` 在 `wasm32` 目标路径下同样严格禁用（仅 `zql-ui-mgmt` 的桌面本机 IDE MCP 配置文件写入 `mcp_clients.rs` 与系统时区探测 `backup_panel.rs` 保留在 `#[cfg(not(target_family = "wasm"))]` 条件编译内），由各 crate 源码守卫单测与 `cargo clippy -p zql-ui-workbench -p zql-web-app --target wasm32-unknown-unknown -- -D warnings` 强制兜底；统一经 `zql_client::WorkbenchClient`、`PlatformBridge`、`zql_client::time::Instant` 与 `cx.background_executor().timer` 完成异步、定时与文件交互。
- **Web 字体与 IME 光标追踪**：`WebPlatform` 启动时字体库为空，`zql-web-app` 必须先并行加载 `assets/fonts/{Inter-Regular,NotoSans-Regular,FiraMono-Medium}.ttf` 并经 `cx.text_system().add_fonts(...)` 注册，配合 `CanvasFontFallback::EmojiAndCjk` 与 `patches/gpui_platform_web` 补丁确保拉丁/等宽排版清晰、CJK/Emoji 无缺字且浏览器中文 IME 候选框跟随光标。
- **Web 浏览器快捷键冲突规避**：`register_keybindings_for_platform(..., is_web: true, cx)` 自动为被浏览器保留的快捷键注册备选组合（如 `alt-,`、`alt-w`、`alt-shift-t`），同时在 `LoginGateView` 激活时静默全部工作区快捷键。
- **能力探测驱动功能显隐**：凡涉及本机文件系统、目录浏览、本机 IDE MCP 配置文件写入或桌面自更新的控件，统一按 `app_state.capabilities()`（`is_web` / `local_filesystem` / `local_mcp_client_config` / `native_window_controls`）裁剪显隐，不在 Web 端暴露死按钮。

### 2.0 `zql-ui-shell` 统一规范组件层（跨 UI Crate 强制复用）

`zql-ui-sql`、`zql-ui-table`、`zql-ui-mgmt` 禁止横向互依，也禁止各自重复造轮子，以下通用控件统一从 `zql_ui_shell` 引入：
- **主题同步（140/140 全量色槽 + `focus_ring = false`）**：`apply_theme_colors` 与 `apply_gpui_theme_state` 全量映射 `gpui-kit` `ThemeColor` 全部 140 个字段并关闭 `theme.focus_ring`（避免 `.overflow_hidden()` 裁切 3px 外扩焦环），同时校准暗色 `theme.colors.input` 以消除 `input_background()` 的半透明灰雾。由 `zql-ui-shell` 源码守卫测试强制防退化。
- **图标与工具栏按钮**：统一使用 `zql_icon_button(id, icon)` / `zql_tool_button(id, icon, label)`（基于 `Button::ghost().small().compact()`、`CONTROL_SM = 24px`、统一 `ICON_SM = 14px`、静息 `text_secondary` / 悬停 `text`），禁止裸 `div()` 手写图标按钮。
- **双轨下拉组件**：值选择/模式切换/筛选统一采用 `zql_ui_shell::select` 导出的双轨下拉原语——轨道 A（表单 `32px` / 可搜索长列表）复用 `PlainSelectItem<T>`、`ToneSelectItem<T>`、`SelectTone` 与 `styled_form_select`（系统设置页复用同一 `SelectState`，触发器采用无边框 `styled_plain_select` + `plain_select_slot`）；轨道 B（紧凑 `24px` / 动态行 / 弹窗）复用无状态声明式 `DropdownSelect`、`DropdownOption`、`DropdownSize`、`DropdownTone`，宽屏 `HeaderDockView` 经 `set_header_dock_with_menus` / `HeaderDockMenuItem` 提供下拉菜单。
- **分段控件（仅限二级子标签页导航）**：`SegmentedControl`（`SegmentedSize::Sm`/`Md`、`SegmentedTone::Normal`/`Accent`/`Danger`/`SemanticDot`/`Tinted`，内置 keyed `track_focus` + 键盘回车/空格触发与统一 `.on_click()`，旧 `segmented_trough`/`segmented_text_item` 已退役）**仅保留用于二级子标签页导航**，禁止用于值选择或筛选。
- **单轨顶层浮层壳与统一单层关闭守卫（严禁混用 `gpui-kit Dialog/Sheet`）**：全仓弹窗与抽屉统一坚守单轨 `window_overlay`（`OVERLAY_WORKSPACE_PRIORITY=4 < OVERLAY_ROOT_PRIORITY=6 < OVERLAY_CONFIRM_PRIORITY=9 < POPUP_PRIORITY=100 < TOOLTIP_PRIORITY=200`），使用 `ModalShell` / `DrawerShell`（统一 52px 页头、主体、52px 吸底操作栏、125ms 过渡）；全部 6 处 `window_overlay` backdrop 统一接入 `guard_overlay_backdrop`（由 `zql-ui-shell` 源码守卫测试强制防退化）并配 `crates/zql-ui-workbench/src/workbench.rs::close_topmost_modal` 的 `GlobalState::is_in_deferred_context` 全局兜底；导出与乐观并发冲突弹窗复用 `render_export_modal` / `render_conflict_modal`。
- **卡片、表单、工具栏、表头、分割线、连接选择器与 18px 徽标**：统一使用 `zql_ui_shell` 导出的 `section_group`/`settings_group`/`settings_list`/`setting_row`/`setting_row_with_action`（外部静音分组标题 + 无边框 `10px` 软卡与标准行）、`settings_card`/`section_card`/`form_section`/`group_header`/`modal_header`/`action_bar`/`callout_box`/`callout_row`/`form_row`/`form_cell`/`field_label`/`labeled_field`/`readonly_field_box`/`workspace_toolbar`/`sub_toolbar`/`panel_toolbar`/`table_head_strip`/`metadata_row`/`list_row`/`flat_row`/`diff_line_row`、`hairline_v`/`hairline_h`/`hairline_h_subtle`（基于 `gpui-kit Separator`）、`progress_bar`（基于 `gpui-kit Progress`）、`connection_select_trigger`（实时读主题绘制方言 SVG + 环境徽标），以及严格 `BADGE_HEIGHT = 18px` 的 `tinted_badge`/`neutral_badge`/`mono_code_badge`/`task_kind_badge`。
- **禁止链式双 `.border_color()` 覆盖**：GPUI 单元素仅存单一 `border_color`，需要淡色外框 + 左侧色轨时必须使用 `.relative()` 外框 + 内部 `.absolute().left_0().top_0().bottom_0().w(px(2.0))` 独立色轨元素。

### 2.1 必踩坑与 0.2.x → 0.3.0 / 1.x 破坏性变更

1. **入口与资源**：`gpui 0.3.0` 不再提供 `Application::new()`，必须使用 `gpui_kit::application().with_assets(gpui_kit::assets::AllAssets)`（默认 `Assets` 仅嵌入 107 个图标，使用全量 `assets::IconName` 必须挂载 `AllAssets` 或 `icon_assets!`），否则图标空白；初始化调用 `gpui_kit::init(cx)`。
2. **窗口异步打开与自动 `Root`**：`gpui_kit::open_window(...)` 返回 `Task<Result<...>>`，必须 `.detach()` 或 `.detach_and_log_err(cx)`（丢弃 Task 会取消开窗）；且它已自动包裹 `Root`，**禁止重复套 `Root::new`**，也不再存在手动 `Root::render_dialog_layer` 等方法（由 `RootPlugin` 自动渲染弹层与通知）。
3. **单一实体模型**：已移除 `Model<T>` / `View<T>` / `ViewContext<T>`，全仓统一为 `Entity<T>`、`App`、`Window`、`Context<T>`。
4. **`actions!` 宏**：仅依赖 `gpui-kit` 时，必须使用 **`gpui_kit::actions!`**（不要写 `gpui::actions!`），确保展开到 `$crate::Action`。
5. **文本控件拆分**：单行 `Input` 用 `Entity<InputState>`、多行 `Textarea` 用 `Entity<TextareaState>`、代码/SQL 编辑器 `Editor` 用 `Entity<EditorState>`（SQL 编辑器统一通过 `zql_ui_shell::configure_sql_editor(state, db_type)` 或 `SqlHighlightHandle` 绑定纯 Rust 方言增量高亮器，`.language("json")` 自动使用 `tree-sitter` 内置 JSON 高亮）。
6. **数据表重命名**：虚拟化大表必须使用 **`table::DataTable::new(&table_state)`**（`table::Table` 在 1.0.0 中是静态声明式布局表）。
7. **下拉与主题更新**：`Select` 使用 `searchable_list::{SearchableListDelegate, SearchableVec}`；修改主题状态必须用 `Theme::update(cx, |theme| ...)`，避免直接改 `Theme::global_mut`。
8. **弹窗闭包的实体生命周期**：`window.open_dialog(cx, move |dialog, window, cx| ...)` 是**可重复执行的渲染闭包**，所有 `InputState`/`SelectState` 必须在调用 `open_dialog` 之前创建并捕获其 `Entity` 句柄。
9. **图标目录差异**：全量 1,829 个 Lucide 图标位于 `gpui_kit::assets::IconName`（`component::IconName` 仅 107 个子集）。注意常见缺失别名：`X` → `component::IconName::Close` 或 `assets::IconName::CircleX`；`Trash2` → `Trash`；`Filter` → `ListFilter`；`History` → `Clock`；`CircleHelp` → `Info` / `BookOpen`。

### 2.2 高频组件最小用法速查

- **滚动与虚拟列表**：引入 `ScrollableElement`，直接用 `.overflow_y_scrollbar()` / `.overflow_x_scrollbar()`；定高虚拟列表用 `gpui_kit::uniform_list(...)`，变高用 `v_virtual_list(...)`。
- **右键与下拉菜单**：`ContextMenuExt::context_menu` 与 `DropdownMenu::dropdown_menu`，配合 `PopupMenu` / `PopupMenuItem`。
- **弹层与轻提示**：业务弹窗/抽屉统一使用 `zql_ui_shell::{ModalShell, DrawerShell}`（单轨 `window_overlay` 优先级 `4 < 6 < 9 < 100`，严禁混用 `window.open_dialog`/`open_sheet_at` 盖死 `TypedConfirmationModal`）；瞬态轻提示可使用 `window.push_notification`。
- **剪贴板与快捷键提示**：`cx.write_to_clipboard(ClipboardItem::new_string(...))`、`Kbd::label("⌘↵")`。

### 2.3 GPUI Taffy 布局常见陷阱

GPUI 底层 Taffy Flexbox 默认 `min-width: auto` 且 `overflow: visible`，缺少约束会导致静默裁切或挤出视口：
- 所有可伸缩列/工具栏容器（`flex_1()`）必须配套 **`.min_w_0()` 与 `.overflow_hidden()`**（纵向伸缩容器配套 `.min_h_0()`）。
- 固定高度顶栏、工具栏、底部分页条与状态栏必须加 **`.flex_shrink_0()`**，防止内容增多时被压扁。
- 长连接名、长 Schema 名或表名容器必须加宽度上限（如 `.max_w(px(...))`）与 `.truncate()`。
- 避免内层子视图重复声明与外层容器相同的固定 `.w(...)` 或重复 `.border_r_1()`。
- 单行 `Input::h` 与 `DataTable` 行头/单元格遮罩避坑：`gpui-kit` 中 `Input::h` 仅对多行输入生效，单行紧凑输入框与 `CONTROL_SM = 24px` 按钮同行对齐时，使用 `.small()` 或置于 `h(px(CONTROL_SM))` 凹槽容器内配 `.py_0().appearance(false)`；`DataTable` 的 `TableState` 开启 `cell_selectable(true)` 时需显式 `.row_header(false)`，否则 `#` 行号列左侧会多出一列窄空白列；`DataTable` 选中单元格是在 `render_td` **之后**叠涂 `.absolute().inset_0().bg(theme.tokens.table_active)`，故 `Theme::update` 中 `table_active`（及 `list_active`）必须使用半透明着色（`ThemeTokens::table_active_tint`，`alpha <= 0.25`），禁止赋值为不透明色块遮蔽单元格文本。

---

## 3. 视觉与交互验收清单

写 UI 需求、评审或做收口验收时，使用「**对象 + 可量测条件 + 现有参照**」，按改动范围逐项核对：

1. **明确运行环境**：记录提交基线、平台、窗口尺寸（含 `>=1200px` 宽屏与 `<1200px` 窄窗）、主题（`ZQL_THEME=light` 与 `dark`）及界面语言（`ZQL_LANG=zh-CN` / `zh-TW` / `en` 或 `ZQL_VISUAL_SCRIPT` `lang:<tag>`）。
2. **遍历状态清单**：
   - 无连接空态、空结果集（无多余筛选/分页条）、加载态、错误态（不用空列表掩盖错误）、生产/只读确认弹窗；
   - 长连接名 / 长表名截断、宽窄窗口切换、分栏拖拽调整与溢出滚动；
   - 三语热切换与排版：系统设置语言下拉展开后按 `Esc` 仅收起下拉不误关设置页；切换 `zh-CN` / `zh-TW` / `en` 后原生菜单、系统托盘、标签页、输入框占位符、网格右键菜单与 `HeaderDock` 均即时更新且无英文裁切溢出、无残留裸中文，繁中字形清晰无异体混排；
   - SQL 智能补全在首行、窗口中部、底部和滚动后均避开光标所在行。检查上下键选中行始终可见，Tab、回车和鼠标单击仅替换一次，Esc、移动光标与失焦收起菜单，Ctrl+空格可重新触发。检查侧栏无截断全量展示、表注释开关默认关闭且开启后按需异步回填、多 SQL 页签跨连接/跨 Schema 独立补全与 `MetadataInvalidated` 作用域隔离（后台页签在 `S2` 执行 DDL 不覆盖左侧 `S1` 树），以及弹窗/抽屉内嵌双轨下拉菜单按 `Esc` 与点击遮罩均严格单层关闭。
   - 核心快捷键（`⌘↵`、`⌘⇧F`、`⌘B`、`⌘K`、`⌘P`、`⌘S`、`Esc` 关闭浮层后焦点恢复）。
3. **以真实桌面宿主为准**：最后一次代码修改后必须运行真实 `zql-app` 窗口核验交互与渲染；纯单元测试通过或仅静态读代码**不得宣称桌面视觉验收通过**。
4. **脱敏与诚实记录**：截图与演示仅使用隔离 `ZQL_HOME` 与模拟 SQLite 数据，不暴露真实库名、连接串、凭据或业务正文；交付时明确区分「通过 / 不通过 / 阻塞 / 未执行」。
