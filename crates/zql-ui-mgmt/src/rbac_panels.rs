//! Web / Server-mode RBAC and Personal Access Token (PAT) management panels:
//! - [`PersonalTokensPanelView`]: Personal Access Tokens (`zql_pat_*`) CRUD and admin token revocation
//! - [`UsersAccessPanelView`]: Local users, groups, and per-connection access policies (`ManagementSection::Users` / `Access`)

use crate::i18n::governance::{
    GovernanceMsg, format_pat_confirm_revoke_desc, format_pat_created, format_pat_list_header,
    format_pat_scope_summary, format_rbac_confirm_delete_group_desc,
    format_rbac_confirm_delete_user_desc, format_rbac_grants_header, format_rbac_group_deleted,
    format_rbac_group_saved, format_rbac_groups_list_header, format_rbac_member_count,
    format_rbac_user_deleted, format_rbac_user_saved, format_rbac_users_list_header,
};
use crate::runtime::{request_confirmation, update_weak};
use crate::select_item::PlainSelectItem;
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window,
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
use std::sync::Arc;
use zql_client::WorkbenchClient;
use zql_core::i18n::Locale;
use zql_core::{
    AccessPolicy, AccessTemplate, AccessTokenView, AppUserRecord, ConnectionPolicyView,
    CreateTokenRequest, Grant, GroupInput, TokenConnectionItem, UserGroupView, UserInput,
};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, FONT_MD, FONT_SM, MGMT_CONTENT_MAX_W, PanelEmpty, SPACE_2XS,
    SPACE_LG, SPACE_SM, SPACE_XS, SegmentedControl, SegmentedOption, ThemeTokens,
    WorkbenchEvent, callout_box, centered_content, flat_row, form_row, inline_feedback_banner,
    labeled_field, mono_code_badge, neutral_badge, section_card, section_group, setting_row,
    settings_card, settings_list, styled_form_select, tinted_badge,
};

fn build_pat_scope_items(locale: Locale) -> Vec<PlainSelectItem<String>> {
    vec![
        PlainSelectItem::new("ALL".to_string(), GovernanceMsg::PatScopeAll.get(locale)),
        PlainSelectItem::new(
            "SELECTED".to_string(),
            GovernanceMsg::PatScopeSelected.get(locale),
        ),
    ]
}

fn build_rbac_role_items(locale: Locale) -> Vec<PlainSelectItem<String>> {
    vec![
        PlainSelectItem::new("ADMIN".to_string(), GovernanceMsg::RbacRoleAdmin.get(locale)),
        PlainSelectItem::new(
            "OPERATOR".to_string(),
            GovernanceMsg::RbacRoleOperator.get(locale),
        ),
        PlainSelectItem::new(
            "VIEWER".to_string(),
            GovernanceMsg::RbacRoleViewer.get(locale),
        ),
    ]
}

fn build_policy_mode_items(locale: Locale) -> Vec<PlainSelectItem<String>> {
    vec![
        PlainSelectItem::new(
            "SHARED".to_string(),
            GovernanceMsg::RbacPolicyModeOpen.get(locale),
        ),
        PlainSelectItem::new(
            "RESTRICTED".to_string(),
            GovernanceMsg::RbacPolicyModeRestricted.get(locale),
        ),
    ]
}

pub(crate) fn normalize_policy_mode(raw: &str) -> &'static str {
    if raw.trim().eq_ignore_ascii_case("RESTRICTED") {
        "RESTRICTED"
    } else {
        "SHARED"
    }
}

pub(crate) fn should_apply_policy_response(
    current_gen: u64,
    request_gen: u64,
    current_conn_id: Option<i64>,
    request_conn_id: Option<i64>,
) -> bool {
    current_gen == request_gen && current_conn_id == request_conn_id
}

fn build_grantee_type_items(locale: Locale) -> Vec<PlainSelectItem<String>> {
    vec![
        PlainSelectItem::new(
            "USER".to_string(),
            GovernanceMsg::RbacPolicyGranteeUser.get(locale),
        ),
        PlainSelectItem::new(
            "GROUP".to_string(),
            GovernanceMsg::RbacPolicyGranteeGroup.get(locale),
        ),
    ]
}

/// Validate PAT creation inputs before submitting to `AdminApi::create_my_token`.
pub(crate) fn validate_pat_inputs(
    name: &str,
    scope: &str,
    selected_conn_ids: &HashSet<i64>,
    expires_raw: &str,
    locale: Locale,
) -> Result<(String, Option<i64>, Vec<i64>), String> {
    let trimmed_name = name.trim();
    if trimmed_name.is_empty() {
        return Err(GovernanceMsg::PatErrNameRequired.get(locale).into());
    }
    let expires_in_days = {
        let raw = expires_raw.trim();
        if raw.is_empty() {
            None
        } else {
            let days = raw
                .parse::<i64>()
                .ok()
                .filter(|&d| d > 0)
                .ok_or_else(|| GovernanceMsg::PatErrExpiresPositive.get(locale).to_string())?;
            Some(days)
        }
    };
    let mut conn_ids: Vec<i64> = if scope.eq_ignore_ascii_case("SELECTED") {
        if selected_conn_ids.is_empty() {
            return Err(GovernanceMsg::PatErrSelectAtLeastOneConn.get(locale).into());
        }
        selected_conn_ids.iter().copied().collect()
    } else {
        Vec::new()
    };
    conn_ids.sort_unstable();
    Ok((trimmed_name.to_string(), expires_in_days, conn_ids))
}

/// Validate local user create/update form fields.
pub(crate) fn validate_user_inputs(
    username: &str,
    display_name: &str,
    password: &str,
    is_edit: bool,
    locale: Locale,
) -> Result<(String, String, Option<String>), String> {
    let uname = username.trim();
    if uname.is_empty() {
        return Err(GovernanceMsg::RbacErrUsernameRequired.get(locale).into());
    }
    let dname = {
        let t = display_name.trim();
        if t.is_empty() { uname } else { t }
    };
    let pw = if password.trim().is_empty() {
        if !is_edit {
            return Err(GovernanceMsg::RbacErrPasswordRequired.get(locale).into());
        }
        None
    } else {
        Some(password.to_string())
    };
    Ok((uname.to_string(), dname.to_string(), pw))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PatListTab {
    MyTokens,
    AdminAll,
}

// ---------------------------------------------------------------------------
// 1. Personal Access Tokens (PAT) Panel
// ---------------------------------------------------------------------------

pub struct PersonalTokensPanelView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    list_tab: PatListTab,
    name_input: Entity<InputState>,
    expires_input: Entity<InputState>,
    scope: String,
    scope_select: Entity<SelectState<SearchableVec<PlainSelectItem<String>>>>,
    selected_conn_ids: HashSet<i64>,
    available_conns: Vec<TokenConnectionItem>,
    my_tokens: Vec<AccessTokenView>,
    admin_tokens: Vec<AccessTokenView>,
    revealed_token: Option<(String, String)>, // (name, plaintext)
    busy: bool,
    status_msg: Option<(bool, String)>,
    _subs: Vec<Subscription>,
}

