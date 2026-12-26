//! 仅用合成数据测量 SQL 工作区的 CPU 耗时，不连接目标库。
//! cargo test --locked --release -p zql-ui-sql --test perf_sql -- --ignored --nocapture --test-threads=1

use gpui_kit::{AppContext as _, TestAppContext, base::Root, px, size, test::TestWindowExt as _};
use std::{hint::black_box, sync::Arc, time::Instant};
use zql_core::{
    CellRows, CellValue, ResultColumn, SortDirection, SqlResult,
    unknown_objects::{KnownSchemaObjects, find_unknown_objects},
};
use zql_dialects::DialectRegistry;
use zql_engine::EngineHub;
use zql_store::Store;
use zql_ui_shell::{AppState, CatalogObjectItem, SchemaCatalog, ThemeTokens};
use zql_ui_sql::{SqlResultTableDelegate, SqlWorkspaceView, byte_offset_to_lsp_position};

const WARMUP: usize = 5;
const SAMPLES: usize = 51;
const QUERY: &str = "SELECT 1 FROM sample;\n";
const CONTROL: &str = "SELECT 1234567890123;\n";

fn measure(name: &str, mut run: impl FnMut()) {
    for _ in 0..WARMUP {
        run();
    }
    let mut samples = [0.0; SAMPLES];
    for sample in &mut samples {
        let start = Instant::now();
        run();
        *sample = start.elapsed().as_secs_f64() * 1e6;
    }
    samples.sort_unstable_by(f64::total_cmp);
    println!(
        "{name}: p50={:.2} µs p95={:.2} µs",
        samples[SAMPLES / 2],
        samples[SAMPLES * 95 / 100]
    );
}

#[test]
#[ignore = "手动运行发行版性能基准"]
fn perf_sql_diagnostics() {
    let known = KnownSchemaObjects {
        has_more: false,
        loaded_keyword: String::new(),
        schema_name: "main".into(),
        names: vec!["sample".into()],
    };
    for count in [10, 50, 100, 200] {
        let script = QUERY.repeat(count) + "SELECT * FROM absent";
        measure(
            &format!("对象诊断，已知引用 {count} + 未知引用 1"),
            || {
                let marks = find_unknown_objects(black_box(&script), black_box(&known));
                assert_eq!(marks.len(), 1);
                assert_eq!(marks[0].name, "absent");
            },
        );
    }
}

fn result(rows: usize) -> SqlResult {
    SqlResult {
        columns: (0..8)
            .map(|col| ResultColumn {
                key: format!("c{col}"),
                label: format!("c{col}"),
                type_name: Some(if col == 0 { "INT" } else { "TEXT" }.into()),
                nullable: false,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            })
            .collect(),
        rows: (0..rows)
            .map(|row| {
                // 与两种行数互质，保证排序输入乱序且唯一。
                let rank = row * 3571 % rows;
                let mut cells = vec![CellValue::Int(row as i64)];
                cells
                    .extend((1..8).map(|col| CellValue::from_string(format!("r{rank:05}-c{col}"))));
                cells
            })
            .collect::<CellRows>(),
        row_locators: vec![None; rows],
        edit_pk_columns: Vec::new(),
        affected_rows: 0,
        elapsed_ms: 0,
        has_more: false,
        offset: 0,
        page_size: rows,
        pageable: false,
        editable: false,
        edit_schema: None,
        edit_table: None,
        warnings: vec![],
        compilation_errors: vec![],
        binary_cells: None,
    }
}

#[test]
#[ignore = "手动运行发行版性能基准"]
fn perf_sql_grid() {
    for rows in [500, 10_000] {
        let data = Arc::new(result(rows));
        let mut grid = SqlResultTableDelegate::empty(ThemeTokens::light());
        measure(&format!("结果委托加载 {rows}×8"), || {
            grid.load_shared(Arc::clone(black_box(&data)), ThemeTokens::light(), false);
            black_box(&grid);
        });
        assert_eq!(grid.visible_indices.len(), rows);
        grid.filter_text = "R00000-C7".into();
        measure(&format!("结果本地筛选 {rows}×8"), || {
            grid.rebuild_visible();
            black_box(&grid.visible_indices);
        });
        assert_eq!(grid.visible_indices, [0]);
        grid.filter_text.clear();
        grid.sort_col = Some((1, SortDirection::Asc));
        measure(&format!("结果本地文本排序 {rows}×8"), || {
            grid.rebuild_visible();
            black_box(&grid.visible_indices);
        });
        assert_eq!(grid.visible_indices.len(), rows);
        for (rank, &index) in grid.visible_indices.iter().enumerate() {
            assert_eq!(index * 3571 % rows, rank);
        }
    }
}

