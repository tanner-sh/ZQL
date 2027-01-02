//! System Settings sub-panels (`General`, `Appearance`, `SqlFormat`, `Shortcuts`, `About`), paired
//! with `McpPanelView` and `ConfigArchivePanelView` to form the System Settings workspace.

use crate::i18n::settings::{
    SettingsMsg, format_about_asset_meta, format_about_current_version, format_about_downloading,
    format_about_new_version, format_about_ready_to_install, format_about_up_to_date,
    format_language_preference_label, format_rows_per_page, format_shortcut_conflict,
    format_shortcut_customized_count, format_shortcut_reset_single, format_shortcut_updated,
};
use crate::runtime::update_weak;
use crate::select_item::PlainSelectItem;
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString,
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
use zql_client::WorkbenchClient;
use zql_core::i18n::{LanguagePreference, Locale};
use zql_core::{
    DbType, SqlCommaPosition, SqlFormatOptions, SqlFormatStyle, SqlIndentStyle, SqlKeywordCase,
};
use zql_dialects::SqlFormatter;
use zql_ui_shell::{
    ALL_SHORTCUT_DESCRIPTORS, AppState, AppUpdateState, FONT_MD, FONT_SM, FONT_XL, ICON_SM,
    ICON_XS, PanelEmpty, ROW_SETTING, ROW_SETTING_TWO_LINE, SPACE_2XL, SPACE_2XS, SPACE_LG,
    SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ShortcutCategory, ThemeMode, ThemeTokens,
    WorkbenchEvent, centered_content, control_well_bg, effective_shortcut_raw,
    find_shortcut_conflict, format_byte_size, format_keystroke_for_display,
    inline_feedback_banner, inline_spinner, kbd_chip, keystroke_to_binding_str_for,
    mono_code_badge, neutral_badge, plain_select_slot, progress_bar, section_group, setting_row,
    setting_row_with_action, settings_group, settings_list, styled_plain_select, tinted_badge,
    zql_brand_icon, zql_icon_button,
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

/// Low-emphasis inline action used next to row titles and group captions.
fn quiet_reset_button(id: &'static str, locale: Locale, tokens: &ThemeTokens) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .compact()
        .h(px(20.0))
        .text_color(ThemeTokens::color(tokens.text_muted))
        .label(SettingsMsg::GeneralResetDefault.get(locale))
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

/// Resolve desktop `ZQL_HOME` data and logs directories for display/copy without coupling to `zql-store`.
#[cfg(not(target_family = "wasm"))]
fn desktop_home_display_dirs() -> (String, String) {
    use std::path::PathBuf;
    let root = std::env::var("ZQL_HOME")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            #[cfg(target_os = "macos")]
            {
                std::env::var_os("HOME")
                    .map(|h| {
                        PathBuf::from(h)
                            .join("Library")
                            .join("Application Support")
                            .join("ZQL")
                    })
                    .unwrap_or_else(|| PathBuf::from(".zql"))
            }
            #[cfg(target_os = "windows")]
            {
                std::env::var_os("LOCALAPPDATA")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .map(|d| PathBuf::from(d).join("ZQL"))
                    .unwrap_or_else(|| PathBuf::from(".zql"))
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
                    PathBuf::from(xdg).join("zql")
                } else {
                    std::env::var_os("HOME")
                        .map(|h| PathBuf::from(h).join(".local").join("share").join("zql"))
                        .unwrap_or_else(|| PathBuf::from(".zql"))
                }
            }
        });
    let logs = root.join("logs");
    (root.display().to_string(), logs.display().to_string())
}

#[cfg(target_family = "wasm")]
fn desktop_home_display_dirs() -> (String, String) {
    (String::new(), String::new())
}

pub struct GeneralSettingsPanelView {
    _client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    lang_select: Entity<SelectState<SearchableVec<LanguageSelectItem>>>,
    sql_page_size_select: Entity<SelectState<SearchableVec<PlainSelectItem<usize>>>>,
    last_synced_pref: LanguagePreference,
    last_synced_locale: Locale,
    last_synced_system_locale: Locale,
    _subs: Vec<Subscription>,
}

