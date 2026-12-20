use crate::diff::is_binary_or_lob;
use zql_core::{CellValue, DbType, ExecutionGuard, ZqlError, ZqlResult};
use zql_dialects::{DialectRegistry, SqlResultPushdown};
use zql_engine::{uses_postgres_wire_protocol, EngineHub};
use zql_store::{NewAuditEvent, Store};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub const DEFAULT_SEARCH_MAX_TABLES: usize = 100;
pub const DEFAULT_SEARCH_ROWS_PER_TABLE: usize = 20;
pub const DEFAULT_SEARCH_TIME_BUDGET_SECS: u64 = 30;
pub const MAX_SEARCH_KEYWORD_CHARS: usize = 256;
pub const DEFAULT_SEARCH_MAX_HIT_TABLES: usize = 50;
pub const MAX_SEARCH_SAMPLE_VALUE_CHARS: usize = 200;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataSearchRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub keyword: String,
    pub max_tables: Option<usize>,
    #[serde(alias = "rowsPerTable")]
    pub max_rows_per_table: Option<usize>,
    #[serde(alias = "budgetSeconds")]
    pub time_budget_secs: Option<u64>,
    pub production_confirmation: Option<String>,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataSearchTableHit {
    pub table_name: String,
    pub matched_columns: Vec<String>,
    pub sample_rows: Vec<Vec<CellValue>>,
    pub columns: Vec<String>,
    pub truncated_rows: bool,
    /// Ready-to-run SELECT statement users can open directly in SQL Workbench.
    pub drill_down_sql: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataSearchResponse {
    pub keyword: String,
    pub scanned_tables: usize,
    pub total_tables: usize,
    /// `false` whenever any of the 3 hard limits (table cap, row sample cap, time budget) was reached.
    pub complete: bool,
    pub stop_reason: Option<String>,
    pub warnings: Vec<String>,
    pub hits: Vec<DataSearchTableHit>,
    pub elapsed_ms: u64,
}

/// Full-schema value search across base tables (skipping views and binary/LOB columns),
/// sharing `SqlResultPushdown` text/LIKE semantics and strictly reporting incomplete scans.
pub struct DataSearchService {
    store: Arc<Store>,
    engine: Arc<EngineHub>,
    dialects: Arc<DialectRegistry>,
}

impl DataSearchService {
    pub fn new(
        store: Arc<Store>,
        engine: Arc<EngineHub>,
        dialects: Arc<DialectRegistry>,
    ) -> Self {
        Self {
            store,
            engine,
            dialects,
        }
    }

    pub async fn search(&self, req: &DataSearchRequest) -> ZqlResult<DataSearchResponse> {
        self.search_mode(req, false).await
    }

    pub async fn search_mode(&self, req: &DataSearchRequest, exact: bool) -> ZqlResult<DataSearchResponse> {
        let needle = req.keyword.trim();
        if needle.is_empty() {
            return Err(ZqlError::bad_request("检索关键字不能为空。"));
        }
        if needle.chars().count() > MAX_SEARCH_KEYWORD_CHARS {
            return Err(ZqlError::bad_request(format!(
                "检索关键字长度不能超过 {MAX_SEARCH_KEYWORD_CHARS} 个字符。"
            )));
        }
        let profile = self.store.get_connection(req.connection_id)?;
        // Full-schema search scans many tables; require production confirmation!
        ExecutionGuard::check_production(&profile, req.production_confirmation.as_deref())?;

        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let objects = self
            .engine
            .metadata
            .list_all_objects(profile.id, req.schema_name.as_deref())
            .await?;
        // Only scan base tables (views mirror underlying tables and would duplicate hits)
        let base_tables: Vec<_> = objects
            .into_iter()
            .filter(|o| o.object_type.eq_ignore_ascii_case("TABLE"))
            .collect();

        let total_tables = base_tables.len();
        let max_tables = req.max_tables.unwrap_or(DEFAULT_SEARCH_MAX_TABLES).clamp(1, 500);
        let max_rows = req
            .max_rows_per_table
            .unwrap_or(DEFAULT_SEARCH_ROWS_PER_TABLE)
            .clamp(1, 200);
        let budget = Duration::from_secs(
            req.time_budget_secs
                .unwrap_or(DEFAULT_SEARCH_TIME_BUDGET_SECS)
                .clamp(1, 300),
        );

        let started = Instant::now();
        let mut scanned_tables = 0usize;
        let mut failed_tables = 0usize;
        let mut complete = true;
        let mut stop_reason: Option<String> = None;
        let mut warnings = Vec::new();
        let mut hits = Vec::new();

        let (like_pat, escape_clause) =
            build_search_like_pattern_mode(profile.db_type, &needle.to_lowercase(), exact);
        let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
        let pooled = self.engine.pools.borrow(profile.id).await?;

        for table in base_tables {
            if hits.len() >= DEFAULT_SEARCH_MAX_HIT_TABLES {
                complete = false;
                stop_reason = Some(format!(
                    "命中表数已达到上限（{DEFAULT_SEARCH_MAX_HIT_TABLES} 张），其余表未继续扫描，结果不完整。"
                ));
                break;
            }
            if scanned_tables >= max_tables {
                complete = false;
                stop_reason = Some(format!(
                    "已达到单次检索表数上限（{max_tables}/{total_tables} 张表），结果不完整。"
                ));
                break;
            }
            if started.elapsed() >= budget {
                complete = false;
                stop_reason = Some(format!(
                    "已达到总时间预算（{} 秒），已扫描 {scanned_tables}/{total_tables} 张表，结果不完整。",
                    budget.as_secs()
                ));
                break;
            }

            let detail = match self
                .engine
                .metadata
                .object_detail(
                    profile.id,
                    table.schema_name.as_deref().or(req.schema_name.as_deref()),
                    &table.name,
                )
                .await
            {
                Ok(d) => d,
                Err(e) => {
                    failed_tables += 1;
                    complete = false;
                    warnings.push(format!("跳过表「{}」：{}", table.name, e.message));
                    continue;
                }
            };

            let mut searchable_cols = Vec::new();
            for col in &detail.columns {
                if is_binary_or_lob(&col.type_name) {
                    warnings.push(format!("跳过二进制/大对象列 {}.{}", table.name, col.name));
                } else {
                    searchable_cols.push(col.name.clone());
                }
            }
            if searchable_cols.is_empty() {
                scanned_tables += 1;
                continue;
            }

            let qualified = dialect.qualified_name(req.schema_name.as_deref(), &table.name);
            let mut predicates = Vec::with_capacity(searchable_cols.len());
            let mut drill_predicates = Vec::with_capacity(searchable_cols.len());
            let mut binds = Vec::with_capacity(searchable_cols.len());
            let literal_pat = if profile.db_type == DbType::ClickHouse {
                format!(
                    "'{}'",
                    like_pat.replace('\\', "\\\\").replace('\'', "\\'")
                )
            } else {
                dialect.script_literal(&CellValue::String(like_pat.clone()))
            };

            for col in &searchable_cols {
                let qcol = dialect.quote_identifier(col);
                let text_expr = SqlResultPushdown::text_expression(dialect.as_ref(), &qcol);
                binds.push(CellValue::String(like_pat.clone()));
                let p = if numbered { format!("${}", binds.len()) } else { "?".into() };
                predicates.push(format!("LOWER({text_expr}) LIKE {p}{escape_clause}"));
                drill_predicates.push(format!(
                    "LOWER({text_expr}) LIKE {literal_pat}{escape_clause}"
                ));
            }

            let projection = searchable_cols
                .iter()
                .map(|c| dialect.quote_identifier(c))
                .collect::<Vec<_>>()
                .join(", ");
            let base_select = format!(
                "SELECT {projection} FROM {qualified} WHERE {}",
                predicates.join(" OR ")
            );
            let paged = dialect.page_query(&base_select, max_rows + 1, 0);
            let remaining_secs = budget.saturating_sub(started.elapsed()).as_secs().max(1);

            match pooled
                .session()
                .execute_query(&paged, &binds, max_rows + 1, remaining_secs, CancellationToken::new())
                .await
            {
                Ok(mut raw) => {
                    scanned_tables += 1;
                    if !raw.rows.is_empty() {
                        let truncated = raw.rows.len() > max_rows;
                        if truncated {
                            complete = false;
                            if stop_reason.is_none() {
                                stop_reason = Some(format!(
                                    "部分命中表超过每表取样行数上限（{max_rows} 行），请点开查询查看完整结果。"
                                ));
                            }
                            raw.rows.truncate(max_rows);
                        }
                        let needle_lower = needle.to_lowercase();
                        let mut matched_cols = Vec::new();
                        for (ci, col) in raw.columns.iter().enumerate() {
                            if raw.rows.iter().any(|r| {
                                r.get(ci)
                                    .map(|v| {
                                        let value = v.as_display_string().to_lowercase();
                                        if exact { value == needle_lower } else { value.contains(&needle_lower) }
                                    })
                                    .unwrap_or(false)
                            }) {
                                matched_cols.push(col.label.clone());
                            }
                        }
                        for row in &mut raw.rows {
                            for cell in row.iter_mut() {
                                truncate_sample_cell(cell, MAX_SEARCH_SAMPLE_VALUE_CHARS);
                            }
                        }
                        let drill_down_sql = format!(
                            "SELECT {projection} FROM {qualified} WHERE {}",
                            drill_predicates.join(" OR ")
                        );
                        hits.push(DataSearchTableHit {
                            table_name: table.name,
                            matched_columns: matched_cols,
                            columns: raw.columns.into_iter().map(|c| c.label).collect(),
                            sample_rows: raw.rows,
                            truncated_rows: truncated,
                            drill_down_sql,
                        });
                    }
                }
                Err(e) => {
                    failed_tables += 1;
                    complete = false;
                    warnings.push(format!("检索表「{}」失败：{}", table.name, e.message));
                }
            }
        }

        if failed_tables > 0 && stop_reason.is_none() {
            stop_reason = Some(format!(
                "有 {failed_tables}/{total_tables} 张表因元数据或查询错误被跳过，结果不完整。"
            ));
        }

        let actor = req.actor.as_deref().unwrap_or("desktop");
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "DATA_SEARCH".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{}", profile.id)),
            detail: Some(format!(
                "scanned={scanned_tables}/{total_tables}, hits={}, complete={complete}",
                hits.len()
            )),
            ..Default::default()
        });

        Ok(DataSearchResponse {
            keyword: needle.to_string(),
            scanned_tables,
            total_tables,
            complete,
            stop_reason,
            warnings,
            hits,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}

fn truncate_sample_cell(cell: &mut CellValue, max_chars: usize) {
    if let CellValue::String(s) = cell
        && s.chars().count() > max_chars
    {
        let mut truncated: String = s.chars().take(max_chars).collect();
        truncated.push('…');
        *s = truncated;
    }
}

/// Construct a dialect-safe LIKE pattern and `ESCAPE` clause suffix.
/// - ClickHouse does not support `ESCAPE '...'` and natively treats `\` as the LIKE escape char.
/// - All other SQL dialects (including MySQL/MariaDB/PG/MSSQL/SQLite/Oracle) safely accept
///   `ESCAPE '!'`, avoiding MySQL/MariaDB backslash string-literal parsing conflicts.
pub(crate) fn build_search_like_pattern_mode(
    db_type: DbType,
    needle_lower: &str,
    exact: bool,
) -> (String, &'static str) {
    if db_type == DbType::ClickHouse {
        let escaped = needle_lower
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pat = if exact { escaped } else { format!("%{escaped}%") };
        (pat, "")
    } else {
        let escaped = needle_lower
            .replace('!', "!!")
            .replace('%', "!%")
            .replace('_', "!_");
        let pat = if exact { escaped } else { format!("%{escaped}%") };
        (pat, " ESCAPE '!'")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_dialect_safe_like_patterns_for_mysql_clickhouse_and_standard_sql() {
        let (ch_pat, ch_esc) = build_search_like_pattern_mode(DbType::ClickHouse, "50%_a\\b", false);
        assert_eq!(ch_pat, "%50\\%\\_a\\\\b%");
        assert_eq!(ch_esc, "");
        let (ch_exact, _) = build_search_like_pattern_mode(DbType::ClickHouse, "50%_a\\b", true);
        assert_eq!(ch_exact, "50\\%\\_a\\\\b");

        for db in [
            DbType::MySql,
            DbType::MariaDb,
            DbType::PostgreSql,
            DbType::SqlServer,
            DbType::Sqlite,
        ] {
            let (pat, esc) = build_search_like_pattern_mode(db, "50%_!x", false);
            assert_eq!(pat, "%50!%!_!!x%");
            assert_eq!(esc, " ESCAPE '!'");
            let (exact_pat, _) = build_search_like_pattern_mode(db, "50%_!x", true);
            assert_eq!(exact_pat, "50!%!_!!x");
        }
    }
}
