//! System Settings sub-panels (`General`, `Appearance`, `Shortcuts`, `About`), paired with
//! `McpPanelView` to form the 5-category System Settings workspace.

use crate::runtime::update_weak;
use crate::style::{
    centered_content, control_well_bg, group_header, mono_code_pill, neutral_pill, settings_card,
    soft_pill,
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, PathPromptOptions, Render,
    SharedString, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        switch::Switch,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::collections::HashSet;
use std::sync::Arc;
use zql_ops::AppServices;
use zql_ui_shell::{
    ALL_SHORTCUT_DESCRIPTORS, AppState, CONTROL_MD, FONT_LG, FONT_MD, FONT_SM, FONT_XL,
    ICON_LG, ICON_SM, ICON_XS, ROW_LIST, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL,
    SPACE_XS, ThemeMode, ThemeTokens, WorkbenchEvent, effective_shortcut_raw,
    find_shortcut_conflict, format_keystroke_for_display, inline_feedback_banner, kbd_chip,
    keystroke_to_binding_str, segmented_text_item, segmented_trough, zql_brand_icon,
};

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const URL_RELEASES: &str = "https://github.com/tanner-sh/ZQL/releases";
const URL_GITHUB: &str = "https://github.com/tanner-sh/ZQL";
const URL_LICENSE: &str = "https://github.com/tanner-sh/ZQL/blob/main/LICENSE";

const CURATED_MONO_FONTS: &[&str] = &[
    "SF Mono",
    "Menlo",
    "JetBrains Mono",
    "Fira Code",
    "Cascadia Code",
    "Cascadia Mono",
    "Source Code Pro",
    "IBM Plex Mono",
    "Hack",
    "Monaco",
    "Consolas",
    "Ubuntu Mono",
    "DejaVu Sans Mono",
    "Courier New",
];

const EDITOR_FONT_SIZES: &[f32] = &[13.0, 14.0, 15.0, 16.0];

fn setting_row(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    control: gpui_kit::AnyElement,
    is_last: bool,
    tokens: &ThemeTokens,
) -> gpui_kit::Div {
    let mut left = div()
        .min_w_0()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(SPACE_2XS))
        .child(
            div()
                .text_size(px(FONT_MD))
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .text_color(ThemeTokens::color(tokens.text))
                .child(title.into()),
        );
    if let Some(sub) = subtitle {
        left = left.child(
            div()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child(sub),
        );
    }
    div()
        .w_full()
        .min_w_0()
        .py(px(SPACE_SM))
        .when(!is_last, |d| {
            d.pb(px(SPACE_MD))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
        })
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SPACE_XL))
        .child(left)
        .child(div().flex_shrink_0().child(control))
}

// ---------------------------------------------------------------------------
// 1. General Settings (`SettingsSection::General`)
// ---------------------------------------------------------------------------

pub struct GeneralSettingsPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    _app_state_sub: Subscription,
}

impl GeneralSettingsPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            services,
            app_state,
            _app_state_sub,
        }
    }
}

