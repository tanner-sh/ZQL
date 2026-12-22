use crate::{
    runtime::{run_on_tokio, update_weak},
    style::{segmented_sm_tinted_item, workspace_toolbar},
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
use zql_core::er_layout::{
    ErEdge, ErModel, ErNode, NODE_FOOTER_HEIGHT, NODE_HEADER_HEIGHT, NODE_ROW_HEIGHT, NODE_WIDTH,
    build_er_model,
};
use zql_engine::EngineHub;
use zql_ui_shell::{
    AppState, DocumentTab, DocumentTabId, ErrorBanner, FONT_LG, FONT_MD, FONT_SM, FONT_XL,
    FONT_XS, HeaderDockAction, HeaderDockState, ICON_SM, PanelEmpty, PanelLoading, SPACE_2XS,
    SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens, WIDE_DOCK_BREAKPOINT,
    WorkbenchEvent, db_type_badge, hairline_v, tinted_badge, segmented_trough,
};
use std::collections::HashSet;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ErNodeRole {
    Focus,
    Parent,
    Child,
    Bidirectional,
    DefaultHub,
    DefaultLeaf,
}

fn classify_er_node_role(
    node_name: &str,
    focus_table: Option<&str>,
    edges: &[ErEdge],
    tokens: &ThemeTokens,
) -> (ErNodeRole, u32, Option<&'static str>) {
    if let Some(focus) = focus_table {
        if node_name.eq_ignore_ascii_case(focus) {
            return (ErNodeRole::Focus, tokens.primary, Some("FOCUS"));
        }
        let is_parent = edges.iter().any(|e| {
            e.from.eq_ignore_ascii_case(focus) && e.to.eq_ignore_ascii_case(node_name)
        });
        let is_child = edges.iter().any(|e| {
            e.to.eq_ignore_ascii_case(focus) && e.from.eq_ignore_ascii_case(node_name)
        });
        match (is_parent, is_child) {
            (true, true) => {
                return (
                    ErNodeRole::Bidirectional,
                    tokens.object_routine,
                    Some("1↔N"),
                );
            }
            (true, false) => return (ErNodeRole::Parent, tokens.warning, Some("1 · 父表")),
            (false, true) => return (ErNodeRole::Child, tokens.object_matview, Some("N · 子表")),
            (false, false) => {}
        }
    }

    let in_degree = edges
        .iter()
        .filter(|e| !e.self_reference && e.to.eq_ignore_ascii_case(node_name))
        .count();
    if in_degree >= 2 {
        (ErNodeRole::DefaultHub, tokens.object_table, None)
    } else {
        let hash = node_name
            .bytes()
            .fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
        let palette = [
            tokens.object_table,
            tokens.object_view,
            tokens.object_matview,
            tokens.object_sequence,
        ];
        (ErNodeRole::DefaultLeaf, palette[hash % palette.len()], None)
    }
}

/// Export the current layered ER model into a standalone vector `.svg` string
/// (including card header accent strips, FK crow's-foot markers, 1-side perpendicular ticks, and `1`/`N` labels).
pub fn export_er_svg(model: &ErModel, tokens: &ThemeTokens, edge_style: ErEdgeStyle) -> String {
    let w = model.width.max(400.0);
    let h = model.height.max(300.0);
    let bg = hex_css(tokens.canvas_bg);
    let card_bg = hex_css(tokens.surface_raised);
    let header_bg = hex_css(tokens.surface_subtle);
    let border = hex_css(tokens.border);
    let edge_stroke = hex_css(tokens.text_muted);
    let text = hex_css(tokens.text);
    let text_sec = hex_css(tokens.text_secondary);
    let primary = hex_css(tokens.primary);
    let warning = hex_css(tokens.warning);
    let matview = hex_css(tokens.object_matview);

    let mut out = String::with_capacity(6144);
    out.push_str(&format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" font-family="PingFang SC, Microsoft YaHei, system-ui, sans-serif">"##
    ));
    out.push_str(&format!(r##"<rect width="100%" height="100%" fill="{bg}"/>"##));

    // Edges + crow's-foot (N) & perpendicular tick (1) cardinality markers
    for edge in &model.edges {
        if edge.points.len() < 2 {
            continue;
        }
        let p0 = edge.points[0];
        let pn = *edge.points.last().unwrap();
        let d = match edge_style {
            ErEdgeStyle::Orthogonal => {
                let mut path = format!("M {:.1} {:.1}", p0.x, p0.y);
                for pt in &edge.points[1..] {
                    path.push_str(&format!(" L {:.1} {:.1}", pt.x, pt.y));
                }
                path
            }
            ErEdgeStyle::Bezier => {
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

        // Many-side crow's foot at p0
        let p1 = edge.points[1];
        let dir_start = if p1.x >= p0.x { 1.0_f32 } else { -1.0_f32 };
        let base_x = p0.x + dir_start * 8.0;
        out.push_str(&format!(
            r##"<path d="M {base_x:.1} {:.1} L {:.1} {:.1} M {base_x:.1} {:.1} L {:.1} {:.1}" fill="none" stroke="{matview}" stroke-width="1.5"/>"##,
            p0.y,
            p0.x,
            p0.y - 5.0,
            p0.y,
            p0.x,
            p0.y + 5.0
        ));
        out.push_str(&format!(
            r##"<text x="{:.1}" y="{:.1}" font-size="10" font-weight="700" fill="{matview}">N</text>"##,
            p0.x + dir_start * 10.0,
            p0.y - 6.0
        ));

        // 1-side perpendicular bar at pn
        let prev = edge.points[edge.points.len() - 2];
        let dir_end = if pn.x >= prev.x { -1.0_f32 } else { 1.0_f32 };
        let bar_x = pn.x + dir_end * 6.0;
        out.push_str(&format!(
            r##"<line x1="{bar_x:.1}" y1="{:.1}" x2="{bar_x:.1}" y2="{:.1}" stroke="{warning}" stroke-width="1.6"/>"##,
            pn.y - 5.5,
            pn.y + 5.5
        ));
        out.push_str(&format!(
            r##"<text x="{:.1}" y="{:.1}" font-size="10" font-weight="700" fill="{warning}">1</text>"##,
            pn.x + dir_end * 9.0,
            pn.y - 6.0
        ));
    }

    // Table cards with 3px top accent strip
    for node in &model.nodes {
        let nx = node.x;
        let ny = node.y;
        let nw = node.width;
        let nh = node.height;
        let (_, role_hex, _) = classify_er_node_role(&node.name, None, &model.edges, tokens);
        let strip_color = hex_css(role_hex);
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
            r##"<rect width="{nw:.1}" height="3" rx="1.5" fill="{strip_color}"/>"##
        ));
        out.push_str(&format!(
            r##"<line x1="0" y1="{hdr_h:.1}" x2="{nw:.1}" y2="{hdr_h:.1}" stroke="{border}" stroke-width="1"/>"##
        ));
        out.push_str(&format!(
            r##"<text x="12" y="{:.1}" font-size="{f_hdr:.0}" font-weight="600" fill="{text}">{}</text>"##,
            hdr_h * 0.66,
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
                let ty_color = hex_css(tokens.sql_type_accent(ty));
                out.push_str(&format!(
                    r##"<text x="{:.1}" y="{cy:.1}" text-anchor="end" font-size="{f_meta:.0}" fill="{ty_color}">{}</text>"##,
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
                        "er.export_svg" => this.export_svg(window, cx),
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
        // Viewport zoom/fit controls live exclusively in the bottom-right canvas HUD so wide
        // screens (>=1200px) never duplicate "适应画布" across HeaderDock and the canvas.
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

    fn export_svg(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ref model) = self.model else {
            return;
        };
        let tokens = self.app_state.read(cx).tokens();
        let svg = export_er_svg(model, &tokens, self.edge_style);

        let schema_tag = self
            .schema_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("schema");
        let default_dir = self.app_state.read(cx).default_export_dir();
        let suggested = format!("{schema_tag}-er-diagram.svg");
        let rx = cx.prompt_for_new_path(&default_dir, Some(&suggested));
        let app_state = self.app_state.clone();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(path))) = rx.await else {
                return;
            };
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let write_res = std::fs::write(&path, &svg);
            let _ = cx.update(|_, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(svg));
                match write_res {
                    Ok(_) => {
                        let path_str = path.display().to_string();
                        app_state.update(cx, |s, cx| {
                            s.remember_export_dir(&path, cx);
                            s.push_notification(
                                zql_ui_shell::NotificationKind::Success,
                                "导出 ER 图",
                                format!("已导出 ER 图 SVG 至 {path_str}（同时已复制到剪贴板）"),
                                Some(path_str),
                                cx,
                            );
                        });
                    }
                    Err(e) => {
                        app_state.update(cx, |s, cx| {
                            s.push_error("导出 ER 图", None, format!("写入 SVG 失败：{e}"), cx);
                        });
                    }
                }
            });
        })
        .detach();
    }

    /// Paint adaptive CAD-like engineering dot matrix across the visible ER canvas viewport.
    fn paint_dot_grid(
        bounds: Bounds<Pixels>,
        viewport: ErViewport,
        tokens: &ThemeTokens,
        window: &mut Window,
    ) {
        let ox = f32::from(bounds.origin.x);
        let oy = f32::from(bounds.origin.y);
        let cw = f32::from(bounds.size.width);
        let ch = f32::from(bounds.size.height);
        if cw <= 4.0 || ch <= 4.0 {
            return;
        }

        let mut world_step = 24.0_f32;
        while world_step * viewport.zoom < 15.0 {
            world_step *= 2.0;
        }
        let (wx0, wy0) = viewport.screen_to_world(0.0, 0.0);
        let (wx1, wy1) = viewport.screen_to_world(cw, ch);
        let ix_start = (wx0 / world_step).floor() as i32;
        let ix_end = (wx1 / world_step).ceil() as i32;
        let iy_start = (wy0 / world_step).floor() as i32;
        let iy_end = (wy1 / world_step).ceil() as i32;

        // Guard extreme bounds
        if (ix_end - ix_start).saturating_mul(iy_end - iy_start) > 16_000 {
            return;
        }

        let mut minor_pb = PathBuilder::stroke(px(1.5));
        let mut major_pb = PathBuilder::stroke(px(2.2));
        let mut has_minor = false;
        let mut has_major = false;

        for ix in ix_start..=ix_end {
            let wx = ix as f32 * world_step;
            for iy in iy_start..=iy_end {
                let wy = iy as f32 * world_step;
                let (sx, sy) = viewport.world_to_screen(wx, wy);
                if sx < 0.0 || sx > cw || sy < 0.0 || sy > ch {
                    continue;
                }
                let px_x = ox + sx;
                let px_y = oy + sy;
                if ix.rem_euclid(5) == 0 && iy.rem_euclid(5) == 0 {
                    major_pb.move_to(point(px(px_x - 1.1), px(px_y)));
                    major_pb.line_to(point(px(px_x + 1.1), px(px_y)));
                    has_major = true;
                } else {
                    minor_pb.move_to(point(px(px_x - 0.75), px(px_y)));
                    minor_pb.line_to(point(px(px_x + 0.75), px(px_y)));
                    has_minor = true;
                }
            }
        }

        let minor_color = ThemeTokens::color_alpha(
            tokens.canvas_dot,
            if tokens.mode.is_dark() { 0.65 } else { 0.74 },
        );
        let major_color = ThemeTokens::color_alpha(
            tokens.border_strong,
            if tokens.mode.is_dark() { 0.85 } else { 0.90 },
        );
        if has_minor
            && let Ok(path) = minor_pb.build()
        {
            window.paint_path(path, minor_color);
        }
        if has_major
            && let Ok(path) = major_pb.build()
        {
            window.paint_path(path, major_color);
        }
    }

    /// Paint FK edges and cardinality markers (crow's-foot many-side + perpendicular 1-side)
    /// directly via GPUI `PathBuilder` & `window.paint_path`, distinguishing outbound (`primary` cobalt)
    /// vs inbound (`object_matview` teal) relations when a table is focused.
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
            let is_outbound = focus_lower
                .as_deref()
                .is_some_and(|f| edge.from.eq_ignore_ascii_case(f));
            let is_inbound = focus_lower
                .as_deref()
                .is_some_and(|f| edge.to.eq_ignore_ascii_case(f));
            let is_highlighted = is_outbound || is_inbound;
            let is_dimmed = focus_lower.is_some() && !is_highlighted;

            let stroke_w = if is_highlighted { 2.2 } else { 1.5 };
            let color = if is_outbound && is_inbound {
                ThemeTokens::color(tokens.object_routine)
            } else if is_outbound {
                ThemeTokens::color(tokens.primary)
            } else if is_inbound {
                ThemeTokens::color(tokens.object_matview)
            } else if is_dimmed {
                ThemeTokens::color_alpha(tokens.text_disabled, 0.22)
            } else {
                ThemeTokens::color_alpha(
                    tokens.text_muted,
                    if tokens.mode.is_dark() { 0.72 } else { 0.65 },
                )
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
            let foot_len = 8.5 * viewport.zoom.clamp(0.5, 1.4);
            let foot_spread = 5.5 * viewport.zoom.clamp(0.5, 1.4);
            let (s0x, s0y) = viewport.world_to_screen(p0.x, p0.y);
            let mut crow = PathBuilder::stroke(px(stroke_w));
            let base = point(px(ox + s0x + dir_start * foot_len), px(oy + s0y));
            crow.move_to(base);
            crow.line_to(point(px(ox + s0x), px(oy + s0y - foot_spread)));
            crow.move_to(base);
            crow.line_to(point(px(ox + s0x), px(oy + s0y + foot_spread)));
            let crow_color = if is_dimmed || is_highlighted {
                color
            } else {
                ThemeTokens::color_alpha(tokens.object_matview, 0.85)
            };
            if let Ok(path) = crow.build() {
                window.paint_path(path, crow_color);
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
            let one_color = if is_dimmed || is_highlighted {
                color
            } else {
                ThemeTokens::color_alpha(tokens.warning, 0.88)
            };
            if let Ok(path) = one_bar.build() {
                window.paint_path(path, one_color);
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

        let db_type = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .map(|c| c.db_type);
        let is_ortho = self.edge_style == ErEdgeStyle::Orthogonal;
        let edge_segment = segmented_trough(&tokens)
            .child(
                segmented_sm_tinted_item(
                    "er-style-ortho",
                    "正交",
                    is_ortho,
                    Some(tokens.primary),
                    &tokens,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.edge_style = ErEdgeStyle::Orthogonal;
                        cx.notify();
                    }),
                ),
            )
            .child(
                segmented_sm_tinted_item(
                    "er-style-bezier",
                    "曲线",
                    !is_ortho,
                    Some(tokens.object_matview),
                    &tokens,
                )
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
                    .when_some(db_type, |d, dt| d.child(db_type_badge(dt, &tokens)))
                    .child(tinted_badge(
                        format!("{table_count} 表 · {edge_count} 外键"),
                        tokens.object_table,
                        &tokens,
                    ))
                    .child(
                        div()
                            .w(px(if is_docked { 176.0 } else { 140.0 }))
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
                    .gap(px(SPACE_SM))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .child(tinted_badge("↗ FK 出向", tokens.primary, &tokens))
                            .child(tinted_badge("↙ PK 入向", tokens.object_matview, &tokens)),
                    )
                    .child(edge_segment)
                    .when(!is_docked, |d| {
                        d.child(hairline_v(14.0, &tokens))
                            .child(
                                Button::new("er-export-svg")
                                    .secondary()
                                    .small()
                                    .icon(IconName::Download)
                                    .label("导出 SVG")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.export_svg(window, cx)
                                    })),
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
                        Self::paint_dot_grid(bounds, viewport, &tokens_canvas, window);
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

                // Cardinality `1` / `N` badges & active edge column pills
                let show_all_cardinalities =
                    model.edges.len() <= 24 && viewport.zoom >= 0.65 && focus_table.is_none();
                let mut cardinality_badges = Vec::new();
                for edge in &model.edges {
                    if edge.points.len() < 2 {
                        continue;
                    }
                    let is_active = focus_table.as_deref().is_some_and(|f| {
                        edge.from.eq_ignore_ascii_case(f) || edge.to.eq_ignore_ascii_case(f)
                    });
                    if !is_active && !show_all_cardinalities {
                        continue;
                    }
                    let p0 = edge.points[0];
                    let p1 = edge.points[1];
                    let pn = *edge.points.last().unwrap();
                    let prev = edge.points[edge.points.len() - 2];

                    let dir_start = if p1.x >= p0.x { 1.0_f32 } else { -1.0_f32 };
                    let (s0x, s0y) = viewport.world_to_screen(p0.x, p0.y);
                    let n_x = s0x + dir_start * 14.0 - 7.0;
                    let n_y = s0y - 17.0;
                    let (n_fg, n_bg, n_border) = tokens.badge_tint(tokens.object_matview);
                    cardinality_badges.push(
                        div()
                            .absolute()
                            .left(px(n_x))
                            .top(px(n_y))
                            .px(px(SPACE_XS))
                            .rounded(ThemeTokens::radius_xs())
                            .bg(n_bg)
                            .border_1()
                            .border_color(n_border)
                            .font_family("monospace")
                            .font_weight(gpui_kit::FontWeight::BOLD)
                            .text_size(px(FONT_XS))
                            .text_color(n_fg)
                            .child("N"),
                    );

                    let dir_end = if pn.x >= prev.x { -1.0_f32 } else { 1.0_f32 };
                    let (enx, eny) = viewport.world_to_screen(pn.x, pn.y);
                    let one_x = enx + dir_end * 14.0 - 6.0;
                    let one_y = eny - 17.0;
                    let (o_fg, o_bg, o_border) = tokens.badge_tint(tokens.warning);
                    cardinality_badges.push(
                        div()
                            .absolute()
                            .left(px(one_x))
                            .top(px(one_y))
                            .px(px(SPACE_XS))
                            .rounded(ThemeTokens::radius_xs())
                            .bg(o_bg)
                            .border_1()
                            .border_color(o_border)
                            .font_family("monospace")
                            .font_weight(gpui_kit::FontWeight::BOLD)
                            .text_size(px(FONT_XS))
                            .text_color(o_fg)
                            .child("1"),
                    );

                    if is_active && !edge.columns.is_empty() {
                        let mid_x = (s0x + enx) * 0.5 - 48.0;
                        let mid_y = (s0y + eny) * 0.5 - 9.0;
                        let is_out = focus_table
                            .as_deref()
                            .is_some_and(|f| edge.from.eq_ignore_ascii_case(f));
                        let edge_acc = if is_out {
                            tokens.primary
                        } else {
                            tokens.object_matview
                        };
                        let (efg, _, eborder) = tokens.badge_tint(edge_acc);
                        let col_mapping = edge
                            .columns
                            .iter()
                            .map(|pair| format!("{} → {}", pair.from_column, pair.to_column))
                            .collect::<Vec<_>>()
                            .join(", ");
                        cardinality_badges.push(
                            div()
                                .absolute()
                                .left(px(mid_x))
                                .top(px(mid_y))
                                .px(px(SPACE_XS))
                                .py(px(1.0))
                                .rounded(ThemeTokens::radius_xs())
                                .bg(ThemeTokens::color(tokens.surface_raised))
                                .border_1()
                                .border_color(eborder)
                                .font_family("monospace")
                                .text_size(px(FONT_XS))
                                .text_color(efg)
                                .child(col_mapping),
                        );
                    }
                }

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
                    let is_search_hit =
                        !search_kw.is_empty() && node.name.to_lowercase().contains(&search_kw);

                    let (_, role_accent, role_tag) = classify_er_node_role(
                        &node.name,
                        focus_table.as_deref(),
                        &model.edges,
                        &tokens,
                    );
                    let strip_accent = if is_selected || is_search_hit {
                        tokens.primary
                    } else {
                        role_accent
                    };

                    let border_color = if is_selected || is_search_hit {
                        ThemeTokens::color(tokens.primary)
                    } else if is_connected {
                        ThemeTokens::color_alpha(strip_accent, 0.72)
                    } else {
                        ThemeTokens::color(tokens.border)
                    };
                    let header_bg = ThemeTokens::color_alpha(
                        strip_accent,
                        if tokens.mode.is_dark() { 0.13 } else { 0.075 },
                    );

                    let name_click = node.name.clone();
                    let name_hover = node.name.clone();
                    let header_h = NODE_HEADER_HEIGHT * card_scale * viewport.zoom;
                    let row_h = NODE_ROW_HEIGHT * card_scale * viewport.zoom;
                    let footer_h = NODE_FOOTER_HEIGHT * card_scale * viewport.zoom;
                    let font_hdr = (FONT_MD * viewport.zoom).clamp(FONT_XS, FONT_XL);
                    let font_row = (FONT_SM * viewport.zoom).clamp(FONT_XS, FONT_LG);
                    let font_badge = (FONT_XS * viewport.zoom).clamp(FONT_XS, FONT_SM);
                    let pad_x = (SPACE_LG * viewport.zoom).clamp(SPACE_SM, SPACE_XL);
                    let strip_h = (3.0 * viewport.zoom).clamp(2.5, 4.0);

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
                        .when(is_dimmed, |d| d.opacity(0.42))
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
                        // Card Header with 3px Top Semantic Accent Strip
                        .child(
                            div()
                                .relative()
                                .h(px(header_h))
                                .px(px(pad_x))
                                .bg(header_bg)
                                .border_b_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(SPACE_XS))
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .right_0()
                                        .top_0()
                                        .h(px(strip_h))
                                        .bg(ThemeTokens::color(strip_accent)),
                                )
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
                                .when_some(role_tag, |d, rtag| {
                                    let (rfg, rbg, _) = tokens.badge_tint(strip_accent);
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(SPACE_XS))
                                            .rounded(ThemeTokens::radius_xs())
                                            .bg(rbg)
                                            .text_size(px(font_badge))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(rfg)
                                            .child(rtag),
                                    )
                                })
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
                            let (pk_fg, pk_bg, _) = tokens.badge_tint(tokens.warning);
                            let (fk_fg, fk_bg, _) = tokens.badge_tint(tokens.primary);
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
                                                    .bg(pk_bg)
                                                    .font_family("monospace")
                                                    .text_size(px(font_badge))
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(pk_fg)
                                                    .child("PK"),
                                            )
                                        })
                                        .when(col.foreign_key, |d| {
                                            d.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px(px(SPACE_XS))
                                                    .rounded(ThemeTokens::radius_xs())
                                                    .bg(fk_bg)
                                                    .font_family("monospace")
                                                    .text_size(px(font_badge))
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(fk_fg)
                                                    .child("FK"),
                                            )
                                        })
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(font_row))
                                                .font_weight(if col.primary_key {
                                                    gpui_kit::FontWeight::SEMIBOLD
                                                } else {
                                                    gpui_kit::FontWeight::NORMAL
                                                })
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(col.name.clone()),
                                        ),
                                )
                                .when_some(col.type_name.clone(), |d, ty| {
                                    let ty_acc = tokens.sql_type_accent(&ty);
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .truncate()
                                            .max_w(px(84.0 * viewport.zoom))
                                            .font_family("monospace")
                                            .text_size(px(font_badge))
                                            .text_color(ThemeTokens::color(ty_acc))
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

                // Floating action card for selected table (bottom-left)
                let selected_bar = self.selected_table.clone().map(|tbl| {
                    let out_cnt = model
                        .edges
                        .iter()
                        .filter(|e| e.from.eq_ignore_ascii_case(&tbl))
                        .count();
                    let in_cnt = model
                        .edges
                        .iter()
                        .filter(|e| e.to.eq_ignore_ascii_case(&tbl))
                        .count();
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
                        .border_l_2()
                        .border_color(ThemeTokens::color(tokens.primary))
                        .shadow(tokens.popover_shadow())
                        .flex()
                        .items_center()
                        .gap(px(SPACE_MD))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            Icon::new(IconName::Table2)
                                .size(px(ICON_SM))
                                .flex_shrink_0()
                                .text_color(ThemeTokens::color(tokens.object_table)),
                        )
                        .child(
                            div()
                                .max_w(px(220.0))
                                .truncate()
                                .text_size(px(FONT_MD))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(tbl),
                        )
                        .child(tinted_badge(
                            format!("↗ {out_cnt}"),
                            tokens.primary,
                            &tokens,
                        ))
                        .child(tinted_badge(
                            format!("↙ {in_cnt}"),
                            tokens.object_matview,
                            &tokens,
                        ))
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

                // Deduplicated floating viewport zoom & fit HUD (bottom-right)
                let zoom_hud = div()
                    .id("er-zoom-hud")
                    .absolute()
                    .right(px(SPACE_LG))
                    .bottom(px(SPACE_LG))
                    .px(px(SPACE_SM))
                    .py(px(SPACE_2XS))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.popover_shadow())
                    .flex()
                    .items_center()
                    .gap(px(SPACE_2XS))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Button::new("er-hud-zoom-out")
                            .ghost()
                            .small()
                            .icon(IconName::Minus)
                            .tooltip("缩小视口")
                            .on_click(cx.listener(|this, _, _, cx| this.zoom_step(0.85, cx))),
                    )
                    .child(
                        div()
                            .id("er-hud-zoom-reset")
                            .min_w(px(48.0))
                            .px(px(SPACE_XS))
                            .rounded(ThemeTokens::radius_sm())
                            .cursor_pointer()
                            .text_center()
                            .font_family("monospace")
                            .text_size(px(FONT_SM))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(ThemeTokens::color(tokens.text))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    let (cw, ch) = this.last_canvas_size;
                                    let factor = 1.0 / this.viewport.zoom.max(0.01);
                                    this.viewport.zoom_by(factor, cw * 0.5, ch * 0.5);
                                    cx.notify();
                                }),
                            )
                            .child(format!("{zoom_pct}%")),
                    )
                    .child(
                        Button::new("er-hud-zoom-in")
                            .ghost()
                            .small()
                            .icon(IconName::Plus)
                            .tooltip("放大视口")
                            .on_click(cx.listener(|this, _, _, cx| this.zoom_step(1.18, cx))),
                    )
                    .child(hairline_v(14.0, &tokens))
                    .child(
                        Button::new("er-hud-fit")
                            .ghost()
                            .small()
                            .icon(IconName::Maximize2)
                            .label("适应画布")
                            .on_click(cx.listener(|this, _, _, cx| this.fit_canvas(cx))),
                    );

                div()
                    .id("er-canvas-viewport")
                    .relative()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .bg(ThemeTokens::color(tokens.canvas_bg))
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
                    .children(cardinality_badges)
                    .children(cards)
                    .when_some(selected_bar, |d, bar| d.child(bar))
                    .child(zoom_hud)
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
        assert!(svg.contains(">N</text>"));
        assert!(svg.contains(">1</text>"));
        assert!(svg.ends_with("</svg>"));

        let tokens = ThemeTokens::light();
        let (role_focus, c_focus, _) =
            classify_er_node_role("orders", Some("orders"), &model.edges, &tokens);
        let (role_parent, c_parent, _) =
            classify_er_node_role("users", Some("orders"), &model.edges, &tokens);
        assert_eq!(role_focus, ErNodeRole::Focus);
        assert_eq!(c_focus, tokens.primary);
        assert_eq!(role_parent, ErNodeRole::Parent);
        assert_eq!(c_parent, tokens.warning);
    }
}
