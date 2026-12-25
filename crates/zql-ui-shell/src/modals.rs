use crate::{
    i18n::{
        ModalMsg,
        modals::{
            format_cell_viewer_stats, format_cell_viewer_title, format_confirm_high_risk_count,
            format_confirm_prod_description, format_confirm_prod_title,
            format_confirm_unscoped_title, format_error_count_badge, format_invalid_json_error,
        },
    },
    primitives::{
        OVERLAY_CONFIRM_PRIORITY, OVERLAY_ROOT_PRIORITY, PanelEmpty, animate_modal_card,
        tinted_badge, window_overlay,
    },
    shortcuts::CloseModal,
    state::{
        AppState, CellViewerRequest, ConfirmationPrompt, ConfirmationResult, PendingConfirmation,
        WorkbenchEvent,
    },
    theme::{
        BADGE_HEIGHT, FONT_LG, FONT_MD, FONT_SM, FONT_XS, ICON_MD, ICON_SM, MODAL_FORM_WIDTH,
        MODAL_WIDE_WIDTH, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens,
        active_mono_font,
    },
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Div, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, GutterStyle, Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};

/// Render one high-risk SQL preview line with dangerous DML/DDL keywords highlighted in `danger`
/// while table/column clauses stay legible in crisp monospace `tokens.text`.
fn render_high_risk_sql_line(sql: &str, tokens: &ThemeTokens) -> Div {
    let mut row = div()
        .flex()
        .flex_wrap()
        .items_baseline()
        .gap_x(px(5.0))
        .gap_y(px(2.0))
        .flex_1()
        .min_w_0()
        .font_family(active_mono_font())
        .text_size(px(FONT_SM));

    for tok in sql.split_whitespace() {
        let bare = tok.trim_matches(|c: char| !c.is_ascii_alphabetic());
        let is_danger_kw = matches!(
            bare.to_ascii_uppercase().as_str(),
            "DELETE" | "UPDATE" | "DROP" | "TRUNCATE" | "ALTER"
        );
        let is_clause_kw = matches!(
            bare.to_ascii_uppercase().as_str(),
            "FROM" | "SET" | "TABLE" | "DATABASE" | "SCHEMA" | "INTO" | "VALUES" | "WHERE"
        );
        if is_danger_kw {
            row = row.child(
                div()
                    .px(px(3.0))
                    .rounded(px(2.5))
                    .bg(ThemeTokens::color_alpha(
                        tokens.danger,
                        if tokens.mode.is_dark() { 0.22 } else { 0.13 },
                    ))
                    .text_color(ThemeTokens::color(tokens.danger))
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .child(tok.to_string()),
            );
        } else if is_clause_kw {
            row = row.child(
                div()
                    .text_color(ThemeTokens::color(tokens.code_keyword))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child(tok.to_string()),
            );
        } else {
            row = row.child(
                div()
                    .text_color(ThemeTokens::color(tokens.text))
                    .child(tok.to_string()),
            );
        }
    }
    row
}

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
        let initial_locale = app_state.read(cx).locale();
        let confirm_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(ModalMsg::ConfirmInputPlaceholder.get(initial_locale))
        });
        let input_sub = cx.subscribe_in(
            &confirm_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                } else if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.try_confirm(window, cx);
                }
            },
        );
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    this.confirm_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            ModalMsg::ConfirmInputPlaceholder.get(*locale),
                            window,
                            cx,
                        );
                    });
                    cx.notify();
                }
            },
        );
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            confirm_input,
            focus_handle: cx.focus_handle(),
            last_prompt_key: String::new(),
            _subscriptions: vec![input_sub, lang_sub, app_obs],
        }
    }

    fn required_text(prompt: &ConfirmationPrompt) -> Option<&str> {
        match prompt {
            ConfirmationPrompt::Production {
                connection_name, ..
            } => Some(connection_name.as_str()),
            ConfirmationPrompt::DangerAction { confirm_text, .. } => Some(confirm_text.as_str()),
            ConfirmationPrompt::UnscopedMutation { .. }
            | ConfirmationPrompt::NoticeConfirm { .. } => None,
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
            ConfirmationPrompt::NoticeConfirm {
                title,
                confirm_label,
                ..
            } => format!("notice:{title}:{confirm_label}"),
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
        let (tokens, locale, pending) = {
            let state = self.app_state.read(cx);
            (state.tokens(), state.locale(), state.pending_confirmation.clone())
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

        let (
            title,
            risk_badge_el,
            description,
            statements,
            required_label,
            confirm_label,
            is_danger,
            accent,
        ) = match &pending.prompt {
            ConfirmationPrompt::Production {
                connection_name,
                action_label,
                detail,
            } => (
                format_confirm_prod_title(action_label, locale),
                div()
                    .h(px(BADGE_HEIGHT))
                    .px(px(SPACE_SM))
                    .rounded(ThemeTokens::radius_xs())
                    .bg(ThemeTokens::color(tokens.danger_button_bg()))
                    .text_color(ThemeTokens::color(tokens.danger_foreground()))
                    .text_size(px(FONT_XS))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .child("PROD"),
                detail
                    .clone()
                    .unwrap_or_else(|| format_confirm_prod_description(connection_name, locale)),
                Vec::new(),
                Some(connection_name.clone()),
                ModalMsg::ConfirmExecuteButton.get(locale).to_string(),
                true,
                tokens.danger,
            ),
            ConfirmationPrompt::UnscopedMutation {
                connection_name,
                statements,
            } => (
                format_confirm_unscoped_title(connection_name, locale),
                tinted_badge("NO WHERE", tokens.warning, &tokens),
                ModalMsg::ConfirmUnscopedDescription.get(locale).to_string(),
                statements.clone(),
                None,
                ModalMsg::ConfirmExecuteButton.get(locale).to_string(),
                true,
                tokens.danger,
            ),
            ConfirmationPrompt::DangerAction {
                title,
                description,
                confirm_text,
            } => (
                title.clone(),
                tinted_badge("DANGER", tokens.danger, &tokens),
                description.clone(),
                Vec::new(),
                Some(confirm_text.clone()),
                ModalMsg::ConfirmExecuteButton.get(locale).to_string(),
                true,
                tokens.danger,
            ),
            ConfirmationPrompt::NoticeConfirm {
                title,
                description,
                confirm_label,
                danger,
            } => {
                let tone = if *danger {
                    tokens.danger
                } else {
                    tokens.warning
                };
                (
                    title.clone(),
                    tinted_badge(
                        if *danger {
                            ModalMsg::NoticeBadgeDanger.get(locale)
                        } else {
                            ModalMsg::NoticeBadgeInfo.get(locale)
                        },
                        tone,
                        &tokens,
                    ),
                    description.clone(),
                    Vec::new(),
                    None,
                    confirm_label.clone(),
                    *danger,
                    tone,
                )
            }
        };

        let can_submit = self.can_confirm(&pending.prompt, cx);
        let allow_enter_confirm = required_label.is_none();

        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(SPACE_LG))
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
                    .gap(px(SPACE_XS))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_MD))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(format_confirm_high_risk_count(
                                                statements.len(),
                                                locale,
                                            )),
                                    )
                                    .child(tinted_badge(
                                        ModalMsg::FullTableWriteRiskBadge.get(locale),
                                        tokens.danger,
                                        &tokens,
                                    )),
                            )
                            .child(
                                Button::new("confirm-copy-sql")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Copy)
                                    .label(ModalMsg::CopySqlButton.get(locale))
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
                            .p(px(SPACE_LG))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_inset))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .border_l_2()
                            .border_color(ThemeTokens::color(tokens.danger))
                            .overflow_y_scrollbar()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_SM))
                                    .children(statements.into_iter().enumerate().map(|(i, s)| {
                                        div()
                                            .flex()
                                            .items_start()
                                            .gap(px(SPACE_MD))
                                            .child(
                                                div()
                                                    .w(px(24.0))
                                                    .flex_shrink_0()
                                                    .text_right()
                                                    .font_family(active_mono_font())
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(
                                                        tokens.text_disabled,
                                                    ))
                                                    .child(format!("{}", i + 1)),
                                            )
                                            .child(render_high_risk_sql_line(&s, &tokens))
                                    })),
                            ),
                    ),
            );
        }

        if let Some(expected) = required_label {
            let status_pill = if can_submit {
                tinted_badge(ModalMsg::ConfirmMatchedBadge.get(locale), tokens.success, &tokens)
            } else {
                div()
                    .h(px(BADGE_HEIGHT))
                    .flex_shrink_0()
                    .px(px(SPACE_SM))
                    .rounded(ThemeTokens::radius_xs())
                    .bg(ThemeTokens::color(tokens.surface_inset))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .flex()
                    .items_center()
                    .text_size(px(FONT_XS))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child(ModalMsg::ConfirmPendingBadge.get(locale))
            };
            let input_ring_border = if can_submit {
                ThemeTokens::color(tokens.success)
            } else {
                ThemeTokens::color_alpha(tokens.danger, 0.36)
            };
            let input_ring_bg = if can_submit {
                ThemeTokens::color_alpha(tokens.success, if tokens.mode.is_dark() { 0.10 } else { 0.05 })
            } else {
                ThemeTokens::transparent()
            };

            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_SM))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_MD))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .min_w_0()
                                    .flex_1()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(ModalMsg::ConfirmExactWordPrompt.get(locale)),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .px(px(SPACE_SM))
                                            .py(px(SPACE_2XS))
                                            .rounded(ThemeTokens::radius_sm())
                                            .bg(ThemeTokens::color_alpha(tokens.danger, 0.13))
                                            .border_1()
                                            .border_color(ThemeTokens::color_alpha(
                                                tokens.danger,
                                                0.36,
                                            ))
                                            .font_family(active_mono_font())
                                            .text_size(px(FONT_SM))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.danger))
                                            .child(expected.clone()),
                                    ),
                            )
                            .child(status_pill),
                    )
                    .child(
                        div()
                            .p(px(1.5))
                            .rounded(ThemeTokens::radius_md())
                            .bg(input_ring_bg)
                            .border_1()
                            .border_color(input_ring_border)
                            .child(Input::new(&self.confirm_input)),
                    ),
            );
        }

        let ok_btn = {
            let btn = Button::new("confirm-ok-btn")
                .label(confirm_label)
                .disabled(!can_submit)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.try_confirm(window, cx);
                }));
            if is_danger {
                btn.danger()
            } else {
                btn.primary()
            }
        };

        let backdrop = div()
            .id("typed-confirm-backdrop")
            .absolute()
            .inset_0()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| this.cancel(cx)))
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.cancel(cx);
                } else if allow_enter_confirm && ev.keystroke.key == "enter" {
                    cx.stop_propagation();
                    this.try_confirm(window, cx);
                }
            }))
            .bg(tokens.overlay_scrim())
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
            .child(animate_modal_card(
                "typed-confirm-anim",
                div()
                    .id("typed-confirm-card")
                    .w(px(MODAL_FORM_WIDTH.min(548.0)))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color_alpha(accent, 0.45))
                    .shadow(tokens.popover_shadow())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .w_full()
                            .h(px(3.0))
                            .flex_shrink_0()
                            .bg(ThemeTokens::color(accent)),
                    )
                    .child(
                        div()
                            .px(px(SPACE_XL))
                            .py(px(SPACE_LG))
                            .flex_shrink_0()
                            .bg(ThemeTokens::color_alpha(
                                tokens.danger,
                                if tokens.mode.is_dark() { 0.08 } else { 0.05 },
                            ))
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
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
                                    .flex_1()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .size(px(28.0))
                                            .rounded(ThemeTokens::radius_md())
                                            .bg(ThemeTokens::color_alpha(accent, 0.14))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .flex_shrink_0()
                                            .child(
                                                Icon::new(IconName::TriangleAlert)
                                                    .size(px(ICON_MD))
                                                    .text_color(ThemeTokens::color(accent)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .truncate()
                                            .text_size(px(FONT_LG))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(title),
                                    )
                                    .child(risk_badge_el),
                            )
                            .child(
                                Button::new("confirm-close-x")
                                    .ghost()
                                    .small()
                                    .icon(ComponentIconName::Close)
                                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                            ),
                    )
                    .child(div().p(px(SPACE_XL)).child(body))
                    .child(
                        div()
                            .px(px(SPACE_XL))
                            .py(px(SPACE_LG))
                            .flex_shrink_0()
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_t_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(SPACE_MD))
                            .child(
                                Button::new("confirm-cancel-btn")
                                    .ghost()
                                    .label(ModalMsg::CancelButton.get(locale))
                                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                            )
                            .child(ok_btn),
                    ),
            ));

        window_overlay(window, OVERLAY_CONFIRM_PRIORITY, backdrop).into_any_element()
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
        let (open, tokens, locale, logs) = {
            let state = self.app_state.read(cx);
            (
                state.error_center_open,
                state.tokens(),
                state.locale(),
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

        let total_logs = logs.len();
        let list_body = if logs.is_empty() {
            PanelEmpty::render(
                IconName::CircleCheck,
                ModalMsg::ErrorCenterEmpty.get(locale),
                None,
                &tokens,
            )
            .into_any_element()
        } else {
            div()
                .id("error-center-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(
                    div().flex().flex_col().children(logs.into_iter().enumerate().map(
                        |(ix, entry)| {
                            let is_last = ix + 1 == total_logs;
                            let hover_bg = ThemeTokens::color(tokens.surface_hover);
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
                                .px(px(SPACE_XL))
                                .py(px(SPACE_MD))
                                .when(!is_last, |d| {
                                    d.border_b_1()
                                        .border_color(ThemeTokens::color(tokens.border_subtle))
                                })
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_start()
                                .gap(px(SPACE_MD))
                                .child(
                                    div().pt(px(SPACE_2XS)).flex_shrink_0().child(
                                        Icon::new(IconName::CircleAlert)
                                            .size(px(ICON_SM))
                                            .text_color(ThemeTokens::color(tokens.danger)),
                                    ),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .flex()
                                        .flex_col()
                                        .gap(px(SPACE_XS))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .min_w_0()
                                                .overflow_hidden()
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_size(px(FONT_SM))
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text_secondary,
                                                        ))
                                                        .child(entry.source),
                                                )
                                                .children(entry.code.map(|code| {
                                                    tinted_badge(code, tokens.danger, &tokens)
                                                }))
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .font_family(active_mono_font())
                                                        .text_size(px(FONT_SM))
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text_muted,
                                                        ))
                                                        .child(entry.timestamp),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .text_size(px(FONT_MD))
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(entry.message),
                                        ),
                                )
                                .child(
                                    div().flex_shrink_0().child(
                                        Button::new(("err-copy-single", ix))
                                            .ghost()
                                            .small()
                                            .compact()
                                            .icon(IconName::Copy)
                                            .tooltip(ModalMsg::ErrorCopySingleTooltip.get(locale))
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    entry_copy.clone(),
                                                ));
                                            }),
                                    ),
                                )
                        },
                    )),
                )
                .into_any_element()
        };

        let backdrop = div()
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
            .bg(tokens.overlay_scrim())
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
            .child(animate_modal_card(
                "error-center-anim",
                div()
                    .id("error-center-card")
                    .w(px(MODAL_FORM_WIDTH))
                    .h(px(460.0))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.popover_shadow())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(SPACE_XL))
                            .py(px(SPACE_LG))
                            .flex_shrink_0()
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_MD))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .child(
                                        Icon::new(IconName::CircleAlert)
                                            .size(px(ICON_MD))
                                            .flex_shrink_0()
                                            .text_color(ThemeTokens::color(tokens.danger)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_LG))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(ModalMsg::ErrorCenterTitle.get(locale)),
                                    )
                                    .when(total_logs > 0, |d| {
                                        d.child(tinted_badge(
                                            format_error_count_badge(total_logs, locale),
                                            tokens.danger,
                                            &tokens,
                                        ))
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_XS))
                                    .child(
                                        Button::new("err-copy-all")
                                            .ghost()
                                            .small()
                                            .icon(IconName::Copy)
                                            .label(ModalMsg::ErrorCopyAllButton.get(locale))
                                            .disabled(total_logs == 0)
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copy_text.clone(),
                                                ));
                                            }),
                                    )
                                    .child(
                                        Button::new("err-clear-all")
                                            .ghost()
                                            .small()
                                            .icon(IconName::Trash)
                                            .label(ModalMsg::ErrorClearButton.get(locale))
                                            .disabled(total_logs == 0)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.app_state
                                                    .update(cx, |s, cx| s.clear_errors(cx));
                                            })),
                                    )
                                    .child(
                                        Button::new("err-close-x")
                                            .ghost()
                                            .small()
                                            .icon(ComponentIconName::Close)
                                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                                    ),
                            ),
                    )
                    .child(list_body),
            ));

        window_overlay(window, OVERLAY_ROOT_PRIORITY, backdrop).into_any_element()
    }
}