impl GeneralSettingsPanelView {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (pref, ui_locale, sys_locale, initial_page_size) = {
            let st = app_state.read(cx);
            (
                st.language_preference(),
                st.locale(),
                st.system_locale(),
                st.sql_page_size,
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
            _client: client,
            app_state,
            lang_select,
            sql_page_size_select,
            last_synced_pref: pref,
            last_synced_locale: ui_locale,
            last_synced_system_locale: sys_locale,
            _subs: vec![
                lang_select_sub,
                page_select_sub,
                lang_event_sub,
                app_state_obs,
            ],
        }
    }

    fn sync_selects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (pref, ui_locale, sys_locale, cur_page_size) = {
            let st = self.app_state.read(cx);
            (
                st.language_preference(),
                st.locale(),
                st.system_locale(),
                st.sql_page_size,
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
        } else if self.sql_page_size_select.read(cx).selected_value() != Some(&cur_page_size) {
            self.sql_page_size_select.update(cx, |sel, cx| {
                sel.set_selected_value(&cur_page_size, window, cx)
            });
        }
    }
}

impl Render for GeneralSettingsPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale, export_dir, has_custom_export, local_fs) = {
            let st = self.app_state.read(cx);
            (
                st.tokens(),
                st.locale(),
                st.default_export_dir(),
                st.last_export_dir.is_some(),
                st.capabilities().local_filesystem,
            )
        };
        let (data_dir, logs_dir) = desktop_home_display_dirs();
        let export_dir_str = export_dir.display().to_string();
        let data_dir_copy = data_dir.clone();

        let lang_control = plain_select_slot(
            styled_plain_select(&self.lang_select, &tokens)
                .id("set-language-select")
                .accessibility_label(SettingsMsg::GeneralLanguageLabel.get(locale)),
        );
        let sql_page_size_control = plain_select_slot(
            styled_plain_select(&self.sql_page_size_select, &tokens)
                .id("set-sql-page-size")
                .accessibility_label(SettingsMsg::GeneralPageSizeLabel.get(locale)),
        );

        let pick_dir_prompt = SettingsMsg::GeneralPickDirPrompt.get(locale);
        let pick_export_dir = Button::new("set-pick-export-dir")
            .secondary()
            .small()
            .label(SettingsMsg::GeneralPickDirBtn.get(locale))
            .on_click(cx.listener(move |this, _, window, cx| {
                let platform = this.app_state.read(cx).platform().clone();
                let app_state = this.app_state.clone();
                let weak = cx.entity().downgrade();
                cx.spawn_in(window, async move |_, cx| {
                    match platform.pick_directory(pick_dir_prompt).await {
                        Ok(Some(first)) => {
                            app_state.update(cx, |s, cx| {
                                s.set_export_dir(Some(first), cx);
                            });
                            update_weak(&weak, cx, |_, _, cx| cx.notify());
                        }
                        Ok(None) => {}
                        Err(err) => {
                            app_state.update(cx, |s, cx| {
                                let loc = s.locale();
                                s.push_error(
                                    SettingsMsg::GeneralPickDirBtn.get(loc),
                                    None,
                                    err.message,
                                    cx,
                                );
                            });
                        }
                    }
                })
                .detach();
            }))
            .into_any_element();
        let reset_export_dir = has_custom_export.then(|| {
            quiet_reset_button("set-reset-export-dir", locale, &tokens)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.app_state
                        .update(cx, |s, cx| s.set_export_dir(None, cx));
                }))
                .into_any_element()
        });

        let data_dir_controls = div()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .child(
                Button::new("set-copy-data-dir")
                    .ghost()
                    .small()
                    .label(SettingsMsg::GeneralCopyPathBtn.get(locale))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(data_dir_copy.clone()));
                    }),
            )
            .child(
                Button::new("set-open-data-dir")
                    .secondary()
                    .small()
                    .label(SettingsMsg::GeneralOpenDirBtn.get(locale))
                    .tooltip(data_dir)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state
                            .update(cx, |_, cx| cx.emit(WorkbenchEvent::OpenDataDir));
                    })),
            )
            .into_any_element();
        let logs_dir_control = Button::new("set-open-logs-dir")
            .secondary()
            .small()
            .label(SettingsMsg::GeneralOpenDirBtn.get(locale))
            .tooltip(logs_dir)
            .on_click(cx.listener(|this, _, _, cx| {
                this.app_state
                    .update(cx, |_, cx| cx.emit(WorkbenchEvent::OpenLogsDir));
            }))
            .into_any_element();
        let cli_control = Button::new("set-install-cli")
            .secondary()
            .small()
            .label(SettingsMsg::GeneralInstallCliBtn.get(locale))
            .tooltip(SettingsMsg::GeneralInstallCliTooltip.get(locale))
            .on_click(cx.listener(|this, _, _, cx| {
                this.app_state
                    .update(cx, |_, cx| cx.emit(WorkbenchEvent::InstallZqlCli));
            }))
            .into_any_element();

        div()
            .id("settings-general-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .gap(px(SPACE_2XL))
                    .child(settings_group(
                        SettingsMsg::GeneralLanguageGroup.get(locale),
                        None,
                        settings_list(&tokens).child(setting_row(
                            SettingsMsg::GeneralLanguageLabel.get(locale),
                            None,
                            lang_control,
                            true,
                            &tokens,
                        )),
                        &tokens,
                    ))
                    .child(settings_group(
                        SettingsMsg::GeneralQueryGroup.get(locale),
                        None,
                        settings_list(&tokens).child(setting_row(
                            SettingsMsg::GeneralPageSizeLabel.get(locale),
                            Some(SettingsMsg::GeneralPageSizeSubtitle.get(locale).into()),
                            sql_page_size_control,
                            true,
                            &tokens,
                        )),
                        &tokens,
                    ))
                    .when(local_fs, |d| {
                        d.child(settings_group(
                            SettingsMsg::GeneralFilesGroup.get(locale),
                            None,
                            settings_list(&tokens)
                                .child(setting_row_with_action(
                                    SettingsMsg::GeneralExportDirLabel.get(locale),
                                    reset_export_dir,
                                    Some(export_dir_str.into()),
                                    pick_export_dir,
                                    false,
                                    &tokens,
                                ))
                                .child(setting_row(
                                    SettingsMsg::GeneralDataDirLabel.get(locale),
                                    Some(SettingsMsg::GeneralDataDirSubtitle.get(locale).into()),
                                    data_dir_controls,
                                    false,
                                    &tokens,
                                ))
                                .child(setting_row(
                                    SettingsMsg::GeneralLogsDirLabel.get(locale),
                                    None,
                                    logs_dir_control,
                                    true,
                                    &tokens,
                                )),
                            &tokens,
                        ))
                        .child(settings_group(
                            SettingsMsg::GeneralCliGroup.get(locale),
                            None,
                            settings_list(&tokens).child(setting_row(
                                SettingsMsg::GeneralCliLabel.get(locale),
                                Some(SettingsMsg::GeneralCliSubtitle.get(locale).into()),
                                cli_control,
                                true,
                                &tokens,
                            )),
                            &tokens,
                        ))
                    }),
            )
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------
// 2. SQL Format Settings (`SettingsSection::SqlFormat`)
// ---------------------------------------------------------------------------

