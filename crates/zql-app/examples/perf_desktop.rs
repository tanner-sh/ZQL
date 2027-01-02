//! 真实窗口的工作台 CPU 基准。用法和测量边界见 docs/reviews/2026-12-22-workbench-performance.md。
#![allow(clippy::result_large_err)]

#[allow(dead_code)]
#[path = "../src/i18n.rs"]
mod i18n;
#[allow(dead_code)]
#[path = "../src/log_filter.rs"]
mod log_filter;
#[allow(dead_code)]
#[path = "../src/menus.rs"]
mod menus;
#[allow(dead_code)]
#[path = "../src/runtime.rs"]
mod runtime;

use gpui_kit::{
    App, AppContext as _, AsyncWindowContext, Bounds, Entity, Keystroke, Window, WindowBounds,
    WindowOptions,
    component::table::{TableDelegate, TableState},
    px, size,
};
use runtime::DesktopRuntime;
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};
use zql_core::{ConnectionRequest, DbType, DriverMode, Environment};
use zql_engine::SqlScriptRequest;
use zql_store::PreferencesStore;
use zql_ui_shell::{AppState, DocumentTab, DocumentTabId, ThemeMode, WorkbenchEvent};
use zql_ui_sql::{SqlEditorView, SqlResultTableDelegate, byte_offset_to_lsp_position};
use zql_ui_table::EditableTableDelegate;

const WARMUP: usize = 5;
const N: usize = 51;

fn seed(rt: &DesktopRuntime, width: usize) -> i64 {
    let connection = rt
        .services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "性能测试".into(),
                db_type: DbType::Sqlite,
                jdbc_url: format!(
                    "jdbc:sqlite:{}",
                    rt.home.root().join("sample.sqlite").display()
                ),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: Some("main".into()),
                init_sql: None,
                description: None,
                ssh: None,
            },
            "bench",
        )
        .unwrap();
    let columns = (1..width)
        .map(|i| format!(", c{i} TEXT"))
        .collect::<String>();
    let values = ", 'abcdefghijklmnop'".repeat(width - 1);
    let response = rt.tokio_rt.block_on(rt.services.engine.sql.execute_script(&SqlScriptRequest {
        connection_id: connection.id,
        script: format!("CREATE TABLE sample(id INTEGER PRIMARY KEY{columns});
            INSERT INTO sample WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<500)
            SELECT n{values} FROM seq;"),
        ..Default::default()
    })).unwrap();
    assert_eq!(response.executed_count, 2);
    assert!(response.results.iter().all(|r| r.error.is_none()));
    connection.id
}

// 观察工作台已创建的实体，无需在产品中增加访问器或计时逻辑。
fn watch<T: 'static>(cx: &App) -> impl Fn() -> Entity<T> + use<T> {
    let slot = Rc::new(RefCell::new(None));
    let sink = slot.clone();
    cx.observe_new::<T>(move |_, _, cx| *sink.borrow_mut() = Some(cx.entity()))
        .detach();
    move || slot.borrow().clone().expect("工作区实体尚未建立")
}

fn measure(
    cx: &mut AsyncWindowContext,
    name: &str,
    mut action: impl FnMut(usize, &mut Window, &mut App),
) {
    let mut samples = Vec::with_capacity(N);
    for i in 0..WARMUP + N {
        let start = Instant::now();
        // 两次独立的 update 让 GPUI 在绘制前处理输入引发的通知、订阅和延迟回调。
        cx.update(|w, cx| action(i, w, cx)).unwrap();
        let event = start.elapsed();
        cx.update(|w, cx| w.draw(cx).clear(cx)).unwrap();
        let total = start.elapsed();
        if i >= WARMUP {
            samples.push([event, total - event, total]);
        }
    }
    print!("{name}");
    for (col, label) in ["事件", "绘制", "合计"].iter().enumerate() {
        samples.sort_unstable_by_key(|s| s[col]);
        let ms = |i: usize| samples[i][col].as_secs_f64() * 1000.;
        print!(
            "  {label} P50/P95={:.3}/{:.3} ms",
            ms(N / 2),
            ms(N * 95 / 100)
        );
    }
    println!(
        "  超 16.67 ms={}/{}",
        samples
            .iter()
            .filter(|s| s[2].as_secs_f64() > 1. / 60.)
            .count(),
        N
    );
}

