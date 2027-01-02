//! Unit and headless `#[gpui_kit::test]` interaction tests covering:
//! - Track A (`PlainSelectItem`, `ToneSelectItem`, `styled_form_select`) & Track B (`DropdownSelect`)
//! - Wide-screen `HeaderDock` dropdown menu actions
//! - Single-layer `window_overlay` backdrop dismissal guard (`Esc` & outer backdrop click)
//! - Shared `(connection_id, schema)` catalog, `NamespaceListState` isolation, `objects_loaded`
//!   semantics, and O(N) `SchemaCatalog::merge_page`
//! - Unthrottled `ResourceExplorerView` full display & >2,000 object filter debounce
//! - `ObjectSearchModal` Top-80 caching & active SQL tab context priority

use crate::{
    AppState, CatalogObjectItem, DockBadgeTone, DocumentTab, DocumentTabId, DrawerShell,
    DropdownOption, DropdownSelect, DropdownTone, HeaderDockAction, HeaderDockMenuItem,
    HeaderDockState, HeaderDockView, ModalShell, ObjectSearchModal, PlainSelectItem,
    ResourceExplorerView, SchemaCatalog, SelectTone, ThemeTokens, ToneSelectItem, WorkbenchEvent,
    palettes::{ObjectSearchKindFilter, resolve_object_search_catalog},
    register_keybindings, styled_form_select,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Point, Render, Styled as _, TestAppContext, Window, WindowHandle,
    assets::IconName,
    base::Root,
    component::{GlobalState, IndexPath, searchable_list::SearchableListItem, select::SelectState},
    div, point, px, size,
    test::{TestEventExt as _, TestSupportExt as _, TestWindowExt as _},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Arc,
    time::Duration,
};
use zql_client::time::Instant;
use zql_core::{
    ConnectionProfile, DbType, DriverMode, Environment, SchemaObjectKind, SshTunnelSummary,
};

fn make_profile(id: i64, name: &str, env: Environment) -> ConnectionProfile {
    ConnectionProfile {
        id,
        name: name.to_string(),
        db_type: DbType::PostgreSql,
        jdbc_url: "jdbc:postgresql://localhost:5432/demo".to_string(),
        username: "postgres".to_string(),
        environment: env,
        readonly: false,
        driver_mode: DriverMode::Auto,
        group_name: None,
        tags: Vec::new(),
        default_schema: Some("public".to_string()),
        init_sql: None,
        description: None,
        ssh: SshTunnelSummary::default(),
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    }
}

fn make_table(connection_id: i64, schema: &str, name: &str) -> CatalogObjectItem {
    CatalogObjectItem {
        connection_id,
        schema: Some(schema.to_string()),
        name: name.to_string(),
        object_type: "TABLE".to_string(),
        kind: None,
        comment: None,
    }
}

fn make_view(connection_id: i64, schema: &str, name: &str) -> CatalogObjectItem {
    CatalogObjectItem {
        connection_id,
        schema: Some(schema.to_string()),
        name: name.to_string(),
        object_type: "VIEW".to_string(),
        kind: Some(SchemaObjectKind::View),
        comment: None,
    }
}

