use crate::{
    primitives::PanelEmpty,
    shortcuts::CloseModal,
    state::{AppState, ConfirmationPrompt, ConfirmationResult, PendingConfirmation, WorkbenchEvent},
    theme::{FONT_LG, FONT_MD, FONT_SM, FONT_XS, MODAL_FORM_WIDTH, ThemeTokens},
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render, Styled as _, Subscription,
    Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
    },
    div, px,
};

/// Modal overlay for Production exact-name confirmation, Unscoped UPDATE/DELETE confirmation,
/// and generic typed destructive action confirmations.
pub struct TypedConfirmationModal {
    app_state: Entity<AppState>,
    confirm_input: Entity<InputState>,
    focus_handle: FocusHandle,
    last_prompt_key: String,
    _subscriptions: Vec<Subscription>,
}

impl TypedConfirmationModal {
    pub fn new(
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let confirm_input = cx.new(|cx| InputState::new(window, cx).placeholder("请输入确认文本"));
        let input_sub = cx.subscribe_in(&confirm_input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            } else if matches!(ev, InputEvent::PressEnter { .. }) {
                this.try_confirm(window, cx);
            }
        });
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            confirm_input,
            focus_handle: cx.focus_handle(),
            last_prompt_key: String::new(),
            _subscriptions: vec![input_sub, app_obs],
        }
    }

    fn required_text(prompt: &ConfirmationPrompt) -> Option<&str> {
        match prompt {
            ConfirmationPrompt::Production { connection_name, .. } => Some(connection_name.as_str()),
            ConfirmationPrompt::DangerAction { confirm_text, .. } => Some(confirm_text.as_str()),
            ConfirmationPrompt::UnscopedMutation { .. } => None,
        }
    }

    fn prompt_key(prompt: &ConfirmationPrompt) -> String {
        match prompt {
            ConfirmationPrompt::Production {
                connection_name,
                action_label,
                ..
            } => format!("prod:{connection_name}:{action_label}"),
            ConfirmationPrompt::UnscopedMutation {
                connection_name,
                statements,
            } => format!("unscoped:{connection_name}:{}", statements.len()),
            ConfirmationPrompt::DangerAction {
                title,
                confirm_text,
                ..
            } => format!("danger:{title}:{confirm_text}"),
        }
    }

    fn can_confirm(&self, prompt: &ConfirmationPrompt, cx: &Context<Self>) -> bool {
        confirmation_input_matches(prompt, &self.confirm_input.read(cx).value())
    }

    fn try_confirm(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let pending: Option<PendingConfirmation> =
            self.app_state.read(cx).pending_confirmation.clone();
        let Some(pending) = pending else {
            return;
        };
        let raw_text = self.confirm_input.read(cx).value().to_string();
        if !confirmation_input_matches(&pending.prompt, &raw_text) {
            return;
        }
        let typed_text = normalize_confirmation_input(&raw_text);
        self.app_state.update(cx, |state, cx| {
            if let Some(p) = state.pending_confirmation.take() {
                p.resolve(Some(ConfirmationResult { typed_text }));
            }
            cx.emit(WorkbenchEvent::RestoreFocus);
            cx.notify();
        });
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.app_state.update(cx, |state, cx| {
            if let Some(p) = state.pending_confirmation.take() {
                p.resolve(None);
            }
            cx.emit(WorkbenchEvent::RestoreFocus);
            cx.notify();
        });
    }
}