impl Render for GeneralSettingsPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, language, export_dir, has_custom_export, sql_page_size) = {
            let st = self.app_state.read(cx);
            (
                st.tokens(),
                st.language.clone(),
                st.default_export_dir(),
                st.last_export_dir.is_some(),
                st.sql_page_size,
            )
        };
        let data_dir = self.services.store.home().root().display().to_string();
        let logs_dir = self.services.store.home().logs_dir().display().to_string();
        let export_dir_str = export_dir.display().to_string();
        let data_dir_copy = data_dir.clone();

        let lang_control = segmented_trough(&tokens)
            .child(
                segmented_text_item(
                    "set-lang-system",
                    "跟随系统",
                    language == "system",
                    false,
                    &tokens,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.app_state
                            .update(cx, |s, cx| s.set_language("system", cx));
                    }),
                ),
            )
            .child(
                segmented_text_item(
                    "set-lang-zh",
                    "简体中文",
                    language == "zh-CN",
                    false,
                    &tokens,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.app_state
                            .update(cx, |s, cx| s.set_language("zh-CN", cx));
                    }),
                ),
            )
            .child(
                segmented_text_item(
                    "set-lang-en",
                    "English",
                    language == "en",
                    false,
                    &tokens,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.app_state.update(cx, |s, cx| s.set_language("en", cx));
                    }),
                ),
            )
            .into_any_element();

        let export_controls = div()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .child(
                Button::new("set-pick-export-dir")
                    .outline()
                    .small()
                    .icon(IconName::FolderOpen)
                    .label("选择目录…")
                    .on_click(cx.listener(|this, _, window, cx| {
                        let rx = cx.prompt_for_paths(PathPromptOptions {
                            files: false,
                            directories: true,
                            multiple: false,
                            prompt: Some("选择默认导出目录".into()),
                        });
                        let app_state = this.app_state.clone();
                        let weak = cx.entity().downgrade();
                        cx.spawn_in(window, async move |_, cx| {
                            if let Ok(Ok(Some(paths))) = rx.await
                                && let Some(first) = paths.into_iter().next()
                            {
                                app_state.update(cx, |s, cx| {
                                    s.set_export_dir(Some(first), cx);
                                });
                                update_weak(&weak, cx, |_, _, cx| cx.notify());
                            }
                        })
                        .detach();
                    })),
            )
            .when(has_custom_export, |d| {
                d.child(
                    Button::new("set-reset-export-dir")
                        .ghost()
                        .small()
                        .label("恢复默认")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state.update(cx, |s, cx| s.set_export_dir(None, cx));
                        })),
                )
            })
            .into_any_element();

        let local_tools_controls = div()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .child(
                Button::new("set-open-data-dir")
                    .outline()
                    .small()
                    .icon(IconName::FolderOpen)
                    .label("数据目录")
                    .tooltip(data_dir)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state
                            .update(cx, |_, cx| cx.emit(WorkbenchEvent::OpenDataDir));
                    })),
            )
            .child(
                Button::new("set-open-logs-dir")
                    .outline()
                    .small()
                    .icon(IconName::FileText)
                    .label("日志目录")
                    .tooltip(logs_dir)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state
                            .update(cx, |_, cx| cx.emit(WorkbenchEvent::OpenLogsDir));
                    })),
            )
            .child(
                Button::new("set-copy-data-dir")
                    .ghost()
                    .small()
                    .compact()
                    .icon(IconName::Copy)
                    .tooltip("复制数据目录路径")
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(data_dir_copy.clone()));
                    }),
            )
            .into_any_element();

        let cli_control = Button::new("set-install-cli")
            .outline()
            .small()
            .icon(IconName::Terminal)
            .label("安装 zql CLI")
            .on_click(cx.listener(|this, _, _, cx| {
                this.app_state
                    .update(cx, |_, cx| cx.emit(WorkbenchEvent::InstallZqlCli));
            }))
            .into_any_element();

        let app_for_page_sz = self.app_state.clone();
        let sql_page_size_control = Button::new("set-sql-page-size")
            .outline()
            .small()
            .label(format!("每页 {sql_page_size} 行"))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                for &sz in &[100usize, 200, 500, 1000, 2000, 5000] {
                    let st = app_for_page_sz.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!("每页 {sz} 行"))
                            .checked(sql_page_size == sz)
                            .on_click(move |_, _, cx| {
                                st.update(cx, |s, cx| s.set_sql_page_size(sz, cx));
                            }),
                    );
                }
                menu
            })
            .into_any_element();

        div()
            .id("settings-general-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(
                        settings_card(&tokens)
                            .gap(px(SPACE_SM))
                            .child(group_header("语言与查询", None, None, &tokens))
                            .child(setting_row(
                                "界面语言",
                                Some("偏好已保存；多语言界面文本将在后续版本接入。".into()),
                                lang_control,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                "默认查询每页行数",
                                Some("新建 SQL 标签页默认每页拉取行数（也可在结果集底栏随时自定义 1~10000 行）".into()),
                                sql_page_size_control,
                                true,
                                &tokens,
                            )),
                    )
                    .child(
                        settings_card(&tokens)
                            .gap(px(SPACE_SM))
                            .child(group_header("本地与导出", None, None, &tokens))
                            .child(setting_row(
                                "默认导出目录",
                                Some(export_dir_str.into()),
                                export_controls,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                "本地工作目录",
                                Some("快速打开元数据库、配置与运行日志所在目录".into()),
                                local_tools_controls,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                "命令行工具 (zql CLI)",
                                Some("将 zql 符号链接到 ~/.local/bin/zql 以便在终端直接调用".into()),
                                cli_control,
                                true,
                                &tokens,
                            )),
                    ),
            )
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------
// 2. Appearance Settings (`SettingsSection::Appearance`)
// ---------------------------------------------------------------------------

