//! SQL 工作区本地视觉 helper：只组合 `zql-ui-shell` 已有刻度 token，不引入新的孤立尺寸。

use gpui_kit::{
    AnyElement, App, ClickEvent, Entity, IntoElement, ParentElement as _, SharedString,
    Styled as _, Window, assets::IconName, component::Icon, div, px,
};
use zql_ui_shell::{
    AppState, CONTROL_SM, FONT_MD, FONT_SM, ICON_SM, SPACE_MD, SPACE_XS, ThemeTokens,
    WorkbenchEvent, inline_kbd_chip,
};

/// 按钮内的快捷键键帽（统一委托至 `zql_ui_shell::inline_kbd_chip`，保证修饰符符号与字母光学基线对齐）。
pub fn keycap(
    label: impl Into<SharedString>,
    on_primary: bool,
    tokens: &ThemeTokens,
) -> AnyElement {
    let accent_fg = on_primary.then(|| tokens.primary_foreground());
    inline_kbd_chip(label, accent_fg, tokens).into_any_element()
}

/// 一行紧凑引导：`ICON_SM` 微底图标 + `FONT_MD` 主文案 + `FONT_SM` 次文案（自动将 `⌘↵` 渲染为无边框键帽）。
pub fn guide_strip(
    icon: IconName,
    title: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    tokens: &ThemeTokens,
) -> AnyElement {
    let hint_str: SharedString = hint.into();
    let hint_el = if let Some((before, after)) = hint_str.as_ref().split_once("⌘↵") {
        let mut row = div()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .text_size(px(FONT_SM))
            .text_color(ThemeTokens::color(tokens.text_muted));
        let b = before.trim();
        if !b.is_empty() {
            row = row.child(div().flex_shrink_0().child(b.to_string()));
        }
        let exec_raw =
            zql_ui_shell::effective_shortcut_raw("sql.execute", &std::collections::BTreeMap::new());
        let exec_display = zql_ui_shell::format_keystroke_for_display(&exec_raw);
        let chip_label = if exec_display.is_empty() {
            if zql_ui_shell::shortcut_display_is_mac() {
                "⌘↵".to_string()
            } else {
                "Ctrl+Enter".to_string()
            }
        } else {
            exec_display
        };
        row = row.child(keycap(chip_label, false, tokens));
        let a = after.trim();
        if !a.is_empty() {
            row = row.child(div().min_w_0().truncate().child(a.to_string()));
        }
        row.into_any_element()
    } else {
        div()
            .min_w_0()
            .truncate()
            .text_size(px(FONT_SM))
            .text_color(ThemeTokens::color(tokens.text_muted))
            .child(hint_str)
            .into_any_element()
    };

    let (_, icon_bg, icon_border) = tokens.badge_tint(tokens.primary);
    div()
        .size_full()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(SPACE_MD))
        .child(
            div()
                .size(px(CONTROL_SM))
                .rounded(ThemeTokens::radius_md())
                .bg(icon_bg)
                .border_1()
                .border_color(icon_border)
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .child(
                    Icon::new(icon)
                        .size(px(ICON_SM))
                        .text_color(ThemeTokens::color(tokens.primary)),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(FONT_MD))
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .text_color(ThemeTokens::color(tokens.text))
                .child(title.into()),
        )
        .child(hint_el)
        .into_any_element()
}

/// 菜单项点击后复用 Dock 的动作分发（`WorkbenchEvent::HeaderDockActionClicked`），
/// 让窄窗行内工具栏与宽屏 Dock 走同一条执行路径。
pub fn emit_dock_action(
    app_state: &Entity<AppState>,
    action_id: &'static str,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let st = app_state.clone();
    move |_, _, cx| {
        st.update(cx, |_, cx| {
            cx.emit(WorkbenchEvent::HeaderDockActionClicked(action_id.into()));
        });
    }
}
