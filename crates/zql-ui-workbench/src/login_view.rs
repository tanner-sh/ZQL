//! Winc 极简风格 Web 认证登录门控视图（`LoginGateView`）。
//!
//! 设计约束：
//! - 严格复用 `zql-ui-shell::ThemeTokens`、`CONTROL_MD = 32px`、`FONT_MD = 14px` 与双轨下拉；
//! - 在 `app_bg` 画布居中呈现 `380px` 宽 `10px` 圆角 `surface` 软卡 + `1px` 发丝边框与 `panel_shadow()`；
//! - 支持用户名/掩码密码回车直提、提交中禁用重入、401 错密与 429 限流内联提示、会话过期提示；
//! - 右上角提供未登录态即时生效的浅/深主题切换与三语切换；
//! - 登录成功后立刻清空内存密码输入框并调用 `client.auth().whoami()` + `app_state.apply_whoami`。

use crate::i18n::{WorkbenchMsg, login_language_endonym};
use gpui_kit::{
    Anchor, App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use zql_core::i18n::{LanguagePreference, Locale};
use zql_core::{ErrorCode, WhoAmI};
use zql_ui_shell::{
    AppState, CONTROL_MD, DropdownOption, DropdownSelect, FONT_MD, FONT_SM, FONT_XL, ICON_SM,
    SPACE_2XL, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS, ThemeTokens, WorkbenchEvent, inline_spinner,
    zql_brand_emblem, zql_icon_button,
};

const LOGIN_CARD_WIDTH: f32 = 380.0;

pub struct LoginGateView {
    app_state: Entity<AppState>,
    focus_handle: FocusHandle,
    username_input: Entity<InputState>,
    password_input: Entity<InputState>,
    submitting: bool,
    error_message: Option<String>,
    session_notice: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for LoginGateView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl LoginGateView {
    pub fn new(
        app_state: Entity<AppState>,
        session_notice: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_locale = app_state.read(cx).locale();
        let focus_handle = cx.focus_handle();
        let username_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(WorkbenchMsg::LoginUsernamePlaceholder.get(initial_locale))
        });
        let password_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(WorkbenchMsg::LoginPasswordPlaceholder.get(initial_locale))
                .masked(true)
        });

        let user_sub = cx.subscribe_in(
            &username_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => {
                    let has_pwd = !this.password_input.read(cx).value().is_empty();
                    if has_pwd {
                        this.submit(window, cx);
                    } else {
                        this.password_input.update(cx, |i, cx| i.focus(window, cx));
                    }
                }
                InputEvent::Change if this.error_message.is_some() => {
                    this.error_message = None;
                    cx.notify();
                }
                _ => {}
            },
        );
        let pass_sub = cx.subscribe_in(
            &password_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => {
                    this.submit(window, cx);
                }
                InputEvent::Change if this.error_message.is_some() => {
                    this.error_message = None;
                    cx.notify();
                }
                _ => {}
            },
        );
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    this.username_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            WorkbenchMsg::LoginUsernamePlaceholder.get(*locale),
                            window,
                            cx,
                        );
                    });
                    this.password_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            WorkbenchMsg::LoginPasswordPlaceholder.get(*locale),
                            window,
                            cx,
                        );
                    });
                    cx.notify();
                }
            },
        );
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());

        // Focus username input immediately so keyboard-first login works right away.
        username_input.update(cx, |i, cx| i.focus(window, cx));

        Self {
            app_state,
            focus_handle,
            username_input,
            password_input,
            submitting: false,
            error_message: None,
            session_notice,
            _subscriptions: vec![user_sub, pass_sub, lang_sub, app_obs],
        }
    }

    pub fn set_session_notice(&mut self, notice: Option<String>, cx: &mut Context<Self>) {
        if self.session_notice != notice {
            self.session_notice = notice;
            cx.notify();
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.submitting {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let username = self.username_input.read(cx).value().trim().to_string();
        let password = self.password_input.read(cx).value().to_string();
        if username.is_empty() || password.is_empty() {
            self.error_message = Some(WorkbenchMsg::LoginEmptyCredentials.get(locale).to_string());
            cx.notify();
            return;
        }

        self.submitting = true;
        self.error_message = None;
        self.session_notice = None;
        cx.notify();

        let client = self.app_state.read(cx).client().clone();
        let app_state = self.app_state.clone();
        let password_input = self.password_input.clone();

        cx.spawn_in(window, async move |this, cx| {
            let login_res = client.auth().login(username, password).await;
            match login_res {
                Ok(login) => {
                    let whoami = match client.auth().whoami().await {
                        Ok(w) => w,
                        Err(_) => WhoAmI {
                            authenticated: login.authenticated,
                            auth_type: "session".into(),
                            username: Some(login.username),
                            display_name: Some(login.display_name),
                            role: Some(login.role),
                            token_id: None,
                            token_name: None,
                            connection_scope: None,
                            allowed_connection_ids: None,
                        },
                    };
                    let _ = this.update_in(cx, |this, window, cx| {
                        // Clear plaintext password from UI state immediately after sign-in.
                        password_input.update(cx, |i, cx| {
                            i.set_value("", window, cx);
                            i.set_masked(true, window, cx);
                        });
                        this.submitting = false;
                        this.error_message = None;
                        this.session_notice = None;
                        app_state.update(cx, |s, cx| s.apply_whoami(whoami, cx));
                        cx.notify();
                    });
                }
                Err(err) => {
                    let _ = this.update(cx, |this, cx| {
                        let cur_locale = app_state.read(cx).locale();
                        this.submitting = false;
                        this.error_message = Some(format_login_error(&err, cur_locale));
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }
}

pub(crate) fn format_login_error(err: &zql_core::ZqlError, locale: Locale) -> String {
    if err.status == 429 {
        return WorkbenchMsg::LoginRateLimited.get(locale).to_string();
    }
    if err.status == 401 || err.code == ErrorCode::AuthRequired {
        return WorkbenchMsg::LoginInvalidCredentials.get(locale).to_string();
    }
    if err.message.trim().is_empty() {
        WorkbenchMsg::LoginInvalidCredentials.get(locale).to_string()
    } else {
        err.message.clone()
    }
}

impl Render for LoginGateView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale, is_dark) = {
            let s = self.app_state.read(cx);
            (s.tokens(), s.locale(), s.theme_mode.is_dark())
        };

        let app_state_for_lang = self.app_state.clone();
        let lang_options: Vec<DropdownOption> = [
            (Locale::ZhCn, LanguagePreference::ZhCn),
            (Locale::ZhTw, LanguagePreference::ZhTw),
            (Locale::En, LanguagePreference::En),
        ]
        .into_iter()
        .map(|(loc, pref)| {
            let state = app_state_for_lang.clone();
            DropdownOption::new(loc.code(), login_language_endonym(loc))
                .selected(locale == loc)
                .on_select(move |_, cx| {
                    state.update(cx, |s, cx| s.set_language_preference(pref, cx));
                })
        })
        .collect();

        let top_controls = div()
            .w_full()
            .px(px(SPACE_LG))
            .pt(px(SPACE_MD))
            .flex()
            .items_center()
            .justify_end()
            .gap(px(SPACE_SM))
            .flex_shrink_0()
            .child(
                DropdownSelect::new("login-lang-select")
                    .sm()
                    .anchor(Anchor::TopRight)
                    .tooltip(WorkbenchMsg::LoginLanguageTooltip.get(locale))
                    .items(lang_options),
            )
            .child(
                zql_icon_button(
                    "login-theme-toggle",
                    if is_dark {
                        IconName::Sun
                    } else {
                        IconName::Moon
                    },
                )
                .tooltip(if is_dark {
                    WorkbenchMsg::LoginSwitchToLight.get(locale)
                } else {
                    WorkbenchMsg::LoginSwitchToDark.get(locale)
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.app_state.update(cx, |s, cx| s.toggle_theme(cx));
                })),
            );

        let banner_text = self
            .error_message
            .as_ref()
            .map(|msg| (msg.clone(), true))
            .or_else(|| self.session_notice.as_ref().map(|msg| (msg.clone(), false)));

        let banner = banner_text.map(|(msg, is_err)| {
            let accent = if is_err {
                tokens.danger
            } else {
                tokens.warning
            };
            let (fg, bg, border) = tokens.badge_tint(accent);
            div()
                .w_full()
                .px(px(SPACE_MD))
                .py(px(SPACE_SM))
                .rounded(ThemeTokens::radius_md())
                .bg(bg)
                .border_1()
                .border_color(border)
                .flex()
                .items_start()
                .gap(px(SPACE_SM))
                .child(
                    Icon::new(if is_err {
                        IconName::CircleAlert
                    } else {
                        IconName::Info
                    })
                    .size(px(ICON_SM))
                    .mt(px(2.0))
                    .flex_shrink_0()
                    .text_color(fg),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(FONT_SM))
                        .text_color(fg)
                        .child(msg),
                )
        });

        let submit_label = if self.submitting {
            WorkbenchMsg::LoginSubmittingButton.get(locale)
        } else {
            WorkbenchMsg::LoginSubmitButton.get(locale)
        };

        let card = div()
            .id("zql-login-card")
            .w(px(LOGIN_CARD_WIDTH))
            .p(px(SPACE_2XL))
            .rounded(ThemeTokens::radius_panel())
            .bg(ThemeTokens::color(tokens.surface))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border))
            .shadow(tokens.panel_shadow())
            .flex()
            .flex_col()
            .gap(px(SPACE_LG))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .child(
                        div()
                            .size(px(56.0))
                            .rounded(px(12.0))
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(zql_brand_emblem(38.0, &tokens)),
                    )
                    .child(
                        div()
                            .text_size(px(FONT_XL))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child("ZQL"),
                    )
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .text_center()
                            .child(WorkbenchMsg::LoginSubtitle.get(locale)),
                    ),
            )
            .children(banner)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_MD))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_XS))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(WorkbenchMsg::LoginUsernameLabel.get(locale)),
                            )
                            .child(
                                Input::new(&self.username_input)
                                    .cleanable(true)
                                    .disabled(self.submitting),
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
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(WorkbenchMsg::LoginPasswordLabel.get(locale)),
                            )
                            .child(
                                Input::new(&self.password_input)
                                    .mask_toggle()
                                    .disabled(self.submitting),
                            ),
                    ),
            )
            .child(
                Button::new("login-submit")
                    .primary()
                    .w_full()
                    .h(px(CONTROL_MD))
                    .disabled(self.submitting)
                    .when(self.submitting, |b| {
                        b.child(div().mr(px(SPACE_XS)).child(inline_spinner(tokens.primary_foreground())))
                    })
                    .label(submit_label)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.submit(window, cx);
                    })),
            );

        div()
            .id("zql-login-gate")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(ThemeTokens::color(tokens.app_bg))
            .text_color(ThemeTokens::color(tokens.text))
            .text_size(px(FONT_MD))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(top_controls)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .p(px(SPACE_2XL))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(card),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::ZqlError;
    use zql_core::i18n::contains_cjk;

    #[test]
    fn login_error_mapper_handles_401_429_and_custom_messages_trilingually() {
        let e401 = ZqlError::new(401, ErrorCode::AuthRequired, "bad password");
        let e429 = ZqlError::new(429, ErrorCode::BadRequest, "too many attempts");
        let e500 = ZqlError::internal("upstream offline");

        for &loc in Locale::ALL {
            let m401 = format_login_error(&e401, loc);
            let m429 = format_login_error(&e429, loc);
            let m500 = format_login_error(&e500, loc);
            assert!(!m401.is_empty());
            assert!(!m429.is_empty());
            assert_eq!(m500, "upstream offline");
            if loc == Locale::En {
                assert!(!contains_cjk(&m401));
                assert!(!contains_cjk(&m429));
            }
        }
    }

    #[cfg(not(target_family = "wasm"))]
    #[gpui_kit::test]
    fn login_gate_and_workbench_auth_lifecycle_render_and_switch_cleanly(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::{NoopHostHooks, WorkbenchRootView};
        use gpui_kit::{VisualTestContext, component::Root, size};
        use std::sync::Arc;
        use zql_client::{
            AdminApi, AuthApi, ClientFuture, ConnectionsApi, EventStreamApi, MetadataApi, OpsApi,
            PreferencesApi, SqlApi, SystemApi, TableDataApi, WorkbenchClient, box_client_future,
        };
        use zql_core::{AuthMode, AuthStatus, LoginResult, ServerMode, ZqlResult};
        use zql_ui_shell::{NoopPlatformBridge, NoopWorkbenchClient};

        struct StubLocalAuthApi;
        impl AuthApi for StubLocalAuthApi {
            fn status(&self) -> ClientFuture<'_, ZqlResult<AuthStatus>> {
                box_client_future(async {
                    Ok(AuthStatus {
                        mode: ServerMode::Web,
                        auth_mode: AuthMode::Local,
                        enabled: true,
                        authenticated: false,
                        auth_type: "session".into(),
                        username: None,
                        display_name: None,
                        role: None,
                        provider: "local".into(),
                        password_login: true,
                        login_url: None,
                        csrf_token: None,
                        csrf_header_name: None,
                        redirect_loopback_host: false,
                    })
                })
            }

            fn whoami(&self) -> ClientFuture<'_, ZqlResult<WhoAmI>> {
                box_client_future(async {
                    Ok(WhoAmI {
                        authenticated: false,
                        auth_type: "session".into(),
                        username: None,
                        display_name: None,
                        role: None,
                        token_id: None,
                        token_name: None,
                        connection_scope: None,
                        allowed_connection_ids: None,
                    })
                })
            }

            fn login(
                &self,
                username: String,
                _password: String,
            ) -> ClientFuture<'_, ZqlResult<LoginResult>> {
                box_client_future(async move {
                    Ok(LoginResult {
                        authenticated: true,
                        username: username.clone(),
                        display_name: username,
                        role: "ADMIN".into(),
                        csrf_token: "test-csrf".into(),
                    })
                })
            }

            fn logout(&self) -> ClientFuture<'_, ZqlResult<()>> {
                box_client_future(async { Ok(()) })
            }
        }

        struct StubWebAuthClient {
            auth: StubLocalAuthApi,
            inner: NoopWorkbenchClient,
        }
        impl WorkbenchClient for StubWebAuthClient {
            fn auth(&self) -> &dyn AuthApi {
                &self.auth
            }
            fn system(&self) -> &dyn SystemApi {
                self.inner.system()
            }
            fn connections(&self) -> &dyn ConnectionsApi {
                self.inner.connections()
            }
            fn metadata(&self) -> &dyn MetadataApi {
                self.inner.metadata()
            }
            fn sql(&self) -> &dyn SqlApi {
                self.inner.sql()
            }
            fn table_data(&self) -> &dyn TableDataApi {
                self.inner.table_data()
            }
            fn ops(&self) -> &dyn OpsApi {
                self.inner.ops()
            }
            fn admin(&self) -> &dyn AdminApi {
                self.inner.admin()
            }
            fn preferences(&self) -> &dyn PreferencesApi {
                self.inner.preferences()
            }
            fn events(&self) -> &dyn EventStreamApi {
                self.inner.events()
            }
        }

        cx.update(gpui_kit::init);
        cx.update(zql_ui_shell::register_keybindings);

        let mut root_slot = None;
        let mut state_slot = None;
        let window = cx.open_window(size(px(1280.), px(800.)), |window, cx| {
            let client: Arc<dyn WorkbenchClient> = Arc::new(StubWebAuthClient {
                auth: StubLocalAuthApi,
                inner: NoopWorkbenchClient,
            });
            let platform = Arc::new(NoopPlatformBridge::web(AuthMode::Local));
            let state = cx.new(|_| {
                AppState::new_with_prefs_status(client, platform, None, false, false)
            });
            let root = cx.new(|cx| {
                WorkbenchRootView::new(state.clone(), Arc::new(NoopHostHooks), window, cx)
            });
            root_slot = Some(root.clone());
            state_slot = Some(state);
            Root::new(root, window, cx)
        });
        let root = root_slot.unwrap();
        let state = state_slot.unwrap();
        let mut visual_cx = VisualTestContext::from_window(window.into(), cx);
        visual_cx.run_until_parked();

        // 1. In Web Local auth mode with unauthenticated status, login gate is active and renders cleanly.
        visual_cx.update(|window, cx| {
            assert!(
                root.read(cx).is_login_gate_active(cx),
                "Web AuthMode::Local must keep login gate active before authentication"
            );
            // Switch theme & languages before login
            state.update(cx, |s, cx| s.toggle_theme(cx));
            for pref in [
                LanguagePreference::En,
                LanguagePreference::ZhTw,
                LanguagePreference::ZhCn,
            ] {
                state.update(cx, |s, cx| s.set_language_preference(pref, cx));
                window.refresh();
            }
        });
        visual_cx.run_until_parked();

        // 2. Simulate successful authentication -> transitions into authenticated workbench + status bar user capsule.
        visual_cx.update(|window, cx| {
            state.update(cx, |s, cx| {
                s.apply_whoami(
                    WhoAmI {
                        authenticated: true,
                        auth_type: "session".into(),
                        username: Some("admin".into()),
                        display_name: Some("Admin User".into()),
                        role: Some("ADMIN".into()),
                        token_id: None,
                        token_name: None,
                        connection_scope: None,
                        allowed_connection_ids: None,
                    },
                    cx,
                );
            });
            window.refresh();
        });
        visual_cx.run_until_parked();

        visual_cx.update(|window, cx| {
            assert!(
                !root.read(cx).is_login_gate_active(cx),
                "authenticated WhoAmI must exit login gate into workbench"
            );
            // 3. Logout / 401 session reset -> returns cleanly to login gate and clears session state.
            state.update(cx, |s, cx| s.reset_session_for_logout(cx));
            window.refresh();
        });
        visual_cx.run_until_parked();

        visual_cx.update(|window, cx| {
            assert!(
                root.read(cx).is_login_gate_active(cx),
                "reset_session_for_logout must return to login gate"
            );
            assert!(state.read(cx).connections.is_empty());
            assert!(state.read(cx).tabs.is_empty());
            window.remove_window();
        });
        visual_cx.run_until_parked();
    }

    #[cfg(not(target_family = "wasm"))]
    #[gpui_kit::test]
    fn global_auth_expired_hook_and_logout_rollback_manual_tx_cleanly(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::{NoopHostHooks, WorkbenchRootView};
        use gpui_kit::{VisualTestContext, component::Root, size};
        use std::sync::{Arc, Mutex};
        use zql_client::api::AuthExpiredListener;
        use zql_client::{
            AdminApi, AuthApi, ClientFuture, ConnectionsApi, EventStreamApi, MetadataApi, OpsApi,
            PreferencesApi, SqlApi, SystemApi, TableDataApi, WorkbenchClient, box_client_future,
        };
        use zql_core::{
            AuthMode, AuthStatus, LoginResult, ServerMode, SqlTransactionInfo, ZqlResult,
        };
        use zql_ui_shell::{NoopPlatformBridge, NoopWorkbenchClient};

        #[derive(Default)]
        struct RecordedCalls {
            events: Mutex<Vec<String>>,
            listener: Mutex<Option<AuthExpiredListener>>,
        }

        struct RecordingAuthApi {
            rec: Arc<RecordedCalls>,
        }
        impl AuthApi for RecordingAuthApi {
            fn status(&self) -> ClientFuture<'_, ZqlResult<AuthStatus>> {
                box_client_future(async {
                    Ok(AuthStatus {
                        mode: ServerMode::Web,
                        auth_mode: AuthMode::Local,
                        enabled: true,
                        authenticated: true,
                        auth_type: "session".into(),
                        username: Some("alice".into()),
                        display_name: Some("Alice".into()),
                        role: Some("ADMIN".into()),
                        provider: "local".into(),
                        password_login: true,
                        login_url: None,
                        csrf_token: Some("csrf-1".into()),
                        csrf_header_name: Some("x-csrf-token".into()),
                        redirect_loopback_host: false,
                    })
                })
            }
            fn whoami(&self) -> ClientFuture<'_, ZqlResult<WhoAmI>> {
                box_client_future(async {
                    Ok(WhoAmI {
                        authenticated: true,
                        auth_type: "session".into(),
                        username: Some("alice".into()),
                        display_name: Some("Alice".into()),
                        role: Some("ADMIN".into()),
                        token_id: None,
                        token_name: None,
                        connection_scope: None,
                        allowed_connection_ids: None,
                    })
                })
            }
            fn login(&self, username: String, _: String) -> ClientFuture<'_, ZqlResult<LoginResult>> {
                box_client_future(async move {
                    Ok(LoginResult {
                        authenticated: true,
                        username: username.clone(),
                        display_name: username,
                        role: "ADMIN".into(),
                        csrf_token: "csrf-2".into(),
                    })
                })
            }
            fn logout(&self) -> ClientFuture<'_, ZqlResult<()>> {
                let rec = self.rec.clone();
                box_client_future(async move {
                    rec.events.lock().unwrap().push("logout".into());
                    Ok(())
                })
            }
        }

        struct RecordingSqlApi {
            rec: Arc<RecordedCalls>,
            inner: NoopWorkbenchClient,
        }
        impl SqlApi for RecordingSqlApi {
            fn parse_parameters(&self, sql: String) -> ClientFuture<'_, ZqlResult<Vec<String>>> {
                self.inner.sql().parse_parameters(sql)
            }
            fn format_sql(
                &self,
                db_type: Option<zql_core::DbType>,
                sql: String,
                options: zql_core::SqlFormatOptions,
            ) -> ClientFuture<'_, ZqlResult<String>> {
                self.inner.sql().format_sql(db_type, sql, options)
            }
            fn query_page(&self, req: zql_core::SqlPageRequest) -> ClientFuture<'_, ZqlResult<zql_core::SqlResult>> {
                self.inner.sql().query_page(req)
            }
            fn execute(&self, req: zql_core::SqlExecuteRequest) -> ClientFuture<'_, ZqlResult<zql_core::SqlResult>> {
                self.inner.sql().execute(req)
            }
            fn execute_multi(&self, req: zql_core::SqlExecuteRequest) -> ClientFuture<'_, ZqlResult<zql_core::MultiSqlResult>> {
                self.inner.sql().execute_multi(req)
            }
            fn execute_script(&self, req: zql_core::SqlScriptRequest) -> ClientFuture<'_, ZqlResult<zql_core::SqlScriptResponse>> {
                self.inner.sql().execute_script(req)
            }
            fn explain(&self, req: zql_core::SqlExecuteRequest) -> ClientFuture<'_, ZqlResult<zql_core::ExplainResponse>> {
                self.inner.sql().explain(req)
            }
            fn cancel(&self, id: String) -> ClientFuture<'_, ZqlResult<bool>> {
                self.inner.sql().cancel(id)
            }
            fn begin_transaction(&self, cid: i64, sc: Option<String>, pc: Option<String>) -> ClientFuture<'_, ZqlResult<SqlTransactionInfo>> {
                self.inner.sql().begin_transaction(cid, sc, pc)
            }
            fn active_transaction(&self, cid: i64) -> ClientFuture<'_, ZqlResult<Option<SqlTransactionInfo>>> {
                self.inner.sql().active_transaction(cid)
            }
            fn execute_in_transaction(&self, tx: String, req: zql_core::SqlExecuteRequest) -> ClientFuture<'_, ZqlResult<zql_core::SqlTransactionScriptResponse>> {
                self.inner.sql().execute_in_transaction(tx, req)
            }
            fn query_page_in_transaction(&self, tx: String, req: zql_core::SqlPageRequest) -> ClientFuture<'_, ZqlResult<zql_core::SqlResult>> {
                self.inner.sql().query_page_in_transaction(tx, req)
            }
            fn commit_transaction(&self, tx: String) -> ClientFuture<'_, ZqlResult<SqlTransactionInfo>> {
                self.inner.sql().commit_transaction(tx)
            }
            fn rollback_transaction(&self, tx_id: String) -> ClientFuture<'_, ZqlResult<SqlTransactionInfo>> {
                let rec = self.rec.clone();
                box_client_future(async move {
                    rec.events.lock().unwrap().push(format!("rollback:{tx_id}"));
                    Ok(SqlTransactionInfo {
                        id: tx_id,
                        connection_id: 1,
                        schema_name: None,
                        actor: "alice".into(),
                        started_at: String::new(),
                        last_used_at: String::new(),
                        statement_count: 0,
                        idle_timeout_seconds: 300,
                    })
                })
            }
            fn list_history(&self, q: zql_core::SqlHistoryQuery) -> ClientFuture<'_, ZqlResult<Vec<zql_core::SqlHistoryRecord>>> {
                self.inner.sql().list_history(q)
            }
            fn history_stats(&self, cid: Option<i64>) -> ClientFuture<'_, ZqlResult<zql_core::SqlHistoryStats>> {
                self.inner.sql().history_stats(cid)
            }
            fn list_snippets(&self, d: Option<String>, k: Option<String>) -> ClientFuture<'_, ZqlResult<Vec<zql_core::SqlSnippetRecord>>> {
                self.inner.sql().list_snippets(d, k)
            }
            fn create_snippet(&self, r: zql_core::SqlSnippetRequest) -> ClientFuture<'_, ZqlResult<zql_core::SqlSnippetRecord>> {
                self.inner.sql().create_snippet(r)
            }
            fn update_snippet(&self, id: i64, r: zql_core::SqlSnippetRequest) -> ClientFuture<'_, ZqlResult<zql_core::SqlSnippetRecord>> {
                self.inner.sql().update_snippet(id, r)
            }
            fn delete_snippet(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
                self.inner.sql().delete_snippet(id)
            }
            fn mark_snippet_used(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
                self.inner.sql().mark_snippet_used(id)
            }
            fn list_file_executions(&self, cid: Option<i64>, lim: usize) -> ClientFuture<'_, ZqlResult<Vec<zql_core::SqlFileExecutionRecord>>> {
                self.inner.sql().list_file_executions(cid, lim)
            }
            fn get_file_execution(&self, id: i64) -> ClientFuture<'_, ZqlResult<zql_core::SqlFileExecutionRecord>> {
                self.inner.sql().get_file_execution(id)
            }
            fn upload_sql_file(&self, cid: i64, sc: Option<String>, src: zql_client::FileSource, delim: Option<String>, tm: zql_core::ScriptTransactionMode, eof: zql_core::ScriptEofAction) -> ClientFuture<'_, ZqlResult<zql_core::SqlFileExecutionRecord>> {
                self.inner.sql().upload_sql_file(cid, sc, src, delim, tm, eof)
            }
            fn start_file_execution(&self, id: i64, pc: Option<String>, u: bool) -> ClientFuture<'_, ZqlResult<zql_core::SqlFileExecutionRecord>> {
                self.inner.sql().start_file_execution(id, pc, u)
            }
            fn submit_command_window(&self, req: zql_core::CommandWindowRequest) -> ClientFuture<'_, ZqlResult<zql_core::CommandWindowView>> {
                self.inner.sql().submit_command_window(req)
            }
            fn submit_script(&self, req: zql_client::ScriptSubmitRequest) -> ClientFuture<'_, ZqlResult<zql_core::SqlFileExecutionRecord>> {
                self.inner.sql().submit_script(req)
            }
            fn command_log(&self, id: i64, after: i64, lim: usize) -> ClientFuture<'_, ZqlResult<zql_core::CommandWindowView>> {
                self.inner.sql().command_log(id, after, lim)
            }
            fn cancel_file_execution(&self, id: i64) -> ClientFuture<'_, ZqlResult<bool>> {
                self.inner.sql().cancel_file_execution(id)
            }
            fn export_query(&self, r: zql_core::QueryExportRequest, p: Option<std::collections::HashMap<String, zql_core::CellValue>>, t: zql_client::ExportTarget) -> ClientFuture<'_, ZqlResult<zql_client::ExportOutcome>> {
                self.inner.sql().export_query(r, p, t)
            }
        }

        struct RecordingClient {
            auth: RecordingAuthApi,
            sql: RecordingSqlApi,
            inner: NoopWorkbenchClient,
            rec: Arc<RecordedCalls>,
        }
        impl WorkbenchClient for RecordingClient {
            fn auth(&self) -> &dyn AuthApi {
                &self.auth
            }
            fn system(&self) -> &dyn SystemApi {
                self.inner.system()
            }
            fn connections(&self) -> &dyn ConnectionsApi {
                self.inner.connections()
            }
            fn metadata(&self) -> &dyn MetadataApi {
                self.inner.metadata()
            }
            fn sql(&self) -> &dyn SqlApi {
                &self.sql
            }
            fn table_data(&self) -> &dyn TableDataApi {
                self.inner.table_data()
            }
            fn ops(&self) -> &dyn OpsApi {
                self.inner.ops()
            }
            fn admin(&self) -> &dyn AdminApi {
                self.inner.admin()
            }
            fn preferences(&self) -> &dyn PreferencesApi {
                self.inner.preferences()
            }
            fn events(&self) -> &dyn EventStreamApi {
                self.inner.events()
            }
            fn set_on_auth_expired(&self, listener: Option<AuthExpiredListener>) {
                *self.rec.listener.lock().unwrap() = listener;
            }
        }

        cx.update(gpui_kit::init);
        cx.update(zql_ui_shell::register_keybindings);

        let rec = Arc::new(RecordedCalls::default());
        let mut root_slot = None;
        let mut state_slot = None;
        let window = cx.open_window(size(px(1280.), px(800.)), |window, cx| {
            let client: Arc<dyn WorkbenchClient> = Arc::new(RecordingClient {
                auth: RecordingAuthApi { rec: rec.clone() },
                sql: RecordingSqlApi {
                    rec: rec.clone(),
                    inner: NoopWorkbenchClient,
                },
                inner: NoopWorkbenchClient,
                rec: rec.clone(),
            });
            let platform = Arc::new(NoopPlatformBridge::web(AuthMode::Local));
            let state = cx.new(|_| {
                AppState::new_with_prefs_status(client, platform, None, false, false)
            });
            let root = cx.new(|cx| {
                WorkbenchRootView::new(state.clone(), Arc::new(NoopHostHooks), window, cx)
            });
            root_slot = Some(root.clone());
            state_slot = Some(state);
            Root::new(root, window, cx)
        });
        let root = root_slot.unwrap();
        let state = state_slot.unwrap();
        let mut visual_cx = VisualTestContext::from_window(window.into(), cx);
        visual_cx.run_until_parked();

        // 1. Authenticated session started and registered global 401 listener.
        visual_cx.update(|_, cx| {
            assert!(!root.read(cx).is_login_gate_active(cx));
        });
        let cb = rec
            .listener
            .lock()
            .unwrap()
            .clone()
            .expect("WorkbenchRootView must register global on_auth_expired listener");

        // 2. [H-03] Firing global 401 callback (twice rapidly) idempotently transitions to login gate.
        cb();
        cb();
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| {
            assert!(
                root.read(cx).is_login_gate_active(cx),
                "401 listener must return workbench to login gate"
            );
            assert!(state.read(cx).tabs.is_empty());
            // Re-authenticate to verify [H-02] explicit logout race guard & logout ordering.
            state.update(cx, |s, cx| {
                s.apply_whoami(
                    WhoAmI {
                        authenticated: true,
                        auth_type: "session".into(),
                        username: Some("alice".into()),
                        display_name: Some("Alice".into()),
                        role: Some("ADMIN".into()),
                        token_id: None,
                        token_name: None,
                        connection_scope: None,
                        allowed_connection_ids: None,
                    },
                    cx,
                );
            });
            window.refresh();
        });
        visual_cx.run_until_parked();

        // 3. [H-02] Open a SQL tab with an active manual transaction, then call perform_logout:
        //    must set needs_login=true immediately, block re-entry, and rollback tx BEFORE logout.
        visual_cx.update(|window, cx| {
            state.update(cx, |s, cx| {
                s.open_new_sql_tab(1, None, Some("SQL 1".into()), None, cx);
            });
            window.refresh();
        });
        visual_cx.run_until_parked();
        visual_cx.update(|_, cx| {
            assert!(!root.read(cx).is_login_gate_active(cx));
            let injected = root.update(cx, |r, cx| {
                r.set_active_sql_tx_for_test(
                    SqlTransactionInfo {
                        id: "tx-open-1".into(),
                        connection_id: 1,
                        schema_name: None,
                        actor: "alice".into(),
                        started_at: String::new(),
                        last_used_at: String::new(),
                        statement_count: 1,
                        idle_timeout_seconds: 300,
                    },
                    cx,
                )
            });
            assert!(injected, "SQL tab view should be mounted for manual tx test");
            root.update(cx, |r, cx| {
                r.perform_logout(cx);
                // Re-entrant second call while logging_out==true must be ignored.
                r.perform_logout(cx);
            });
            // Immediately after perform_logout (even before async logout completes), login gate is active!
            assert!(root.read(cx).is_login_gate_active(cx));
        });
        visual_cx.run_until_parked();
        let events = rec.events.lock().unwrap().clone();
        assert_eq!(
            events,
            vec!["rollback:tx-open-1".to_string(), "logout".to_string()]
        );

        visual_cx.update(|window, _| {
            window.remove_window();
        });
        visual_cx.run_until_parked();
    }
}
