use crate::enums::ChartType;
use crate::models::{CellValue, ResultColumn};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Fixed 8-slot colorblind-safe palette (DO NOT REORDER — order is part of accessibility verification).
pub const CHART_PALETTE_LIGHT: [u32; 8] = [
    0x2a78d6, 0xeb6834, 0x1baf7a, 0xeda100, 0xe87ba4, 0x008300, 0x4a3aa7, 0xe34948,
];
pub const CHART_PALETTE_DARK: [u32; 8] = [
    0x3987e5, 0xd95926, 0x199e70, 0xc98500, 0xd55181, 0x008300, 0x9085e9, 0xe66767,
];

pub const MAX_SERIES: usize = 8;
pub const MAX_CATEGORIES: usize = 200;
pub const MAX_PIE_SLICES: usize = 6;
pub const SCALE_MISMATCH_RATIO: f64 = 20.0;
pub const ROW_NUMBER_CATEGORY: &str = "__row_number__";
const SAMPLE_ROWS: usize = 50;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChartConfig {
    pub chart_type: ChartType,
    pub category_key: String,
    pub value_keys: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChartSeries {
    pub key: String,
    pub label: String,
    /// Color slot pinned to column index so hiding one series never shifts other series' colors.
    pub slot: usize,
    pub values: Vec<Option<f64>>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChartModel {
    pub chart_type: ChartType,
    pub categories: Vec<String>,
    pub series: Vec<ChartSeries>,
    pub min: f64,
    pub max: f64,
    pub dropped_rows: usize,
    pub notices: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChartableColumns {
    pub category_columns: Vec<ResultColumn>,
    pub value_columns: Vec<ResultColumn>,
}

pub fn to_chart_number(value: &CellValue) -> Option<f64> {
    match value {
        CellValue::Null | CellValue::Bool(_) => None,
        CellValue::Int(n) => Some(*n as f64),
        CellValue::Float(f) if f.is_finite() => Some(*f),
        CellValue::Float(_) => None,
        CellValue::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            trimmed.parse::<f64>().ok().filter(|n| n.is_finite())
        }
    }
}

fn is_numeric_type_name(type_name: &str) -> bool {
    let lower = type_name.to_ascii_lowercase();
    let base = lower.split('(').next().unwrap_or(&lower);
    base.split_whitespace().any(|tok| {
        matches!(
            tok,
            "tinyint"
                | "smallint"
                | "mediumint"
                | "int"
                | "integer"
                | "bigint"
                | "int2"
                | "int4"
                | "int8"
                | "decimal"
                | "numeric"
                | "number"
                | "real"
                | "float"
                | "float4"
                | "float8"
                | "double"
                | "serial"
                | "bigserial"
                | "money"
        )
    })
}

pub fn is_value_column(column: &ResultColumn, rows: &[Vec<CellValue>], col_idx: usize) -> bool {
    if let Some(tn) = column.type_name.as_deref() {
        if is_numeric_type_name(tn) {
            return true;
        }
    }
    let mut seen = 0usize;
    for row in rows.iter().take(SAMPLE_ROWS) {
        let Some(val) = row.get(col_idx) else {
            continue;
        };
        if matches!(val, CellValue::Null) {
            continue;
        }
        if let CellValue::String(s) = val {
            if s.trim().is_empty() {
                continue;
            }
        }
        if to_chart_number(val).is_none() {
            return false;
        }
        seen += 1;
    }
    seen > 0
}

pub fn chartable_columns(columns: &[ResultColumn], rows: &[Vec<CellValue>]) -> ChartableColumns {
    let value_columns: Vec<ResultColumn> = columns
        .iter()
        .enumerate()
        .filter(|(i, c)| is_value_column(c, rows, *i))
        .map(|(_, c)| c.clone())
        .collect();
    let value_keys: HashSet<&str> = value_columns.iter().map(|c| c.key.as_str()).collect();
    let mut category_columns: Vec<ResultColumn> = columns
        .iter()
        .filter(|c| !value_keys.contains(c.key.as_str()))
        .cloned()
        .collect();
    // Numeric columns can also serve as category axis when needed (e.g. year/id)
    for col in columns {
        if value_keys.contains(col.key.as_str()) {
            category_columns.push(col.clone());
        }
    }
    ChartableColumns {
        category_columns,
        value_columns,
    }
}

pub fn suggest_chart_config(columns: &[ResultColumn], rows: &[Vec<CellValue>]) -> Option<ChartConfig> {
    let opts = chartable_columns(columns, rows);
    let first_val = opts.value_columns.first()?;
    let value_keys: HashSet<&str> = opts.value_columns.iter().map(|c| c.key.as_str()).collect();
    let category_key = columns
        .iter()
        .find(|c| !value_keys.contains(c.key.as_str()))
        .map(|c| c.key.clone())
        .unwrap_or_else(|| ROW_NUMBER_CATEGORY.to_string());
    Some(ChartConfig {
        chart_type: ChartType::Bar,
        category_key,
        value_keys: vec![first_val.key.clone()],
    })
}

pub fn build_chart_model(
    columns: &[ResultColumn],
    rows: &[Vec<CellValue>],
    config: &ChartConfig,
) -> Option<ChartModel> {
    if rows.is_empty() || config.value_keys.is_empty() {
        return None;
    }

    let mut notices = Vec::new();
    let dropped_rows = rows.len().saturating_sub(MAX_CATEGORIES);
    let visible_rows = &rows[..rows.len().min(MAX_CATEGORIES)];
    if dropped_rows > 0 {
        notices.push(format!(
            "当前仅绘制前 {MAX_CATEGORIES} 行（已省略其余 {dropped_rows} 行）。"
        ));
    }

    let category_idx = if config.category_key == ROW_NUMBER_CATEGORY {
        None
    } else {
        columns.iter().position(|c| c.key == config.category_key)
    };

    let raw_categories: Vec<String> = visible_rows
        .iter()
        .enumerate()
        .map(|(i, row)| match category_idx {
            Some(ci) => match row.get(ci) {
                Some(CellValue::Null) | None => "(NULL)".into(),
                Some(v) => v.as_display_string(),
            },
            None => format!("#{}", i + 1),
        })
        .collect();

    let mut selected_keys: Vec<&str> = config.value_keys.iter().map(|s| s.as_str()).collect();
    if config.chart_type == ChartType::Pie && selected_keys.len() > 1 {
        selected_keys.truncate(1);
    }
    if selected_keys.len() > MAX_SERIES {
        selected_keys.truncate(MAX_SERIES);
        notices.push(format!("最多同时绘制 {MAX_SERIES} 条序列。"));
    }

    let mut series = Vec::new();
    for key in selected_keys {
        let Some((col_idx, col)) = columns.iter().enumerate().find(|(_, c)| c.key == key) else {
            continue;
        };
        let values: Vec<Option<f64>> = visible_rows
            .iter()
            .map(|r| r.get(col_idx).and_then(to_chart_number))
            .collect();
        series.push(ChartSeries {
            key: col.key.clone(),
            label: col.label.clone(),
            slot: col_idx % MAX_SERIES,
            values,
        });
    }
    if series.is_empty() {
        return None;
    }

    if config.chart_type == ChartType::Pie {
        return Some(build_pie_model(raw_categories, series.remove(0), dropped_rows, notices));
    }

    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut series_max_abs: Vec<f64> = Vec::new();

    for s in &series {
        let mut smax = 0.0_f64;
        for v in s.values.iter().flatten() {
            if *v < min {
                min = *v;
            }
            if *v > max {
                max = *v;
            }
            smax = smax.max(v.abs());
        }
        if smax > 0.0 {
            series_max_abs.push(smax);
        }
    }

    if !min.is_finite() || !max.is_finite() {
        min = 0.0;
        max = 0.0;
    }
    if config.chart_type == ChartType::Bar {
        min = min.min(0.0);
        max = max.max(0.0);
    }

    if series_max_abs.len() >= 2 {
        let largest = series_max_abs.iter().cloned().fold(0.0_f64, f64::max);
        let smallest = series_max_abs.iter().cloned().fold(f64::INFINITY, f64::min);
        if smallest > 0.0 && largest / smallest >= SCALE_MISMATCH_RATIO {
            notices.push(
                "所选序列量级差异超过 20 倍，建议拆开单独查看（本工具不叠加双 Y 轴以免误导比例）。"
                    .into(),
            );
        }
    }

    Some(ChartModel {
        chart_type: config.chart_type,
        categories: raw_categories,
        series,
        min,
        max,
        dropped_rows,
        notices,
    })
}

fn build_pie_model(
    categories: Vec<String>,
    series: ChartSeries,
    dropped_rows: usize,
    mut notices: Vec<String>,
) -> ChartModel {
    let mut pairs: Vec<(String, f64)> = Vec::new();
    let mut skipped_negative = false;
    for (cat, val) in categories.into_iter().zip(series.values.into_iter()) {
        if let Some(v) = val {
            if v < 0.0 {
                skipped_negative = true;
            } else if v > 0.0 {
                pairs.push((cat, v));
            }
        }
    }
    if skipped_negative {
        notices.push("饼图已忽略负值数据点。".into());
    }
    pairs.sort_by(|a, b| b.1.total_cmp(&a.1));

    let mut final_cats = Vec::new();
    let mut final_vals = Vec::new();
    if pairs.len() > MAX_PIE_SLICES {
        let keep = MAX_PIE_SLICES - 1;
        for (c, v) in pairs.iter().take(keep) {
            final_cats.push(c.clone());
            final_vals.push(Some(*v));
        }
        let other_sum: f64 = pairs.iter().skip(keep).map(|(_, v)| *v).sum();
        final_cats.push("其他".into());
        final_vals.push(Some(other_sum));
    } else {
        for (c, v) in pairs {
            final_cats.push(c);
            final_vals.push(Some(v));
        }
    }

    let max = final_vals
        .iter()
        .flatten()
        .cloned()
        .fold(0.0_f64, f64::max);

    ChartModel {
        chart_type: ChartType::Pie,
        categories: final_cats,
        series: vec![ChartSeries {
            values: final_vals,
            ..series
        }],
        min: 0.0,
        max,
        dropped_rows,
        notices,
    }
}

pub fn nice_ticks(min: f64, max: f64, target_ticks: usize) -> Vec<f64> {
    let target = target_ticks.max(2) as f64;
    if !min.is_finite() || !max.is_finite() || (max - min).abs() < f64::EPSILON {
        return vec![min];
    }
    let range = max - min;
    let rough_step = range / (target - 1.0);
    let mag = 10.0_f64.powf(rough_step.log10().floor());
    let norm = rough_step / mag;
    let step = if norm <= 1.5 {
        1.0 * mag
    } else if norm <= 3.0 {
        2.0 * mag
    } else if norm <= 7.0 {
        5.0 * mag
    } else {
        10.0 * mag
    };
    let start = (min / step).floor() * step;
    let end = (max / step).ceil() * step;
    let mut ticks = Vec::new();
    let mut v = start;
    while v <= end + step * 0.5 && ticks.len() < 32 {
        ticks.push(if v.abs() < step * 1e-9 { 0.0 } else { v });
        v += step;
    }
    ticks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(key: &str, type_name: Option<&str>) -> ResultColumn {
        ResultColumn {
            key: key.into(),
            label: key.into(),
            type_name: type_name.map(Into::into),
            nullable: true,
            source_table: None,
            source_column: None,
            editable: false,
        }
    }

    #[test]
    fn scale_mismatch_and_slot_stability() {
        let cols = vec![
            col("day", Some("VARCHAR")),
            col("orders", Some("INT")),
            col("revenue", Some("DECIMAL")),
        ];
        let rows = vec![
            vec![CellValue::String("Mon".into()), CellValue::Int(10), CellValue::Float(5000.0)],
            vec![CellValue::String("Tue".into()), CellValue::Int(12), CellValue::Float(6200.0)],
        ];
        let cfg = ChartConfig {
            chart_type: ChartType::Line,
            category_key: "day".into(),
            value_keys: vec!["orders".into(), "revenue".into()],
        };
        let model = build_chart_model(&cols, &rows, &cfg).unwrap();
        assert_eq!(model.series[0].slot, 1);
        assert_eq!(model.series[1].slot, 2);
        assert!(model.notices.iter().any(|n| n.contains("20 倍")));
    }

    #[test]
    fn pie_groups_excess_slices_into_other() {
        let cols = vec![col("cat", Some("VARCHAR")), col("v", Some("INT"))];
        let rows: Vec<Vec<CellValue>> = (1..=8)
            .map(|i| vec![CellValue::String(format!("c{i}")), CellValue::Int(i * 10)])
            .collect();
        let cfg = ChartConfig {
            chart_type: ChartType::Pie,
            category_key: "cat".into(),
            value_keys: vec!["v".into()],
        };
        let model = build_chart_model(&cols, &rows, &cfg).unwrap();
        assert_eq!(model.categories.len(), MAX_PIE_SLICES);
        assert_eq!(model.categories.last().unwrap(), "其他");
    }
}
