use crate::{
    i18n::{
        ModalMsg,
        modals::{
            format_cell_viewer_stats, format_cell_viewer_title, format_confirm_empty_feedback,
            format_confirm_high_risk_count, format_confirm_mismatch_feedback,
            format_confirm_prod_description, format_confirm_prod_title,
            format_confirm_unscoped_title, format_invalid_json_error,
        },
    },
    overlays::{ModalShell, clamp_modal_height, clamp_modal_width, guard_overlay_backdrop},
    primitives::{
        OVERLAY_CONFIRM_PRIORITY, OVERLAY_ROOT_PRIORITY, animate_modal_card, tinted_badge,
        window_overlay, zql_icon_button,
    },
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
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render, SharedString,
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
use std::{rc::Rc, sync::Arc};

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

/// Three-state validation result for [`TypedConfirmationModal`]'s text input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypedConfirmInputState {
    /// Required confirmation text is empty / whitespace-only.
    Empty,
    /// User typed non-empty text that does not match the required confirmation string.
    Mismatch,
    /// Input matches (or the prompt requires no typed confirmation text).
    Matched,
}

/// Modal overlay for Production exact-name confirmation, Unscoped UPDATE/DELETE confirmation,
/// and generic typed destructive action confirmations.
pub struct TypedConfirmationModal {
    app_state: Entity<AppState>,
    confirm_input: Entity<InputState>,
    focus_handle: FocusHandle,
    last_prompt_key: String,
    submit_attempted: bool,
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
                    this.submit_attempted = false;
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
            submit_attempted: false,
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

    pub(crate) fn prompt_key(pending: &PendingConfirmation) -> String {
        let base = match &pending.prompt {
            ConfirmationPrompt::Production {
                connection_name,
                action_label,
                detail,
            } => format!(
                "prod:{connection_name}:{action_label}:{}",
                detail.as_deref().unwrap_or("")
            ),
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
        };
        format!("{}|{base}", pending.id)
    }

