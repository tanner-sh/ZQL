use serde::{Deserialize, Serialize};
use zql_core::{
    CellValue, DbType, ImportConflictMode, NamespaceKind, ObjectDetail, SchemaObjectKind,
    SchemaObjectOperation, TableDesignRequest, ZqlResult,
};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObjectCapability {
    pub kind: SchemaObjectKind,
    pub operations: Vec<SchemaObjectOperation>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DialectCapabilities {
    pub table_browse: bool,
    pub table_edit: bool,
    pub table_design: bool,
    pub explain: bool,
    pub native_backup_methods: Vec<String>,
    pub native_restore_methods: Vec<String>,
    pub schema_objects: Vec<SchemaObjectCapability>,
}

pub type DatabaseCapabilities = DialectCapabilities;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportConflictStyle {
    pub insert_keyword: String,
    pub values_keyword: String,
    pub conflict_clause: String,
}

impl ImportConflictStyle {
    pub fn plain() -> Self {
        Self {
            insert_keyword: "INSERT INTO".into(),
            values_keyword: "VALUES".into(),
            conflict_clause: String::new(),
        }
    }

    pub fn new(insert_keyword: impl Into<String>, conflict_clause: impl Into<String>) -> Self {
        Self {
            insert_keyword: insert_keyword.into(),
            values_keyword: "VALUES".into(),
            conflict_clause: conflict_clause.into(),
        }
    }

    pub fn with_values(
        insert_keyword: impl Into<String>,
        values_keyword: impl Into<String>,
        conflict_clause: impl Into<String>,
    ) -> Self {
        Self {
            insert_keyword: insert_keyword.into(),
            values_keyword: values_keyword.into(),
            conflict_clause: conflict_clause.into(),
        }
    }
}

/// Programmable object SQL templates & dictionary queries per dialect.
pub trait SchemaObjectSql: Send + Sync {
    fn list_sql(&self, kind: SchemaObjectKind) -> Option<&'static str>;
    fn detail_sql(&self, kind: SchemaObjectKind) -> Option<&'static str>;
    fn source_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        self.detail_sql(kind)
    }
    fn dependencies_sql(&self, _kind: SchemaObjectKind) -> Option<&'static str> {
        None
    }
    fn template_ddl(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String>;
    fn create_or_replace_sql(&self, _kind: SchemaObjectKind, ddl: &str) -> String {
        ddl.to_string()
    }
    fn drop_sql(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String>;
    /// 按目标表名生成对象删除语句（PostgreSQL 触发器 `DROP TRIGGER ... ON <table>` 必需）。
    fn drop_sql_for_table(
        &self,
        kind: SchemaObjectKind,
        ns: Option<&str>,
        name: &str,
        _table_name: Option<&str>,
    ) -> Option<String> {
        self.drop_sql(kind, ns, name)
    }
    fn refresh_sql(&self, _ns: Option<&str>, _name: &str) -> Option<String> {
        None
    }
    fn toggle_trigger_sql(&self, _ns: Option<&str>, _name: &str, _enable: bool) -> Option<String> {
        None
    }
    /// 按目标表名生成触发器启停语句（PostgreSQL / SQL Server 必需表名）。
    fn toggle_trigger_sql_for_table(
        &self,
        ns: Option<&str>,
        name: &str,
        table_name: Option<&str>,
        enable: bool,
    ) -> Option<String> {
        match table_name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(table) => self.toggle_trigger_sql(ns, &format!("{table}.{name}"), enable),
            None => self.toggle_trigger_sql(ns, name, enable),
        }
    }
    /// 查询存储过程 / 函数参数元数据的字典表 SQL（返回列顺序：
    /// `param_name, param_mode, data_type, nullable, default_value, ordinal_position, specific_name`）。
    fn routine_parameters_sql(&self, _kind: SchemaObjectKind) -> Option<&'static str> {
        None
    }
    /// Oracle / OceanBase-Oracle / 达梦表存储参数与分区概要查询 SQL。
    fn oracle_table_storage_sql(&self) -> Option<&'static str> {
        None
    }
    /// Oracle / OceanBase-Oracle / 达梦表分区明细查询 SQL。
    fn oracle_table_partitions_sql(&self) -> Option<&'static str> {
        None
    }
}

pub struct EmptySchemaObjectSql;

