//! System Settings sub-panels (`General`, `Appearance`, `Shortcuts`, `About`), paired with
//! `McpPanelView` to form the 5-category System Settings workspace.

use crate::i18n::settings::{
    SettingsMsg, format_about_current_version, format_language_preference_label,
    format_rows_per_page, format_shortcut_conflict, format_shortcut_customized_count,
    format_shortcut_reset_single, format_shortcut_updated,
};
use crate::runtime::update_weak;
use crate::select_item::PlainSelectItem;
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, IndexPath, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        searchable_list::{SearchableListItem, SearchableVec},
        select::{SelectEvent, SelectState},
        switch::Switch,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::collections::HashSet;
use std::sync::Arc;
use zql_core::i18n::{LanguagePreference, Locale};
use zql_core::{
    DbType, SqlCommaPosition, SqlFormatOptions, SqlFormatStyle, SqlIndentStyle, SqlKeywordCase,
};
use zql_dialects::SqlFormatter;
use zql_ops::AppServices;
use zql_ui_shell::{
    ALL_SHORTCUT_DESCRIPTORS, AppState, FONT_MD, FONT_SM, FONT_XL, ICON_SM, ICON_XS, PanelEmpty,
    ROW_LIST, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ShortcutCategory,
    ThemeMode, ThemeTokens, WorkbenchEvent, centered_content, control_well_bg,
    effective_shortcut_raw, find_shortcut_conflict, format_keystroke_for_display, group_header,
    inline_feedback_banner, kbd_chip, keystroke_to_binding_str_for, mono_code_badge, neutral_badge,
    settings_card, styled_form_select, tinted_badge, zql_brand_icon, zql_icon_button,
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

const EDITOR_FONT_SIZES: &[u32] = &[13, 14, 15, 16];
const SQL_PAGE_SIZES: &[usize] = &[100, 200, 500, 1000, 2000, 5000];
const SQL_FORMAT_PREVIEW_SAMPLE: &str = "select o.id, o.order_no, count(i.id) as item_cnt from orders o inner join order_items i on o.id = i.order_id and i.deleted = 0 where o.status = 'PAID' and o.total >= 100 group by o.id, o.order_no order by o.id desc;";

fn build_editor_font_size_items() -> Vec<PlainSelectItem<u32>> {
    EDITOR_FONT_SIZES
        .iter()
        .copied()
        .map(|sz| PlainSelectItem::new(sz, format!("{sz}px")))
        .collect()
}

fn nearest_editor_font_size(size: f32) -> u32 {
    let rounded = size.round() as u32;
    EDITOR_FONT_SIZES
        .iter()
        .copied()
        .min_by_key(|&cand| cand.abs_diff(rounded))
        .unwrap_or(14)
}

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

/// Select option item for the System Settings interface language dropdown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanguageSelectItem {
    pub preference: LanguagePreference,
    pub label: SharedString,
}

/// Build the 4 canonical language dropdown items (`System` / `ZhCn` / `ZhTw` / `En`) for the
/// current UI locale and detected OS system locale.
pub fn build_language_select_items(
    ui_locale: Locale,
    system_locale: Locale,
) -> Vec<LanguageSelectItem> {
    LanguagePreference::ALL
        .iter()
        .copied()
        .map(|preference| LanguageSelectItem {
            preference,
            label: format_language_preference_label(preference, ui_locale, system_locale).into(),
        })
        .collect()
}

/// Position of `preference` in [`build_language_select_items`].
pub fn language_select_index(preference: LanguagePreference) -> usize {
    LanguagePreference::ALL
        .iter()
        .position(|&p| p == preference)
        .unwrap_or(0)
}

impl SearchableListItem for LanguageSelectItem {
    type Value = LanguagePreference;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .w_full()
            .min_w_0()
            .truncate()
            .text_size(px(FONT_MD))
            .text_color(cx.theme().foreground)
            .child(self.label.clone())
    }

    fn value(&self) -> &Self::Value {
        &self.preference
    }
}

fn build_sql_page_size_items(locale: Locale) -> Vec<PlainSelectItem<usize>> {
    SQL_PAGE_SIZES
        .iter()
        .copied()
        .map(|sz| PlainSelectItem::new(sz, format_rows_per_page(sz, locale)))
        .collect()
}

fn build_sql_format_style_items(locale: Locale) -> Vec<PlainSelectItem<SqlFormatStyle>> {
    SqlFormatStyle::ALL
        .iter()
        .copied()
        .map(|style| {
            let label = match style {
                SqlFormatStyle::Standard => SettingsMsg::GeneralSqlFormatStyleStandard.get(locale),
                SqlFormatStyle::River => SettingsMsg::GeneralSqlFormatStyleRiver.get(locale),
                SqlFormatStyle::Compact => SettingsMsg::GeneralSqlFormatStyleCompact.get(locale),
            };
            PlainSelectItem::new(style, label)
        })
        .collect()
}

fn build_sql_format_indent_items(locale: Locale) -> Vec<PlainSelectItem<SqlIndentStyle>> {
    SqlIndentStyle::ALL
        .iter()
        .copied()
        .map(|indent| {
            let label = match indent {
                SqlIndentStyle::Spaces4 => SettingsMsg::GeneralSqlFormatIndent4.get(locale),
                SqlIndentStyle::Spaces2 => SettingsMsg::GeneralSqlFormatIndent2.get(locale),
                SqlIndentStyle::Tab => SettingsMsg::GeneralSqlFormatIndentTab.get(locale),
            };
            PlainSelectItem::new(indent, label)
        })
        .collect()
}

fn build_sql_format_case_items(locale: Locale) -> Vec<PlainSelectItem<SqlKeywordCase>> {
    SqlKeywordCase::ALL
        .iter()
        .copied()
        .map(|case| {
            let label = match case {
                SqlKeywordCase::Upper => SettingsMsg::GeneralSqlFormatCaseUpper.get(locale),
                SqlKeywordCase::Lower => SettingsMsg::GeneralSqlFormatCaseLower.get(locale),
                SqlKeywordCase::Preserve => SettingsMsg::GeneralSqlFormatCasePreserve.get(locale),
            };
            PlainSelectItem::new(case, label)
        })
        .collect()
}