    fn clear_input_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.last_prompt_key.clear();
        self.submit_attempted = false;
        if !self.confirm_input.read(cx).value().is_empty() {
            self.confirm_input.update(cx, |input, cx| {
                input.set_value("", window, cx);
            });
        }
    }

    fn try_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pending: Option<PendingConfirmation> =
            self.app_state.read(cx).pending_confirmation.clone();
        let Some(pending) = pending else {
            return;
        };
        let raw_text = self.confirm_input.read(cx).value().to_string();
        if evaluate_confirmation_input(&pending.prompt, &raw_text) != TypedConfirmInputState::Matched
        {
            self.submit_attempted = true;
            if Self::required_text(&pending.prompt).is_some() {
                self.confirm_input
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            cx.notify();
            return;
        }
        let typed_text = normalize_confirmation_input(&raw_text);
        self.clear_input_state(window, cx);
        self.app_state.update(cx, |state, cx| {
            if let Some(p) = state.pending_confirmation.take() {
                p.resolve(Some(ConfirmationResult { typed_text }));
            }
            cx.emit(WorkbenchEvent::RestoreFocus);
            cx.notify();
        });
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_input_state(window, cx);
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
            self.clear_input_state(window, cx);
            return div().into_any_element();
        };

        let key = Self::prompt_key(&pending);
        if self.last_prompt_key != key {
            self.last_prompt_key = key;
            self.submit_attempted = false;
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

        let input_state =
            evaluate_confirmation_input(&pending.prompt, self.confirm_input.read(cx).value().as_ref());
        let can_submit = input_state == TypedConfirmInputState::Matched;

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
                            .relative()
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_inset))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .overflow_hidden()
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top_0()
                                    .bottom_0()
                                    .w(px(2.0))
                                    .bg(ThemeTokens::color(tokens.danger)),
                            )
                            .child(
                                div()
                                    .id("unscoped-sql-preview")
                                    .max_h(px(220.0))
                                    .min_h_0()
                                    .pl(px(SPACE_LG + 2.0))
                                    .pr(px(SPACE_LG))
                                    .py(px(SPACE_LG))
                                    .overflow_y_scrollbar()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(SPACE_SM))
                                            .children(statements.into_iter().enumerate().map(
                                                |(i, s)| {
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
                                                        .child(render_high_risk_sql_line(
                                                            &s, &tokens,
                                                        ))
                                                },
                                            )),
                                    ),
                            ),
                    ),
            );
        }

        if let Some(expected) = required_label {
            let show_empty_error =
                input_state == TypedConfirmInputState::Empty && self.submit_attempted;
            let is_mismatch = input_state == TypedConfirmInputState::Mismatch;
            let status_pill = match input_state {
                TypedConfirmInputState::Matched => {
                    tinted_badge(ModalMsg::ConfirmMatchedBadge.get(locale), tokens.success, &tokens)
                }
                TypedConfirmInputState::Mismatch => tinted_badge(
                    ModalMsg::ConfirmMismatchBadge.get(locale),
                    tokens.danger,
                    &tokens,
                ),
                TypedConfirmInputState::Empty if show_empty_error => tinted_badge(
                    ModalMsg::ConfirmPendingBadge.get(locale),
                    tokens.danger,
                    &tokens,
                ),
                TypedConfirmInputState::Empty => div()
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
                    .child(ModalMsg::ConfirmPendingBadge.get(locale)),
            };
            let input_ring_border = match input_state {
                TypedConfirmInputState::Matched => ThemeTokens::color(tokens.success),
                TypedConfirmInputState::Mismatch => ThemeTokens::color(tokens.danger),
                TypedConfirmInputState::Empty if show_empty_error => {
                    ThemeTokens::color(tokens.danger)
                }
                TypedConfirmInputState::Empty => ThemeTokens::color_alpha(tokens.danger, 0.36),
            };
            let input_ring_bg = match input_state {
                TypedConfirmInputState::Matched => ThemeTokens::color_alpha(
                    tokens.success,
                    if tokens.mode.is_dark() { 0.10 } else { 0.05 },
                ),
                TypedConfirmInputState::Mismatch => ThemeTokens::color_alpha(
                    tokens.danger,
                    if tokens.mode.is_dark() { 0.10 } else { 0.05 },
                ),
                TypedConfirmInputState::Empty if show_empty_error => ThemeTokens::color_alpha(
                    tokens.danger,
                    if tokens.mode.is_dark() { 0.10 } else { 0.05 },
                ),
                TypedConfirmInputState::Empty => ThemeTokens::transparent(),
            };
            let has_tinted_bg = can_submit || is_mismatch || show_empty_error;
            let feedback_msg: Option<String> = if is_mismatch {
                Some(format_confirm_mismatch_feedback(&expected, locale))
            } else if show_empty_error {
                Some(format_confirm_empty_feedback(&expected, locale))
            } else {
                None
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
                        Input::new(&self.confirm_input)
                            .focus_bordered(false)
                            .border_color(input_ring_border)
                            .when(has_tinted_bg, |el| el.bg(input_ring_bg)),
                    )
                    .when_some(feedback_msg, |el, msg| {
                        el.child(
                            div()
                                .id("typed-confirm-feedback")
                                .flex()
                                .items_center()
                                .gap(px(SPACE_XS))
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.danger))
                                .child(
                                    Icon::new(IconName::CircleAlert)
                                        .size(px(ICON_SM))
                                        .flex_shrink_0()
                                        .text_color(ThemeTokens::color(tokens.danger)),
                                )
                                .child(div().min_w_0().flex_1().child(msg)),
                        )
                    }),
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

        let view_weak_close = cx.entity().downgrade();
        let on_close = Rc::new(move |window: &mut Window, cx: &mut gpui_kit::App| {
            let _ = view_weak_close.update(cx, |this, cx| this.cancel(window, cx));
        });
        let view_weak_enter = cx.entity().downgrade();
        let extra_key = Rc::new(
            move |ev: &KeyDownEvent, window: &mut Window, cx: &mut gpui_kit::App| {
                if ev.keystroke.key == "enter" {
                    cx.stop_propagation();
                    let _ = view_weak_enter.update(cx, |this, cx| this.try_confirm(window, cx));
                }
            },
        );

        let vp = window.viewport_size();
        let card_w = clamp_modal_width(MODAL_FORM_WIDTH.min(548.0), vp.width.into());
        let card_max_h = clamp_modal_height(vp.height.into(), vp.height.into());

        let backdrop_base = div()
            .id("typed-confirm-backdrop")
            .absolute()
            .inset_0()
            .track_focus(&self.focus_handle)
            .bg(tokens.overlay_scrim())
            .flex()
            .items_center()
            .justify_center()
            .child(animate_modal_card(
                "typed-confirm-anim",
                div()
                    .id("typed-confirm-card")
                    .w(px(card_w))
                    .min_w_0()
                    .max_w_full()
                    .max_h(px(card_max_h))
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
                                zql_icon_button("confirm-close-x", ComponentIconName::Close)
                                    .tooltip(ModalMsg::CancelEscTooltip.get(locale))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel(window, cx)
                                    })),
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
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel(window, cx)
                                    })),
                            )
                            .child(ok_btn),
                    ),
            ));

        let backdrop = guard_overlay_backdrop(
            backdrop_base,
            "typed-confirm-dismiss-guard",
            true,
            Some(on_close),
            Some(extra_key),
            window,
            cx,
        );

        window_overlay(window, OVERLAY_CONFIRM_PRIORITY, backdrop).into_any_element()
    }
}