impl SchemaObjectSql for EmptySchemaObjectSql {
    fn list_sql(&self, _kind: SchemaObjectKind) -> Option<&'static str> {
        None
    }
    fn detail_sql(&self, _kind: SchemaObjectKind) -> Option<&'static str> {
        None
    }
    fn template_ddl(
        &self,
        _kind: SchemaObjectKind,
        _ns: Option<&str>,
        _name: &str,
    ) -> Option<String> {
        None
    }
    fn drop_sql(&self, _kind: SchemaObjectKind, _ns: Option<&str>, _name: &str) -> Option<String> {
        None
    }
}

pub static EMPTY_SCHEMA_OBJECT_SQL: EmptySchemaObjectSql = EmptySchemaObjectSql;

/// Unified database dialect abstraction matching ZQL's `DatabaseDialect`.
pub trait DatabaseDialect: Send + Sync {
    fn db_type(&self) -> DbType;
    fn supports(&self, db_type: DbType, jdbc_url: &str) -> bool;
    fn capabilities(&self) -> DialectCapabilities;

    fn namespace_kind(&self) -> NamespaceKind {
        NamespaceKind::Schema
    }

    fn quote_identifier(&self, ident: &str) -> String {
        format!("\"{}\"", ident.replace('"', "\"\""))
    }