fn build_sql_format_comma_items(locale: Locale) -> Vec<PlainSelectItem<SqlCommaPosition>> {
    SqlCommaPosition::ALL
        .iter()
        .copied()
        .map(|pos| {
            let label = match pos {
                SqlCommaPosition::Trailing => {
                    SettingsMsg::GeneralSqlFormatCommaTrailing.get(locale)
                }
                SqlCommaPosition::Leading => SettingsMsg::GeneralSqlFormatCommaLeading.get(locale),
            };
            PlainSelectItem::new(pos, label)
        })
        .collect()
}

pub struct GeneralSettingsPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    lang_select: Entity<SelectState<SearchableVec<LanguageSelectItem>>>,
    sql_page_size_select: Entity<SelectState<SearchableVec<PlainSelectItem<usize>>>>,
    sql_format_style_select: Entity<SelectState<SearchableVec<PlainSelectItem<SqlFormatStyle>>>>,
    sql_format_indent_select: Entity<SelectState<SearchableVec<PlainSelectItem<SqlIndentStyle>>>>,
    sql_format_case_select: Entity<SelectState<SearchableVec<PlainSelectItem<SqlKeywordCase>>>>,
    sql_format_comma_select:
        Entity<SelectState<SearchableVec<PlainSelectItem<SqlCommaPosition>>>>,
    last_synced_pref: LanguagePreference,
    last_synced_locale: Locale,
    last_synced_system_locale: Locale,
    _subs: Vec<Subscription>,
}

impl GeneralSettingsPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (pref, ui_locale, sys_locale, initial_page_size, initial_fmt) = {
            let st = app_state.read(cx);
            (
                st.language_preference(),
                st.locale(),
                st.system_locale(),
                st.sql_page_size,
                st.sql_format,
            )
        };
        let lang_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_language_select_items(ui_locale, sys_locale)),
                Some(IndexPath::new(language_select_index(pref))),
                window,
                cx,
            )
            .searchable(false)
        });
        let page_items = build_sql_page_size_items(ui_locale);
        let init_page_ix = SQL_PAGE_SIZES
            .iter()
            .position(|&sz| sz == initial_page_size)
            .map(IndexPath::new);
        let sql_page_size_select = cx.new(|cx| {
            SelectState::new(SearchableVec::new(page_items), init_page_ix, window, cx)
                .searchable(false)
        });

        let style_items = build_sql_format_style_items(ui_locale);
        let init_style_ix = SqlFormatStyle::ALL
            .iter()
            .position(|&v| v == initial_fmt.style)
            .map(IndexPath::new);
        let sql_format_style_select = cx.new(|cx| {
            SelectState::new(SearchableVec::new(style_items), init_style_ix, window, cx)
                .searchable(false)
        });

        let indent_items = build_sql_format_indent_items(ui_locale);
        let init_indent_ix = SqlIndentStyle::ALL
            .iter()
            .position(|&v| v == initial_fmt.indent)
            .map(IndexPath::new);
        let sql_format_indent_select = cx.new(|cx| {
            SelectState::new(SearchableVec::new(indent_items), init_indent_ix, window, cx)
                .searchable(false)
        });

        let case_items = build_sql_format_case_items(ui_locale);
        let init_case_ix = SqlKeywordCase::ALL
            .iter()
            .position(|&v| v == initial_fmt.keyword_case)
            .map(IndexPath::new);
        let sql_format_case_select = cx.new(|cx| {
            SelectState::new(SearchableVec::new(case_items), init_case_ix, window, cx)
                .searchable(false)
        });

        let comma_items = build_sql_format_comma_items(ui_locale);
        let init_comma_ix = SqlCommaPosition::ALL
            .iter()
            .position(|&v| v == initial_fmt.comma_position)
            .map(IndexPath::new);
        let sql_format_comma_select = cx.new(|cx| {
            SelectState::new(SearchableVec::new(comma_items), init_comma_ix, window, cx)
                .searchable(false)
        });

        let lang_select_sub = cx.subscribe_in(
            &lang_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<LanguageSelectItem>>, _, cx| {
                if let SelectEvent::Confirm(Some(chosen)) = ev {
                    let next_pref = *chosen;
                    if this.app_state.read(cx).language_preference() != next_pref {
                        this.app_state.update(cx, |s, cx| {
                            s.set_language_preference(next_pref, cx);
                        });
                    }
                }
            },
        );
        let page_select_sub = cx.subscribe_in(
            &sql_page_size_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<usize>>>, _, cx| {
                if let SelectEvent::Confirm(Some(sz)) = ev {
                    let chosen = *sz;
                    this.app_state
                        .update(cx, |s, cx| s.set_sql_page_size(chosen, cx));
                }
            },
        );
        let style_select_sub = cx.subscribe_in(
            &sql_format_style_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<SqlFormatStyle>>>, _, cx| {
                if let SelectEvent::Confirm(Some(chosen)) = ev {
                    let style = *chosen;
                    this.app_state.update(cx, |s, cx| {
                        let mut next = s.sql_format;
                        next.style = style;
                        s.set_sql_format(next, cx);
                    });
                }
            },
        );
        let indent_select_sub = cx.subscribe_in(
            &sql_format_indent_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<SqlIndentStyle>>>, _, cx| {
                if let SelectEvent::Confirm(Some(chosen)) = ev {
                    let indent = *chosen;
                    this.app_state.update(cx, |s, cx| {
                        let mut next = s.sql_format;
                        next.indent = indent;
                        s.set_sql_format(next, cx);
                    });
                }
            },
        );
        let case_select_sub = cx.subscribe_in(
            &sql_format_case_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<SqlKeywordCase>>>, _, cx| {
                if let SelectEvent::Confirm(Some(chosen)) = ev {
                    let keyword_case = *chosen;
                    this.app_state.update(cx, |s, cx| {
                        let mut next = s.sql_format;
                        next.keyword_case = keyword_case;
                        s.set_sql_format(next, cx);
                    });
                }
            },
        );
        let comma_select_sub = cx.subscribe_in(
            &sql_format_comma_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<SqlCommaPosition>>>, _, cx| {
                if let SelectEvent::Confirm(Some(chosen)) = ev {
                    let comma_position = *chosen;
                    this.app_state.update(cx, |s, cx| {
                        let mut next = s.sql_format;
                        next.comma_position = comma_position;
                        s.set_sql_format(next, cx);
                    });
                }
            },
        );
        let lang_event_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if matches!(ev, WorkbenchEvent::LanguageChanged(_)) {
                    this.sync_selects(window, cx);
                    cx.notify();
                }
            },
        );
        let app_state_obs = cx.observe_in(&app_state, window, |this, _, window, cx| {
            this.sync_selects(window, cx);
            cx.notify();
        });
        Self {
            services,
            app_state,
            lang_select,
            sql_page_size_select,
            sql_format_style_select,
            sql_format_indent_select,
            sql_format_case_select,
            sql_format_comma_select,
            last_synced_pref: pref,
            last_synced_locale: ui_locale,
            last_synced_system_locale: sys_locale,
            _subs: vec![
                lang_select_sub,
                page_select_sub,
                style_select_sub,
                indent_select_sub,
                case_select_sub,
                comma_select_sub,
                lang_event_sub,
                app_state_obs,
            ],
        }
    }

    fn sync_selects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (pref, ui_locale, sys_locale, cur_page_size, cur_fmt) = {
            let st = self.app_state.read(cx);
            (
                st.language_preference(),
                st.locale(),
                st.system_locale(),
                st.sql_page_size,
                st.sql_format,
            )
        };
        let locale_changed = ui_locale != self.last_synced_locale;
        if pref != self.last_synced_pref
            || locale_changed
            || sys_locale != self.last_synced_system_locale
        {
            self.last_synced_pref = pref;
            self.last_synced_locale = ui_locale;
            self.last_synced_system_locale = sys_locale;
            let items = build_language_select_items(ui_locale, sys_locale);
            self.lang_select.update(cx, |sel, cx| {
                sel.set_items(SearchableVec::new(items), window, cx);
                sel.set_selected_value(&pref, window, cx);
            });
        }
        if locale_changed {
            let page_items = build_sql_page_size_items(ui_locale);
            self.sql_page_size_select.update(cx, |sel, cx| {
                sel.set_items(SearchableVec::new(page_items), window, cx);
                sel.set_selected_value(&cur_page_size, window, cx);
            });
            let style_items = build_sql_format_style_items(ui_locale);
            self.sql_format_style_select.update(cx, |sel, cx| {
                sel.set_items(SearchableVec::new(style_items), window, cx);
                sel.set_selected_value(&cur_fmt.style, window, cx);
            });
            let indent_items = build_sql_format_indent_items(ui_locale);
            self.sql_format_indent_select.update(cx, |sel, cx| {
                sel.set_items(SearchableVec::new(indent_items), window, cx);
                sel.set_selected_value(&cur_fmt.indent, window, cx);
            });
            let case_items = build_sql_format_case_items(ui_locale);
            self.sql_format_case_select.update(cx, |sel, cx| {
                sel.set_items(SearchableVec::new(case_items), window, cx);
                sel.set_selected_value(&cur_fmt.keyword_case, window, cx);
            });
            let comma_items = build_sql_format_comma_items(ui_locale);
            self.sql_format_comma_select.update(cx, |sel, cx| {
                sel.set_items(SearchableVec::new(comma_items), window, cx);
                sel.set_selected_value(&cur_fmt.comma_position, window, cx);
            });
        } else {
            if self.sql_page_size_select.read(cx).selected_value() != Some(&cur_page_size) {
                self.sql_page_size_select.update(cx, |sel, cx| {
                    sel.set_selected_value(&cur_page_size, window, cx)
                });
            }
            if self.sql_format_style_select.read(cx).selected_value() != Some(&cur_fmt.style) {
                self.sql_format_style_select.update(cx, |sel, cx| {
                    sel.set_selected_value(&cur_fmt.style, window, cx)
                });
            }
            if self.sql_format_indent_select.read(cx).selected_value() != Some(&cur_fmt.indent) {
                self.sql_format_indent_select.update(cx, |sel, cx| {
                    sel.set_selected_value(&cur_fmt.indent, window, cx)
                });
            }
            if self.sql_format_case_select.read(cx).selected_value() != Some(&cur_fmt.keyword_case)
            {
                self.sql_format_case_select.update(cx, |sel, cx| {
                    sel.set_selected_value(&cur_fmt.keyword_case, window, cx)
                });
            }
            if self.sql_format_comma_select.read(cx).selected_value()
                != Some(&cur_fmt.comma_position)
            {
                self.sql_format_comma_select.update(cx, |sel, cx| {
                    sel.set_selected_value(&cur_fmt.comma_position, window, cx)
                });
            }
        }
    }
}