/// Lightweight request signature avoiding per-frame cloning or byte-comparison of large
/// `CellViewerRequest::raw_text` payloads (up to 16 MiB).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CellViewerRequestSig {
    seq: u64,
    row_num: usize,
    is_null: bool,
    col_label_len: usize,
    raw_text_len: usize,
    raw_text_ptr: usize,
}

impl CellViewerRequestSig {
    fn from_state(seq: u64, req: &CellViewerRequest) -> Self {
        Self {
            seq,
            row_num: req.row_num,
            is_null: req.is_null,
            col_label_len: req.col_label.len(),
            raw_text_len: req.raw_text.len(),
            raw_text_ptr: req.raw_text.as_ptr() as usize,
        }
    }
}

/// Width beyond which `desired_w` is guaranteed to hit `MODAL_WIDE_WIDTH` (`860px`).
const CELL_VIEWER_WIDTH_SATURATION_COLS: usize = 96;
/// Visual-line count beyond which `desired_h` is guaranteed to hit the `720px` modal cap.
const CELL_VIEWER_HEIGHT_SATURATION_LINES: usize = 32;
/// Single-line column count beyond which a single wrapped line saturates both width & height.
const CELL_VIEWER_SINGLE_LINE_WRAP_CAP: usize = 2_880;

fn count_lines_like_str_lines(text: &str) -> usize {
    if text.is_empty() {
        return 1;
    }
    let trimmed = text.strip_suffix('\n').unwrap_or(text);
    trimmed.as_bytes().iter().filter(|&&b| b == b'\n').count() + 1
}

/// Precomputed sizing & telemetry snapshot for [`CellViewerModal`], computed ONCE on open or
/// JSON format so `Render::render` stays O(1) with zero cloning or rescanning of multi-MiB cells.
#[derive(Clone, Debug)]
pub(crate) struct CellViewerTextMetrics {
    pub(crate) raw_lines: usize,
    pub(crate) max_line_cols: usize,
    sampled_line_cols: Vec<usize>,
    wrap_height_saturated: bool,
}

impl CellViewerTextMetrics {
    pub(crate) fn from_text(text: &str) -> Self {
        let raw_lines = count_lines_like_str_lines(text);
        let mut max_line_cols = 0usize;
        let mut sampled_line_cols = Vec::with_capacity(CELL_VIEWER_HEIGHT_SATURATION_LINES);
        let mut wrap_height_saturated = raw_lines >= CELL_VIEWER_HEIGHT_SATURATION_LINES;

        for (line_idx, line) in text.lines().enumerate() {
            let need_sample = line_idx < CELL_VIEWER_HEIGHT_SATURATION_LINES;
            let need_width = max_line_cols < CELL_VIEWER_WIDTH_SATURATION_COLS;
            if !need_sample && !need_width {
                break;
            }
            let cap = if need_sample {
                CELL_VIEWER_SINGLE_LINE_WRAP_CAP
            } else {
                CELL_VIEWER_WIDTH_SATURATION_COLS
            };
            let cols = if line.is_ascii() {
                line.len().min(cap)
            } else {
                let mut acc = 0usize;
                for ch in line.chars() {
                    acc += if ch.is_ascii() { 1 } else { 2 };
                    if acc >= cap {
                        acc = cap;
                        break;
                    }
                }
                acc
            };
            if cols > max_line_cols {
                max_line_cols = cols;
            }
            if need_sample {
                sampled_line_cols.push(cols);
                if cols >= CELL_VIEWER_SINGLE_LINE_WRAP_CAP {
                    wrap_height_saturated = true;
                }
            }
        }

        Self {
            raw_lines,
            max_line_cols,
            sampled_line_cols,
            wrap_height_saturated,
        }
    }

