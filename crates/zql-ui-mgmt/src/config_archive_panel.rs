//! 系统设置「配置与归档」独立分类面板：
//! 使用 PBKDF2-HMAC-SHA256 (210,000 次迭代) + AES-256-GCM 加密导出或导入
//! 数据库连接配置与可选 MCP Server / Agent 授权归档。

use crate::i18n::settings::{
    SettingsMsg, format_archive_exported, format_archive_import_summary_text,
    format_archive_invalid_format, format_archive_selected_count,
};
use crate::runtime::{read_picked_file_bytes, request_confirmation, update_weak};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, IndexPath, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputState},
        scroll::ScrollableElement as _,
        searchable_list::SearchableVec,
        select::{SelectEvent, SelectState},
        switch::Switch,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use zql_client::{FilePickOptions, PickedFile, SaveOutcome, WorkbenchClient};
use zql_core::i18n::Locale;
use zql_core::{
    ConfigArchiveConflictStrategy, ConfigArchiveExportOptions, ConfigArchiveImportOptions,
    ConfigArchiveImportSummary, EncryptedConfigArchive, StatusKind, WorkspaceStatus,
};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, NotificationKind, SPACE_LG, SPACE_SM, SPACE_XL, SelectTone,
    ThemeTokens, ToneSelectItem, WorkbenchEvent, action_bar, centered_content, form_row,
    inline_feedback_banner, labeled_field, labeled_field_with_action, section_group, setting_row,
    settings_card, settings_list, styled_form_select,
};

const MAX_CONFIG_ARCHIVE_BYTES: u64 = 16 * 1024 * 1024;

/// 校验归档加密口令长度（按 Unicode 字符数计，与后端 `zql_store::crypto` 规则一致，至少 12 个字符）。
pub fn is_archive_passphrase_valid(pass: &str) -> bool {
    pass.chars().count() >= 12
}

fn build_archive_conflict_items(
    locale: Locale,
) -> Vec<ToneSelectItem<ConfigArchiveConflictStrategy>> {
    vec![
        ToneSelectItem::new(
            ConfigArchiveConflictStrategy::Skip,
            SettingsMsg::ArchiveConflictSkip.get(locale),
        ),
        ToneSelectItem::new(
            ConfigArchiveConflictStrategy::Rename,
            SettingsMsg::ArchiveConflictRename.get(locale),
        ),
        ToneSelectItem::new(
            ConfigArchiveConflictStrategy::Overwrite,
            SettingsMsg::ArchiveConflictOverwrite.get(locale),
        )
        .tone(SelectTone::Danger),
    ]
}

/// 格式化配置归档导入结果摘要（显式语种，包含重命名与可选 MCP 统计）。
pub fn format_archive_import_summary_for(
    summary: &ConfigArchiveImportSummary,
    locale: Locale,
) -> String {
    format_archive_import_summary_text(summary, locale)
}

/// 系统设置「配置与归档」视图（`SettingsSection::ConfigArchive`）。
pub struct ConfigArchivePanelView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    selected_ids: HashSet<i64>,
    passphrase_input: Entity<InputState>,
    path_input: Entity<InputState>,
    picked_import_file: Option<PickedFile>,
    include_mcp: bool,
    conflict_strategy: ConfigArchiveConflictStrategy,
    conflict_strategy_select:
        Entity<SelectState<SearchableVec<ToneSelectItem<ConfigArchiveConflictStrategy>>>>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    _subs: Vec<Subscription>,
}

