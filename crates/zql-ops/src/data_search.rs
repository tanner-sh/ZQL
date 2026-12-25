use crate::diff::is_binary_or_lob;
use crate::i18n::diff_transfer as i18n;
use crate::i18n::diff_transfer::DiffTransferMsg;
use zql_core::{CellValue, DbType, ErrorCode, ExecutionGuard, ZqlError, ZqlResult};
use zql_dialects::{DialectRegistry, SqlResultPushdown};
use zql_engine::{uses_postgres_wire_protocol, EngineHub};
use zql_store::{NewAuditEvent, Store};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{Duration, Instant};
pub use tokio_util::sync::CancellationToken;

pub const DEFAULT_SEARCH_MAX_TABLES: usize = 100;
pub const DEFAULT_SEARCH_ROWS_PER_TABLE: usize = 20;
pub const DEFAULT_SEARCH_TIME_BUDGET_SECS: u64 = 30;
pub const MAX_SEARCH_KEYWORD_CHARS: usize = 256;
pub const DEFAULT_SEARCH_MAX_HIT_TABLES: usize = 50;
pub const MAX_SEARCH_SAMPLE_VALUE_CHARS: usize = 200;
const UNBOUNDED_QUERY_TIMEOUT_SECS: u64 = 3600;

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
        self.search_with_cancel(req, false, CancellationToken::new())
            .await
    }

    pub async fn search_mode(
        &self,
        req: &DataSearchRequest,
        exact: bool,
    ) -> ZqlResult<DataSearchResponse> {
        self.search_with_cancel(req, exact, CancellationToken::new())
            .await
    }

    pub async fn search_with_cancel(
        &self,
        req: &DataSearchRequest,
        exact: bool,
        cancel: CancellationToken,
    ) -> ZqlResult<DataSearchResponse> {
        let needle = req.keyword.trim();
        if needle.is_empty() {
            return Err(ZqlError::bad_request(
                DiffTransferMsg::SearchKeywordEmpty.text(),
            ));
        }
        if needle.chars().count() > MAX_SEARCH_KEYWORD_CHARS {
            return Err(ZqlError::bad_request(
                i18n::format_search_keyword_too_long(MAX_SEARCH_KEYWORD_CHARS),
            ));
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
        // `None` or `Some(0)` means unlimited (no cap).
        let max_tables = req.max_tables.filter(|&v| v > 0);
        let max_rows = req.max_rows_per_table.filter(|&v| v > 0);
        let budget = req.time_budget_secs.filter(|&v| v > 0).map(Duration::from_secs);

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
            if cancel.is_cancelled() {
                complete = false;
                stop_reason = Some(i18n::format_search_stopped_manually(
                    scanned_tables,
                    total_tables,
                ));
                break;
            }
            if let Some(limit) = max_tables
                && scanned_tables >= limit
            {
                complete = false;
                stop_reason = Some(i18n::format_search_table_limit(limit, total_tables));
                break;
            }
            if let Some(b) = budget
                && started.elapsed() >= b
            {
                complete = false;
                stop_reason = Some(i18n::format_search_time_budget(
                    b.as_secs(),
                    scanned_tables,
                    total_tables,
                ));
                break;
            }

            let effective_schema = table.schema_name.as_deref().or(req.schema_name.as_deref());
            // Use cache-only metadata lookup or the already-borrowed session directly so
            // `maximum_pool_size == 1` never deadlocks trying to borrow a second connection.
            let columns = if let Some(cached) = self
                .engine
                .metadata
                .try_cached_object_detail(profile.id, effective_schema, &table.name)
                .await
            {
                cached.columns.clone()
            } else {
                let clean_schema = effective_schema
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                match pooled
                    .session()
                    .inspect_columns(clean_schema, &table.name)
                    .await
                {
                    Ok(cols) => cols,
                    Err(e) => {
                        failed_tables += 1;
                        complete = false;
                        warnings.push(i18n::format_search_table_skipped(&table.name, &e.message));
                        continue;
                    }
                }
            };

            let mut searchable_cols = Vec::new();
            for col in &columns {
                if is_binary_or_lob(&col.type_name) {
                    warnings.push(i18n::format_search_binary_col_skipped(
                        &table.name,
                        &col.name,
                    ));
                } else {
                    searchable_cols.push(col.name.clone());
                }
            }
            if searchable_cols.is_empty() {
                scanned_tables += 1;
                continue;
            }

            let qualified = dialect.qualified_name(effective_schema, &table.name);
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
            let (query_sql, exec_max_rows) = match max_rows {
                Some(limit) => {
                    let fetch_limit = limit.saturating_add(1);
                    (dialect.page_query(&base_select, fetch_limit, 0), fetch_limit)
                }
                None => (base_select, 0),
            };
            let query_timeout_secs = match budget {
                Some(b) => b.saturating_sub(started.elapsed()).as_secs().max(1),
                None => UNBOUNDED_QUERY_TIMEOUT_SECS,
            };

            match pooled
                .session()
                .execute_query(
                    &query_sql,
                    &binds,
                    exec_max_rows,
                    query_timeout_secs,
                    cancel.clone(),
                )
                .await
            {
                Ok(mut raw) => {
                    scanned_tables += 1;
                    if !raw.rows.is_empty() {
                        let truncated = match max_rows {
                            Some(limit) if raw.rows.len() > limit => {
                                complete = false;
                                if stop_reason.is_none() {
                                    stop_reason = Some(i18n::format_search_sample_limit(limit));
                                }
                                raw.rows.truncate(limit);
                                true
                            }
                            _ => false,
                        };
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
                    if cancel.is_cancelled() || e.code == ErrorCode::SqlCancelled {
                        complete = false;
                        stop_reason = Some(i18n::format_search_stopped_manually(
                            scanned_tables,
                            total_tables,
                        ));
                        break;
                    }
                    failed_tables += 1;
                    complete = false;
                    warnings.push(i18n::format_search_table_failed(&table.name, &e.message));
                }
            }
        }

        if failed_tables > 0 && stop_reason.is_none() {
            stop_reason = Some(i18n::format_search_partial_failures(
                failed_tables,
                total_tables,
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

    #[tokio::test]
    async fn search_succeeds_without_deadlock_when_max_pool_size_is_one() {
        let store = Arc::new(Store::open_in_memory("test-master-key").unwrap());
        store.update_remote_pool_settings(1).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("search_pool1.db");
        {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE items (id INTEGER PRIMARY KEY, title TEXT, payload BLOB);
                 INSERT INTO items (id, title, payload) VALUES (1, 'needle-alpha', X'0102');
                 INSERT INTO items (id, title, payload) VALUES (2, 'other-beta', X'0304');",
            )
            .unwrap();
        }

        let profile = store
            .create_connection(&zql_core::ConnectionRequest {
                name: "pool1-sqlite".into(),
                db_type: DbType::Sqlite,
                jdbc_url: format!("jdbc:sqlite:{}", db_path.display()),
                username: String::new(),
                password: None,
                environment: zql_core::Environment::Dev,
                readonly: false,
                driver_mode: Default::default(),
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();

        let dialects = Arc::new(DialectRegistry::default());
        let engine = Arc::new(EngineHub::new(store.clone(), dialects.clone()));
        let svc = DataSearchService::new(store, engine, dialects);

        let resp = tokio::time::timeout(
            Duration::from_secs(5),
            svc.search(&DataSearchRequest {
                connection_id: profile.id,
                schema_name: None,
                keyword: "needle-alpha".into(),
                max_tables: None,
                max_rows_per_table: Some(10),
                time_budget_secs: Some(5),
                production_confirmation: None,
                actor: Some("test".into()),
            }),
        )
        .await
        .expect("data search with max_pool_size=1 must not deadlock")
        .expect("data search must succeed");

        assert!(resp.complete);
        assert_eq!(resp.scanned_tables, 1);
        assert_eq!(resp.hits.len(), 1);
        assert_eq!(resp.hits[0].table_name, "items");
        assert_eq!(resp.hits[0].sample_rows.len(), 1);
        assert_eq!(resp.hits[0].matched_columns, vec!["title".to_string()]);
    }
}