    pub(crate) fn compute_dimensions(
        &self,
        soft_wrap: bool,
        viewport_w: f32,
        viewport_h: f32,
    ) -> (f32, f32) {
        let max_w = (viewport_w - 64.0).clamp(360.0, MODAL_WIDE_WIDTH);
        let min_w = 480.0_f32.min(max_w);
        let desired_w = (self.max_line_cols as f32 * 8.6 + 132.0).clamp(min_w, max_w);
        let chars_per_row = (((desired_w - 110.0) / 8.4).floor() as usize).max(28);
        let visual_lines: usize = if soft_wrap {
            if self.wrap_height_saturated {
                CELL_VIEWER_HEIGHT_SATURATION_LINES
            } else {
                self.sampled_line_cols
                    .iter()
                    .map(|&cols| cols.div_ceil(chars_per_row).max(1))
                    .sum::<usize>()
                    .max(1)
            }
        } else {
            self.raw_lines
        };
        let chrome_h = 136.0; // header + padding + footer
        let max_h = (viewport_h * 0.80).clamp(240.0, 720.0);
        let min_h = 220.0_f32.min(max_h);
        let desired_h = (visual_lines as f32 * 22.0 + chrome_h + 24.0).clamp(min_h, max_h);
        (desired_w, desired_h)
    }
}

pub(crate) struct CellViewerCachedContent {
    pub(crate) row_num: usize,
    pub(crate) col_label: SharedString,
    pub(crate) raw_text: Arc<String>,
    pub(crate) displayed_text: Arc<String>,
    pub(crate) is_json: bool,
    pub(crate) raw_char_count: usize,
    pub(crate) metrics: CellViewerTextMetrics,
    cached_dims: Option<(i32, i32, bool, f32, f32)>,
}

impl CellViewerCachedContent {
    pub(crate) fn from_request(req: &CellViewerRequest) -> Self {
        let trimmed = req.raw_text.trim();
        let is_json = !req.is_null
            && ((trimmed.starts_with('{') && trimmed.ends_with('}'))
                || (trimmed.starts_with('[') && trimmed.ends_with(']')));
        let raw_char_count = if req.raw_text.is_ascii() {
            req.raw_text.len()
        } else {
            req.raw_text.chars().count()
        };
        let raw_text = Arc::new(req.raw_text.clone());
        let displayed_text = if is_json {
            serde_json::from_str::<serde_json::Value>(trimmed)
                .and_then(|v| serde_json::to_string_pretty(&v))
                .map(Arc::new)
                .unwrap_or_else(|_| Arc::clone(&raw_text))
        } else {
            Arc::clone(&raw_text)
        };
        let metrics = CellViewerTextMetrics::from_text(displayed_text.as_str());
        Self {
            row_num: req.row_num,
            col_label: SharedString::from(req.col_label.clone()),
            raw_text,
            displayed_text,
            is_json,
            raw_char_count,
            metrics,
            cached_dims: None,
        }
    }

    pub(crate) fn update_displayed_text(&mut self, next: String, is_json: bool) {
        self.metrics = CellViewerTextMetrics::from_text(&next);
        self.displayed_text = Arc::new(next);
        self.is_json = is_json;
        self.cached_dims = None;
    }

    pub(crate) fn dimensions(&mut self, soft_wrap: bool, vp_w: f32, vp_h: f32) -> (f32, f32) {
        let key_w = vp_w.round() as i32;
        let key_h = vp_h.round() as i32;
        if let Some((cw, ch, cwrap, w, h)) = self.cached_dims
            && cw == key_w
            && ch == key_h
            && cwrap == soft_wrap
        {
            return (w, h);
        }
        let (w, h) = self.metrics.compute_dimensions(soft_wrap, vp_w, vp_h);
        self.cached_dims = Some((key_w, key_h, soft_wrap, w, h));
        (w, h)
    }
}