impl Render for GeneralSettingsPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale, export_dir, has_custom_export, sql_format) = {
            let st = self.app_state.read(cx);
            (
                st.tokens(),
                st.locale(),
                st.default_export_dir(),
                st.last_export_dir.is_some(),
                st.sql_format,
            )
        };
        let active_mono_family = cx.theme().mono_font_family.clone();
        let active_mono_size = cx.theme().mono_font_size;
        let data_dir = self.services.store.home().root().display().to_string();
        let logs_dir = self.services.store.home().logs_dir().display().to_string();
        let export_dir_str = export_dir.display().to_string();
        let data_dir_copy = data_dir.clone();

        let lang_control = div()
            .w(px(220.0))
            .child(
                styled_form_select(&self.lang_select, &tokens, false)
                    .id("set-language-select")
                    .accessibility_label(SettingsMsg::GeneralLanguageLabel.get(locale)),
            )
            .into_any_element();

        let pick_dir_prompt = SettingsMsg::GeneralPickDirPrompt.get(locale);
        let export_controls = div()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .child(
                Button::new("set-pick-export-dir")
                    .outline()
                    .small()
                    .icon(IconName::FolderOpen)
                    .label(SettingsMsg::GeneralPickDirBtn.get(locale))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let rx = cx.prompt_for_paths(PathPromptOptions {
                            files: false,
                            directories: true,
                            multiple: false,
                            prompt: Some(pick_dir_prompt.into()),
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
                        .label(SettingsMsg::GeneralResetDefault.get(locale))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state
                                .update(cx, |s, cx| s.set_export_dir(None, cx));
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
                    .label(SettingsMsg::GeneralDataDirBtn.get(locale))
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
                    .label(SettingsMsg::GeneralLogsDirBtn.get(locale))
                    .tooltip(logs_dir)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state
                            .update(cx, |_, cx| cx.emit(WorkbenchEvent::OpenLogsDir));
                    })),
            )
            .child(
                zql_icon_button("set-copy-data-dir", IconName::Copy)
                    .tooltip(SettingsMsg::GeneralCopyDataDirTooltip.get(locale))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(data_dir_copy.clone()));
                    }),
            )
            .into_any_element();

        let cli_control = Button::new("set-install-cli")
            .outline()
            .small()
            .icon(IconName::Terminal)
            .label(SettingsMsg::GeneralInstallCliBtn.get(locale))
            .on_click(cx.listener(|this, _, _, cx| {
                this.app_state
                    .update(cx, |_, cx| cx.emit(WorkbenchEvent::InstallZqlCli));
            }))
            .into_any_element();

        let sql_page_size_control = div()
            .w(px(220.0))
            .child(
                styled_form_select(&self.sql_page_size_select, &tokens, false)
                    .id("set-sql-page-size"),
            )
            .into_any_element();

        let fmt_field = |label: &'static str, control: gpui_kit::AnyElement| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(SPACE_XS))
                .child(
                    div()
                        .text_size(px(FONT_SM))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(label),
                )
                .child(control)
        };

        let sql_format_style_control = styled_form_select(&self.sql_format_style_select, &tokens, false)
            .id("set-sql-format-style")
            .accessibility_label(SettingsMsg::GeneralSqlFormatStyleLabel.get(locale))
            .into_any_element();

        let sql_format_indent_control = styled_form_select(&self.sql_format_indent_select, &tokens, false)
            .id("set-sql-format-indent")
            .accessibility_label(SettingsMsg::GeneralSqlFormatIndentLabel.get(locale))
            .into_any_element();

        let sql_format_case_control = styled_form_select(&self.sql_format_case_select, &tokens, false)
            .id("set-sql-format-case")
            .accessibility_label(SettingsMsg::GeneralSqlFormatCaseLabel.get(locale))
            .into_any_element();

        let sql_format_comma_control = styled_form_select(&self.sql_format_comma_select, &tokens, false)
            .id("set-sql-format-comma")
            .accessibility_label(SettingsMsg::GeneralSqlFormatCommaLabel.get(locale))
            .into_any_element();

        let sql_format_indent_joins_switch = Switch::new("set-sql-format-indent-joins")
            .disabled(sql_format.style == SqlFormatStyle::River)
            .checked(sql_format.indent_joins)
            .label(SettingsMsg::GeneralSqlFormatIndentJoinsLabel.get(locale))
            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                let enabled = *checked;
                this.app_state.update(cx, |s, cx| {
                    let mut next = s.sql_format;
                    next.indent_joins = enabled;
                    s.set_sql_format(next, cx);
                });
            }))
            .into_any_element();

        let sql_format_break_cols_switch = Switch::new("set-sql-format-break-cols")
            .disabled(sql_format.style == SqlFormatStyle::Compact)
            .checked(sql_format.break_select_columns)
            .label(SettingsMsg::GeneralSqlFormatBreakColsLabel.get(locale))
            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                let enabled = *checked;
                this.app_state.update(cx, |s, cx| {
                    let mut next = s.sql_format;
                    next.break_select_columns = enabled;
                    s.set_sql_format(next, cx);
                });
            }))
            .into_any_element();

        let reset_sql_format_btn = Button::new("set-sql-format-reset")
            .outline()
            .small()
            .label(SettingsMsg::GeneralResetDefault.get(locale))
            .disabled(sql_format == SqlFormatOptions::default())
            .on_click(cx.listener(|this, _, _, cx| {
                this.app_state.update(cx, |s, cx| s.reset_sql_format(cx));
            }))
            .into_any_element();

        let formatted_preview = SqlFormatter::format_with_options(
            SQL_FORMAT_PREVIEW_SAMPLE,
            DbType::Oracle,
            &sql_format,
        );
        let mut preview_lines = div()
            .w_full()
            .px(px(SPACE_MD))
            .py(px(SPACE_SM))
            .rounded(ThemeTokens::radius_md())
            .bg(control_well_bg(&tokens))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .font_family(active_mono_family)
            .text_size(active_mono_size)
            .flex()
            .flex_col()
            .gap(px(SPACE_2XS))
            .overflow_hidden();
        for (line_idx, raw_line) in formatted_preview.lines().enumerate() {
            let display_line = raw_line.replace('\t', "    ");
            preview_lines = preview_lines.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap(px(SPACE_MD))
                    .child(
                        div()
                            .w(px(20.0))
                            .flex_shrink_0()
                            .text_right()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.line_number))
                            .child(format!("{}", line_idx + 1)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .truncate()
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(display_line),
                    ),
            );
        }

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
                            .child(group_header(
                                SettingsMsg::GeneralLangAndQuery.get(locale),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::GeneralLanguageLabel.get(locale),
                                Some(SettingsMsg::GeneralLanguageSubtitle.get(locale).into()),
                                lang_control,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::GeneralPageSizeLabel.get(locale),
                                Some(SettingsMsg::GeneralPageSizeSubtitle.get(locale).into()),
                                sql_page_size_control,
                                true,
                                &tokens,
                            )),
                    )
                    .child(
                        settings_card(&tokens)
                            .gap(px(SPACE_MD))
                            .child(group_header(
                                SettingsMsg::GeneralSqlFormatGroup.get(locale),
                                Some(SettingsMsg::GeneralSqlFormatGroupSub.get(locale).into()),
                                Some(reset_sql_format_btn),
                                &tokens,
                            ))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .gap(px(SPACE_LG))
                                    .child(fmt_field(
                                        SettingsMsg::GeneralSqlFormatStyleLabel.get(locale),
                                        sql_format_style_control,
                                    ))
                                    .child(fmt_field(
                                        SettingsMsg::GeneralSqlFormatIndentLabel.get(locale),
                                        sql_format_indent_control,
                                    )),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .gap(px(SPACE_LG))
                                    .child(fmt_field(
                                        SettingsMsg::GeneralSqlFormatCaseLabel.get(locale),
                                        sql_format_case_control,
                                    ))
                                    .child(fmt_field(
                                        SettingsMsg::GeneralSqlFormatCommaLabel.get(locale),
                                        sql_format_comma_control,
                                    )),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(SPACE_LG))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(sql_format_indent_joins_switch),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(sql_format_break_cols_switch),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_XS))
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_muted))
                                            .child(
                                                SettingsMsg::GeneralSqlFormatPreviewLabel
                                                    .get(locale),
                                            ),
                                    )
                                    .child(preview_lines),
                            ),
                    )
                    .child(
                        settings_card(&tokens)
                            .gap(px(SPACE_SM))
                            .child(group_header(
                                SettingsMsg::GeneralLocalAndExport.get(locale),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::GeneralExportDirLabel.get(locale),
                                Some(export_dir_str.into()),
                                export_controls,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::GeneralWorkspaceDirLabel.get(locale),
                                Some(SettingsMsg::GeneralWorkspaceDirSubtitle.get(locale).into()),
                                local_tools_controls,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::GeneralCliLabel.get(locale),
                                Some(SettingsMsg::GeneralCliSubtitle.get(locale).into()),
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

fn build_font_family_items(
    installed_mono_fonts: &[String],
    current_font: Option<&str>,
    locale: Locale,
) -> Vec<PlainSelectItem<Option<String>>> {
    let mut font_items: Vec<PlainSelectItem<Option<String>>> = vec![PlainSelectItem::new(
        None,
        SettingsMsg::AppearanceSystemMono.get(locale),
    )];
    for name in installed_mono_fonts {
        font_items.push(PlainSelectItem::new(Some(name.clone()), name.clone()));
    }
    if let Some(custom) = current_font
        && !installed_mono_fonts
            .iter()
            .any(|f| f.eq_ignore_ascii_case(custom))
    {
        font_items.push(PlainSelectItem::new(
            Some(custom.to_string()),
            custom.to_string(),
        ));
    }
    font_items
}

pub struct AppearanceSettingsPanelView {
    app_state: Entity<AppState>,
    installed_mono_fonts: Vec<String>,
    last_synced_locale: Locale,
    font_family_select: Entity<SelectState<SearchableVec<PlainSelectItem<Option<String>>>>>,
    font_size_select: Entity<SelectState<SearchableVec<PlainSelectItem<u32>>>>,
    _subs: Vec<Subscription>,
}

impl AppearanceSettingsPanelView {
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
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

        let (initial_locale, current_font, current_font_size) = {
            let st = app_state.read(cx);
            (
                st.locale(),
                st.editor_font_family.clone(),
                nearest_editor_font_size(st.editor_font_size),
            )
        };
        let font_items = build_font_family_items(
            &installed_mono_fonts,
            current_font.as_deref(),
            initial_locale,
        );
        let init_ix = font_items
            .iter()
            .position(|it| match (&it.value, &current_font) {
                (None, None) => true,
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                _ => false,
            })
            .unwrap_or(0);
        let font_family_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(font_items),
                Some(IndexPath::new(init_ix)),
                window,
                cx,
            )
            .searchable(true)
        });
        let init_size_ix = EDITOR_FONT_SIZES
            .iter()
            .position(|&sz| sz == current_font_size)
            .unwrap_or(1);
        let font_size_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_editor_font_size_items()),
                Some(IndexPath::new(init_size_ix)),
                window,
                cx,
            )
            .searchable(false)
        });

        let select_sub = cx.subscribe_in(
            &font_family_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<Option<String>>>>, _, cx| {
                if let SelectEvent::Confirm(Some(chosen)) = ev {
                    let next = chosen.clone();
                    this.app_state
                        .update(cx, |s, cx| s.set_editor_font_family(next, cx));
                }
            },
        );
        let font_size_sub = cx.subscribe_in(
            &font_size_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<u32>>>, _, cx| {
                if let SelectEvent::Confirm(Some(sz)) = ev {
                    let next = *sz as f32;
                    this.app_state
                        .update(cx, |s, cx| s.set_editor_font_size(next, cx));
                }
            },
        );
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(loc) = ev {
                    this.sync_font_select(*loc, window, cx);
                    cx.notify();
                }
            },
        );
        let app_state_sub = cx.observe_in(&app_state, window, |this, app_state, window, cx| {
            let (loc, cur, cur_size) = {
                let st = app_state.read(cx);
                (
                    st.locale(),
                    st.editor_font_family.clone(),
                    nearest_editor_font_size(st.editor_font_size),
                )
            };
            if loc != this.last_synced_locale {
                this.sync_font_select(loc, window, cx);
            } else if this.font_family_select.read(cx).selected_value() != Some(&cur) {
                this.font_family_select
                    .update(cx, |s, cx| s.set_selected_value(&cur, window, cx));
            }
            if this.font_size_select.read(cx).selected_value() != Some(&cur_size) {
                this.font_size_select
                    .update(cx, |s, cx| s.set_selected_value(&cur_size, window, cx));
            }
            cx.notify();
        });
        Self {
            app_state,
            installed_mono_fonts,
            last_synced_locale: initial_locale,
            font_family_select,
            font_size_select,
            _subs: vec![select_sub, font_size_sub, lang_sub, app_state_sub],
        }
    }

    fn sync_font_select(&mut self, locale: Locale, window: &mut Window, cx: &mut Context<Self>) {
        self.last_synced_locale = locale;
        let cur = self.app_state.read(cx).editor_font_family.clone();
        let items = build_font_family_items(&self.installed_mono_fonts, cur.as_deref(), locale);
        self.font_family_select.update(cx, |sel, cx| {
            sel.set_items(SearchableVec::new(items), window, cx);
            sel.set_selected_value(&cur, window, cx);
        });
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
                        .child(
                            div()
                                .size(px(4.0))
                                .rounded(px(99.0))
                                .bg(ThemeTokens::color(preview.danger)),
                        )
                        .child(
                            div()
                                .size(px(4.0))
                                .rounded(px(99.0))
                                .bg(ThemeTokens::color(preview.warning)),
                        )
                        .child(
                            div()
                                .size(px(4.0))
                                .rounded(px(99.0))
                                .bg(ThemeTokens::color(preview.success)),
                        ),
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
                            .child(Icon::new(IconName::Check).size(px(ICON_XS)).text_color(
                                ThemeTokens::color(current_tokens.primary_foreground()),
                            )),
                    )
                }),
        )
}

