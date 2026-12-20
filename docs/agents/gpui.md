# GPUI 开发、API 避坑与视觉验收规范

**触发条件：新增或修改 `zql-ui-shell`、`zql-ui-sql`、`zql-ui-table`、`zql-ui-mgmt`、`zql-app` 的视图、主题变量、布局、快捷键、弹窗或交互反馈。** 按根 [AGENTS.md](../../AGENTS.md) 在修改前先读 [PRODUCT.md](../../PRODUCT.md) 与本文；本流程与根指南同等效力，不得降低根红线。

---

## 1. 视觉词汇、设计变量与组件参照

所有颜色、字号与尺寸统一取自 `crates/zql-ui-shell/src/theme.rs`，**禁止硬编码孤立色值或小于 `11px` 的中文字号**：

| 维度 | ZQL 统一约束与检查点 |
| --- | --- |
| 表面层级 | 外壳（标题栏、图标轨、标签底槽、全宽状态栏）`app_bg`；主画布 `surface`；侧栏/子栏/表头 `surface_subtle`；浮层/命令面板 `surface_raised`；中性悬浮 `surface_hover`；中性选中 `surface_active` |
| 边框与分隔 | 主分隔 `border`，网格内线 `border_subtle`；`PaneResizer` 采用 `1px` 视觉发丝线 + `5px` 透明命中热区（hover 高亮 `2px` `primary`），禁止粗实色条与双边框叠画 |
| 壳层尺寸 | 一体化透明标题栏 `HEADER_HEIGHT = 38px`、平切标签栏 `TAB_STRIP_HEIGHT = 32px`、全宽状态栏 `STATUS_BAR_HEIGHT = 24px`、左侧图标轨 `ACTIVITY_RAIL_WIDTH = 36px`、SQL 面包屑 `BREADCRUMB_HEIGHT = 26px`、宽屏停靠断点 `WIDE_DOCK_BREAKPOINT = 1200px` |
| 圆角与弹层宽度 | 4 档精密圆角：`radius_xs = 2px` / `radius_sm = 3px` / `radius_md = 4px` / `radius_lg = 6px`（面板分割 `0px`）；表单抽屉 `460px`、浏览抽屉 `680px`、标准弹窗 `600px`、宽弹窗 `860px` |
| 字号层级 | `FONT_XS = 11` / `FONT_SM = 12` / `FONT_MD = 13`（正文基线）/ `FONT_LG = 14` / `FONT_XL = 16`；保障中文字体清晰可读 |
| 强调色与状态色 | 默认 `ThemeMode::Dark`（炭黑精密）+ `Light`（冷白工程纸）；主强调 `primary`；语义色 `success` / `warning` / `danger`；`text_muted` 用于 `NULL`/行号/弱提示；图表严格沿用 `chart_series` 8 色色盲友好顺序，不得重排 |
| 宽屏停靠规则 | 视口 `>= 1200px` 时，SQL、表数据、对象详情、可编程对象与 ER 图工作区将主操作同步到 `AppState::header_dock` 并**隐藏行内重复工具栏**；`< 1200px` 时回退显示 `34px` 单行行内工具栏 |
| 按钮与危险操作 | 一组操作至多一个 `.primary()`；破坏性操作使用 `.danger()`，并在提交生产/无 `WHERE` 变更时走带 `3px` 顶部危险警示带的 `TypedConfirmationModal` |

### 关键场景参照

| 改动对象 | 现有参照 | 可观察验收条件 |
| --- | --- | --- |
| 一体化顶栏与连接切换 | `crates/zql-ui-shell/src/header.rs` | `38px` `TitleBar`（macOS 红绿灯直嵌左侧）；左侧为侧栏开关 + 路径式 `连接 [PROD] / Schema` 选择器；中间 `HeaderDock` 居中收敛；右侧为 `⌘K` 触发芯片、后台任务、错误数与主题开关 |
| 左侧图标轨与资源树 | `activity_rail.rs`、`explorer.rs` | `36px` `ActivityRailView` 切换对象树/连接速切与运维标签；对象树顶部为 `32px` Schema/操作栏 + 单行过滤，下方为可折叠多分组对象树（`24px` 高密度行，中性 `surface_active` + 左侧 `2px` 强调条） |
| 平切标签栏与全宽状态栏 | `tab_strip.rs`、`status_bar.rs` | `32px` 平切标签（活动标签直连 `surface` 画布 + 顶部 `2px` 指示条，`PROD` 连接标签呈危险红）；`24px` 全宽底部状态栏，最左侧为高对比 `PROD`/`TEST`/`DEV` + `RO` 环境色块 |
| 原生管理工作区标签 | `crates/zql-ui-mgmt/src/drawer.rs` | 以 `DocumentTabId::Management` 原生标签页承载（无黑幕遮罩）；左侧 `172px` 4 分组导航 + 右侧 `34px` 分区标题与下划线子标签 |

---

## 2. `gpui-kit 1.0.0`（`gpui 0.3.0`）避坑与高频 API 备忘

根 `Cargo.toml` 锁定 `gpui-kit = { version = "1.0.0", default-features = false, features = ["gpui-pre", "component", "assets", "tree-sitter-sql"] }`（含 `runtime_shaders`，无须完整 Xcode；无头测试用 `features = ["test-support"]`）。

### 2.1 必踩坑与 0.2.x → 0.3.0 / 1.0.0 破坏性变更

