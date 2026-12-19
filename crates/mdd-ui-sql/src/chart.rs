use gpui_kit::{
    Bounds, Context, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    PathBuilder, Pixels, Render, SharedString, Styled as _, Subscription, Window,
    assets::IconName,
    canvas,
    component::Icon,
    div, fill, point, px, size,
};
use mdd_core::{
    ChartType, SqlResult,
    chart_model::{
        CHART_PALETTE_DARK, CHART_PALETTE_LIGHT, ChartConfig, ChartModel, MAX_SERIES,
        ROW_NUMBER_CATEGORY, build_chart_model, chartable_columns, nice_ticks,
        suggest_chart_config,
    },
};
use mdd_ui_shell::{AppState, FONT_XS, PanelEmpty, ThemeTokens};
use std::f32::consts::TAU;

/// Pure GPUI Canvas-rendered Result Chart (Bar / Line / Pie) operating strictly on the
/// currently loaded result batch (never re-queries DB), powered by `mdd_core::chart_model`.
pub struct ResultChartView {
    app_state: Entity<AppState>,
    result: Option<SqlResult>,
    config: Option<ChartConfig>,
    _subscriptions: Vec<Subscription>,
}

impl ResultChartView {
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            result: None,
            config: None,
            _subscriptions: vec![obs],
        }
    }

    pub fn set_result(&mut self, result: Option<SqlResult>, cx: &mut Context<Self>) {
        self.config = result
            .as_ref()
            .and_then(|r| suggest_chart_config(&r.columns, &r.rows));
        self.result = result;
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
        let palette = if tokens.mode.is_dark() {
            CHART_PALETTE_DARK
        } else {
            CHART_PALETTE_LIGHT
        };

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
            div()
                .id(SharedString::from(format!("chart-type-{label}")))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(ThemeTokens::radius_sm())
                .bg(ThemeTokens::color(if active {
                    tokens.primary_soft
                } else {
                    tokens.surface_subtle
                }))
                .border_1()
                .border_color(ThemeTokens::color(if active {
                    tokens.primary
                } else {
                    tokens.border_subtle
                }))
                .text_size(px(FONT_XS))
                .text_color(ThemeTokens::color(if active {
                    tokens.primary
                } else {
                    tokens.text
                }))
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

        // Category column pills (including __row_number__)
        let mut cat_options: Vec<(String, String)> = cols
            .category_columns
            .iter()
            .map(|c| (c.key.clone(), c.label.clone()))
            .collect();
        cat_options.push((ROW_NUMBER_CATEGORY.to_string(), "行号".to_string()));
        let cat_pills = cat_options.into_iter().take(6).map(|(key, label)| {
            let active = cfg.category_key == key;
            let key_click = key.clone();
            div()
                .id(SharedString::from(format!("chart-cat-{key}")))
                .px(px(6.0))
                .py(px(2.0))
                .rounded(ThemeTokens::radius_sm())
                .bg(ThemeTokens::color(if active {
                    tokens.primary_soft
                } else {
                    tokens.surface_subtle
                }))
                .text_size(px(FONT_XS))
                .text_color(ThemeTokens::color(if active {
                    tokens.primary
                } else {
                    tokens.text_secondary
                }))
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
                .px(px(7.0))
                .py(px(2.0))
                .rounded(ThemeTokens::radius_sm())
                .border_1()
                .border_color(ThemeTokens::color(if active {
                    slot_color
                } else {
                    tokens.border_subtle
                }))
                .bg(if active {
                    ThemeTokens::color_alpha(slot_color, 0.14)
                } else {
                    ThemeTokens::color(tokens.surface_subtle)
                })
                .flex()
                .items_center()
                .gap(px(5.0))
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
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded(px(99.0))
                        .bg(ThemeTokens::color(slot_color)),
                )
                .child(
                    div()
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(tokens.text))
                        .child(col.label.clone()),
                )
        });

        let toolbar = div()
            .w_full()
            .px(px(10.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.0))
            .child(div().flex().items_center().gap(px(4.0)).children(type_buttons))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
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
                    .items_center()
                    .gap(px(4.0))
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
                .px(px(10.0))
                .py(px(5.0))
                .bg(ThemeTokens::color_alpha(tokens.warning, 0.10))
                .border_b_1()
                .border_color(ThemeTokens::color_alpha(tokens.warning, 0.30))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(13.0))
                        .text_color(ThemeTokens::color(tokens.warning)),
                )
                .child(
                    div()
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(tokens.warning))
                        .child(model.notices.join(" · ")),
                )
        });

        let model_for_paint = model.clone();
        let grid_color = ThemeTokens::color(tokens.border_subtle);
        let axis_color = ThemeTokens::color(tokens.border);

        let chart_canvas = canvas(
            |_bounds, _window, _cx| {},
            move |bounds, _, window, _cx| {
                paint_chart(bounds, &model_for_paint, &palette, grid_color, axis_color, window);
            },
        )
        .size_full();

        // Bottom legend + tick summary
        let ticks = nice_ticks(model.min, model.max, 5);
        let legend = div()
            .px(px(12.0))
            .py(px(6.0))
            .border_t_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.0))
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
                                    .gap(px(4.0))
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child(
                                        div()
                                            .w(px(8.0))
                                            .h(px(8.0))
                                            .rounded(px(2.0))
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
                                    .gap(px(4.0))
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child(
                                        div()
                                            .w(px(8.0))
                                            .h(px(8.0))
                                            .rounded(px(2.0))
                                            .bg(ThemeTokens::color(c)),
                                    )
                                    .child(s.label.clone())
                            })
                            .collect::<Vec<_>>()
                    }),
            )
            .child(
                div()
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
                    .flex_1()
                    .min_h(px(160.0))
                    .w_full()
                    .p(px(8.0))
                    .child(chart_canvas),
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
