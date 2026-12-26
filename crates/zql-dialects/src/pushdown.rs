use crate::dialects::sqlserver_bare_order_by_offset;
use crate::traits::DatabaseDialect;
use std::collections::HashSet;
use zql_core::{
    DbType, FilterLogic, FilterOperator, ResultColumn, SortDirection, TableQuery, ZqlError,
    ZqlResult,
};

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

/// Server-side result pushdown matching ZQL's `SqlResultPushdown`:
/// wraps query into `SELECT * FROM (<sql>) zql_view WHERE ... ORDER BY ...`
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
                fallback_reason: Some(
                    crate::i18n::DialectMsg::PushdownNotPageableFallback
                        .text()
                        .into(),
                ),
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
                fallback_reason: Some(
                    crate::i18n::DialectMsg::PushdownCteUnsupportedFallback
                        .text()
                        .into(),
                ),
            };
        }
        let mut seen = HashSet::new();
        for col in columns {
            if !seen.insert(col.label.to_lowercase()) {
                return PushdownDecision {
                    can_pushdown: false,
                    fallback_reason: Some(crate::i18n::format_pushdown_duplicate_column(
                        &col.label,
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
        Self::escape_like_value_with(raw, '\\', false)
    }

    /// Return `(escape_char, sql_escape_clause)` appropriate for `db_type`:
    /// - MySQL / MariaDB / OceanBaseMySql: `('!', " ESCAPE '!'")` (safe under any `NO_BACKSLASH_ESCAPES` mode)
    /// - ClickHouse: `('\\', "")` (ClickHouse `LIKE` uses `\` natively and rejects `ESCAPE` clause)
    /// - Other SQL dialects (PG / MSSQL / SQLite / Oracle / DM / H2): `('\\', " ESCAPE '\\'")`
    pub fn like_escape_clause(db_type: DbType) -> (char, &'static str) {
        match db_type {
            DbType::ClickHouse => ('\\', ""),
            DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql => ('!', " ESCAPE '!'"),
            _ => ('\\', " ESCAPE '\\'"),
        }
    }

    /// Escape a `LIKE` literal value using the dialect's safe escape character.
    pub fn escape_like_value_for(db_type: DbType, raw: &str) -> String {
        let (esc, _) = Self::like_escape_clause(db_type);
        Self::escape_like_value_with(raw, esc, db_type == DbType::SqlServer)
    }

    fn escape_like_value_with(raw: &str, esc: char, escape_brackets: bool) -> String {
        let mut out = String::with_capacity(raw.len());
        for ch in raw.chars() {
            if ch == esc || ch == '%' || ch == '_' || (escape_brackets && ch == '[') {
                out.push(esc);
            }
            out.push(ch);
        }
        out
    }

    /// Wrap `base_sql` with `WHERE` (all 14 `FilterOperator`s) and `ORDER BY`, returning SQL + bound string parameters.
    /// Set `numbered_placeholders = true` for PostgreSQL (`$1, $2, ...`) or `false` for `?`.
    pub fn wrap(
        dialect: &dyn DatabaseDialect,
        base_sql: &str,
        query: &TableQuery,
        numbered_placeholders: bool,
    ) -> ZqlResult<PushdownSql> {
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
    ) -> ZqlResult<PushdownSql> {
        let db_type = dialect.db_type();
        let clean_base = crate::lex::prepare_appendable_sql(base_sql, db_type);
        let source = if db_type == DbType::SqlServer && !query.sorts.is_empty() {
            if let Some(order_pos) = sqlserver_bare_order_by_offset(&clean_base) {
                crate::lex::prepare_appendable_sql(&clean_base[..order_pos], db_type)
            } else {
                dialect.result_pushdown_source(&clean_base)
            }
        } else {
            dialect.result_pushdown_source(&clean_base)
        };
        let mut sql = format!("SELECT * FROM ({source}) zql_view");
        let mut bind_values: Vec<String> = Vec::new();
        let empty_is_null = db_type.is_oracle_family();
        let (_, like_escape_clause) = Self::like_escape_clause(db_type);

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
                        let pat = format!(
                            "%{}%",
                            Self::escape_like_value_for(db_type, &val.to_lowercase())
                        );
                        let p = next_placeholder(&mut bind_values, pat);
                        format!("{lower_expr} LIKE {p}{like_escape_clause}")
                    }
                    FilterOperator::NotContains => {
                        let pat = format!(
                            "%{}%",
                            Self::escape_like_value_for(db_type, &val.to_lowercase())
                        );
                        let p = next_placeholder(&mut bind_values, pat);
                        format!(
                            "({col_q} IS NULL OR {lower_expr} NOT LIKE {p}{like_escape_clause})"
                        )
                    }
                    FilterOperator::StartsWith => {
                        let pat = format!(
                            "{}%",
                            Self::escape_like_value_for(db_type, &val.to_lowercase())
                        );
                        let p = next_placeholder(&mut bind_values, pat);
                        format!("{lower_expr} LIKE {p}{like_escape_clause}")
                    }
                    FilterOperator::EndsWith => {
                        let pat = format!(
                            "%{}",
                            Self::escape_like_value_for(db_type, &val.to_lowercase())
                        );
                        let p = next_placeholder(&mut bind_values, pat);
                        format!("{lower_expr} LIKE {p}{like_escape_clause}")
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
                            ZqlError::bad_request(crate::i18n::format_pushdown_between_bounds(
                                &rule.column,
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
                            return Err(ZqlError::bad_request(
                                crate::i18n::format_pushdown_in_requires_value(&rule.column),
                            ));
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
    use zql_core::{DbType, TableFilterRule, TableSortRule};

    fn col(label: &str) -> ResultColumn {
        ResultColumn {
            key: label.into(),
            label: label.into(),
            type_name: None,
            nullable: true,
            source_table: None,
            source_column: None,
            editable: false,
            remarks: None,
        }
    }

    #[test]
    fn duplicate_columns_and_non_pageable_fall_back_to_local() {
        let pg = PostgreSqlDialect;
        zql_core::i18n::with_locale(zql_core::i18n::Locale::ZhCn, || {
            let dec = SqlResultPushdown::evaluate_pushdown(
                &pg,
                "SELECT a.id, b.id FROM a JOIN b ON a.id = b.id",
                true,
                &[col("id"), col("ID")],
            );
            assert!(!dec.can_pushdown);
            assert!(dec.fallback_reason.unwrap().contains("同名列"));
        });
        zql_core::i18n::with_locale(zql_core::i18n::Locale::ZhTw, || {
            let dec = SqlResultPushdown::evaluate_pushdown(
                &pg,
                "SELECT a.id, b.id FROM a JOIN b ON a.id = b.id",
                true,
                &[col("id"), col("ID")],
            );
            assert!(!dec.can_pushdown);
            assert!(dec.fallback_reason.unwrap().contains("同名欄位"));
        });
        zql_core::i18n::with_locale(zql_core::i18n::Locale::En, || {
            let dec = SqlResultPushdown::evaluate_pushdown(
                &pg,
                "SELECT a.id, b.id FROM a JOIN b ON a.id = b.id",
                true,
                &[col("id"), col("ID")],
            );
            assert!(!dec.can_pushdown);
            let reason = dec.fallback_reason.unwrap();
            assert!(reason.contains("duplicate column"));
            assert!(!zql_core::i18n::contains_cjk(&reason));
        });

        let dec2 = SqlResultPushdown::evaluate_pushdown(&pg, "SHOW TABLES", false, &[col("t")]);
        assert!(!dec2.can_pushdown);

        let mssql = crate::dialects::SqlServerDialect;
        let dec3 = SqlResultPushdown::evaluate_pushdown(
            &mssql,
            "WITH c AS (SELECT 1 AS a) SELECT * FROM c",
            true,
            &[col("a")],
        );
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

        let pushed =
            SqlResultPushdown::wrap(pg.as_ref(), "SELECT * FROM orders;", &query, true).unwrap();
        assert!(
            pushed
                .sql
                .starts_with("SELECT * FROM (SELECT * FROM orders) zql_view WHERE ")
        );
        assert!(
            pushed
                .sql
                .contains("LOWER(CAST(\"note\" AS TEXT)) LIKE $1 ESCAPE '\\'")
        );
        assert!(
            pushed
                .sql
                .contains("(\"remark\" IS NULL OR CAST(\"remark\" AS TEXT) = '')")
        );
        assert!(pushed.sql.contains("CAST(\"status\" AS TEXT) IN ($2, $3)"));
        assert!(
            pushed
                .sql
                .contains("CAST(\"amount\" AS TEXT) BETWEEN $4 AND $5")
        );
        assert!(pushed.sql.ends_with("ORDER BY \"id\" DESC"));
        assert_eq!(
            pushed.bind_values,
            vec!["%100\\%\\_ok%", "OPEN", "PAID", "10", "50"]
        );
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
            let pushed =
                SqlResultPushdown::wrap(d.as_ref(), "SELECT * FROM users", &query, false).unwrap();
            assert!(
                pushed.sql.contains("\"email\" IS NOT NULL"),
                "{db:?}: {}",
                pushed.sql
            );
            assert!(
                !pushed.sql.contains("<> ''"),
                "{db:?} must not emit <> '': {}",
                pushed.sql
            );
            assert!(
                pushed.sql.contains("\"remark\" IS NULL"),
                "{db:?}: {}",
                pushed.sql
            );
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
        assert!(
            pushed.sql.contains("BETWEEN $4 AND $5"),
            "got: {}",
            pushed.sql
        );
        assert_eq!(pushed.bind_values, vec!["PAID", "10", "90"]);
    }

    #[test]
    fn bug08_like_escape_clause_safe_across_all_six_major_dialects() {
        let reg = DialectRegistry::new();
        let make_query = || TableQuery {
            filter_logic: FilterLogic::And,
            filters: vec![
                TableFilterRule {
                    column: "note".into(),
                    operator: FilterOperator::Contains,
                    value: Some("a!b%c_d\\e".into()),
                    second_value: None,
                    values: vec![],
                },
                TableFilterRule {
                    column: "note".into(),
                    operator: FilterOperator::NotContains,
                    value: Some("100%".into()),
                    second_value: None,
                    values: vec![],
                },
                TableFilterRule {
                    column: "note".into(),
                    operator: FilterOperator::StartsWith,
                    value: Some("pre_".into()),
                    second_value: None,
                    values: vec![],
                },
                TableFilterRule {
                    column: "note".into(),
                    operator: FilterOperator::EndsWith,
                    value: Some("_end".into()),
                    second_value: None,
                    values: vec![],
                },
            ],
            sorts: vec![],
        };

        // MySQL & MariaDB: ESCAPE '!' so single backslash never eats closing quote
        for db in [DbType::MySql, DbType::MariaDb, DbType::OceanBaseMySql] {
            let d = reg.dialect_for(db, "");
            let pushed =
                SqlResultPushdown::wrap(d.as_ref(), "SELECT * FROM items", &make_query(), false)
                    .unwrap();
            assert!(
                !pushed.sql.contains("ESCAPE '\\'"),
                "{db:?} must not emit ESCAPE '\\': {}",
                pushed.sql
            );
            assert!(
                pushed.sql.contains("LIKE ? ESCAPE '!'"),
                "{db:?}: {}",
                pushed.sql
            );
            assert!(
                pushed.sql.contains("NOT LIKE ? ESCAPE '!'"),
                "{db:?}: {}",
                pushed.sql
            );
            assert_eq!(pushed.bind_values[0], "%a!!b!%c!_d\\e%");
            assert_eq!(pushed.bind_values[1], "%100!%%");
            assert_eq!(pushed.bind_values[2], "pre!_%");
            assert_eq!(pushed.bind_values[3], "%!_end");
        }

        // ClickHouse: no ESCAPE clause (ClickHouse LIKE rejects ESCAPE), native backslash escaping
        let ch = reg.dialect_for(DbType::ClickHouse, "");
        let ch_pushed =
            SqlResultPushdown::wrap(ch.as_ref(), "SELECT * FROM items", &make_query(), false)
                .unwrap();
        assert!(
            !ch_pushed.sql.contains("ESCAPE"),
            "ClickHouse must omit ESCAPE: {}",
            ch_pushed.sql
        );
        assert!(ch_pushed.sql.contains("LIKE ?"), "{}", ch_pushed.sql);
        assert!(ch_pushed.sql.contains("NOT LIKE ?"), "{}", ch_pushed.sql);
        assert_eq!(ch_pushed.bind_values[0], "%a!b\\%c\\_d\\\\e%");

        // PostgreSQL, SQL Server, SQLite: standard SQL ESCAPE '\'
        for (db, numbered) in [
            (DbType::PostgreSql, true),
            (DbType::SqlServer, false),
            (DbType::Sqlite, false),
        ] {
            let d = reg.dialect_for(db, "");
            let pushed =
                SqlResultPushdown::wrap(d.as_ref(), "SELECT * FROM items", &make_query(), numbered)
                    .unwrap();
            assert!(pushed.sql.contains("ESCAPE '\\'"), "{db:?}: {}", pushed.sql);
            assert_eq!(pushed.bind_values[0], "%a!b\\%c\\_d\\\\e%");
        }
    }

    #[test]
    fn bug27_sqlserver_derived_table_order_by_avoids_error_1033() {
        let reg = DialectRegistry::new();
        let mssql = reg.dialect_for(DbType::SqlServer, "");

        // 1. No outer sorts: appends OFFSET 0 ROWS so SQL Server derived table is valid
        let empty_q = TableQuery::default();
        let p1 = SqlResultPushdown::wrap(
            mssql.as_ref(),
            "SELECT id, name FROM dbo.orders ORDER BY id DESC;",
            &empty_q,
            false,
        )
        .unwrap();
        assert!(
            p1.sql.contains("ORDER BY id DESC\nOFFSET 0 ROWS) zql_view"),
            "got: {}",
            p1.sql
        );

        // 2. Explicit outer sort: strips bare inner ORDER BY cleanly
        let sorted_q = TableQuery {
            filter_logic: FilterLogic::And,
            filters: vec![],
            sorts: vec![TableSortRule {
                column: "name".into(),
                direction: SortDirection::Asc,
            }],
        };
        let p2 = SqlResultPushdown::wrap(
            mssql.as_ref(),
            "SELECT id, name FROM dbo.orders ORDER BY id DESC",
            &sorted_q,
            false,
        )
        .unwrap();
        assert_eq!(
            p2.sql,
            "SELECT * FROM (SELECT id, name FROM dbo.orders) zql_view ORDER BY [name] ASC"
        );

        // 3. Query with TOP 10 + ORDER BY must preserve inner TOP/ORDER BY (already valid in derived table)
        let p3 = SqlResultPushdown::wrap(
            mssql.as_ref(),
            "SELECT TOP 10 id, name FROM dbo.orders ORDER BY id DESC",
            &sorted_q,
            false,
        )
        .unwrap();
        assert!(
            p3.sql
                .contains("(SELECT TOP 10 id, name FROM dbo.orders ORDER BY id DESC) zql_view"),
            "got: {}",
            p3.sql
        );

        // 4. Query already having OFFSET ... FETCH must not duplicate OFFSET 0 ROWS
        let p4 = SqlResultPushdown::wrap(
            mssql.as_ref(),
            "SELECT id FROM dbo.orders ORDER BY id DESC OFFSET 0 ROWS FETCH NEXT 5 ROWS ONLY",
            &empty_q,
            false,
        )
        .unwrap();
        assert_eq!(p4.sql.matches("OFFSET").count(), 1, "got: {}", p4.sql);
    }

    #[test]
    fn r02_trailing_line_comments_do_not_swallow_pushdown_closing_paren_or_limit() {
        let reg = DialectRegistry::new();
        let empty_q = TableQuery::default();

        // PostgreSQL trailing `--` comment + semicolon before comment
        let pg = reg.dialect_for(DbType::PostgreSql, "");
        let pg_pushed = SqlResultPushdown::wrap(
            pg.as_ref(),
            "SELECT * FROM orders; -- trailing comment",
            &empty_q,
            true,
        )
        .unwrap();
        assert_eq!(
            pg_pushed.sql,
            "SELECT * FROM (SELECT * FROM orders -- trailing comment\n) zql_view"
        );
        let pg_paged = pg.page_query("SELECT * FROM orders -- trailing comment", 20, 0);
        assert_eq!(
            pg_paged,
            "SELECT * FROM orders -- trailing comment\nLIMIT 20 OFFSET 0"
        );

        // MySQL trailing `#` comment
        let mysql = reg.dialect_for(DbType::MySql, "");
        let my_pushed = SqlResultPushdown::wrap(
            mysql.as_ref(),
            "SELECT * FROM orders # hash comment",
            &empty_q,
            false,
        )
        .unwrap();
        assert_eq!(
            my_pushed.sql,
            "SELECT * FROM (SELECT * FROM orders # hash comment\n) zql_view"
        );
        let my_paged = mysql.page_query("SELECT * FROM orders # hash comment", 10, 5);
        assert_eq!(
            my_paged,
            "SELECT * FROM orders # hash comment\nLIMIT 10 OFFSET 5"
        );

        // `--` inside string literal must NOT be treated as a comment
        let str_pushed = SqlResultPushdown::wrap(
            pg.as_ref(),
            "SELECT '-- not a comment' AS note",
            &empty_q,
            true,
        )
        .unwrap();
        assert_eq!(
            str_pushed.sql,
            "SELECT * FROM (SELECT '-- not a comment' AS note) zql_view"
        );
    }
}