fn dispatch_and_render(
    window: WindowHandle<Root>,
    cx: &mut TestAppContext,
    action: impl FnOnce(&mut Window, &mut App),
) {
    cx.update_window(window.into(), |_, window, cx| action(window, cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.run_until_parked();
}

fn click_window_point(window: WindowHandle<Root>, cx: &mut TestAppContext, pos: Point<Pixels>) {
    dispatch_and_render(window, cx, |window, cx| {
        window.pointer_move(pos, None, cx);
        window.pointer_down(pos, MouseButton::Left, cx);
        window.pointer_up(pos, MouseButton::Left, cx);
    });
}

// ============================================================================
// 1. Track A & Track B Unit Tests
// ============================================================================

#[test]
fn plain_and_tone_select_items_support_search_subtitle_disabled_and_display_title() {
    let plain = PlainSelectItem::new(500usize, "每页 500 行").disabled(true);
    assert_eq!(plain.title().as_ref(), "每页 500 行");
    assert_eq!(*plain.value(), 500usize);
    assert!(SearchableListItem::disabled(&plain));
    assert!(plain.matches("500"));
    assert!(!plain.matches("1000"));

    let normal = ToneSelectItem::new(Environment::Dev, "开发环境").subtitle("dev-db");
    assert!(normal.display_title().is_none());
    assert!(normal.matches("DEV-DB"));
    assert!(normal.matches("开发"));
    assert!(!normal.matches("prod"));

    let prod = ToneSelectItem::new(Environment::Prod, "生产环境 (PROD)")
        .subtitle("orders-primary")
        .icon(IconName::ShieldAlert)
        .tone(SelectTone::Danger);
    assert!(prod.display_title().is_some());
    assert!(prod.matches("orders"));
    assert!(prod.matches("prod"));
    assert!(!SearchableListItem::disabled(&prod));

    let dot = ToneSelectItem::new(Environment::Test, "测试环境")
        .tone(SelectTone::SemanticDot(ThemeTokens::light().env_test))
        .disabled(true);
    assert!(dot.display_title().is_some());
    assert!(SearchableListItem::disabled(&dot));
}

// ============================================================================
// 2. Shared Catalog, NamespaceListState & O(N) merge_page Unit Tests
// ============================================================================

#[test]
fn merge_page_is_linear_deduplicates_case_insensitively_and_marks_objects_loaded() {
    let mut cat = SchemaCatalog::default();
    assert!(
        !cat.objects_loaded,
        "default SchemaCatalog must start unloaded"
    );
    assert!(!cat.truncated);

    // 10,000 unique tables + 2,000 case-variant duplicates + 1,000 views = 13,000 inputs
    let mut page0 = Vec::with_capacity(13_000);
    for i in 0..10_000usize {
        page0.push(make_table(1, "public", &format!("tbl_{i:05}")));
    }
    for i in 0..2_000usize {
        page0.push(make_table(1, "public", &format!("TBL_{i:05}")));
    }
    for i in 0..1_000usize {
        page0.push(make_view(1, "public", &format!("vw_{i:04}")));
    }

    let start = Instant::now();
    cat.merge_page(page0, 0, 15_000, 11_000, false, String::new());
    let elapsed = start.elapsed();

    assert!(cat.objects_loaded);
    assert!(!cat.loading);
    assert!(!cat.loading_more);
    assert!(cat.error.is_none());
    assert_eq!(cat.tables.len(), 10_000);
    assert_eq!(cat.views.len(), 1_000);
    assert_eq!(cat.loaded_count(), 11_000);
    assert!(
        elapsed < Duration::from_millis(500),
        "O(N) merge_page for 13k items took too long: {elapsed:?}"
    );

    // Page 1 append deduplicates against existing page 0 entries without clearing page 0
    let page1 = vec![
        make_table(1, "public", "tbl_00001"),
        make_table(1, "public", "tbl_10000"),
    ];
    cat.merge_page(page1, 1, 100, 11_001, false, String::new());
    assert_eq!(cat.tables.len(), 10_001);
}

#[test]
fn namespace_list_state_never_fabricates_empty_schema_catalog() {
    let mut state = AppState::new_noop();
    let mut pg = make_profile(1, "pg-dev", Environment::Dev);
    pg.default_schema = None;
    state.apply_set_connections(vec![pg]);

    let sql_tab = DocumentTabId::Sql("sql-ns-test".into());
    state.tabs.push(DocumentTab {
        id: sql_tab.clone(),
        title: "Query 1".into(),
        connection_id: 1,
        execution_schema: None,
        dirty: false,
        initial_sql: None,
    });
    state.active_tab_id = Some(sql_tab.clone());

    let events = state.apply_set_connection_namespaces(
        1,
        vec!["pg_catalog".into(), "public".into(), "analytics".into()],
    );
    assert!(
        state.catalogs.is_empty(),
        "setting namespaces must never write a fake empty SchemaCatalog into AppState::catalogs"
    );
    assert!(
        state.schema_catalogs.is_empty(),
        "setting namespaces must never populate AppState::schema_catalogs"
    );
    assert!(state.schema_catalog(1, Some("public")).is_none());
    assert_eq!(
        state.connection_namespaces(1).map(|n| n.schemas.as_slice()),
        Some(
            &[
                "pg_catalog".to_string(),
                "public".to_string(),
                "analytics".to_string()
            ][..]
        )
    );
    assert_eq!(state.explorer_schema.as_deref(), Some("public"));
    assert_eq!(state.tabs[0].execution_schema.as_deref(), Some("public"));
    assert!(events.iter().any(|e| matches!(
        e,
        WorkbenchEvent::SelectTabSchema { tab_id, schema }
            if tab_id == &sql_tab && schema.as_deref() == Some("public")
    )));
}

#[test]
fn shared_schema_catalogs_store_per_schema_arcs_and_invalidate_precisely() {
    let mut state = AppState::new_noop();
    state.apply_set_connections(vec![
        make_profile(1, "pg-1", Environment::Dev),
        make_profile(2, "pg-2", Environment::Test),
    ]);

    let mut pub_cat = SchemaCatalog {
        active_schema: Some("public".into()),
        schemas: vec!["public".into(), "analytics".into()],
        ..Default::default()
    };
    pub_cat.merge_page(
        vec![make_table(1, "public", "users")],
        0,
        100,
        1,
        false,
        String::new(),
    );
    let mut ana_cat = SchemaCatalog {
        active_schema: Some("analytics".into()),
        schemas: vec!["public".into(), "analytics".into()],
        ..Default::default()
    };
    ana_cat.merge_page(
        vec![make_table(1, "analytics", "events")],
        0,
        100,
        1,
        false,
        String::new(),
    );
    let mut conn2_cat = SchemaCatalog {
        active_schema: Some("public".into()),
        schemas: vec!["public".into()],
        ..Default::default()
    };
    conn2_cat.merge_page(
        vec![make_table(2, "public", "billing")],
        0,
        100,
        1,
        false,
        String::new(),
    );

    state.apply_set_schema_catalog(1, Some("public".into()), Arc::new(pub_cat));
    state.apply_set_schema_catalog(1, Some("analytics".into()), Arc::new(ana_cat));
    state.apply_set_schema_catalog(2, Some("public".into()), Arc::new(conn2_cat));

    // Case-insensitive lookup returns identical shared Arc
    let got_ana_1 = state
        .schema_catalog(1, Some("ANALYTICS"))
        .expect("analytics catalog present");
    let got_ana_2 = state
        .schema_catalog(1, Some("analytics"))
        .expect("analytics catalog present");
    assert!(Arc::ptr_eq(&got_ana_1, &got_ana_2));
    assert_eq!(got_ana_1.tables[0].name, "events");
    assert!(got_ana_1.objects_loaded);

    let got_pub = state
        .schema_catalog(1, Some("public"))
        .expect("public catalog present");
    assert_eq!(got_pub.tables[0].name, "users");
    assert!(got_ana_1.revision > got_pub.revision);

    // Also populate default ("") slot on conn 1 to verify named invalidation clears it too
    let mut default_slot_cat = SchemaCatalog {
        active_schema: None,
        schemas: vec!["public".into(), "analytics".into()],
        ..Default::default()
    };
    default_slot_cat.merge_page(
        vec![make_table(1, "public", "default_tbl")],
        0,
        100,
        1,
        false,
        String::new(),
    );
    state.apply_set_schema_catalog(1, None, Arc::new(default_slot_cat));
    assert!(state.schema_catalog_ref(1, None).is_some());

    // Single-schema invalidation removes both `(1, "public")` and default `(1, "")` slot,
    // while keeping `(1, "analytics")`, `namespaces[1]`, and conn 2 intact.
    assert!(state.apply_invalidate_schema_catalog(1, Some("PUBLIC")));
    assert!(state.schema_catalog(1, Some("public")).is_none());
    assert!(state.schema_catalog_ref(1, None).is_none());
    assert!(state.schema_catalog(1, Some("analytics")).is_some());
    assert!(state.connection_namespaces(1).is_some());
    assert!(state.schema_catalog(2, Some("public")).is_some());

    // `schema = None` invalidation clears ALL remaining schema slots for conn 1 (including
    // `(1, "analytics")`) and legacy `catalogs[1]`, while preserving `namespaces[1]` and conn 2!
    assert!(state.apply_invalidate_schema_catalog(1, None));
    assert!(state.schema_catalog(1, Some("analytics")).is_none());
    assert!(state.schema_catalog_ref(1, Some("analytics")).is_none());
    assert!(!state.catalogs.contains_key(&1));
    assert!(
        state.connection_namespaces(1).is_some(),
        "invalidate_schema_catalog(cid, None) must preserve connection namespaces"
    );
    assert!(state.schema_catalog(2, Some("public")).is_some());

    // Re-populate conn 1 and verify full connection invalidation removes catalogs AND namespaces
    let mut repop = SchemaCatalog {
        active_schema: Some("analytics".into()),
        schemas: vec!["public".into(), "analytics".into()],
        ..Default::default()
    };
    repop.merge_page(
        vec![make_table(1, "analytics", "events_v2")],
        0,
        100,
        1,
        false,
        String::new(),
    );
    state.apply_set_schema_catalog(1, Some("analytics".into()), Arc::new(repop));
    assert!(state.apply_invalidate_connection_catalogs(1));
    assert!(state.schema_catalog(1, Some("analytics")).is_none());
    assert!(state.connection_namespaces(1).is_none());
    assert!(state.schema_catalog(2, Some("public")).is_some());
}

#[test]
fn all_six_window_overlay_backdrops_use_unified_dismiss_guard() {
    let files = [
        ("overlays.rs", include_str!("overlays.rs"), 1usize),
        ("status_bar.rs", include_str!("status_bar.rs"), 1usize),
        ("palettes.rs", include_str!("palettes.rs"), 2usize),
        ("modals.rs", include_str!("modals.rs"), 1usize),
    ];
    for (name, src, expected_min_calls) in files {
        let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
        let calls = prod.matches("guard_overlay_backdrop(").count();
        assert!(
            calls >= expected_min_calls,
            "{name} expected at least {expected_min_calls} guard_overlay_backdrop call(s), found {calls}"
        );
    }
    // Verify ModalShell and DrawerShell both construct GuardedOverlayHost
    let overlays_prod = include_str!("overlays.rs")
        .split("#[cfg(test)]")
        .next()
        .unwrap();
    assert_eq!(
        overlays_prod
            .matches("let host = GuardedOverlayHost {")
            .count(),
        2,
        "both ModalShell and DrawerShell must route through GuardedOverlayHost"
    );
}

// ============================================================================
// 3. Headless GPUI Interaction Tests: DropdownSelect, HeaderDock, Backdrop Guard
// ============================================================================

struct DropdownHarness {
    selected: String,
    disabled_clicked: Rc<Cell<bool>>,
}

impl Render for DropdownHarness {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view_a = cx.entity().downgrade();
        let view_b = cx.entity().downgrade();
        let dis_flag = self.disabled_clicked.clone();
        let selected = self.selected.clone();

        div()
            .size_full()
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .id("dd-slot-container")
                    .test_support()
                    .w(px(280.0))
                    .child(
                        DropdownSelect::new("dd-full-width")
                            .sm()
                            .full_width()
                            .item(
                                DropdownOption::new("opt-alpha", "Alpha Option")
                                    .selected(selected == "alpha")
                                    .on_select(move |_, cx| {
                                        let _ = view_a.update(cx, |this, cx| {
                                            this.selected = "alpha".into();
                                            cx.notify();
                                        });
                                    }),
                            )
                            .item(
                                DropdownOption::new("opt-danger", "Danger Option")
                                    .tone(DropdownTone::Danger)
                                    .selected(selected == "danger")
                                    .on_select(move |_, cx| {
                                        let _ = view_b.update(cx, |this, cx| {
                                            this.selected = "danger".into();
                                            cx.notify();
                                        });
                                    }),
                            )
                            .item(
                                DropdownOption::new("opt-disabled", "Disabled Option")
                                    .disabled(true)
                                    .on_select(move |_, _| {
                                        dis_flag.set(true);
                                    }),
                            ),
                    ),
            )
            .child(DropdownSelect::new("dd-empty").md())
    }
}

#[gpui_kit::test]
fn dropdown_select_full_width_stretches_and_handles_selection_and_disabled(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    cx.update(register_keybindings);

    let disabled_clicked = Rc::new(Cell::new(false));
    let mut harness_ent = None;
    let window = cx.open_window(size(px(640.), px(420.)), |window, cx| {
        let ent = cx.new(|_| DropdownHarness {
            selected: "alpha".into(),
            disabled_clicked: disabled_clicked.clone(),
        });
        harness_ent = Some(ent.clone());
        Root::new(ent, window, cx)
    });
    let harness = harness_ent.unwrap();
    dispatch_and_render(window, cx, |window, _| window.activate_window());

    // 1. Verify `.full_width()` stretches trigger button to match parent slot width (280px)
    cx.update_window(window.into(), |_, window, _| {
        let slot_w: f32 = window.find("dd-slot-container").bounds().size.width.into();
        let trigger_w: f32 = window.find("dd-full-width").bounds().size.width.into();
        assert!(
            (slot_w - 280.0).abs() <= 1.0,
            "expected 280px slot, got {slot_w}"
        );
        assert!(
            (trigger_w - slot_w).abs() <= 1.0,
            "DropdownSelect::full_width() must stretch trigger ({trigger_w}px) to slot width ({slot_w}px)"
        );
    })
    .unwrap();

    // 2. Click trigger to open popup menu
    dispatch_and_render(window, cx, |window, cx| {
        window.click("dd-full-width", cx);
    });
    cx.update(|cx| {
        assert!(
            GlobalState::is_in_deferred_context(cx),
            "opening DropdownSelect must register deferred context"
        );
    });

    // 3. Click the disabled item (index 2) — should NOT invoke callback
    // Navigate via arrow key to "Danger Option" and press Enter
    dispatch_and_render(window, cx, |window, cx| {
        window.press("down", cx);
    });
    dispatch_and_render(window, cx, |window, cx| {
        window.press("down", cx);
    });
    dispatch_and_render(window, cx, |window, cx| {
        window.press("enter", cx);
    });
    cx.update(|cx| {
        assert_eq!(harness.read(cx).selected, "danger");
        assert!(!disabled_clicked.get());
        assert!(
            !GlobalState::is_in_deferred_context(cx),
            "selecting an option must dismiss the dropdown popup"
        );
    });
}

