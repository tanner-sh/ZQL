use gpui_kit::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window,
    assets::IconName,
    component::{Icon, scroll::ScrollableElement as _},
    div, px,
};
use zql_engine::ExplainResponse;
use zql_ui_shell::{AppState, FONT_SM, FONT_XS, PanelEmpty, ThemeTokens};

/// Displays `ExplainResponse` insights (full table scan, high cost, missing index warnings)
/// alongside the tabular execution plan output.
pub struct ExplainInsightsView {
    app_state: Entity<AppState>,
    response: Option<ExplainResponse>,
    _subscriptions: Vec<Subscription>,
}

impl ExplainInsightsView {
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            response: None,
            _subscriptions: vec![obs],
        }
    }

    pub fn set_response(&mut self, response: Option<ExplainResponse>, cx: &mut Context<Self>) {
        self.response = response;
        cx.notify();
    }
}

impl Render for ExplainInsightsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let Some(ref resp) = self.response else {
            return PanelEmpty::render(
                IconName::Zap,
                "暂无执行计划",
                Some("点击工具栏「执行计划 (EXPLAIN)」分析当前 SQL".into()),
                &tokens,
            )
            .into_any_element();
        };

        let insight_cards = resp.insights.iter().map(|ins| {
            let (color, icon) = match ins.severity.to_ascii_lowercase().as_str() {
                "danger" | "error" => (tokens.danger, IconName::CircleAlert),
                "warning" | "warn" => (tokens.warning, IconName::TriangleAlert),
                _ => (tokens.primary, IconName::Info),
            };
            div()
                .p(px(8.0))
                .rounded(ThemeTokens::radius_md())
                .bg(ThemeTokens::color_alpha(color, 0.10))
                .border_1()
                .border_color(ThemeTokens::color_alpha(color, 0.35))
                .flex()
                .items_start()
                .gap(px(8.0))
                .child(
                    Icon::new(icon)
                        .size(px(14.0))
                        .text_color(ThemeTokens::color(color)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(FONT_SM))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(color))
                                .child(ins.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(FONT_XS))
                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                .child(ins.detail.clone()),
                        ),
                )
        });

        let header_row = div()
            .flex()
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .children(resp.result.columns.iter().map(|c| {
                div()
                    .min_w(px(120.0))
                    .flex_1()
                    .px(px(8.0))
                    .py(px(5.0))
                    .text_size(px(FONT_XS))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(c.label.clone())
            }));

        let data_rows = resp.result.rows.iter().enumerate().map(|(rix, row)| {
            let bg = if rix % 2 == 1 {
                ThemeTokens::color(tokens.surface_subtle)
            } else {
                ThemeTokens::color(tokens.surface)
            };
            div()
                .flex()
                .bg(bg)
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .children(row.iter().map(|cell| {
                    div()
                        .min_w(px(120.0))
                        .flex_1()
                        .px(px(8.0))
                        .py(px(4.0))
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(if cell.is_null() {
                            tokens.text_secondary
                        } else {
                            tokens.text
                        }))
                        .child(if cell.is_null() {
                            "NULL".to_string()
                        } else {
                            cell.as_display_string()
                        })
                }))
        });

        div()
            .id("explain-insights-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .p(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .children((!resp.insights.is_empty()).then(|| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .children(insight_cards)
                    }))
                    .child(
                        div()
                            .rounded(ThemeTokens::radius_md())
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .overflow_hidden()
                            .child(header_row)
                            .children(data_rows),
                    ),
            )
            .into_any_element()
    }
}
