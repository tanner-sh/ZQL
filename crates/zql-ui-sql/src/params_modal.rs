use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ParentElement as _, Render, SharedString, Styled as _, Subscription,
    Window,
    assets::IconName,
    component::{
        Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputState},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use zql_core::CellValue;
use zql_ui_shell::{
    AppState, FONT_LG, FONT_SM, ICON_MD, MODAL_FORM_WIDTH, SPACE_LG, SPACE_MD, SPACE_XL,
    ThemeTokens, shortcuts::CloseModal,
};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParamValueType {
    String,
    Int,
    Float,
    Bool,
}

impl ParamValueType {
    pub fn label(&self) -> &'static str {
        match self {
            Self::String => "文本",
            Self::Int => "整数",
            Self::Float => "小数",
            Self::Bool => "布尔",
        }
    }

    pub fn cycle(self) -> Self {
        match self {
            Self::String => Self::Int,
            Self::Int => Self::Float,
            Self::Float => Self::Bool,
            Self::Bool => Self::String,
        }
    }

    pub fn parse(&self, raw: &str, is_null: bool) -> CellValue {
        if is_null {
            return CellValue::Null;
        }
        match self {
            Self::String => CellValue::String(raw.to_string()),
            Self::Int => raw
                .trim()
                .parse::<i64>()
                .map(CellValue::Int)
                .unwrap_or_else(|_| CellValue::String(raw.to_string())),
            Self::Float => raw
                .trim()
                .parse::<f64>()
                .map(CellValue::Float)
                .unwrap_or_else(|_| CellValue::String(raw.to_string())),
            Self::Bool => {
                let low = raw.trim().to_ascii_lowercase();
                CellValue::Bool(matches!(low.as_str(), "1" | "true" | "yes" | "on"))
            }
        }
    }
}

struct ParamEntry {
    name: String,
    input: Entity<InputState>,
    value_type: ParamValueType,
    is_null: bool,
}

pub type ParamSubmitCallback =
    Rc<dyn Fn(HashMap<String, CellValue>, &mut Window, &mut gpui_kit::App)>;

/// Modal prompting values for `:param` placeholders detected by `SqlParameters::parse`.
pub struct SqlParameterModal {
    app_state: Entity<AppState>,
    focus_handle: FocusHandle,
    open: bool,
    entries: Vec<ParamEntry>,
    on_submit: Option<ParamSubmitCallback>,
    _subscriptions: Vec<Subscription>,
}

impl SqlParameterModal {
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            focus_handle: cx.focus_handle(),
            open: false,
            entries: Vec::new(),
            on_submit: None,
            _subscriptions: vec![obs],
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open_for_params(
        &mut self,
        names: &[String],
        defaults: &HashMap<String, String>,
        on_submit: impl Fn(HashMap<String, CellValue>, &mut Window, &mut gpui_kit::App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.entries = names
            .iter()
            .map(|name| {
                let default_val = defaults.get(name).cloned().unwrap_or_default();
                let input = cx.new(|cx| {
                    let mut st = InputState::new(window, cx)
                        .placeholder(format!("输入 :{name} 的参数值"));
                    if !default_val.is_empty() {
                        st = st.default_value(default_val);
                    }
                    st
                });
                ParamEntry {
                    name: name.clone(),
                    input,
                    value_type: ParamValueType::String,
                    is_null: false,
                }
            })
            .collect();
        self.on_submit = Some(Rc::new(on_submit));
        self.open = true;
        if let Some(first) = self.entries.first() {
            first.input.update(cx, |i, cx| i.focus(window, cx));
        } else {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.on_submit = None;
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut map = HashMap::new();
        for e in &self.entries {
            let raw = e.input.read(cx).value();
            map.insert(e.name.clone(), e.value_type.parse(raw.as_ref(), e.is_null));
        }
        let cb = self.on_submit.take();
        self.open = false;
        cx.notify();
        if let Some(cb) = cb {
            cb(map, window, cx);
        }
    }
}

impl Render for SqlParameterModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let tokens = self.app_state.read(cx).tokens();

        let rows = self.entries.iter().enumerate().map(|(ix, entry)| {
            let is_null = entry.is_null;
            let type_label = entry.value_type.label();
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_MD))
                .child(
                    div()
                        .w(px(120.0))
                        .flex_shrink_0()
                        .text_size(px(FONT_SM))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.primary))
                        .truncate()
                        .child(format!(":{}", entry.name)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&entry.input).small().disabled(is_null)),
                )
                .child(
                    Button::new(SharedString::from(format!("param-type-{ix}")))
                        .ghost()
                        .xsmall()
                        .label(type_label)
                        .tooltip("切换参数类型")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(e) = this.entries.get_mut(ix) {
                                e.value_type = e.value_type.clone().cycle();
                                cx.notify();
                            }
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("param-null-{ix}")))
                        .ghost()
                        .xsmall()
                        .label(if is_null { "NULL ✓" } else { "NULL" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(e) = this.entries.get_mut(ix) {
                                e.is_null = !e.is_null;
                                cx.notify();
                            }
                        })),
                )
        });

        div()
            .id("sql-param-modal-backdrop")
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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close(cx)),
            )
            .child(
                div()
                    .id("sql-param-modal-card")
                    .w(px(MODAL_FORM_WIDTH.min(540.0)))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.popover_shadow())
                    .p(px(SPACE_XL))
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_LG))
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
                                    .gap(px(SPACE_MD))
                                    .child(
                                        Icon::new(IconName::Braces)
                                            .size(px(ICON_MD))
                                            .text_color(ThemeTokens::color(tokens.primary)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_LG))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child("绑定 SQL 参数"),
                                    ),
                            )
                            .child(
                                Button::new("param-modal-close")
                                    .ghost()
                                    .xsmall()
                                    .icon(ComponentIconName::Close)
                                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child("检测到命名参数占位符，请填写各参数值后继续执行："),
                    )
                    .child(
                        div()
                            .id("sql-param-list")
                            .min_h_0()
                            .max_h(px(300.0))
                            .overflow_y_scrollbar()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_MD))
                                    .children(rows),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(SPACE_MD))
                            .child(
                                Button::new("param-cancel")
                                    .ghost()
                                    .small()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                            )
                            .child(
                                Button::new("param-run")
                                    .primary()
                                    .small()
                                    .icon(IconName::Play)
                                    .label("执行查询")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit(window, cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}
