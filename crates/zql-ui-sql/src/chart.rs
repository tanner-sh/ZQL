use gpui_kit::{
    Bounds, Context, Entity, InteractiveElement as _, IntoElement, MouseButton, MouseMoveEvent,
    ParentElement as _, PathBuilder, Pixels, Point, Render, SharedString, Styled as _, Subscription,
    Window,
    assets::IconName,
    canvas,
    component::Icon,
    div, fill, point, px, size,
};
use std::cell::Cell;
use std::f32::consts::TAU;
use std::rc::Rc;
use zql_core::{
    ChartType, SqlResult,
    chart_model::{
        ChartConfig, ChartModel, MAX_SERIES, ROW_NUMBER_CATEGORY, build_chart_model,
        chartable_columns, nice_ticks, suggest_chart_config,
    },
};
use zql_ui_shell::{
    AppState, FONT_SM, FONT_XS, ICON_SM, PanelEmpty, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM,
    SPACE_XS, ThemeTokens,
};

/// Hovered data point tooltip info computed from chart canvas hit-testing.
#[derive(Clone, Debug, PartialEq)]
pub struct ChartHoverTooltip {
    pub category: String,
    pub series_label: String,
    pub value: f64,
    pub percent: Option<f64>,
    pub color_hex: u32,
    pub local_x: f32,
    pub local_y: f32,
}

/// Pure hit-testing helper for Bar, Line, and Pie charts given canvas bounds and mouse position.
pub fn hit_test_chart(
    bounds: Bounds<Pixels>,
    mouse: Point<Pixels>,
    model: &ChartModel,
    palette: &[u32; 8],
) -> Option<ChartHoverTooltip> {
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let mx: f32 = mouse.x.into();
    let my: f32 = mouse.y.into();
    if mx < ox || mx > ox + w || my < oy || my > oy + h || w < 40.0 || h < 40.0 {
        return None;
    }
    let lx = mx - ox;
    let ly = my - oy;

    match model.chart_type {
        ChartType::Pie => {
            let series = model.series.first()?;
            let values: Vec<f64> = series
                .values
                .iter()
                .map(|v| v.unwrap_or(0.0).max(0.0))
                .collect();
            let total: f64 = values.iter().sum();
            if total <= 0.0 {
                return None;
            }
            let cx = w * 0.5;
            let cy = h * 0.5;
            let radius = (w.min(h) * 0.42).max(16.0);
            let dx = lx - cx;
            let dy = ly - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > radius {
                return None;
            }
            let mut angle = dy.atan2(dx) + TAU * 0.25;
            if angle < 0.0 {
                angle += TAU;
            }
            let mut acc = 0.0f32;
            for (ix, &val) in values.iter().enumerate() {
                if val <= 0.0 {
                    continue;
                }
                let sweep = ((val / total) as f32) * TAU;
                if angle >= acc && angle <= acc + sweep {
                    return Some(ChartHoverTooltip {
                        category: model.categories.get(ix).cloned().unwrap_or_default(),
                        series_label: series.label.clone(),
                        value: val,
                        percent: Some((val / total) * 100.0),
                        color_hex: palette[ix % palette.len()],
                        local_x: lx,
                        local_y: ly,
                    });
                }
                acc += sweep;
            }
            None
        }
        ChartType::Bar => {
            let pad_l = 24.0;
            let pad_r = 16.0;
            let plot_w = (w - pad_l - pad_r).max(10.0);
            let cat_count = model.categories.len();
            let series_count = model.series.len();
            if cat_count == 0 || series_count == 0 || lx < pad_l || lx > pad_l + plot_w {
                return None;
            }
            let group_w = plot_w / cat_count as f32;
            let c_ix = (((lx - pad_l) / group_w).floor() as usize).min(cat_count - 1);
            let rel_in_group = (lx - pad_l) - c_ix as f32 * group_w;
            let bar_gap = (group_w * 0.14).clamp(2.0, 12.0);
            let bar_w = ((group_w - bar_gap * 2.0) / series_count as f32).max(2.0);
            let s_ix = (((rel_in_group - bar_gap) / bar_w).floor().max(0.0) as usize)
                .min(series_count - 1);
            let series = model.series.get(s_ix)?;
            let val = series.values.get(c_ix).and_then(|v| *v)?;
            Some(ChartHoverTooltip {
                category: model.categories.get(c_ix).cloned().unwrap_or_default(),
                series_label: series.label.clone(),
                value: val,
                percent: None,
                color_hex: palette[series.slot % palette.len()],
                local_x: lx,
                local_y: ly,
            })
        }
        ChartType::Line => {
            let pad_l = 24.0;
            let pad_r = 16.0;
            let pad_t = 12.0;
            let pad_b = 18.0;
            let plot_w = (w - pad_l - pad_r).max(10.0);
            let plot_h = (h - pad_t - pad_b).max(10.0);
            let cat_count = model.categories.len();
            if cat_count == 0 || lx < pad_l - 8.0 || lx > pad_l + plot_w + 8.0 {
                return None;
            }
            let y_min = model.min;
            let y_max = model.max;
            let span = (y_max - y_min).max(1e-6);
            let c_ix = if cat_count <= 1 {
                0
            } else {
                let t = ((lx - pad_l) / plot_w).clamp(0.0, 1.0);
                ((t * (cat_count - 1) as f32).round() as usize).min(cat_count - 1)
            };
            // Pick closest series point vertically at c_ix
            let mut best: Option<(f32, ChartHoverTooltip)> = None;
            for series in &model.series {
                let Some(val) = series.values.get(c_ix).and_then(|v| *v) else {
                    continue;
                };
                let py = pad_t + plot_h * (((y_max - val) / span) as f32).clamp(0.0, 1.0);
                let dy = (ly - py).abs();
                if best.as_ref().is_none_or(|(d, _)| dy < *d) {
                    best = Some((
                        dy,
                        ChartHoverTooltip {
                            category: model.categories.get(c_ix).cloned().unwrap_or_default(),
                            series_label: series.label.clone(),
                            value: val,
                            percent: None,
                            color_hex: palette[series.slot % palette.len()],
                            local_x: lx,
                            local_y: ly,
                        },
                    ));
                }
            }
            best.map(|(_, tip)| tip)
        }
    }
}