/// Top-level dynamic cell full-content / JSON viewer modal mounted at the workbench root
/// (never clipped by split result panes; dynamically sizes to content and viewport).
pub struct CellViewerModal {
    app_state: Entity<AppState>,
    focus_handle: FocusHandle,
    active_req: Option<CellViewerRequest>,
    editor: Option<Entity<EditorState>>,
    soft_wrap: bool,
    json_error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl CellViewerModal {
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            focus_handle: cx.focus_handle(),
            active_req: None,
            editor: None,
            soft_wrap: true,
            json_error: None,
            _subscriptions: vec![obs],
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.active_req = None;
        self.editor = None;
        self.json_error = None;
        self.app_state.update(cx, |s, cx| s.close_cell_viewer(cx));
    }

    fn sync_request(
        &mut self,
        req: Option<CellViewerRequest>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_req == req {
            return;
        }
        self.active_req = req.clone();
        self.json_error = None;
        if let Some(r) = req {
            let trimmed = r.raw_text.trim();
            let is_json = !r.is_null
                && ((trimmed.starts_with('{') && trimmed.ends_with('}'))
                    || (trimmed.starts_with('[') && trimmed.ends_with(']')));
            let display_text = if is_json {
                serde_json::from_str::<serde_json::Value>(trimmed)
                    .and_then(|v| serde_json::to_string_pretty(&v))
                    .unwrap_or_else(|_| r.raw_text.clone())
            } else {
                r.raw_text.clone()
            };
            let lang = if is_json { "json" } else { "text" };
            let wrap = self.soft_wrap;
            let editor = cx.new(|cx| {
                EditorState::new(window, cx)
                    .language(lang)
                    .line_number(true)
                    .soft_wrap(wrap)
                    .default_value(display_text)
            });
            self.editor = Some(editor);
            window.focus(&self.focus_handle, cx);
        } else {
            self.editor = None;
        }
    }
}

