use crate::{
    runtime::{run_on_tokio, update_weak},
    style::{segmented_sm_item, workspace_toolbar},
};
use gpui_kit::{
    AppContext as _, Bounds, ClipboardItem, Context, CursorStyle, Entity, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _,
    PathBuilder, Pixels, Point, Render, ScrollDelta, ScrollEvent, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window,
    assets::IconName,
    canvas,
    component::{
        Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
    },
    div, point, px,
};
use zql_core::{
    StatusKind, WorkspaceStatus,
    er_layout::{
        ErEdge, ErModel, ErNode, NODE_FOOTER_HEIGHT, NODE_HEADER_HEIGHT, NODE_ROW_HEIGHT,
        NODE_WIDTH, build_er_model,
    },
};
use zql_engine::EngineHub;
use zql_ui_shell::{
    AppState, DocumentTab, DocumentTabId, ErrorBanner, FONT_LG, FONT_MD, FONT_SM, FONT_XL,
    FONT_XS, HeaderDockAction, HeaderDockState, ICON_SM, PanelEmpty, PanelLoading, SPACE_LG,
    SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens, WIDE_DOCK_BREAKPOINT, WorkbenchEvent,
    hairline_v, pill_badge, segmented_trough,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

pub const MIN_ZOOM: f32 = 0.25;
pub const MAX_ZOOM: f32 = 2.5;
/// Uniform world-space readability scale applied on top of `zql_core::er_layout` (`200px` -> `236px`
/// node cards, `30px` -> `35.4px` headers, `20px` -> `23.6px` column rows) so `FONT_MD` table titles
/// and `FONT_SM` column labels fit comfortably without altering relative FK port attachment points.
const ER_DISPLAY_SCALE: f32 = 1.18;

fn scale_er_model_for_display(mut model: ErModel) -> ErModel {
    model.width *= ER_DISPLAY_SCALE;
    model.height *= ER_DISPLAY_SCALE;
    for node in &mut model.nodes {
        node.x *= ER_DISPLAY_SCALE;
        node.y *= ER_DISPLAY_SCALE;
        node.width *= ER_DISPLAY_SCALE;
        node.height *= ER_DISPLAY_SCALE;
    }
    for edge in &mut model.edges {
        for pt in &mut edge.points {
            pt.x *= ER_DISPLAY_SCALE;
            pt.y *= ER_DISPLAY_SCALE;
        }
    }
    model
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ErEdgeStyle {
    #[default]
    Orthogonal,
    Bezier,
}

/// 2D pan/zoom viewport transform for the ER diagram canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ErViewport {
    pub pan_x: f32,
    pub pan_y: f32,
    pub zoom: f32,
}

impl Default for ErViewport {
    fn default() -> Self {
        Self {
            pan_x: 24.0,
            pan_y: 24.0,
            zoom: 1.0,
        }
    }
}

impl ErViewport {
    pub fn world_to_screen(self, wx: f32, wy: f32) -> (f32, f32) {
        (wx * self.zoom + self.pan_x, wy * self.zoom + self.pan_y)
    }

    pub fn screen_to_world(self, sx: f32, sy: f32) -> (f32, f32) {
        ((sx - self.pan_x) / self.zoom, (sy - self.pan_y) / self.zoom)
    }

    pub fn zoom_by(&mut self, factor: f32, anchor_sx: f32, anchor_sy: f32) {
        let (wx, wy) = self.screen_to_world(anchor_sx, anchor_sy);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.pan_x = anchor_sx - wx * self.zoom;
        self.pan_y = anchor_sy - wy * self.zoom;
    }

    pub fn fit_to_canvas(&mut self, model: &ErModel, canvas_w: f32, canvas_h: f32) {
        if model.width <= 1.0 || model.height <= 1.0 || canvas_w <= 1.0 || canvas_h <= 1.0 {
            *self = Self::default();
            return;
        }
        let pad = 32.0;
        let zx = (canvas_w - pad * 2.0).max(40.0) / model.width;
        let zy = (canvas_h - pad * 2.0).max(40.0) / model.height;
        self.zoom = zx.min(zy).clamp(MIN_ZOOM, 1.0);
        self.pan_x = (canvas_w - model.width * self.zoom) * 0.5;
        self.pan_y = (canvas_h - model.height * self.zoom) * 0.5;
    }

    pub fn focus_on_node(&mut self, node: &ErNode, canvas_w: f32, canvas_h: f32) {
        self.zoom = self.zoom.clamp(0.85, 1.35);
        let cx = node.x + node.width * 0.5;
        let cy = node.y + node.height * 0.5;
        self.pan_x = canvas_w * 0.5 - cx * self.zoom;
        self.pan_y = canvas_h * 0.5 - cy * self.zoom;
    }
}

/// Compute all table names (lowercase) directly connected to `focus_table` via any FK edge.
pub fn connected_table_set(model: &ErModel, focus_table: &str) -> HashSet<String> {
    let target = focus_table.to_lowercase();
    let mut set = HashSet::new();
    set.insert(target.clone());
    for edge in &model.edges {
        let from = edge.from.to_lowercase();
        let to = edge.to.to_lowercase();
        if from == target {
            set.insert(to);
        } else if to == target {
            set.insert(from);
        }
    }
    set
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn hex_css(c: u32) -> String {
    format!("#{c:06x}")
}

/// Export the current layered ER model into a standalone vector `.svg` string.
pub fn export_er_svg(model: &ErModel, tokens: &ThemeTokens, edge_style: ErEdgeStyle) -> String {
    let w = model.width.max(400.0);
    let h = model.height.max(300.0);
    let bg = hex_css(tokens.surface);
    let card_bg = hex_css(tokens.surface);
    let header_bg = hex_css(tokens.surface_subtle);
    let border = hex_css(tokens.border_subtle);
    let edge_stroke = hex_css(tokens.text_muted);
    let text = hex_css(tokens.text);
    let text_sec = hex_css(tokens.text_secondary);
    let primary = hex_css(tokens.primary);
    let warning = hex_css(tokens.warning);

    let mut out = String::with_capacity(4096);
    out.push_str(&format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" font-family="PingFang SC, Microsoft YaHei, system-ui, sans-serif">"##
    ));
    out.push_str(&format!(r##"<rect width="100%" height="100%" fill="{bg}"/>"##));

    // Edges
    for edge in &model.edges {
        if edge.points.len() < 2 {
            continue;
        }
        let d = match edge_style {
            ErEdgeStyle::Orthogonal => {
                let mut path = format!("M {:.1} {:.1}", edge.points[0].x, edge.points[0].y);
                for pt in &edge.points[1..] {
                    path.push_str(&format!(" L {:.1} {:.1}", pt.x, pt.y));
                }
                path
            }
            ErEdgeStyle::Bezier => {
                let p0 = edge.points[0];
                let pn = *edge.points.last().unwrap();
                if edge.self_reference && edge.points.len() >= 4 {
                    let p1 = edge.points[1];
                    let p2 = edge.points[2];
                    format!(
                        "M {:.1} {:.1} C {:.1} {:.1}, {:.1} {:.1}, {:.1} {:.1}",
                        p0.x, p0.y, p1.x + 18.0, p1.y, p2.x + 18.0, p2.y, pn.x, pn.y
                    )
                } else {
                    let dx = (pn.x - p0.x) * 0.5;
                    format!(
                        "M {:.1} {:.1} C {:.1} {:.1}, {:.1} {:.1}, {:.1} {:.1}",
                        p0.x, p0.y, p0.x + dx, p0.y, pn.x - dx, pn.y, pn.x, pn.y
                    )
                }
            }
        };
        out.push_str(&format!(
            r##"<path d="{d}" fill="none" stroke="{edge_stroke}" stroke-width="1.5" stroke-opacity="0.85"/>"##
        ));
    }

    // Table cards
    for node in &model.nodes {
        let nx = node.x;
        let ny = node.y;
        let nw = node.width;
        let nh = node.height;
        let scale = (nw / NODE_WIDTH).clamp(1.0, 1.6);
        let hdr_h = NODE_HEADER_HEIGHT * scale;
        let row_h = NODE_ROW_HEIGHT * scale;
        let f_hdr = (FONT_MD * (scale / ER_DISPLAY_SCALE)).max(12.0);
        let f_col = (FONT_SM * (scale / ER_DISPLAY_SCALE)).max(11.0);
        let f_meta = FONT_XS;
        out.push_str(&format!(
            r##"<g transform="translate({nx:.1},{ny:.1})">"##
        ));
        out.push_str(&format!(
            r##"<rect width="{nw:.1}" height="{nh:.1}" rx="8" fill="{card_bg}" stroke="{border}" stroke-width="1"/>"##
        ));
        out.push_str(&format!(
            r##"<rect width="{nw:.1}" height="{hdr_h:.1}" rx="8" fill="{header_bg}"/>"##
        ));
        out.push_str(&format!(
            r##"<line x1="0" y1="{hdr_h:.1}" x2="{nw:.1}" y2="{hdr_h:.1}" stroke="{border}" stroke-width="1"/>"##
        ));
        out.push_str(&format!(
            r##"<text x="12" y="{:.1}" font-size="{f_hdr:.0}" font-weight="600" fill="{text}">{}</text>"##,
            hdr_h * 0.64,
            xml_escape(&node.name)
        ));
        for (i, col) in node.columns.iter().enumerate() {
            let cy = hdr_h + (i as f32 + 0.68) * row_h;
            let tag = if col.primary_key {
                "PK"
            } else if col.foreign_key {
                "FK"
            } else {
                "  "
            };
            let tag_color = if col.primary_key { &warning } else { &primary };
            out.push_str(&format!(
                r##"<text x="10" y="{cy:.1}" font-size="{f_meta:.0}" font-weight="600" fill="{tag_color}">{tag}</text>"##
            ));
            out.push_str(&format!(
                r##"<text x="34" y="{cy:.1}" font-size="{f_col:.0}" fill="{text}">{}</text>"##,
                xml_escape(&col.name)
            ));
            if let Some(ref ty) = col.type_name {
                out.push_str(&format!(
                    r##"<text x="{:.1}" y="{cy:.1}" text-anchor="end" font-size="{f_meta:.0}" fill="{text_sec}">{}</text>"##,
                    nw - 10.0,
                    xml_escape(ty)
                ));
            }
        }
        if node.hidden_column_count > 0 {
            let fy = nh - (NODE_FOOTER_HEIGHT * scale * 0.3);
            out.push_str(&format!(
                r##"<text x="12" y="{fy:.1}" font-size="{f_meta:.0}" fill="{text_sec}">+{} 列</text>"##,
                node.hidden_column_count
            ));
        }
        out.push_str("</g>");
    }

    out.push_str("</svg>");
    out
}

/// Custom GPUI Canvas ER Diagram powered by `zql_core::er_layout::build_er_model`:
/// native `canvas`/`PathBuilder` FK edges with cardinality markers, pan/zoom, table search & focus,
/// hover/select relation highlight, click-to-open Data/Structure, and SVG export.
pub struct ErDiagramView {
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    connection_id: i64,
    schema_name: Option<String>,

    model: Option<ErModel>,
    loading: bool,
    error: Option<String>,

    viewport: ErViewport,
    edge_style: ErEdgeStyle,
    dragging: bool,
    drag_last_pos: Option<Point<Pixels>>,
    last_canvas_size: (f32, f32),
    needs_initial_fit: bool,

    search_input: Entity<InputState>,
    selected_table: Option<String>,
    hovered_table: Option<String>,
    _subs: Vec<Subscription>,
}

impl ErDiagramView {
    pub fn new(
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        connection_id: i64,
        schema_name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索并定位表名...")
                .clean_on_escape()
        });
        let sub_search = cx.subscribe_in(&search_input, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.focus_search_match(cx);
            } else if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let sub_app_state = cx.observe(&app_state, |_, _, cx| cx.notify());
        let sub_events = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| match ev {
                WorkbenchEvent::ActivateTab(id) if *id == this.tab_id() => {
                    this.sync_header_dock(cx);
                }
                WorkbenchEvent::HeaderDockActionClicked(action_id)
                    if this.app_state.read(cx).active_tab_id.as_ref() == Some(&this.tab_id()) =>
                {
                    match action_id.as_str() {
                        "er.back_sql" => this.return_to_sql_workbench(cx),
                        "er.fit" => this.fit_canvas(cx),
                        "er.export_svg" => this.export_svg(cx),
                        "er.refresh" => this.reload(window, cx),
                        _ => {}
                    }
                }
                _ => {}
            },
        );

        let mut view = Self {
            engine,
            app_state,
            connection_id,
            schema_name,
            model: None,
            loading: false,
            error: None,
            viewport: ErViewport::default(),
            edge_style: ErEdgeStyle::Orthogonal,
            dragging: false,
            drag_last_pos: None,
            last_canvas_size: (960.0, 640.0),
            needs_initial_fit: true,
            search_input,
            selected_table: None,
            hovered_table: None,
            _subs: vec![sub_search, sub_app_state, sub_events],
        };
        view.sync_header_dock(cx);
        view.reload(window, cx);
        view
    }

    fn tab_id(&self) -> DocumentTabId {
        DocumentTabId::ErDiagram {
            connection_id: self.connection_id,
            schema: self.schema_name.clone(),
        }
    }

    fn return_to_sql_workbench(&self, cx: &mut Context<Self>) {
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        self.app_state.update(cx, |state, cx| {
            if let Some(existing) = state
                .tabs
                .iter()
                .find(|t| t.connection_id == conn_id && matches!(t.id, DocumentTabId::Sql(_)))
                .map(|t| t.id.clone())
            {
                state.activate_tab(&existing, cx);
            } else {
                state.open_new_sql_tab(conn_id, schema, None, None, cx);
            }
        });
    }

    fn sync_header_dock(&self, cx: &mut Context<Self>) {
        if self.app_state.read(cx).active_tab_id.as_ref() != Some(&self.tab_id()) {
            return;
        }
        let schema_label = self.schema_name.as_deref().unwrap_or("默认 Schema");
        let actions = vec![
            HeaderDockAction {
                id: "er.back_sql".into(),
                label: "返回 SQL 工作台".into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            },
            HeaderDockAction {
                id: "er.fit".into(),
                label: "适应画布".into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: self.model.is_none(),
            },
            HeaderDockAction {
                id: "er.export_svg".into(),
                label: "导出 SVG".into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: self.model.is_none(),
            },
            HeaderDockAction {
                id: "er.refresh".into(),
                label: "刷新".into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: self.loading,
            },
        ];
        self.app_state.update(cx, |s, cx| {
            s.set_header_dock(
                HeaderDockState {
                    actions,
                    badge_text: Some(format!("ER 图 · {schema_label}")),
                },
                cx,
            );
        });
    }

    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        self.sync_header_dock(cx);
        cx.notify();

        let engine = self.engine.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                let diagram = engine
                    .metadata
                    .schema_diagram(conn_id, schema.as_deref())
                    .await?;
                Ok::<_, zql_core::ZqlError>(scale_er_model_for_display(build_er_model(&diagram)))
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.loading = false;
                match res {
                    Ok(model) => {
                        let (cw, ch) = this.last_canvas_size;
                        this.viewport.fit_to_canvas(&model, cw, ch);
                        this.needs_initial_fit = true;
                        this.model = Some(model);
                    }
                    Err(err) => {
                        this.error = Some(err.message);
                    }
                }
                this.sync_header_dock(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn focus_search_match(&mut self, cx: &mut Context<Self>) {
        let needle = self.search_input.read(cx).value().trim().to_lowercase();
        if needle.is_empty() {
            return;
        }
        let Some(ref model) = self.model else {
            return;
        };
        let found = model
            .nodes
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(&needle))
            .or_else(|| {
                model
                    .nodes
                    .iter()
                    .find(|n| n.name.to_lowercase().contains(&needle))
            });
        if let Some(node) = found {
            let (cw, ch) = self.last_canvas_size;
            self.viewport.focus_on_node(node, cw, ch);
            self.selected_table = Some(node.name.clone());
            cx.notify();
        }
    }

    fn fit_canvas(&mut self, cx: &mut Context<Self>) {
        if let Some(ref model) = self.model {
            let (cw, ch) = self.last_canvas_size;
            self.viewport.fit_to_canvas(model, cw, ch);
            cx.notify();
        }
    }

    fn zoom_step(&mut self, factor: f32, cx: &mut Context<Self>) {
        let (cw, ch) = self.last_canvas_size;
        self.viewport.zoom_by(factor, cw * 0.5, ch * 0.5);
        cx.notify();
    }

    fn open_table_data(&self, table: String, cx: &mut Context<Self>) {
        let tab = DocumentTab {
            id: DocumentTabId::TableData {
                connection_id: self.connection_id,
                schema: self.schema_name.clone(),
                table: table.clone(),
            },
            title: table,
            connection_id: self.connection_id,
            execution_schema: self.schema_name.clone(),
            dirty: false,
            initial_sql: None,
        };
        self.app_state.update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
    }

    fn open_table_structure(&self, table: String, cx: &mut Context<Self>) {
        let tab = DocumentTab {
            id: DocumentTabId::ObjectDetail {
                connection_id: self.connection_id,
                schema: self.schema_name.clone(),
                name: table.clone(),
                object_type: "TABLE".into(),
            },
            title: format!("{table}（结构）"),
            connection_id: self.connection_id,
            execution_schema: self.schema_name.clone(),
            dirty: false,
            initial_sql: None,
        };
        self.app_state.update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
    }

    fn export_svg(&self, cx: &mut Context<Self>) {
        let Some(ref model) = self.model else {
            return;
        };
        let tokens = self.app_state.read(cx).tokens();
        let svg = export_er_svg(model, &tokens, self.edge_style);
        cx.write_to_clipboard(ClipboardItem::new_string(svg.clone()));

        let schema_tag = self
            .schema_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("schema");
        let dir = std::env::var("HOME")
            .map(|h| PathBuf::from(h).join("Downloads"))
            .unwrap_or_else(|_| std::env::temp_dir());
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("{schema_tag}-er-diagram.svg"));
        let msg = match std::fs::write(&path, &svg) {
            Ok(_) => format!("已导出 ER 图 SVG 至 {}（同时已复制到剪贴板）", path.display()),
            Err(_) => "已复制 ER 图 SVG 代码到剪贴板".into(),
        };
        self.app_state.update(cx, |s, cx| {
            s.set_status(
                WorkspaceStatus {
                    kind: StatusKind::Success,
                    text: msg,
                    detail: None,
                },
                cx,
            );
        });
    }

    /// Paint FK edges and cardinality markers (crow's-foot many-side + perpendicular 1-side)
    /// directly via GPUI `PathBuilder` & `window.paint_path`.
    fn paint_edges(
        bounds: Bounds<Pixels>,
        edges: &[ErEdge],
        viewport: ErViewport,
        edge_style: ErEdgeStyle,
        focus_table: Option<&str>,
        tokens: &ThemeTokens,
        window: &mut Window,
    ) {
        let ox = f32::from(bounds.origin.x);
        let oy = f32::from(bounds.origin.y);
        let to_pt = |wx: f32, wy: f32| {
            let (sx, sy) = viewport.world_to_screen(wx, wy);
            point(px(ox + sx), px(oy + sy))
        };

        let focus_lower = focus_table.map(|s| s.to_lowercase());

        for edge in edges {
            if edge.points.len() < 2 {
                continue;
            }
            let is_highlighted = focus_lower.as_deref().is_some_and(|f| {
                edge.from.eq_ignore_ascii_case(f) || edge.to.eq_ignore_ascii_case(f)
            });
            let is_dimmed = focus_lower.is_some() && !is_highlighted;

            let stroke_w = if is_highlighted { 2.0 } else { 1.4 };
            let color = if is_highlighted {
                ThemeTokens::color(tokens.primary)
            } else if is_dimmed {
                ThemeTokens::color_alpha(tokens.text_muted, 0.30)
            } else {
                ThemeTokens::color(tokens.text_muted)
            };

            // Main edge path
            let mut pb = PathBuilder::stroke(px(stroke_w));
            let p0 = edge.points[0];
            let pn = *edge.points.last().unwrap();
            pb.move_to(to_pt(p0.x, p0.y));
            match edge_style {
                ErEdgeStyle::Orthogonal => {
                    for pt in &edge.points[1..] {
                        pb.line_to(to_pt(pt.x, pt.y));
                    }
                }
                ErEdgeStyle::Bezier => {
                    if edge.self_reference && edge.points.len() >= 4 {
                        let p1 = edge.points[1];
                        let p2 = edge.points[2];
                        pb.cubic_bezier_to(
                            to_pt(pn.x, pn.y),
                            to_pt(p1.x + 18.0, p1.y),
                            to_pt(p2.x + 18.0, p2.y),
                        );
                    } else {
                        let dx = (pn.x - p0.x) * 0.5;
                        pb.cubic_bezier_to(
                            to_pt(pn.x, pn.y),
                            to_pt(p0.x + dx, p0.y),
                            to_pt(pn.x - dx, pn.y),
                        );
                    }
                }
            }
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }

            // Cardinality marker at FK source side (many-side crow's foot)
            let p1 = edge.points[1];
            let dir_start = if p1.x >= p0.x { 1.0 } else { -1.0 };
            let foot_len = 8.0 * viewport.zoom.clamp(0.5, 1.4);
            let foot_spread = 5.0 * viewport.zoom.clamp(0.5, 1.4);
            let (s0x, s0y) = viewport.world_to_screen(p0.x, p0.y);
            let mut crow = PathBuilder::stroke(px(stroke_w));
            let base = point(px(ox + s0x + dir_start * foot_len), px(oy + s0y));
            crow.move_to(base);
            crow.line_to(point(px(ox + s0x), px(oy + s0y - foot_spread)));
            crow.move_to(base);
            crow.line_to(point(px(ox + s0x), px(oy + s0y + foot_spread)));
            if let Ok(path) = crow.build() {
                window.paint_path(path, color);
            }

            // Cardinality marker at PK target side (1-side perpendicular tick)
            let prev = edge.points[edge.points.len() - 2];
            let dir_end = if pn.x >= prev.x { -1.0 } else { 1.0 };
            let (enx, eny) = viewport.world_to_screen(pn.x, pn.y);
            let bar_x = ox + enx + dir_end * (6.0 * viewport.zoom.clamp(0.5, 1.4));
            let bar_half = 5.5 * viewport.zoom.clamp(0.5, 1.4);
            let mut one_bar = PathBuilder::stroke(px(stroke_w));
            one_bar.move_to(point(px(bar_x), px(oy + eny - bar_half)));
            one_bar.line_to(point(px(bar_x), px(oy + eny + bar_half)));
            if let Ok(path) = one_bar.build() {
                window.paint_path(path, color);
            }
        }
    }
}