pub struct SqlFormatSettingsPanelView {
    app_state: Entity<AppState>,
    sql_format_style_select: Entity<SelectState<SearchableVec<PlainSelectItem<SqlFormatStyle>>>>,
    sql_format_indent_select: Entity<SelectState<SearchableVec<PlainSelectItem<SqlIndentStyle>>>>,
    sql_format_case_select: Entity<SelectState<SearchableVec<PlainSelectItem<SqlKeywordCase>>>>,
    sql_format_comma_select:
        Entity<SelectState<SearchableVec<PlainSelectItem<SqlCommaPosition>>>>,
    last_synced_locale: Locale,
    _subs: Vec<Subscription>,
}

impl SqlFormatSettingsPanelView {
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (ui_locale, initial_fmt) = {
            let st = app_state.read(cx);
            (st.locale(), st.sql_format)
        };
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
            app_state,
            sql_format_style_select,
            sql_format_indent_select,
            sql_format_case_select,
            sql_format_comma_select,
            last_synced_locale: ui_locale,
            _subs: vec![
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
        let (ui_locale, cur_fmt) = {
            let st = self.app_state.read(cx);
            (st.locale(), st.sql_format)
        };
        if ui_locale != self.last_synced_locale {
            self.last_synced_locale = ui_locale;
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

impl Render for SqlFormatSettingsPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale, sql_format) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale(), st.sql_format)
        };
        let active_mono_family = cx.theme().mono_font_family.clone();
        let active_mono_size = cx.theme().mono_font_size;

        let style_control = plain_select_slot(
            styled_plain_select(&self.sql_format_style_select, &tokens)
                .id("set-sql-format-style")
                .accessibility_label(SettingsMsg::GeneralSqlFormatStyleLabel.get(locale)),
        );
        let indent_control = plain_select_slot(
            styled_plain_select(&self.sql_format_indent_select, &tokens)
                .id("set-sql-format-indent")
                .accessibility_label(SettingsMsg::GeneralSqlFormatIndentLabel.get(locale)),
        );
        let case_control = plain_select_slot(
            styled_plain_select(&self.sql_format_case_select, &tokens)
                .id("set-sql-format-case")
                .accessibility_label(SettingsMsg::GeneralSqlFormatCaseLabel.get(locale)),
        );
        let comma_control = plain_select_slot(
            styled_plain_select(&self.sql_format_comma_select, &tokens)
                .id("set-sql-format-comma")
                .accessibility_label(SettingsMsg::GeneralSqlFormatCommaLabel.get(locale)),
        );

        let sql_format_indent_joins_switch = Switch::new("set-sql-format-indent-joins")
            .disabled(sql_format.style == SqlFormatStyle::River)
            .checked(sql_format.indent_joins)
            .accessibility_label(SettingsMsg::GeneralSqlFormatIndentJoinsLabel.get(locale))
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
            .accessibility_label(SettingsMsg::GeneralSqlFormatBreakColsLabel.get(locale))
            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                let enabled = *checked;
                this.app_state.update(cx, |s, cx| {
                    let mut next = s.sql_format;
                    next.break_select_columns = enabled;
                    s.set_sql_format(next, cx);
                });
            }))
            .into_any_element();

        let reset_format = (sql_format != SqlFormatOptions::default()).then(|| {
            quiet_reset_button("set-sql-format-reset", locale, &tokens)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.app_state.update(cx, |s, cx| s.reset_sql_format(cx));
                }))
                .into_any_element()
        });

        let formatted_preview = SqlFormatter::format_with_options(
            SQL_FORMAT_PREVIEW_SAMPLE,
            DbType::Oracle,
            &sql_format,
        );
        let mut preview_lines = div()
            .w_full()
            .pl(px(SPACE_MD))
            .pr(px(SPACE_XL))
            .py(px(SPACE_LG))
            .rounded(ThemeTokens::radius_panel())
            .bg(ThemeTokens::color(tokens.surface_subtle))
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
            .id("settings-sql-format-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .gap(px(SPACE_2XL))
                    .child(settings_group(
                        SettingsMsg::GeneralSqlFormatGroup.get(locale),
                        reset_format,
                        settings_list(&tokens)
                            .child(setting_row(
                                SettingsMsg::GeneralSqlFormatStyleLabel.get(locale),
                                None,
                                style_control,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::GeneralSqlFormatIndentLabel.get(locale),
                                None,
                                indent_control,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::GeneralSqlFormatCaseLabel.get(locale),
                                None,
                                case_control,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::GeneralSqlFormatCommaLabel.get(locale),
                                None,
                                comma_control,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::GeneralSqlFormatIndentJoinsLabel.get(locale),
                                None,
                                sql_format_indent_joins_switch,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::GeneralSqlFormatBreakColsLabel.get(locale),
                                None,
                                sql_format_break_cols_switch,
                                true,
                                &tokens,
                            )),
                        &tokens,
                    ))
                    .child(settings_group(
                        SettingsMsg::GeneralSqlFormatPreviewLabel.get(locale),
                        None,
                        preview_lines,
                        &tokens,
                    )),
            )
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------
// 3. Appearance Settings (`SettingsSection::Appearance`)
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

        let theme_controls = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(SPACE_LG))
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
                settings_list(&tokens).child(setting_row(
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
                    .secondary()
                    .small()
                    .label(SettingsMsg::AppearanceResetSidebarWidth.get(locale))
                    .disabled((explorer_width - 252.0).abs() < 1.0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state
                            .update(cx, |s, cx| s.reset_explorer_width(cx));
                    })),
            )
            .into_any_element();

        let font_picker = plain_select_slot(
            styled_plain_select(&self.font_family_select, &tokens)
                .id("settings-editor-font-family")
                .accessibility_label(SettingsMsg::AppearanceFontFamilyLabel.get(locale))
                .search_placeholder(SettingsMsg::AppearanceFontSearchPlaceholder.get(locale)),
        );

        let size_control = plain_select_slot(
            styled_plain_select(&self.font_size_select, &tokens)
                .id("settings-font-size-select")
                .accessibility_label(SettingsMsg::AppearanceFontSizeLabel.get(locale)),
        );

        let font_preview = div()
            .w_full()
            .px(px(SPACE_XL))
            .py(px(SPACE_LG))
            .rounded(ThemeTokens::radius_panel())
            .bg(ThemeTokens::color(tokens.surface_subtle))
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
                    .gap(px(SPACE_2XL))
                    .child(settings_group(
                        SettingsMsg::AppearanceThemeTitle.get(locale),
                        None,
                        theme_controls,
                        &tokens,
                    ))
                    .child(settings_group(
                        SettingsMsg::AppearanceSidebarGroup.get(locale),
                        None,
                        settings_list(&tokens)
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
                        &tokens,
                    ))
                    .child(settings_group(
                        SettingsMsg::AppearanceFontGroup.get(locale),
                        None,
                        settings_list(&tokens)
                            .child(setting_row(
                                SettingsMsg::AppearanceFontFamilyLabel.get(locale),
                                Some(SettingsMsg::AppearanceFontFamilySub.get(locale).into()),
                                font_picker,
                                false,
                                &tokens,
                            ))
                            .child(setting_row(
                                SettingsMsg::AppearanceFontSizeLabel.get(locale),
                                None,
                                size_control,
                                true,
                                &tokens,
                            )),
                        &tokens,
                    ))
                    .child(settings_group(
                        SettingsMsg::AppearanceLivePreview.get(locale),
                        None,
                        font_preview,
                        &tokens,
                    )),
            )
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------
// 4. Shortcuts Settings (`SettingsSection::Shortcuts`)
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
                            .secondary()
                            .small()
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
            let list = settings_list(&tokens)
                .px(px(SPACE_MD))
                .children(items.into_iter().enumerate().map(|(ix, desc)| {
                    let is_last = ix + 1 == total;
                    let is_recording = recording_id == Some(desc.id);
                    let raw = effective_shortcut_raw(desc.id, &custom_shortcuts);
                    let display = format_keystroke_for_display(&raw);
                    let is_customized = custom_shortcuts.contains_key(desc.id);
                    let desc_id = desc.id;
                    let desc_label = desc.label_for(locale);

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
                        .min_h(px(ROW_SETTING))
                        .px(px(SPACE_MD))
                        .py(px(SPACE_XS))
                        .when(is_recording, |d| {
                            d.bg(ThemeTokens::color_alpha(
                                tokens.primary,
                                if tokens.mode.is_dark() { 0.16 } else { 0.08 },
                            ))
                        })
                        .when(!is_last, |d| {
                            d.border_b_1()
                                .border_color(ThemeTokens::color(tokens.border))
                        })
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
            cards.push(settings_group(cat_label, None, list, &tokens).into_any_element());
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
                    .gap(px(SPACE_2XL))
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
// 5. About Settings (`SettingsSection::About`)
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
        let (tokens, locale, auto_check_updates, app_update, is_web, platform) = {
            let st = self.app_state.read(cx);
            (
                st.tokens(),
                st.locale(),
                st.auto_check_updates,
                st.app_update.clone(),
                st.capabilities().is_web,
                st.platform().clone(),
            )
        };
        let platform_tag = if is_web {
            format!("web · {}", std::env::consts::ARCH)
        } else {
            format!("{} · {}", std::env::consts::OS, std::env::consts::ARCH)
        };

        let brand_hero = settings_list(&tokens).py(px(SPACE_XL)).child(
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

        let (update_subtitle, update_action_control) = match &app_update {
            AppUpdateState::Idle => (
                format_about_current_version(APP_VERSION, locale),
                Button::new("settings-check-updates")
                    .secondary()
                    .small()
                    .label(SettingsMsg::AboutCheckUpdatesBtn.get(locale))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state
                            .update(cx, |_, cx| cx.emit(WorkbenchEvent::CheckUpdates));
                    }))
                    .into_any_element(),
            ),
            AppUpdateState::Checking => (
                SettingsMsg::AboutCheckingUpdates.get(locale).to_string(),
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .child(inline_spinner(tokens.primary))
                    .into_any_element(),
            ),
            AppUpdateState::UpToDate { checked_version } => (
                format_about_up_to_date(checked_version, locale),
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .child(
                        Icon::new(IconName::CircleCheck)
                            .size(px(ICON_SM))
                            .text_color(ThemeTokens::color(tokens.success)),
                    )
                    .child(
                        Button::new("settings-recheck-updates")
                            .secondary()
                            .small()
                            .label(SettingsMsg::AboutRecheckUpdatesBtn.get(locale))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_state
                                    .update(cx, |_, cx| cx.emit(WorkbenchEvent::CheckUpdates));
                            })),
                    )
                    .into_any_element(),
            ),
            AppUpdateState::Available(release) => {
                let mut actions = div().flex().items_center().gap(px(SPACE_XS));
                if let Some(asset) = &release.asset {
                    let dl_label = if asset.can_auto_replace {
                        SettingsMsg::AboutDownloadAndUpgradeBtn.get(locale)
                    } else {
                        SettingsMsg::AboutDownloadUpdateBtn.get(locale)
                    };
                    actions = actions
                        .child(
                            Button::new("settings-update-view-release")
                                .secondary()
                                .small()
                                .label(SettingsMsg::AboutViewReleaseBtn.get(locale))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_state.update(cx, |_, cx| {
                                        cx.emit(WorkbenchEvent::OpenUpdateReleasePage)
                                    });
                                })),
                        )
                        .child(
                            Button::new("settings-update-download")
                                .primary()
                                .small()
                                .label(dl_label)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_state.update(cx, |_, cx| {
                                        cx.emit(WorkbenchEvent::DownloadUpdate)
                                    });
                                })),
                        );
                } else {
                    actions = actions.child(
                        Button::new("settings-update-view-release-primary")
                            .primary()
                            .small()
                            .label(SettingsMsg::AboutViewReleaseBtn.get(locale))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_state.update(cx, |_, cx| {
                                    cx.emit(WorkbenchEvent::OpenUpdateReleasePage)
                                });
                            })),
                    );
                }
                (
                    format_about_new_version(&release.tag_name, locale),
                    actions.into_any_element(),
                )
            }
            AppUpdateState::Downloading {
                downloaded_bytes,
                total_bytes,
                ..
            } => {
                let dl_str = format_byte_size(*downloaded_bytes);
                let total_str = total_bytes.map(format_byte_size);
                let pct = total_bytes
                    .filter(|&t| t > 0)
                    .map(|t| ((*downloaded_bytes).saturating_mul(100) / t).min(100) as u8);
                (
                    format_about_downloading(&dl_str, total_str.as_deref(), pct, locale),
                    Button::new("settings-update-cancel-dl")
                        .secondary()
                        .small()
                        .label(SettingsMsg::AboutCancelDownloadBtn.get(locale))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state.update(cx, |_, cx| {
                                cx.emit(WorkbenchEvent::CancelUpdateDownload)
                            });
                        }))
                        .into_any_element(),
                )
            }
            AppUpdateState::Verifying { .. } => (
                SettingsMsg::AboutVerifyingLabel.get(locale).to_string(),
                div()
                    .flex()
                    .items_center()
                    .child(inline_spinner(tokens.primary))
                    .into_any_element(),
            ),
            AppUpdateState::ReadyToInstall {
                release,
                can_auto_replace,
                ..
            } => {
                let install_label = if *can_auto_replace {
                    SettingsMsg::AboutInstallAndRestartBtn.get(locale)
                } else {
                    SettingsMsg::AboutOpenInstallerBtn.get(locale)
                };
                (
                    format_about_ready_to_install(&release.tag_name, *can_auto_replace, locale),
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .child(
                            Button::new("settings-update-ready-release")
                                .secondary()
                                .small()
                                .label(SettingsMsg::AboutViewReleaseBtn.get(locale))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_state.update(cx, |_, cx| {
                                        cx.emit(WorkbenchEvent::OpenUpdateReleasePage)
                                    });
                                })),
                        )
                        .child(
                            Button::new("settings-update-install")
                                .primary()
                                .small()
                                .label(install_label)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_state
                                        .update(cx, |_, cx| cx.emit(WorkbenchEvent::InstallUpdate));
                                })),
                        )
                        .into_any_element(),
                )
            }
            AppUpdateState::Installing { .. } => (
                SettingsMsg::AboutInstallingLabel.get(locale).to_string(),
                div()
                    .flex()
                    .items_center()
                    .child(inline_spinner(tokens.primary))
                    .into_any_element(),
            ),
            AppUpdateState::Error { .. } => (
                format_about_current_version(APP_VERSION, locale),
                Button::new("settings-update-retry")
                    .secondary()
                    .small()
                    .label(SettingsMsg::AboutRetryBtn.get(locale))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state
                            .update(cx, |_, cx| cx.emit(WorkbenchEvent::CheckUpdates));
                    }))
                    .into_any_element(),
            ),
        };

        let update_detail_section: Option<gpui_kit::AnyElement> = match &app_update {
            AppUpdateState::Error { message, .. } => Some(
                div()
                    .w_full()
                    .pt(px(SPACE_SM))
                    .pb(px(SPACE_MD))
                    .border_t_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .child(inline_feedback_banner(false, message.clone(), &tokens))
                    .into_any_element(),
            ),
            AppUpdateState::Available(release)
            | AppUpdateState::Downloading { release, .. }
            | AppUpdateState::Verifying { release }
            | AppUpdateState::ReadyToInstall { release, .. }
            | AppUpdateState::Installing { release } => {
                let verified = matches!(
                    &app_update,
                    AppUpdateState::ReadyToInstall {
                        verified_sha256: Some(_),
                        ..
                    }
                );
                let dl_progress: Option<Option<f32>> = match &app_update {
                    AppUpdateState::Downloading {
                        downloaded_bytes,
                        total_bytes,
                        ..
                    } => Some(total_bytes.filter(|&t| t > 0).map(|total| {
                        ((*downloaded_bytes as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32
                    })),
                    _ => None,
                };
                let asset_meta = release.asset.as_ref().map(|a| {
                    let size_str = a.size_bytes.map(format_byte_size);
                    let pub_date = release
                        .published_at
                        .as_deref()
                        .map(|d| d.split('T').next().unwrap_or(d));
                    format_about_asset_meta(&a.name, size_str.as_deref(), pub_date, locale)
                });
                let mut box_el = div()
                    .w_full()
                    .py(px(SPACE_MD))
                    .border_t_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_SM))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(SPACE_SM))
                            .child(tinted_badge(
                                release.tag_name.clone(),
                                tokens.primary,
                                &tokens,
                            ))
                            .when(verified, |d| {
                                d.child(tinted_badge(
                                    SettingsMsg::AboutSha256VerifiedBadge.get(locale),
                                    tokens.success,
                                    &tokens,
                                ))
                            })
                            .when_some(asset_meta, |d, meta| {
                                d.child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(meta),
                                )
                            }),
                    );
                if let Some(pct_opt) = dl_progress {
                    box_el = box_el.child(progress_bar(
                        "settings-update-progress",
                        pct_opt,
                        tokens.primary,
                        6.0,
                    ));
                }
                if !release.release_notes.is_empty()
                    && matches!(
                        &app_update,
                        AppUpdateState::Available(_) | AppUpdateState::ReadyToInstall { .. }
                    )
                {
                    box_el = box_el.child(
                        div()
                            .w_full()
                            .p(px(SPACE_MD))
                            .rounded(ThemeTokens::radius_md())
                            .bg(control_well_bg(&tokens))
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_XS))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(SettingsMsg::AboutReleaseNotesHeading.get(locale)),
                            )
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child(release.release_notes.clone()),
                            ),
                    );
                }
                Some(box_el.into_any_element())
            }
            AppUpdateState::Idle | AppUpdateState::Checking | AppUpdateState::UpToDate { .. } => {
                None
            }
        };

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
                .min_h(px(ROW_SETTING_TWO_LINE))
                .px(px(SPACE_MD))
                .py(px(SPACE_XS))
                .when(!is_last, |d| {
                    d.border_b_1()
                        .border_color(ThemeTokens::color(tokens.border))
                })
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click({
                    let platform = platform.clone();
                    move |_, _, _| {
                        platform.open_url(url);
                    }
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
                                .child(
                                    div()
                                        .text_size(px(FONT_MD))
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
                    .gap(px(SPACE_2XL))
                    .child(brand_hero)
                    .when(!is_web, |d| {
                        d.child(section_group(
                            SettingsMsg::AboutUpdatesGroup.get(locale),
                            Some(SettingsMsg::AboutUpdatesGroupSub.get(locale).into()),
                            None,
                            settings_list(&tokens)
                                .child(setting_row(
                                    SettingsMsg::AboutAutoCheckLabel.get(locale),
                                    Some(SettingsMsg::AboutAutoCheckSub.get(locale).into()),
                                    auto_update_switch,
                                    false,
                                    &tokens,
                                ))
                                .child(setting_row(
                                    SettingsMsg::AboutSoftwareUpdateLabel.get(locale),
                                    Some(update_subtitle.into()),
                                    update_action_control,
                                    update_detail_section.is_none(),
                                    &tokens,
                                ))
                                .when_some(update_detail_section, |list, detail| {
                                    list.child(detail)
                                }),
                            &tokens,
                        ))
                    })
                    .child(settings_group(
                        SettingsMsg::AboutLinksGroup.get(locale),
                        None,
                        settings_list(&tokens)
                            .px(px(SPACE_MD))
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
                        &tokens,
                    )),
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

        // Verify preference transitions match AppState::apply_language_preference semantics
        // regardless of host OS locale (e.g. English CI runners vs Chinese developer machines).
        let mut state = AppState::new_noop();
        let prev_locale = state.locale();
        let (changed, next_loc) = state.apply_language_preference(LanguagePreference::En);
        assert!(changed);
        assert_eq!(state.language_preference(), LanguagePreference::En);
        assert_eq!(state.locale(), Locale::En);
        let expected_en_change = (prev_locale != Locale::En).then_some(Locale::En);
        assert_eq!(next_loc, expected_en_change);

        let (changed_tw, next_tw) = state.apply_language_preference(LanguagePreference::ZhTw);
        assert!(changed_tw);
        assert_eq!(next_tw, Some(Locale::ZhTw));
        assert_eq!(state.language_preference(), LanguagePreference::ZhTw);
        assert_eq!(state.locale(), Locale::ZhTw);

        let (changed_sys, next_sys) = state.apply_language_preference(LanguagePreference::System);
        assert!(changed_sys);
        assert_eq!(state.language_preference(), LanguagePreference::System);
        assert_eq!(state.locale(), state.system_locale());
        let expected_sys_change = (state.system_locale() != Locale::ZhTw).then_some(state.system_locale());
        assert_eq!(next_sys, expected_sys_change);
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

    #[test]
    fn sql_format_select_items_cover_all_options_trilingually_and_preview_reflects_style() {
        for &loc in Locale::ALL {
            let styles = build_sql_format_style_items(loc);
            assert_eq!(styles.len(), SqlFormatStyle::ALL.len());
            let indents = build_sql_format_indent_items(loc);
            assert_eq!(indents.len(), SqlIndentStyle::ALL.len());
            let cases = build_sql_format_case_items(loc);
            assert_eq!(cases.len(), SqlKeywordCase::ALL.len());
            let commas = build_sql_format_comma_items(loc);
            assert_eq!(commas.len(), SqlCommaPosition::ALL.len());
            if loc == Locale::En {
                for lbl in styles
                    .iter()
                    .map(|i| i.label.as_ref())
                    .chain(indents.iter().map(|i| i.label.as_ref()))
                    .chain(cases.iter().map(|i| i.label.as_ref()))
                    .chain(commas.iter().map(|i| i.label.as_ref()))
                {
                    assert!(!lbl.is_empty());
                    assert!(!contains_cjk(lbl), "EN sql format item has CJK: {lbl}");
                }
            }
        }

        let standard = SqlFormatter::format_with_options(
            SQL_FORMAT_PREVIEW_SAMPLE,
            DbType::PostgreSql,
            &SqlFormatOptions::default(),
        );
        let compact = SqlFormatter::format_with_options(
            SQL_FORMAT_PREVIEW_SAMPLE,
            DbType::PostgreSql,
            &SqlFormatOptions {
                style: SqlFormatStyle::Compact,
                ..SqlFormatOptions::default()
            },
        );
        assert_ne!(standard, compact);
        assert!(standard.lines().count() > compact.lines().count());
    }
}
