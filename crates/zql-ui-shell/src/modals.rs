use crate::{
    i18n::{
        ModalMsg,
        modals::{
            format_cell_viewer_stats, format_cell_viewer_title, format_confirm_high_risk_count,
            format_confirm_prod_description, format_confirm_prod_title,
            format_confirm_unscoped_title, format_invalid_json_error,
        },
    },
    overlays::{ModalShell, guard_overlay_backdrop},
    primitives::{
        OVERLAY_CONFIRM_PRIORITY, OVERLAY_ROOT_PRIORITY, animate_modal_card, tinted_badge,
        window_overlay, zql_icon_button,
    },
    state::{
        AppState, CellViewerRequest, ConfirmationPrompt, ConfirmationResult, PendingConfirmation,
        WorkbenchEvent,
    },
    theme::{
        BADGE_HEIGHT, FONT_LG, FONT_MD, FONT_SM, FONT_XS, ICON_MD, MODAL_FORM_WIDTH,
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
use std::rc::Rc;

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
                        Input::new(&self.confirm_input)
                            .focus_bordered(false)
                            .border_color(input_ring_border)
                            .when(can_submit, |el| el.bg(input_ring_bg)),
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

        let view_weak_close = cx.entity().downgrade();
        let on_close = Rc::new(move |_window: &mut Window, cx: &mut gpui_kit::App| {
            let _ = view_weak_close.update(cx, |this, cx| this.cancel(cx));
        });
        let view_weak_enter = cx.entity().downgrade();
        let extra_key = Rc::new(
            move |ev: &KeyDownEvent, window: &mut Window, cx: &mut gpui_kit::App| {
                if allow_enter_confirm && ev.keystroke.key == "enter" {
                    cx.stop_propagation();
                    let _ = view_weak_enter.update(cx, |this, cx| this.try_confirm(window, cx));
                }
            },
        );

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
                                zql_icon_button("confirm-close-x", ComponentIconName::Close)
                                    .tooltip(ModalMsg::CancelEscTooltip.get(locale))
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

/// 缓存单元格查看器尺寸与统计结果，避免打开状态下每帧重复物化整篇 Rope 与双扫全字符。
#[derive(Clone, Copy, Debug, PartialEq)]
struct CellViewerMetricsCache {
    text_rev: u64,
    soft_wrap: bool,
    vp_w_px: i32,
    vp_h_px: i32,
    card_w: f32,
    card_h: f32,
    char_count: usize,
    line_count: usize,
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
    text_rev: u64,
    cached_metrics: Option<CellViewerMetricsCache>,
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
            text_rev: 0,
            cached_metrics: None,
            _subscriptions: vec![obs],
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.active_req = None;
        self.editor = None;
        self.json_error = None;
        self.cached_metrics = None;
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
        self.text_rev = self.text_rev.wrapping_add(1);
        self.cached_metrics = None;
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
        let Some(editor) = self.editor.clone() else {
            return div().into_any_element();
        };
        let (col_label, row_num) = match self.active_req.as_ref() {
            Some(r) => (r.col_label.clone(), r.row_num),
            None => return div().into_any_element(),
        };

        let vp = window.viewport_size();
        let vp_w: f32 = vp.width.into();
        let vp_h: f32 = vp.height.into();
        let vp_w_px = vp_w.round() as i32;
        let vp_h_px = vp_h.round() as i32;
        let metrics = match self.cached_metrics {
            Some(c)
                if c.text_rev == self.text_rev
                    && c.soft_wrap == self.soft_wrap
                    && c.vp_w_px == vp_w_px
                    && c.vp_h_px == vp_h_px =>
            {
                c
            }
            _ => {
                let displayed_text = editor.read(cx).value().to_string();
                let (card_w, card_h) = compute_cell_viewer_dimensions(
                    &displayed_text,
                    self.soft_wrap,
                    vp_w,
                    vp_h,
                );
                let char_count = self
                    .active_req
                    .as_ref()
                    .map(|r| r.raw_text.chars().count())
                    .unwrap_or(0);
                let line_count = displayed_text.lines().count().max(1);
                let computed = CellViewerMetricsCache {
                    text_rev: self.text_rev,
                    soft_wrap: self.soft_wrap,
                    vp_w_px,
                    vp_h_px,
                    card_w,
                    card_h,
                    char_count,
                    line_count,
                };
                self.cached_metrics = Some(computed);
                computed
            }
        };
        let card_w = metrics.card_w;
        let card_h = metrics.card_h;
        let char_count = metrics.char_count;
        let line_count = metrics.line_count;
        let editor_copy = editor.clone();
        let json_err = self.json_error.clone();
        let soft_wrap = self.soft_wrap;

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
                if let Some(ref ed) = this.editor {
                    let cur = ed.read(cx).value().to_string();
                    let lang = if cur.trim().starts_with('{') || cur.trim().starts_with('[') {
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
                this.cached_metrics = None;
                cx.notify();
            }));

        let fmt_btn = Button::new("res-cv-fmt-json")
            .ghost()
            .small()
            .icon(IconName::Sparkles)
            .label(ModalMsg::CellFormatJsonButton.get(locale))
            .on_click(cx.listener(|this, _, window, cx| {
                let loc = this.app_state.read(cx).locale();
                if let Some(ref ed) = this.editor {
                    let raw = ed.read(cx).value().to_string();
                    match serde_json::from_str::<serde_json::Value>(&raw)
                        .and_then(|val| serde_json::to_string_pretty(&val))
                    {
                        Ok(pretty) => {
                            this.json_error = None;
                            this.text_rev = this.text_rev.wrapping_add(1);
                            this.cached_metrics = None;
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
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(ref req) = this.active_req {
                            cx.write_to_clipboard(ClipboardItem::new_string(req.raw_text.clone()));
                        }
                    })),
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
            )
            .into_any_element();

        let mut shell = ModalShell::new(
            "res-cell-viewer",
            IconName::Braces,
            format_cell_viewer_title(&col_label, row_num, locale),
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
