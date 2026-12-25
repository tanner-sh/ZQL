//! 系统设置「配置与归档」独立分类面板：
//! 使用 PBKDF2-HMAC-SHA256 (210,000 次迭代) + AES-256-GCM 加密导出或导入
//! 数据库连接配置与可选 MCP Server / Agent 授权归档。

use crate::runtime::{run_on_tokio, update_weak};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    PathPromptOptions, Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputState},
        scroll::ScrollableElement as _,
        switch::Switch,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use zql_core::{StatusKind, WorkspaceStatus};
use zql_ops::{
    AppServices, ConfigArchiveConflictStrategy, ConfigArchiveExportOptions,
    ConfigArchiveImportOptions,
};
use zql_store::{ConfigArchiveImportSummary, EncryptedConfigArchive};
use zql_ui_shell::{
    AppState, CONTROL_MD, NotificationKind, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL,
    SegmentedControl, SegmentedOption, SegmentedTone, ThemeTokens, action_bar, centered_content,
    control_well_bg, form_row, form_section, inline_feedback_banner, labeled_field,
    labeled_field_with_action,
};

/// 格式化配置归档导入结果摘要（包含重命名与可选 MCP 统计）。
pub fn format_archive_import_summary(summary: &ConfigArchiveImportSummary) -> String {
    let mut parts = vec![format!(
        "导入完成：连接新增 {}，更新 {}，重命名 {}，跳过 {}",
        summary.imported, summary.updated, summary.renamed, summary.skipped
    )];
    let has_mcp = summary.mcp_settings_imported
        || summary.mcp_origins_imported > 0
        || summary.mcp_agents_imported > 0
        || summary.mcp_agents_updated > 0
        || summary.mcp_agents_skipped > 0
        || summary.mcp_agent_grants_remapped > 0;
    if has_mcp {
        parts.push(format!(
            "MCP：设置{}，允许来源 {}，Agent 新增 {}/更新 {}/跳过 {}，连接授权重映射 {}",
            if summary.mcp_settings_imported {
                "已导入"
            } else {
                "未变更"
            },
            summary.mcp_origins_imported,
            summary.mcp_agents_imported,
            summary.mcp_agents_updated,
            summary.mcp_agents_skipped,
            summary.mcp_agent_grants_remapped
        ));
    }
    parts.join("；")
}

/// 系统设置「配置与归档」视图（`SettingsSection::ConfigArchive`）。
pub struct ConfigArchivePanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    selected_ids: HashSet<i64>,
    passphrase_input: Entity<InputState>,
    path_input: Entity<InputState>,
    include_mcp: bool,
    conflict_strategy: ConfigArchiveConflictStrategy,
    busy: bool,
    status_msg: Option<(bool, String)>,
    _app_state_sub: Subscription,
}