impl Render for AppearanceSettingsPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale, theme_mode, follow_system, sidebar_default_open, explorer_width) = {
            let st = self.app_state.read(cx);
            (
                st.tokens(),
                st.locale(),
                st.theme_mode,
                st.theme_follow_system,
                !st.preferred_explorer_collapsed(),
                st.explorer_width,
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
                SettingsMsg::AppearanceThemeTitle.get(locale),
                Some(SettingsMsg::AppearanceThemeSubtitle.get(locale).into()),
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
                            SettingsMsg::AppearanceLightTitle.get(locale),
                            SettingsMsg::AppearanceLightSubtitle.get(locale),
                            !follow_system && theme_mode == ThemeMode::Light,
                            &tokens,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state
                                .update(cx, |s, cx| s.set_theme_mode(ThemeMode::Light, cx));
                        })),
                    )
                    .child(
                        render_large_theme_card(
                            ("settings-theme-card", 1),
                            ThemeMode::Dark,
                            SettingsMsg::AppearanceDarkTitle.get(locale),
                            SettingsMsg::AppearanceDarkSubtitle.get(locale),
                            !follow_system && theme_mode == ThemeMode::Dark,
                            &tokens,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state
                                .update(cx, |s, cx| s.set_theme_mode(ThemeMode::Dark, cx));
                        })),
                    ),
            )
            .child(
                settings_card(&tokens).child(setting_row(
                    SettingsMsg::AppearanceFollowSystemTitle.get(locale),
                    Some(
                        SettingsMsg::AppearanceFollowSystemSubtitle
                            .get(locale)
                            .into(),
                    ),
                    Switch::new("settings-theme-follow-system")
                        .checked(follow_system)
                        .on_change(cx.listener(|this, checked: &bool, window, cx| {
                            let follow = *checked;
                            let appearance = window.appearance();
                            this.app_state.update(cx, |s, cx| {
                                s.set_theme_follow_system(follow, appearance, cx);
                            });
                        }))
                        .into_any_element(),
                    true,
                    &tokens,
                )),
            );

        let sidebar_switch = Switch::new("settings-sidebar-default-open")
            .checked(sidebar_default_open)
            .on_change(cx.listener(|this, checked: &bool, _, cx| {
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
            .child(mono_code_badge(format!("{width_rounded} px"), &tokens))
            .child(
                Button::new("settings-reset-sidebar-width")
                    .outline()
                    .small()
                    .label(SettingsMsg::AppearanceResetSidebarWidth.get(locale))
                    .disabled((explorer_width - 252.0).abs() < 1.0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state
                            .update(cx, |s, cx| s.reset_explorer_width(cx));
                    })),
            )
            .into_any_element();

        let font_picker = div()
            .w(px(220.0))
            .child(
                styled_form_select(&self.font_family_select, &tokens, false)
                    .id("settings-editor-font-family")
                    .search_placeholder(SettingsMsg::AppearanceFontSearchPlaceholder.get(locale)),
            )
            .into_any_element();

        let size_control = div()
            .w(px(220.0))
            .child(
                styled_form_select(&self.font_size_select, &tokens, false)
                    .id("settings-font-size-select")
                    .accessibility_label(SettingsMsg::AppearanceFontSizeLabel.get(locale)),
            )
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
                            .child(group_header(
                                SettingsMsg::AppearanceSidebarGroup.get(locale),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::AppearanceSidebarDefaultOpen.get(locale),
                                Some(
                                    SettingsMsg::AppearanceSidebarDefaultOpenSub
                                        .get(locale)
                                        .into(),
                                ),
                                sidebar_switch,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::AppearanceSidebarWidth.get(locale),
                                Some(SettingsMsg::AppearanceSidebarWidthSub.get(locale).into()),
                                sidebar_width_controls,
                                true,
                                &tokens,
                            )),
                    )
                    .child(
                        settings_card(&tokens)
                            .gap(px(SPACE_SM))
                            .child(group_header(
                                SettingsMsg::AppearanceFontGroup.get(locale),
                                Some(SettingsMsg::AppearanceFontGroupSub.get(locale).into()),
                                None,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::AppearanceFontFamilyLabel.get(locale),
                                Some(SettingsMsg::AppearanceFontFamilySub.get(locale).into()),
                                font_picker,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::AppearanceFontSizeLabel.get(locale),
                                Some(SettingsMsg::AppearanceFontSizeSub.get(locale).into()),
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
                                            .child(SettingsMsg::AppearanceLivePreview.get(locale)),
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

const SHORTCUT_RECORDING_OVERLAY_KEY: &str = "settings-shortcut-recording";

pub struct ShortcutsSettingsPanelView {
    app_state: Entity<AppState>,
    focus_handle: FocusHandle,
    filter_input: Entity<InputState>,
    recording_id: Option<&'static str>,
    feedback: Option<(bool, String)>,
    _subscriptions: Vec<Subscription>,
}

impl ShortcutsSettingsPanelView {
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial_locale = app_state.read(cx).locale();
        let filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(SettingsMsg::ShortcutsSearchPlaceholder.get(initial_locale))
                .clean_on_escape()
        });
        let input_sub = cx.subscribe_in(&filter_input, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    this.filter_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            SettingsMsg::ShortcutsSearchPlaceholder.get(*locale),
                            window,
                            cx,
                        );
                    });
                    cx.notify();
                }
            },
        );
        let app_obs = cx.observe(&app_state, |this, state, cx| {
            let st = state.read(cx);
            if this.recording_id.is_some()
                && (!st.management_open
                    || st.settings_section != zql_ui_shell::SettingsSection::Shortcuts)
            {
                this.set_recording(None, cx);
                return;
            }
            cx.notify();
        });
        Self {
            app_state,
            focus_handle: cx.focus_handle(),
            filter_input,
            recording_id: None,
            feedback: None,
            _subscriptions: vec![input_sub, lang_sub, app_obs],
        }
    }

    fn set_recording(&mut self, id: Option<&'static str>, cx: &mut Context<Self>) {
        self.recording_id = id;
        self.app_state.update(cx, |s, cx| {
            if s.set_local_modal_active(SHORTCUT_RECORDING_OVERLAY_KEY, id.is_some()) {
                cx.notify();
            }
        });
    }

    fn begin_recording(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.set_recording(Some(id), cx);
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
            self.set_recording(None, cx);
            self.feedback = None;
            cx.notify();
            return;
        }
        let locale = self.app_state.read(cx).locale();
        match keystroke_to_binding_str_for(&ev.keystroke, locale) {
            Err(reason) => {
                self.feedback = Some((false, reason.to_string()));
                cx.notify();
            }
            Ok(binding) => {
                let overrides = self.app_state.read(cx).custom_shortcuts.clone();
                if let Some(conflict) = find_shortcut_conflict(target_id, &binding, &overrides) {
                    self.feedback = Some((
                        false,
                        format_shortcut_conflict(
                            &format_keystroke_for_display(&binding),
                            conflict.label_for(locale),
                            locale,
                        ),
                    ));
                    cx.notify();
                    return;
                }
                let display = format_keystroke_for_display(&binding);
                self.app_state.update(cx, |s, cx| {
                    s.set_custom_shortcut(target_id, binding, cx);
                });
                self.set_recording(None, cx);
                self.feedback = Some((true, format_shortcut_updated(&display, locale)));
                cx.notify();
            }
        }
    }
}

