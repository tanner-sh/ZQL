//! SQL 工作区本地视觉 helper：只组合 `zql-ui-shell` 已有刻度 token，不引入新的孤立尺寸。

use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Stateful, Styled as _, Window,
    assets::IconName,
    component::{
        Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
    },
    div, px,
};
use zql_ui_shell::{
    AppState, CONTROL_SM, FONT_MD, FONT_SM, FONT_XS, ICON_MD, ICON_SM, SPACE_MD, SPACE_XS,
    ThemeTokens, WorkbenchEvent,
};

/// 工具栏 / 行内按钮：`.small()`（`CONTROL_SM` 高）+ `ICON_MD` 图标，可选文字。
///
/// gpui-kit 的 `Button::icon` 会按按钮档位把图标强制缩到 14px（small），而工具栏图标统一 `ICON_MD`，
/// 因此图标以子元素方式放入；纯图标按钮固定为 `CONTROL_SM` 见方。
pub fn tool_button(
    id: impl Into<ElementId>,
    icon: IconName,
    label: Option<SharedString>,
) -> Button {
    let btn = Button::new(id).ghost().small();
    let glyph = Icon::new(icon).size(px(ICON_MD));
    match label {
        Some(label) => btn.child(
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_XS))
                .child(glyph)
                .child(label),
        ),
        None => btn.w(px(CONTROL_SM)).px_0().child(glyph),
    }
}

/// 按钮内的快捷键键帽（`FONT_XS` 仅用于键帽）；`on_primary` 时按主按钮前景色半透明绘制。
pub fn keycap(label: impl Into<SharedString>, on_primary: bool, tokens: &ThemeTokens) -> AnyElement {
    let (bg, fg) = if on_primary {
        (
            ThemeTokens::color_alpha(tokens.primary_foreground(), 0.16),
            ThemeTokens::color_alpha(tokens.primary_foreground(), 0.88),
        )
    } else {
        (
            ThemeTokens::color(tokens.kbd_bg),
            ThemeTokens::color(tokens.text_secondary),
        )
    };
    div()
        .px(px(SPACE_XS))
        .rounded(ThemeTokens::radius_sm())
        .bg(bg)
        .font_family("monospace")
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .text_size(px(FONT_XS))
        .text_color(fg)
        .flex_shrink_0()
        .child(label.into())
        .into_any_element()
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
        row = row.child(keycap("⌘↵", false, tokens));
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

/// 工具栏级分段控件子项：放入 `zql_ui_shell::segmented_trough` 后整槽高度恰好为 `CONTROL_SM`（24px），
/// 与同行 `.small()` 输入框 / 按钮严格等高。
pub fn small_segmented_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    tokens: &ThemeTokens,
) -> Stateful<Div> {
    let hover_fg = ThemeTokens::color(tokens.text);
    let mut item = div()
        .id(id)
        .h(px(CONTROL_SM - SPACE_XS))
        .px(px(SPACE_MD))
        .rounded(ThemeTokens::radius_sm())
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .cursor_pointer()
        .whitespace_nowrap()
        .text_size(px(FONT_SM))
        .text_color(ThemeTokens::color(if selected {
            tokens.text
        } else {
            tokens.text_secondary
        }))
        .hover(move |s| s.text_color(hover_fg))
        .child(label.into());
    if selected {
        item = item
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .bg(ThemeTokens::color(tokens.surface_raised))
            .shadow(tokens.thumb_shadow());
    }
    item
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