/// Compute responsive `(width, height)` for the cell viewer modal based on displayed text & viewport.
pub fn compute_cell_viewer_dimensions(
    text: &str,
    soft_wrap: bool,
    viewport_w: f32,
    viewport_h: f32,
) -> (f32, f32) {
    let max_w = (viewport_w - 64.0).clamp(360.0, MODAL_WIDE_WIDTH);
    let min_w = 480.0_f32.min(max_w);
    let mut max_line_cols = 0usize;
    let mut raw_lines = 0usize;
    for line in text.lines() {
        raw_lines += 1;
        let cols: usize = line.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
        if cols > max_line_cols {
            max_line_cols = cols;
        }
    }
    raw_lines = raw_lines.max(1);
    let desired_w = (max_line_cols as f32 * 8.6 + 132.0).clamp(min_w, max_w);
    let chars_per_row = (((desired_w - 110.0) / 8.4).floor() as usize).max(28);
    let visual_lines: usize = if soft_wrap {
        text.lines()
            .map(|line| {
                let cols: usize = line.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
                cols.div_ceil(chars_per_row).max(1)
            })
            .sum::<usize>()
            .max(1)
    } else {
        raw_lines
    };
    let chrome_h = 136.0; // header + padding + footer
    let max_h = (viewport_h * 0.80).clamp(240.0, 720.0);
    let min_h = 220.0_f32.min(max_h);
    let desired_h = (visual_lines as f32 * 22.0 + chrome_h + 24.0).clamp(min_h, max_h);
    (desired_w, desired_h)
}

