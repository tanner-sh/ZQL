use gpui_kit::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window,
    assets::IconName,
    component::{ActiveTheme as _, Icon, scroll::ScrollableElement as _},
    div, px,
};
use zql_engine::ExplainResponse;
use zql_ui_shell::{
    AppState, FONT_SM, ICON_SM, PanelEmpty, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS,
    ThemeTokens, null_pill,
};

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

        let mono_font = cx.theme().mono_font_family.clone();

        let insight_cards = resp.insights.iter().map(|ins| {
            let (color, icon) = match ins.severity.to_ascii_lowercase().as_str() {
                "danger" | "error" => (tokens.danger, IconName::CircleAlert),
                "warning" | "warn" => (tokens.warning, IconName::TriangleAlert),
                _ => (tokens.primary, IconName::Info),
            };
            div()
                .p(px(SPACE_MD))
                .rounded(ThemeTokens::radius_md())
                .bg(ThemeTokens::color_alpha(color, 0.08))
                .flex()
                .items_start()
                .gap(px(SPACE_MD))
                .child(
                    Icon::new(icon)
                        .size(px(ICON_SM))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(color)),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_2XS))
                        .child(
                            div()
                                .text_size(px(FONT_SM))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(color))
                                .child(ins.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(FONT_SM))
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
                    .px(px(SPACE_MD))
                    .py(px(SPACE_SM))
                    .text_size(px(FONT_SM))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .truncate()
                    .child(c.label.clone())
            }));

        let data_rows = resp.result.rows.iter().enumerate().map(|(rix, row)| {
            let bg = if rix % 2 == 1 {
                ThemeTokens::color(tokens.table_stripe)
            } else {
                ThemeTokens::color(tokens.surface)
            };
            div()
                .flex()
                .bg(bg)
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .children(row.iter().map(|cell| {
                    let mut cell_el = div()
                        .min_w(px(120.0))
                        .flex_1()
                        .px(px(SPACE_MD))
                        .py(px(SPACE_XS))
                        .flex()
                        .items_center()
                        .overflow_hidden();
                    if cell.is_null() {
                        cell_el = cell_el.child(null_pill(false, &tokens));
                    } else {
                        cell_el = cell_el.child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .font_family(mono_font.clone())
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(cell.as_display_string()),
                        );
                    }
                    cell_el
                }))
        });

        div()
            .id("explain-insights-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .p(px(SPACE_LG))
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_LG))
                    .children((!resp.insights.is_empty()).then(|| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_SM))
                            .children(insight_cards)
                    }))
                    .child(
                        div()
                            .rounded(ThemeTokens::radius_lg())
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .overflow_hidden()
                            .child(header_row)
                            .children(data_rows),
                    ),
            )
            .into_any_element()
    }
}