/// Top-level dynamic cell full-content / JSON viewer modal mounted at the workbench root
/// (never clipped by split result panes; dynamically sizes to content and viewport).
pub struct CellViewerModal {
    app_state: Entity<AppState>,
    focus_handle: FocusHandle,
    synced_sig: Option<CellViewerRequestSig>,
    cached: Option<CellViewerCachedContent>,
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
            synced_sig: None,
            cached: None,
            editor: None,
            soft_wrap: true,
            json_error: None,
            _subscriptions: vec![obs],
        }
    }

    fn clear_cache(&mut self) {
        self.synced_sig = None;
        self.cached = None;
        self.editor = None;
        self.json_error = None;
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.clear_cache();
        self.app_state.update(cx, |s, cx| s.close_cell_viewer(cx));
    }

    fn sync_from_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next_sig = {
            let st = self.app_state.read(cx);
            st.cell_viewer
                .as_ref()
                .map(|r| CellViewerRequestSig::from_state(st.cell_viewer_seq(), r))
        };
        if self.synced_sig == next_sig {
            return;
        }
        self.synced_sig = next_sig;
        self.json_error = None;
        let cached_opt = {
            let st = self.app_state.read(cx);
            st.cell_viewer
                .as_ref()
                .map(CellViewerCachedContent::from_request)
        };
        if let Some(cached) = cached_opt {
            let lang = if cached.is_json { "json" } else { "text" };
            let wrap = self.soft_wrap;
            let initial_value = (*cached.displayed_text).clone();
            let editor = cx.new(|cx| {
                EditorState::new(window, cx)
                    .language(lang)
                    .line_number(true)
                    .soft_wrap(wrap)
                    .default_value(initial_value)
            });
            self.cached = Some(cached);
            self.editor = Some(editor);
            window.focus(&self.focus_handle, cx);
        } else {
            self.cached = None;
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
    CellViewerTextMetrics::from_text(text).compute_dimensions(soft_wrap, viewport_w, viewport_h)
}

