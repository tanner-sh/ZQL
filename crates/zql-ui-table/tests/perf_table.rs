//! 仅测内存中的表格模型，不含数据库请求、GPUI 布局和绘制。
//! cargo test --locked --release -p zql-ui-table --test perf_table -- --ignored --nocapture --test-threads=1

use std::hint::black_box;
use zql_core::{CellRows, CellValue, ColumnInfo};
use zql_ui_table::StagedEditStore;
use zql_ui_table::zql_client::time::Instant;

fn measure<S, T>(label: &str, prepare: impl Fn() -> S, run: impl Fn(&mut S) -> T) {
    // 每轮从相同状态开始。准备样本、释放结果和销毁模型不计时。
    let sample = || {
        let mut state = prepare();
        let start = Instant::now();
        let _output = black_box(run(black_box(&mut state)));
        start.elapsed()
    };
    for _ in 0..5 {
        sample();
    }
    let mut samples = (0..51).map(|_| sample()).collect::<Vec<_>>();
    samples.sort_unstable();
    println!(
        "{label}  n={}  p50={:.2} µs  p95={:.2} µs",
        samples.len(),
        samples[samples.len() / 2].as_secs_f64() * 1e6,
        samples[samples.len() * 95 / 100].as_secs_f64() * 1e6
    );
}

fn table(rows: usize, cols: usize, last_bytes: usize) -> StagedEditStore {
    let mut store = StagedEditStore::default();
    store.editable = true;
    store.columns = (0..cols)
        .map(|i| ColumnInfo {
            name: format!("col_{i}"),
            type_name: "TEXT".into(),
            column_size: None,
            decimal_digits: None,
            nullable: true,
            default_value: None,
            primary_key: false,
            auto_increment: false,
            remarks: None,
            extra: None,
            generated_expression: None,
        })
        .collect();
    let mut row = vec![CellValue::from_string("x".repeat(16)); cols];
    row[cols - 1] = CellValue::from_string("y".repeat(last_bytes));
    store.rows = CellRows::from(vec![row; rows]);
    store
}

#[test]
#[ignore = "手动运行发行版表格性能基准"]
fn perf_table_viewport() {
    for (rows, cols, bytes) in [
        (100, 8, 16),
        (500, 8, 16),
        (500, 64, 16),
        (500, 256, 16),
        (500, 64, 32768),
    ] {
        let store = table(rows, cols, bytes);
        let label = format!("{rows} 行 × {cols} 列，末列 {bytes} B");
        assert_eq!(store.row_values(23).len(), cols);
        measure(
            &format!("{label}，只读取 24 × 8 格"),
            || &store,
            |s| {
                (0..192)
                    .map(|i| s.cell_value(i / 8, i % 8))
                    .collect::<Vec<_>>()
            },
        );
        // 保留优化前逐格构造菜单时的复制开销作为对照，现行渲染路径不再执行这些复制。
        // 固定 192 个数据格，保留这些副本到采样结束，并不测量菜单打开后的 SQL 格式化。
        measure(
            &format!("{label}，旧实现对照：24 × 8 格逐格复制整行和列定义"),
            || &store,
            |s| {
                (0..192)
                    .map(|i| (s.row_values(i / 8), s.columns.clone()))
                    .collect::<Vec<_>>()
            },
        );
    }
}

#[test]
#[ignore = "手动运行发行版表格性能基准"]
fn perf_table_staging() {
    for count in [0, 500, 5000] {
        let mut store = table(100, 8, 16);
        let row = store
            .columns
            .iter()
            .map(|c| (c.name.clone(), CellValue::from_string("x".repeat(16))))
            .collect();
        assert_eq!(store.stage_import_rows(vec![row; count]), count);
        let label = format!("暂存 {count} 行 × 8 列");
        let edit = |s: &mut StagedEditStore| {
            // 无论插入行多少，均修改原页首行首格。
            assert!(s.set_cell(count, 0, CellValue::String("edited".into())));
        };
        measure(&format!("{label}，单格修改"), || store.clone(), edit);
        measure(
            &format!("{label}，撤销单格修改"),
            || {
                let mut s = store.clone();
                edit(&mut s);
                s
            },
            |s| assert!(s.undo()),
        );
        if count > 0 {
            for i in 0..count {
                store.toggle_select_row(i);
            }
            measure(
                &format!("{label}，批量修改全部插入行的一列"),
                || store.clone(),
                |s| assert_eq!(s.batch_update_column("col_0", CellValue::Null), count),
            );
        }
    }
}
