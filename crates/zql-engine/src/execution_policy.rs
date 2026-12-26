//! 统一约束借用会话、脚本托管事务与建连初始化语句。
use crate::i18n::sql::SqlMsg;
use crate::sql::classify_sql_batch;
use sqlparser::dialect::GenericDialect;
use sqlparser::tokenizer::{Token, Tokenizer};
use std::sync::OnceLock;
use zql_core::{ConnectionProfile, DbType, ErrorCode, ExecutionGuard, ZqlError, ZqlResult};
use zql_dialects::{
    DetailedStatementKind, DialectRegistry, ParsedSqlBatch, ParsedStatement, SqlClassifier,
    SqlSplitter,
};

static DIALECT_REGISTRY: OnceLock<DialectRegistry> = OnceLock::new();

fn dialect_ddl_commits_implicitly(db_type: DbType) -> bool {
    db_type == DbType::H2
        || DIALECT_REGISTRY
            .get_or_init(DialectRegistry::new)
            .dialect_for(db_type, "")
            .ddl_commits_implicitly()
}

fn tokens(sql: &str) -> ZqlResult<Vec<Token>> {
    Tokenizer::new(&GenericDialect, sql)
        .tokenize()
        .map(|tokens| {
            tokens
                .into_iter()
                .filter(|t| !matches!(t, Token::Whitespace(_)))
                .collect()
        })
        .map_err(|_| ZqlError::bad_request(SqlMsg::CannotVerifyTxBoundary.text()))
}

/// 托管模式仅允许保存点，不允许脚本取代外层事务或提前提交。
pub fn validate_managed_statement(sql: &str, db_type: DbType) -> ZqlResult<()> {
    check_transactions(sql, db_type, true)
}

/// Zero-reparse managed-transaction validation using an already-parsed `ParsedStatement`.
pub fn validate_managed_parsed(stmt: &ParsedStatement, db_type: DbType) -> ZqlResult<()> {
    // Only split inside SQL Server batches if the caller passed an unsplit batch with `;`.
    if db_type == DbType::SqlServer && stmt.ast.is_none() && stmt.sql.contains(';') {
        return check_transactions(&stmt.sql, db_type, true);
    }
    check_single_statement_tx(&stmt.sql, stmt.classified.detailed_kind, db_type, true)
}

/// Zero-reparse pooled-session validation using an already-parsed `ParsedSqlBatch`.
pub(crate) fn validate_pooled_batch(batch: &ParsedSqlBatch, db_type: DbType) -> ZqlResult<()> {
    for stmt in &batch.statements {
        check_single_statement_tx(&stmt.sql, stmt.classified.detailed_kind, db_type, false)?;
    }
    Ok(())
}

/// Pooled-session transaction-boundary validation for callers that only hold raw SQL text.
pub(crate) fn validate_pooled_statement(sql: &str, db_type: DbType) -> ZqlResult<()> {
    check_transactions(sql, db_type, false)
}

fn check_transactions(sql: &str, db_type: DbType, managed: bool) -> ZqlResult<()> {
    for span in SqlSplitter::split_for_classification(sql, db_type) {
        let kind = SqlClassifier::classify(&span.sql, db_type).detailed_kind;
        check_single_statement_tx(&span.sql, kind, db_type, managed)?;
    }
    Ok(())
}