pub struct AppearanceSettingsPanelView {
    app_state: Entity<AppState>,
    installed_mono_fonts: Vec<String>,
    _app_state_sub: Subscription,
}

impl AppearanceSettingsPanelView {
    pub fn new(
        app_state: Entity<AppState>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let installed_set: HashSet<String> = cx
            .text_system()
            .all_font_names()
            .into_iter()
            .map(|n| n.to_ascii_lowercase())
            .collect();
        let mut installed_mono_fonts: Vec<String> = CURATED_MONO_FONTS
            .iter()
            .filter(|name| installed_set.contains(&name.to_ascii_lowercase()))
            .map(|name| (*name).to_string())
            .collect();
        if installed_mono_fonts.is_empty() {
            installed_mono_fonts = CURATED_MONO_FONTS
                .iter()
                .take(6)
                .map(|s| (*s).to_string())
                .collect();
        }
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            installed_mono_fonts,
            _app_state_sub,
        }
    }
}

/// Large top-level interactive theme preview card rendered directly in Appearance (single-layer,
/// no outer `settings_card` wrapper per `docs/agents/gpui.md` §1.1.3).
fn render_large_theme_card(
    id: (&'static str, usize),
    target_mode: ThemeMode,
    title: &'static str,
    subtitle: &'static str,
    selected: bool,
    current_tokens: &ThemeTokens,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let preview = ThemeTokens::for_mode(target_mode);
    let ring_color = if selected {
        ThemeTokens::color(current_tokens.primary)
    } else {
        ThemeTokens::color(current_tokens.border)
    };
    let card_bg = if selected {
        ThemeTokens::color_alpha(
            current_tokens.primary,
            if current_tokens.mode.is_dark() {
                0.14
            } else {
                0.06
            },
        )
    } else {
        ThemeTokens::color(current_tokens.surface_subtle)
    };
    let hover_border = ThemeTokens::color(current_tokens.primary);

    // Miniature 96px Winc dual-floating-panel illustration using exact target ThemeTokens
    let mini_screen = div()
        .w_full()
        .h(px(96.0))
        .p(px(6.0))
        .rounded(ThemeTokens::radius_md())
        .bg(ThemeTokens::color(preview.app_bg))
        .border_1()
        .border_color(ThemeTokens::color(preview.border))
        .flex()
        .flex_row()
        .gap(px(5.0))
        .overflow_hidden()
        .child(
            // Mini sidebar floating panel
            div()
                .w(px(54.0))
                .h_full()
                .p(px(6.0))
                .rounded(ThemeTokens::radius_sm())
                .bg(ThemeTokens::color(preview.panel))
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.0))
                        .child(div().size(px(4.0)).rounded(px(99.0)).bg(ThemeTokens::color(preview.danger)))
                        .child(div().size(px(4.0)).rounded(px(99.0)).bg(ThemeTokens::color(preview.warning)))
                        .child(div().size(px(4.0)).rounded(px(99.0)).bg(ThemeTokens::color(preview.success))),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(7.0))
                        .rounded(px(2.0))
                        .bg(ThemeTokens::color(preview.surface_inset)),
                )
                .child(
                    div()
                        .w(px(30.0))
                        .h(px(4.0))
                        .rounded(px(1.5))
                        .bg(ThemeTokens::color(preview.object_table)),
                )
                .child(
                    div()
                        .w(px(36.0))
                        .h(px(4.0))
                        .rounded(px(1.5))
                        .bg(ThemeTokens::color(preview.text_disabled)),
                )
                .child(
                    div()
                        .w(px(26.0))
                        .h(px(4.0))
                        .rounded(px(1.5))
                        .bg(ThemeTokens::color(preview.object_routine)),
                ),
        )
        .child(
            // Mini main floating panel (tab strip + SQL editor + result grid)
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .p(px(6.0))
                .rounded(ThemeTokens::radius_sm())
                .bg(ThemeTokens::color(preview.surface))
                .flex()
                .flex_col()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .w(px(38.0))
                                .h(px(8.0))
                                .rounded(px(2.5))
                                .bg(ThemeTokens::color(preview.surface_active)),
                        )
                        .child(
                            div()
                                .w(px(24.0))
                                .h(px(8.0))
                                .rounded(px(2.5))
                                .bg(ThemeTokens::color(preview.primary)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .w(px(28.0))
                                        .h(px(4.5))
                                        .rounded(px(1.5))
                                        .bg(ThemeTokens::color(preview.code_keyword)),
                                )
                                .child(
                                    div()
                                        .w(px(42.0))
                                        .h(px(4.5))
                                        .rounded(px(1.5))
                                        .bg(ThemeTokens::color(preview.text_secondary)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .w(px(22.0))
                                        .h(px(4.5))
                                        .rounded(px(1.5))
                                        .bg(ThemeTokens::color(preview.code_keyword)),
                                )
                                .child(
                                    div()
                                        .w(px(36.0))
                                        .h(px(4.5))
                                        .rounded(px(1.5))
                                        .bg(ThemeTokens::color(preview.code_string)),
                                )
                                .child(
                                    div()
                                        .w(px(14.0))
                                        .h(px(4.5))
                                        .rounded(px(1.5))
                                        .bg(ThemeTokens::color(preview.code_number)),
                                ),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(18.0))
                        .rounded(px(2.5))
                        .bg(ThemeTokens::color(preview.surface_subtle))
                        .border_t_1()
                        .border_color(ThemeTokens::color(preview.border)),
                ),
        );

    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .p(px(SPACE_MD))
        .rounded(ThemeTokens::radius_lg())
        .bg(card_bg)
        .border_1()
        .border_color(ring_color)
        .cursor_pointer()
        .hover(move |s| s.border_color(hover_border))
        .flex()
        .flex_col()
        .gap(px(SPACE_MD))
        .child(mini_screen)
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_SM))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_2XS))
                        .child(
                            div()
                                .text_size(px(FONT_MD))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(if selected {
                                    current_tokens.primary
                                } else {
                                    current_tokens.text
                                }))
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(current_tokens.text_muted))
                                .child(subtitle),
                        ),
                )
                .when(selected, |d| {
                    d.child(
                        div()
                            .size(px(20.0))
                            .rounded(px(99.0))
                            .bg(ThemeTokens::color(current_tokens.primary))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(IconName::Check)
                                    .size(px(ICON_XS))
                                    .text_color(ThemeTokens::color(
                                        current_tokens.primary_foreground(),
                                    )),
                            ),
                    )
                }),
        )
}