/// Pure GPUI Canvas-rendered Result Chart (Bar / Line / Pie) operating strictly on the
/// currently loaded result batch (never re-queries DB), powered by `zql_core::chart_model`.
pub struct ResultChartView {
    app_state: Entity<AppState>,
    result: Option<SqlResult>,
    config: Option<ChartConfig>,
    canvas_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    hovered_tip: Option<ChartHoverTooltip>,
    _subscriptions: Vec<Subscription>,
}

impl ResultChartView {
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            result: None,
            config: None,
            canvas_bounds: Rc::new(Cell::new(None)),
            hovered_tip: None,
            _subscriptions: vec![obs],
        }
    }

    pub fn set_result(&mut self, result: Option<SqlResult>, cx: &mut Context<Self>) {
        self.config = result
            .as_ref()
            .and_then(|r| suggest_chart_config(&r.columns, &r.rows));
        self.result = result;
        self.hovered_tip = None;
        cx.notify();
    }

    pub fn current_model(&self) -> Option<ChartModel> {
        let res = self.result.as_ref()?;
        let cfg = self.config.as_ref()?;
        build_chart_model(&res.columns, &res.rows, cfg)
    }
}

impl Render for ResultChartView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let palette = tokens.chart_series;

        let Some(ref res) = self.result else {
            return PanelEmpty::render(
                IconName::Layers,
                "暂无可图表化的结果集",
                Some("执行返回至少一列数值的查询后可切换图表视图".into()),
                &tokens,
            )
            .into_any_element();
        };

        let cols = chartable_columns(&res.columns, &res.rows);
        if cols.value_columns.is_empty() {
            return PanelEmpty::render(
                IconName::Info,
                "当前结果集不包含可绘图的数值列",
                Some("至少需要一列数值类型数据才能生成柱状图 / 折线图 / 饼图".into()),
                &tokens,
            )
            .into_any_element();
        }

        let cfg = match self.config.clone() {
            Some(c) => c,
            None => {
                let Some(suggested) = suggest_chart_config(&res.columns, &res.rows) else {
                    return PanelEmpty::render(IconName::Info, "无法构建图表配置", None, &tokens)
                        .into_any_element();
                };
                self.config = Some(suggested.clone());
                suggested
            }
        };

        let model = build_chart_model(&res.columns, &res.rows, &cfg);

        // Chart type selector (Bar / Line / Pie)
        let type_buttons = [
            (ChartType::Bar, "柱状图"),
            (ChartType::Line, "折线图"),
            (ChartType::Pie, "饼图"),
        ]
        .into_iter()
        .map(|(ct, label)| {
            let active = cfg.chart_type == ct;
            let hover_bg = ThemeTokens::color(tokens.surface_hover);
            div()
                .id(SharedString::from(format!("chart-type-{label}")))
                .px(px(SPACE_MD))
                .py(px(SPACE_XS))
                .rounded(ThemeTokens::radius_md())
                .bg(if active {
                    ThemeTokens::color(tokens.surface_active)
                } else {
                    ThemeTokens::transparent()
                })
                .text_size(px(FONT_SM))
                .font_weight(if active {
                    gpui_kit::FontWeight::MEDIUM
                } else {
                    gpui_kit::FontWeight::NORMAL
                })
                .text_color(ThemeTokens::color(if active {
                    tokens.text
                } else {
                    tokens.text_secondary
                }))
                .hover(move |s| s.bg(hover_bg))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(ref mut c) = this.config {
                            c.chart_type = ct;
                            cx.notify();
                        }
                    }),
                )
                .child(label)
        });

        // Category column pills (all available columns + __row_number__, no arbitrary truncation)
        let mut cat_options: Vec<(String, String)> = cols
            .category_columns
            .iter()
            .map(|c| (c.key.clone(), c.label.clone()))
            .collect();
        cat_options.push((ROW_NUMBER_CATEGORY.to_string(), "行号".to_string()));
        let cat_pills = cat_options.into_iter().map(|(key, label)| {
            let active = cfg.category_key == key;
            let key_click = key.clone();
            let hover_bg = ThemeTokens::color(tokens.surface_hover);
            div()
                .id(SharedString::from(format!("chart-cat-{key}")))
                .px(px(SPACE_SM))
                .py(px(SPACE_2XS))
                .rounded(ThemeTokens::radius_md())
                .bg(if active {
                    ThemeTokens::color(tokens.surface_active)
                } else {
                    ThemeTokens::color(tokens.surface_subtle)
                })
                .text_size(px(FONT_XS))
                .font_weight(if active {
                    gpui_kit::FontWeight::MEDIUM
                } else {
                    gpui_kit::FontWeight::NORMAL
                })
                .text_color(ThemeTokens::color(if active {
                    tokens.text
                } else {
                    tokens.text_secondary
                }))
                .hover(move |s| s.bg(hover_bg))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(ref mut c) = this.config {
                            c.category_key = key_click.clone();
                            cx.notify();
                        }
                    }),
                )
                .child(label)
        });

        // Multi-series toggle pills (pinned 8-slot color dots)
        let series_pills = cols.value_columns.iter().enumerate().map(|(ix, col)| {
            let active = cfg.value_keys.contains(&col.key);
            let slot_color = palette[ix % palette.len()];
            let key_click = col.key.clone();
            div()
                .id(SharedString::from(format!("chart-series-{}", col.key)))
                .px(px(SPACE_SM))
                .py(px(SPACE_2XS))
                .rounded(ThemeTokens::radius_md())
                .bg(if active {
                    ThemeTokens::color_alpha(slot_color, 0.14)
                } else {
                    ThemeTokens::color(tokens.surface_subtle)
                })
                .flex()
                .items_center()
                .gap(px(SPACE_XS))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(ref mut c) = this.config {
                            if let Some(pos) = c.value_keys.iter().position(|k| k == &key_click) {
                                if c.value_keys.len() > 1 {
                                    c.value_keys.remove(pos);
                                }
                            } else if c.value_keys.len() < MAX_SERIES {
                                c.value_keys.push(key_click.clone());
                            }
                            cx.notify();
                        }
                    }),
                )
                .child(
                    div()
                        .w(px(SPACE_MD))
                        .h(px(SPACE_MD))
                        .rounded(px(99.0))
                        .bg(ThemeTokens::color(slot_color)),
                )
                .child(
                    div()
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(if active {
                            tokens.text
                        } else {
                            tokens.text_secondary
                        }))
                        .child(col.label.clone()),
                )
        });

        let toolbar = div()
            .w_full()
            .flex_shrink_0()
            .px(px(SPACE_LG))
            .py(px(SPACE_SM))
            .bg(ThemeTokens::color(tokens.surface))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_LG))
            .child(div().flex().items_center().gap(px(SPACE_XS)).children(type_buttons))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .child(
                        div()
                            .text_size(px(FONT_XS))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child("维度:"),
                    )
                    .children(cat_pills),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .child(
                        div()
                            .text_size(px(FONT_XS))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child("指标:"),
                    )
                    .children(series_pills),
            );

        let Some(model) = model else {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(toolbar)
                .child(PanelEmpty::render(
                    IconName::Info,
                    "所选列无有效数值可绘制",
                    None,
                    &tokens,
                ))
                .into_any_element();
        };

        let notices_bar = (!model.notices.is_empty()).then(|| {
            div()
                .flex_shrink_0()
                .px(px(SPACE_LG))
                .py(px(SPACE_XS))
                .bg(ThemeTokens::color_alpha(tokens.warning, 0.08))
                .border_b_1()
                .border_color(ThemeTokens::color_alpha(tokens.warning, 0.25))
                .flex()
                .items_center()
                .gap(px(SPACE_SM))
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(ICON_SM))
                        .text_color(ThemeTokens::color(tokens.warning)),
                )
                .child(
                    div()
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.warning))
                        .child(model.notices.join(" · ")),
                )
        });

        let model_for_paint = model.clone();
        let model_for_hover = model.clone();
        let grid_color = ThemeTokens::color(tokens.border_subtle);
        let axis_color = ThemeTokens::color(tokens.border);
        let bounds_slot = self.canvas_bounds.clone();

        let chart_canvas = canvas(
            |_bounds, _window, _cx| {},
            move |bounds, _, window, _cx| {
                bounds_slot.set(Some(bounds));
                paint_chart(
                    bounds,
                    &model_for_paint,
                    &palette,
                    grid_color,
                    axis_color,
                    window,
                );
            },
        )
        .size_full();

        let hover_tooltip = self.hovered_tip.as_ref().map(|tip| {
            let val_str = match tip.percent {
                Some(pct) => format!("{:.2} ({pct:.1}%)", tip.value),
                None => {
                    if tip.value.fract().abs() < 1e-6 {
                        format!("{:.0}", tip.value)
                    } else {
                        format!("{:.2}", tip.value)
                    }
                }
            };
            let tip_left = (tip.local_x + 14.0).max(SPACE_MD);
            let tip_top = (tip.local_y - 36.0).max(SPACE_MD);
            div()
                .absolute()
                .left(px(tip_left))
                .top(px(tip_top))
                .px(px(SPACE_MD))
                .py(px(SPACE_SM))
                .rounded(ThemeTokens::radius_lg())
                .bg(ThemeTokens::color(tokens.surface_raised))
                .border_1()
                .border_color(ThemeTokens::color(tokens.border))
                .shadow(tokens.popover_shadow())
                .flex()
                .flex_col()
                .gap(px(SPACE_2XS))
                .child(
                    div()
                        .text_size(px(FONT_XS))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(ThemeTokens::color(tokens.text))
                        .child(tip.category.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .text_size(px(FONT_XS))
                        .child(
                            div()
                                .w(px(SPACE_MD))
                                .h(px(SPACE_MD))
                                .rounded(ThemeTokens::radius_xs())
                                .bg(ThemeTokens::color(tip.color_hex)),
                        )
                        .child(
                            div()
                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                .child(format!("{}:", tip.series_label)),
                        )
                        .child(
                            div()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(val_str),
                        ),
                )
        });

        // Bottom legend + tick summary
        let ticks = nice_ticks(model.min, model.max, 5);
        let legend = div()
            .flex_shrink_0()
            .px(px(SPACE_LG))
            .py(px(SPACE_SM))
            .bg(ThemeTokens::color(tokens.surface))
            .border_t_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_MD))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(SPACE_LG))
                    .children(if model.chart_type == ChartType::Pie {
                        model
                            .categories
                            .iter()
                            .enumerate()
                            .map(|(ix, cat)| {
                                let c = palette[ix % palette.len()];
                                let val = model
                                    .series
                                    .first()
                                    .and_then(|s| s.values.get(ix))
                                    .and_then(|v| *v)
                                    .unwrap_or(0.0);
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_XS))
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child(
                                        div()
                                            .w(px(SPACE_MD))
                                            .h(px(SPACE_MD))
                                            .rounded(ThemeTokens::radius_xs())
                                            .bg(ThemeTokens::color(c)),
                                    )
                                    .child(format!("{cat}: {val:.2}"))
                            })
                            .collect::<Vec<_>>()
                    } else {
                        model
                            .series
                            .iter()
                            .map(|s| {
                                let c = palette[s.slot % palette.len()];
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_XS))
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child(
                                        div()
                                            .w(px(SPACE_MD))
                                            .h(px(SPACE_MD))
                                            .rounded(ThemeTokens::radius_xs())
                                            .bg(ThemeTokens::color(c)),
                                    )
                                    .child(s.label.clone())
                            })
                            .collect::<Vec<_>>()
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(format!(
                        "范围: {:.2} ~ {:.2} ({} 分类)",
                        ticks.first().copied().unwrap_or(model.min),
                        ticks.last().copied().unwrap_or(model.max),
                        model.categories.len()
                    )),
            );

        div()
            .size_full()
            .bg(ThemeTokens::color(tokens.surface))
            .flex()
            .flex_col()
            .child(toolbar)
            .children(notices_bar)
            .child(
                div()
                    .id("chart-canvas-host")
                    .relative()
                    .flex_1()
                    .min_h(px(160.0))
                    .w_full()
                    .p(px(SPACE_MD))
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                        let next = this
                            .canvas_bounds
                            .get()
                            .and_then(|b| hit_test_chart(b, ev.position, &model_for_hover, &palette));
                        if next != this.hovered_tip {
                            this.hovered_tip = next;
                            cx.notify();
                        }
                    }))
                    .child(chart_canvas)
                    .children(hover_tooltip),
            )
            .child(legend)
            .into_any_element()
    }
}

