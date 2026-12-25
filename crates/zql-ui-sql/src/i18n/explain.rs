//! Trilingual messages and formatters for `explain`.

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum ExplainMsg {
        OpAllFullTable => ("ALL 全表", "ALL 全表", "ALL FULL"),
        OpIndexFullScan => ("INDEX 全扫", "INDEX 全掃", "INDEX FULL"),
        OpRefIndex => ("REF 索引", "REF 索引", "REF IDX"),
        OpRangeIndex => ("RANGE 索引", "RANGE 索引", "RANGE IDX"),
        EmptyTitle => ("暂无执行计划", "暫無執行計畫", "No Execution Plan"),
        EmptySubtitle => (
            "通过右上角「更多 ▾ → 查看执行计划 (EXPLAIN)」分析当前 SQL",
            "透過右上角「更多 ▾ → 檢視執行計畫 (EXPLAIN)」分析目前 SQL",
            "Click EXPLAIN in the toolbar to analyze the current SQL"
        ),
        SummaryBadge => ("EXPLAIN 执行计划", "EXPLAIN 執行計畫", "EXPLAIN Plan"),
        IndexPathFriendly => ("索引路径友好", "索引路徑良好", "Index-Friendly"),
        CostHeatHeader => ("开销热度", "成本熱度", "Cost Heat"),
    }
}

pub fn format_operator_steps(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("共 {count} 步算子"),
        Locale::ZhTw => format!("共 {count} 個運算子"),
        Locale::En => format!("{count} {}", en_plural(count, "operator", "operators")),
    }
}

pub fn format_full_table_scans(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("全表扫描 {count} 处"),
        Locale::ZhTw => format!("全表掃描 {count} 處"),
        Locale::En => format!("{count} full {}", en_plural(count, "scan", "scans")),
    }
}

pub fn format_peak_cost(max_metric: f64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("峰值开销 {max_metric:.1}"),
        Locale::ZhTw => format!("峰值成本 {max_metric:.1}"),
        Locale::En => format!("Peak {max_metric:.1}"),
    }
}

pub fn format_analysis_elapsed(elapsed_ms: u64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("分析耗时 {elapsed_ms} ms"),
        Locale::ZhTw => format!("分析耗時 {elapsed_ms} ms"),
        Locale::En => format!("Analyzed in {elapsed_ms} ms"),
    }
}