#[derive(Clone, Copy)]
enum ModalTestKind {
    ModalDropdown,
    ModalSelect,
    DrawerDropdown,
}

struct OverlayGuardHarness {
    kind: ModalTestKind,
    open: bool,
    selected: String,
    select_state: Entity<SelectState<Vec<ToneSelectItem<Environment>>>>,
    focus_handle: gpui_kit::FocusHandle,
}

impl Render for OverlayGuardHarness {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = ThemeTokens::light();
        let view_close = cx.entity().downgrade();
        let on_close = Rc::new(move |_: &mut Window, cx: &mut App| {
            let _ = view_close.update(cx, |this, cx| {
                this.open = false;
                cx.notify();
            });
        });

        let mut root = div().size_full().child("background-workspace");
        if self.open {
            match self.kind {
                ModalTestKind::ModalDropdown => {
                    let vw = cx.entity().downgrade();
                    let body = div().p(px(20.0)).child(
                        DropdownSelect::new("inside-modal-dd")
                            .sm()
                            .full_width()
                            .item(
                                DropdownOption::new("m-opt-1", "Option One")
                                    .selected(self.selected == "one")
                                    .on_select(move |_, cx| {
                                        let _ = vw.update(cx, |this, cx| {
                                            this.selected = "one".into();
                                            cx.notify();
                                        });
                                    }),
                            )
                            .item(DropdownOption::new("m-opt-2", "Option Two")),
                    );
                    root = root.child(
                        ModalShell::new("guard-test-modal", IconName::Settings, "Test Modal")
                            .width(420.0)
                            .focus_handle(self.focus_handle.clone())
                            .body(body)
                            .on_close(on_close)
                            .render(window, &tokens),
                    );
                }
                ModalTestKind::ModalSelect => {
                    let danger = self.select_state.read(cx).selected_value().copied()
                        == Some(Environment::Prod);
                    let body = div().p(px(20.0)).child(
                        styled_form_select(&self.select_state, &tokens, danger)
                            .id("inside-modal-select"),
                    );
                    root = root.child(
                        ModalShell::new("guard-select-modal", IconName::Database, "Select Modal")
                            .width(420.0)
                            .focus_handle(self.focus_handle.clone())
                            .body(body)
                            .on_close(on_close)
                            .render(window, &tokens),
                    );
                }
                ModalTestKind::DrawerDropdown => {
                    let body = div().p(px(20.0)).child(
                        DropdownSelect::new("inside-drawer-dd")
                            .sm()
                            .item(DropdownOption::new("d-opt-1", "Choice A").selected(true))
                            .item(DropdownOption::new("d-opt-2", "Choice B")),
                    );
                    root = root.child(
                        DrawerShell::new("guard-test-drawer", IconName::Search, "Test Drawer")
                            .width(360.0)
                            .focus_handle(self.focus_handle.clone())
                            .body(body)
                            .on_close(on_close)
                            .render(window, &tokens),
                    );
                }
            }
        }
        root
    }
}

fn open_overlay_guard_harness(
    kind: ModalTestKind,
    cx: &mut TestAppContext,
) -> (WindowHandle<Root>, Entity<OverlayGuardHarness>) {
    cx.update(gpui_kit::init);
    cx.update(register_keybindings);
    let mut ent_slot = None;
    let window = cx.open_window(size(px(900.), px(640.)), |window, cx| {
        let select_state = cx.new(|cx| {
            let items = vec![
                ToneSelectItem::new(Environment::Dev, "DEV")
                    .tone(SelectTone::SemanticDot(ThemeTokens::light().success)),
                ToneSelectItem::new(Environment::Prod, "PROD").tone(SelectTone::Danger),
            ];
            SelectState::new(items, Some(IndexPath::default()), window, cx)
        });
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let ent = cx.new(|_| OverlayGuardHarness {
            kind,
            open: true,
            selected: "one".into(),
            select_state,
            focus_handle,
        });
        ent_slot = Some(ent.clone());
        Root::new(ent, window, cx)
    });
    let ent = ent_slot.unwrap();
    dispatch_and_render(window, cx, |window, _| window.activate_window());
    (window, ent)
}

#[gpui_kit::test]
fn modal_shell_esc_and_backdrop_click_dismiss_only_dropdown_first_then_modal(
    cx: &mut TestAppContext,
) {
    let (window, harness) = open_overlay_guard_harness(ModalTestKind::ModalDropdown, cx);

    // 1. Open inner DropdownSelect inside ModalShell
    dispatch_and_render(window, cx, |window, cx| {
        window.click("inside-modal-dd", cx);
    });
    cx.update(|cx| {
        assert!(GlobalState::is_in_deferred_context(cx));
        assert!(harness.read(cx).open);
    });

    // 2. First Escape closes ONLY the inner dropdown, modal stays open!
    dispatch_and_render(window, cx, |window, cx| {
        window.press("escape", cx);
    });
    cx.update(|cx| {
        assert!(
            !GlobalState::is_in_deferred_context(cx),
            "first Esc must close the inner DropdownSelect"
        );
        assert!(
            harness.read(cx).open,
            "first Esc while dropdown is open must NOT close ModalShell"
        );
    });

    // 3. Re-open dropdown, then click outer modal backdrop (top-left corner outside centered card)
    dispatch_and_render(window, cx, |window, cx| {
        window.click("inside-modal-dd", cx);
    });
    cx.update(|cx| assert!(GlobalState::is_in_deferred_context(cx)));

    click_window_point(window, cx, point(px(16.), px(16.)));
    cx.update(|cx| {
        assert!(
            !GlobalState::is_in_deferred_context(cx),
            "first outer backdrop click must close the inner DropdownSelect"
        );
        assert!(
            harness.read(cx).open,
            "first outer backdrop click while dropdown is open must NOT close ModalShell"
        );
    });

    // 4. Second outer backdrop click closes the modal itself
    click_window_point(window, cx, point(px(16.), px(16.)));
    cx.update(|cx| {
        assert!(
            !harness.read(cx).open,
            "second outer backdrop click must close ModalShell"
        );
    });
}

#[gpui_kit::test]
fn modal_shell_esc_and_backdrop_click_guard_works_for_track_a_select(cx: &mut TestAppContext) {
    let (window, harness) = open_overlay_guard_harness(ModalTestKind::ModalSelect, cx);

    // Open Select via clicking its input trigger inside ModalShell
    dispatch_and_render(window, cx, |window, cx| {
        window.click("inside-modal-select", cx);
    });
    cx.update(|cx| {
        assert!(
            GlobalState::is_in_deferred_context(cx),
            "clicking Select trigger must open popup and enter deferred context"
        );
    });

    // First Esc closes Select only
    dispatch_and_render(window, cx, |window, cx| {
        window.press("escape", cx);
    });
    cx.update(|cx| {
        assert!(!GlobalState::is_in_deferred_context(cx));
        assert!(
            harness.read(cx).open,
            "Esc while Select popup is open must NOT close ModalShell"
        );
    });

    // Re-open Select, click outer backdrop -> closes Select only
    dispatch_and_render(window, cx, |window, cx| {
        window.click("inside-modal-select", cx);
    });
    cx.update(|cx| assert!(GlobalState::is_in_deferred_context(cx)));

    click_window_point(window, cx, point(px(16.), px(16.)));
    cx.update(|cx| {
        assert!(!GlobalState::is_in_deferred_context(cx));
        assert!(
            harness.read(cx).open,
            "first backdrop click while Select popup is open must NOT close ModalShell"
        );
    });

    // Second Esc now closes ModalShell cleanly
    dispatch_and_render(window, cx, |window, cx| {
        window.press("escape", cx);
    });
    cx.update(|cx| {
        assert!(
            !harness.read(cx).open,
            "Esc with no popup open must close ModalShell"
        );
    });
}