impl Render for CellViewerModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale())
        };
        self.sync_from_state(window, cx);
        let Some(editor) = self.editor.clone() else {
            return div().into_any_element();
        };
        let vp = window.viewport_size();
        let soft_wrap = self.soft_wrap;
        let (card_w, card_h, col_label, row_num, line_count, char_count, raw_copy, disp_copy) = {
            let Some(cached) = self.cached.as_mut() else {
                return div().into_any_element();
            };
            let (w, h) = cached.dimensions(soft_wrap, vp.width.into(), vp.height.into());
            (
                w,
                h,
                cached.col_label.clone(),
                cached.row_num,
                cached.metrics.raw_lines,
                cached.raw_char_count,
                Arc::clone(&cached.raw_text),
                Arc::clone(&cached.displayed_text),
            )
        };
        let json_err = self.json_error.clone();

        let view_weak = cx.entity().downgrade();
        let on_close = Rc::new(move |_window: &mut Window, cx: &mut gpui_kit::App| {
            let _ = view_weak.update(cx, |this, cx| this.close(cx));
        });

        let wrap_btn = Button::new("res-cv-toggle-wrap")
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
                if let Some(ref mut cached) = this.cached {
                    cached.cached_dims = None;
                    let lang = if cached.is_json { "json" } else { "text" };
                    let cur = (*cached.displayed_text).clone();
                    this.editor = Some(cx.new(|cx| {
                        EditorState::new(window, cx)
                            .language(lang)
                            .line_number(true)
                            .soft_wrap(wrap)
                            .default_value(cur)
                    }));
                }
                cx.notify();
            }));

        let fmt_btn = Button::new("res-cv-fmt-json")
            .ghost()
            .small()
            .icon(IconName::Sparkles)
            .label(ModalMsg::CellFormatJsonButton.get(locale))
            .on_click(cx.listener(|this, _, window, cx| {
                let loc = this.app_state.read(cx).locale();
                if let (Some(cached), Some(ed)) = (this.cached.as_mut(), this.editor.clone()) {
                    match serde_json::from_str::<serde_json::Value>(cached.displayed_text.as_str())
                        .and_then(|val| serde_json::to_string_pretty(&val))
                    {
                        Ok(pretty) => {
                            this.json_error = None;
                            cached.update_displayed_text(pretty.clone(), true);
                            ed.update(cx, |st, cx| {
                                st.set_value(pretty, window, cx);
                            });
                        }
                        Err(e) => {
                            this.json_error = Some(format_invalid_json_error(&e.to_string(), loc));
                        }
                    }
                    cx.notify();
                }
            }));

        let editor_body = div()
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
                            .with_line_number_color(ThemeTokens::color(tokens.text_disabled))
                            .with_active_line_number_color(ThemeTokens::color(
                                tokens.text_secondary,
                            )),
                    ),
            );

        let footer_right = div()
            .flex()
            .items_center()
            .gap(px(SPACE_MD))
            .child(
                Button::new("res-cv-copy-raw")
                    .ghost()
                    .icon(IconName::Copy)
                    .label(ModalMsg::CellCopyRawButton.get(locale))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string((*raw_copy).clone()));
                    }),
            )
            .child(
                Button::new("res-cv-copy-formatted")
                    .primary()
                    .icon(IconName::Copy)
                    .label(ModalMsg::CellCopyFormattedButton.get(locale))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string((*disp_copy).clone()));
                    }),
            )
            .into_any_element();

        let mut shell = ModalShell::new(
            "res-cell-viewer",
            IconName::Braces,
            format_cell_viewer_title(col_label.as_ref(), row_num, locale),
        )
        .locale(locale)
        .priority(OVERLAY_ROOT_PRIORITY)
        .width(card_w)
        .height(card_h)
        .header_badge(tinted_badge(
            format_cell_viewer_stats(line_count, char_count, locale),
            tokens.text_secondary,
            &tokens,
        ))
        .header_trailing(wrap_btn)
        .header_trailing(fmt_btn)
        .focus_handle(self.focus_handle.clone())
        .body(editor_body)
        .footer(None, Some(footer_right))
        .on_close(on_close);

        if let Some(err) = json_err {
            shell = shell.banner(
                div()
                    .flex_shrink_0()
                    .px(px(SPACE_XL))
                    .py(px(SPACE_SM))
                    .bg(ThemeTokens::color_alpha(tokens.danger, 0.08))
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.danger))
                    .child(err),
            );
        }

        shell.render(window, &tokens).into_any_element()
    }
}

/// Normalize typed confirmation text consistently with `can_confirm`.
pub fn normalize_confirmation_input(raw: &str) -> String {
    raw.trim().to_string()
}

/// Evaluate `raw` into three explicit validation states (`Empty`, `Mismatch`, `Matched`).
pub fn evaluate_confirmation_input(
    prompt: &ConfirmationPrompt,
    raw: &str,
) -> TypedConfirmInputState {
    match TypedConfirmationModal::required_text(prompt) {
        None => TypedConfirmInputState::Matched,
        Some(expected) => {
            let normalized = normalize_confirmation_input(raw);
            if normalized.is_empty() {
                TypedConfirmInputState::Empty
            } else if normalized == expected.trim() {
                TypedConfirmInputState::Matched
            } else {
                TypedConfirmInputState::Mismatch
            }
        }
    }
}

/// Check whether `raw` satisfies `prompt`'s required confirmation string.
pub fn confirmation_input_matches(prompt: &ConfirmationPrompt, raw: &str) -> bool {
    evaluate_confirmation_input(prompt, raw) == TypedConfirmInputState::Matched
}

#[cfg(test)]
impl TypedConfirmationModal {
    pub(crate) fn confirm_input_value_for_test(&self, cx: &gpui_kit::App) -> String {
        self.confirm_input.read(cx).value().to_string()
    }

    pub(crate) fn confirm_input_for_test(&self) -> Entity<InputState> {
        self.confirm_input.clone()
    }

    pub(crate) fn submit_attempted_for_test(&self) -> bool {
        self.submit_attempted
    }

    pub(crate) fn trigger_confirm_for_test(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.try_confirm(window, cx);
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