impl Render for TypedConfirmationModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, pending) = {
            let state = self.app_state.read(cx);
            (state.tokens(), state.pending_confirmation.clone())
        };
        let Some(pending) = pending else {
            self.last_prompt_key.clear();
            return div().into_any_element();
        };

        let key = Self::prompt_key(&pending.prompt);
        if self.last_prompt_key != key {
            self.last_prompt_key = key;
            let needs_input = Self::required_text(&pending.prompt).is_some();
            self.confirm_input.update(cx, |input, cx| {
                input.set_value("", window, cx);
                if needs_input {
                    input.focus(window, cx);
                }
            });
            if !needs_input {
                window.focus(&self.focus_handle, cx);
            }
        }

        let (title, description, statements, required_label) = match &pending.prompt {
            ConfirmationPrompt::Production {
                connection_name,
                action_label,
                detail,
            } => (
                format!("生产环境安全确认 — {action_label}"),
                detail.clone().unwrap_or_else(|| {
                    format!(
                        "目标连接「{connection_name}」为生产环境，请输入完整连接名称以继续执行。"
                    )
                }),
                Vec::new(),
                Some(connection_name.clone()),
            ),
            ConfirmationPrompt::UnscopedMutation {
                connection_name,
                statements,
            } => (
                format!("无 WHERE 条件变更确认 — {connection_name}"),
                "检测到缺少 WHERE 条件的 UPDATE/DELETE 语句，可能影响整张表数据。请核对以下语句后确认执行：".to_string(),
                statements.clone(),
                None,
            ),
            ConfirmationPrompt::DangerAction {
                title,
                description,
                confirm_text,
            } => (
                title.clone(),
                description.clone(),
                Vec::new(),
                Some(confirm_text.clone()),
            ),
        };

        let can_submit = self.can_confirm(&pending.prompt, cx);

        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .text_size(px(FONT_MD))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(description),
            );

        if !statements.is_empty() {
            let full_sql_copy = statements.join(";\n");
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(format!("待确认高危语句 ({} 条)", statements.len())),
                            )
                            .child(
                                Button::new("confirm-copy-sql")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Copy)
                                    .label("复制 SQL")
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            full_sql_copy.clone(),
                                        ));
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id("unscoped-sql-preview")
                            .max_h(px(220.0))
                            .min_h_0()
                            .p(px(10.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_inset))
                            .border_1()
                            .border_color(ThemeTokens::color_alpha(tokens.danger, 0.35))
                            .overflow_y_scrollbar()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .children(statements.into_iter().enumerate().map(|(i, s)| {
                                        div()
                                            .flex()
                                            .items_start()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .w(px(20.0))
                                                    .flex_shrink_0()
                                                    .text_right()
                                                    .text_size(px(FONT_XS))
                                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                                    .child(format!("{}", i + 1)),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(tokens.danger))
                                                    .child(s),
                                            )
                                    })),
                            ),
                    ),
            );
        }

        if let Some(expected) = required_label {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child("请输入精确确认词："),
                                    )
                                    .child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(2.0))
                                            .rounded(ThemeTokens::radius_xs())
                                            .bg(ThemeTokens::color_alpha(tokens.danger, 0.14))
                                            .border_1()
                                            .border_color(ThemeTokens::color_alpha(
                                                tokens.danger,
                                                0.40,
                                            ))
                                            .text_size(px(FONT_SM))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.danger))
                                            .child(expected.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(ThemeTokens::radius_xs())
                                    .bg(ThemeTokens::color_alpha(
                                        if can_submit {
                                            tokens.success
                                        } else {
                                            tokens.text_muted
                                        },
                                        0.14,
                                    ))
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(if can_submit {
                                        tokens.success
                                    } else {
                                        tokens.text_muted
                                    }))
                                    .child(if can_submit { "已匹配 ✓" } else { "待核对" }),
                            ),
                    )
                    .child(Input::new(&self.confirm_input)),
            );
        }

        div()
            .id("typed-confirm-backdrop")
            .absolute()
            .inset_0()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| this.cancel(cx)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.cancel(cx);
                }
            }))
            .bg(ThemeTokens::color_alpha(0x000000, 0.48))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.cancel(cx)),
            )
            .child(
                div()
                    .id("typed-confirm-card")
                    .w(px(MODAL_FORM_WIDTH.min(540.0)))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color_alpha(tokens.danger, 0.45))
                    .shadow_lg()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .w_full()
                            .h(px(3.0))
                            .bg(ThemeTokens::color(tokens.danger)),
                    )
                    .child(
                        div()
                            .p(px(18.0))
                            .flex()
                            .flex_col()
                            .gap(px(14.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                Icon::new(IconName::TriangleAlert)
                                                    .size(px(16.0))
                                                    .text_color(ThemeTokens::color(tokens.danger)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(FONT_LG))
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(title),
                                            ),
                                    )
                                    .child(
                                        Button::new("confirm-close-x")
                                            .ghost()
                                            .xsmall()
                                            .icon(ComponentIconName::Close)
                                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                                    ),
                            )
                            .child(body)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap(px(8.0))
                                    .child(
                                        Button::new("confirm-cancel-btn")
                                            .ghost()
                                            .small()
                                            .label("取消")
                                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                                    )
                                    .child(
                                        Button::new("confirm-ok-btn")
                                            .danger()
                                            .small()
                                            .label("确认执行")
                                            .disabled(!can_submit)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.try_confirm(window, cx);
                                            })),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }
}

/// Modal showing aggregated recent errors with copy-all and clear actions.
pub struct ErrorCenterModal {
    app_state: Entity<AppState>,
    focus_handle: FocusHandle,
    was_open: bool,
    _subscriptions: Vec<Subscription>,
}