impl Render for AppearanceSettingsPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, theme_mode, sidebar_default_open, explorer_width, font_family, font_size) = {
            let st = self.app_state.read(cx);
            (
                st.tokens(),
                st.theme_mode,
                !st.preferred_explorer_collapsed(),
                st.explorer_width,
                st.editor_font_family.clone(),
                st.editor_font_size,
            )
        };
        let active_mono_family = cx.theme().mono_font_family.clone();
        let active_mono_size = cx.theme().mono_font_size;

        let theme_section = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(SPACE_MD))
            .child(group_header(
                "外观主题",
                Some("点击卡片即时切换并同步编辑器语法高亮".into()),
                None,
                &tokens,
            ))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .gap(px(SPACE_LG))
                    .child(
                        render_large_theme_card(
                            ("settings-theme-card", 0),
                            ThemeMode::Light,
                            "浅色极简",
                            "冷石板底座 · 清透白浮层",
                            theme_mode == ThemeMode::Light,
                            &tokens,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.app_state
                                    .update(cx, |s, cx| s.set_theme_mode(ThemeMode::Light, cx));
                            }),
                        ),
                    )
                    .child(
                        render_large_theme_card(
                            ("settings-theme-card", 1),
                            ThemeMode::Dark,
                            "深色精密",
                            "深邃钢蓝浮层 · 低眩光对比",
                            theme_mode == ThemeMode::Dark,
                            &tokens,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.app_state
                                    .update(cx, |s, cx| s.set_theme_mode(ThemeMode::Dark, cx));
                            }),
                        ),
                    ),
            );

        let sidebar_switch = Switch::new("settings-sidebar-default-open")
            .checked(sidebar_default_open)
            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                this.app_state.update(cx, |s, cx| {
                    s.set_preferred_explorer_collapsed(!*checked, cx);
                });
            }))
            .into_any_element();

        let width_rounded = explorer_width.round() as i32;
        let sidebar_width_controls = div()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .child(mono_code_pill(format!("{width_rounded} px"), &tokens))
            .child(
                Button::new("settings-reset-sidebar-width")
                    .outline()
                    .small()
                    .label("重置为 252px")
                    .disabled((explorer_width - 252.0).abs() < 1.0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state.update(cx, |s, cx| s.reset_explorer_width(cx));
                    })),
            )
            .into_any_element();

        let st_font = self.app_state.clone();
        let fonts_for_menu = self.installed_mono_fonts.clone();
        let cur_font = font_family.clone();
        let font_label = font_family
            .clone()
            .unwrap_or_else(|| "系统默认等宽".to_string());
        let font_picker = Button::new("settings-editor-font-family")
            .ghost()
            .h(px(CONTROL_MD))
            .min_w(px(200.0))
            .px(px(SPACE_MD))
            .bg(control_well_bg(&tokens))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border_strong))
            .rounded(ThemeTokens::radius_md())
            .label(font_label)
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                menu = menu.min_w(px(220.0)).max_h(px(320.0)).scrollable(true);
                let st_def = st_font.clone();
                menu = menu.item(
                    PopupMenuItem::new("系统默认等宽")
                        .checked(cur_font.is_none())
                        .on_click(move |_, _, cx| {
                            st_def.update(cx, |s, cx| s.set_editor_font_family(None, cx));
                        }),
                );
                menu = menu.separator();
                for name in &fonts_for_menu {
                    let st_item = st_font.clone();
                    let chosen = name.clone();
                    let is_sel = cur_font
                        .as_deref()
                        .is_some_and(|c| c.eq_ignore_ascii_case(name));
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(is_sel)
                            .on_click(move |_, _, cx| {
                                st_item.update(cx, |s, cx| {
                                    s.set_editor_font_family(Some(chosen.clone()), cx);
                                });
                            }),
                    );
                }
                menu
            })
            .into_any_element();

        let size_control = segmented_trough(&tokens)
            .children(EDITOR_FONT_SIZES.iter().enumerate().map(|(ix, &sz)| {
                let active = (font_size - sz).abs() < 0.5;
                segmented_text_item(
                    ("settings-font-size", ix),
                    format!("{}px", sz as u32),
                    active,
                    false,
                    &tokens,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.app_state
                            .update(cx, |s, cx| s.set_editor_font_size(sz, cx));
                    }),
                )
            }))
            .into_any_element();

        let font_preview = div()
            .w_full()
            .px(px(SPACE_MD))
            .py(px(SPACE_SM))
            .rounded(ThemeTokens::radius_md())
            .bg(control_well_bg(&tokens))
            .font_family(active_mono_family)
            .text_size(active_mono_size)
            .text_color(ThemeTokens::color(tokens.text))
            .overflow_hidden()
            .truncate()
            .child("SELECT id, name, amount FROM orders WHERE status = 'PAID' ORDER BY id DESC LIMIT 100;");

        div()
            .id("settings-appearance-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(theme_section)
                    .child(
                        settings_card(&tokens)
                            .gap(px(SPACE_SM))
                            .child(group_header("侧栏布局", None, None, &tokens))
                            .child(setting_row(
                                "默认展开左侧资源栏",
                                Some("返回工作区标签页时保持左侧对象浏览器展开".into()),
                                sidebar_switch,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                "资源栏宽度",
                                Some("可在侧栏右边缘拖拽调整，或在此一键恢复默认".into()),
                                sidebar_width_controls,
                                true,
                                &tokens,
                            )),
                    )
                    .child(
                        settings_card(&tokens)
                            .gap(px(SPACE_SM))
                            .child(group_header("字体", Some("应用于 SQL 编辑器、DDL 预览与命令控制台".into()), None, &tokens))
                            .child(setting_row(
                                "字体",
                                Some("优先列出本机已安装的编程等宽字体".into()),
                                font_picker,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                "字号",
                                Some("修改即时生效并自动保存".into()),
                                size_control,
                                false,
                                &tokens,
                            ))
                            .child(
                                div()
                                    .pt(px(SPACE_XS))
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_XS))
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_muted))
                                            .child("实时预览"),
                                    )
                                    .child(font_preview),
                            ),
                    ),
            )
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------
// 3. Shortcuts Settings (`SettingsSection::Shortcuts`)
// ---------------------------------------------------------------------------