    fn qualified_name(&self, ns: Option<&str>, object_name: &str) -> String {
        match ns.map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => format!(
                "{}.{}",
                self.quote_identifier(s),
                self.quote_identifier(object_name)
            ),
            None => self.quote_identifier(object_name),
        }
    }

    fn fold_unquoted_identifier(&self, ident: &str) -> String {
        ident.to_string()
    }

    fn cast_to_text(&self, expr: &str) -> String {
        format!("CAST({expr} AS VARCHAR(4000))")
    }

    fn literal(&self, val: &CellValue) -> String {
        match val {
            CellValue::Null => "NULL".into(),
            CellValue::Bool(b) => if *b { "1" } else { "0" }.into(),
            CellValue::Int(n) => n.to_string(),
            CellValue::Float(f) if f.is_finite() => f.to_string(),
            CellValue::Float(f) => format!("'{}'", f.to_string().replace('\'', "''")),
            CellValue::String(s) => format!("'{}'", s.replace('\'', "''")),
        }
    }

    fn script_literal(&self, val: &CellValue) -> String {
        self.literal(val)
    }

    fn script_temporal_literal(&self, iso_text: &str) -> String {
        format!("'{}'", iso_text.replace('\'', "''"))
    }

    /// Format raw binary bytes as a dialect-native hex/bytea literal for logical backup/export scripts.
    fn script_binary_literal(&self, bytes: &[u8]) -> String {
        format!("X'{}'", zql_core::sql_export::encode_hex_upper(bytes))
    }

    fn script_statement_separator(&self) -> &'static str {
        ";"
    }

    fn supports_cte_result_pushdown(&self) -> bool {
        true
    }

    fn result_pushdown_source(&self, sql: &str) -> String {
        sql.to_string()
    }

    fn pagination_helper_column(&self) -> Option<&'static str> {
        None
    }

    fn page_query(&self, base_sql: &str, limit: usize, offset: usize) -> String {
        let clean = crate::lex::prepare_appendable_sql(base_sql, self.db_type());
        let sep = if clean.ends_with('\n') { "" } else { " " };
        format!("{clean}{sep}LIMIT {limit} OFFSET {offset}")
    }

    fn explain_sql(&self, sql: &str) -> Option<String> {
        Some(format!("EXPLAIN {sql}"))
    }

    /// Optional two-step EXPLAIN: write plan into `PLAN_TABLE` under `statement_id`
    /// (e.g. Oracle / OceanBase-Oracle `EXPLAIN PLAN SET STATEMENT_ID = '...' FOR <sql>`).
    fn explain_plan_prepare_sql(&self, _statement_id: &str, _sql: &str) -> Option<String> {
        None
    }

    /// Optional two-step EXPLAIN: fetch formatted plan rows from `PLAN_TABLE`
    /// (e.g. `SELECT PLAN_TABLE_OUTPUT FROM TABLE(DBMS_XPLAN.DISPLAY('PLAN_TABLE', '...', 'ALL'))`).
    fn explain_plan_fetch_sql(&self, _statement_id: &str) -> Option<String> {
        None
    }

    /// Optional two-step EXPLAIN: clean up `PLAN_TABLE` entries for `statement_id`.
    fn explain_plan_cleanup_sql(&self, _statement_id: &str) -> Option<String> {
        None
    }

    /// Optional session setup batch to execute before `explain` (e.g. SQL Server `SET SHOWPLAN_XML ON`).
    fn explain_setup_sql(&self) -> Option<&'static str> {
        None
    }

    /// Optional session teardown batch to execute after `explain` (e.g. SQL Server `SET SHOWPLAN_XML OFF`).
    fn explain_teardown_sql(&self) -> Option<&'static str> {
        None
    }

    fn supports_column_comments(&self) -> bool {
        true
    }

    fn supports_multi_row_values(&self) -> bool {
        true
    }

    /// Returns `true` for Oracle-family dialects that lack `INSERT INTO ... VALUES (...), (...)`
    /// but support multi-row `INSERT ALL INTO tbl (...) VALUES (...) ... SELECT 1 FROM DUAL`.
    fn supports_insert_all(&self) -> bool {
        false
    }

    fn ddl_commits_implicitly(&self) -> bool {
        false
    }

    fn supports_transactions(&self) -> bool {
        true
    }

    fn create_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>>;

    fn alter_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        original: &ObjectDetail,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>>;

    fn rename_table_sql(&self, ns: Option<&str>, old: &str, new: &str) -> String {
        format!(
            "ALTER TABLE {} RENAME TO {}",
            self.qualified_name(ns, old),
            self.quote_identifier(new)
        )
    }

    fn drop_table_sql(&self, ns: Option<&str>, table: &str) -> String {
        format!("DROP TABLE {}", self.qualified_name(ns, table))
    }

    /// Generate a dialect-valid `CREATE [UNIQUE] INDEX` statement.
    ///
    /// - SQLite overrides this to place any schema qualifier on the index name rather than
    ///   the table name after `ON` (`CREATE [UNIQUE] INDEX "main"."idx" ON "tbl" (...)`).
    /// - Oracle / OceanBase-Oracle / Dameng qualify both index and table names when `ns` is set.
    /// - Other standard SQL dialects keep the index name unqualified and qualify the table name.
    fn create_index_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        index_name: &str,
        columns: &[String],
        unique: bool,
    ) -> String {
        let unique_kw = if unique { "UNIQUE " } else { "" };
        let cols = columns
            .iter()
            .map(|c| self.quote_identifier(c))
            .collect::<Vec<_>>()
            .join(", ");
        let idx_ident = if self.db_type().is_oracle_family() {
            self.qualified_name(ns, index_name)
        } else {
            self.quote_identifier(index_name)
        };
        let qualified_table = self.qualified_name(ns, table);
        format!("CREATE {unique_kw}INDEX {idx_ident} ON {qualified_table} ({cols})")
    }

    fn import_conflict_style(
        &self,
        mode: ImportConflictMode,
        _columns: &[String],
        _key_columns: &[String],
    ) -> Option<ImportConflictStyle> {
        if mode == ImportConflictMode::Insert {
            Some(ImportConflictStyle::plain())
        } else {
            None
        }
    }

    fn active_sessions_sql(&self) -> Option<&'static str> {
        None
    }

    fn blocking_sessions_sql(&self) -> Option<&'static str> {
        None
    }

    fn supports_kill_session(&self) -> bool {
        false
    }

    fn kill_session_sql(&self, _session_id: &str) -> Option<String> {
        None
    }

    fn compilation_errors_sql(&self) -> Option<&'static str> {
        None
    }

    fn routine_output_enable_sql(&self) -> Option<&'static str> {
        None
    }

    fn routine_output_fetch_call(&self) -> Option<&'static str> {
        None
    }

    /// Oracle / OceanBase-Oracle / 达梦表存储与分区概要查询 SQL（转发至 `SchemaObjectSql`）。
    fn oracle_table_storage_sql(&self) -> Option<&'static str> {
        self.schema_objects().oracle_table_storage_sql()
    }

    /// Oracle / OceanBase-Oracle / 达梦表分区明细查询 SQL（转发至 `SchemaObjectSql`）。
    fn oracle_table_partitions_sql(&self) -> Option<&'static str> {
        self.schema_objects().oracle_table_partitions_sql()
    }

    fn schema_objects(&self) -> &dyn SchemaObjectSql {
        &EMPTY_SCHEMA_OBJECT_SQL
    }
}