#[gpui_kit::test]
fn drawer_shell_backdrop_click_dismisses_inner_dropdown_before_drawer(cx: &mut TestAppContext) {
    let (window, harness) = open_overlay_guard_harness(ModalTestKind::DrawerDropdown, cx);

    dispatch_and_render(window, cx, |window, cx| {
        window.click("inside-drawer-dd", cx);
    });
    cx.update(|cx| assert!(GlobalState::is_in_deferred_context(cx)));

    // Click left side of window (outside right-docked 360px drawer)
    click_window_point(window, cx, point(px(24.), px(24.)));
    cx.update(|cx| {
        assert!(!GlobalState::is_in_deferred_context(cx));
        assert!(
            harness.read(cx).open,
            "first backdrop click must only dismiss inner dropdown inside DrawerShell"
        );
    });

    click_window_point(window, cx, point(px(24.), px(24.)));
    cx.update(|cx| {
        assert!(
            !harness.read(cx).open,
            "second backdrop click must close DrawerShell"
        );
    });
}

// ============================================================================
// 4. Wide-Screen HeaderDock Dropdown Support Test
// ============================================================================

#[gpui_kit::test]
fn header_dock_action_menu_renders_dropdown_and_emits_clicked_item_id(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(register_keybindings);

    let received = Rc::new(RefCell::new(Vec::<String>::new()));
    let mut state_slot = None;
    let window = cx.open_window(size(px(1400.), px(400.)), |window, cx| {
        let state = cx.new(|_| AppState::new_noop());
        let rec = received.clone();
        window
            .subscribe(&state, cx, move |_, ev: &WorkbenchEvent, _, _| {
                if let WorkbenchEvent::HeaderDockActionClicked(id) = ev {
                    rec.borrow_mut().push(id.clone());
                }
            })
            .detach();
        state.update(cx, |s, cx| {
            let dock = HeaderDockState {
                actions: vec![HeaderDockAction {
                    id: "cmd.on_error".into(),
                    label: "出错停止".into(),
                    shortcut: None,
                    primary: false,
                    danger: false,
                    disabled: false,
                }],
                badge_text: None,
            };
            let mut menus = HashMap::new();
            menus.insert(
                "cmd.on_error".into(),
                vec![
                    HeaderDockMenuItem::new("cmd.on_error.stop", "出错即停").checked(true),
                    HeaderDockMenuItem::new("cmd.on_error.continue", "出错继续").danger(true),
                ],
            );
            s.set_header_dock_with_menus(dock, DockBadgeTone::Default, menus, cx);
        });
        state_slot = Some(state.clone());
        let view = cx.new(|cx| HeaderDockView::new(state, cx));
        Root::new(view, window, cx)
    });
    let state = state_slot.unwrap();
    dispatch_and_render(window, cx, |window, _| window.activate_window());

    // Open the dock dropdown menu and pick the second item ("cmd.on_error.continue")
    dispatch_and_render(window, cx, |window, cx| {
        window.click("dock-act-cmd.on_error", cx);
    });
    cx.update(|cx| {
        assert!(
            GlobalState::is_in_deferred_context(cx),
            "HeaderDock dropdown action must open popup menu"
        );
    });
    dispatch_and_render(window, cx, |window, cx| {
        window.press("down", cx);
    });
    dispatch_and_render(window, cx, |window, cx| {
        window.press("down", cx);
    });
    dispatch_and_render(window, cx, |window, cx| {
        window.press("enter", cx);
    });
    assert_eq!(
        received.borrow().as_slice(),
        &["cmd.on_error.continue".to_string()]
    );

    // Clearing header dock clears attached menus too
    cx.update(|cx| {
        state.update(cx, |s, cx| {
            s.set_header_dock(HeaderDockState::default(), cx);
            assert!(s.header_dock_menus.is_empty());
        });
    });
}

// ============================================================================
// 5. ObjectSearchModal Top-80 Cache, Active SQL Tab Priority & Backdrop Guard
// ============================================================================

#[gpui_kit::test]
fn object_search_prioritizes_active_sql_tab_caches_top80_and_guards_backdrop(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    cx.update(register_keybindings);

    let mut state_slot = None;
    let mut modal_slot = None;
    let window = cx.open_window(size(px(960.), px(640.)), |window, cx| {
        let state = cx.new(|_| {
            let mut s = AppState::new_noop();
            s.apply_set_connections(vec![
                make_profile(1, "sidebar-conn", Environment::Dev),
                make_profile(2, "sql-tab-conn", Environment::Test),
            ]);
            s.active_connection_id = Some(1);
            s.explorer_schema = Some("public".into());

            // Sidebar catalog: conn 1 / public
            let mut sidebar_cat = SchemaCatalog {
                active_schema: Some("public".into()),
                schemas: vec!["public".into()],
                ..Default::default()
            };
            sidebar_cat.merge_page(
                vec![
                    make_table(1, "public", "pub_orders"),
                    make_table(1, "public", "pub_users"),
                ],
                0,
                100,
                2,
                false,
                String::new(),
            );
            s.apply_set_schema_catalog(1, Some("public".into()), Arc::new(sidebar_cat));

            // Active SQL tab catalog: conn 2 / analytics with 150 tables + 5 views
            let mut ana_cat = SchemaCatalog {
                active_schema: Some("analytics".into()),
                schemas: vec!["analytics".into()],
                ..Default::default()
            };
            let mut items = Vec::new();
            for i in 0..150usize {
                items.push(make_table(2, "analytics", &format!("ana_table_{i:03}")));
            }
            items.push(make_table(2, "analytics", "mid_events_log"));
            items.push(make_table(2, "analytics", "events_daily"));
            for i in 0..5usize {
                items.push(make_view(2, "analytics", &format!("ana_view_{i}")));
            }
            ana_cat.merge_page(items, 0, 200, 157, false, String::new());
            s.apply_set_schema_catalog(2, Some("analytics".into()), Arc::new(ana_cat));

            let sql_tab_id = DocumentTabId::Sql("sql-active".into());
            s.tabs.push(DocumentTab {
                id: sql_tab_id.clone(),
                title: "Query 1".into(),
                connection_id: 2,
                execution_schema: Some("analytics".into()),
                dirty: false,
                initial_sql: None,
            });
            s.active_tab_id = Some(sql_tab_id);
            s.object_search_open = true;
            s
        });
        state_slot = Some(state.clone());
        let modal = cx.new(|cx| ObjectSearchModal::new(state, window, cx));
        modal_slot = Some(modal.clone());
        Root::new(modal, window, cx)
    });
    let state = state_slot.unwrap();
    let modal = modal_slot.unwrap();
    dispatch_and_render(window, cx, |window, _| window.activate_window());

    // 1. Active SQL tab's `(2, "analytics")` takes priority over sidebar `(1, "public")` & caps at Top 80
    cx.update(|cx| {
        let (cid, schema, _) = resolve_object_search_catalog(state.read(cx)).unwrap();
        assert_eq!(cid, 2);
        assert_eq!(schema.as_deref(), Some("analytics"));

        modal.update(cx, |m, cx| {
            let before = m.cache_recompute_count();
            let first = m.ensure_matches(cx);
            assert_eq!(first.len(), 80);
            assert!(first.iter().all(|item| item.connection_id == 2));
            // Calling ensure_matches again with unchanged inputs MUST hit cache (0 recomputes)
            let _ = m.ensure_matches(cx);
            assert_eq!(m.cache_recompute_count(), before);
        });
    });

    // 2. Arrow key navigation does NOT trigger cache recomputation
    let recomputes_before_arrows = cx.update(|cx| modal.read(cx).cache_recompute_count());
    dispatch_and_render(window, cx, |window, cx| window.press("down", cx));
    dispatch_and_render(window, cx, |window, cx| window.press("down", cx));
    dispatch_and_render(window, cx, |window, cx| window.press("up", cx));
    let recomputes_after_arrows = cx.update(|cx| modal.read(cx).cache_recompute_count());
    assert_eq!(
        recomputes_before_arrows, recomputes_after_arrows,
        "arrow navigation in ObjectSearchModal must hit Top-80 cache without recomputing"
    );

    // 3. Query prefix ranking + kind filter invalidates cache cleanly
    let q_input = cx.update(|cx| modal.read(cx).query_input_for_test());
    dispatch_and_render(window, cx, |window, cx| {
        q_input.update(cx, |inp, cx| inp.set_value("events", window, cx));
    });
    cx.update(|cx| {
        modal.update(cx, |m, cx| {
            let hits = m.ensure_matches(cx);
            assert_eq!(hits.len(), 2);
            // Prefix match `events_daily` must rank ahead of substring match `mid_events_log`
            assert_eq!(hits[0].name, "events_daily");
            assert_eq!(hits[1].name, "mid_events_log");
        });
    });

    // 4. Kind filter change invalidates cache cleanly
    cx.update(|cx| {
        modal.update(cx, |m, cx| {
            let before = m.cache_recompute_count();
            m.set_kind_filter_for_test(ObjectSearchKindFilter::Views);
            let _ = m.ensure_matches(cx);
            assert_eq!(m.cache_recompute_count(), before + 1);
        });
    });

    // 5. Opening the migrated `obj-search-filter` DropdownSelect + clicking outer backdrop closes
    //    ONLY the dropdown; second backdrop click closes ObjectSearchModal!
    dispatch_and_render(window, cx, |window, cx| {
        window.click("obj-search-filter", cx);
    });
    cx.update(|cx| assert!(GlobalState::is_in_deferred_context(cx)));

    click_window_point(window, cx, point(px(16.), px(16.)));
    cx.update(|cx| {
        assert!(!GlobalState::is_in_deferred_context(cx));
        assert!(
            state.read(cx).object_search_open,
            "first backdrop click must only close obj-search-filter dropdown"
        );
    });

    // 6. Switching away from SQL tab falls back to sidebar catalog `(1, "public")`
    cx.update(|cx| {
        state.update(cx, |s, cx| {
            s.active_tab_id = Some(DocumentTabId::Management);
            cx.notify();
        });
        let (cid, schema, cat) = resolve_object_search_catalog(state.read(cx)).unwrap();
        assert_eq!(cid, 1);
        assert_eq!(schema.as_deref(), Some("public"));
        assert_eq!(cat.tables.len(), 2);
    });

    // 7. Second outer backdrop click closes ObjectSearchModal
    click_window_point(window, cx, point(px(16.), px(16.)));
    cx.update(|cx| {
        assert!(!state.read(cx).object_search_open);
    });
}