pub struct ShortcutsSettingsPanelView {
    app_state: Entity<AppState>,
    focus_handle: FocusHandle,
    filter_input: Entity<InputState>,
    recording_id: Option<&'static str>,
    feedback: Option<(bool, String)>,
    _subscriptions: Vec<Subscription>,
}

impl ShortcutsSettingsPanelView {
    pub fn new(
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索快捷键名称或组合键...")
                .clean_on_escape()
        });
        let input_sub = cx.subscribe_in(&filter_input, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            focus_handle: cx.focus_handle(),
            filter_input,
            recording_id: None,
            feedback: None,
            _subscriptions: vec![input_sub, app_obs],
        }
    }

    fn begin_recording(
        &mut self,
        id: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.recording_id = Some(id);
        self.feedback = None;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn handle_record_key_down(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(target_id) = self.recording_id else {
            return;
        };
        cx.stop_propagation();
        if ev.keystroke.key.eq_ignore_ascii_case("escape") {
            self.recording_id = None;
            self.feedback = None;
            cx.notify();
            return;
        }
        match keystroke_to_binding_str(&ev.keystroke) {
            Err(reason) => {
                self.feedback = Some((false, reason.to_string()));
                cx.notify();
            }
            Ok(binding) => {
                let overrides = self.app_state.read(cx).custom_shortcuts.clone();
                if let Some(conflict) = find_shortcut_conflict(target_id, &binding, &overrides) {
                    self.feedback = Some((
                        false,
                        format!(
                            "「{}」已与「{}」冲突，请更换其他组合键",
                            format_keystroke_for_display(&binding),
                            conflict.label
                        ),
                    ));
                    cx.notify();
                    return;
                }
                let display = format_keystroke_for_display(&binding);
                self.app_state.update(cx, |s, cx| {
                    s.set_custom_shortcut(target_id, binding, cx);
                });
                self.recording_id = None;
                self.feedback = Some((true, format!("已更新快捷键为 {display}，即时生效")));
                cx.notify();
            }
        }
    }
}