impl Render for ShortcutsSettingsPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale, custom_shortcuts) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale(), st.custom_shortcuts.clone())
        };
        let keyword = self
            .filter_input
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();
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
                        d.child(tinted_badge(
                            format_shortcut_customized_count(custom_count, locale),
                            tokens.primary,
                            &tokens,
                        ))
                    })
                    .child(
                        Button::new("settings-shortcuts-reset-all")
                            .outline()
                            .small()
                            .icon(IconName::Undo2)
                            .label(SettingsMsg::ShortcutsResetAll.get(locale))
                            .disabled(custom_count == 0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let loc = this.app_state.read(cx).locale();
                                this.set_recording(None, cx);
                                this.app_state
                                    .update(cx, |s, cx| s.reset_all_custom_shortcuts(cx));
                                this.feedback = Some((
                                    true,
                                    SettingsMsg::ShortcutsResetAllDone.get(loc).to_string(),
                                ));
                                cx.notify();
                            })),
                    ),
            );

        let mut cards: Vec<gpui_kit::AnyElement> = Vec::new();
        for cat in ShortcutCategory::ALL {
            let cat_label = cat.label_for(locale);
            let items: Vec<_> = ALL_SHORTCUT_DESCRIPTORS
                .iter()
                .filter(|d| d.category_kind == cat)
                .filter(|d| {
                    if keyword.is_empty() {
                        return true;
                    }
                    let raw = effective_shortcut_raw(d.id, &custom_shortcuts);
                    let display = format_keystroke_for_display(&raw).to_ascii_lowercase();
                    d.label_for(locale).to_ascii_lowercase().contains(&keyword)
                        || d.category_for(locale)
                            .to_ascii_lowercase()
                            .contains(&keyword)
                        || d.label_for(Locale::En)
                            .to_ascii_lowercase()
                            .contains(&keyword)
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
                .child(group_header(cat_label, None, None, &tokens))
                .children(items.into_iter().enumerate().map(|(ix, desc)| {
                    let is_last = ix + 1 == total;
                    let is_recording = recording_id == Some(desc.id);
                    let raw = effective_shortcut_raw(desc.id, &custom_shortcuts);
                    let display = format_keystroke_for_display(&raw);
                    let is_customized = custom_shortcuts.contains_key(desc.id);
                    let desc_id = desc.id;
                    let desc_label = desc.label_for(locale);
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
                            .child(tinted_badge(
                                SettingsMsg::ShortcutsRecordingPrompt.get(locale),
                                tokens.primary,
                                &tokens,
                            ))
                            .child(
                                Button::new(("sc-cancel", ix))
                                    .ghost()
                                    .small()
                                    .label(SettingsMsg::ShortcutsCancel.get(locale))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_recording(None, cx);
                                        this.feedback = None;
                                        cx.notify();
                                    })),
                            );
                    } else {
                        if display.is_empty() {
                            right = right.child(neutral_badge(
                                SettingsMsg::ShortcutsUnassigned.get(locale),
                                &tokens,
                            ));
                        } else {
                            right = right.child(kbd_chip(display, &tokens));
                        }
                        if desc.customizable {
                            right = right.child(
                                Button::new(SharedString::from(format!("sc-edit-{desc_id}")))
                                    .ghost()
                                    .small()
                                    .label(SettingsMsg::ShortcutsEdit.get(locale))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.begin_recording(desc_id, window, cx);
                                    })),
                            );
                            if is_customized {
                                right = right.child(
                                    zql_icon_button(
                                        SharedString::from(format!("sc-reset-{desc_id}")),
                                        IconName::Undo2,
                                    )
                                    .tooltip(SettingsMsg::ShortcutsResetTooltip.get(locale))
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            let loc = this.app_state.read(cx).locale();
                                            this.app_state.update(cx, |s, cx| {
                                                s.reset_custom_shortcut(desc_id, cx);
                                            });
                                            this.feedback = Some((
                                                true,
                                                format_shortcut_reset_single(
                                                    desc.label_for(loc),
                                                    loc,
                                                ),
                                            ));
                                            cx.notify();
                                        },
                                    )),
                                );
                            }
                        } else {
                            right = right.child(neutral_badge(
                                SettingsMsg::ShortcutsFixed.get(locale),
                                &tokens,
                            ));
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
                                        .child(desc_label),
                                )
                                .when(is_customized, |d| {
                                    d.child(tinted_badge(
                                        SettingsMsg::ShortcutsModified.get(locale),
                                        tokens.primary,
                                        &tokens,
                                    ))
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
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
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
                        d.child(PanelEmpty::render(
                            IconName::Search,
                            SettingsMsg::ShortcutsNoMatch.get(locale),
                            None,
                            &tokens,
                        ))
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
    pub fn new(app_state: Entity<AppState>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            _app_state_sub,
        }
    }
}