// ============================================================================
// 6. ResourceExplorerView Unthrottled Display & Filter Debounce Test
// ============================================================================

#[gpui_kit::test]
fn resource_explorer_renders_3000_tables_unthrottled_and_debounces_large_filter(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    cx.update(register_keybindings);

    let mut explorer_slot = None;
    let window = cx.open_window(size(px(320.), px(640.)), |window, cx| {
        let state = cx.new(|_| {
            let mut s = AppState::new_noop();
            s.apply_set_connections(vec![make_profile(1, "big-pg", Environment::Dev)]);
            s.active_connection_id = Some(1);
            s.explorer_schema = Some("public".into());
            let mut big_cat = SchemaCatalog {
                active_schema: Some("public".into()),
                schemas: vec!["public".into()],
                ..Default::default()
            };
            let items: Vec<_> = (0..3_000usize)
                .map(|i| make_table(1, "public", &format!("t_{i:04}")))
                .collect();
            big_cat.merge_page(items, 0, 3_000, 3_000, false, String::new());
            s.apply_set_schema_catalog(1, Some("public".into()), Arc::new(big_cat));
            s
        });
        let explorer = cx.new(|cx| ResourceExplorerView::new(state, window, cx));
        explorer_slot = Some(explorer.clone());
        Root::new(explorer, window, cx)
    });
    let explorer = explorer_slot.unwrap();
    dispatch_and_render(window, cx, |window, _| window.activate_window());

    // All 3,000 tables + 1 KindHeader row = 3,001 virtual rows, zero truncation & no LoadMore/ServerSearch
    cx.update(|cx| {
        let view = explorer.read(cx);
        assert_eq!(view.cached_rows_len(), 3_001);
        assert!(!view.has_load_more_or_server_search_row());
    });

    // Typing filter with > 2,000 objects debounces (not applied synchronously at t=0ms)
    let search_input = cx.update(|cx| explorer.read(cx).search_input_for_test());
    dispatch_and_render(window, cx, |window, cx| {
        search_input.update(cx, |inp, cx| inp.focus(window, cx));
    });
    dispatch_and_render(window, cx, |window, cx| {
        window.input("t_2999", cx);
    });
    cx.update(|cx| {
        assert_eq!(
            explorer.read(cx).debounced_keyword_for_test(),
            "",
            "catalog with > 2,000 objects must debounce filter input instead of rebuilding immediately"
        );
    });

    // Advance background timer past 80ms debounce window and verify filtered virtual tree
    cx.background_executor
        .advance_clock(Duration::from_millis(100));
    dispatch_and_render(window, cx, |_, _| {});
    cx.update(|cx| {
        let view = explorer.read(cx);
        assert_eq!(view.debounced_keyword_for_test(), "t_2999");
        // 1 KindHeader + 1 matched table ("t_2999"), still NO LoadMore / ServerSearch row
        assert_eq!(view.cached_rows_len(), 2);
        assert!(!view.has_load_more_or_server_search_row());
    });
}

#[gpui_kit::test]
fn resource_explorer_filters_immediately_without_debounce_at_or_below_2000_objects(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    cx.update(register_keybindings);

    let mut explorer_slot = None;
    let window = cx.open_window(size(px(320.), px(640.)), |window, cx| {
        let state = cx.new(|_| {
            let mut s = AppState::new_noop();
            s.apply_set_connections(vec![make_profile(1, "small-pg", Environment::Dev)]);
            s.active_connection_id = Some(1);
            s.explorer_schema = Some("public".into());
            let mut cat = SchemaCatalog {
                active_schema: Some("public".into()),
                schemas: vec!["public".into()],
                ..Default::default()
            };
            let items: Vec<_> = (0..50usize)
                .map(|i| make_table(1, "public", &format!("tbl_{i:02}")))
                .collect();
            cat.merge_page(items, 0, 50, 50, false, String::new());
            s.apply_set_schema_catalog(1, Some("public".into()), Arc::new(cat));
            s
        });
        let explorer = cx.new(|cx| ResourceExplorerView::new(state, window, cx));
        explorer_slot = Some(explorer.clone());
        Root::new(explorer, window, cx)
    });
    let explorer = explorer_slot.unwrap();
    dispatch_and_render(window, cx, |window, _| window.activate_window());

    let search_input = cx.update(|cx| explorer.read(cx).search_input_for_test());
    dispatch_and_render(window, cx, |window, cx| {
        search_input.update(cx, |inp, cx| inp.focus(window, cx));
    });
    dispatch_and_render(window, cx, |window, cx| {
        window.input("tbl_42", cx);
    });
    // Without advancing background clock, <= 2,000 objects updates immediately (0ms)
    cx.update(|cx| {
        let view = explorer.read(cx);
        assert_eq!(view.debounced_keyword_for_test(), "tbl_42");
        assert_eq!(view.cached_rows_len(), 2);
        assert!(!view.has_load_more_or_server_search_row());
    });
}

#[test]
fn explorer_show_comments_defaults_false_and_apply_schema_object_remarks_marks_loaded() {
    let mut state = AppState::new_noop();
    assert!(
        !state.explorer_show_comments,
        "侧栏对象注释默认应关闭以保障首屏快路径"
    );

    let fp_off = ResourceExplorerView::compute_watch_fingerprint(&state);
    state.explorer_show_comments = true;
    let fp_on = ResourceExplorerView::compute_watch_fingerprint(&state);
    assert_ne!(fp_off, fp_on, "注释开关变化必须刷新侧栏观察指纹");

    state.active_connection_id = Some(1);
    state.explorer_schema = Some("public".into());
    let mut cat = SchemaCatalog {
        active_schema: Some("public".into()),
        schemas: vec!["public".into()],
        objects_loaded: true,
        ..Default::default()
    };
    cat.push_items_dedup(vec![
        make_table(1, "public", "orders"),
        CatalogObjectItem {
            connection_id: 1,
            schema: Some("public".into()),
            name: "v_orders".into(),
            object_type: "VIEW".into(),
            kind: Some(SchemaObjectKind::View),
            comment: None,
        },
    ]);
    state.apply_set_schema_catalog(1, Some("public".into()), Arc::new(cat));
    let rev_initial = state
        .schema_catalog_ref(1, Some("public"))
        .unwrap()
        .revision;
    assert!(
        !state
            .schema_catalog_ref(1, Some("public"))
            .unwrap()
            .remarks_loaded
    );

    // Empty remarks map still sets `remarks_loaded = true` without bumping revision
    let empty_remarks = std::collections::HashMap::new();
    assert!(!state.apply_schema_object_remarks(1, Some("public"), &empty_remarks));
    let after_empty = state.schema_catalog_ref(1, Some("public")).unwrap();
    assert!(after_empty.remarks_loaded);
    assert_eq!(after_empty.revision, rev_initial);

    // Non-empty remarks (exact + case-insensitive) populate comments and bump revision once
    let mut remarks = std::collections::HashMap::new();
    remarks.insert("orders".to_string(), "订单主表".to_string());
    remarks.insert("V_ORDERS".to_string(), "订单汇总视图".to_string());
    assert!(state.apply_schema_object_remarks(1, Some("public"), &remarks));
    let after_fill = state.schema_catalog_ref(1, Some("public")).unwrap();
    assert!(after_fill.remarks_loaded);
    assert!(after_fill.revision > rev_initial);
    assert_eq!(after_fill.tables[0].comment.as_deref(), Some("订单主表"));
    assert_eq!(after_fill.views[0].comment.as_deref(), Some("订单汇总视图"));
    assert_eq!(
        state.catalogs.get(&1).unwrap().tables[0].comment.as_deref(),
        Some("订单主表")
    );

    // Re-applying identical remarks is idempotent and does not bump revision
    let rev_after_fill = after_fill.revision;
    assert!(!state.apply_schema_object_remarks(1, Some("public"), &remarks));
    assert_eq!(
        state
            .schema_catalog_ref(1, Some("public"))
            .unwrap()
            .revision,
        rev_after_fill
    );
}