impl PersonalTokensPanelView {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let locale = app_state.read(cx).locale();
        let name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(GovernanceMsg::PatNamePlaceholder.get(locale))
        });
        let expires_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(GovernanceMsg::PatExpiresPlaceholder.get(locale))
        });
        let scope_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_pat_scope_items(locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });
        let scope_sub = cx.subscribe_in(
            &scope_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<String>>>, _, cx| {
                if let SelectEvent::Confirm(Some(val)) = ev {
                    this.scope = val.clone();
                    cx.notify();
                }
            },
        );
        let app_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(loc) = ev {
                    let loc = *loc;
                    this.name_input.update(cx, |i, cx| {
                        i.set_placeholder(GovernanceMsg::PatNamePlaceholder.get(loc), window, cx);
                    });
                    this.expires_input.update(cx, |i, cx| {
                        i.set_placeholder(
                            GovernanceMsg::PatExpiresPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    let cur = this.scope.clone();
                    this.scope_select.update(cx, |s, cx| {
                        s.set_items(SearchableVec::new(build_pat_scope_items(loc)), window, cx);
                        s.set_selected_value(&cur, window, cx);
                    });
                    cx.notify();
                }
            },
        );

        let mut view = Self {
            client,
            app_state,
            list_tab: PatListTab::MyTokens,
            name_input,
            expires_input,
            scope: "ALL".to_string(),
            scope_select,
            selected_conn_ids: HashSet::new(),
            available_conns: Vec::new(),
            my_tokens: Vec::new(),
            admin_tokens: Vec::new(),
            revealed_token: None,
            busy: false,
            status_msg: None,
            _subs: vec![scope_sub, app_sub, lang_sub],
        };
        view.reload(window, cx);
        view
    }

    fn is_admin(&self, cx: &Context<Self>) -> bool {
        self.app_state
            .read(cx)
            .auth_state()
            .whoami
            .as_ref()
            .and_then(|w| w.role.as_deref())
            .is_some_and(|r| r.eq_ignore_ascii_case("ADMIN"))
    }

    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let include_admin = self.is_admin(cx);
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let my_res = client.admin().list_my_tokens().await;
            let conns_res = client.admin().list_token_connections().await;
            let admin_res = if include_admin {
                Some(client.admin().list_admin_tokens().await)
            } else {
                None
            };
            update_weak(&weak, cx, |this, _, cx| {
                match my_res {
                    Ok(list) => this.my_tokens = list,
                    Err(e) => this.status_msg = Some((false, e.message)),
                }
                if let Ok(conns) = conns_res {
                    this.available_conns = conns;
                }
                if let Some(Ok(admin_list)) = admin_res {
                    this.admin_tokens = admin_list;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn create_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let raw_name = self.name_input.read(cx).value().to_string();
        let raw_exp = self.expires_input.read(cx).value().to_string();
        let (name, expires_in_days, connection_ids) = match validate_pat_inputs(
            &raw_name,
            &self.scope,
            &self.selected_conn_ids,
            &raw_exp,
            locale,
        ) {
            Ok(v) => v,
            Err(msg) => {
                self.status_msg = Some((false, msg));
                cx.notify();
                return;
            }
        };
        let req = CreateTokenRequest {
            name: name.clone(),
            connection_ids,
            expires_at: None,
            expires_in_days,
            connection_scope: Some(self.scope.clone()),
        };
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.admin().create_my_token(req).await;
            update_weak(&weak, cx, |this, window, cx| {
                let loc = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(created) => {
                        this.revealed_token = Some((created.token.name.clone(), created.plaintext));
                        this.name_input
                            .update(cx, |i, cx| i.set_value("", window, cx));
                        this.expires_input
                            .update(cx, |i, cx| i.set_value("", window, cx));
                        this.selected_conn_ids.clear();
                        this.status_msg = Some((true, format_pat_created(&name, loc)));
                        this.reload(window, cx);
                    }
                    Err(e) => this.status_msg = Some((false, e.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn revoke_token_confirmed(
        &mut self,
        token_id: String,
        token_name: String,
        as_admin: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::NoticeConfirm {
                    title: GovernanceMsg::PatConfirmRevokeTitle.get(locale).into(),
                    description: format_pat_confirm_revoke_desc(&token_name, locale),
                    confirm_label: GovernanceMsg::PatConfirmRevokeBtn.get(locale).into(),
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
            let res = if as_admin {
                client.admin().admin_revoke_token(token_id).await
            } else {
                client.admin().revoke_my_token(token_id).await
            };
            update_weak(&weak, cx, |this, window, cx| {
                let loc = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(()) => {
                        this.status_msg = Some((true, GovernanceMsg::PatRevokedOk.get(loc).into()));
                        this.reload(window, cx);
                    }
                    Err(e) => this.status_msg = Some((false, e.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for PersonalTokensPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale())
        };
        let is_admin = self.is_admin(cx);
        let scope_is_selected = self.scope.eq_ignore_ascii_case("SELECTED");
        let active_list = if is_admin && self.list_tab == PatListTab::AdminAll {
            self.admin_tokens.clone()
        } else {
            self.my_tokens.clone()
        };
        let as_admin_list = is_admin && self.list_tab == PatListTab::AdminAll;

        let scope_select =
            styled_form_select(&self.scope_select, &tokens, false).id("pat-scope-select");

        let ent_tab = cx.entity();
        let tab_bar = is_admin.then(|| {
            SegmentedControl::new("pat-list-tab").sm().items(
                [
                    (PatListTab::MyTokens, GovernanceMsg::PatMyTokensTab.get(locale)),
                    (
                        PatListTab::AdminAll,
                        GovernanceMsg::PatAllTokensTab.get(locale),
                    ),
                ]
                .into_iter()
                .enumerate()
                .map(|(ix, (tab, lbl))| {
                    let ent = ent_tab.clone();
                    SegmentedOption::new(("pat-tab", ix), lbl)
                        .selected(self.list_tab == tab)
                        .on_select(move |_, cx| {
                            ent.update(cx, |this, cx| {
                                this.list_tab = tab;
                                cx.notify();
                            });
                        })
                }),
            )
        });

        div()
            .id("pat-panel-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                        d.child(inline_feedback_banner(ok, msg, &tokens))
                    })
                    .when_some(self.revealed_token.clone(), |d, (tname, secret)| {
                        let secret_copy = secret.clone();
                        d.child(
                            callout_box(tokens.warning)
                                .gap(px(SPACE_SM))
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(format!(
                                            "{} · {}",
                                            tname,
                                            GovernanceMsg::PatRevealedTitle.get(locale)
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(SPACE_SM))
                                        .flex_wrap()
                                        .child(mono_code_badge(secret, &tokens))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_XS))
                                                .child(
                                                    Button::new("pat-copy-secret")
                                                        .secondary()
                                                        .small()
                                                        .icon(IconName::Copy)
                                                        .label(
                                                            GovernanceMsg::PatCopyTokenButton
                                                                .get(locale),
                                                        )
                                                        .on_click(move |_, _, cx| {
                                                            cx.write_to_clipboard(
                                                                ClipboardItem::new_string(
                                                                    secret_copy.clone(),
                                                                ),
                                                            );
                                                        }),
                                                )
                                                .child(
                                                    Button::new("pat-dismiss-secret")
                                                        .ghost()
                                                        .small()
                                                        .label(
                                                            GovernanceMsg::PatDismissButton
                                                                .get(locale),
                                                        )
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.revealed_token = None;
                                                            cx.notify();
                                                        })),
                                                ),
                                        ),
                                ),
                        )
                    })
                    .child(section_group(
                        GovernanceMsg::PatCreateGroupTitle.get(locale),
                        Some(GovernanceMsg::PatCreateGroupSubtitle.get(locale).into()),
                        None,
                        settings_card(&tokens)
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        GovernanceMsg::PatNameLabel.get(locale),
                                        Input::new(&self.name_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        GovernanceMsg::PatExpiresLabel.get(locale),
                                        Input::new(&self.expires_input).into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                            )
                            .child(labeled_field(
                                GovernanceMsg::PatScopeLabel.get(locale),
                                scope_select.into_any_element(),
                                None,
                                &tokens,
                            ))
                            .when(scope_is_selected && !self.available_conns.is_empty(), |d| {
                                let conns = self.available_conns.clone();
                                d.child(labeled_field(
                                    GovernanceMsg::PatSelectConnsLabel.get(locale),
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(SPACE_XS))
                                        .children(conns.into_iter().map(|c| {
                                            let cid = c.id;
                                            let chosen = self.selected_conn_ids.contains(&cid);
                                            Button::new(("pat-conn-sel", cid as usize))
                                                .small()
                                                .label(c.name)
                                                .when(chosen, |b| b.primary())
                                                .when(!chosen, |b| b.secondary())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !this.selected_conn_ids.remove(&cid) {
                                                        this.selected_conn_ids.insert(cid);
                                                    }
                                                    cx.notify();
                                                }))
                                        }))
                                        .into_any_element(),
                                    None,
                                    &tokens,
                                ))
                            })
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .child(
                                        Button::new("pat-create-btn")
                                            .primary()
                                            .icon(IconName::Key)
                                            .label(GovernanceMsg::PatCreateButton.get(locale))
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.create_token(window, cx);
                                            })),
                                    ),
                            ),
                        &tokens,
                    ))
                    .child(section_group(
                        format_pat_list_header(active_list.len(), locale),
                        None,
                        Some(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_SM))
                                .when_some(tab_bar, |d, bar| d.child(bar))
                                .child(
                                    Button::new("pat-refresh-btn")
                                        .secondary()
                                        .small()
                                        .icon(IconName::RefreshCw)
                                        .label(GovernanceMsg::PatRefreshButton.get(locale))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.reload(window, cx);
                                        })),
                                )
                                .into_any_element(),
                        ),
                        section_card(&tokens).child(if active_list.is_empty() {
                            PanelEmpty::render(
                                IconName::Key,
                                GovernanceMsg::PatEmptyTitle.get(locale),
                                Some(GovernanceMsg::PatEmptySubtitle.get(locale).into()),
                                &tokens,
                            )
                            .into_any_element()
                        } else {
                            div()
                                .flex()
                                .flex_col()
                                .children(active_list.into_iter().enumerate().map(|(ix, tv)| {
                                    let tid = tv.token.id.clone();
                                    let tname = tv.token.name.clone();
                                    let scope_txt = format_pat_scope_summary(
                                        &tv.token.connection_scope,
                                        tv.token.connection_ids.len(),
                                        locale,
                                    );
                                    let meta = format!(
                                        "{} · {} · {}",
                                        tv.username,
                                        tv.token.created_at,
                                        tv.token
                                            .expires_at
                                            .as_deref()
                                            .unwrap_or("-")
                                    );
                                    flat_row(&tokens)
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(SPACE_2XS))
                                                .min_w_0()
                                                .flex_1()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(SPACE_SM))
                                                        .flex_wrap()
                                                        .child(
                                                            div()
                                                                .text_size(px(FONT_MD))
                                                                .font_weight(
                                                                    gpui_kit::FontWeight::MEDIUM,
                                                                )
                                                                .text_color(ThemeTokens::color(
                                                                    tokens.text,
                                                                ))
                                                                .child(tv.token.name),
                                                        )
                                                        .child(if tv.active {
                                                            tinted_badge(
                                                                GovernanceMsg::PatStatusActive
                                                                    .get(locale),
                                                                tokens.success,
                                                                &tokens,
                                                            )
                                                        } else {
                                                            neutral_badge(
                                                                GovernanceMsg::PatStatusRevoked
                                                                    .get(locale),
                                                                &tokens,
                                                            )
                                                        })
                                                        .child(neutral_badge(scope_txt, &tokens)),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_SM))
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text_secondary,
                                                        ))
                                                        .truncate()
                                                        .child(meta),
                                                ),
                                        )
                                        .when(tv.active, |r| {
                                            r.child(
                                                Button::new(("pat-revoke", ix))
                                                    .danger()
                                                    .small()
                                                    .label(
                                                        GovernanceMsg::PatRevokeButton.get(locale),
                                                    )
                                                    .disabled(self.busy)
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.revoke_token_confirmed(
                                                                tid.clone(),
                                                                tname.clone(),
                                                                as_admin_list,
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                            )
                                        })
                                }))
                                .into_any_element()
                        }),
                        &tokens,
                    )),
            )
    }
}