fn paint_chart(
    bounds: Bounds<Pixels>,
    model: &ChartModel,
    palette: &[u32; 8],
    grid_color: gpui_kit::Hsla,
    axis_color: gpui_kit::Hsla,
    window: &mut Window,
) {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if w < 40.0 || h < 40.0 {
        return;
    }
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();

    match model.chart_type {
        ChartType::Pie => paint_pie(ox, oy, w, h, model, palette, window),
        ChartType::Bar => paint_bar(ox, oy, w, h, model, palette, grid_color, axis_color, window),
        ChartType::Line => paint_line(ox, oy, w, h, model, palette, grid_color, axis_color, window),
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_bar(
    ox: f32,
    oy: f32,
    w: f32,
    h: f32,
    model: &ChartModel,
    palette: &[u32; 8],
    grid_color: gpui_kit::Hsla,
    axis_color: gpui_kit::Hsla,
    window: &mut Window,
) {
    let pad_l = 24.0;
    let pad_r = 16.0;
    let pad_t = 12.0;
    let pad_b = 18.0;
    let plot_w = (w - pad_l - pad_r).max(10.0);
    let plot_h = (h - pad_t - pad_b).max(10.0);

    let y_min = model.min.min(0.0);
    let y_max = model.max.max(0.0);
    let span = (y_max - y_min).max(1e-6);
    let zero_y = oy + pad_t + plot_h * ((y_max / span) as f32).clamp(0.0, 1.0);

    // Horizontal gridlines
    for step in 0..=4 {
        let gy = oy + pad_t + plot_h * (step as f32 / 4.0);
        window.paint_quad(fill(
            Bounds::new(point(px(ox + pad_l), px(gy)), size(px(plot_w), px(1.0))),
            grid_color,
        ));
    }
    // Baseline
    window.paint_quad(fill(
        Bounds::new(point(px(ox + pad_l), px(zero_y)), size(px(plot_w), px(1.5))),
        axis_color,
    ));

    let cat_count = model.categories.len().max(1);
    let series_count = model.series.len().max(1);
    let group_w = plot_w / cat_count as f32;
    let bar_gap = (group_w * 0.14).clamp(2.0, 12.0);
    let bar_w = ((group_w - bar_gap * 2.0) / series_count as f32).max(2.0);

    for (c_ix, _) in model.categories.iter().enumerate() {
        for (s_ix, series) in model.series.iter().enumerate() {
            let Some(val) = series.values.get(c_ix).and_then(|v| *v) else {
                continue;
            };
            let color = ThemeTokens::color(palette[series.slot % palette.len()]);
            let bx = ox + pad_l + c_ix as f32 * group_w + bar_gap + s_ix as f32 * bar_w;
            let val_y = oy + pad_t + plot_h * (((y_max - val) / span) as f32).clamp(0.0, 1.0);
            let top = val_y.min(zero_y);
            let bh = (val_y - zero_y).abs().max(1.5);
            window.paint_quad(fill(
                Bounds::new(point(px(bx), px(top)), size(px((bar_w - 1.0).max(1.5)), px(bh))),
                color,
            ));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_line(
    ox: f32,
    oy: f32,
    w: f32,
    h: f32,
    model: &ChartModel,
    palette: &[u32; 8],
    grid_color: gpui_kit::Hsla,
    axis_color: gpui_kit::Hsla,
    window: &mut Window,
) {
    let pad_l = 24.0;
    let pad_r = 16.0;
    let pad_t = 12.0;
    let pad_b = 18.0;
    let plot_w = (w - pad_l - pad_r).max(10.0);
    let plot_h = (h - pad_t - pad_b).max(10.0);

    let y_min = model.min;
    let y_max = model.max;
    let span = (y_max - y_min).max(1e-6);

    for step in 0..=4 {
        let gy = oy + pad_t + plot_h * (step as f32 / 4.0);
        window.paint_quad(fill(
            Bounds::new(point(px(ox + pad_l), px(gy)), size(px(plot_w), px(1.0))),
            grid_color,
        ));
    }
    window.paint_quad(fill(
        Bounds::new(
            point(px(ox + pad_l), px(oy + pad_t + plot_h)),
            size(px(plot_w), px(1.5)),
        ),
        axis_color,
    ));

    let cat_count = model.categories.len();
    for series in &model.series {
        let color = ThemeTokens::color(palette[series.slot % palette.len()]);
        let mut pb = PathBuilder::stroke(px(2.0));
        let mut started = false;
        let mut markers = Vec::new();
        for c_ix in 0..cat_count {
            let Some(val) = series.values.get(c_ix).and_then(|v| *v) else {
                started = false;
                continue;
            };
            let t = if cat_count <= 1 {
                0.5
            } else {
                c_ix as f32 / (cat_count - 1) as f32
            };
            let px_x = ox + pad_l + t * plot_w;
            let px_y = oy + pad_t + plot_h * (((y_max - val) / span) as f32).clamp(0.0, 1.0);
            let pt = point(px(px_x), px(px_y));
            if !started {
                pb.move_to(pt);
                started = true;
            } else {
                pb.line_to(pt);
            }
            markers.push((px_x, px_y));
        }
        if let Ok(path) = pb.build() {
            window.paint_path(path, color);
        }
        for (mx, my) in markers {
            window.paint_quad(fill(
                Bounds::new(point(px(mx - 2.5), px(my - 2.5)), size(px(5.0), px(5.0))),
                color,
            ));
        }
    }
}

fn paint_pie(
    ox: f32,
    oy: f32,
    w: f32,
    h: f32,
    model: &ChartModel,
    palette: &[u32; 8],
    window: &mut Window,
) {
    let Some(series) = model.series.first() else {
        return;
    };
    let values: Vec<f64> = series
        .values
        .iter()
        .map(|v| v.unwrap_or(0.0).max(0.0))
        .collect();
    let total: f64 = values.iter().sum();
    if total <= 0.0 {
        return;
    }

    let cx = ox + w * 0.5;
    let cy = oy + h * 0.5;
    let radius = (w.min(h) * 0.42).max(16.0);
    let mut start_angle: f32 = -TAU * 0.25;

    for (ix, val) in values.iter().enumerate() {
        if *val <= 0.0 {
            continue;
        }
        let sweep = ((*val / total) as f32) * TAU;
        let steps = ((sweep / TAU) * 48.0).ceil().max(4.0) as usize;
        let mut pb = PathBuilder::fill();
        pb.move_to(point(px(cx), px(cy)));
        for s in 0..=steps {
            let a = start_angle + sweep * (s as f32 / steps as f32);
            pb.line_to(point(px(cx + radius * a.cos()), px(cy + radius * a.sin())));
        }
        pb.close();
        if let Ok(path) = pb.build() {
            let color = ThemeTokens::color(palette[ix % palette.len()]);
            window.paint_path(path, color);
        }
        start_angle += sweep;
    }
}