/// Preset `SchemaObjectCapability` matrices matching `SchemaObjectCapabilities.java`.
pub struct SchemaObjectCapabilities;

impl SchemaObjectCapabilities {
    fn cap(kind: SchemaObjectKind, extra: &[SchemaObjectOperation]) -> SchemaObjectCapability {
        use SchemaObjectOperation::*;
        let mut ops = vec![List, Detail, Source, Create, Drop];
        for &op in extra {
            if !ops.contains(&op) {
                ops.push(op);
            }
        }
        SchemaObjectCapability {
            kind,
            operations: ops,
        }
    }

    pub fn h2() -> Vec<SchemaObjectCapability> {
        use SchemaObjectKind::*;
        use SchemaObjectOperation::*;
        vec![
            Self::cap(View, &[Replace]),
            Self::cap(Sequence, &[]),
            Self::cap(Trigger, &[]),
            Self::cap(Function, &[Invoke]),
        ]
    }

    pub fn mysql() -> Vec<SchemaObjectCapability> {
        use SchemaObjectKind::*;
        use SchemaObjectOperation::*;
        vec![
            Self::cap(View, &[Replace]),
            Self::cap(Trigger, &[]),
            Self::cap(Procedure, &[Invoke]),
            Self::cap(Function, &[Invoke]),
        ]
    }

    pub fn mariadb() -> Vec<SchemaObjectCapability> {
        use SchemaObjectKind::*;
        use SchemaObjectOperation::*;
        vec![
            Self::cap(View, &[Replace]),
            Self::cap(Sequence, &[]),
            Self::cap(Trigger, &[Replace]),
            Self::cap(Procedure, &[Replace, Invoke]),
            Self::cap(Function, &[Replace, Invoke]),
        ]
    }

    pub fn postgresql() -> Vec<SchemaObjectCapability> {
        use SchemaObjectKind::*;
        use SchemaObjectOperation::*;
        vec![
            Self::cap(View, &[Replace, Dependencies]),
            Self::cap(MaterializedView, &[Refresh, Dependencies]),
            Self::cap(Sequence, &[Dependencies]),
            Self::cap(Trigger, &[Replace, Enable, Disable, Dependencies]),
            Self::cap(Procedure, &[Replace, Invoke, Dependencies]),
            Self::cap(Function, &[Replace, Invoke, Dependencies]),
        ]
    }

    pub fn oracle_family() -> Vec<SchemaObjectCapability> {
        use SchemaObjectKind::*;
        use SchemaObjectOperation::*;
        vec![
            Self::cap(View, &[Replace, Dependencies]),
            Self::cap(MaterializedView, &[Refresh, Dependencies]),
            Self::cap(Sequence, &[Dependencies]),
            Self::cap(Trigger, &[Replace, Enable, Disable, Dependencies]),
            Self::cap(Procedure, &[Replace, Invoke, Dependencies]),
            Self::cap(Function, &[Replace, Invoke, Dependencies]),
        ]
    }

    pub fn sqlserver() -> Vec<SchemaObjectCapability> {
        use SchemaObjectKind::*;
        use SchemaObjectOperation::*;
        vec![
            Self::cap(View, &[Replace, Dependencies]),
            Self::cap(Sequence, &[Dependencies]),
            Self::cap(Trigger, &[Replace, Enable, Disable, Dependencies]),
            Self::cap(Procedure, &[Replace, Invoke, Dependencies]),
            Self::cap(Function, &[Replace, Invoke, Dependencies]),
        ]
    }

    pub fn sqlite() -> Vec<SchemaObjectCapability> {
        use SchemaObjectKind::*;
        vec![Self::cap(View, &[]), Self::cap(Trigger, &[])]
    }

    pub fn clickhouse() -> Vec<SchemaObjectCapability> {
        use SchemaObjectKind::*;
        use SchemaObjectOperation::*;
        vec![
            Self::cap(View, &[Replace]),
            Self::cap(MaterializedView, &[Refresh]),
            Self::cap(Function, &[Replace, Invoke]),
        ]
    }
}