fn check_single_statement_tx(
    sql: &str,
    kind: DetailedStatementKind,
    db_type: DbType,
    managed: bool,
) -> ZqlResult<()> {
    if managed && kind == DetailedStatementKind::Ddl && dialect_ddl_commits_implicitly(db_type) {
        return Err(ZqlError::bad_request(
            SqlMsg::DdlImplicitCommitUnsupported.text(),
        ));
    }
    if !matches!(
        kind,
        DetailedStatementKind::TransactionControl
            | DetailedStatementKind::Other
            | DetailedStatementKind::RoutineCall
    ) {
        return Ok(());
    }
    let words: Vec<_> = tokens(sql)?
        .into_iter()
        .filter_map(|token| {
            if let Token::Word(w) = token {
                Some(w.value.to_ascii_uppercase())
            } else {
                None
            }
        })
        .collect();
    let head = words.first().map(String::as_str).unwrap_or_default();
    let next = words.get(1).map(String::as_str).unwrap_or_default();
    let savepoint = matches!(head, "SAVEPOINT" | "RELEASE")
        || (head == "ROLLBACK"
            && (next == "TO" || (next == "WORK" && words.get(2).is_some_and(|w| w == "TO"))))
        || (db_type == DbType::SqlServer
            && head == "SAVE"
            && matches!(next, "TRANSACTION" | "TRAN"));
    if managed && savepoint {
        return Ok(());
    }
    if savepoint
        || kind == DetailedStatementKind::TransactionControl
        || matches!(head, "COMMIT" | "END" | "ABORT" | "ROLLBACK" | "XA")
        || (head == "BEGIN" && (!db_type.is_oracle_family() || managed))
        || (head == "START" && next == "TRANSACTION")
        || (head == "SET"
            && words
                .iter()
                .any(|w| matches!(w.as_str(), "AUTOCOMMIT" | "IMPLICIT_TRANSACTIONS")))
    {
        return Err(ZqlError::new(
            400,
            ErrorCode::TransactionStatementUnsupported,
            if managed {
                SqlMsg::ManagedTxBoundaryForbidden.text()
            } else {
                SqlMsg::PooledTxControlUnsupported.text()
            },
        ));
    }
    Ok(())
}

// 初始化发生在元数据加载、重连等无人确认的路径。仅接受已知的会话设置及简单字面量，
// 不允许函数、子查询、全局设置或任何可改变事务边界的选项。
fn is_session_setting(sql: &str, db: DbType) -> bool {
    let Ok(tokens) = tokens(sql) else {
        return false;
    };
    let words: Vec<_> = tokens
        .iter()
        .map(|t| t.to_string().to_ascii_uppercase())
        .collect();
    let parts: Vec<_> = words.iter().map(String::as_str).collect();
    let values = match parts.as_slice() {
        [
            "PRAGMA",
            "FOREIGN_KEYS" | "TEMP_STORE" | "BUSY_TIMEOUT" | "CACHE_SIZE" | "RECURSIVE_TRIGGERS"
            | "QUERY_ONLY",
            "=",
            vals @ ..,
        ] if db == DbType::Sqlite => vals,
        [
            "ALTER",
            "SESSION",
            "SET",
            "CURRENT_SCHEMA" | "NLS_DATE_FORMAT" | "NLS_TIMESTAMP_FORMAT" | "TIME_ZONE",
            "=",
            vals @ ..,
        ] if db.is_oracle_family() => vals,
        ["SET", "NAMES" | "SCHEMA", vals @ ..] => vals,
        ["SET", "TIME", "ZONE", vals @ ..] => vals,
        ["SET", key, "=" | "TO", vals @ ..] | ["SET", "SESSION", key, "=" | "TO", vals @ ..]
            if matches!(
                *key,
                "SEARCH_PATH"
                    | "TIME_ZONE"
                    | "TIMEZONE"
                    | "SQL_MODE"
                    | "CLIENT_ENCODING"
                    | "STATEMENT_TIMEOUT"
                    | "LOCK_TIMEOUT"
                    | "APPLICATION_NAME"
                    | "DATESTYLE"
            ) =>
        {
            vals
        }
        _ => return false,
    };
    !values.is_empty()
        && tokens[tokens.len() - values.len()..]
            .iter()
            .enumerate()
            .all(|(i, token)| {
                if i % 2 == 1 {
                    matches!(token, Token::Comma)
                } else {
                    matches!(
                        token,
                        Token::Word(_) | Token::Number(_, _) | Token::SingleQuotedString(_)
                    )
                }
            })
        && values.len() % 2 == 1
}

pub(crate) fn validate_init_sql(
    sql: &str,
    db: DbType,
    profile: Option<&ConnectionProfile>,
) -> ZqlResult<()> {
    for span in SqlSplitter::split_for_classification(sql, db) {
        if !is_session_setting(&span.sql, db) {
            if let Some(profile) = profile {
                let (stmt, unscoped, _) = classify_sql_batch(&span.sql, db);
                ExecutionGuard::check_execution(profile, stmt.kind, None, &unscoped, false)?;
            }
            return Err(ZqlError::bad_request(
                SqlMsg::InitSqlSessionSettingsOnly.text(),
            ));
        }
    }
    Ok(())
}