// ---------------------------------------------------------------------------
// 2. Users, Groups & Connection Access Policy Panel (RBAC Admin)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RbacSubTab {
    Users,
    Groups,
    Access,
}

pub struct UsersAccessPanelView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    sub_tab: RbacSubTab,

    // Users
    users: Vec<AppUserRecord>,
    editing_user_id: Option<i64>,
    username_input: Entity<InputState>,
    display_name_input: Entity<InputState>,
    password_input: Entity<InputState>,
    user_role: String,
    user_role_select: Entity<SelectState<SearchableVec<PlainSelectItem<String>>>>,
    user_enabled: bool,

    // Groups
    groups: Vec<UserGroupView>,
    editing_group_id: Option<i64>,
    group_name_input: Entity<InputState>,
    group_desc_input: Entity<InputState>,
    group_member_ids: HashSet<i64>,

    // Connection Access Policy
    templates: Vec<AccessTemplate>,
    policy_conn_id: Option<i64>,
    policy_request_gen: u64,
    policy: Option<ConnectionPolicyView>,
    policy_mode: String,
    policy_mode_select: Entity<SelectState<SearchableVec<PlainSelectItem<String>>>>,
    grantee_type: String,
    grantee_type_select: Entity<SelectState<SearchableVec<PlainSelectItem<String>>>>,
    selected_grantee_id: Option<i64>,
    selected_template_key: Option<String>,

    busy: bool,
    status_msg: Option<(bool, String)>,
    _subs: Vec<Subscription>,
}