impl ErrorCenterModal {
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            focus_handle: cx.focus_handle(),
            was_open: false,
            _subscriptions: vec![obs],
        }
    }

    fn close(&self, cx: &mut Context<Self>) {
        self.app_state.update(cx, |s, cx| {
            s.error_center_open = false;
            cx.emit(WorkbenchEvent::RestoreFocus);
            cx.notify();
        });
    }
}

impl Render for ErrorCenterModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (open, tokens, logs) = {
            let state = self.app_state.read(cx);
            (
                state.error_center_open,
                state.tokens(),
                state.error_logs.clone(),
            )
        };
        if !open {
            self.was_open = false;
            return div().into_any_element();
        }
        if !self.was_open {
            self.was_open = true;
            window.focus(&self.focus_handle, cx);
        }

        let copy_text: String = logs
            .iter()
            .map(|e| {
                let code = e
                    .code
                    .as_deref()
                    .map(|c| format!("[{c}] "))
                    .unwrap_or_default();
                format!("{} [{}] {}{}", e.timestamp, e.source, code, e.message)
            })
            .collect::<Vec<_>>()
            .join("\n");

        let list_body = if logs.is_empty() {
            PanelEmpty::render(IconName::CircleCheck, "暂无错误记录", None, &tokens)
                .into_any_element()
        } else {
            div()
                .id("error-center-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .p(px(2.0))
                        .children(logs.into_iter().enumerate().map(|(ix, entry)| {
                            let code_prefix = entry
                                .code
                                .as_deref()
                                .map(|c| format!("[{c}] "))
                                .unwrap_or_default();
                            let entry_copy = format!(
                                "{} [{}] {}{}",
                                entry.timestamp, entry.source, code_prefix, entry.message
                            );
                            div()
                                .p(px(10.0))
                                .rounded(ThemeTokens::radius_md())
                                .bg(ThemeTokens::color(tokens.surface_subtle))
                                .border_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(6.0))
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(entry.source)
                                                .child(
                                                    div()
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text_muted,
                                                        ))
                                                        .child(entry.timestamp),
                                                ),
                                        )
                                        .child(
                                            Button::new(("err-copy-single", ix))
                                                .ghost()
                                                .xsmall()
                                                .compact()
                                                .icon(IconName::Copy)
                                                .tooltip("复制此条错误")
                                                .on_click(move |_, _, cx| {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(
                                                            entry_copy.clone(),
                                                        ),
                                                    );
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.danger))
                                        .child(format!("{code_prefix}{}", entry.message)),
                                )
                        })),
                )
                .into_any_element()
        };

        div()
            .id("error-center-backdrop")
            .absolute()
            .inset_0()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| this.close(cx)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(cx);
                }
            }))
            .bg(ThemeTokens::color_alpha(0x000000, 0.45))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close(cx)),
            )
            .child(
                div()
                    .id("error-center-card")
                    .w(px(MODAL_FORM_WIDTH))
                    .h(px(460.0))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow_lg()
                    .p(px(18.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        Icon::new(IconName::CircleAlert)
                                            .size(px(16.0))
                                            .text_color(ThemeTokens::color(tokens.danger)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_LG))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child("错误中心"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        Button::new("err-copy-all")
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Copy)
                                            .label("复制全部")
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copy_text.clone(),
                                                ));
                                            }),
                                    )
                                    .child(
                                        Button::new("err-clear-all")
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Trash)
                                            .label("清空")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.app_state
                                                    .update(cx, |s, cx| s.clear_errors(cx));
                                            })),
                                    )
                                    .child(
                                        Button::new("err-close-x")
                                            .ghost()
                                            .xsmall()
                                            .icon(ComponentIconName::Close)
                                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                                    ),
                            ),
                    )
                    .child(list_body),
            )
            .into_any_element()
    }
}

/// Normalize typed confirmation text consistently with `can_confirm`.
pub fn normalize_confirmation_input(raw: &str) -> String {
    raw.trim().to_string()
}

/// Check whether `raw` satisfies `prompt`'s required confirmation string.
pub fn confirmation_input_matches(prompt: &ConfirmationPrompt, raw: &str) -> bool {
    match TypedConfirmationModal::required_text(prompt) {
        None => true,
        Some(expected) => normalize_confirmation_input(raw) == expected.trim(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_trim_matches_execution_guard_expectations() {
        let prompt = ConfirmationPrompt::Production {
            connection_name: "prod-orders".into(),
            action_label: "执行 SQL".into(),
            detail: None,
        };
        let typed = "  prod-orders \n";
        assert!(confirmation_input_matches(&prompt, typed));
        assert_eq!(normalize_confirmation_input(typed), "prod-orders");
        assert!(!confirmation_input_matches(&prompt, "staging-orders"));
    }
}