impl Render for ShortcutsSettingsPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, custom_shortcuts) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.custom_shortcuts.clone())
        };
        let keyword = self.filter_input.read(cx).value().trim().to_ascii_lowercase();
        let custom_count = custom_shortcuts.len();
        let recording_id = self.recording_id;

        let toolbar = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_MD))
            .child(
                div()
                    .flex_1()
                    .max_w(px(340.0))
                    .child(Input::new(&self.filter_input).small().cleanable(true)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .flex_shrink_0()
                    .when(custom_count > 0, |d| {
                        d.child(soft_pill(
                            format!("已自定义 {custom_count} 项"),
                            tokens.primary,
                            &tokens,
                        ))
                    })
                    .child(
                        Button::new("settings-shortcuts-reset-all")
                            .outline()
                            .small()
                            .icon(IconName::Undo2)
                            .label("全部恢复默认")
                            .disabled(custom_count == 0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.recording_id = None;
                                this.app_state
                                    .update(cx, |s, cx| s.reset_all_custom_shortcuts(cx));
                                this.feedback = Some((true, "已恢复全部默认快捷键".to_string()));
                                cx.notify();
                            })),
                    ),
            );

        let categories = ["SQL 编辑器", "表数据编辑", "工作台导航"];
        let mut cards: Vec<gpui_kit::AnyElement> = Vec::new();
        for cat in categories {
            let items: Vec<_> = ALL_SHORTCUT_DESCRIPTORS
                .iter()
                .filter(|d| d.category == cat)
                .filter(|d| {
                    if keyword.is_empty() {
                        return true;
                    }
                    let raw = effective_shortcut_raw(d.id, &custom_shortcuts);
                    let display = format_keystroke_for_display(&raw).to_ascii_lowercase();
                    d.label.to_ascii_lowercase().contains(&keyword)
                        || d.category.to_ascii_lowercase().contains(&keyword)
                        || raw.to_ascii_lowercase().contains(&keyword)
                        || display.contains(&keyword)
                })
                .collect();
            if items.is_empty() {
                continue;
            }
            let total = items.len();
            let card = settings_card(&tokens)
                .gap(px(SPACE_XS))
                .child(group_header(cat, None, None, &tokens))
                .children(items.into_iter().enumerate().map(|(ix, desc)| {
                    let is_last = ix + 1 == total;
                    let is_recording = recording_id == Some(desc.id);
                    let raw = effective_shortcut_raw(desc.id, &custom_shortcuts);
                    let display = format_keystroke_for_display(&raw);
                    let is_customized = custom_shortcuts.contains_key(desc.id);
                    let desc_id = desc.id;
                    let hover_bg = if tokens.mode.is_dark() {
                        ThemeTokens::color(tokens.surface_hover)
                    } else {
                        ThemeTokens::color(tokens.surface_raised)
                    };

                    let mut right = div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .flex_shrink_0();

                    if is_recording {
                        right = right
                            .child(soft_pill("请按下组合键 (Esc 取消)", tokens.primary, &tokens))
                            .child(
                                Button::new(("sc-cancel", ix))
                                    .ghost()
                                    .small()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.recording_id = None;
                                        this.feedback = None;
                                        cx.notify();
                                    })),
                            );
                    } else {
                        if display.is_empty() {
                            right = right.child(neutral_pill("未设置", &tokens));
                        } else {
                            right = right.child(kbd_chip(display, &tokens));
                        }
                        if desc.customizable {
                            right = right.child(
                                Button::new(SharedString::from(format!("sc-edit-{desc_id}")))
                                    .ghost()
                                    .small()
                                    .label("修改")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.begin_recording(desc_id, window, cx);
                                    })),
                            );
                            if is_customized {
                                right = right.child(
                                    Button::new(SharedString::from(format!("sc-reset-{desc_id}")))
                                        .ghost()
                                        .small()
                                        .compact()
                                        .icon(IconName::Undo2)
                                        .tooltip("恢复默认")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.app_state.update(cx, |s, cx| {
                                                s.reset_custom_shortcut(desc_id, cx);
                                            });
                                            this.feedback = Some((
                                                true,
                                                format!("已恢复「{}」默认快捷键", desc.label),
                                            ));
                                            cx.notify();
                                        })),
                                );
                            }
                        } else {
                            right = right.child(neutral_pill("固定", &tokens));
                        }
                    }

                    div()
                        .id(SharedString::from(format!("sc-row-{desc_id}")))
                        .w_full()
                        .min_h(px(ROW_LIST))
                        .px(px(SPACE_SM))
                        .py(px(SPACE_XS))
                        .rounded(ThemeTokens::radius_md())
                        .when(is_recording, |d| {
                            d.bg(ThemeTokens::color_alpha(
                                tokens.primary,
                                if tokens.mode.is_dark() { 0.16 } else { 0.08 },
                            ))
                        })
                        .when(!is_last, |d| {
                            d.border_b_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                        })
                        .hover(move |s| if is_recording { s } else { s.bg(hover_bg) })
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(SPACE_MD))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_SM))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(FONT_MD))
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(desc.label),
                                )
                                .when(is_customized, |d| {
                                    d.child(soft_pill("已修改", tokens.primary, &tokens))
                                }),
                        )
                        .child(right)
                }));
            cards.push(card.into_any_element());
        }

        div()
            .id("settings-shortcuts-root")
            .size_full()
            .min_h_0()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                this.handle_record_key_down(ev, cx);
            }))
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(toolbar)
                    .when_some(self.feedback.clone(), |d, (ok, msg)| {
                        d.child(inline_feedback_banner(ok, msg, &tokens))
                    })
                    .when(cards.is_empty(), |d| {
                        d.child(
                            div()
                                .py(px(SPACE_XL))
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(SPACE_XS))
                                .child(
                                    Icon::new(IconName::Search)
                                        .size(px(ICON_LG))
                                        .text_color(ThemeTokens::color(tokens.text_disabled)),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_LG))
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child("未找到匹配的快捷键"),
                                ),
                        )
                    })
                    .children(cards),
            )
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------
// 4. About Settings (`SettingsSection::About`)
// ---------------------------------------------------------------------------