impl ConfigArchivePanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let default_archive_path = app_state
            .read(cx)
            .default_export_dir()
            .join("zql-connections.zql.json");
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            services,
            app_state,
            selected_ids: HashSet::new(),
            passphrase_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("归档加密/解密口令（至少 12 位）")
                    .masked(true)
            }),
            path_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("归档文件路径 (.json)")
                    .default_value(default_archive_path.display().to_string())
            }),
            include_mcp: false,
            conflict_strategy: ConfigArchiveConflictStrategy::Skip,
            busy: false,
            status_msg: None,
            _app_state_sub,
        }
    }

    fn refresh_connections_in_state(&self, cx: &mut Context<Self>) {
        if let Ok(list) = self.services.engine.list_connections() {
            self.app_state.update(cx, |s, cx| s.set_connections(list, cx));
        }
    }

    fn browse_import_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择加密配置归档文件 (.json)".into()),
        });
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(first) = paths.into_iter().next()
            {
                let p = first.display().to_string();
                update_weak(&weak, cx, |this, window, cx| {
                    this.path_input
                        .update(cx, |i, cx| i.set_value(p, window, cx));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn export_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pass = self.passphrase_input.read(cx).value().to_string();
        if pass.len() < 12 {
            self.status_msg = Some((false, "归档加密口令长度至少需要 12 位字符。".into()));
            cx.notify();
            return;
        }
        let cur_path = self.path_input.read(cx).value().trim().to_string();
        let (default_dir, suggested_name) = if !cur_path.is_empty() {
            let pb = PathBuf::from(&cur_path);
            let dir = pb
                .parent()
                .filter(|p| p.is_dir())
                .map(PathBuf::from)
                .unwrap_or_else(|| self.app_state.read(cx).default_export_dir());
            let name = pb
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("zql-connections.zql.json")
                .to_string();
            (dir, name)
        } else {
            (
                self.app_state.read(cx).default_export_dir(),
                "zql-connections.zql.json".to_string(),
            )
        };
        let rx = cx.prompt_for_new_path(&default_dir, Some(&suggested_name));
        let ids: Option<Vec<i64>> = if self.selected_ids.is_empty() {
            None
        } else {
            Some(self.selected_ids.iter().copied().collect())
        };
        let include_mcp = self.include_mcp;

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(chosen_path))) = rx.await else {
                return;
            };
            let path = chosen_path.display().to_string();
            update_weak(&weak, cx, |this, window, cx| {
                this.path_input
                    .update(cx, |i, cx| i.set_value(path.clone(), window, cx));
                this.app_state
                    .update(cx, |s, cx| s.remember_export_dir(&chosen_path, cx));
                this.busy = true;
                this.status_msg = None;
                cx.notify();
            });
            let res = run_on_tokio(async move {
                let opts = ConfigArchiveExportOptions {
                    connection_ids: ids,
                    include_mcp,
                    actor: Some("desktop".into()),
                };
                let archive = services.export_config_archive_with_options(&pass, &opts)?;
                let json = serde_json::to_vec_pretty(&archive)
                    .map_err(|e| zql_core::ZqlError::internal(e.to_string()))?;
                if let Some(parent) = chosen_path.parent() {
                    let _ = tokio::fs::create_dir_all(parent).await;
                }
                tokio::fs::write(&chosen_path, json)
                    .await
                    .map_err(|e| zql_core::ZqlError::internal(format!("写入归档失败：{e}")))?;
                Ok::<_, zql_core::ZqlError>((path, include_mcp))
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok((p, with_mcp)) => {
                        let suffix = if with_mcp {
                            "（含 MCP 设置与 Agent 配置）"
                        } else {
                            ""
                        };
                        let msg =
                            format!("已导出加密配置归档（PBKDF2+AES-256-GCM）{suffix}至 {p}");
                        this.status_msg = Some((true, msg.clone()));
                        this.app_state.update(cx, |s, cx| {
                            s.push_notification(
                                NotificationKind::Success,
                                "导出配置归档",
                                msg,
                                Some(p),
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
        let pass = self.passphrase_input.read(cx).value().to_string();
        let path = self.path_input.read(cx).value().trim().to_string();
        if pass.len() < 12 || path.is_empty() {
            self.status_msg = Some((false, "请填写有效归档路径及至少 12 位解密口令。".into()));
            cx.notify();
            return;
        }
        let conflict_strategy = self.conflict_strategy;
        let include_mcp = self.include_mcp;
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                let bytes = tokio::fs::read(&path)
                    .await
                    .map_err(|e| zql_core::ZqlError::bad_request(format!("读取归档失败：{e}")))?;
                let archive: EncryptedConfigArchive = serde_json::from_slice(&bytes)
                    .map_err(|e| zql_core::ZqlError::bad_request(format!("归档格式无效：{e}")))?;
                let opts = ConfigArchiveImportOptions {
                    conflict_strategy,
                    include_mcp,
                    actor: Some("desktop".into()),
                };
                services
                    .import_config_archive_with_options(&archive, &pass, &opts)
                    .await
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(summary) => {
                        this.refresh_connections_in_state(cx);
                        let msg = format_archive_import_summary(&summary);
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
        let (tokens, connections) = {
            let s = self.app_state.read(cx);
            (s.tokens(), s.connections.clone())
        };
        let selected_count = self.selected_ids.len();

        let entity_seg = cx.entity();
        let conflict_trough = SegmentedControl::new("settings-arch-conflict")
            .md()
            .full_width()
            .items(
                [
                    (ConfigArchiveConflictStrategy::Skip, "跳过同名", false),
                    (ConfigArchiveConflictStrategy::Rename, "自动重命名", false),
                    (ConfigArchiveConflictStrategy::Overwrite, "覆盖原连接", true),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (strategy, lbl, is_danger))| {
                    let ent = entity_seg.clone();
                    SegmentedOption::new(("settings-arch-conflict-seg", i), lbl)
                        .selected(self.conflict_strategy == strategy)
                        .tone(if is_danger {
                            SegmentedTone::Danger
                        } else {
                            SegmentedTone::Normal
                        })
                        .on_select(move |_, cx| {
                            ent.update(cx, |this, cx| {
                                this.conflict_strategy = strategy;
                                cx.notify();
                            });
                        })
                }),
            );

        let mcp_switch_box = div()
            .h(px(CONTROL_MD))
            .px(px(SPACE_MD))
            .rounded(ThemeTokens::radius_md())
            .bg(control_well_bg(&tokens))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border_strong))
            .flex()
            .items_center()
            .child(
                Switch::new("settings-arch-include-mcp")
                    .checked(self.include_mcp)
                    .label("包含 MCP 服务与 Agent 授权")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.include_mcp = *checked;
                        cx.notify();
                    })),
            );

        let path_control = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .child(div().flex_1().min_w_0().child(Input::new(&self.path_input)))
            .child(
                Button::new("settings-arch-browse")
                    .outline()
                    .icon(IconName::FolderOpen)
                    .label("浏览…")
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
                            .child(
                                form_section(
                                    "归档文件与加密口令",
                                    Some(
                                        "使用 PBKDF2-HMAC-SHA256 (210,000 次迭代) + AES-256-GCM 加密连接配置、凭据与可选 MCP 授权，口令至少 12 位字符。"
                                            .into(),
                                    ),
                                    &tokens,
                                )
                                .child(
                                    form_row()
                                        .child(labeled_field(
                                            "归档文件路径 (.json) *",
                                            path_control,
                                            None,
                                            &tokens,
                                        ))
                                        .child(labeled_field(
                                            "加密 / 解密口令（至少 12 位） *",
                                            Input::new(&self.passphrase_input).into_any_element(),
                                            None,
                                            &tokens,
                                        )),
                                ),
                            )
                            .child(
                                form_section(
                                    "导出范围与导入策略",
                                    Some(if selected_count == 0 {
                                        "未勾选特定连接时默认导出全部连接。".into()
                                    } else {
                                        format!("当前已勾选 {selected_count} 个连接用于导出。")
                                            .into()
                                    }),
                                    &tokens,
                                )
                                .when(!connections.is_empty(), |d| {
                                    d.child(labeled_field_with_action(
                                        "选择要导出的连接（留空则导出全部）",
                                        Button::new("settings-arch-clear-sel")
                                            .ghost()
                                            .small()
                                            .label("清空选择")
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
                                                    .when(sel, |b| b.secondary())
                                                    .when(!sel, |b| b.outline())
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
                                .child(
                                    form_row()
                                        .child(labeled_field(
                                            "导入同名连接冲突策略",
                                            conflict_trough.into_any_element(),
                                            None,
                                            &tokens,
                                        ))
                                        .child(labeled_field(
                                            "附加系统配置",
                                            mcp_switch_box.into_any_element(),
                                            None,
                                            &tokens,
                                        )),
                                ),
                            ),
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
                            .outline()
                            .icon(IconName::Upload)
                            .label("从文件导入归档")
                            .loading(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.import_archive(window, cx);
                            })),
                    )
                    .child(
                        Button::new("settings-arch-export-btn")
                            .primary()
                            .icon(IconName::Download)
                            .label("导出加密归档")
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

    #[test]
    fn archive_import_summary_includes_rename_and_mcp_stats() {
        let plain = ConfigArchiveImportSummary {
            imported: 2,
            updated: 1,
            skipped: 3,
            renamed: 4,
            ..Default::default()
        };
        let plain_msg = format_archive_import_summary(&plain);
        assert!(plain_msg.contains("重命名 4"));
        assert!(!plain_msg.contains("MCP："));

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
        let mcp_msg = format_archive_import_summary(&with_mcp);
        assert!(mcp_msg.contains("重命名 1"));
        assert!(mcp_msg.contains("设置已导入"));
        assert!(mcp_msg.contains("允许来源 2"));
        assert!(mcp_msg.contains("Agent 新增 3/更新 1/跳过 0"));
        assert!(mcp_msg.contains("连接授权重映射 5"));
    }
}