impl Render for AboutSettingsPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale, auto_check_updates) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale(), st.auto_check_updates)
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
                                        .child(tinted_badge(
                                            format!("v{APP_VERSION}"),
                                            tokens.primary,
                                            &tokens,
                                        ))
                                        .child(neutral_badge(platform_tag, &tokens)),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(SettingsMsg::AboutTagline.get(locale)),
                                ),
                        ),
                ),
        );

        let auto_update_switch = Switch::new("settings-auto-check-updates")
            .checked(auto_check_updates)
            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                this.app_state
                    .update(cx, |s, cx| s.set_auto_check_updates(*checked, cx));
            }))
            .into_any_element();

        let check_update_btn = Button::new("settings-check-updates")
            .outline()
            .small()
            .icon(IconName::RefreshCw)
            .label(SettingsMsg::AboutCheckUpdatesBtn.get(locale))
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
                .on_click(move |_, _, cx| {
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
                                SettingsMsg::AboutUpdatesGroup.get(locale),
                                Some(SettingsMsg::AboutUpdatesGroupSub.get(locale).into()),
                                None,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::AboutAutoCheckLabel.get(locale),
                                Some(SettingsMsg::AboutAutoCheckSub.get(locale).into()),
                                auto_update_switch,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::AboutSoftwareUpdateLabel.get(locale),
                                Some(format_about_current_version(APP_VERSION, locale).into()),
                                check_update_btn,
                                true,
                                &tokens,
                            )),
                    )
                    .child(
                        settings_card(&tokens)
                            .gap(px(SPACE_XS))
                            .child(group_header(
                                SettingsMsg::AboutLinksGroup.get(locale),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(link_row(
                                "about-link-changelog",
                                IconName::FileText,
                                SettingsMsg::AboutChangelogTitle.get(locale),
                                SettingsMsg::AboutChangelogDesc.get(locale),
                                URL_RELEASES,
                                false,
                            ))
                            .child(link_row(
                                "about-link-github",
                                IconName::Code,
                                "GitHub",
                                SettingsMsg::AboutGithubDesc.get(locale),
                                URL_GITHUB,
                                false,
                            ))
                            .child(link_row(
                                "about-link-license",
                                IconName::ShieldCheck,
                                SettingsMsg::AboutLicenseTitle.get(locale),
                                "Apache-2.0 License",
                                URL_LICENSE,
                                true,
                            )),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::contains_cjk;

    #[test]
    fn language_select_items_include_all_four_options_with_dynamic_system_label_and_endonyms() {
        for &ui_locale in Locale::ALL {
            for &sys_locale in Locale::ALL {
                let items = build_language_select_items(ui_locale, sys_locale);
                assert_eq!(items.len(), 4);
                assert_eq!(items[0].preference, LanguagePreference::System);
                assert_eq!(items[1].preference, LanguagePreference::ZhCn);
                assert_eq!(items[2].preference, LanguagePreference::ZhTw);
                assert_eq!(items[3].preference, LanguagePreference::En);

                // Endonyms for concrete languages never change with UI locale.
                assert_eq!(items[1].label.as_ref(), "简体中文");
                assert_eq!(items[2].label.as_ref(), "繁體中文");
                assert_eq!(items[3].label.as_ref(), "English");

                // Follow System option adapts dynamically and stays CJK-free in English.
                assert!(!items[0].label.is_empty());
                if ui_locale == Locale::En {
                    assert!(
                        !contains_cjk(items[0].label.as_ref()),
                        "English system option must not contain CJK: {:?}",
                        items[0].label
                    );
                }
            }
        }

        assert_eq!(
            build_language_select_items(Locale::ZhCn, Locale::ZhCn)[0]
                .label
                .as_ref(),
            "跟随系统（简体中文）"
        );
        assert_eq!(
            build_language_select_items(Locale::ZhTw, Locale::ZhTw)[0]
                .label
                .as_ref(),
            "跟隨系統（繁體中文）"
        );
        assert_eq!(
            build_language_select_items(Locale::En, Locale::En)[0]
                .label
                .as_ref(),
            "Follow System (English)"
        );
        assert_eq!(
            build_language_select_items(Locale::En, Locale::ZhCn)[0]
                .label
                .as_ref(),
            "Follow System (zh-CN)"
        );
    }

    #[test]
    fn language_select_index_matches_all_preferences_and_app_state_sync() {
        let items = build_language_select_items(Locale::ZhCn, Locale::En);
        for &pref in LanguagePreference::ALL {
            let ix = language_select_index(pref);
            assert_eq!(items[ix].preference, pref);
        }

        // Verify preference transitions match AppState::apply_language_preference semantics.
        let mut state = AppState::new(None);
        let (changed, next_loc) = state.apply_language_preference(LanguagePreference::En);
        assert!(changed || state.locale() == Locale::En);
        assert_eq!(state.language_preference(), LanguagePreference::En);
        assert_eq!(state.locale(), Locale::En);
        if changed {
            assert_eq!(next_loc, Some(Locale::En));
        }

        let (changed_tw, next_tw) = state.apply_language_preference(LanguagePreference::ZhTw);
        assert!(changed_tw);
        assert_eq!(next_tw, Some(Locale::ZhTw));
        assert_eq!(state.language_preference(), LanguagePreference::ZhTw);
        assert_eq!(state.locale(), Locale::ZhTw);

        let (changed_sys, _) = state.apply_language_preference(LanguagePreference::System);
        assert!(changed_sys);
        assert_eq!(state.language_preference(), LanguagePreference::System);
        assert_eq!(state.locale(), state.system_locale());
    }

    #[test]
    fn shortcut_categories_cover_every_descriptor_trilingually() {
        for &loc in Locale::ALL {
            let mut covered = 0usize;
            for cat in ShortcutCategory::ALL {
                let cat_lbl = cat.label_for(loc);
                assert!(!cat_lbl.is_empty());
                if loc == Locale::En {
                    assert!(!contains_cjk(cat_lbl));
                }
                for desc in ALL_SHORTCUT_DESCRIPTORS
                    .iter()
                    .filter(|d| d.category_kind == cat)
                {
                    let lbl = desc.label_for(loc);
                    assert!(!lbl.is_empty());
                    if loc == Locale::En {
                        assert!(!contains_cjk(lbl));
                    }
                    covered += 1;
                }
            }
            assert_eq!(covered, ALL_SHORTCUT_DESCRIPTORS.len());
        }
    }

    #[test]
    fn editor_font_size_select_items_and_rounding_match_supported_presets() {
        let items = build_editor_font_size_items();
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].value, 13);
        assert_eq!(items[0].label.as_ref(), "13px");
        assert_eq!(items[3].value, 16);
        assert_eq!(items[3].label.as_ref(), "16px");

        assert_eq!(nearest_editor_font_size(12.0), 13);
        assert_eq!(nearest_editor_font_size(14.2), 14);
        assert_eq!(nearest_editor_font_size(15.8), 16);
    }
}