#[gpui_kit::test]
fn set_explorer_show_comments_emits_event_only_on_change(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let state = cx.new(|_| AppState::new_noop());
    let emitted = std::rc::Rc::new(std::cell::RefCell::new(Vec::<bool>::new()));
    let emitted_cb = emitted.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&state, move |_, ev: &WorkbenchEvent, _| {
            if let WorkbenchEvent::ExplorerShowCommentsChanged(v) = ev {
                emitted_cb.borrow_mut().push(*v);
            }
        })
    });

    cx.update(|cx| {
        state.update(cx, |s, cx| {
            assert!(!s.explorer_show_comments);
            s.set_explorer_show_comments(false, cx);
            s.set_explorer_show_comments(true, cx);
            s.set_explorer_show_comments(true, cx);
            s.set_explorer_show_comments(false, cx);
        });
    });

    assert_eq!(*emitted.borrow(), vec![true, false]);
}

#[gpui_kit::test]
fn header_dock_updates_are_isolated_from_app_state_notifications(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let state = cx.new(|_| AppState::new_noop());
    let dock_model = cx.update(|cx| state.update(cx, |s, cx| s.ensure_header_dock_entity(cx)));

    let app_notifies = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let dock_notifies = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let app_notifies_cb = app_notifies.clone();
    let dock_notifies_cb = dock_notifies.clone();

    let _sub_app = cx.update(|cx| {
        cx.observe(&state, move |_, _| {
            app_notifies_cb.set(app_notifies_cb.get() + 1);
        })
    });
    let _sub_dock = cx.update(|cx| {
        cx.observe(&dock_model, move |_, _| {
            dock_notifies_cb.set(dock_notifies_cb.get() + 1);
        })
    });

    let dock_1 = HeaderDockState {
        actions: vec![HeaderDockAction {
            id: "sql.cancel".into(),
            label: "Cancel".into(),
            shortcut: None,
            primary: false,
            danger: true,
            disabled: false,
        }],
        badge_text: Some("0.2s".into()),
    };
    let dock_2 = HeaderDockState {
        actions: vec![HeaderDockAction {
            id: "sql.cancel".into(),
            label: "Cancel".into(),
            shortcut: None,
            primary: false,
            danger: true,
            disabled: false,
        }],
        badge_text: Some("0.4s".into()),
    };

    // 第 1 次设置：通知 HeaderDockModel 1 次，不通知 AppState
    cx.update(|cx| {
        state.update(cx, |s, cx| {
            s.set_header_dock_with_tone(dock_1.clone(), DockBadgeTone::Running, cx);
        });
    });
    assert_eq!(dock_notifies.get(), 1);
    assert_eq!(app_notifies.get(), 0);

    // 相同内容重复调用必须被 PartialEq 守卫拦截（通知数保持 1）
    cx.update(|cx| {
        state.update(cx, |s, cx| {
            s.set_header_dock_with_tone(dock_1, DockBadgeTone::Running, cx);
        });
    });
    assert_eq!(
        dock_notifies.get(),
        1,
        "重复相同的 set_header_dock_with_tone 不得重复通知"
    );
    assert_eq!(app_notifies.get(), 0);

    // 经过时间跳变仅唤醒 HeaderDockModel（通知数升至 2），仍不触发全局 AppState::notify()
    cx.update(|cx| {
        state.update(cx, |s, cx| {
            s.set_header_dock_with_tone(dock_2, DockBadgeTone::Running, cx);
        });
    });

    assert_eq!(
        app_notifies.get(),
        0,
        "HeaderDockModel 挂载后高频耗时刷新不得触发全局 AppState::notify()"
    );
    assert_eq!(dock_notifies.get(), 2);
}