impl Render for ErDiagramView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let is_docked = window.viewport_size().width >= px(WIDE_DOCK_BREAKPOINT);
        let zoom_pct = (self.viewport.zoom * 100.0).round() as i32;
        let table_count = self.model.as_ref().map(|m| m.nodes.len()).unwrap_or(0);
        let edge_count = self.model.as_ref().map(|m| m.edges.len()).unwrap_or(0);

        let is_ortho = self.edge_style == ErEdgeStyle::Orthogonal;
        let edge_segment = segmented_trough(&tokens)
            .child(
                segmented_sm_item("er-style-ortho", "正交", is_ortho, false, &tokens).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.edge_style = ErEdgeStyle::Orthogonal;
                        cx.notify();
                    }),
                ),
            )
            .child(
                segmented_sm_item("er-style-bezier", "曲线", !is_ortho, false, &tokens)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.edge_style = ErEdgeStyle::Bezier;
                            cx.notify();
                        }),
                    ),
            );

        let toolbar = workspace_toolbar(&tokens)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .when(!is_docked, |d| {
                        d.child(
                            Button::new("er-back-sql")
                                .ghost()
                                .small()
                                .icon(IconName::ArrowLeft)
                                .label("SQL 工作台")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.return_to_sql_workbench(cx);
                                })),
                        )
                        .child(hairline_v(14.0, &tokens))
                    })
                    .child(pill_badge(
                        format!("{table_count} 表 · {edge_count} 外键"),
                        tokens.text_secondary,
                        tokens.surface_inset,
                    ))
                    .child(
                        div()
                            .w(px(if is_docked { 164.0 } else { 132.0 }))
                            .flex_shrink_0()
                            .child(Input::new(&self.search_input).small().cleanable(true)),
                    )
                    .child({
                        let btn = Button::new("er-focus-btn")
                            .ghost()
                            .small()
                            .icon(IconName::Search)
                            .tooltip("定位匹配表 (Enter)");
                        let btn = if is_docked { btn.label("定位") } else { btn };
                        btn.on_click(cx.listener(|this, _, _, cx| {
                            this.focus_search_match(cx);
                        }))
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .child(edge_segment)
                    .child(hairline_v(14.0, &tokens))
                    .child(
                        Button::new("er-zoom-out")
                            .ghost()
                            .small()
                            .icon(IconName::Minus)
                            .tooltip("缩小")
                            .on_click(cx.listener(|this, _, _, cx| this.zoom_step(0.85, cx))),
                    )
                    .child(
                        div()
                            .w(px(48.0))
                            .text_center()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child(format!("{zoom_pct}%")),
                    )
                    .child(
                        Button::new("er-zoom-in")
                            .ghost()
                            .small()
                            .icon(IconName::Plus)
                            .tooltip("放大")
                            .on_click(cx.listener(|this, _, _, cx| this.zoom_step(1.18, cx))),
                    )
                    .when(!is_docked, |d| {
                        d.child(hairline_v(14.0, &tokens))
                            .child(
                                Button::new("er-fit")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Maximize2)
                                    .label("适应")
                                    .tooltip("适应画布")
                                    .on_click(cx.listener(|this, _, _, cx| this.fit_canvas(cx))),
                            )
                            .child(
                                Button::new("er-export-svg")
                                    .secondary()
                                    .small()
                                    .icon(IconName::Download)
                                    .label("导出 SVG")
                                    .on_click(cx.listener(|this, _, _, cx| this.export_svg(cx))),
                            )
                            .child(
                                Button::new("er-refresh")
                                    .ghost()
                                    .small()
                                    .icon(IconName::RefreshCw)
                                    .tooltip("重新加载 ER 图")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.reload(window, cx)
                                    })),
                            )
                    }),
            );

        let body = if self.loading {
            PanelLoading::render("正在计算表关系分层布局...", &tokens).into_any_element()
        } else if let Some(ref err) = self.error {
            div()
                .p(px(SPACE_XL))
                .child(ErrorBanner::render(
                    "er-retry",
                    err.clone(),
                    Some(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                    &tokens,
                ))
                .into_any_element()
        } else if let Some(model) = self.model.clone() {
            if model.nodes.is_empty() {
                PanelEmpty::render(IconName::Layers, "当前 Schema 下暂无数据表", None, &tokens)
                    .into_any_element()
            } else {
                let focus_table = self
                    .hovered_table
                    .clone()
                    .or_else(|| self.selected_table.clone());
                let connected = focus_table
                    .as_deref()
                    .map(|f| connected_table_set(&model, f));
                let search_kw = self.search_input.read(cx).value().trim().to_lowercase();

                let edges_for_canvas = model.edges.clone();
                let viewport = self.viewport;
                let edge_style = self.edge_style;
                let tokens_canvas = tokens.clone();
                let focus_for_canvas = focus_table.clone();
                let weak_size = cx.entity().downgrade();

                // Native GPUI canvas painting all FK edges & cardinality markers via PathBuilder
                let edge_canvas = canvas(
                    move |bounds: Bounds<Pixels>, _window, cx| {
                        let w = f32::from(bounds.size.width);
                        let h = f32::from(bounds.size.height);
                        let _ = weak_size.update(cx, |this, cx| {
                            if w > 10.0 && h > 10.0 {
                                let size_changed = (this.last_canvas_size.0 - w).abs() > 2.0
                                    || (this.last_canvas_size.1 - h).abs() > 2.0;
                                this.last_canvas_size = (w, h);
                                if this.needs_initial_fit {
                                    this.needs_initial_fit = false;
                                    if size_changed
                                        && let Some(ref m) = this.model
                                    {
                                        this.viewport.fit_to_canvas(m, w, h);
                                        cx.notify();
                                    }
                                }
                            }
                        });
                    },
                    move |bounds: Bounds<Pixels>, _, window, _cx| {
                        Self::paint_edges(
                            bounds,
                            &edges_for_canvas,
                            viewport,
                            edge_style,
                            focus_for_canvas.as_deref(),
                            &tokens_canvas,
                            window,
                        );
                    },
                )
                .absolute()
                .inset_0();

                // Table cards positioned in transformed viewport coordinates
                let cards = model.nodes.iter().enumerate().map(|(idx, node)| {
                    let (sx, sy) = viewport.world_to_screen(node.x, node.y);
                    let sw = node.width * viewport.zoom;
                    let sh = node.height * viewport.zoom;
                    let card_scale = (node.width / NODE_WIDTH).clamp(1.0, 1.6);

                    let is_selected = self
                        .selected_table
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(&node.name));
                    let is_connected = connected
                        .as_ref()
                        .is_some_and(|set| set.contains(&node.name.to_lowercase()));
                    let is_dimmed = connected.is_some() && !is_connected;
                    let is_search_hit = !search_kw.is_empty()
                        && node.name.to_lowercase().contains(&search_kw);

                    let border_color = if is_selected || is_search_hit {
                        ThemeTokens::color(tokens.primary)
                    } else if is_connected {
                        ThemeTokens::color_alpha(tokens.primary, 0.7)
                    } else {
                        ThemeTokens::color(tokens.border)
                    };

                    let name_click = node.name.clone();
                    let name_hover = node.name.clone();
                    let header_h = NODE_HEADER_HEIGHT * card_scale * viewport.zoom;
                    let row_h = NODE_ROW_HEIGHT * card_scale * viewport.zoom;
                    let footer_h = NODE_FOOTER_HEIGHT * card_scale * viewport.zoom;
                    let font_hdr = (FONT_MD * viewport.zoom).clamp(FONT_XS, FONT_XL);
                    let font_row = (FONT_SM * viewport.zoom).clamp(FONT_XS, FONT_LG);
                    let font_badge = (FONT_XS * viewport.zoom).clamp(FONT_XS, FONT_SM);
                    let pad_x = (SPACE_LG * viewport.zoom).clamp(SPACE_SM, SPACE_XL);

                    div()
                        .id(("er-node", idx))
                        .absolute()
                        .left(px(sx))
                        .top(px(sy))
                        .w(px(sw))
                        .h(px(sh))
                        .rounded(ThemeTokens::radius_lg())
                        .bg(ThemeTokens::color(tokens.surface_raised))
                        .border_1()
                        .border_color(border_color)
                        .shadow(tokens.panel_shadow())
                        .overflow_hidden()
                        .cursor_pointer()
                        .when(is_dimmed, |d| d.opacity(0.45))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if ev.click_count >= 2 {
                                    this.open_table_data(name_click.clone(), cx);
                                } else {
                                    this.selected_table = Some(name_click.clone());
                                    cx.notify();
                                }
                            }),
                        )
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered {
                                this.hovered_table = Some(name_hover.clone());
                            } else if this.hovered_table.as_deref() == Some(name_hover.as_str()) {
                                this.hovered_table = None;
                            }
                            cx.notify();
                        }))
                        // Card Header
                        .child(
                            div()
                                .h(px(header_h))
                                .px(px(pad_x))
                                .bg(ThemeTokens::color(tokens.surface_subtle))
                                .border_b_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(SPACE_SM))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .text_size(px(font_hdr))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(node.name.clone()),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(SPACE_XS))
                                        .rounded(ThemeTokens::radius_xs())
                                        .bg(ThemeTokens::color(tokens.surface_inset))
                                        .text_size(px(font_badge))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(format!("{} 列", node.column_count)),
                                ),
                        )
                        // Column Rows
                        .children(node.columns.iter().map(|col| {
                            div()
                                .h(px(row_h))
                                .px(px(pad_x))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(SPACE_SM))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_XS))
                                        .min_w_0()
                                        .flex_1()
                                        .overflow_hidden()
                                        .when(col.primary_key, |d| {
                                            d.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px(px(SPACE_XS))
                                                    .rounded(ThemeTokens::radius_xs())
                                                    .bg(ThemeTokens::color_alpha(tokens.warning, 0.14))
                                                    .text_size(px(font_badge))
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(ThemeTokens::color(tokens.warning))
                                                    .child("PK"),
                                            )
                                        })
                                        .when(col.foreign_key, |d| {
                                            d.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px(px(SPACE_XS))
                                                    .rounded(ThemeTokens::radius_xs())
                                                    .bg(ThemeTokens::color_alpha(tokens.primary, 0.14))
                                                    .text_size(px(font_badge))
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(ThemeTokens::color(tokens.primary))
                                                    .child("FK"),
                                            )
                                        })
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(font_row))
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(col.name.clone()),
                                        ),
                                )
                                .when_some(col.type_name.clone(), |d, ty| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .truncate()
                                            .max_w(px(84.0 * viewport.zoom))
                                            .text_size(px(font_badge))
                                            .text_color(ThemeTokens::color(tokens.text_muted))
                                            .child(ty),
                                    )
                                })
                        }))
                        .when(node.hidden_column_count > 0, |d| {
                            div()
                                .h(px(footer_h))
                                .px(px(pad_x))
                                .flex()
                                .items_center()
                                .text_size(px(font_badge))
                                .text_color(ThemeTokens::color(tokens.text_muted))
                                .child(format!("+{} 更多列", node.hidden_column_count))
                                .pipe(|footer| d.child(footer))
                        })
                });

                // Floating action card for selected table
                let selected_bar = self.selected_table.clone().map(|tbl| {
                    let tbl_data = tbl.clone();
                    let tbl_struct = tbl.clone();
                    div()
                        .absolute()
                        .left(px(SPACE_LG))
                        .bottom(px(SPACE_LG))
                        .px(px(SPACE_LG))
                        .py(px(SPACE_MD))
                        .rounded(ThemeTokens::radius_lg())
                        .bg(ThemeTokens::color(tokens.surface_raised))
                        .border_1()
                        .border_color(ThemeTokens::color(tokens.border))
                        .shadow(tokens.popover_shadow())
                        .flex()
                        .items_center()
                        .gap(px(SPACE_MD))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            Icon::new(IconName::Table2)
                                .size(px(ICON_SM))
                                .flex_shrink_0()
                                .text_color(ThemeTokens::color(tokens.text_secondary)),
                        )
                        .child(
                            div()
                                .max_w(px(240.0))
                                .truncate()
                                .text_size(px(FONT_MD))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(tbl),
                        )
                        .child(
                            Button::new("er-open-data")
                                .primary()
                                .small()
                                .icon(IconName::Table2)
                                .label("打开表数据")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_table_data(tbl_data.clone(), cx);
                                })),
                        )
                        .child(
                            Button::new("er-open-struct")
                                .secondary()
                                .small()
                                .icon(IconName::Settings)
                                .label("查看表结构")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_table_structure(tbl_struct.clone(), cx);
                                })),
                        )
                });

                div()
                    .id("er-canvas-viewport")
                    .relative()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .bg(ThemeTokens::color(tokens.surface))
                    .cursor(if self.dragging {
                        CursorStyle::ClosedHand
                    } else {
                        CursorStyle::OpenHand
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                            this.dragging = true;
                            this.drag_last_pos = Some(ev.position);
                            this.selected_table = None;
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                        if this.dragging {
                            if let Some(prev) = this.drag_last_pos {
                                let dx = f32::from(ev.position.x - prev.x);
                                let dy = f32::from(ev.position.y - prev.y);
                                this.viewport.pan_x += dx;
                                this.viewport.pan_y += dy;
                            }
                            this.drag_last_pos = Some(ev.position);
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _ev: &MouseUpEvent, _, cx| {
                            this.dragging = false;
                            this.drag_last_pos = None;
                            cx.notify();
                        }),
                    )
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                        let dy = match ev.delta {
                            ScrollDelta::Lines(p) => p.y,
                            ScrollDelta::Pixels(p) => f32::from(p.y) / 24.0,
                        };
                        if dy.abs() > 0.001 {
                            let factor = if dy > 0.0 { 1.08 } else { 0.92 };
                            let (cw, ch) = this.last_canvas_size;
                            this.viewport.zoom_by(factor, cw * 0.5, ch * 0.5);
                            cx.notify();
                        }
                    }))
                    .child(edge_canvas)
                    .children(cards)
                    .when_some(selected_bar, |d, bar| d.child(bar))
                    .into_any_element()
            }
        } else {
            PanelEmpty::render(IconName::Layers, "暂无 ER 图数据", None, &tokens).into_any_element()
        };

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(ThemeTokens::color(tokens.surface))
            .child(toolbar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(body),
            )
    }
}