impl UsersAccessPanelView {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        initial_tab: RbacSubTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (locale, initial_conn_id) = {
            let st = app_state.read(cx);
            (
                st.locale(),
                st.active_connection_id
                    .or_else(|| st.connections.first().map(|c| c.id)),
            )
        };
        let username_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(GovernanceMsg::RbacUsernamePlaceholder.get(locale))
        });
        let display_name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(GovernanceMsg::RbacDisplayNamePlaceholder.get(locale))
        });
        let password_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(GovernanceMsg::RbacPasswordPlaceholderCreate.get(locale))
                .masked(true)
        });
        let user_role_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_rbac_role_items(locale)),
                Some(IndexPath::new(1)),
                window,
                cx,
            )
            .searchable(false)
        });
        let group_name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(GovernanceMsg::RbacGroupNamePlaceholder.get(locale))
        });
        let group_desc_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(GovernanceMsg::RbacGroupDescPlaceholder.get(locale))
        });
        let policy_mode_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_policy_mode_items(locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });
        let grantee_type_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_grantee_type_items(locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });

        let role_sub = cx.subscribe_in(
            &user_role_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<String>>>, _, cx| {
                if let SelectEvent::Confirm(Some(role)) = ev {
                    this.user_role = role.clone();
                    cx.notify();
                }
            },
        );
        let mode_sub = cx.subscribe_in(
            &policy_mode_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<String>>>, _, cx| {
                if let SelectEvent::Confirm(Some(mode)) = ev {
                    this.policy_mode = mode.clone();
                    if let Some(ref mut p) = this.policy {
                        p.access_mode = mode.clone();
                    }
                    cx.notify();
                }
            },
        );
        let gtype_sub = cx.subscribe_in(
            &grantee_type_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<String>>>, _, cx| {
                if let SelectEvent::Confirm(Some(gt)) = ev {
                    this.grantee_type = gt.clone();
                    this.selected_grantee_id = None;
                    cx.notify();
                }
            },
        );
        let app_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, app_state, ev: &WorkbenchEvent, window, cx| match ev {
                WorkbenchEvent::LanguageChanged(loc) => {
                    let loc = *loc;
                    this.username_input.update(cx, |i, cx| {
                        i.set_placeholder(
                            GovernanceMsg::RbacUsernamePlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.display_name_input.update(cx, |i, cx| {
                        i.set_placeholder(
                            GovernanceMsg::RbacDisplayNamePlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    let pw_ph = if this.editing_user_id.is_some() {
                        GovernanceMsg::RbacPasswordPlaceholderEdit.get(loc)
                    } else {
                        GovernanceMsg::RbacPasswordPlaceholderCreate.get(loc)
                    };
                    this.password_input
                        .update(cx, |i, cx| i.set_placeholder(pw_ph, window, cx));
                    this.group_name_input.update(cx, |i, cx| {
                        i.set_placeholder(
                            GovernanceMsg::RbacGroupNamePlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.group_desc_input.update(cx, |i, cx| {
                        i.set_placeholder(
                            GovernanceMsg::RbacGroupDescPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    let cur_role = this.user_role.clone();
                    this.user_role_select.update(cx, |s, cx| {
                        s.set_items(SearchableVec::new(build_rbac_role_items(loc)), window, cx);
                        s.set_selected_value(&cur_role, window, cx);
                    });
                    let cur_mode = this.policy_mode.clone();
                    this.policy_mode_select.update(cx, |s, cx| {
                        s.set_items(SearchableVec::new(build_policy_mode_items(loc)), window, cx);
                        s.set_selected_value(&cur_mode, window, cx);
                    });
                    let cur_gt = this.grantee_type.clone();
                    this.grantee_type_select.update(cx, |s, cx| {
                        s.set_items(
                            SearchableVec::new(build_grantee_type_items(loc)),
                            window,
                            cx,
                        );
                        s.set_selected_value(&cur_gt, window, cx);
                    });
                    cx.notify();
                }
                WorkbenchEvent::ConnectionsChanged => {
                    let next_conn = {
                        let st = app_state.read(cx);
                        let current_valid = this
                            .policy_conn_id
                            .is_some_and(|cid| st.connections.iter().any(|c| c.id == cid));
                        if current_valid {
                            None
                        } else {
                            Some(
                                st.active_connection_id
                                    .filter(|cid| st.connections.iter().any(|c| c.id == *cid))
                                    .or_else(|| st.connections.first().map(|c| c.id)),
                            )
                        }
                    };
                    if let Some(target) = next_conn {
                        match target {
                            Some(cid) => this.load_policy_for(cid, window, cx),
                            None => {
                                this.policy_request_gen =
                                    this.policy_request_gen.wrapping_add(1);
                                this.policy_conn_id = None;
                                this.policy = None;
                                cx.notify();
                            }
                        }
                    }
                }
                _ => {}
            },
        );

        let mut view = Self {
            client,
            app_state,
            sub_tab: initial_tab,
            users: Vec::new(),
            editing_user_id: None,
            username_input,
            display_name_input,
            password_input,
            user_role: "OPERATOR".to_string(),
            user_role_select,
            user_enabled: true,
            groups: Vec::new(),
            editing_group_id: None,
            group_name_input,
            group_desc_input,
            group_member_ids: HashSet::new(),
            templates: Vec::new(),
            policy_conn_id: initial_conn_id,
            policy_request_gen: 0,
            policy: None,
            policy_mode: "SHARED".to_string(),
            policy_mode_select,
            grantee_type: "USER".to_string(),
            grantee_type_select,
            selected_grantee_id: None,
            selected_template_key: None,
            busy: false,
            status_msg: None,
            _subs: vec![role_sub, mode_sub, gtype_sub, app_sub, lang_sub],
        };
        view.reload_all(window, cx);
        view
    }

    pub fn reload_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let conn_id = self.policy_conn_id;
        self.policy_request_gen = self.policy_request_gen.wrapping_add(1);
        let req_gen = self.policy_request_gen;
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let users_res = client.admin().list_users().await;
            let groups_res = client.admin().list_groups().await;
            let tpl_res = client.admin().access_templates().await;
            let policy_res = match conn_id {
                Some(cid) => Some(client.admin().get_connection_policy(cid).await),
                None => None,
            };
            update_weak(&weak, cx, |this, window, cx| {
                match users_res {
                    Ok(u) => this.users = u,
                    Err(e) => this.status_msg = Some((false, e.message)),
                }
                if let Ok(g) = groups_res {
                    this.groups = g;
                }
                if let Ok(t) = tpl_res {
                    if this.selected_template_key.is_none() {
                        this.selected_template_key = t.first().map(|x| x.key.clone());
                    }
                    this.templates = t;
                }
                if should_apply_policy_response(
                    this.policy_request_gen,
                    req_gen,
                    this.policy_conn_id,
                    conn_id,
                ) && let Some(Ok(mut p)) = policy_res
                {
                    let mode_val = normalize_policy_mode(&p.access_mode).to_string();
                    p.access_mode = mode_val.clone();
                    this.policy_mode = mode_val.clone();
                    this.policy_mode_select
                        .update(cx, |s, cx| s.set_selected_value(&mode_val, window, cx));
                    this.policy = Some(p);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_policy_for(&mut self, conn_id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.policy_conn_id = Some(conn_id);
        self.policy = None;
        self.policy_request_gen = self.policy_request_gen.wrapping_add(1);
        let req_gen = self.policy_request_gen;
        cx.notify();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.admin().get_connection_policy(conn_id).await;
            update_weak(&weak, cx, |this, window, cx| {
                if !should_apply_policy_response(
                    this.policy_request_gen,
                    req_gen,
                    this.policy_conn_id,
                    Some(conn_id),
                ) {
                    return;
                }
                match res {
                    Ok(mut p) => {
                        let mode_val = normalize_policy_mode(&p.access_mode).to_string();
                        p.access_mode = mode_val.clone();
                        this.policy_mode = mode_val.clone();
                        this.policy_mode_select
                            .update(cx, |s, cx| s.set_selected_value(&mode_val, window, cx));
                        this.policy = Some(p);
                    }
                    Err(e) => this.status_msg = Some((false, e.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reset_user_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        self.editing_user_id = None;
        self.user_role = "OPERATOR".to_string();
        self.user_enabled = true;
        self.username_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.display_name_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.password_input.update(cx, |i, cx| {
            i.set_value("", window, cx);
            i.set_placeholder(
                GovernanceMsg::RbacPasswordPlaceholderCreate.get(locale),
                window,
                cx,
            );
        });
        let role_val = self.user_role.clone();
        self.user_role_select
            .update(cx, |s, cx| s.set_selected_value(&role_val, window, cx));
        cx.notify();
    }

    fn save_user(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let is_edit = self.editing_user_id.is_some();
        let (username, display_name, password) = match validate_user_inputs(
            &self.username_input.read(cx).value(),
            &self.display_name_input.read(cx).value(),
            &self.password_input.read(cx).value(),
            is_edit,
            locale,
        ) {
            Ok(v) => v,
            Err(msg) => {
                self.status_msg = Some((false, msg));
                cx.notify();
                return;
            }
        };
        let input = UserInput {
            username: username.clone(),
            display_name,
            role: self.user_role.clone(),
            enabled: self.user_enabled,
            password,
        };
        let editing = self.editing_user_id;
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = match editing {
                Some(id) => client.admin().update_user(id, input).await,
                None => client.admin().create_user(input).await,
            };
            update_weak(&weak, cx, |this, window, cx| {
                let loc = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(u) => {
                        this.status_msg =
                            Some((true, format_rbac_user_saved(&u.username, is_edit, loc)));
                        this.reset_user_form(window, cx);
                        this.reload_all(window, cx);
                    }
                    Err(e) => this.status_msg = Some((false, e.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete_user_confirmed(
        &mut self,
        user_id: i64,
        username: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::DangerAction {
                    title: GovernanceMsg::RbacConfirmDeleteUserTitle.get(locale).into(),
                    description: format_rbac_confirm_delete_user_desc(&username, locale),
                    confirm_text: username.clone(),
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
            let res = client.admin().delete_user(user_id).await;
            update_weak(&weak, cx, |this, window, cx| {
                let loc = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(()) => {
                        if this.editing_user_id == Some(user_id) {
                            this.reset_user_form(window, cx);
                        }
                        this.status_msg = Some((true, format_rbac_user_deleted(&username, loc)));
                        this.reload_all(window, cx);
                    }
                    Err(e) => this.status_msg = Some((false, e.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reset_group_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_group_id = None;
        self.group_member_ids.clear();
        self.group_name_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.group_desc_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        cx.notify();
    }

    fn save_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let name = self.group_name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.status_msg = Some((false, GovernanceMsg::RbacErrGroupNameRequired.get(locale).into()));
            cx.notify();
            return;
        }
        let description = {
            let v = self.group_desc_input.read(cx).value().trim().to_string();
            (!v.is_empty()).then_some(v)
        };
        let mut member_user_ids: Vec<i64> = self.group_member_ids.iter().copied().collect();
        member_user_ids.sort_unstable();
        let input = GroupInput {
            name: name.clone(),
            description,
            member_user_ids,
        };
        let editing = self.editing_group_id;
        let is_edit = editing.is_some();
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = match editing {
                Some(id) => client.admin().update_group(id, input).await,
                None => client.admin().create_group(input).await,
            };
            update_weak(&weak, cx, |this, window, cx| {
                let loc = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(g) => {
                        this.status_msg =
                            Some((true, format_rbac_group_saved(&g.group.name, is_edit, loc)));
                        this.reset_group_form(window, cx);
                        this.reload_all(window, cx);
                    }
                    Err(e) => this.status_msg = Some((false, e.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete_group_confirmed(
        &mut self,
        group_id: i64,
        group_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::NoticeConfirm {
                    title: GovernanceMsg::RbacConfirmDeleteGroupTitle.get(locale).into(),
                    description: format_rbac_confirm_delete_group_desc(&group_name, locale),
                    confirm_label: GovernanceMsg::RbacConfirmDeleteBtn.get(locale).into(),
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
            let res = client.admin().delete_group(group_id).await;
            update_weak(&weak, cx, |this, window, cx| {
                let loc = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(()) => {
                        if this.editing_group_id == Some(group_id) {
                            this.reset_group_form(window, cx);
                        }
                        this.status_msg = Some((true, format_rbac_group_deleted(&group_name, loc)));
                        this.reload_all(window, cx);
                    }
                    Err(e) => this.status_msg = Some((false, e.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn add_policy_grant(&mut self, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let Some(gid) = self.selected_grantee_id else {
            self.status_msg = Some((
                false,
                GovernanceMsg::RbacPolicyErrSelectGrantee.get(locale).into(),
            ));
            cx.notify();
            return;
        };
        let Some(tpl) = self
            .selected_template_key
            .as_deref()
            .and_then(|k| self.templates.iter().find(|t| t.key == k))
        else {
            self.status_msg = Some((
                false,
                GovernanceMsg::RbacPolicyErrSelectGrantee.get(locale).into(),
            ));
            cx.notify();
            return;
        };
        let Some(ref mut pol) = self.policy else {
            return;
        };
        let gt = self.grantee_type.clone();
        if let Some(existing) = pol
            .grants
            .iter_mut()
            .find(|g| g.grantee_type == gt && g.grantee_id == gid)
        {
            existing.permissions = tpl.permissions.clone();
        } else {
            pol.grants.push(Grant {
                grantee_type: gt,
                grantee_id: gid,
                permissions: tpl.permissions.clone(),
            });
        }
        cx.notify();
    }

    fn save_policy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (Some(conn_id), Some(pol)) = (self.policy_conn_id, self.policy.clone()) else {
            return;
        };
        let access_policy = AccessPolicy {
            access_mode: normalize_policy_mode(&self.policy_mode).to_string(),
            owner_user_id: pol.owner_user_id,
            grants: pol.grants,
        };
        let req_gen = self.policy_request_gen;
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client
                .admin()
                .save_connection_policy(conn_id, access_policy)
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                let loc = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(mut updated) => {
                        if should_apply_policy_response(
                            this.policy_request_gen,
                            req_gen,
                            this.policy_conn_id,
                            Some(conn_id),
                        ) {
                            let mode_val = normalize_policy_mode(&updated.access_mode).to_string();
                            updated.access_mode = mode_val.clone();
                            this.policy_mode = mode_val.clone();
                            this.policy_mode_select.update(cx, |s, cx| {
                                s.set_selected_value(&mode_val, window, cx)
                            });
                            this.policy = Some(updated);
                        }
                        this.status_msg =
                            Some((true, GovernanceMsg::RbacPolicySavedOk.get(loc).into()));
                    }
                    Err(e) => this.status_msg = Some((false, e.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn grantee_display_name(&self, grantee_type: &str, grantee_id: i64) -> String {
        if grantee_type.eq_ignore_ascii_case("GROUP") {
            self.groups
                .iter()
                .find(|g| g.group.id == grantee_id)
                .map(|g| g.group.name.clone())
                .unwrap_or_else(|| format!("group#{grantee_id}"))
        } else {
            self.users
                .iter()
                .find(|u| u.id == grantee_id)
                .map(|u| format!("{} ({})", u.username, u.display_name))
                .unwrap_or_else(|| format!("user#{grantee_id}"))
        }
    }

    fn render_users_tab(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_edit = self.editing_user_id.is_some();
        let role_select =
            styled_form_select(&self.user_role_select, tokens, false).id("rbac-user-role-sel");
        let enabled_switch = Switch::new("rbac-user-enabled")
            .checked(self.user_enabled)
            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                this.user_enabled = *checked;
                cx.notify();
            }))
            .into_any_element();
        let users = self.users.clone();

        div()
            .id("rbac-users-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(section_group(
                        if is_edit {
                            GovernanceMsg::RbacUserFormTitleEdit.get(locale)
                        } else {
                            GovernanceMsg::RbacUserFormTitleCreate.get(locale)
                        },
                        None,
                        None,
                        settings_card(tokens)
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        GovernanceMsg::RbacUsernameLabel.get(locale),
                                        Input::new(&self.username_input).into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        GovernanceMsg::RbacDisplayNameLabel.get(locale),
                                        Input::new(&self.display_name_input).into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        GovernanceMsg::RbacRoleLabel.get(locale),
                                        role_select.into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        GovernanceMsg::RbacPasswordLabel.get(locale),
                                        Input::new(&self.password_input)
                                            .mask_toggle()
                                            .into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                            .child(settings_list(tokens).child(setting_row(
                                GovernanceMsg::RbacUserEnabledLabel.get(locale),
                                None,
                                enabled_switch,
                                true,
                                tokens,
                            )))
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap(px(SPACE_SM))
                                    .when(is_edit, |d| {
                                        d.child(
                                            Button::new("rbac-user-cancel-edit")
                                                .ghost()
                                                .label(GovernanceMsg::RbacCancelEditBtn.get(locale))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.reset_user_form(window, cx);
                                                })),
                                        )
                                    })
                                    .child(
                                        Button::new("rbac-user-save")
                                            .primary()
                                            .label(GovernanceMsg::RbacSaveUserBtn.get(locale))
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.save_user(window, cx);
                                            })),
                                    ),
                            ),
                        tokens,
                    ))
                    .child(section_group(
                        format_rbac_users_list_header(users.len(), locale),
                        None,
                        None,
                        section_card(tokens).child(if users.is_empty() {
                            PanelEmpty::render(
                                IconName::User,
                                GovernanceMsg::RbacUsersEmptyTitle.get(locale),
                                Some(GovernanceMsg::RbacUsersEmptySubtitle.get(locale).into()),
                                tokens,
                            )
                            .into_any_element()
                        } else {
                            div()
                                .flex()
                                .flex_col()
                                .children(users.into_iter().map(|u| {
                                    let uid = u.id;
                                    let u_edit = u.clone();
                                    let uname_del = u.username.clone();
                                    flat_row(tokens)
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(SPACE_2XS))
                                                .min_w_0()
                                                .flex_1()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(SPACE_SM))
                                                        .flex_wrap()
                                                        .child(
                                                            div()
                                                                .text_size(px(FONT_MD))
                                                                .font_weight(
                                                                    gpui_kit::FontWeight::MEDIUM,
                                                                )
                                                                .text_color(ThemeTokens::color(
                                                                    tokens.text,
                                                                ))
                                                                .child(u.username),
                                                        )
                                                        .child(tinted_badge(
                                                            u.role,
                                                            tokens.primary,
                                                            tokens,
                                                        ))
                                                        .child(if u.enabled {
                                                            tinted_badge(
                                                                GovernanceMsg::RbacEnabledBadge
                                                                    .get(locale),
                                                                tokens.success,
                                                                tokens,
                                                            )
                                                        } else {
                                                            neutral_badge(
                                                                GovernanceMsg::RbacDisabledBadge
                                                                    .get(locale),
                                                                tokens,
                                                            )
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_SM))
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text_secondary,
                                                        ))
                                                        .truncate()
                                                        .child(format!(
                                                            "{} · {}",
                                                            u.display_name, u.provider
                                                        )),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_XS))
                                                .flex_shrink_0()
                                                .child(
                                                    Button::new(("rbac-user-edit", uid as usize))
                                                        .ghost()
                                                        .small()
                                                        .label(
                                                            GovernanceMsg::RbacEditBtn.get(locale),
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                let loc =
                                                                    this.app_state.read(cx).locale();
                                                                this.editing_user_id =
                                                                    Some(u_edit.id);
                                                                this.user_role =
                                                                    u_edit.role.clone();
                                                                this.user_enabled = u_edit.enabled;
                                                                this.username_input.update(
                                                                    cx,
                                                                    |i, cx| {
                                                                        i.set_value(
                                                                            u_edit.username.clone(),
                                                                            window,
                                                                            cx,
                                                                        )
                                                                    },
                                                                );
                                                                this.display_name_input.update(
                                                                    cx,
                                                                    |i, cx| {
                                                                        i.set_value(
                                                                            u_edit
                                                                                .display_name
                                                                                .clone(),
                                                                            window,
                                                                            cx,
                                                                        )
                                                                    },
                                                                );
                                                                this.password_input.update(
                                                                    cx,
                                                                    |i, cx| {
                                                                        i.set_value("", window, cx);
                                                                        i.set_placeholder(
                                                                            GovernanceMsg::RbacPasswordPlaceholderEdit
                                                                                .get(loc),
                                                                            window,
                                                                            cx,
                                                                        );
                                                                    },
                                                                );
                                                                let role_val =
                                                                    u_edit.role.clone();
                                                                this.user_role_select.update(
                                                                    cx,
                                                                    |s, cx| {
                                                                        s.set_selected_value(
                                                                            &role_val, window, cx,
                                                                        )
                                                                    },
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    Button::new(("rbac-user-del", uid as usize))
                                                        .danger()
                                                        .small()
                                                        .label(
                                                            GovernanceMsg::RbacDeleteBtn
                                                                .get(locale),
                                                        )
                                                        .disabled(self.busy)
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.delete_user_confirmed(
                                                                    uid,
                                                                    uname_del.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                ),
                                        )
                                }))
                                .into_any_element()
                        }),
                        tokens,
                    )),
            )
    }

    fn render_groups_tab(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_edit = self.editing_group_id.is_some();
        let groups = self.groups.clone();
        let users = self.users.clone();

        div()
            .id("rbac-groups-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(section_group(
                        if is_edit {
                            GovernanceMsg::RbacGroupFormTitleEdit.get(locale)
                        } else {
                            GovernanceMsg::RbacGroupFormTitleCreate.get(locale)
                        },
                        None,
                        None,
                        settings_card(tokens)
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        GovernanceMsg::RbacGroupNameLabel.get(locale),
                                        Input::new(&self.group_name_input).into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        GovernanceMsg::RbacGroupDescLabel.get(locale),
                                        Input::new(&self.group_desc_input).into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                            .when(!users.is_empty(), |d| {
                                d.child(labeled_field(
                                    GovernanceMsg::RbacGroupMembersLabel.get(locale),
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(SPACE_XS))
                                        .children(users.into_iter().map(|u| {
                                            let uid = u.id;
                                            let chosen = self.group_member_ids.contains(&uid);
                                            Button::new(("rbac-grp-mem", uid as usize))
                                                .small()
                                                .label(u.username)
                                                .when(chosen, |b| b.primary())
                                                .when(!chosen, |b| b.secondary())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !this.group_member_ids.remove(&uid) {
                                                        this.group_member_ids.insert(uid);
                                                    }
                                                    cx.notify();
                                                }))
                                        }))
                                        .into_any_element(),
                                    None,
                                    tokens,
                                ))
                            })
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap(px(SPACE_SM))
                                    .when(is_edit, |d| {
                                        d.child(
                                            Button::new("rbac-grp-cancel-edit")
                                                .ghost()
                                                .label(GovernanceMsg::RbacCancelEditBtn.get(locale))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.reset_group_form(window, cx);
                                                })),
                                        )
                                    })
                                    .child(
                                        Button::new("rbac-grp-save")
                                            .primary()
                                            .label(GovernanceMsg::RbacSaveGroupBtn.get(locale))
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.save_group(window, cx);
                                            })),
                                    ),
                            ),
                        tokens,
                    ))
                    .child(section_group(
                        format_rbac_groups_list_header(groups.len(), locale),
                        None,
                        None,
                        section_card(tokens).child(if groups.is_empty() {
                            PanelEmpty::render(
                                IconName::Users,
                                GovernanceMsg::RbacGroupsEmptyTitle.get(locale),
                                Some(GovernanceMsg::RbacGroupsEmptySubtitle.get(locale).into()),
                                tokens,
                            )
                            .into_any_element()
                        } else {
                            div()
                                .flex()
                                .flex_col()
                                .children(groups.into_iter().map(|gv| {
                                    let gid = gv.group.id;
                                    let g_edit = gv.group.clone();
                                    let gname_del = gv.group.name.clone();
                                    let member_badge = format_rbac_member_count(
                                        gv.group.member_user_ids.len(),
                                        locale,
                                    );
                                    flat_row(tokens)
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(SPACE_2XS))
                                                .min_w_0()
                                                .flex_1()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(SPACE_SM))
                                                        .child(
                                                            div()
                                                                .text_size(px(FONT_MD))
                                                                .font_weight(
                                                                    gpui_kit::FontWeight::MEDIUM,
                                                                )
                                                                .text_color(ThemeTokens::color(
                                                                    tokens.text,
                                                                ))
                                                                .child(gv.group.name),
                                                        )
                                                        .child(neutral_badge(member_badge, tokens)),
                                                )
                                                .when_some(gv.group.description, |d, desc| {
                                                    d.child(
                                                        div()
                                                            .text_size(px(FONT_SM))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text_secondary,
                                                            ))
                                                            .truncate()
                                                            .child(desc),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_XS))
                                                .flex_shrink_0()
                                                .child(
                                                    Button::new(("rbac-grp-edit", gid as usize))
                                                        .ghost()
                                                        .small()
                                                        .label(
                                                            GovernanceMsg::RbacEditBtn.get(locale),
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.editing_group_id =
                                                                    Some(g_edit.id);
                                                                this.group_member_ids = g_edit
                                                                    .member_user_ids
                                                                    .iter()
                                                                    .copied()
                                                                    .collect();
                                                                this.group_name_input.update(
                                                                    cx,
                                                                    |i, cx| {
                                                                        i.set_value(
                                                                            g_edit.name.clone(),
                                                                            window,
                                                                            cx,
                                                                        )
                                                                    },
                                                                );
                                                                this.group_desc_input.update(
                                                                    cx,
                                                                    |i, cx| {
                                                                        i.set_value(
                                                                            g_edit
                                                                                .description
                                                                                .clone()
                                                                                .unwrap_or_default(),
                                                                            window,
                                                                            cx,
                                                                        )
                                                                    },
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    Button::new(("rbac-grp-del", gid as usize))
                                                        .danger()
                                                        .small()
                                                        .label(
                                                            GovernanceMsg::RbacDeleteBtn
                                                                .get(locale),
                                                        )
                                                        .disabled(self.busy)
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.delete_group_confirmed(
                                                                    gid,
                                                                    gname_del.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                ),
                                        )
                                }))
                                .into_any_element()
                        }),
                        tokens,
                    )),
            )
    }

    fn render_access_tab(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let connections = self.app_state.read(cx).connections.clone();
        let mode_select = styled_form_select(
            &self.policy_mode_select,
            tokens,
            self.policy_mode.eq_ignore_ascii_case("RESTRICTED"),
        )
        .id("rbac-policy-mode-sel");
        let gtype_select =
            styled_form_select(&self.grantee_type_select, tokens, false).id("rbac-gtype-sel");

        let grants = self
            .policy
            .as_ref()
            .map(|p| p.grants.clone())
            .unwrap_or_default();
        let is_group_grantee = self.grantee_type.eq_ignore_ascii_case("GROUP");
        let grantee_choices: Vec<(i64, String)> = if is_group_grantee {
            self.groups
                .iter()
                .map(|g| (g.group.id, g.group.name.clone()))
                .collect()
        } else {
            self.users
                .iter()
                .map(|u| (u.id, u.username.clone()))
                .collect()
        };
        let templates = self.templates.clone();

        div()
            .id("rbac-access-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(centered_content().child(if connections.is_empty() {
                section_card(tokens)
                    .child(PanelEmpty::render(
                        IconName::Database,
                        GovernanceMsg::RbacPolicyNoConns.get(locale),
                        None,
                        tokens,
                    ))
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_LG))
                    .child(section_group(
                        GovernanceMsg::RbacPolicyConnectionLabel.get(locale),
                        None,
                        None,
                        settings_card(tokens)
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(SPACE_XS))
                                    .children(connections.into_iter().map(|c| {
                                        let cid = c.id;
                                        let selected = self.policy_conn_id == Some(cid);
                                        Button::new(("rbac-pol-conn", cid as usize))
                                            .small()
                                            .label(c.name)
                                            .when(selected, |b| b.primary())
                                            .when(!selected, |b| b.secondary())
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.load_policy_for(cid, window, cx);
                                            }))
                                    })),
                            )
                            .child(labeled_field(
                                GovernanceMsg::RbacPolicyModeLabel.get(locale),
                                mode_select.into_any_element(),
                                None,
                                tokens,
                            )),
                        tokens,
                    ))
                    .child(section_group(
                        format_rbac_grants_header(grants.len(), locale),
                        None,
                        None,
                        settings_card(tokens)
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        GovernanceMsg::RbacPolicyGranteeTypeLabel.get(locale),
                                        gtype_select.into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        GovernanceMsg::RbacPolicyGranteeTargetLabel.get(locale),
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap(px(SPACE_XS))
                                            .children(grantee_choices.into_iter().map(
                                                |(gid, lbl)| {
                                                    let sel = self.selected_grantee_id == Some(gid);
                                                    Button::new(("rbac-grantee", gid as usize))
                                                        .small()
                                                        .label(lbl)
                                                        .when(sel, |b| b.primary())
                                                        .when(!sel, |b| b.secondary())
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.selected_grantee_id =
                                                                    Some(gid);
                                                                cx.notify();
                                                            },
                                                        ))
                                                },
                                            ))
                                            .into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                            .child(labeled_field(
                                GovernanceMsg::RbacPolicyTemplateLabel.get(locale),
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(SPACE_XS))
                                    .children(templates.into_iter().enumerate().map(|(ix, t)| {
                                        let key = t.key.clone();
                                        let sel = self.selected_template_key.as_deref()
                                            == Some(key.as_str());
                                        Button::new(("rbac-tpl", ix))
                                            .small()
                                            .label(t.name)
                                            .when(sel, |b| b.primary())
                                            .when(!sel, |b| b.secondary())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.selected_template_key = Some(key.clone());
                                                cx.notify();
                                            }))
                                    }))
                                    .into_any_element(),
                                None,
                                tokens,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .child(
                                        Button::new("rbac-add-grant")
                                            .secondary()
                                            .small()
                                            .label(
                                                GovernanceMsg::RbacPolicyAddGrantBtn.get(locale),
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.add_policy_grant(cx);
                                            })),
                                    ),
                            )
                            .child(if grants.is_empty() {
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(GovernanceMsg::RbacPolicyNoGrants.get(locale))
                                    .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .children(grants.into_iter().enumerate().map(|(ix, g)| {
                                        let gt = g.grantee_type.clone();
                                        let gid = g.grantee_id;
                                        let display = self.grantee_display_name(&gt, gid);
                                        let perms_txt = g
                                            .permissions
                                            .iter()
                                            .map(|p| format!("{p:?}"))
                                            .collect::<Vec<_>>()
                                            .join(", ");
                                        flat_row(tokens)
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(SPACE_2XS))
                                                    .min_w_0()
                                                    .flex_1()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(SPACE_SM))
                                                            .child(neutral_badge(gt.clone(), tokens))
                                                            .child(
                                                                div()
                                                                    .text_size(px(FONT_MD))
                                                                    .text_color(
                                                                        ThemeTokens::color(
                                                                            tokens.text,
                                                                        ),
                                                                    )
                                                                    .child(display),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_SM))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text_secondary,
                                                            ))
                                                            .truncate()
                                                            .child(perms_txt),
                                                    ),
                                            )
                                            .child(
                                                Button::new(("rbac-rm-grant", ix))
                                                    .ghost()
                                                    .small()
                                                    .label(
                                                        GovernanceMsg::RbacPolicyRemoveGrantBtn
                                                            .get(locale),
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if let Some(ref mut pol) = this.policy {
                                                            pol.grants.retain(|item| {
                                                                !(item.grantee_type == gt
                                                                    && item.grantee_id == gid)
                                                            });
                                                        }
                                                        cx.notify();
                                                    })),
                                            )
                                    }))
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .child(
                                        Button::new("rbac-save-policy")
                                            .primary()
                                            .label(GovernanceMsg::RbacPolicySaveBtn.get(locale))
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.save_policy(window, cx);
                                            })),
                                    ),
                            ),
                        tokens,
                    ))
                    .into_any_element()
            }))
    }
}

