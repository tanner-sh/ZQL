# 2026-12-20 UI 布局差异审查与对齐记录（历史基线）

> **文档性质**：历史审查归档（原 `docs/UI_LAYOUT_DIFF.md` 精简整理版）。
>
> **审查与落地基线**：差异项与首轮修复已于提交 `2e40fa7`（`feat(ui): align GPUI layout and HeaderDock with original MyDataDev`，涉及 24 个文件）同批合入，后经 `0497a7c` 完成品牌重命名至 `ZQL`。
>
> **证据边界**：本记录保留当时识别的 P0/P1 结构差异与代码落地映射，**不代表已完成真实桌面窗口的逐项视觉复核**；实机核验状态见 [TODO.md](../../TODO.md#待验证)，现行视觉与布局规范已沉淀至 [GPUI 开发与验收规范](../agents/gpui.md)。

---

## 1. 审查识别的 7 项 P0 结构差异与落地映射

| 编号 | 审查时发现的差异 | 归属 Crate | 基线 `2e40fa7` 落地处理 |
| --- | --- | --- | --- |
| 1 | 底部状态栏横跨全窗，资源管理器缺少底部统计尾栏 | `zql-app`、`zql-ui-shell` | 将 `WorkspaceStatusBarView` 移入右侧主工作区底部，并为 `ResourceExplorerView` 增加 `29px` 统计尾栏 |
| 2 | 顶栏未按 4 栏居中停靠，连接切换器缺边框底色，品牌区未双行堆叠，存在多余搜索按钮 | `zql-ui-shell` | 重构 `AppHeaderView` 4 栏结构与 `HeaderDockAction`（图标/快捷键键帽/分隔线），连接切换器改为 `36px` 边框容器，Schema 选择器仅在 SQL 标签显示 |
| 3 | `>=1200px` 宽屏停靠不完整：SQL 出现多重工具栏，表/对象详情/可编程对象/ER 图未接入 `HeaderDock` | `zql-ui-sql`、`zql-ui-table`、`zql-app` | 解除非 SQL 标签清空 `HeaderDock` 的限制，5 类工作区统一对接 `HeaderDock`，宽屏下隐藏重复行内工具栏并移除编辑器常驻底栏 |
| 4 | 资源管理器底色与主工作区雷同，缺 `52px` 标题栏、对象类型下拉与分段计数 | `zql-ui-shell` | 侧栏改用 `surface_subtle` 底色，补齐 `52px` 标题栏、3 行筛选区、对象类型切换与高亮行样式，移除与 `PaneResizer` 重复的右边框 |
| 5 | 文档标签栏激活态指示条在顶部，未激活标签无卡片感，且无溢出时仍常显 `<`/`>` 箭头 | `zql-ui-shell` | 调整标签栏高度为 `36px`，激活态改为 `primary_soft` + 底部 `2px` `primary` 指示条，补齐类型徽标与按需显示的溢出箭头 |
| 6 | 选中连接后停留在 4 按钮欢迎页，且 SQL 编辑器高度写死无法拖拽调整 | `zql-app`、`zql-ui-sql` | 选中连接后自动打开默认 `SQL 1` 标签，无连接态收窄为极简引导；编辑器分栏改为比例制与鼠标拖拽；结果区分离顶栏与底部分页条 |
| 7 | 管理抽屉导航过宽（`208px`）、合并子项用全宽下划线 Tab、连接面板多出一层 3-Tab 栏 | `zql-ui-mgmt` | 导航栏收窄至 `168px`、正文采用 `surface_subtle`、无连接时置灰依赖连接项、合并子项改为左对齐分段胶囊条、连接页恢复单页头 + 选中左指示条 |

---

## 2. 同期修正的尺寸常量与 Taffy 布局问题

- `crates/zql-ui-shell/src/theme.rs` 已统一更新壳层尺寸常量：`HEADER_HEIGHT = 48.0`、`TAB_STRIP_HEIGHT = 36.0`、`STATUS_BAR_HEIGHT = 28.0`。
- 排查并补齐了顶栏、侧栏、标签栏、SQL 结果区、表工作区、ER 图与管理抽屉的 `.min_w_0()`、`.min_h_0()`、`.overflow_hidden()` 与 `.flex_shrink_0()` 约束（详细规则已收入 [GPUI 规范 §2.3](../agents/gpui.md#23-gpui-taffy-布局常见陷阱)）。

## 3. 尚未关闭的后续验证

- 需在真实桌面窗口对 `>=1200px` / `<1200px` 与浅色/深色主题逐屏复核，确认无文字裁切、焦点丢失或残余双工具栏，验收完成后再从 [TODO.md](../../TODO.md#待验证) 关闭对应条目。
