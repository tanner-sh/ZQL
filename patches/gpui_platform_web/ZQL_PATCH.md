# ZQL 本地补丁说明：`gpui_platform_web 0.3.0` 中文 IME 候选框光标跟随与选区替换 Diff 修复

## 变更动机

上游 `gpui_platform_web 0.3.0` 中存在两处影响浏览器输入体验的缺陷：

1. `ImeMirror::new` 将承载浏览器输入法的隐藏 `<textarea>` 固定在 `position: fixed; top: 0; left: 0; width: 1px; height: 1px;`（且未清零默认边框/内边距，实际占 `7x7`），且 `WebWindow::update_ime_position` 为空实现，导致中文拼音/注音/日文输入法候选框始终漂移在视口左上角 `(0, 0)`；
2. `events.rs::register_input` 在将隐藏 `<textarea>` 的 `input` 事件回传给 GPUI 时，对旧文本与新文本做朴素公共前缀/后缀 diff，未按选区 `[sel_start, sel_end)` 钳制公共前后缀边界。当用户全选或选中一段文本后不先退格、直接替换/插入与原选区共享前缀或后缀的新文本（例如全选 `"admin"` 直接输入 `"admin123"`，或全选 `"許家豪"` 直接输入 `"許家豪-Web编辑已提交"`）时，公共前后缀会侵入原选区，而 GPUI 侧 `replace_text_in_range` 仍替换整个 `[sel_start, sel_end)`，导致共享前缀/后缀被吞掉。

## 最小改动清单

仅保留最小编译集（`Cargo.toml`、`LICENSE-APACHE`、`ZQL_PATCH.md`、`src/**`），核心改动涉及 5 个源模块（相对仓库根目录）：

1. `patches/gpui_platform_web/src/ime_position.rs`（新增，由 `gpui_platform_web.rs` 在 `wasm` 与 `test` 下启用）：
   - 纯函数 `clamp_ime_rect`：在叠加 `canvas` 偏移与浏览器视口钳制之前，先结合当前聚焦控件的 `element_bounds()` 对光标坐标做水平与垂直二次钳制，防止聚焦输入行被滚轮滚出编辑器/输入框可视上下边界时候选框漂移到工具栏区域，并附带完整宿主机单元测试。
2. `patches/gpui_platform_web/src/ime_mirror.rs`：
   - 保持隐藏 `<textarea>` 原有 `position: fixed`、`opacity: 0`、`font-size: 16px`（防止移动端缩放）与 `preventScroll: true` 聚焦保护，补充 `padding/border/margin: 0`、`box-sizing: border-box`、`resize: none`、`overflow: hidden` 与 `pointer-events: none`（确保跟随光标时绝不拦截画布点击）；
   - 新增 `ImeMirror::update_position` 与 `ImeMirror::sync_position_from_handler`：优先通过活跃 `PlatformInputHandler::ime_candidate_bounds()`（优先 marked/composition 区间行首，否则当前选区光标）定位并结合 `element_bounds()` 二次钳制（绑定 `FocusId` 避免切焦点串框），缓存最近一次 `(left, top, height)` 去重避免冗余写 DOM，且仅改 CSS 位置不中断输入法会话。
3. `patches/gpui_platform_web/src/window.rs`：
   - 实现 `PlatformWindow::update_ime_position`，直接承接 GPUI `Window::invalidate_character_coordinates()` 上报的光标矩形；
   - 在 `set_input_handler` 跟踪 `FocusId` 切换并在 `FocusLost` 清理旧 `element_bounds`；在 `text_input_state_changed`（焦点/选区/内容变化）与 `ResizeObserver` 尺寸变更后调度 `ImeMirror::schedule_sync`。
4. `patches/gpui_platform_web/src/ime_diff.rs`（新增，由 `gpui_platform_web.rs` 在 `wasm` 与 `test` 下启用）：
   - 纯函数 `compute_ime_input_diff`：将隐藏 `<textarea>` 的 `input` 事件 UTF-16 diff 独立抽离，归一化正/反向选区后严格将未变前缀钳制为 `<= sel_start`、未变后缀钳制为 `<= old_len - sel_end`（且保证 `prefix + suffix <= min(old_len, new_len)` 与绝不切分 UTF-16 代理对），保证非空选区始终原子替换且不吞字，同时保持折叠光标插入/退格/前删/自动纠错与 IME 组合态原行为；附完整宿主机单元测试与穷举恒等式回归。
5. `patches/gpui_platform_web/src/events.rs`：
   - 在 `compositionstart` 同步刷新隐藏 `<textarea>` 坐标，确保系统选词框弹出前即锚定光标；
   - 在 `compositionupdate` 与 `wheel` 滚动后调度 `schedule_ime_mirror_sync`；
   - 在 `register_input` 中调用 `ime_diff::compute_ime_input_diff` 计算相对选区的替换范围与插入文本。

## 上游移除条件

待上游 `gpui_platform_web` 正式实现 `WebWindow::update_ime_position`、`ImeMirror` 光标位置同步与选区钳制 `input` diff 后，可移除 `[patch.crates-io]` 覆写与本目录。