1. **入口与资源**：`gpui 0.3.0` 不再提供 `Application::new()`，必须使用 `gpui_kit::application().with_assets(gpui_kit::assets::Assets)`，否则图标空白；初始化调用 `gpui_kit::init(cx)`。
2. **窗口异步打开与自动 `Root`**：`gpui_kit::open_window(...)` 返回 `Task<Result<...>>`，必须 `.detach()` 或 `.detach_and_log_err(cx)`（丢弃 Task 会取消开窗）；且它已自动包裹 `Root`，**禁止重复套 `Root::new`**，也不再存在手动 `Root::render_dialog_layer` 等方法（由 `RootPlugin` 自动渲染弹层与通知）。
3. **单一实体模型**：已移除 `Model<T>` / `View<T>` / `ViewContext<T>`，全仓统一为 `Entity<T>`、`App`、`Window`、`Context<T>`。
4. **`actions!` 宏**：仅依赖 `gpui-kit` 时，必须使用 **`gpui_kit::actions!`**（不要写 `gpui::actions!`），确保展开到 `$crate::Action`。
5. **文本控件拆分**：单行 `Input` 用 `Entity<InputState>`、多行 `Textarea` 用 `Entity<TextareaState>`、代码/SQL 编辑器 `Editor` 用 `Entity<EditorState>`（启用 `tree-sitter-sql` 特性后 `.language("sql")` 与 `.language("json")` 自动接入语法高亮）。
6. **数据表重命名**：虚拟化大表必须使用 **`table::DataTable::new(&table_state)`**（`table::Table` 在 1.0.0 中是静态声明式布局表）。
7. **下拉与主题更新**：`Select` 使用 `searchable_list::{SearchableListDelegate, SearchableVec}`；修改主题状态必须用 `Theme::update(cx, |theme| ...)`，避免直接改 `Theme::global_mut`。
8. **弹窗闭包的实体生命周期**：`window.open_dialog(cx, move |dialog, window, cx| ...)` 是**可重复执行的渲染闭包**，所有 `InputState`/`SelectState` 必须在调用 `open_dialog` 之前创建并捕获其 `Entity` 句柄。
9. **图标目录差异**：全量 1,829 个 Lucide 图标位于 `gpui_kit::assets::IconName`（`component::IconName` 仅 107 个子集）。注意常见缺失别名：`X` → `component::IconName::Close` 或 `assets::IconName::CircleX`；`Trash2` → `Trash`；`Filter` → `ListFilter`；`History` → `Clock`；`CircleHelp` → `Info` / `BookOpen`。

### 2.2 高频组件最小用法速查

- **滚动与虚拟列表**：引入 `ScrollableElement`，直接用 `.overflow_y_scrollbar()` / `.overflow_x_scrollbar()`；定高虚拟列表用 `gpui_kit::uniform_list(...)`，变高用 `v_virtual_list(...)`。
- **右键与下拉菜单**：`ContextMenuExt::context_menu` 与 `DropdownMenu::dropdown_menu`，配合 `PopupMenu` / `PopupMenuItem`。
- **弹层与轻提示**：通过 `WindowExt` 调用 `window.open_dialog`、`window.open_alert_dialog`、`window.open_sheet_at`、`window.push_notification`。
- **剪贴板与快捷键提示**：`cx.write_to_clipboard(ClipboardItem::new_string(...))`、`Kbd::label("⌘↵")`。

### 2.3 GPUI Taffy 布局常见陷阱

GPUI 底层 Taffy Flexbox 默认 `min-width: auto` 且 `overflow: visible`，缺少约束会导致静默裁切或挤出视口：
- 所有可伸缩列/工具栏容器（`flex_1()`）必须配套 **`.min_w_0()` 与 `.overflow_hidden()`**（纵向伸缩容器配套 `.min_h_0()`）。
- 固定高度顶栏、工具栏、底部分页条与状态栏必须加 **`.flex_shrink_0()`**，防止内容增多时被压扁。
- 长连接名、长 Schema 名或表名容器必须加宽度上限（如 `.max_w(px(...))`）与 `.truncate()`。
- 避免内层子视图重复声明与外层容器相同的固定 `.w(...)` 或重复 `.border_r_1()`。

---

## 3. 视觉与交互验收清单

写 UI 需求、评审或做收口验收时，使用「**对象 + 可量测条件 + 现有参照**」，按改动范围逐项核对：

1. **明确运行环境**：记录提交基线、平台、窗口尺寸（含 `>=1200px` 宽屏与 `<1200px` 窄窗）及主题（`ZQL_THEME=light` 与 `dark`）。
2. **遍历状态清单**：
   - 无连接空态、空结果集（无多余筛选/分页条）、加载态、错误态（不用空列表掩盖错误）、生产/只读确认弹窗；
   - 长连接名 / 长表名截断、宽窄窗口切换、分栏拖拽调整与溢出滚动；
   - 核心快捷键（`⌘↵`、`⌘⇧F`、`⌘B`、`⌘K`、`⌘P`、`⌘S`、`Esc` 关闭浮层后焦点恢复）。
3. **以真实桌面宿主为准**：最后一次代码修改后必须运行真实 `zql-app` 窗口核验交互与渲染；纯单元测试通过或仅静态读代码**不得宣称桌面视觉验收通过**。
4. **脱敏与诚实记录**：截图与演示仅使用隔离 `ZQL_HOME` 与模拟 SQLite 数据，不暴露真实库名、连接串、凭据或业务正文；交付时明确区分「通过 / 不通过 / 阻塞 / 未执行」。