impl Render for CellViewerModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale, req) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale(), st.cell_viewer.clone())
        };
        self.sync_request(req, window, cx);
        let (Some(req), Some(editor)) = (self.active_req.clone(), self.editor.clone()) else {
            return div().into_any_element();
        };

        let displayed_text = editor.read(cx).value().to_string();
        let vp = window.viewport_size();
        let (card_w, card_h) = compute_cell_viewer_dimensions(
            &displayed_text,
            self.soft_wrap,
            vp.width.into(),
            vp.height.into(),
        );
        let char_count = req.raw_text.chars().count();
        let line_count = displayed_text.lines().count().max(1);
        let raw_copy = req.raw_text.clone();
        let editor_copy = editor.clone();
        let json_err = self.json_error.clone();
        let soft_wrap = self.soft_wrap;

        let backdrop = div()
            .id("res-cell-viewer-backdrop")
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
            .bg(tokens.overlay_scrim())
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
            .child(animate_modal_card(
                "res-cell-viewer-anim",
                div()
                    .id("res-cell-viewer-card")
                    .w(px(card_w))
                    .h(px(card_h))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.popover_shadow())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(SPACE_XL))
                            .py(px(SPACE_MD))
                            .flex_shrink_0()
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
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
                                    .gap(px(SPACE_MD))
                                    .child(
                                        Icon::new(IconName::Braces)
                                            .size(px(ICON_MD))
                                            .flex_shrink_0()
                                            .text_color(ThemeTokens::color(tokens.primary)),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(FONT_LG))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(format_cell_viewer_title(
                                                &req.col_label,
                                                req.row_num,
                                                locale,
                                            )),
                                    )
                                    .child(tinted_badge(
                                        format_cell_viewer_stats(line_count, char_count, locale),
                                        tokens.text_secondary,
                                        &tokens,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_XS))
                                    .flex_shrink_0()
                                    .child(
                                        Button::new("res-cv-toggle-wrap")
                                            .ghost()
                                            .small()
                                            .icon(IconName::FileText)
                                            .label(ModalMsg::CellWrapButton.get(locale))
                                            .tooltip(if soft_wrap {
                                                ModalMsg::CellWrapDisableTooltip.get(locale)
                                            } else {
                                                ModalMsg::CellWrapEnableTooltip.get(locale)
                                            })
                                            .bg(if soft_wrap {
                                                ThemeTokens::color(tokens.surface_active)
                                            } else {
                                                ThemeTokens::transparent()
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.soft_wrap = !this.soft_wrap;
                                                let wrap = this.soft_wrap;
                                                if let Some(ref ed) = this.editor {
                                                    let cur = ed.read(cx).value().to_string();
                                                    let lang = if cur.trim().starts_with('{')
                                                        || cur.trim().starts_with('[')
                                                    {
                                                        "json"
                                                    } else {
                                                        "text"
                                                    };
                                                    this.editor = Some(cx.new(|cx| {
                                                        EditorState::new(window, cx)
                                                            .language(lang)
                                                            .line_number(true)
                                                            .soft_wrap(wrap)
                                                            .default_value(cur)
                                                    }));
                                                }
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("res-cv-fmt-json")
                                            .ghost()
                                            .small()
                                            .icon(IconName::Sparkles)
                                            .label(ModalMsg::CellFormatJsonButton.get(locale))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let loc = this.app_state.read(cx).locale();
                                                if let Some(ref ed) = this.editor {
                                                    let raw = ed.read(cx).value().to_string();
                                                    match serde_json::from_str::<serde_json::Value>(
                                                        &raw,
                                                    )
                                                    .and_then(|val| {
                                                        serde_json::to_string_pretty(&val)
                                                    }) {
                                                        Ok(pretty) => {
                                                            this.json_error = None;
                                                            ed.update(cx, |st, cx| {
                                                                st.set_value(pretty, window, cx);
                                                            });
                                                        }
                                                        Err(e) => {
                                                            this.json_error = Some(
                                                                format_invalid_json_error(
                                                                    &e.to_string(),
                                                                    loc,
                                                                ),
                                                            );
                                                        }
                                                    }
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                    .child(
                                        Button::new("res-cv-close")
                                            .ghost()
                                            .small()
                                            .compact()
                                            .icon(ComponentIconName::Close)
                                            .tooltip(ModalMsg::CellCloseTooltip.get(locale))
                                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                                    ),
                            ),
                    )
                    .children(json_err.map(|e| {
                        div()
                            .flex_shrink_0()
                            .px(px(SPACE_XL))
                            .py(px(SPACE_SM))
                            .bg(ThemeTokens::color_alpha(tokens.danger, 0.08))
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.danger))
                            .child(e)
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .p(px(SPACE_LG))
                            .overflow_hidden()
                            .child(
                                Editor::new(&editor)
                                    .h_full()
                                    .bordered(true)
                                    .readonly(true)
                                    .gutter_style(
                                        GutterStyle::default()
                                            .with_line_number_color(ThemeTokens::color(
                                                tokens.text_disabled,
                                            ))
                                            .with_active_line_number_color(ThemeTokens::color(
                                                tokens.text_secondary,
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .px(px(SPACE_XL))
                            .py(px(SPACE_MD))
                            .flex_shrink_0()
                            .border_t_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(SPACE_MD))
                            .child(
                                Button::new("res-cv-copy-raw")
                                    .ghost()
                                    .icon(IconName::Copy)
                                    .label(ModalMsg::CellCopyRawButton.get(locale))
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            raw_copy.clone(),
                                        ));
                                    }),
                            )
                            .child(
                                Button::new("res-cv-copy-formatted")
                                    .primary()
                                    .icon(IconName::Copy)
                                    .label(ModalMsg::CellCopyFormattedButton.get(locale))
                                    .on_click(move |_, _, cx| {
                                        let txt = editor_copy.read(cx).value().to_string();
                                        cx.write_to_clipboard(ClipboardItem::new_string(txt));
                                    }),
                            ),
                    ),
            ));

        window_overlay(window, OVERLAY_ROOT_PRIORITY, backdrop).into_any_element()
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
    }

    #[test]
    fn notice_confirm_requires_no_typed_confirmation_text() {
        let prompt = ConfirmationPrompt::NoticeConfirm {
            title: "关闭 1 个标签页？".into(),
            description: "存在未提交的修改".into(),
            confirm_label: "放弃并关闭".into(),
            danger: false,
        };
        assert!(TypedConfirmationModal::required_text(&prompt).is_none());
        assert!(confirmation_input_matches(&prompt, ""));
    }

    #[test]
    fn cell_viewer_dimensions_scale_dynamically_with_content_and_viewport() {
        let (short_w, short_h) = compute_cell_viewer_dimensions("hello", true, 1440.0, 900.0);
        let long_json = (0..60)
            .map(|i| format!("  \"field_{i}\": \"a relatively long value for testing dynamic sizing\""))
            .collect::<Vec<_>>()
            .join(",\n");
        let (long_w, long_h) = compute_cell_viewer_dimensions(&long_json, true, 1440.0, 900.0);
        assert!(long_w > short_w);
        assert!(long_h > short_h);
        assert!(long_w <= MODAL_WIDE_WIDTH);
        assert!(long_h <= 720.0);

        // Narrow window clamps cleanly inside viewport bounds
        let (narrow_w, narrow_h) = compute_cell_viewer_dimensions(&long_json, true, 640.0, 480.0);
        assert!(narrow_w <= 640.0 - 64.0);
        assert!(narrow_h <= 480.0 * 0.80 + 1.0);
    }
}
