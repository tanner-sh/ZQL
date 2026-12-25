use crate::i18n::{ExplainMsg, explain as i18n_explain};
use gpui_kit::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window,
    assets::IconName,
    component::{ActiveTheme as _, Icon, scroll::ScrollableElement as _},
    div, px, relative,
};
use zql_core::i18n::{Locale, current_locale};
use zql_core::{CellValue, ResultColumn};
use zql_engine::ExplainResponse;
use zql_ui_shell::{
    AppState, FONT_GRID, FONT_MD, FONT_SM, FONT_XS, ICON_MD, PanelEmpty, ROW_GRID, SPACE_2XS,
    SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS, ThemeTokens, active_mono_font, null_pill, tinted_badge,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplainOpRisk {
    High,
    Medium,
    Efficient,
}

/// Classify a plan row into a concise scan/operator badge and semantic risk tier for `locale`.
pub fn classify_explain_operator_for(
    columns: &[ResultColumn],
    row: &[CellValue],
    locale: Locale,
) -> Option<(&'static str, ExplainOpRisk)> {
    // Check dedicated MySQL `type` column first when present
    for (ci, col) in columns.iter().enumerate() {
        if col.label.eq_ignore_ascii_case("type")
            && let Some(val) = row.get(ci)
            && !val.is_null()
        {
            let t = val.as_display_string();
            let up = t.trim().to_ascii_uppercase();
            match up.as_str() {
                "ALL" => return Some((ExplainMsg::OpAllFullTable.get(locale), ExplainOpRisk::High)),
                "INDEX" => {
                    return Some((ExplainMsg::OpIndexFullScan.get(locale), ExplainOpRisk::Medium));
                }
                "CONST" | "SYSTEM" => return Some(("CONST", ExplainOpRisk::Efficient)),
                "EQ_REF" => return Some(("EQ_REF", ExplainOpRisk::Efficient)),
                "REF" | "REF_OR_NULL" => {
                    return Some((ExplainMsg::OpRefIndex.get(locale), ExplainOpRisk::Efficient));
                }
                "RANGE" => {
                    return Some((ExplainMsg::OpRangeIndex.get(locale), ExplainOpRisk::Efficient));
                }
                _ => {}
            }
        }
    }

    let joined: String = row
        .iter()
        .filter(|c| !c.is_null())
        .map(CellValue::as_display_string)
        .collect::<Vec<_>>()
        .join(" ");
    let up = joined.to_ascii_uppercase();

    if up.contains("SEQ SCAN") {
        Some(("SEQ SCAN", ExplainOpRisk::High))
    } else if up.contains("TABLE ACCESS FULL") || up.contains("PHYSICALOP=\"TABLE SCAN\"") {
        Some(("FULL SCAN", ExplainOpRisk::High))
    } else if up.contains("SCAN TABLE")
        || (up.contains("SCAN ") && !up.contains("INDEX") && !up.contains("SEARCH "))
    {
        Some(("TABLE SCAN", ExplainOpRisk::High))
    } else if up.contains("USING FILESORT") || up.contains("USE TEMP B-TREE") {
        Some(("FILESORT", ExplainOpRisk::Medium))
    } else if up.contains("USING TEMPORARY") {
        Some(("TEMP TABLE", ExplainOpRisk::Medium))
    } else if up.contains("INDEX ONLY SCAN") || up.contains("COVERING INDEX") {
        Some(("INDEX ONLY", ExplainOpRisk::Efficient))
    } else if up.contains("BITMAP INDEX SCAN") || up.contains("BITMAP HEAP SCAN") {
        Some(("BITMAP IDX", ExplainOpRisk::Efficient))
    } else if up.contains("INDEX SEEK") || up.contains("CLUSTERED INDEX SEEK") {
        Some(("INDEX SEEK", ExplainOpRisk::Efficient))
    } else if up.contains("INDEX SCAN")
        || (up.contains("SEARCH ") && up.contains("USING") && up.contains("INDEX"))
        || up.contains("INDEX RANGE SCAN")
        || up.contains("INDEX UNIQUE SCAN")
    {
        Some(("INDEX SCAN", ExplainOpRisk::Efficient))
    } else if up.contains("HASH JOIN") {
        Some(("HASH JOIN", ExplainOpRisk::Medium))
    } else if up.starts_with("SORT") || up.contains("->  SORT") || up.contains("PHYSICALOP=\"SORT\"")
    {
        Some(("SORT", ExplainOpRisk::Medium))
    } else {
        None
    }
}

/// Classify a plan row into a concise scan/operator badge and semantic risk tier using [`current_locale`].
pub fn classify_explain_operator(
    columns: &[ResultColumn],
    row: &[CellValue],
) -> Option<(&'static str, ExplainOpRisk)> {
    classify_explain_operator_for(columns, row, current_locale())
}

fn parse_trailing_range_number(haystack: &str, key: &str) -> Option<f64> {
    let idx = haystack.find(key)?;
    let after = &haystack[idx + key.len()..];
    let segment = after
        .split(|c: char| c.is_whitespace() || matches!(c, ')' | ',' | ';'))
        .next()?;
    let target = match segment.split_once("..") {
        Some((_, total)) => total,
        None => segment,
    };
    let clean: String = target
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    clean
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(|v| v.max(0.0))
}

/// Extract a comparable cost or row-estimate magnitude from a single EXPLAIN plan row.
pub fn extract_explain_row_metric(columns: &[ResultColumn], row: &[CellValue]) -> Option<f64> {
    // 1. PostgreSQL / verbose text format: `(cost=0.00..1854.20 rows=50000 width=64)`
    for cell in row {
        if let CellValue::String(s) = cell {
            let low = s.to_ascii_lowercase();
            if let Some(actual) = parse_trailing_range_number(&low, "actual time=")
                && actual > 0.0
            {
                return Some(actual);
            }
            if let Some(cost) = parse_trailing_range_number(&low, "cost=") {
                return Some(cost);
            }
            if let Some(rows) = parse_trailing_range_number(&low, "rows=") {
                return Some(rows);
            }
        }
    }

    // 2. Tabular EXPLAIN columns (`cost`, `total_cost`, `subtree_cost`, `rows`, `cardinality`)
    for target in ["cost", "total_cost", "subtree_cost", "est_rows", "rows", "cardinality"] {
        for (ci, col) in columns.iter().enumerate() {
            if col.label.eq_ignore_ascii_case(target)
                && let Some(val) = row.get(ci)
            {
                match val {
                    CellValue::Int(n) => return Some((*n as f64).max(0.0)),
                    CellValue::Float(f) if f.is_finite() => return Some(f.max(0.0)),
                    CellValue::String(s) => {
                        if let Ok(v) = s.trim().parse::<f64>()
                            && v.is_finite()
                        {
                            return Some(v.max(0.0));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    None
}

/// Displays `ExplainResponse` insights (full table scan, high cost, missing index warnings)
/// alongside the tabular execution plan output with scan-risk badges and 3-tier Cost/Rows heat bars.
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

    pub fn has_response(&self) -> bool {
        self.response.is_some()
    }

    pub fn set_response(&mut self, response: Option<ExplainResponse>, cx: &mut Context<Self>) {
        self.response = response;
        cx.notify();
    }
}

impl Render for ExplainInsightsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let s = self.app_state.read(cx);
            (s.tokens(), s.locale())
        };
        let Some(ref resp) = self.response else {
            return PanelEmpty::render(
                IconName::Zap,
                ExplainMsg::EmptyTitle.get(locale),
                Some(ExplainMsg::EmptySubtitle.get(locale).into()),
                &tokens,
            )
            .into_any_element();
        };

        let mono_font = cx.theme().mono_font_family.clone();
        let is_dark = tokens.mode.is_dark();

        let metrics: Vec<Option<f64>> = resp
            .result
            .rows
            .iter()
            .map(|r| extract_explain_row_metric(&resp.result.columns, r))
            .collect();
        let max_metric = metrics
            .iter()
            .filter_map(|m| *m)
            .fold(0.0_f64, f64::max);
        let show_heat_col = max_metric > 0.0;
        let high_risk_count = resp
            .result
            .rows
            .iter()
            .filter(|r| {
                matches!(
                    classify_explain_operator_for(&resp.result.columns, r, locale),
                    Some((_, ExplainOpRisk::High))
                )
            })
            .count();

        let summary_strip = div()
            .px(px(SPACE_LG))
            .py(px(SPACE_SM))
            .rounded(ThemeTokens::radius_md())
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(SPACE_MD))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .child(tinted_badge(
                        ExplainMsg::SummaryBadge.get(locale),
                        tokens.primary,
                        &tokens,
                    ))
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child(i18n_explain::format_operator_steps(
                                resp.result.rows.len(),
                                locale,
                            )),
                    )
                    .children((high_risk_count > 0).then(|| {
                        tinted_badge(
                            i18n_explain::format_full_table_scans(high_risk_count, locale),
                            tokens.danger,
                            &tokens,
                        )
                    }))
                    .children((high_risk_count == 0 && !resp.result.rows.is_empty()).then(|| {
                        tinted_badge(
                            ExplainMsg::IndexPathFriendly.get(locale),
                            tokens.success,
                            &tokens,
                        )
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .children(show_heat_col.then(|| {
                        tinted_badge(
                            i18n_explain::format_peak_cost(max_metric, locale),
                            if high_risk_count > 0 {
                                tokens.warning
                            } else {
                                tokens.plan_heat_low
                            },
                            &tokens,
                        )
                    }))
                    .child(tinted_badge(
                        i18n_explain::format_analysis_elapsed(resp.result.elapsed_ms, locale),
                        tokens.code_type,
                        &tokens,
                    )),
            );

        let insight_cards = resp.insights.iter().map(|ins| {
            let (color, icon) = match ins.severity.to_ascii_lowercase().as_str() {
                "danger" | "error" => (tokens.danger, IconName::CircleAlert),
                "warning" | "warn" => (tokens.warning, IconName::TriangleAlert),
                _ => (tokens.success, IconName::CircleCheck),
            };
            let (fg, bg, border) = tokens.badge_tint(color);
            div()
                .relative()
                .pl(px(SPACE_LG + 3.0))
                .pr(px(SPACE_LG))
                .py(px(SPACE_MD))
                .rounded(ThemeTokens::radius_md())
                .bg(bg)
                .border_1()
                .border_color(border)
                .overflow_hidden()
                .flex()
                .items_start()
                .gap(px(SPACE_MD))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(3.0))
                        .bg(ThemeTokens::color(color)),
                )
                .child(
                    Icon::new(icon)
                        .size(px(ICON_MD))
                        .flex_shrink_0()
                        .text_color(fg),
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
                                .text_size(px(FONT_MD))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(fg)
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

        let mut header_row = div()
            .h(px(ROW_GRID))
            .flex()
            .items_center()
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .children(resp.result.columns.iter().map(|c| {
                div()
                    .min_w(px(120.0))
                    .flex_1()
                    .h_full()
                    .px(px(SPACE_MD))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(FONT_SM))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child(c.label.clone()),
                    )
            }));
        if show_heat_col {
            header_row = header_row.child(
                div()
                    .w(px(136.0))
                    .flex_shrink_0()
                    .h_full()
                    .px(px(SPACE_MD))
                    .flex()
                    .items_center()
                    .justify_end()
                    .text_size(px(FONT_SM))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(ExplainMsg::CostHeatHeader.get(locale)),
            );
        }

        let single_col_plan = resp.result.columns.len() == 1;
        let data_rows = resp.result.rows.iter().enumerate().map(|(rix, row)| {
            let op_badge = classify_explain_operator_for(&resp.result.columns, row, locale);
            let ratio = metrics
                .get(rix)
                .and_then(|m| *m)
                .filter(|_| max_metric > 0.0)
                .map(|m| ((m / max_metric) as f32).clamp(0.0, 1.0));
            let is_bottleneck = ratio.is_some_and(|r| r >= 0.75)
                || ( !show_heat_col && matches!(op_badge, Some((_, ExplainOpRisk::High))) );

            let bg = if is_bottleneck {
                ThemeTokens::color_alpha(tokens.danger, if is_dark { 0.09 } else { 0.05 })
            } else if rix % 2 == 1 {
                ThemeTokens::color(tokens.table_stripe)
            } else {
                ThemeTokens::color(tokens.surface)
            };

            let mut row_div = div()
                .relative()
                .min_h(px(ROW_GRID))
                .flex()
                .items_center()
                .bg(bg)
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border_subtle));

            if is_bottleneck {
                row_div = row_div.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(2.5))
                        .bg(ThemeTokens::color(tokens.danger)),
                );
            }

            row_div = row_div.children(row.iter().enumerate().map(|(cix, cell)| {
                let mut cell_el = div()
                    .min_w(px(120.0))
                    .flex_1()
                    .h(px(ROW_GRID))
                    .px(px(SPACE_MD))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .overflow_hidden();

                // Attach scan-type semantic badge on the first primary plan text column
                if ((single_col_plan && cix == 0)
                    || (!single_col_plan
                        && resp
                            .result
                            .columns
                            .get(cix)
                            .is_some_and(|c| {
                                matches!(
                                    c.label.to_ascii_lowercase().as_str(),
                                    "type" | "operation" | "detail" | "query plan" | "plan_table_output"
                                )
                            })))
                    && let Some((tag, risk)) = op_badge
                {
                    let accent = match risk {
                        ExplainOpRisk::High => tokens.danger,
                        ExplainOpRisk::Medium => tokens.warning,
                        ExplainOpRisk::Efficient => tokens.success,
                    };
                    let (fg, b_bg, b_border) = tokens.badge_tint(accent);
                    cell_el = cell_el.child(
                        div()
                            .px(px(SPACE_XS))
                            .py(px(1.0))
                            .rounded(ThemeTokens::radius_xs())
                            .bg(b_bg)
                            .border_1()
                            .border_color(b_border)
                            .flex_shrink_0()
                            .font_family(active_mono_font())
                            .text_size(px(FONT_XS))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .child(tag),
                    );
                }

                if cell.is_null() {
                    cell_el = cell_el.child(null_pill(false, &tokens));
                } else {
                    let is_num = matches!(cell, CellValue::Int(_) | CellValue::Float(_));
                    let raw = cell.as_display_string();
                    if let Some((indent, after_arrow)) = raw.split_once("->") {
                        cell_el = cell_el
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(mono_font.clone())
                                    .text_size(px(FONT_GRID))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(ThemeTokens::color(tokens.primary))
                                    .child(SharedString::from(format!("{indent}→"))),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .font_family(mono_font.clone())
                                    .text_size(px(FONT_GRID))
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child(after_arrow.trim_start().to_string()),
                            );
                    } else {
                        cell_el = cell_el.child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .font_family(mono_font.clone())
                                .text_size(px(FONT_GRID))
                                .text_color(ThemeTokens::color(if is_num {
                                    tokens.code_number
                                } else {
                                    tokens.text
                                }))
                                .child(raw),
                        );
                    }
                }
                cell_el
            }));

            if show_heat_col {
                let r = ratio.unwrap_or(0.0);
                let pct = (r * 100.0).round() as u32;
                let bar_hex = if r >= 0.75 {
                    tokens.danger
                } else if r >= 0.35 {
                    tokens.warning
                } else {
                    tokens.plan_heat_low
                };
                row_div = row_div.child(
                    div()
                        .w(px(136.0))
                        .flex_shrink_0()
                        .h(px(ROW_GRID))
                        .px(px(SPACE_MD))
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(SPACE_SM))
                        .child(
                            div()
                                .w(px(72.0))
                                .h(px(6.0))
                                .rounded(px(3.0))
                                .bg(ThemeTokens::color(tokens.surface_inset))
                                .overflow_hidden()
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(r.max(0.04)))
                                        .rounded(px(3.0))
                                        .bg(ThemeTokens::color(bar_hex)),
                                ),
                        )
                        .child(
                            div()
                                .w(px(34.0))
                                .text_right()
                                .font_family(mono_font.clone())
                                .text_size(px(FONT_XS))
                                .font_weight(if r >= 0.75 {
                                    gpui_kit::FontWeight::SEMIBOLD
                                } else {
                                    gpui_kit::FontWeight::MEDIUM
                                })
                                .text_color(ThemeTokens::color(if ratio.is_some() {
                                    bar_hex
                                } else {
                                    tokens.text_disabled
                                }))
                                .child(if ratio.is_some() {
                                    format!("{pct}%")
                                } else {
                                    "—".to_string()
                                }),
                        ),
                );
            }

            row_div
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
                    .gap(px(SPACE_MD))
                    .child(summary_strip)
                    .children((!resp.insights.is_empty()).then(|| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_SM))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn col(label: &str) -> ResultColumn {
        ResultColumn {
            key: label.into(),
            label: label.into(),
            type_name: None,
            nullable: true,
            source_table: None,
            source_column: None,
            editable: false,
            remarks: None,
        }
    }

    #[test]
    fn classifies_scan_operators_and_extracts_pg_and_tabular_metrics() {
        let pg_cols = vec![col("QUERY PLAN")];
        let seq_row = vec![CellValue::String(
            "  ->  Seq Scan on orders  (cost=0.00..1850.50 rows=50000 width=64)".into(),
        )];
        assert_eq!(
            classify_explain_operator(&pg_cols, &seq_row),
            Some(("SEQ SCAN", ExplainOpRisk::High))
        );
        assert_eq!(
            extract_explain_row_metric(&pg_cols, &seq_row),
            Some(1850.50)
        );

        let idx_row = vec![CellValue::String(
            "  ->  Index Only Scan using idx_users_id on users  (cost=0.29..8.31 rows=1 width=8)"
                .into(),
        )];
        assert_eq!(
            classify_explain_operator(&pg_cols, &idx_row),
            Some(("INDEX ONLY", ExplainOpRisk::Efficient))
        );
        assert_eq!(extract_explain_row_metric(&pg_cols, &idx_row), Some(8.31));

        let mysql_cols = vec![col("type"), col("rows"), col("Extra")];
        let mysql_all = vec![
            CellValue::String("ALL".into()),
            CellValue::Int(12000),
            CellValue::String("Using where; Using filesort".into()),
        ];
        assert_eq!(
            classify_explain_operator_for(&mysql_cols, &mysql_all, Locale::ZhCn),
            Some((ExplainMsg::OpAllFullTable.get(Locale::ZhCn), ExplainOpRisk::High))
        );
        assert_eq!(
            classify_explain_operator_for(&mysql_cols, &mysql_all, Locale::ZhTw),
            Some((ExplainMsg::OpAllFullTable.get(Locale::ZhTw), ExplainOpRisk::High))
        );
        assert_eq!(
            classify_explain_operator_for(&mysql_cols, &mysql_all, Locale::En),
            Some(("ALL FULL", ExplainOpRisk::High))
        );
        assert_eq!(
            extract_explain_row_metric(&mysql_cols, &mysql_all),
            Some(12000.0)
        );
    }
}