pub struct AboutSettingsPanelView {
    app_state: Entity<AppState>,
    _app_state_sub: Subscription,
}

impl AboutSettingsPanelView {
    pub fn new(
        app_state: Entity<AppState>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            _app_state_sub,
        }
    }
}

impl Render for AboutSettingsPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, auto_check_updates) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.auto_check_updates)
        };
        let platform_tag = format!("{} · {}", std::env::consts::OS, std::env::consts::ARCH);

        let brand_hero = settings_card(&tokens).child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_LG))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_LG))
                        .min_w_0()
                        .child(zql_brand_icon(44.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(SPACE_2XS))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .child(
                                            div()
                                                .text_size(px(FONT_XL))
                                                .font_weight(gpui_kit::FontWeight::BOLD)
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child("ZQL"),
                                        )
                                        .child(soft_pill(
                                            format!("v{APP_VERSION}"),
                                            tokens.primary,
                                            &tokens,
                                        ))
                                        .child(neutral_pill(platform_tag, &tokens)),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child("纯 Rust 原生多数据库工作台 · 极简克制 · 安全可追溯"),
                                ),
                        ),
                ),
        );

        let auto_update_switch = Switch::new("settings-auto-check-updates")
            .checked(auto_check_updates)
            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                this.app_state
                    .update(cx, |s, cx| s.set_auto_check_updates(*checked, cx));
            }))
            .into_any_element();

        let check_update_btn = Button::new("settings-check-updates")
            .outline()
            .small()
            .icon(IconName::RefreshCw)
            .label("检查更新")
            .on_click(cx.listener(|this, _, _, cx| {
                this.app_state
                    .update(cx, |_, cx| cx.emit(WorkbenchEvent::CheckUpdates));
            }))
            .into_any_element();

        let link_row = |id: &'static str,
                        icon: IconName,
                        title: &'static str,
                        desc: &'static str,
                        url: &'static str,
                        is_last: bool| {
            let hover_bg = if tokens.mode.is_dark() {
                ThemeTokens::color(tokens.surface_hover)
            } else {
                ThemeTokens::color(tokens.surface_raised)
            };
            div()
                .id(id)
                .w_full()
                .min_h(px(ROW_LIST))
                .px(px(SPACE_SM))
                .py(px(SPACE_SM))
                .rounded(ThemeTokens::radius_md())
                .when(!is_last, |d| {
                    d.border_b_1()
                        .border_color(ThemeTokens::color(tokens.border_subtle))
                })
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cx.open_url(url);
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_MD))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_MD))
                        .min_w_0()
                        .child(
                            Icon::new(icon)
                                .size(px(ICON_SM))
                                .flex_shrink_0()
                                .text_color(ThemeTokens::color(tokens.text_secondary)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(SPACE_2XS))
                                .child(
                                    div()
                                        .text_size(px(FONT_MD))
                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(desc),
                                ),
                        ),
                )
                .child(
                    Icon::new(IconName::ExternalLink)
                        .size(px(ICON_SM))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(tokens.text_muted)),
                )
        };

        div()
            .id("settings-about-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(brand_hero)
                    .child(
                        settings_card(&tokens)
                            .gap(px(SPACE_SM))
                            .child(group_header(
                                "更新",
                                Some("自动更新与在线升级通道将在后续版本完善".into()),
                                None,
                                &tokens,
                            ))
                            .child(setting_row(
                                "自动检查更新",
                                Some("启动时自动检查稳定版发布通知（后续版本生效）".into()),
                                auto_update_switch,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                "软件更新",
                                Some(format!("当前版本 v{APP_VERSION}").into()),
                                check_update_btn,
                                true,
                                &tokens,
                            )),
                    )
                    .child(
                        settings_card(&tokens)
                            .gap(px(SPACE_XS))
                            .child(group_header("链接", None, None, &tokens))
                            .child(link_row(
                                "about-link-changelog",
                                IconName::FileText,
                                "更新日志",
                                "查看各版本发布说明与变更记录",
                                URL_RELEASES,
                                false,
                            ))
                            .child(link_row(
                                "about-link-github",
                                IconName::Code,
                                "GitHub",
                                "访问 ZQL 开源代码仓库与问题反馈",
                                URL_GITHUB,
                                false,
                            ))
                            .child(link_row(
                                "about-link-license",
                                IconName::ShieldCheck,
                                "开源许可",
                                "Apache-2.0 License",
                                URL_LICENSE,
                                true,
                            )),
                    ),
            )
            .into_any_element()
    }
}