#[gpui_kit::test]
fn transient_explorer_width_drag_skips_disk_writes_and_subpixel_noise(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let dir = std::env::temp_dir().join(format!("zql-drag-width-{}", uuid::Uuid::new_v4()));
    let store = zql_store::PreferencesStore::new(dir.join("preferences.json"));
    let state = cx.new(|_| AppState::new_with_desktop_prefs_store(store.clone()));

    let notifies = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let notifies_cb = notifies.clone();
    let _sub = cx.update(|cx| {
        cx.observe(&state, move |_, _| {
            notifies_cb.set(notifies_cb.get() + 1);
        })
    });

    // 小于 0.5px 抖动直接跳过（0 次通知、0 次写盘）
    cx.update(|cx| {
        state.update(cx, |s, cx| {
            let start_w = s.explorer_width;
            s.set_explorer_width_transient(start_w + 0.2, cx);
            assert_eq!(s.explorer_width, start_w);
        });
    });
    assert_eq!(notifies.get(), 0);

    // 连续拖拽 40 像素步进（每帧一次独立 update），全程零磁盘写
    for step in 1..=40 {
        cx.update(|cx| {
            state.update(cx, |s, cx| {
                s.set_explorer_width_transient(240.0 + step as f32 * 2.0, cx);
            });
        });
    }
    cx.update(|cx| {
        state.update(cx, |s, _| {
            assert_eq!(s.prefs_write_count(), 0);
            assert_eq!(s.explorer_width, 320.0);
            // 松手时持久化并刷盘验证
            s.commit_explorer_width();
            s.flush_preferences_sync();
            assert_eq!(s.prefs_write_count(), 1);
        });
    });

    assert_eq!(notifies.get(), 40);
    assert_eq!(store.load().unwrap().explorer_width, 320.0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn tab_strip_watch_fingerprint_ignores_initial_sql_and_detects_meta_changes() {
    use crate::tab_strip::TabStripWatchFingerprint;

    let mut state = AppState::new_noop();
    let tid = DocumentTabId::Sql("sql-fp-1".into());
    state.tabs.push(DocumentTab {
        id: tid.clone(),
        title: "SQL 1".into(),
        connection_id: 1,
        execution_schema: Some("public".into()),
        dirty: false,
        initial_sql: Some(std::sync::Arc::from("SELECT 1")),
    });
    state.active_tab_id = Some(tid.clone());

    let fp1 = TabStripWatchFingerprint::from_state(&state);
    // 仅改变后台 SQL 内容（未改变 dirty/title）时标签栏指纹保持不变
    state.tabs[0].initial_sql = Some(std::sync::Arc::from(
        "SELECT ".to_string() + &"1".repeat(8192),
    ));
    let fp2 = TabStripWatchFingerprint::from_state(&state);
    assert_eq!(fp1, fp2);

    // 改变 dirty 标记时指纹立即变化
    state.tabs[0].dirty = true;
    let fp3 = TabStripWatchFingerprint::from_state(&state);
    assert_ne!(fp2, fp3);
}

// ============================================================================
// 4. Overlay Shortcut Isolation & TypedConfirmationModal Interaction Tests
// ============================================================================

struct ModalShortcutIsolationHarness {
    modal_open: bool,
    input: Entity<gpui_kit::component::input::InputState>,
    leaked_actions: Rc<RefCell<Vec<&'static str>>>,
}

impl Render for ModalShortcutIsolationHarness {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        use crate::shortcuts::{
            ActivateTab1, CloseActiveTab, ExecuteScript, ExecuteSql, FormatSql, NewSqlTab,
            OpenCommandPalette, OpenObjectSearch, SaveActiveTab, ToggleExplorer,
        };
        let tokens = ThemeTokens::light();
        let leaked = self.leaked_actions.clone();
        let mut root = div()
            .id("shortcut-isolation-root")
            .size_full()
            .on_action({
                let l = leaked.clone();
                move |_: &ExecuteSql, _, _| l.borrow_mut().push("ExecuteSql")
            })
            .on_action({
                let l = leaked.clone();
                move |_: &ExecuteScript, _, _| l.borrow_mut().push("ExecuteScript")
            })
            .on_action({
                let l = leaked.clone();
                move |_: &FormatSql, _, _| l.borrow_mut().push("FormatSql")
            })
            .on_action({
                let l = leaked.clone();
                move |_: &SaveActiveTab, _, _| l.borrow_mut().push("SaveActiveTab")
            })
            .on_action({
                let l = leaked.clone();
                move |_: &CloseActiveTab, _, _| l.borrow_mut().push("CloseActiveTab")
            })
            .on_action({
                let l = leaked.clone();
                move |_: &NewSqlTab, _, _| l.borrow_mut().push("NewSqlTab")
            })
            .on_action({
                let l = leaked.clone();
                move |_: &ActivateTab1, _, _| l.borrow_mut().push("ActivateTab1")
            })
            .on_action({
                let l = leaked.clone();
                move |_: &ToggleExplorer, _, _| l.borrow_mut().push("ToggleExplorer")
            })
            .on_action({
                let l = leaked.clone();
                move |_: &OpenCommandPalette, _, _| l.borrow_mut().push("OpenCommandPalette")
            })
            .on_action({
                let l = leaked.clone();
                move |_: &OpenObjectSearch, _, _| l.borrow_mut().push("OpenObjectSearch")
            });

        if self.modal_open {
            let input_el = gpui_kit::component::input::Input::new(&self.input);
            root = root.child(
                ModalShell::new("iso-modal", IconName::Braces, "Test Modal")
                    .body(div().p(px(16.0)).child(input_el))
                    .render(window, &tokens),
            );
        }
        root
    }
}

#[gpui_kit::test]
fn guard_overlay_backdrop_blocks_workspace_actions_from_leaking_behind_modal(
    cx: &mut TestAppContext,
) {
    use crate::shortcuts::{
        ActivateTab1, CloseActiveTab, ExecuteScript, ExecuteSql, FormatSql, NewSqlTab,
        OpenCommandPalette, OpenObjectSearch, SaveActiveTab, ToggleExplorer,
    };
    cx.update(gpui_kit::init);
    cx.update(register_keybindings);

    let leaked = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let mut input_slot = None;
    let leaked_for_win = leaked.clone();
    let window = cx.open_window(size(px(900.), px(640.)), |window, cx| {
        let input = cx.new(|cx| gpui_kit::component::input::InputState::new(window, cx));
        input_slot = Some(input.clone());
        let harness = cx.new(|_| ModalShortcutIsolationHarness {
            modal_open: true,
            input,
            leaked_actions: leaked_for_win,
        });
        Root::new(harness, window, cx)
    });
    let input = input_slot.unwrap();
    dispatch_and_render(window, cx, |window, cx| {
        window.activate_window();
        input.update(cx, |inp, cx| inp.focus(window, cx));
    });

    dispatch_and_render(window, cx, |window, cx| {
        window.dispatch_action(Box::new(ExecuteSql), cx);
        window.dispatch_action(Box::new(ExecuteScript), cx);
        window.dispatch_action(Box::new(FormatSql), cx);
        window.dispatch_action(Box::new(SaveActiveTab), cx);
        window.dispatch_action(Box::new(CloseActiveTab), cx);
        window.dispatch_action(Box::new(NewSqlTab), cx);
        window.dispatch_action(Box::new(ActivateTab1), cx);
        window.dispatch_action(Box::new(ToggleExplorer), cx);
        window.dispatch_action(Box::new(OpenCommandPalette), cx);
        window.dispatch_action(Box::new(OpenObjectSearch), cx);
    });

    assert!(
        leaked.borrow().is_empty(),
        "open overlay must block workspace actions from bubbling behind modal, leaked: {:?}",
        *leaked.borrow()
    );
}

#[gpui_kit::test]
fn typed_confirmation_modal_clears_back_to_back_prod_prompt_and_tracks_enter_feedback(
    cx: &mut TestAppContext,
) {
    use crate::{ConfirmationPrompt, TypedConfirmationModal};
    cx.update(gpui_kit::init);
    cx.update(register_keybindings);

    let mut state_slot = None;
    let mut modal_slot = None;
    let window = cx.open_window(size(px(900.), px(640.)), |window, cx| {
        let state = cx.new(|_| AppState::new_noop());
        let modal = cx.new(|cx| TypedConfirmationModal::new(state.clone(), window, cx));
        state_slot = Some(state);
        modal_slot = Some(modal.clone());
        Root::new(modal, window, cx)
    });
    let state = state_slot.unwrap();
    let modal = modal_slot.unwrap();

    // Open Prod confirmation #1
    let (tx1, mut rx1) = crate::confirmation_oneshot::channel();
    dispatch_and_render(window, cx, |window, cx| {
        window.activate_window();
        state.update(cx, |s, cx| {
            s.open_confirmation(
                ConfirmationPrompt::Production {
                    connection_name: "prod-pg".into(),
                    action_label: "执行 SQL".into(),
                    detail: None,
                },
                tx1,
                cx,
            );
        });
    });

    // 1. Enter on empty input sets submit_attempted and does NOT confirm
    dispatch_and_render(window, cx, |window, cx| {
        modal.update(cx, |m, cx| m.trigger_confirm_for_test(window, cx));
    });
    cx.update(|cx| {
        assert!(modal.read(cx).submit_attempted_for_test());
        assert!(state.read(cx).pending_confirmation.is_some());
    });
    assert!(rx1.try_recv().unwrap().is_none());

    // 2. Typing mismatched text + Enter still rejects
    let confirm_input = cx.update(|cx| modal.read(cx).confirm_input_for_test());
    dispatch_and_render(window, cx, |window, cx| {
        confirm_input.update(cx, |inp, cx| inp.set_value("prod-wrong", window, cx));
        modal.update(cx, |m, cx| m.trigger_confirm_for_test(window, cx));
    });
    cx.update(|cx| {
        assert!(modal.read(cx).submit_attempted_for_test());
        assert!(state.read(cx).pending_confirmation.is_some());
    });

    // 3. Typing exact name confirms #1 AND opening identical Prod prompt #2 immediately
    // (without any intermediate empty frame) must clear input and validation state!
    let (tx2, _rx2) = crate::confirmation_oneshot::channel();
    dispatch_and_render(window, cx, |window, cx| {
        confirm_input.update(cx, |inp, cx| inp.set_value("prod-pg", window, cx));
        modal.update(cx, |m, cx| m.trigger_confirm_for_test(window, cx));
        state.update(cx, |s, cx| {
            s.open_confirmation(
                ConfirmationPrompt::Production {
                    connection_name: "prod-pg".into(),
                    action_label: "执行 SQL".into(),
                    detail: None,
                },
                tx2,
                cx,
            );
        });
    });

    let res1 = rx1
        .try_recv()
        .expect("prompt #1 must resolve")
        .flatten()
        .unwrap();
    assert_eq!(res1.typed_text, "prod-pg");
    cx.update(|cx| {
        assert_eq!(
            modal.read(cx).confirm_input_value_for_test(cx),
            "",
            "back-to-back identical Prod prompt must start with empty confirmation input"
        );
        assert!(!modal.read(cx).submit_attempted_for_test());
    });
}

#[gpui_kit::test]
fn command_palette_arrow_keys_follow_grouped_visual_order(cx: &mut TestAppContext) {
    use crate::CommandPaletteModal;
    cx.update(gpui_kit::init);
    cx.update(register_keybindings);

    let mut state_slot = None;
    let mut palette_slot = None;
    let window = cx.open_window(size(px(900.), px(640.)), |window, cx| {
        let state = cx.new(|_| {
            let mut s = AppState::new_noop();
            s.apply_set_connections(vec![make_profile(1, "dev-pg", Environment::Dev)]);
            // Boost a Navigation command so raw `filter_commands` interleaves Navigation and SQL
            s.recent_commands = vec!["view.toggle_theme".into()];
            s
        });
        let palette = cx.new(|cx| CommandPaletteModal::new(state.clone(), window, cx));
        state_slot = Some(state);
        palette_slot = Some(palette.clone());
        Root::new(palette, window, cx)
    });
    let state = state_slot.unwrap();
    let palette = palette_slot.unwrap();

    dispatch_and_render(window, cx, |window, cx| {
        window.activate_window();
        state.update(cx, |s, cx| s.open_command_palette(cx));
    });

    let visual_ids = cx.update(|cx| palette.update(cx, |p, cx| p.visual_command_ids_for_test(cx)));
    assert!(visual_ids.len() >= 4);
    let initial_sel =
        cx.update(|cx| palette.update(cx, |p, cx| p.selected_command_id_for_test(cx)));
    assert_eq!(initial_sel.as_deref(), Some(visual_ids[0].as_str()));

    let q_input = cx.update(|cx| palette.read(cx).query_input_for_test());
    dispatch_and_render(window, cx, |window, cx| {
        q_input.update(cx, |inp, cx| inp.focus(window, cx));
    });

    // Press Down twice and verify selection steps strictly through visual_ids[1] then visual_ids[2]
    dispatch_and_render(window, cx, |window, cx| {
        window.press("down", cx);
    });
    let sel_1 = cx.update(|cx| palette.update(cx, |p, cx| p.selected_command_id_for_test(cx)));
    assert_eq!(sel_1.as_deref(), Some(visual_ids[1].as_str()));

    dispatch_and_render(window, cx, |window, cx| {
        window.press("down", cx);
    });
    let sel_2 = cx.update(|cx| palette.update(cx, |p, cx| p.selected_command_id_for_test(cx)));
    assert_eq!(sel_2.as_deref(), Some(visual_ids[2].as_str()));

    // Press Up once and verify it steps cleanly back to visual_ids[1]
    dispatch_and_render(window, cx, |window, cx| {
        window.press("up", cx);
    });
    let sel_back = cx.update(|cx| palette.update(cx, |p, cx| p.selected_command_id_for_test(cx)));
    assert_eq!(sel_back.as_deref(), Some(visual_ids[1].as_str()));
}

#[gpui_kit::test]
fn diagnostics_pool_section_navigation_clears_header_dock_and_emits_open_management(
    cx: &mut TestAppContext,
) {
    use crate::WorkspaceToolKind;
    use zql_core::ManagementSection;

    cx.update(gpui_kit::init);
    let state = cx.new(|_| AppState::new_noop());
    let _dock_model = cx.update(|cx| state.update(cx, |s, cx| s.ensure_header_dock_entity(cx)));

    let opened_sections = std::rc::Rc::new(std::cell::RefCell::new(Vec::<ManagementSection>::new()));
    let opened_cb = opened_sections.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&state, move |_, ev: &WorkbenchEvent, _| {
            if let WorkbenchEvent::OpenManagement(sec) = ev {
                opened_cb.borrow_mut().push(*sec);
            }
        })
    });

    // Opening ManagementSection::Pool routes to WorkspaceToolKind::Diagnostics on Pool sub-tab
    cx.update(|cx| {
        state.update(cx, |s, cx| {
            s.open_management(ManagementSection::Pool, cx);
            assert_eq!(
                s.active_tab_id,
                Some(DocumentTabId::Tool(WorkspaceToolKind::Diagnostics))
            );
            assert_eq!(
                s.active_tool_section(WorkspaceToolKind::Diagnostics),
                ManagementSection::Pool
            );
        });
    });

    // Simulate PoolOverviewPanelView docking its wide-screen Refresh action
    cx.update(|cx| {
        state.update(cx, |s, cx| {
            s.set_header_dock(
                HeaderDockState {
                    actions: vec![HeaderDockAction {
                        id: "pool.refresh".into(),
                        label: "Refresh".into(),
                        shortcut: None,
                        primary: true,
                        danger: false,
                        disabled: false,
                    }],
                    badge_text: None,
                },
                cx,
            );
            assert_eq!(s.header_dock.actions.len(), 1);
        });
    });

    // Switching Diagnostics segmented sub-tab to Sessions clears the Pool HeaderDock action
    cx.update(|cx| {
        state.update(cx, |s, cx| {
            s.set_tool_section(
                WorkspaceToolKind::Diagnostics,
                ManagementSection::Sessions,
                cx,
            );
            assert!(
                s.header_dock.actions.is_empty(),
                "switching away from Pool sub-tab must clear stale HeaderDock actions"
            );
            assert_eq!(
                s.active_tool_section(WorkspaceToolKind::Diagnostics),
                ManagementSection::Sessions
            );
        });
    });

    // Switching back to Pool emits OpenManagement(Pool) so cached PoolOverviewPanelView re-docks
    cx.update(|cx| {
        state.update(cx, |s, cx| {
            s.set_tool_section(WorkspaceToolKind::Diagnostics, ManagementSection::Pool, cx);
        });
    });

    assert_eq!(
        *opened_sections.borrow(),
        vec![
            ManagementSection::Pool,
            ManagementSection::Sessions,
            ManagementSection::Pool,
        ]
    );
}