impl Render for UsersAccessPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale())
        };
        let ent = cx.entity();
        let sub_bar = SegmentedControl::new("rbac-sub-tab-ctrl").md().items(
            [
                (
                    RbacSubTab::Users,
                    SharedString::from(GovernanceMsg::RbacTabUsers.get(locale)),
                ),
                (
                    RbacSubTab::Groups,
                    SharedString::from(GovernanceMsg::RbacTabGroups.get(locale)),
                ),
                (
                    RbacSubTab::Access,
                    SharedString::from(GovernanceMsg::RbacTabAccess.get(locale)),
                ),
            ]
            .into_iter()
            .enumerate()
            .map(|(ix, (tab, lbl))| {
                let ent_c = ent.clone();
                SegmentedOption::new(("rbac-sub-tab", ix), lbl)
                    .selected(self.sub_tab == tab)
                    .on_select(move |_, cx| {
                        ent_c.update(cx, |this, cx| {
                            this.sub_tab = tab;
                            cx.notify();
                        });
                    })
            }),
        );

        let body = match self.sub_tab {
            RbacSubTab::Users => self.render_users_tab(&tokens, locale, cx).into_any_element(),
            RbacSubTab::Groups => self
                .render_groups_tab(&tokens, locale, cx)
                .into_any_element(),
            RbacSubTab::Access => self
                .render_access_tab(&tokens, locale, cx)
                .into_any_element(),
        };

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(SPACE_LG))
            .child(
                div()
                    .w_full()
                    .max_w(px(MGMT_CONTENT_MAX_W))
                    .mx_auto()
                    .flex_shrink_0()
                    .child(sub_bar),
            )
            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                d.child(
                    div()
                        .w_full()
                        .max_w(px(MGMT_CONTENT_MAX_W))
                        .mx_auto()
                        .flex_shrink_0()
                        .child(inline_feedback_banner(ok, msg, &tokens)),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::contains_cjk;

    #[test]
    fn pat_input_validation_enforces_name_expiry_and_selected_connections() {
        let empty = HashSet::new();
        assert!(validate_pat_inputs("  ", "ALL", &empty, "", Locale::En).is_err());
        assert!(validate_pat_inputs("ci", "ALL", &empty, "0", Locale::En).is_err());
        assert!(validate_pat_inputs("ci", "ALL", &empty, "-5", Locale::En).is_err());
        assert!(validate_pat_inputs("ci", "SELECTED", &empty, "30", Locale::En).is_err());

        let (name, exp, ids) = validate_pat_inputs("ci-read", "ALL", &empty, "30", Locale::En).unwrap();
        assert_eq!(name, "ci-read");
        assert_eq!(exp, Some(30));
        assert!(ids.is_empty());

        let selected = HashSet::from([9, 3]);
        let (_, exp2, ids2) =
            validate_pat_inputs("scoped", "SELECTED", &selected, "", Locale::ZhCn).unwrap();
        assert_eq!(exp2, None);
        assert_eq!(ids2, vec![3, 9]);
    }

    #[test]
    fn user_input_validation_requires_password_only_on_create() {
        assert!(validate_user_inputs("", "Alice", "pw", false, Locale::En).is_err());
        assert!(validate_user_inputs("alice", "Alice", "", false, Locale::En).is_err());

        let (u, d, pw) = validate_user_inputs("alice", "", "secret", false, Locale::En).unwrap();
        assert_eq!(u, "alice");
        assert_eq!(d, "alice");
        assert_eq!(pw.as_deref(), Some("secret"));

        let (u2, d2, pw2) =
            validate_user_inputs("alice", "Alice Chen", "", true, Locale::En).unwrap();
        assert_eq!(u2, "alice");
        assert_eq!(d2, "Alice Chen");
        assert_eq!(pw2, None);
    }

    #[test]
    fn rbac_select_items_are_trilingual_with_zero_cjk_in_english() {
        for &loc in Locale::ALL {
            let policy_modes = build_policy_mode_items(loc);
            assert_eq!(
                policy_modes
                    .iter()
                    .map(|it| it.value.as_str())
                    .collect::<Vec<_>>(),
                vec!["SHARED", "RESTRICTED"],
                "policy mode wire values must match Store::access_policy (SHARED/RESTRICTED)"
            );
            for items in [
                build_pat_scope_items(loc),
                build_rbac_role_items(loc),
                policy_modes,
                build_grantee_type_items(loc),
            ] {
                assert!(!items.is_empty());
                if loc == Locale::En {
                    for it in &items {
                        assert!(!contains_cjk(it.label.as_ref()));
                    }
                }
            }
        }
    }

    #[test]
    fn policy_mode_normalization_and_stale_response_guard() {
        assert_eq!(normalize_policy_mode("SHARED"), "SHARED");
        assert_eq!(normalize_policy_mode("open"), "SHARED");
        assert_eq!(normalize_policy_mode("RESTRICTED"), "RESTRICTED");
        assert_eq!(normalize_policy_mode(" restricted "), "RESTRICTED");

        assert!(should_apply_policy_response(3, 3, Some(10), Some(10)));
        assert!(!should_apply_policy_response(4, 3, Some(10), Some(10)));
        assert!(!should_apply_policy_response(3, 3, Some(11), Some(10)));
        assert!(!should_apply_policy_response(3, 3, None, Some(10)));
    }
}