async fn settle(cx: &mut AsyncWindowContext) {
    cx.background_executor()
        .timer(Duration::from_millis(500))
        .await;
}

fn scroll<D: TableDelegate + 'static>(
    cx: &mut AsyncWindowContext,
    grid: Entity<TableState<D>>,
    rows: usize,
    cols: usize,
) {
    let visible = |cx: &mut AsyncWindowContext| {
        cx.update(|_, cx| {
            let g = grid.read(cx);
            assert_eq!(g.delegate().rows_count(cx), rows);
            assert_eq!(g.delegate().columns_count(cx), cols + 1);
            g.visible_range().rows().clone()
        })
        .unwrap()
    };
    let before = visible(cx);
    measure(cx, "滚动", |i, _, cx| {
        grid.update(cx, |g, cx| g.scroll_to_row(i + 1, cx));
    });
    let after = visible(cx);
    println!("可见行 {before:?} → {after:?}");
    assert!(!before.is_empty() && after.start > before.start && after.contains(&(N + WARMUP)));
}

async fn bench_editor(
    cx: &mut AsyncWindowContext,
    state: &Entity<AppState>,
    editor: Entity<SqlEditorView>,
    sql: String,
    count: usize,
) {
    cx.update(|w, cx| {
        let input = editor.read(cx).editor_state.clone();
        input.update(cx, |st, cx| {
            st.set_cursor_position(byte_offset_to_lsp_position(&sql, sql.len()), w, cx);
            st.focus(w, cx);
        });
    })
    .unwrap();
    settle(cx).await;
    let key = Keystroke::parse("1").unwrap();
    measure(cx, "输入", |_, w, cx| {
        assert!(w.dispatch_keystroke(key.clone(), cx))
    });
    cx.update(|_, cx| {
        let s = state.read(cx);
        assert_eq!(s.tabs.len(), count);
        assert_eq!(
            s.active_tab().unwrap().initial_sql.as_deref().unwrap(),
            (sql + &"1".repeat(N + WARMUP)).as_str()
        );
    })
    .unwrap();
    if count > 1 {
        measure(cx, "切换", |i, _, cx| {
            state.update(cx, |s, cx| {
                let index = if i % 2 == 0 { 0 } else { count - 1 };
                s.activate_tab_index(index, cx);
                assert_eq!(s.active_tab_id.as_ref(), Some(&s.tabs[index].id));
            })
        });
    }
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [mode, scale, count] = args.as_slice() else {
        panic!("用法：table/result 列数 1，或 sql 引用数 标签数")
    };
    let scale: usize = scale.parse().unwrap();
    let count: usize = count.parse().unwrap();
    let mode = mode.clone();
    assert!(matches!(mode.as_str(), "table" | "result" | "sql"));
    assert!(
        (1..=32).contains(&count) && scale <= 256 && (mode == "sql" || (scale >= 2 && count == 1))
    );
    let home = std::env::temp_dir().join(format!("zql-desktop-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&home).unwrap();
    // SAFETY: 仅在此独立示例的单线程入口设置环境，此时尚未启动 Tokio 和 GPUI。
    unsafe {
        std::env::set_var("ZQL_HOME", &home);
        std::env::set_var("ZQL_MASTER_KEY", uuid::Uuid::new_v4().to_string());
        std::env::set_var("ZQL_PORT", "0");
        std::env::set_var("ZQL_AUDIT_ALERT_ENABLED", "0");
        std::env::remove_var("ZQL_VISUAL_SCRIPT");
        std::env::remove_var("ZQL_OPEN_MGMT");
    }
    #[allow(deprecated)]
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("注册桌面端 TLS 提供者");
    let rt = DesktopRuntime::boot().unwrap();
    let id = seed(&rt, if mode == "sql" { 8 } else { scale });
    let executor = rt.tokio_rt.clone();
    let _guard = executor.enter();
    let shutdown = rt.shutdown_handle();
    let prefs = PreferencesStore::new(rt.home.preferences_path());
    let services = rt.services.clone();
    let pool = rt.tokio_rt.clone();
    gpui_kit::application()
        .with_assets(zql_ui_workbench::ZqlAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let client = std::sync::Arc::new(
                zql_client_local::LocalWorkbenchClient::with_handle(
                    services.clone(),
                    pool.handle().clone(),
                )
                .with_preferences_store(prefs.clone()),
            );
            let platform = std::sync::Arc::new(
                zql_client_local::DesktopPlatformBridge::new().with_preferences_store(prefs.clone()),
            );
            let (loaded_prefs, prefs_load_ok) = match prefs.load() {
                Ok(p) => (Some(p), true),
                Err(_) => (None, false),
            };
            let mut initial_state = AppState::new_with_prefs_status(
                client,
                platform,
                loaded_prefs,
                true,
                prefs_load_ok,
            );
            let initial_locale = initial_state.locale();
            zql_ui_shell::register_keybindings(cx);
            menus::register_menus(initial_locale, cx);
            zql_ui_shell::sync_gpui_theme(ThemeMode::Light, cx);
            let state = cx.new(|cx| {
                initial_state.attach_preferences_autosave(cx);
                initial_state
            });
            let editor = watch::<SqlEditorView>(cx);
            let table = watch::<TableState<EditableTableDelegate>>(cx);
            let results = watch::<TableState<SqlResultTableDelegate>>(cx);
            let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..gpui_kit::component::TitleBar::window_options()
            };
            let opening = gpui_kit::open_window(options, cx, move |window, cx| {
                let root = cx.new(|cx| {
                    zql_ui_workbench::WorkbenchRootView::new(
                        state.clone(),
                        std::sync::Arc::new(zql_ui_workbench::NoopHostHooks),
                        window,
                        cx,
                    )
                });
                window
                    .spawn(cx, async move |cx| {
                        settle(cx).await;
                        cx.update(|w, cx| {
                            println!("场景 {mode} {scale} {count}，窗口 {:?}", w.viewport_size());
                            assert_eq!(state.read(cx).tabs.len(), 1);
                            assert_eq!(state.read(cx).active_catalog().unwrap().loaded_count(), 1);
                        })
                        .unwrap();
                        if mode == "table" {
                            state.update(cx, |s, cx| {
                                s.open_or_activate_tab(
                                    DocumentTab {
                                        id: DocumentTabId::TableData {
                                            connection_id: id,
                                            schema: Some("main".into()),
                                            table: "sample".into(),
                                        },
                                        title: "sample".into(),
                                        connection_id: id,
                                        execution_schema: Some("main".into()),
                                        dirty: false,
                                        initial_sql: None,
                                    },
                                    cx,
                                )
                            });
                            settle(cx).await;
                            scroll(cx, table(), 100, scale);
                        } else {
                            let sql = if mode == "result" {
                                "SELECT * FROM sample".to_string()
                            } else {
                                "SELECT 1 FROM sample;\n".repeat(scale) + "SELECT 1"
                            };
                            cx.update(|w, cx| {
                                editor().update(cx, |ed, cx| ed.set_sql(sql.clone(), w, cx))
                            })
                            .unwrap();
                            for _ in 1..count {
                                state.update(cx, |s, cx| {
                                    s.open_new_sql_tab(
                                        id,
                                        Some("main".into()),
                                        None,
                                        Some(sql.clone()),
                                        cx,
                                    )
                                });
                            }
                            settle(cx).await;
                            if mode == "result" {
                                state.update(cx, |_, cx| {
                                    cx.emit(WorkbenchEvent::ExecuteCommand("sql.execute".into()))
                                });
                                settle(cx).await;
                                scroll(cx, results(), 500, scale);
                            }
                            bench_editor(cx, &state, editor(), sql, count).await;
                        }
                        shutdown.shutdown();
                        std::fs::remove_dir_all(home).unwrap();
                        cx.update(|_, cx| cx.quit()).unwrap();
                    })
                    .detach();
                root
            });
            cx.spawn(async move |_| {
                opening.await.expect("打开基准窗口");
            })
            .detach();
            cx.activate(true);
        });
}
