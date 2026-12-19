use crate::traits::DatabaseDialect;
use mdd_core::{
    FilterLogic, FilterOperator, MddError, MddResult, ResultColumn, SortDirection, TableQuery,
};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushdownDecision {
    pub can_pushdown: bool,
    pub fallback_reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushdownSql {
    pub sql: String,
    pub bind_values: Vec<String>,
}

/// Server-side result pushdown matching MyDataDev's `SqlResultPushdown`:
/// wraps query into `SELECT * FROM (<sql>) mdd_view WHERE ... ORDER BY ...`
/// with parameterized filter values, dialect `cast_to_text`, unified `NULL`/`""` empty semantics,
/// and duplicate-column / non-pageable fallback checks.
pub struct SqlResultPushdown;

impl SqlResultPushdown {
    /// Determine whether sorting/filtering can be pushed down to the database server.
    pub fn evaluate_pushdown(
        dialect: &dyn DatabaseDialect,
        base_sql: &str,
        pageable: bool,
        columns: &[ResultColumn],
    ) -> PushdownDecision {
        if !pageable {
            return PushdownDecision {
                can_pushdown: false,
                fallback_reason: Some("当前结果不支持服务端翻页，筛选与排序仅作用于当前结果。".into()),
            };
        }
        let trimmed = base_sql.trim_start();
        if !dialect.supports_cte_result_pushdown()
            && trimmed.len() >= 4
            && trimmed.is_char_boundary(4)
            && trimmed[..4].eq_ignore_ascii_case("WITH")
        {
            return PushdownDecision {
                can_pushdown: false,
                fallback_reason: Some("当前数据库不支持把 CTE 包进分页子查询，已退回本地筛选与排序。".into()),
            };
        }
        let mut seen = HashSet::new();
        for col in columns {
            if !seen.insert(col.label.to_lowercase()) {
                return PushdownDecision {
                    can_pushdown: false,
                    fallback_reason: Some(format!(
                        "结果中存在同名列「{}」，筛选与排序已退回当前页本地处理。",
                        col.label
                    )),
                };
            }
        }
        PushdownDecision {
            can_pushdown: true,
            fallback_reason: None,
        }
    }

    /// Build `LOWER(cast_to_text(col))` expression shared by result grid pushdown and full-schema data search.
    pub fn text_expression(dialect: &dyn DatabaseDialect, quoted_col: &str) -> String {
        dialect.cast_to_text(quoted_col)
    }

    /// Build a `LIKE` pattern escaping `%`, `_`, and `\`.
    pub fn escape_like_value(raw: &str) -> String {
        raw.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    }

    /// Wrap `base_sql` with `WHERE` (all 14 `FilterOperator`s) and `ORDER BY`, returning SQL + bound string parameters.
    /// Set `numbered_placeholders = true` for PostgreSQL (`$1, $2, ...`) or `false` for `?`.
    pub fn wrap(
        dialect: &dyn DatabaseDialect,
        base_sql: &str,
        query: &TableQuery,
        numbered_placeholders: bool,
    ) -> MddResult<PushdownSql> {
        Self::wrap_with_offset(dialect, base_sql, query, numbered_placeholders, 0)
    }

    /// Like `wrap`, but starts numbered PostgreSQL placeholders at `param_offset + 1`
    /// so pushdown filters compose safely with `:params` already bound in `base_sql`.
    pub fn wrap_with_offset(
        dialect: &dyn DatabaseDialect,
        base_sql: &str,
        query: &TableQuery,
        numbered_placeholders: bool,
        param_offset: usize,
    ) -> MddResult<PushdownSql> {
        let source = dialect.result_pushdown_source(base_sql.trim().trim_end_matches(';'));
        let mut sql = format!("SELECT * FROM ({source}) mdd_view");
        let mut bind_values: Vec<String> = Vec::new();
        let empty_is_null = dialect.db_type().is_oracle_family();

        let next_placeholder = |binds: &mut Vec<String>, val: String| -> String {
            binds.push(val);
            if numbered_placeholders {
                format!("${}", param_offset + binds.len())
            } else {
                "?".into()
            }
        };

        if !query.filters.is_empty() {
            let mut clauses = Vec::with_capacity(query.filters.len());
            for rule in &query.filters {
                let col_q = dialect.quote_identifier(&rule.column);
                let text_expr = Self::text_expression(dialect, &col_q);
                let lower_expr = format!("LOWER({text_expr})");
                let val = rule.value.as_deref().unwrap_or("");

                let clause = match rule.operator {
                    FilterOperator::IsNull => {
                        if empty_is_null {
                            format!("{col_q} IS NULL")
                        } else {
                            // Unified empty semantics: NULL and empty string both match "为空"
                            format!("({col_q} IS NULL OR {text_expr} = '')")
                        }
                    }
                    FilterOperator::IsNotNull => {
                        if empty_is_null {
                            // On Oracle/OB-Oracle/DM, '' == NULL so `<> ''` evaluates to UNKNOWN
                            format!("{col_q} IS NOT NULL")
                        } else {
                            format!("({col_q} IS NOT NULL AND {text_expr} <> '')")
                        }
                    }
                    FilterOperator::Eq => {
                        let p = next_placeholder(&mut bind_values, val.to_string());
                        format!("{text_expr} = {p}")
                    }
                    FilterOperator::Ne => {
                        let p = next_placeholder(&mut bind_values, val.to_string());
                        format!("({col_q} IS NULL OR {text_expr} <> {p})")
                    }
                    FilterOperator::Contains => {
                        let pat = format!("%{}%", Self::escape_like_value(&val.to_lowercase()));
                        let p = next_placeholder(&mut bind_values, pat);
                        format!("{lower_expr} LIKE {p} ESCAPE '\\'")
                    }
                    FilterOperator::NotContains => {
                        let pat = format!("%{}%", Self::escape_like_value(&val.to_lowercase()));
                        let p = next_placeholder(&mut bind_values, pat);
                        format!("({col_q} IS NULL OR {lower_expr} NOT LIKE {p} ESCAPE '\\')")
                    }
                    FilterOperator::StartsWith => {
                        let pat = format!("{}%", Self::escape_like_value(&val.to_lowercase()));
                        let p = next_placeholder(&mut bind_values, pat);
                        format!("{lower_expr} LIKE {p} ESCAPE '\\'")
                    }
                    FilterOperator::EndsWith => {
                        let pat = format!("%{}", Self::escape_like_value(&val.to_lowercase()));
                        let p = next_placeholder(&mut bind_values, pat);
                        format!("{lower_expr} LIKE {p} ESCAPE '\\'")
                    }
                    FilterOperator::Gt => {
                        let p = next_placeholder(&mut bind_values, val.to_string());
                        format!("{text_expr} > {p}")
                    }
                    FilterOperator::Gte => {
                        let p = next_placeholder(&mut bind_values, val.to_string());
                        format!("{text_expr} >= {p}")
                    }
                    FilterOperator::Lt => {
                        let p = next_placeholder(&mut bind_values, val.to_string());
                        format!("{text_expr} < {p}")
                    }
                    FilterOperator::Lte => {
                        let p = next_placeholder(&mut bind_values, val.to_string());
                        format!("{text_expr} <= {p}")
                    }
                    FilterOperator::Between => {
                        let v2 = rule.second_value.as_deref().ok_or_else(|| {
                            MddError::bad_request(format!(
                                "列「{}」的 BETWEEN 筛选需要两个边界值。",
                                rule.column
                            ))
                        })?;
                        let p1 = next_placeholder(&mut bind_values, val.to_string());
                        let p2 = next_placeholder(&mut bind_values, v2.to_string());
                        format!("{text_expr} BETWEEN {p1} AND {p2}")
                    }
                    FilterOperator::In => {
                        let items: Vec<&str> = if !rule.values.is_empty() {
                            rule.values.iter().map(String::as_str).collect()
                        } else {
                            val.split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .collect()
                        };
                        if items.is_empty() {
                            return Err(MddError::bad_request(format!(
                                "列「{}」的 IN 筛选至少需要一个值。",
                                rule.column
                            )));
                        }
                        let mut ps = Vec::with_capacity(items.len());
                        for item in items {
                            ps.push(next_placeholder(&mut bind_values, item.to_string()));
                        }
                        format!("{text_expr} IN ({})", ps.join(", "))
                    }
                };
                clauses.push(clause);
            }
            let joiner = match query.filter_logic {
                FilterLogic::And => " AND ",
                FilterLogic::Or => " OR ",
            };
            sql.push_str(" WHERE ");
            sql.push_str(&clauses.join(joiner));
        }

        if !query.sorts.is_empty() {
            let parts: Vec<String> = query
                .sorts
                .iter()
                .map(|s| {
                    let dir = match s.direction {
                        SortDirection::Asc => "ASC",
                        SortDirection::Desc => "DESC",
                    };
                    format!("{} {dir}", dialect.quote_identifier(&s.column))
                })
                .collect();
            sql.push_str(" ORDER BY ");
            sql.push_str(&parts.join(", "));
        }

        Ok(PushdownSql { sql, bind_values })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialects::{DialectRegistry, PostgreSqlDialect};
    use mdd_core::{DbType, TableFilterRule, TableSortRule};

    fn col(label: &str) -> ResultColumn {
        ResultColumn {
            key: label.into(),
            label: label.into(),
            type_name: None,
            nullable: true,
            source_table: None,
            source_column: None,
            editable: false,
        }
    }

    #[test]
    fn duplicate_columns_and_non_pageable_fall_back_to_local() {
        let pg = PostgreSqlDialect;
        let dec = SqlResultPushdown::evaluate_pushdown(
            &pg,
            "SELECT a.id, b.id FROM a JOIN b ON a.id = b.id",
            true,
            &[col("id"), col("ID")],
        );
        assert!(!dec.can_pushdown);
        assert!(dec.fallback_reason.unwrap().contains("同名列"));

        let dec2 = SqlResultPushdown::evaluate_pushdown(&pg, "SHOW TABLES", false, &[col("t")]);
        assert!(!dec2.can_pushdown);

        let mssql = crate::dialects::SqlServerDialect;
        let dec3 = SqlResultPushdown::evaluate_pushdown(&mssql, "WITH c AS (SELECT 1 AS a) SELECT * FROM c", true, &[col("a")]);
        assert!(!dec3.can_pushdown);
    }

    #[test]
    fn wraps_all_filter_operators_with_bound_params_and_empty_semantics() {
        let reg = DialectRegistry::new();
        let pg = reg.dialect_for(DbType::PostgreSql, "");
        let query = TableQuery {
            filter_logic: FilterLogic::And,
            filters: vec![
                TableFilterRule {
                    column: "note".into(),
                    operator: FilterOperator::Contains,
                    value: Some("100%_ok".into()),
                    second_value: None,
                    values: vec![],
                },
                TableFilterRule {
                    column: "remark".into(),
                    operator: FilterOperator::IsNull,
                    value: None,
                    second_value: None,
                    values: vec![],
                },
                TableFilterRule {
                    column: "status".into(),
                    operator: FilterOperator::In,
                    value: None,
                    second_value: None,
                    values: vec!["OPEN".into(), "PAID".into()],
                },
                TableFilterRule {
                    column: "amount".into(),
                    operator: FilterOperator::Between,
                    value: Some("10".into()),
                    second_value: Some("50".into()),
                    values: vec![],
                },
            ],
            sorts: vec![TableSortRule {
                column: "id".into(),
                direction: SortDirection::Desc,
            }],
        };

        let pushed = SqlResultPushdown::wrap(pg.as_ref(), "SELECT * FROM orders;", &query, true).unwrap();
        assert!(pushed.sql.starts_with("SELECT * FROM (SELECT * FROM orders) mdd_view WHERE "));
        assert!(pushed.sql.contains("LOWER(CAST(\"note\" AS TEXT)) LIKE $1 ESCAPE '\\'"));
        assert!(pushed.sql.contains("(\"remark\" IS NULL OR CAST(\"remark\" AS TEXT) = '')"));
        assert!(pushed.sql.contains("CAST(\"status\" AS TEXT) IN ($2, $3)"));
        assert!(pushed.sql.contains("CAST(\"amount\" AS TEXT) BETWEEN $4 AND $5"));
        assert!(pushed.sql.ends_with("ORDER BY \"id\" DESC"));
        assert_eq!(pushed.bind_values, vec!["%100\\%\\_ok%", "OPEN", "PAID", "10", "50"]);
    }

    #[test]
    fn oracle_is_not_null_omits_empty_string_comparison_and_pg_offset_shifts_placeholders() {
        let reg = DialectRegistry::new();
        for db in [DbType::Oracle, DbType::OceanBaseOracle] {
            let d = reg.dialect_for(db, "");
            let query = TableQuery {
                filter_logic: FilterLogic::And,
                filters: vec![
                    TableFilterRule {
                        column: "email".into(),
                        operator: FilterOperator::IsNotNull,
                        value: None,
                        second_value: None,
                        values: vec![],
                    },
                    TableFilterRule {
                        column: "remark".into(),
                        operator: FilterOperator::IsNull,
                        value: None,
                        second_value: None,
                        values: vec![],
                    },
                ],
                sorts: vec![],
            };
            let pushed = SqlResultPushdown::wrap(d.as_ref(), "SELECT * FROM users", &query, false).unwrap();
            assert!(pushed.sql.contains("\"email\" IS NOT NULL"), "{db:?}: {}", pushed.sql);
            assert!(!pushed.sql.contains("<> ''"), "{db:?} must not emit <> '': {}", pushed.sql);
            assert!(pushed.sql.contains("\"remark\" IS NULL"), "{db:?}: {}", pushed.sql);
        }

        // PostgreSQL placeholder offset avoids colliding with base query $1..$2
        let pg = reg.dialect_for(DbType::PostgreSql, "");
        let query = TableQuery {
            filter_logic: FilterLogic::And,
            filters: vec![
                TableFilterRule {
                    column: "status".into(),
                    operator: FilterOperator::Eq,
                    value: Some("PAID".into()),
                    second_value: None,
                    values: vec![],
                },
                TableFilterRule {
                    column: "amount".into(),
                    operator: FilterOperator::Between,
                    value: Some("10".into()),
                    second_value: Some("90".into()),
                    values: vec![],
                },
            ],
            sorts: vec![],
        };
        let pushed = SqlResultPushdown::wrap_with_offset(
            pg.as_ref(),
            "SELECT * FROM orders WHERE tenant_id = $1 AND region = $2",
            &query,
            true,
            2,
        )
        .unwrap();
        assert!(pushed.sql.contains("= $3"), "got: {}", pushed.sql);
        assert!(pushed.sql.contains("BETWEEN $4 AND $5"), "got: {}", pushed.sql);
        assert_eq!(pushed.bind_values, vec!["PAID", "10", "90"]);
    }
}