impl ConfigArchivePanelView {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (initial_locale, default_archive_path) = {
            let st = app_state.read(cx);
            let default_path = if st.capabilities().local_filesystem {
                st.default_export_dir()
                    .join("zql-connections.zql.json")
                    .display()
                    .to_string()
            } else {
                String::new()
            };
            (st.locale(), default_path)
        };
        let conflict_strategy_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_archive_conflict_items(initial_locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });
        let conflict_sub = cx.subscribe_in(
            &conflict_strategy_select,
            window,
            |this,
             _,
             ev: &SelectEvent<SearchableVec<ToneSelectItem<ConfigArchiveConflictStrategy>>>,
             _,
             cx| {
                if let SelectEvent::Confirm(Some(strategy)) = ev
                    && this.conflict_strategy != *strategy
                {
                    this.conflict_strategy = *strategy;
                    cx.notify();
                }
            },
        );
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.passphrase_input.update(cx, |i, cx| {
                        i.set_placeholder(
                            SettingsMsg::ArchivePassphrasePlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.path_input.update(cx, |i, cx| {
                        i.set_placeholder(SettingsMsg::ArchivePathPlaceholder.get(loc), window, cx);
                    });
                    let cur_strategy = this.conflict_strategy;
                    this.conflict_strategy_select.update(cx, |sel, cx| {
                        sel.set_items(
                            SearchableVec::new(build_archive_conflict_items(loc)),
                            window,
                            cx,
                        );
                        sel.set_selected_value(&cur_strategy, window, cx);
                    });
                    cx.notify();
                }
            },
        );
        Self {
            client,
            app_state,
            selected_ids: HashSet::new(),
            passphrase_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(SettingsMsg::ArchivePassphrasePlaceholder.get(initial_locale))
                    .masked(true)
            }),
            path_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(SettingsMsg::ArchivePathPlaceholder.get(initial_locale))
                    .default_value(default_archive_path)
            }),
            picked_import_file: None,
            include_mcp: false,
            conflict_strategy: ConfigArchiveConflictStrategy::Skip,
            conflict_strategy_select,
            busy: false,
            status_msg: None,
            _subs: vec![app_state_sub, lang_sub, conflict_sub],
        }
    }

    fn refresh_connections_in_state(&self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let app_state = self.app_state.clone();
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(list) = client.connections().list().await {
                app_state.update(cx, |s, cx| s.set_connections(list, cx));
            }
        })
        .detach();
    }

    fn browse_import_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (locale, platform) = {
            let st = self.app_state.read(cx);
            (st.locale(), st.platform().clone())
        };
        let opts = FilePickOptions::new(SettingsMsg::ArchiveBrowsePrompt.get(locale))
            .with_extensions(["json"]);
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            match platform.pick_file(opts).await {
                Ok(Some(picked)) => {
                    let display = match &picked {
                        PickedFile::LocalPath(p) => p.display().to_string(),
                        PickedFile::Bytes { file_name, .. } => file_name.clone(),
                    };
                    update_weak(&weak, cx, |this, window, cx| {
                        this.picked_import_file = Some(picked);
                        this.path_input
                            .update(cx, |i, cx| i.set_value(display, window, cx));
                        cx.notify();
                    });
                }
                Ok(None) => {}
                Err(err) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        this.status_msg = Some((false, err.message));
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn export_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let pass = self.passphrase_input.read(cx).value().to_string();
        if !is_archive_passphrase_valid(&pass) {
            self.status_msg = Some((
                false,
                SettingsMsg::ArchivePassphraseTooShort.get(locale).into(),
            ));
            cx.notify();
            return;
        }
        let cur_path = self.path_input.read(cx).value().trim().to_string();
        let suggested_name = if !cur_path.is_empty() {
            PathBuf::from(&cur_path)
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("zql-connections.zql.json")
                .to_string()
        } else {
            "zql-connections.zql.json".to_string()
        };
        let ids: Option<Vec<i64>> = if self.selected_ids.is_empty() {
            None
        } else {
            Some(self.selected_ids.iter().copied().collect())
        };
        let include_mcp = self.include_mcp;

        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let client = self.client.clone();
        let platform = self.app_state.read(cx).platform().clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = async move {
                let opts = ConfigArchiveExportOptions {
                    connection_ids: ids,
                    include_mcp,
                    actor: None,
                };
                let archive = client.admin().export_config_archive(pass, opts).await?;
                let json = serde_json::to_vec_pretty(&archive)
                    .map_err(|e| zql_core::ZqlError::internal(e.to_string()))?;
                let outcome = platform
                    .save_bytes(&suggested_name, "application/json", json)
                    .await?;
                Ok::<_, zql_core::ZqlError>((outcome, include_mcp))
            }
            .await;

            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok((SaveOutcome::Cancelled, _)) => {}
                    Ok((SaveOutcome::SavedToPath(chosen_path), with_mcp)) => {
                        let p = chosen_path.display().to_string();
                        this.path_input
                            .update(cx, |i, cx| i.set_value(p.clone(), window, cx));
                        let msg = format_archive_exported(&p, with_mcp, cur_locale);
                        this.status_msg = Some((true, msg.clone()));
                        this.app_state.update(cx, |s, cx| {
                            s.remember_export_dir(&chosen_path, cx);
                            s.push_notification(
                                NotificationKind::Success,
                                SettingsMsg::ArchiveExportNotifTitle.get(cur_locale),
                                msg,
                                Some(p),
                                cx,
                            );
                        });
                    }
                    Ok((SaveOutcome::TriggeredBrowserDownload { file_name }, with_mcp)) => {
                        let msg = format_archive_exported(&file_name, with_mcp, cur_locale);
                        this.status_msg = Some((true, msg.clone()));
                        this.app_state.update(cx, |s, cx| {
                            s.push_notification(
                                NotificationKind::Success,
                                SettingsMsg::ArchiveExportNotifTitle.get(cur_locale),
                                msg,
                                None,
                                cx,
                            );
                        });
                    }
                    Err(err) => {
                        this.status_msg = Some((false, err.message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn import_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (locale, local_fs, platform) = {
            let st = self.app_state.read(cx);
            (
                st.locale(),
                st.capabilities().local_filesystem,
                st.platform().clone(),
            )
        };
        let pass = self.passphrase_input.read(cx).value().to_string();
        let path = self.path_input.read(cx).value().trim().to_string();
        let picked = match self.picked_import_file.clone() {
            Some(PickedFile::Bytes { file_name, bytes }) if file_name == path => {
                Some(PickedFile::Bytes { file_name, bytes })
            }
            Some(PickedFile::LocalPath(p)) if p.display().to_string() == path => {
                Some(PickedFile::LocalPath(p))
            }
            _ if local_fs && !path.is_empty() => Some(PickedFile::LocalPath(PathBuf::from(&path))),
            _ => None,
        };
        let Some(picked_source) = picked.filter(|_| is_archive_passphrase_valid(&pass)) else {
            self.status_msg = Some((
                false,
                SettingsMsg::ArchiveImportInvalidInput.get(locale).into(),
            ));
            cx.notify();
            return;
        };
        let conflict_strategy = self.conflict_strategy;
        let include_mcp = self.include_mcp;
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            if conflict_strategy == ConfigArchiveConflictStrategy::Overwrite {
                let confirmed = request_confirmation(
                    app_state,
                    ConfirmationPrompt::NoticeConfirm {
                        title: SettingsMsg::ArchiveOverwriteConfirmTitle.get(locale).into(),
                        description: SettingsMsg::ArchiveOverwriteConfirmDesc.get(locale).into(),
                        confirm_label: SettingsMsg::ArchiveOverwriteConfirmBtn.get(locale).into(),
                        danger: true,
                    },
                    cx,
                )
                .await;
                if confirmed.is_none() {
                    update_weak(&weak, cx, |this, _, cx| {
                        this.busy = false;
                        cx.notify();
                    });
                    return;
                }
            }
            let res = async move {
                let (_, bytes) =
                    read_picked_file_bytes(&platform, picked_source, MAX_CONFIG_ARCHIVE_BYTES)
                        .await?;
                let archive: EncryptedConfigArchive =
                    serde_json::from_slice(&bytes).map_err(|e| {
                        zql_core::ZqlError::bad_request(format_archive_invalid_format(
                            &e.to_string(),
                            locale,
                        ))
                    })?;
                let opts = ConfigArchiveImportOptions {
                    conflict_strategy,
                    include_mcp,
                    actor: None,
                };
                client
                    .admin()
                    .import_config_archive(archive, pass, opts)
                    .await
            }
            .await;

            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(summary) => {
                        this.refresh_connections_in_state(window, cx);
                        let msg = format_archive_import_summary_for(&summary, cur_locale);
                        this.status_msg = Some((true, msg.clone()));
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: msg,
                                    detail: None,
                                },
                                cx,
                            );
                        });
                    }
                    Err(err) => {
                        this.status_msg = Some((false, err.message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ConfigArchivePanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale, connections) = {
            let s = self.app_state.read(cx);
            (s.tokens(), s.locale(), s.connections.clone())
        };
        let selected_count = self.selected_ids.len();

        let conflict_select = styled_form_select(
            &self.conflict_strategy_select,
            &tokens,
            self.conflict_strategy == ConfigArchiveConflictStrategy::Overwrite,
        )
        .id("settings-arch-conflict-select");

        let mcp_switch = Switch::new("settings-arch-include-mcp")
            .checked(self.include_mcp)
            .accessibility_label(SettingsMsg::ArchiveIncludeMcp.get(locale))
            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                this.include_mcp = *checked;
                cx.notify();
            }))
            .into_any_element();

        let path_control = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .child(div().flex_1().min_w_0().child(Input::new(&self.path_input)))
            .child(
                Button::new("settings-arch-browse")
                    .secondary()
                    .label(SettingsMsg::ArchiveBrowseBtn.get(locale))
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.browse_import_file(window, cx);
                    })),
            )
            .into_any_element();

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("settings-archive-scroll")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .px(px(SPACE_XL))
                    .py(px(SPACE_LG))
                    .child(
                        centered_content()
                            .child(section_group(
                                SettingsMsg::ArchiveSectionFileTitle.get(locale),
                                Some(SettingsMsg::ArchiveSectionFileDesc.get(locale).into()),
                                None,
                                settings_card(&tokens).child(
                                    form_row()
                                        .child(labeled_field(
                                            SettingsMsg::ArchivePathLabel.get(locale),
                                            path_control,
                                            None,
                                            &tokens,
                                        ))
                                        .child(labeled_field(
                                            SettingsMsg::ArchivePassphraseLabel.get(locale),
                                            Input::new(&self.passphrase_input)
                                                .mask_toggle()
                                                .into_any_element(),
                                            None,
                                            &tokens,
                                        )),
                                ),
                                &tokens,
                            ))
                            .child(section_group(
                                SettingsMsg::ArchiveSectionScopeTitle.get(locale),
                                Some(if selected_count == 0 {
                                    SettingsMsg::ArchiveScopeAllDesc.get(locale).into()
                                } else {
                                    format_archive_selected_count(selected_count, locale).into()
                                }),
                                None,
                                settings_card(&tokens)
                                    .when(!connections.is_empty(), |d| {
                                        d.child(labeled_field_with_action(
                                            SettingsMsg::ArchiveSelectConnsLabel.get(locale),
                                            Button::new("settings-arch-clear-sel")
                                                .ghost()
                                                .small()
                                                .label(
                                                    SettingsMsg::ArchiveClearSelection.get(locale),
                                                )
                                                .disabled(selected_count == 0)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.selected_ids.clear();
                                                    cx.notify();
                                                }))
                                                .into_any_element(),
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .gap(px(SPACE_SM))
                                                .children(connections.into_iter().map(|c| {
                                                    let cid = c.id;
                                                    let sel = self.selected_ids.contains(&cid);
                                                    Button::new(("settings-arch-sel", cid as usize))
                                                        .small()
                                                        .label(c.name)
                                                        .when(sel, |b| b.primary())
                                                        .when(!sel, |b| b.secondary())
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if !this.selected_ids.remove(&cid) {
                                                                    this.selected_ids.insert(cid);
                                                                }
                                                                cx.notify();
                                                            },
                                                        ))
                                                }))
                                                .into_any_element(),
                                            None,
                                            &tokens,
                                        ))
                                    })
                                    .child(labeled_field(
                                        SettingsMsg::ArchiveConflictLabel.get(locale),
                                        conflict_select.into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                                &tokens,
                            ))
                            .child(section_group(
                                SettingsMsg::ArchiveExtraConfigLabel.get(locale),
                                None,
                                None,
                                settings_list(&tokens).child(setting_row(
                                    SettingsMsg::ArchiveIncludeMcp.get(locale),
                                    None,
                                    mcp_switch,
                                    true,
                                    &tokens,
                                )),
                                &tokens,
                            )),
                    ),
            )
            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                d.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .px(px(SPACE_XL))
                        .py(px(SPACE_SM))
                        .border_t_1()
                        .border_color(ThemeTokens::color(tokens.border_subtle))
                        .bg(ThemeTokens::color(tokens.surface))
                        .child(inline_feedback_banner(ok, msg, &tokens)),
                )
            })
            .child(
                action_bar(&tokens)
                    .child(
                        Button::new("settings-arch-import-btn")
                            .secondary()
                            .icon(IconName::Upload)
                            .label(SettingsMsg::ArchiveImportBtn.get(locale))
                            .loading(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.import_archive(window, cx);
                            })),
                    )
                    .child(
                        Button::new("settings-arch-export-btn")
                            .primary()
                            .icon(IconName::Download)
                            .label(SettingsMsg::ArchiveExportBtn.get(locale))
                            .loading(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.export_archive(window, cx);
                            })),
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
    fn archive_import_summary_includes_rename_and_mcp_stats_trilingually() {
        let plain = ConfigArchiveImportSummary {
            imported: 2,
            updated: 1,
            skipped: 3,
            renamed: 4,
            ..Default::default()
        };
        let plain_cn = format_archive_import_summary_for(&plain, Locale::ZhCn);
        assert!(plain_cn.contains("重命名 4"));
        assert!(!plain_cn.contains("MCP："));

        let plain_tw = format_archive_import_summary_for(&plain, Locale::ZhTw);
        assert!(plain_tw.contains("重新命名 4"));
        assert!(!plain_tw.contains("MCP："));

        let plain_en = format_archive_import_summary_for(&plain, Locale::En);
        assert!(plain_en.contains("4 renamed"));
        assert!(!plain_en.contains("MCP:"));
        assert!(!contains_cjk(&plain_en));

        let with_mcp = ConfigArchiveImportSummary {
            imported: 1,
            updated: 0,
            skipped: 0,
            renamed: 1,
            mcp_settings_imported: true,
            mcp_origins_imported: 2,
            mcp_agents_imported: 3,
            mcp_agents_updated: 1,
            mcp_agents_skipped: 0,
            mcp_agent_grants_remapped: 5,
        };
        let mcp_cn = format_archive_import_summary_for(&with_mcp, Locale::ZhCn);
        assert!(mcp_cn.contains("重命名 1"));
        assert!(mcp_cn.contains("设置已导入"));
        assert!(mcp_cn.contains("允许来源 2"));
        assert!(mcp_cn.contains("Agent 新增 3/更新 1/跳过 0"));
        assert!(mcp_cn.contains("连接授权重映射 5"));

        let mcp_tw = format_archive_import_summary_for(&with_mcp, Locale::ZhTw);
        assert!(mcp_tw.contains("重新命名 1"));
        assert!(mcp_tw.contains("設定已匯入"));
        assert!(mcp_tw.contains("允許來源 2"));
        assert!(mcp_tw.contains("連線授權重映射 5"));

        let mcp_en = format_archive_import_summary_for(&with_mcp, Locale::En);
        assert!(mcp_en.contains("1 renamed"));
        assert!(mcp_en.contains("settings imported"));
        assert!(mcp_en.contains("2 allowed origins"));
        assert!(mcp_en.contains("agents +3/~1/=0"));
        assert!(mcp_en.contains("5 grants remapped"));
        assert!(!contains_cjk(&mcp_en));
    }

    #[test]
    fn archive_passphrase_validation_counts_unicode_chars_not_bytes() {
        // 4 Chinese characters = 12 UTF-8 bytes, but only 4 Unicode scalar values -> must fail.
        assert!(!is_archive_passphrase_valid("密码口令"));
        assert!(!is_archive_passphrase_valid("short123456"));
        assert!(is_archive_passphrase_valid("valid1234567"));
        assert!(is_archive_passphrase_valid("安全配置归档口令十二个字"));
    }

    #[test]
    fn archive_conflict_select_items_mark_overwrite_danger_across_locales() {
        for &loc in Locale::ALL {
            let items = build_archive_conflict_items(loc);
            assert_eq!(items.len(), 3);
            assert_eq!(items[0].value, ConfigArchiveConflictStrategy::Skip);
            assert_eq!(items[0].tone, SelectTone::Normal);
            assert_eq!(items[1].value, ConfigArchiveConflictStrategy::Rename);
            assert_eq!(items[1].tone, SelectTone::Normal);
            assert_eq!(items[2].value, ConfigArchiveConflictStrategy::Overwrite);
            assert_eq!(items[2].tone, SelectTone::Danger);
            if loc == Locale::En {
                for it in &items {
                    assert!(!contains_cjk(it.label.as_ref()));
                }
            }
        }
    }
}