// 只挂载活动页，其余工作区持有相同脚本并订阅同一个 AppState。
// 单次采样包含一次数字键派发、就绪任务和一次显式测试帧，不含 GPU 呈现或会话落盘。
#[gpui_kit::test]
#[ignore = "手动运行发行版性能基准"]
fn perf_sql_keystroke(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(zql_ui_shell::register_keybindings);
    let engine = Arc::new(EngineHub::new(
        Arc::new(Store::open_in_memory("sql-perf-test").unwrap()),
        Arc::new(DialectRegistry::default()),
    ));
    assert_eq!(QUERY.len(), CONTROL.len());
    for (tabs, count, statement, rows) in [
        (1, 0, CONTROL, 0),
        (1, 100, CONTROL, 0),
        (1, 1_000, CONTROL, 0),
        (1, 50, QUERY, 0),
        (1, 100, QUERY, 0),
        (8, 100, QUERY, 0),
        (1, 0, CONTROL, 500),
        (1, 0, CONTROL, 10_000),
    ] {
        let refs = if statement == QUERY { count } else { 0 };
        let sql = statement.repeat(count) + "SELECT 1";
        let state = cx.new(|_| {
            let mut state = AppState::new(None);
            state.catalogs.insert(
                1,
                std::sync::Arc::new(SchemaCatalog {
                    active_schema: Some("main".into()),
                    schemas: vec!["main".into()],
                    tables: vec![CatalogObjectItem {
                        connection_id: 1,
                        schema: Some("main".into()),
                        name: "sample".into(),
                        object_type: "TABLE".into(),
                        kind: None,
                        comment: None,
                    }],
                    total_count: 1,
                    objects_loaded: true,
                    ..Default::default()
                }),
            );
            state
        });
        let mut views = Vec::new();
        let window = cx.open_window(size(px(1280.), px(800.)), |window, cx| {
            for _ in 0..tabs {
                let schema = Some("main".to_string());
                let id = state.update(cx, |state, cx| {
                    state.open_new_sql_tab(1, schema.clone(), None, Some(sql.clone()), cx)
                });
                views.push(cx.new(|cx| {
                    SqlWorkspaceView::new(
                        id,
                        1,
                        schema,
                        Some(sql.clone()),
                        engine.clone(),
                        state.clone(),
                        window,
                        cx,
                    )
                }));
            }
            Root::new(views.last().unwrap().clone(), window, cx)
        });
        let active = views.last().unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.activate_window();
            let workspace = active.read(cx);
            let input = workspace.editor.read(cx).editor_state.clone();
            let results = workspace.results.clone();
            if rows > 0 {
                results.update(cx, |r, cx| r.set_single_result(1, None, result(rows), cx));
            }
            input.update(cx, |input, cx| {
                input.set_cursor_position(byte_offset_to_lsp_position(&sql, sql.len()), window, cx);
            });
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();

        measure(
            &format!(
                "按键及测试帧，{tabs} 页，每页前置 {count} 句含 {refs} 个表引用，结果 {rows} 行"
            ),
            || {
                cx.simulate_keystrokes(window.into(), black_box("1"));
                cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
                    .unwrap();
                cx.run_until_parked();
            },
        );

        cx.update_window(window.into(), |_, window, cx| {
            let expected = sql + &"1".repeat(WARMUP + SAMPLES);
            let tab = state.read(cx).active_tab().unwrap();
            assert!(tab.dirty);
            assert_eq!(tab.initial_sql.as_deref(), Some(expected.as_str()));
            assert_eq!(active.read(cx).current_sql(cx), expected);
            if rows > 0 {
                assert!(window.find("table").bounds().size.height > px(0.));
                assert_eq!(
                    active
                        .read(cx)
                        .results
                        .read(cx)
                        .active_result()
                        .unwrap()
                        .rows
                        .len(),
                    rows
                );
            }
            window.remove_window();
        })
        .unwrap();
    }
}