trait ErWhenExt: Sized {
    fn when(self, cond: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if cond { f(self) } else { self }
    }
    fn when_some<T>(self, opt: Option<T>, f: impl FnOnce(Self, T) -> Self) -> Self {
        match opt {
            Some(v) => f(self, v),
            None => self,
        }
    }
    fn pipe<R>(self, f: impl FnOnce(Self) -> R) -> R {
        f(self)
    }
}

impl ErWhenExt for gpui_kit::Div {}
impl ErWhenExt for gpui_kit::Stateful<gpui_kit::Div> {}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::{DiagramKeyColumn, DiagramRelation, DiagramTable, SchemaDiagram};

    fn sample_er_model() -> ErModel {
        build_er_model(&SchemaDiagram {
            schema_name: Some("public".into()),
            tables: vec![
                DiagramTable {
                    name: "users".into(),
                    schema_name: "public".into(),
                    key_columns: vec![DiagramKeyColumn {
                        name: "id".into(),
                        type_name: Some("BIGINT".into()),
                        primary_key: true,
                        foreign_key: false,
                    }],
                    column_count: 4,
                },
                DiagramTable {
                    name: "orders".into(),
                    schema_name: "public".into(),
                    key_columns: vec![
                        DiagramKeyColumn {
                            name: "id".into(),
                            type_name: Some("BIGINT".into()),
                            primary_key: true,
                            foreign_key: false,
                        },
                        DiagramKeyColumn {
                            name: "user_id".into(),
                            type_name: Some("BIGINT".into()),
                            primary_key: false,
                            foreign_key: true,
                        },
                    ],
                    column_count: 6,
                },
            ],
            relations: vec![DiagramRelation {
                constraint_name: Some("fk_orders_users".into()),
                from_table: "orders".into(),
                from_column: "user_id".into(),
                to_table: "users".into(),
                to_column: "id".into(),
            }],
        })
    }

    #[test]
    fn viewport_zoom_pan_fit_and_svg_export_work() {
        let model = sample_er_model();
        let mut vp = ErViewport::default();
        vp.fit_to_canvas(&model, 1200.0, 800.0);
        assert!(vp.zoom >= MIN_ZOOM && vp.zoom <= MAX_ZOOM);

        let (sx, sy) = vp.world_to_screen(100.0, 50.0);
        let (wx, wy) = vp.screen_to_world(sx, sy);
        assert!((wx - 100.0).abs() < 0.01);
        assert!((wy - 50.0).abs() < 0.01);

        let connected = connected_table_set(&model, "orders");
        assert!(connected.contains("orders"));
        assert!(connected.contains("users"));

        let svg = export_er_svg(&model, &ThemeTokens::light(), ErEdgeStyle::Orthogonal);
        assert!(svg.starts_with("<svg"));
        assert!(svg.contains("users"));
        assert!(svg.contains("orders"));
        assert!(svg.contains("<path "));
        assert!(svg.ends_with("</svg>"));
    }
}