#[gpui_kit::test]
fn preferences_autosave_debounces_async_client_saves_without_os_threads(cx: &mut TestAppContext) {
    use std::sync::Mutex;
    use zql_client::{
        AdminApi, AuthApi, ClientFuture, ConnectionsApi, EventStreamApi, MetadataApi, OpsApi,
        PreferencesApi, SqlApi, SystemApi, TableDataApi, WorkbenchClient, box_client_future,
    };
    use zql_core::{UserPreferences, ZqlResult};

    struct RecordingPrefsClient {
        noop: crate::NoopWorkbenchClient,
        saved: Arc<Mutex<Vec<UserPreferences>>>,
    }

    impl WorkbenchClient for RecordingPrefsClient {
        fn auth(&self) -> &dyn AuthApi {
            &self.noop
        }
        fn system(&self) -> &dyn SystemApi {
            &self.noop
        }
        fn connections(&self) -> &dyn ConnectionsApi {
            &self.noop
        }
        fn metadata(&self) -> &dyn MetadataApi {
            &self.noop
        }
        fn sql(&self) -> &dyn SqlApi {
            &self.noop
        }
        fn table_data(&self) -> &dyn TableDataApi {
            &self.noop
        }
        fn ops(&self) -> &dyn OpsApi {
            &self.noop
        }
        fn admin(&self) -> &dyn AdminApi {
            &self.noop
        }
        fn preferences(&self) -> &dyn PreferencesApi {
            self
        }
        fn events(&self) -> &dyn EventStreamApi {
            &self.noop
        }
    }

    impl PreferencesApi for RecordingPrefsClient {
        fn load(&self) -> ClientFuture<'_, ZqlResult<UserPreferences>> {
            box_client_future(async { Ok(UserPreferences::default()) })
        }

        fn save(&self, prefs: UserPreferences) -> ClientFuture<'_, ZqlResult<UserPreferences>> {
            let saved = self.saved.clone();
            box_client_future(async move {
                saved.lock().expect("lock saved prefs").push(prefs.clone());
                Ok(prefs)
            })
        }
    }

    cx.update(gpui_kit::init);
    let saved = Arc::new(Mutex::new(Vec::<UserPreferences>::new()));
    let client: Arc<dyn WorkbenchClient> = Arc::new(RecordingPrefsClient {
        noop: crate::NoopWorkbenchClient,
        saved: saved.clone(),
    });
    let platform = Arc::new(crate::NoopPlatformBridge::web(zql_core::AuthMode::Disabled));
    let state = cx.update(|cx| AppState::new_entity(client, platform, None, cx));

    // Rapidly toggle theme and sidebar width multiple times within the 250ms debounce window
    for step in 0..8 {
        cx.update(|cx| {
            state.update(cx, |s, cx| {
                s.explorer_width = 260.0 + step as f32 * 10.0;
                s.theme_mode = if step % 2 == 0 {
                    crate::ThemeMode::Dark
                } else {
                    crate::ThemeMode::Light
                };
                s.persist_preferences();
                cx.notify();
            });
        });
        cx.background_executor
            .advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
    }

    // Before 250ms of quiet time, nothing should have been dispatched to the client yet
    assert_eq!(saved.lock().unwrap().len(), 0);

    // After 250ms of quiet time, exactly ONE coalesced async save lands with the final state
    cx.background_executor
        .advance_clock(Duration::from_millis(300));
    cx.run_until_parked();

    let writes = saved.lock().unwrap();
    assert_eq!(
        writes.len(),
        1,
        "rapid preference mutations must coalesce into a single async client save"
    );
    assert_eq!(writes[0].explorer_width, 330.0);
    assert_eq!(writes[0].theme, "light");
    cx.update(|cx| {
        assert_eq!(state.read(cx).prefs_write_count(), 1);
    });
}

#[gpui_kit::test]
fn register_keybindings_for_platform_binds_web_safe_alternates_alongside_desktop_defaults(
    cx: &mut TestAppContext,
) {
    use crate::shortcuts::{CloseActiveTab, OpenManagementCenter, ToggleTheme};

    cx.update(gpui_kit::init);
    cx.update(|cx| {
        crate::register_keybindings_for_platform(&std::collections::BTreeMap::new(), true, cx);
    });

    let hits = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let hits_settings = hits.clone();
    let hits_close = hits.clone();
    let hits_theme = hits.clone();

    struct ShortcutSink {
        focus_handle: gpui_kit::FocusHandle,
        on_settings: Rc<RefCell<Vec<&'static str>>>,
        on_close: Rc<RefCell<Vec<&'static str>>>,
        on_theme: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Render for ShortcutSink {
        fn render(&mut self, _: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let s = self.on_settings.clone();
            let c = self.on_close.clone();
            let t = self.on_theme.clone();
            div()
                .track_focus(&self.focus_handle)
                .size_full()
                .on_action(move |_: &OpenManagementCenter, _, _| s.borrow_mut().push("settings"))
                .on_action(move |_: &CloseActiveTab, _, _| c.borrow_mut().push("close"))
                .on_action(move |_: &ToggleTheme, _, _| t.borrow_mut().push("theme"))
        }
    }

    let mut focus_slot = None;
    let window = cx.open_window(size(px(800.), px(600.)), |window, cx| {
        let fh = cx.focus_handle();
        focus_slot = Some(fh.clone());
        let view = cx.new(|_| ShortcutSink {
            focus_handle: fh,
            on_settings: hits_settings,
            on_close: hits_close,
            on_theme: hits_theme,
        });
        Root::new(view, window, cx)
    });
    let fh = focus_slot.unwrap();
    dispatch_and_render(window, cx, |window, cx| {
        window.activate_window();
        fh.focus(window, cx);
    });

    for key in ["alt-,", "alt-w", "alt-shift-t"] {
        dispatch_and_render(window, cx, |window, cx| {
            window.press(key, cx);
        });
    }

    assert_eq!(*hits.borrow(), vec!["settings", "close", "theme"]);
}
