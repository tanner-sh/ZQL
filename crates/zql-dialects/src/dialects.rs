use crate::lex;
use crate::object_sql::*;
use crate::traits::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use zql_core::{
    CellValue, ColumnDesign, DbType, ImportConflictMode, NamespaceKind, ObjectDetail,
    TableDesignRequest, ZqlError, ZqlResult,
};

fn quote_sql_str_for(db_type: DbType, s: &str) -> String {
    if db_type.is_mysql_compatible() || db_type == DbType::ClickHouse {
        format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''"))
    } else if db_type == DbType::SqlServer && !s.is_ascii() {
        format!("N'{}'", s.replace('\'', "''"))
    } else {
        format!("'{}'", s.replace('\'', "''"))
    }
}

fn quote_mssql_nstr(s: &str) -> String {
    format!("N'{}'", s.replace('\'', "''"))
}

/// 生成非内联列注释 DDL（SQL Server 使用 `sys.sp_*extendedproperty`，其余方言使用 `COMMENT ON COLUMN`）。
fn build_column_comment_sql(
    dialect: &dyn DatabaseDialect,
    ns: Option<&str>,
    table: &str,
    qualified: &str,
    column: &str,
    old_comment: Option<&str>,
    new_comment: Option<&str>,
) -> Option<String> {
    if !dialect.supports_column_comments() {
        return None;
    }
    let next = new_comment?;
    let had_old = old_comment.is_some_and(|s| !s.is_empty());
    let has_new = !next.is_empty();

    if dialect.db_type() == DbType::SqlServer {
        let schema = ns.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("dbo");
        if has_new {
            let proc_name = if had_old {
                "sys.sp_updateextendedproperty"
            } else {
                "sys.sp_addextendedproperty"
            };
            Some(format!(
                "EXEC {proc_name} @name = N'MS_Description', @value = {}, @level0type = N'SCHEMA', @level0name = {}, @level1type = N'TABLE', @level1name = {}, @level2type = N'COLUMN', @level2name = {}",
                quote_mssql_nstr(next),
                quote_mssql_nstr(schema),
                quote_mssql_nstr(table),
                quote_mssql_nstr(column),
            ))
        } else if had_old {
            Some(format!(
                "EXEC sys.sp_dropextendedproperty @name = N'MS_Description', @level0type = N'SCHEMA', @level0name = {}, @level1type = N'TABLE', @level1name = {}, @level2type = N'COLUMN', @level2name = {}",
                quote_mssql_nstr(schema),
                quote_mssql_nstr(table),
                quote_mssql_nstr(column),
            ))
        } else {
            None
        }
    } else if dialect.db_type() == DbType::ClickHouse {
        Some(format!(
            "ALTER TABLE {qualified} COMMENT COLUMN {} {}",
            dialect.quote_identifier(column),
            quote_sql_str_for(DbType::ClickHouse, next)
        ))
    } else {
        Some(format!(
            "COMMENT ON COLUMN {}.{} IS {}",
            qualified,
            dialect.quote_identifier(column),
            quote_sql_str_for(dialect.db_type(), next)
        ))
    }
}

fn drop_primary_key_sql(
    dialect: &dyn DatabaseDialect,
    ns: Option<&str>,
    table: &str,
    qualified: &str,
    original: &ObjectDetail,
) -> String {
    let pk_constraint_name = original
        .indexes
        .iter()
        .find(|idx| idx.primary_key_backing && !idx.name.trim().is_empty())
        .map(|idx| idx.name.trim());

    match dialect.db_type() {
        DbType::PostgreSql => {
            let name = pk_constraint_name
                .map(str::to_string)
                .unwrap_or_else(|| format!("{table}_pkey"));
            format!(
                "ALTER TABLE {qualified} DROP CONSTRAINT IF EXISTS {}",
                dialect.quote_identifier(&name)
            )
        }
        DbType::SqlServer => {
            if let Some(name) = pk_constraint_name {
                format!(
                    "ALTER TABLE {qualified} DROP CONSTRAINT {}",
                    dialect.quote_identifier(name)
                )
            } else {
                let schema = ns.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("dbo");
                let escaped_qualified = qualified.replace('\'', "''");
                format!(
                    "DECLARE @pk_name SYSNAME; \
                     SELECT @pk_name = kc.name FROM sys.key_constraints kc \
                     JOIN sys.tables t ON t.object_id = kc.parent_object_id \
                     JOIN sys.schemas s ON s.schema_id = t.schema_id \
                     WHERE kc.type = 'PK' AND t.name = {} AND s.name = {}; \
                     IF @pk_name IS NOT NULL EXEC(N'ALTER TABLE {escaped_qualified} DROP CONSTRAINT ' + QUOTENAME(@pk_name))",
                    quote_mssql_nstr(table),
                    quote_mssql_nstr(schema),
                )
            }
        }
        // MySQL / MariaDB / OceanBase-MySQL / Oracle / OceanBase-Oracle / Dameng / H2 均原生支持 DROP PRIMARY KEY
        _ => format!("ALTER TABLE {qualified} DROP PRIMARY KEY"),
    }
}

fn validate_column_comments(
    dialect: &dyn DatabaseDialect,
    design: &TableDesignRequest,
) -> ZqlResult<()> {
    if !dialect.supports_column_comments() {
        let has_comment = design
            .columns
            .iter()
            .any(|c| c.remarks.as_deref().is_some_and(|r| !r.is_empty()));
        if has_comment {
            return Err(ZqlError::bad_request(
                crate::i18n::format_column_comments_unsupported(dialect.db_type()),
            ));
        }
    }
    Ok(())
}

fn build_column_def(
    dialect: &dyn DatabaseDialect,
    col: &ColumnDesign,
    inline_comment: bool,
    preserved_comment: Option<&str>,
) -> String {
    let mut def = format!(
        "{} {}",
        dialect.quote_identifier(&col.name),
        col.type_name.trim()
    );
    let default_val = col
        .default_value
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    // Oracle / OceanBase-Oracle / Dameng require `DEFAULT expr` BEFORE `NOT NULL` (ORA-00907 otherwise).
    if dialect.db_type().is_oracle_family() {
        if let Some(default) = default_val {
            def.push_str(" DEFAULT ");
            def.push_str(default);
        }
        if !col.nullable {
            def.push_str(" NOT NULL");
        }
    } else {
        if !col.nullable {
            def.push_str(" NOT NULL");
        }
        if let Some(default) = default_val {
            def.push_str(" DEFAULT ");
            def.push_str(default);
        }
    }
    if col.auto_increment {
        match dialect.db_type() {
            DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql => {
                def.push_str(" AUTO_INCREMENT")
            }
            DbType::SqlServer => def.push_str(" IDENTITY(1,1)"),
            DbType::Sqlite => {}
            _ => {}
        }
    }
    if inline_comment {
        // MySQL `MODIFY COLUMN` rewrites the full column definition:
        // `remarks == None` preserves existing comment; `Some("")` clears it; `Some(text)` sets it.
        let effective = match col.remarks.as_deref() {
            Some(r) => Some(r),
            None => preserved_comment,
        };
        if let Some(comment) = effective
            && !comment.is_empty()
        {
            def.push_str(" COMMENT ");
            def.push_str(&quote_sql_str_for(dialect.db_type(), comment));
        }
    }
    def
}

fn common_create_table_sql(
    dialect: &dyn DatabaseDialect,
    ns: Option<&str>,
    table: &str,
    design: &TableDesignRequest,
    inline_comments: bool,
) -> ZqlResult<Vec<String>> {
    if design.columns.is_empty() {
        return Err(ZqlError::bad_request(
            crate::i18n::DialectMsg::AtLeastOneColumnRequired.text(),
        ));
    }
    validate_column_comments(dialect, design)?;
    let qualified = dialect.qualified_name(ns, table);
    let mut parts: Vec<String> = design
        .columns
        .iter()
        .map(|c| build_column_def(dialect, c, inline_comments, None))
        .collect();

    let pks: Vec<String> = design
        .columns
        .iter()
        .filter(|c| c.primary_key)
        .map(|c| dialect.quote_identifier(&c.name))
        .collect();
    if !pks.is_empty() {
        parts.push(format!("PRIMARY KEY ({})", pks.join(", ")));
    }

    let mut stmts = vec![format!(
        "CREATE TABLE {qualified} (\n  {}\n)",
        parts.join(",\n  ")
    )];

    // Secondary indexes
    for idx in &design.indexes {
        if idx.columns.is_empty() {
            continue;
        }
        stmts.push(dialect.create_index_sql(ns, table, &idx.name, &idx.columns, idx.unique));
    }

    // Separate column comment statements for non-MySQL dialects that support comments
    if !inline_comments && dialect.supports_column_comments() {
        for col in &design.columns {
            if let Some(remarks) = col.remarks.as_deref().filter(|r| !r.is_empty())
                && let Some(stmt) = build_column_comment_sql(
                    dialect,
                    ns,
                    table,
                    &qualified,
                    &col.name,
                    None,
                    Some(remarks),
                )
            {
                stmts.push(stmt);
            }
        }
    }
    Ok(stmts)
}

fn common_alter_table_sql(
    dialect: &dyn DatabaseDialect,
    ns: Option<&str>,
    table: &str,
    original: &ObjectDetail,
    design: &TableDesignRequest,
    inline_comments: bool,
    modify_keyword: &str, // "MODIFY COLUMN" (MySQL) | "ALTER COLUMN" (PG/MSSQL) | "MODIFY" (Oracle/DM)
) -> ZqlResult<Vec<String>> {
    validate_column_comments(dialect, design)?;
    let qualified = dialect.qualified_name(ns, table);
    let mut stmts = Vec::new();

    let orig_cols: HashMap<String, &zql_core::ColumnInfo> = original
        .columns
        .iter()
        .map(|c| (c.name.to_lowercase(), c))
        .collect();

    let mut kept_orig_names: HashSet<String> = HashSet::new();
    let mut renamed_orig_to_new: HashMap<String, String> = HashMap::new();

    for col in &design.columns {
        let orig_key = col
            .original_name
            .as_deref()
            .unwrap_or(&col.name)
            .to_lowercase();
        match orig_cols.get(&orig_key) {
            None => {
                // ADD COLUMN (dialect-accurate syntax)
                let def = build_column_def(dialect, col, inline_comments, None);
                let add_stmt = match dialect.db_type() {
                    DbType::SqlServer => format!("ALTER TABLE {qualified} ADD {def}"),
                    DbType::Oracle | DbType::OceanBaseOracle | DbType::Dameng => {
                        format!("ALTER TABLE {qualified} ADD ({def})")
                    }
                    _ => format!("ALTER TABLE {qualified} ADD COLUMN {def}"),
                };
                stmts.push(add_stmt);
                if !inline_comments
                    && let Some(remarks) = col.remarks.as_deref().filter(|r| !r.is_empty())
                    && let Some(stmt) = build_column_comment_sql(
                        dialect,
                        ns,
                        table,
                        &qualified,
                        &col.name,
                        None,
                        Some(remarks),
                    )
                {
                    stmts.push(stmt);
                }
            }
            Some(orig) => {
                kept_orig_names.insert(orig_key.clone());
                renamed_orig_to_new.insert(orig_key, col.name.clone());
                // Rename if needed
                if orig.name != col.name {
                    if dialect.db_type() == DbType::SqlServer {
                        // Bracket-quote each segment of @objname; @newname must remain unbracketed.
                        // Use quote_mssql_nstr directly so non-ASCII never produces invalid `NN'...'` (P1-9).
                        let target_obj = format!(
                            "{}.{}",
                            dialect.qualified_name(ns, table),
                            dialect.quote_identifier(&orig.name)
                        );
                        stmts.push(format!(
                            "EXEC sp_rename {}, {}, 'COLUMN'",
                            quote_mssql_nstr(&target_obj),
                            quote_mssql_nstr(&col.name)
                        ));
                    } else {
                        stmts.push(format!(
                            "ALTER TABLE {qualified} RENAME COLUMN {} TO {}",
                            dialect.quote_identifier(&orig.name),
                            dialect.quote_identifier(&col.name)
                        ));
                    }
                }
                let type_changed = !orig.type_name.eq_ignore_ascii_case(col.type_name.trim());
                let null_changed = orig.nullable != col.nullable;
                let default_changed = orig.default_value.as_deref().map(str::trim).unwrap_or("")
                    != col.default_value.as_deref().map(str::trim).unwrap_or("");
                let comment_changed =
                    col.remarks.is_some() && col.remarks.as_deref() != orig.remarks.as_deref();

                if inline_comments {
                    if type_changed || null_changed || default_changed || comment_changed {
                        let def = build_column_def(dialect, col, true, orig.remarks.as_deref());
                        stmts.push(format!("ALTER TABLE {qualified} {modify_keyword} {def}"));
                    }
                } else {
                    if type_changed || null_changed || default_changed {
                        match dialect.db_type() {
                            DbType::Sqlite => {
                                return Err(ZqlError::bad_request(
                                    crate::i18n::format_sqlite_alter_column_unsupported(&col.name),
                                ));
                            }
                            DbType::PostgreSql => {
                                if type_changed {
                                    stmts.push(format!(
                                        "ALTER TABLE {qualified} ALTER COLUMN {} TYPE {}",
                                        dialect.quote_identifier(&col.name),
                                        col.type_name.trim()
                                    ));
                                }
                                if null_changed {
                                    let act = if col.nullable {
                                        "DROP NOT NULL"
                                    } else {
                                        "SET NOT NULL"
                                    };
                                    stmts.push(format!(
                                        "ALTER TABLE {qualified} ALTER COLUMN {} {act}",
                                        dialect.quote_identifier(&col.name)
                                    ));
                                }
                                if default_changed {
                                    match col.default_value.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                                        Some(d) => stmts.push(format!(
                                            "ALTER TABLE {qualified} ALTER COLUMN {} SET DEFAULT {d}",
                                            dialect.quote_identifier(&col.name)
                                        )),
                                        None => stmts.push(format!(
                                            "ALTER TABLE {qualified} ALTER COLUMN {} DROP DEFAULT",
                                            dialect.quote_identifier(&col.name)
                                        )),
                                    }
                                }
                            }
                            DbType::SqlServer => {
                                // Order: DROP old DEFAULT constraint -> ALTER COLUMN -> ADD new DEFAULT.
                                // Dropping the dependent DEFAULT constraint first avoids SQL Server
                                // Error 5074 when modifying type/nullability alongside default changes.
                                let had_old_default = orig
                                    .default_value
                                    .as_deref()
                                    .map(str::trim)
                                    .is_some_and(|s| !s.is_empty());
                                if default_changed && had_old_default {
                                    let schema = ns
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                        .unwrap_or("dbo");
                                    let escaped_qualified = qualified.replace('\'', "''");
                                    stmts.push(format!(
                                        "DECLARE @df_name SYSNAME; \
                                         SELECT @df_name = dc.name FROM sys.default_constraints dc \
                                         JOIN sys.columns c ON c.object_id = dc.parent_object_id AND c.column_id = dc.parent_column_id \
                                         JOIN sys.tables t ON t.object_id = dc.parent_object_id \
                                         JOIN sys.schemas s ON s.schema_id = t.schema_id \
                                         WHERE t.name = {} AND s.name = {} AND c.name = {}; \
                                         IF @df_name IS NOT NULL EXEC(N'ALTER TABLE {escaped_qualified} DROP CONSTRAINT ' + QUOTENAME(@df_name))",
                                        quote_mssql_nstr(table),
                                        quote_mssql_nstr(schema),
                                        quote_mssql_nstr(&col.name),
                                    ));
                                }
                                if type_changed || null_changed {
                                    let null_sql = if col.nullable { "NULL" } else { "NOT NULL" };
                                    stmts.push(format!(
                                        "ALTER TABLE {qualified} ALTER COLUMN {} {} {null_sql}",
                                        dialect.quote_identifier(&col.name),
                                        col.type_name.trim()
                                    ));
                                }
                                if default_changed
                                    && let Some(d) = col
                                        .default_value
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                {
                                    stmts.push(format!(
                                        "ALTER TABLE {qualified} ADD DEFAULT {d} FOR {}",
                                        dialect.quote_identifier(&col.name)
                                    ));
                                }
                            }
                            DbType::Oracle | DbType::OceanBaseOracle | DbType::Dameng => {
                                // Oracle raises ORA-01442 if MODIFY re-asserts NOT NULL on an already
                                // NOT NULL column, and requires explicit `NULL` to make a column nullable.
                                let mut def = format!(
                                    "{} {}",
                                    dialect.quote_identifier(&col.name),
                                    col.type_name.trim()
                                );
                                if default_changed {
                                    match col
                                        .default_value
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                    {
                                        Some(d) => {
                                            def.push_str(" DEFAULT ");
                                            def.push_str(d);
                                        }
                                        None => {
                                            def.push_str(" DEFAULT NULL");
                                        }
                                    }
                                }
                                if null_changed {
                                    if col.nullable {
                                        def.push_str(" NULL");
                                    } else {
                                        def.push_str(" NOT NULL");
                                    }
                                }
                                stmts.push(format!(
                                    "ALTER TABLE {qualified} {modify_keyword} ({def})"
                                ));
                            }
                            _ => {
                                let def = build_column_def(dialect, col, false, None);
                                stmts.push(format!(
                                    "ALTER TABLE {qualified} {modify_keyword} {def}"
                                ));
                            }
                        }
                    }
                    if comment_changed
                        && let Some(stmt) = build_column_comment_sql(
                            dialect,
                            ns,
                            table,
                            &qualified,
                            &col.name,
                            orig.remarks.as_deref(),
                            col.remarks.as_deref(),
                        )
                    {
                        stmts.push(stmt);
                    }
                }
            }
        }
    }

    // 计算主键是否发生增删或列序变更
    let old_pk_cols: Vec<String> = if !original.primary_keys.is_empty() {
        original.primary_keys.clone()
    } else {
        original
            .columns
            .iter()
            .filter(|c| c.primary_key)
            .map(|c| c.name.clone())
            .collect()
    };
    let new_pk_cols: Vec<String> = design
        .columns
        .iter()
        .filter(|c| c.primary_key)
        .map(|c| c.name.clone())
        .collect();

    let mut dropped_old_pk_col = false;
    let mut mapped_old_pk_cols = Vec::with_capacity(old_pk_cols.len());
    for pk in &old_pk_cols {
        if let Some(new_name) = renamed_orig_to_new.get(&pk.to_lowercase()) {
            mapped_old_pk_cols.push(new_name.clone());
        } else {
            dropped_old_pk_col = true;
        }
    }
    let pk_changed = dropped_old_pk_col
        || mapped_old_pk_cols.len() != new_pk_cols.len()
        || mapped_old_pk_cols
            .iter()
            .zip(new_pk_cols.iter())
            .any(|(a, b)| !a.eq_ignore_ascii_case(b));

    if pk_changed {
        match dialect.db_type() {
            DbType::Sqlite => {
                return Err(ZqlError::bad_request(
                    crate::i18n::DialectMsg::SqliteAlterPrimaryKeyUnsupported.text(),
                ));
            }
            DbType::ClickHouse => {
                return Err(ZqlError::bad_request(
                    crate::i18n::DialectMsg::ClickHouseAlterPrimaryKeyUnsupported.text(),
                ));
            }
            _ => {}
        }
        if !old_pk_cols.is_empty() {
            stmts.push(drop_primary_key_sql(
                dialect, ns, table, &qualified, original,
            ));
        }
    }

    // DROP removed columns
    for orig in &original.columns {
        if !kept_orig_names.contains(&orig.name.to_lowercase()) {
            stmts.push(format!(
                "ALTER TABLE {qualified} DROP COLUMN {}",
                dialect.quote_identifier(&orig.name)
            ));
        }
    }

    // ADD new primary key after column additions/modifications/drops
    if pk_changed && !new_pk_cols.is_empty() {
        let pk_list = new_pk_cols
            .iter()
            .map(|c| dialect.quote_identifier(c))
            .collect::<Vec<_>>()
            .join(", ");
        stmts.push(format!(
            "ALTER TABLE {qualified} ADD PRIMARY KEY ({pk_list})"
        ));
    }

    // Diff non-PK secondary indexes
    let orig_indexes: HashMap<String, &zql_core::IndexInfo> = original
        .indexes
        .iter()
        .filter(|i| !i.primary_key_backing)
        .map(|i| (i.name.to_lowercase(), i))
        .collect();
    let new_index_names: HashSet<String> = design
        .indexes
        .iter()
        .map(|i| i.original_name.as_deref().unwrap_or(&i.name).to_lowercase())
        .collect();

    for orig_idx in original.indexes.iter().filter(|i| !i.primary_key_backing) {
        if !new_index_names.contains(&orig_idx.name.to_lowercase()) {
            stmts.push(drop_index_sql(dialect, ns, &qualified, &orig_idx.name));
        }
    }
    for idx in &design.indexes {
        if idx.columns.is_empty() {
            continue;
        }
        let lookup = idx
            .original_name
            .as_deref()
            .unwrap_or(&idx.name)
            .to_lowercase();
        let needs_create = match orig_indexes.get(&lookup) {
            None => true,
            Some(prev) => {
                let changed = prev.name != idx.name
                    || prev.unique != idx.unique
                    || prev.columns != idx.columns;
                if changed {
                    stmts.push(drop_index_sql(dialect, ns, &qualified, &prev.name));
                }
                changed
            }
        };
        if needs_create {
            stmts.push(dialect.create_index_sql(ns, table, &idx.name, &idx.columns, idx.unique));
        }
    }

    Ok(stmts)
}

fn drop_index_sql(
    dialect: &dyn DatabaseDialect,
    ns: Option<&str>,
    qualified_table: &str,
    index_name: &str,
) -> String {
    match dialect.db_type() {
        DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql | DbType::SqlServer => format!(
            "DROP INDEX {} ON {qualified_table}",
            dialect.quote_identifier(index_name)
        ),
        _ => format!("DROP INDEX {}", dialect.qualified_name(ns, index_name)),
    }
}

fn mysql_conflict_style(
    dialect: &dyn DatabaseDialect,
    mode: ImportConflictMode,
    columns: &[String],
    key_columns: &[String],
) -> Option<ImportConflictStyle> {
    match mode {
        ImportConflictMode::Insert => Some(ImportConflictStyle::plain()),
        ImportConflictMode::Skip => Some(ImportConflictStyle::new("INSERT IGNORE INTO", "")),
        ImportConflictMode::Upsert => {
            let key_set: HashSet<String> = key_columns.iter().map(|k| k.to_lowercase()).collect();
            let updates: Vec<String> = columns
                .iter()
                .filter(|c| !key_set.contains(&c.to_lowercase()))
                .map(|c| {
                    let q = dialect.quote_identifier(c);
                    format!("{q} = VALUES({q})")
                })
                .collect();
            if updates.is_empty() {
                Some(ImportConflictStyle::new("INSERT IGNORE INTO", ""))
            } else {
                Some(ImportConflictStyle::new(
                    "INSERT INTO",
                    format!("ON DUPLICATE KEY UPDATE {}", updates.join(", ")),
                ))
            }
        }
    }
}

fn mysql_literal(val: &CellValue) -> String {
    match val {
        CellValue::String(s) => format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''")),
        CellValue::Null => "NULL".into(),
        CellValue::Bool(b) => if *b { "1" } else { "0" }.into(),
        CellValue::Int(n) => n.to_string(),
        CellValue::Float(f) if f.is_finite() => f.to_string(),
        CellValue::Float(f) => format!("'{}'", f),
    }
}

/// Script-safe MySQL / MariaDB / OceanBase-MySQL literal:
/// when a string contains `\` or NUL, emit `_utf8mb4 X'...'` so it restores identically
/// regardless of whether the target session enables `NO_BACKSLASH_ESCAPES` (R-14).
fn mysql_script_literal(val: &CellValue) -> String {
    match val {
        CellValue::String(s) if s.contains('\\') || s.contains('\0') => {
            format!(
                "_utf8mb4 X'{}'",
                zql_core::sql_export::encode_hex_upper(s.as_bytes())
            )
        }
        CellValue::String(s) => format!("'{}'", s.replace('\'', "''")),
        _ => mysql_literal(val),
    }
}

fn sqlserver_literal(val: &CellValue) -> String {
    match val {
        CellValue::Null => "NULL".into(),
        CellValue::Bool(b) => if *b { "1" } else { "0" }.into(),
        CellValue::Int(n) => n.to_string(),
        CellValue::Float(f) if f.is_finite() => f.to_string(),
        CellValue::Float(f) => format!("'{}'", f.to_string().replace('\'', "''")),
        CellValue::String(s) => {
            let escaped = s.replace('\'', "''");
            if s.is_ascii() {
                format!("'{escaped}'")
            } else {
                format!("N'{escaped}'")
            }
        }
    }
}

/// Scan top-level (depth == 0) uppercase ASCII words with byte offsets,
/// safely advancing on UTF-8 char boundaries and skipping strings, quoted idents, and comments.
fn scan_top_level_words_with_offsets(sql: &str) -> Vec<(String, usize, usize)> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut depth = 0usize;
    let mut i = 0usize;
    let mut out = Vec::new();

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment `--`
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment `/* ... */` (nested-aware for SQL Server / PostgreSQL)
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let (end, _) = lex::scan_block_comment(sql, i, true);
            i = end;
            continue;
        }
        // Single-quoted string literal
        if b == b'\'' {
            i += 1;
            while i < len {
                if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
            }
            continue;
        }
        // Double-quoted or backtick identifier
        if b == b'"' || b == b'`' {
            let q = b;
            i += 1;
            while i < len {
                if bytes[i] == q {
                    if i + 1 < len && bytes[i + 1] == q {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
            }
            continue;
        }
        // SQL Server bracket identifier `[...]`
        if b == b'[' {
            i += 1;
            while i < len {
                if bytes[i] == b']' {
                    if i + 1 < len && bytes[i + 1] == b']' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
            }
            continue;
        }
        if b == b'(' {
            depth += 1;
            i += 1;
            continue;
        }
        if b == b')' {
            depth = depth.saturating_sub(1);
            i += 1;
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if depth == 0 {
                out.push((sql[start..i].to_ascii_uppercase(), start, i));
            }
            continue;
        }
        let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
    }
    out
}

/// Returns the byte offset of a top-level `ORDER BY` clause that would trigger SQL Server
/// Error 1033 inside a derived table (i.e. lacking `TOP`, `OFFSET`, or `FOR XML`).
pub(crate) fn sqlserver_bare_order_by_offset(sql: &str) -> Option<usize> {
    let words = scan_top_level_words_with_offsets(sql);
    let order_idx = words
        .windows(2)
        .position(|w| w[0].0 == "ORDER" && w[1].0 == "BY")?;

    // Check if `OFFSET` or `FOR XML` appears after `ORDER BY` at top level
    let after = &words[order_idx + 2..];
    if after.iter().any(|w| w.0 == "OFFSET")
        || after.windows(2).any(|w| w[0].0 == "FOR" && w[1].0 == "XML")
    {
        return None;
    }

    // Check if `SELECT [DISTINCT|ALL] TOP ...` appears at the head (and there is no UNION/INTERSECT/EXCEPT)
    let before = &words[..order_idx];
    let has_set_op = before
        .iter()
        .any(|w| matches!(w.0.as_str(), "UNION" | "INTERSECT" | "EXCEPT"));
    if !has_set_op {
        let has_leading_top = match before.first().map(|w| w.0.as_str()) {
            Some("SELECT") => {
                matches!(before.get(1).map(|w| w.0.as_str()), Some("TOP"))
                    || (matches!(
                        before.get(1).map(|w| w.0.as_str()),
                        Some("DISTINCT" | "ALL")
                    ) && before.get(2).map(|w| w.0.as_str()) == Some("TOP"))
            }
            _ => false,
        };
        if has_leading_top {
            return None;
        }
    }

    Some(words[order_idx].1)
}

#[cfg(test)]
fn has_top_level_order_by(sql: &str) -> bool {
    mssql_page_flags(sql).1
}

/// Inspect top-level SQL Server query structure to avoid pagination errors:
/// Error 10741 (TOP + OFFSET), duplicate OFFSET, Error 145 (DISTINCT + ORDER BY (SELECT NULL)),
/// and Error 104 (UNION/INTERSECT/EXCEPT + ORDER BY (SELECT NULL)).
fn mssql_page_flags(
    sql: &str,
) -> (
    bool, /* is_cte */
    bool, /* has_order_by */
    bool, /* needs_subquery_wrap */
) {
    let words = scan_top_level_words_with_offsets(sql);
    let is_cte = words.first().is_some_and(|w| w.0 == "WITH");
    let has_order_by = words
        .windows(2)
        .any(|w| w[0].0 == "ORDER" && w[1].0 == "BY");
    let has_offset = words.iter().any(|w| w.0 == "OFFSET");
    let has_set_op = words
        .iter()
        .any(|w| matches!(w.0.as_str(), "UNION" | "INTERSECT" | "EXCEPT"));
    let has_leading_top = match words.first().map(|w| w.0.as_str()) {
        Some("SELECT") => {
            words.get(1).is_some_and(|w| w.0 == "TOP")
                || (words
                    .get(1)
                    .is_some_and(|w| matches!(w.0.as_str(), "DISTINCT" | "ALL"))
                    && words.get(2).is_some_and(|w| w.0 == "TOP"))
        }
        _ => false,
    };
    let has_distinct = words.first().is_some_and(|w| w.0 == "SELECT")
        && words.get(1).is_some_and(|w| w.0 == "DISTINCT");
    let needs_subquery_wrap = !is_cte
        && (has_leading_top || has_offset || (!has_order_by && (has_distinct || has_set_op)));
    (is_cte, has_order_by, needs_subquery_wrap)
}

// ============================================================================
// 1. MySQL
// ============================================================================
pub struct MySqlDialect;

impl DatabaseDialect for MySqlDialect {
    fn db_type(&self) -> DbType {
        DbType::MySql
    }
    fn supports(&self, db_type: DbType, jdbc_url: &str) -> bool {
        db_type == DbType::MySql || jdbc_url.to_ascii_lowercase().starts_with("jdbc:mysql:")
    }
    fn namespace_kind(&self) -> NamespaceKind {
        NamespaceKind::Catalog
    }
    fn quote_identifier(&self, ident: &str) -> String {
        format!("`{}`", ident.replace('`', "``"))
    }
    fn cast_to_text(&self, expr: &str) -> String {
        format!("CAST({expr} AS CHAR)")
    }
    fn ddl_commits_implicitly(&self) -> bool {
        true
    }
    fn literal(&self, val: &CellValue) -> String {
        mysql_literal(val)
    }
    fn script_literal(&self, val: &CellValue) -> String {
        mysql_script_literal(val)
    }
    fn capabilities(&self) -> DialectCapabilities {
        DialectCapabilities {
            table_browse: true,
            table_edit: true,
            table_design: true,
            explain: true,
            native_backup_methods: vec!["SQL".into(), "MYSQLDUMP".into()],
            native_restore_methods: vec!["SQL".into(), "MYSQL".into()],
            schema_objects: SchemaObjectCapabilities::mysql(),
        }
    }
    fn create_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_create_table_sql(self, ns, table, design, true)
    }
    fn alter_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        original: &ObjectDetail,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_alter_table_sql(self, ns, table, original, design, true, "MODIFY COLUMN")
    }
    fn import_conflict_style(
        &self,
        mode: ImportConflictMode,
        cols: &[String],
        keys: &[String],
    ) -> Option<ImportConflictStyle> {
        mysql_conflict_style(self, mode, cols, keys)
    }
    fn active_sessions_sql(&self) -> Option<&'static str> {
        Some(
            "SELECT ID AS session_id, USER AS session_user, HOST AS session_host, DB AS session_database, \
              STATE AS session_state, COMMAND AS session_command, TIME AS duration_seconds, INFO AS session_sql \
              FROM information_schema.PROCESSLIST WHERE ID <> CONNECTION_ID() ORDER BY TIME DESC",
        )
    }
    fn blocking_sessions_sql(&self) -> Option<&'static str> {
        Some(
            "SELECT waiting_pid AS blocked_session_id, blocking_pid AS blocking_session_id, \
              locked_table AS wait_object, wait_age_secs AS wait_seconds, waiting_query AS blocked_sql \
              FROM sys.innodb_lock_waits",
        )
    }
    fn supports_kill_session(&self) -> bool {
        true
    }
    fn kill_session_sql(&self, session_id: &str) -> Option<String> {
        session_id
            .trim()
            .parse::<u64>()
            .ok()
            .map(|id| format!("KILL {id}"))
    }
    fn schema_objects(&self) -> &dyn SchemaObjectSql {
        &MYSQL_OBJECT_SQL
    }
}

// ============================================================================
// 2. MariaDB
// ============================================================================
pub struct MariaDbDialect;

impl DatabaseDialect for MariaDbDialect {
    fn db_type(&self) -> DbType {
        DbType::MariaDb
    }
    fn supports(&self, db_type: DbType, jdbc_url: &str) -> bool {
        db_type == DbType::MariaDb || jdbc_url.to_ascii_lowercase().starts_with("jdbc:mariadb:")
    }
    fn namespace_kind(&self) -> NamespaceKind {
        NamespaceKind::Catalog
    }
    fn quote_identifier(&self, ident: &str) -> String {
        format!("`{}`", ident.replace('`', "``"))
    }
    fn cast_to_text(&self, expr: &str) -> String {
        format!("CAST({expr} AS CHAR)")
    }
    fn ddl_commits_implicitly(&self) -> bool {
        true
    }
    fn literal(&self, val: &CellValue) -> String {
        mysql_literal(val)
    }
    fn script_literal(&self, val: &CellValue) -> String {
        mysql_script_literal(val)
    }
    fn capabilities(&self) -> DialectCapabilities {
        DialectCapabilities {
            table_browse: true,
            table_edit: true,
            table_design: true,
            explain: true,
            native_backup_methods: vec!["SQL".into(), "MYSQLDUMP".into()],
            native_restore_methods: vec!["SQL".into(), "MYSQL".into()],
            schema_objects: SchemaObjectCapabilities::mariadb(),
        }
    }
    fn create_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_create_table_sql(self, ns, table, design, true)
    }
    fn alter_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        original: &ObjectDetail,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_alter_table_sql(self, ns, table, original, design, true, "MODIFY COLUMN")
    }
    fn import_conflict_style(
        &self,
        mode: ImportConflictMode,
        cols: &[String],
        keys: &[String],
    ) -> Option<ImportConflictStyle> {
        mysql_conflict_style(self, mode, cols, keys)
    }
    fn active_sessions_sql(&self) -> Option<&'static str> {
        MySqlDialect.active_sessions_sql()
    }
    fn blocking_sessions_sql(&self) -> Option<&'static str> {
        Some(
            "SELECT r.trx_mysql_thread_id AS blocked_session_id, b.trx_mysql_thread_id AS blocking_session_id, \
              r.trx_requested_lock_id AS wait_object, TIMESTAMPDIFF(SECOND, r.trx_wait_started, NOW()) AS wait_seconds, \
              r.trx_query AS blocked_sql \
              FROM information_schema.INNODB_LOCK_WAITS w \
              JOIN information_schema.INNODB_TRX r ON r.trx_id = w.requesting_trx_id \
              JOIN information_schema.INNODB_TRX b ON b.trx_id = w.blocking_trx_id",
        )
    }
    fn supports_kill_session(&self) -> bool {
        true
    }
    fn kill_session_sql(&self, session_id: &str) -> Option<String> {
        session_id
            .trim()
            .parse::<u64>()
            .ok()
            .map(|id| format!("KILL {id}"))
    }
    fn schema_objects(&self) -> &dyn SchemaObjectSql {
        &MARIADB_OBJECT_SQL
    }
}

// ============================================================================
// 3. OceanBase (MySQL mode)
// ============================================================================
pub struct OceanBaseMySqlDialect;

impl DatabaseDialect for OceanBaseMySqlDialect {
    fn db_type(&self) -> DbType {
        DbType::OceanBaseMySql
    }
    fn supports(&self, db_type: DbType, jdbc_url: &str) -> bool {
        db_type == DbType::OceanBaseMySql
            || (db_type != DbType::OceanBaseOracle
                && jdbc_url.to_ascii_lowercase().starts_with("jdbc:oceanbase:")
                && !jdbc_url
                    .to_ascii_lowercase()
                    .contains("compatiblemode=oracle"))
    }
    fn namespace_kind(&self) -> NamespaceKind {
        NamespaceKind::Catalog
    }
    fn quote_identifier(&self, ident: &str) -> String {
        format!("`{}`", ident.replace('`', "``"))
    }
    fn cast_to_text(&self, expr: &str) -> String {
        format!("CAST({expr} AS CHAR)")
    }
    fn ddl_commits_implicitly(&self) -> bool {
        true
    }
    fn literal(&self, val: &CellValue) -> String {
        mysql_literal(val)
    }
    fn script_literal(&self, val: &CellValue) -> String {
        mysql_script_literal(val)
    }
    fn capabilities(&self) -> DialectCapabilities {
        DialectCapabilities {
            table_browse: true,
            table_edit: true,
            table_design: true,
            explain: true,
            native_backup_methods: vec!["SQL".into()],
            native_restore_methods: vec!["SQL".into()],
            schema_objects: SchemaObjectCapabilities::mysql(),
        }
    }
    fn create_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_create_table_sql(self, ns, table, design, true)
    }
    fn alter_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        original: &ObjectDetail,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_alter_table_sql(self, ns, table, original, design, true, "MODIFY COLUMN")
    }
    fn import_conflict_style(
        &self,
        mode: ImportConflictMode,
        cols: &[String],
        keys: &[String],
    ) -> Option<ImportConflictStyle> {
        mysql_conflict_style(self, mode, cols, keys)
    }
    fn active_sessions_sql(&self) -> Option<&'static str> {
        MySqlDialect.active_sessions_sql()
    }
    fn supports_kill_session(&self) -> bool {
        true
    }
    fn kill_session_sql(&self, session_id: &str) -> Option<String> {
        MySqlDialect.kill_session_sql(session_id)
    }
    fn schema_objects(&self) -> &dyn SchemaObjectSql {
        &MYSQL_OBJECT_SQL
    }
}

// ============================================================================
// 4. Oracle
// ============================================================================
pub struct OracleDialect;

impl OracleDialect {
    const PAGE_ROW_COL: &'static str = "DBADMIN_PAGE_RN";
}

impl DatabaseDialect for OracleDialect {
    fn db_type(&self) -> DbType {
        DbType::Oracle
    }
    fn supports(&self, db_type: DbType, jdbc_url: &str) -> bool {
        db_type == DbType::Oracle || jdbc_url.to_ascii_lowercase().starts_with("jdbc:oracle:")
    }
    fn fold_unquoted_identifier(&self, ident: &str) -> String {
        ident.to_ascii_uppercase()
    }
    fn cast_to_text(&self, expr: &str) -> String {
        format!("TO_CHAR({expr})")
    }
    fn supports_multi_row_values(&self) -> bool {
        false
    }
    fn supports_insert_all(&self) -> bool {
        true
    }
    fn ddl_commits_implicitly(&self) -> bool {
        true
    }
    fn pagination_helper_column(&self) -> Option<&'static str> {
        Some(Self::PAGE_ROW_COL)
    }
    fn page_query(&self, base_sql: &str, limit: usize, offset: usize) -> String {
        let clean = lex::prepare_appendable_sql(base_sql, self.db_type());
        let upper = offset.saturating_add(limit);
        format!(
            "SELECT * FROM (SELECT dbadmin_page_source.*, ROWNUM {} FROM ({clean}) dbadmin_page_source WHERE ROWNUM <= {upper}) WHERE {} > {offset}",
            Self::PAGE_ROW_COL,
            Self::PAGE_ROW_COL
        )
    }
    fn explain_sql(&self, sql: &str) -> Option<String> {
        Some(format!(
            "EXPLAIN PLAN FOR {}",
            sql.trim().trim_end_matches(';')
        ))
    }
    fn explain_plan_prepare_sql(&self, statement_id: &str, sql: &str) -> Option<String> {
        let sid = statement_id.replace('\'', "''");
        Some(format!(
            "EXPLAIN PLAN SET STATEMENT_ID = '{sid}' FOR {}",
            sql.trim().trim_end_matches(';')
        ))
    }
    fn explain_plan_fetch_sql(&self, statement_id: &str) -> Option<String> {
        let sid = statement_id.replace('\'', "''");
        Some(format!(
            "SELECT PLAN_TABLE_OUTPUT FROM TABLE(DBMS_XPLAN.DISPLAY('PLAN_TABLE', '{sid}', 'ALL'))"
        ))
    }
    fn explain_plan_cleanup_sql(&self, statement_id: &str) -> Option<String> {
        let sid = statement_id.replace('\'', "''");
        Some(format!(
            "DELETE FROM PLAN_TABLE WHERE STATEMENT_ID = '{sid}'"
        ))
    }
    fn script_temporal_literal(&self, iso_text: &str) -> String {
        zql_core::sql_export::format_oracle_temporal_literal(iso_text)
    }
    fn script_binary_literal(&self, bytes: &[u8]) -> String {
        format!(
            "HEXTORAW('{}')",
            zql_core::sql_export::encode_hex_upper(bytes)
        )
    }
    fn capabilities(&self) -> DialectCapabilities {
        DialectCapabilities {
            table_browse: true,
            table_edit: true,
            table_design: true,
            explain: true,
            native_backup_methods: vec!["SQL".into(), "ORACLE_EXP".into()],
            native_restore_methods: vec!["SQL".into(), "ORACLE_IMP".into()],
            schema_objects: SchemaObjectCapabilities::oracle_family(),
        }
    }
    fn create_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_create_table_sql(self, ns, table, design, false)
    }
    fn alter_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        original: &ObjectDetail,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_alter_table_sql(self, ns, table, original, design, false, "MODIFY")
    }
    fn active_sessions_sql(&self) -> Option<&'static str> {
        Some(
            "SELECT s.SID || ',' || s.SERIAL# AS session_id, s.USERNAME AS session_user, s.MACHINE AS session_host, \
              s.SCHEMANAME AS session_database, s.STATUS AS session_state, s.PROGRAM AS session_command, \
              s.LAST_CALL_ET AS duration_seconds, q.SQL_TEXT AS session_sql \
              FROM V$SESSION s LEFT JOIN V$SQL q ON q.SQL_ID = s.SQL_ID AND q.CHILD_NUMBER = s.SQL_CHILD_NUMBER \
              WHERE s.TYPE = 'USER' AND s.SID <> SYS_CONTEXT('USERENV','SID') ORDER BY s.LAST_CALL_ET DESC",
        )
    }
    fn blocking_sessions_sql(&self) -> Option<&'static str> {
        Some(
            "SELECT s.SID || ',' || s.SERIAL# AS blocked_session_id, \
              b.SID || ',' || b.SERIAL# AS blocking_session_id, \
              CASE WHEN o.OBJECT_NAME IS NOT NULL THEN o.OWNER || '.' || o.OBJECT_NAME ELSE s.EVENT END AS wait_object, \
              s.SECONDS_IN_WAIT AS wait_seconds, q.SQL_TEXT AS blocked_sql \
              FROM V$SESSION s JOIN V$SESSION b ON b.SID = s.BLOCKING_SESSION \
              LEFT JOIN ALL_OBJECTS o ON o.OBJECT_ID = s.ROW_WAIT_OBJ# \
              LEFT JOIN V$SQL q ON q.SQL_ID = s.SQL_ID AND q.CHILD_NUMBER = s.SQL_CHILD_NUMBER \
              WHERE s.BLOCKING_SESSION IS NOT NULL AND s.BLOCKING_SESSION_STATUS = 'VALID'",
        )
    }
    fn supports_kill_session(&self) -> bool {
        true
    }
    fn kill_session_sql(&self, session_id: &str) -> Option<String> {
        let trimmed = session_id.trim();
        let (sid, serial) = trimmed.split_once(',')?;
        sid.trim().parse::<u64>().ok()?;
        serial.trim().parse::<u64>().ok()?;
        Some(format!(
            "ALTER SYSTEM KILL SESSION '{},{}' IMMEDIATE",
            sid.trim(),
            serial.trim()
        ))
    }
    fn compilation_errors_sql(&self) -> Option<&'static str> {
        Some(
            "SELECT LINE AS line, POSITION AS position, TEXT AS text FROM ALL_ERRORS \
              WHERE UPPER(OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) \
              AND UPPER(NAME) = UPPER(?) AND TYPE = ? ORDER BY SEQUENCE",
        )
    }
    fn routine_output_enable_sql(&self) -> Option<&'static str> {
        Some("BEGIN DBMS_OUTPUT.ENABLE(1000000); END;")
    }
    fn routine_output_fetch_call(&self) -> Option<&'static str> {
        Some("{call DBMS_OUTPUT.GET_LINE(?, ?)}")
    }
    fn schema_objects(&self) -> &dyn SchemaObjectSql {
        &ORACLE_OBJECT_SQL
    }
}

// ============================================================================
// 5. OceanBase (Oracle mode)
// ============================================================================
pub struct OceanBaseOracleDialect;

impl DatabaseDialect for OceanBaseOracleDialect {
    fn db_type(&self) -> DbType {
        DbType::OceanBaseOracle
    }
    fn supports(&self, db_type: DbType, jdbc_url: &str) -> bool {
        db_type == DbType::OceanBaseOracle
            || (jdbc_url.to_ascii_lowercase().starts_with("jdbc:oceanbase:")
                && jdbc_url
                    .to_ascii_lowercase()
                    .contains("compatiblemode=oracle"))
    }
    fn fold_unquoted_identifier(&self, ident: &str) -> String {
        OracleDialect.fold_unquoted_identifier(ident)
    }
    fn cast_to_text(&self, expr: &str) -> String {
        OracleDialect.cast_to_text(expr)
    }
    fn supports_multi_row_values(&self) -> bool {
        false
    }
    fn supports_insert_all(&self) -> bool {
        true
    }
    fn ddl_commits_implicitly(&self) -> bool {
        true
    }
    fn pagination_helper_column(&self) -> Option<&'static str> {
        OracleDialect.pagination_helper_column()
    }
    fn page_query(&self, base_sql: &str, limit: usize, offset: usize) -> String {
        OracleDialect.page_query(base_sql, limit, offset)
    }
    fn explain_sql(&self, sql: &str) -> Option<String> {
        // R-03: OceanBase Oracle mode uses native `EXPLAIN <sql>` rather than Oracle PLAN_TABLE / DBMS_XPLAN.
        Some(format!("EXPLAIN {}", sql.trim().trim_end_matches(';')))
    }
    fn explain_plan_prepare_sql(&self, _statement_id: &str, _sql: &str) -> Option<String> {
        None
    }
    fn explain_plan_fetch_sql(&self, _statement_id: &str) -> Option<String> {
        None
    }
    fn explain_plan_cleanup_sql(&self, _statement_id: &str) -> Option<String> {
        None
    }
    fn script_temporal_literal(&self, iso_text: &str) -> String {
        OracleDialect.script_temporal_literal(iso_text)
    }
    fn script_binary_literal(&self, bytes: &[u8]) -> String {
        OracleDialect.script_binary_literal(bytes)
    }
    fn capabilities(&self) -> DialectCapabilities {
        DialectCapabilities {
            table_browse: true,
            table_edit: true,
            table_design: true,
            explain: true,
            native_backup_methods: vec!["SQL".into()],
            native_restore_methods: vec!["SQL".into()],
            schema_objects: SchemaObjectCapabilities::oracle_family(),
        }
    }
    fn create_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        OracleDialect.create_table_sql(ns, table, design)
    }
    fn alter_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        original: &ObjectDetail,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        OracleDialect.alter_table_sql(ns, table, original, design)
    }
    fn active_sessions_sql(&self) -> Option<&'static str> {
        OracleDialect.active_sessions_sql()
    }
    fn blocking_sessions_sql(&self) -> Option<&'static str> {
        OracleDialect.blocking_sessions_sql()
    }
    fn supports_kill_session(&self) -> bool {
        true
    }
    fn kill_session_sql(&self, session_id: &str) -> Option<String> {
        OracleDialect.kill_session_sql(session_id)
    }
    fn compilation_errors_sql(&self) -> Option<&'static str> {
        OracleDialect.compilation_errors_sql()
    }
    fn routine_output_enable_sql(&self) -> Option<&'static str> {
        OracleDialect.routine_output_enable_sql()
    }
    fn routine_output_fetch_call(&self) -> Option<&'static str> {
        OracleDialect.routine_output_fetch_call()
    }
    fn schema_objects(&self) -> &dyn SchemaObjectSql {
        &ORACLE_OBJECT_SQL
    }
}

// ============================================================================
// 6. Dameng (DM)
// ============================================================================
pub struct DamengDialect;

impl DatabaseDialect for DamengDialect {
    fn db_type(&self) -> DbType {
        DbType::Dameng
    }
    fn supports(&self, db_type: DbType, jdbc_url: &str) -> bool {
        db_type == DbType::Dameng || jdbc_url.to_ascii_lowercase().starts_with("jdbc:dm:")
    }
    fn fold_unquoted_identifier(&self, ident: &str) -> String {
        ident.to_ascii_uppercase()
    }
    fn cast_to_text(&self, expr: &str) -> String {
        format!("TO_CHAR({expr})")
    }
    fn supports_multi_row_values(&self) -> bool {
        false
    }
    fn supports_insert_all(&self) -> bool {
        true
    }
    fn ddl_commits_implicitly(&self) -> bool {
        true
    }
    fn script_temporal_literal(&self, iso_text: &str) -> String {
        OracleDialect.script_temporal_literal(iso_text)
    }
    fn script_binary_literal(&self, bytes: &[u8]) -> String {
        OracleDialect.script_binary_literal(bytes)
    }
    fn explain_sql(&self, sql: &str) -> Option<String> {
        Some(format!("EXPLAIN FOR {}", sql.trim().trim_end_matches(';')))
    }
    fn capabilities(&self) -> DialectCapabilities {
        DialectCapabilities {
            table_browse: true,
            table_edit: true,
            table_design: true,
            explain: true,
            native_backup_methods: vec!["SQL".into()],
            native_restore_methods: vec!["SQL".into()],
            schema_objects: SchemaObjectCapabilities::oracle_family(),
        }
    }
    fn create_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_create_table_sql(self, ns, table, design, false)
    }
    fn alter_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        original: &ObjectDetail,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_alter_table_sql(self, ns, table, original, design, false, "MODIFY")
    }
    fn schema_objects(&self) -> &dyn SchemaObjectSql {
        &ORACLE_OBJECT_SQL
    }
}

// ============================================================================
// 7. PostgreSQL
// ============================================================================
pub struct PostgreSqlDialect;

impl DatabaseDialect for PostgreSqlDialect {
    fn db_type(&self) -> DbType {
        DbType::PostgreSql
    }
    fn supports(&self, db_type: DbType, jdbc_url: &str) -> bool {
        db_type == DbType::PostgreSql
            || jdbc_url
                .to_ascii_lowercase()
                .starts_with("jdbc:postgresql:")
            || jdbc_url.to_ascii_lowercase().starts_with("postgres://")
            || jdbc_url.to_ascii_lowercase().starts_with("postgresql://")
    }
    fn fold_unquoted_identifier(&self, ident: &str) -> String {
        ident.to_ascii_lowercase()
    }
    fn cast_to_text(&self, expr: &str) -> String {
        format!("CAST({expr} AS TEXT)")
    }
    fn script_binary_literal(&self, bytes: &[u8]) -> String {
        format!(
            "E'\\\\x{}'::bytea",
            zql_core::sql_export::encode_hex_upper(bytes)
        )
    }
    fn capabilities(&self) -> DialectCapabilities {
        DialectCapabilities {
            table_browse: true,
            table_edit: true,
            table_design: true,
            explain: true,
            native_backup_methods: vec!["SQL".into(), "PG_DUMP".into()],
            native_restore_methods: vec!["SQL".into(), "PG_RESTORE".into()],
            schema_objects: SchemaObjectCapabilities::postgresql(),
        }
    }
    fn create_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_create_table_sql(self, ns, table, design, false)
    }
    fn alter_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        original: &ObjectDetail,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_alter_table_sql(self, ns, table, original, design, false, "ALTER COLUMN")
    }
    fn import_conflict_style(
        &self,
        mode: ImportConflictMode,
        cols: &[String],
        keys: &[String],
    ) -> Option<ImportConflictStyle> {
        match mode {
            ImportConflictMode::Insert => Some(ImportConflictStyle::plain()),
            ImportConflictMode::Skip => Some(ImportConflictStyle::new(
                "INSERT INTO",
                "ON CONFLICT DO NOTHING",
            )),
            ImportConflictMode::Upsert => {
                if keys.is_empty() {
                    return None;
                }
                let conflict_cols = keys
                    .iter()
                    .map(|k| self.quote_identifier(k))
                    .collect::<Vec<_>>()
                    .join(", ");
                let key_set: HashSet<String> = keys.iter().map(|k| k.to_lowercase()).collect();
                let updates: Vec<String> = cols
                    .iter()
                    .filter(|c| !key_set.contains(&c.to_lowercase()))
                    .map(|c| {
                        let q = self.quote_identifier(c);
                        format!("{q} = EXCLUDED.{q}")
                    })
                    .collect();
                if updates.is_empty() {
                    Some(ImportConflictStyle::new(
                        "INSERT INTO",
                        format!("ON CONFLICT ({conflict_cols}) DO NOTHING"),
                    ))
                } else {
                    Some(ImportConflictStyle::new(
                        "INSERT INTO",
                        format!(
                            "ON CONFLICT ({conflict_cols}) DO UPDATE SET {}",
                            updates.join(", ")
                        ),
                    ))
                }
            }
        }
    }
    fn active_sessions_sql(&self) -> Option<&'static str> {
        Some(
            "SELECT pid AS session_id, usename AS session_user, client_addr::text AS session_host, \
              datname AS session_database, state AS session_state, backend_type AS session_command, \
              EXTRACT(EPOCH FROM (now() - query_start))::bigint AS duration_seconds, query AS session_sql \
              FROM pg_stat_activity WHERE pid <> pg_backend_pid() ORDER BY duration_seconds DESC NULLS LAST",
        )
    }
    fn blocking_sessions_sql(&self) -> Option<&'static str> {
        Some(
            "SELECT blocked.pid AS blocked_session_id, blocking.pid AS blocking_session_id, \
              blocked.wait_event_type || COALESCE(':' || blocked.wait_event, '') AS wait_object, \
              EXTRACT(EPOCH FROM (now() - blocked.query_start))::bigint AS wait_seconds, \
              blocked.query AS blocked_sql \
              FROM pg_stat_activity blocked \
              JOIN pg_stat_activity blocking ON blocking.pid = ANY(pg_blocking_pids(blocked.pid))",
        )
    }
    fn supports_kill_session(&self) -> bool {
        true
    }
    fn kill_session_sql(&self, session_id: &str) -> Option<String> {
        session_id
            .trim()
            .parse::<i64>()
            .ok()
            .map(|pid| format!("SELECT pg_terminate_backend({pid})"))
    }
    fn schema_objects(&self) -> &dyn SchemaObjectSql {
        &POSTGRESQL_OBJECT_SQL
    }
}

// ============================================================================
// 8. SQL Server
// ============================================================================
pub struct SqlServerDialect;

impl DatabaseDialect for SqlServerDialect {
    fn db_type(&self) -> DbType {
        DbType::SqlServer
    }
    fn supports(&self, db_type: DbType, jdbc_url: &str) -> bool {
        db_type == DbType::SqlServer || jdbc_url.to_ascii_lowercase().starts_with("jdbc:sqlserver:")
    }
    fn quote_identifier(&self, ident: &str) -> String {
        format!("[{}]", ident.replace(']', "]]"))
    }
    fn supports_column_comments(&self) -> bool {
        true
    }
    fn supports_cte_result_pushdown(&self) -> bool {
        false
    }
    fn result_pushdown_source(&self, sql: &str) -> String {
        let clean = lex::prepare_appendable_sql(sql, self.db_type());
        if sqlserver_bare_order_by_offset(&clean).is_some() {
            let sep = if clean.ends_with('\n') { "" } else { "\n" };
            format!("{clean}{sep}OFFSET 0 ROWS")
        } else {
            clean
        }
    }
    fn cast_to_text(&self, expr: &str) -> String {
        format!("CAST({expr} AS NVARCHAR(MAX))")
    }
    fn literal(&self, val: &CellValue) -> String {
        sqlserver_literal(val)
    }
    fn script_literal(&self, val: &CellValue) -> String {
        sqlserver_literal(val)
    }
    fn script_binary_literal(&self, bytes: &[u8]) -> String {
        format!("0x{}", zql_core::sql_export::encode_hex_upper(bytes))
    }
    fn script_statement_separator(&self) -> &'static str {
        "\nGO"
    }
    fn page_query(&self, base_sql: &str, limit: usize, offset: usize) -> String {
        let clean = lex::prepare_appendable_sql(base_sql, self.db_type());
        let (is_cte, has_order_by, needs_wrap) = mssql_page_flags(&clean);
        if limit == 0 {
            // SQL Server rejects `FETCH NEXT 0 ROWS ONLY` (Error 10744).
            return if is_cte {
                let sep = if clean.ends_with('\n') { "" } else { " " };
                let ordered = if has_order_by {
                    clean
                } else {
                    format!("{clean}{sep}ORDER BY (SELECT NULL)")
                };
                format!("{ordered} OFFSET 9223372036854775807 ROWS")
            } else {
                let derived = self.result_pushdown_source(&clean);
                format!("SELECT * FROM ({derived}) zql_page WHERE 1 = 0")
            };
        }
        if needs_wrap {
            let derived = self.result_pushdown_source(&clean);
            format!(
                "SELECT * FROM ({derived}) zql_page ORDER BY (SELECT NULL) OFFSET {offset} ROWS FETCH NEXT {limit} ROWS ONLY"
            )
        } else {
            let sep = if clean.ends_with('\n') { "" } else { " " };
            let ordered = if has_order_by {
                clean
            } else {
                format!("{clean}{sep}ORDER BY (SELECT NULL)")
            };
            let sep2 = if ordered.ends_with('\n') { "" } else { " " };
            format!("{ordered}{sep2}OFFSET {offset} ROWS FETCH NEXT {limit} ROWS ONLY")
        }
    }
    fn explain_sql(&self, sql: &str) -> Option<String> {
        let clean = sql.trim().trim_end_matches(';');
        Some(format!(
            "SET STATISTICS XML ON;\n{clean};\nSET STATISTICS XML OFF;"
        ))
    }
    fn explain_setup_sql(&self) -> Option<&'static str> {
        Some("SET SHOWPLAN_XML ON")
    }
    fn explain_teardown_sql(&self) -> Option<&'static str> {
        Some("SET SHOWPLAN_XML OFF")
    }
    fn capabilities(&self) -> DialectCapabilities {
        DialectCapabilities {
            table_browse: true,
            table_edit: true,
            table_design: true,
            explain: true,
            native_backup_methods: vec!["SQL".into()],
            native_restore_methods: vec!["SQL".into()],
            schema_objects: SchemaObjectCapabilities::sqlserver(),
        }
    }
    fn create_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_create_table_sql(self, ns, table, design, false)
    }
    fn alter_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        original: &ObjectDetail,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_alter_table_sql(self, ns, table, original, design, false, "ALTER COLUMN")
    }
    fn rename_table_sql(&self, ns: Option<&str>, old: &str, new: &str) -> String {
        let full = self.qualified_name(ns, old);
        format!(
            "EXEC sp_rename {}, {}",
            quote_mssql_nstr(&full),
            quote_mssql_nstr(new)
        )
    }
    fn schema_objects(&self) -> &dyn SchemaObjectSql {
        &SQLSERVER_OBJECT_SQL
    }
}

// ============================================================================
// 9. SQLite
// ============================================================================
pub struct SqliteDialect;

impl DatabaseDialect for SqliteDialect {
    fn db_type(&self) -> DbType {
        DbType::Sqlite
    }
    fn supports(&self, db_type: DbType, jdbc_url: &str) -> bool {
        db_type == DbType::Sqlite || jdbc_url.to_ascii_lowercase().starts_with("jdbc:sqlite:")
    }
    fn supports_column_comments(&self) -> bool {
        false
    }
    fn cast_to_text(&self, expr: &str) -> String {
        format!("CAST({expr} AS TEXT)")
    }
    fn explain_sql(&self, sql: &str) -> Option<String> {
        Some(format!("EXPLAIN QUERY PLAN {sql}"))
    }
    fn capabilities(&self) -> DialectCapabilities {
        DialectCapabilities {
            table_browse: true,
            table_edit: true,
            table_design: true,
            explain: true,
            native_backup_methods: vec!["SQL".into()],
            native_restore_methods: vec!["SQL".into()],
            schema_objects: SchemaObjectCapabilities::sqlite(),
        }
    }
    fn create_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_create_table_sql(self, ns, table, design, false)
    }
    fn alter_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        original: &ObjectDetail,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_alter_table_sql(self, ns, table, original, design, false, "ALTER COLUMN")
    }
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
        let idx_ident = self.qualified_name(ns, index_name);
        let table_ident = self.quote_identifier(table);
        format!("CREATE {unique_kw}INDEX {idx_ident} ON {table_ident} ({cols})")
    }
    fn import_conflict_style(
        &self,
        mode: ImportConflictMode,
        cols: &[String],
        keys: &[String],
    ) -> Option<ImportConflictStyle> {
        match mode {
            ImportConflictMode::Insert => Some(ImportConflictStyle::plain()),
            ImportConflictMode::Skip => Some(ImportConflictStyle::new("INSERT OR IGNORE INTO", "")),
            ImportConflictMode::Upsert => PostgreSqlDialect.import_conflict_style(mode, cols, keys),
        }
    }
    fn schema_objects(&self) -> &dyn SchemaObjectSql {
        &SQLITE_OBJECT_SQL
    }
}

// ============================================================================
// 10. ClickHouse
// ============================================================================
pub struct ClickHouseDialect;

impl DatabaseDialect for ClickHouseDialect {
    fn db_type(&self) -> DbType {
        DbType::ClickHouse
    }
    fn supports(&self, db_type: DbType, jdbc_url: &str) -> bool {
        db_type == DbType::ClickHouse
            || jdbc_url
                .to_ascii_lowercase()
                .starts_with("jdbc:clickhouse:")
    }
    fn quote_identifier(&self, ident: &str) -> String {
        format!("`{}`", ident.replace('`', "``"))
    }
    fn supports_column_comments(&self) -> bool {
        true
    }
    fn cast_to_text(&self, expr: &str) -> String {
        format!("toString({expr})")
    }
    fn literal(&self, val: &CellValue) -> String {
        mysql_literal(val)
    }
    fn script_literal(&self, val: &CellValue) -> String {
        mysql_literal(val)
    }
    fn script_binary_literal(&self, bytes: &[u8]) -> String {
        format!("unhex('{}')", zql_core::sql_export::encode_hex_upper(bytes))
    }
    fn ddl_commits_implicitly(&self) -> bool {
        true
    }
    fn supports_transactions(&self) -> bool {
        false
    }
    fn capabilities(&self) -> DialectCapabilities {
        DialectCapabilities {
            table_browse: true,
            table_edit: false,
            table_design: false,
            explain: true,
            native_backup_methods: vec!["SQL".into()],
            native_restore_methods: vec!["SQL".into()],
            schema_objects: SchemaObjectCapabilities::clickhouse(),
        }
    }
    fn create_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        if design.columns.is_empty() {
            return Err(ZqlError::bad_request(
                crate::i18n::DialectMsg::AtLeastOneColumnRequired.text(),
            ));
        }
        let qualified = self.qualified_name(ns, table);
        let parts: Vec<String> = design
            .columns
            .iter()
            .map(|c| {
                let mut def = format!("{} {}", self.quote_identifier(&c.name), c.type_name.trim());
                if let Some(d) = c
                    .default_value
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    def.push_str(" DEFAULT ");
                    def.push_str(d);
                }
                if let Some(comment) = c.remarks.as_deref().filter(|r| !r.is_empty()) {
                    def.push_str(" COMMENT ");
                    def.push_str(&quote_sql_str_for(DbType::ClickHouse, comment));
                }
                def
            })
            .collect();
        let pks: Vec<String> = design
            .columns
            .iter()
            .filter(|c| c.primary_key)
            .map(|c| self.quote_identifier(&c.name))
            .collect();
        let engine_clause = if pks.is_empty() {
            "ENGINE = MergeTree() ORDER BY tuple()".to_string()
        } else {
            let pk_list = pks.join(", ");
            format!("ENGINE = MergeTree() PRIMARY KEY ({pk_list}) ORDER BY ({pk_list})")
        };
        Ok(vec![format!(
            "CREATE TABLE {qualified} (\n  {}\n) {engine_clause}",
            parts.join(",\n  ")
        )])
    }
    fn alter_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        original: &ObjectDetail,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_alter_table_sql(self, ns, table, original, design, false, "MODIFY COLUMN")
    }
    fn schema_objects(&self) -> &dyn SchemaObjectSql {
        &CLICKHOUSE_OBJECT_SQL
    }
}

// ============================================================================
// 11. H2
// ============================================================================
pub struct H2Dialect;

impl DatabaseDialect for H2Dialect {
    fn db_type(&self) -> DbType {
        DbType::H2
    }
    fn supports(&self, db_type: DbType, jdbc_url: &str) -> bool {
        db_type == DbType::H2 || jdbc_url.to_ascii_lowercase().starts_with("jdbc:h2:")
    }
    fn fold_unquoted_identifier(&self, ident: &str) -> String {
        ident.to_ascii_uppercase()
    }
    fn ddl_commits_implicitly(&self) -> bool {
        true
    }
    fn capabilities(&self) -> DialectCapabilities {
        DialectCapabilities {
            table_browse: true,
            table_edit: true,
            table_design: true,
            explain: true,
            native_backup_methods: vec!["SQL".into()],
            native_restore_methods: vec!["SQL".into()],
            schema_objects: SchemaObjectCapabilities::h2(),
        }
    }
    fn create_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_create_table_sql(self, ns, table, design, false)
    }
    fn alter_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        original: &ObjectDetail,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_alter_table_sql(self, ns, table, original, design, false, "ALTER COLUMN")
    }
    fn import_conflict_style(
        &self,
        mode: ImportConflictMode,
        _cols: &[String],
        keys: &[String],
    ) -> Option<ImportConflictStyle> {
        match mode {
            ImportConflictMode::Insert => Some(ImportConflictStyle::plain()),
            ImportConflictMode::Upsert => {
                if keys.is_empty() {
                    return None;
                }
                let klist = keys
                    .iter()
                    .map(|k| self.quote_identifier(k))
                    .collect::<Vec<_>>()
                    .join(", ");
                Some(ImportConflictStyle::with_values(
                    "MERGE INTO",
                    format!("KEY ({klist}) VALUES"),
                    "",
                ))
            }
            ImportConflictMode::Skip => None,
        }
    }
    fn schema_objects(&self) -> &dyn SchemaObjectSql {
        &H2_OBJECT_SQL
    }
}

// ============================================================================
// 12. Default fallback
// ============================================================================
pub struct DefaultDialect;

impl DatabaseDialect for DefaultDialect {
    fn db_type(&self) -> DbType {
        DbType::H2
    }
    fn supports(&self, _db_type: DbType, _jdbc_url: &str) -> bool {
        true
    }
    fn supports_column_comments(&self) -> bool {
        false
    }
    fn capabilities(&self) -> DialectCapabilities {
        DialectCapabilities {
            table_browse: true,
            table_edit: true,
            table_design: false,
            explain: false,
            native_backup_methods: vec!["SQL".into()],
            native_restore_methods: vec!["SQL".into()],
            schema_objects: vec![],
        }
    }
    fn create_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_create_table_sql(self, ns, table, design, false)
    }
    fn alter_table_sql(
        &self,
        ns: Option<&str>,
        table: &str,
        original: &ObjectDetail,
        design: &TableDesignRequest,
    ) -> ZqlResult<Vec<String>> {
        common_alter_table_sql(self, ns, table, original, design, false, "ALTER COLUMN")
    }
}

/// Deterministic dialect registry matching ZQL's exact priority order.
pub struct DialectRegistry {
    dialects: Vec<Arc<dyn DatabaseDialect>>,
}

impl Default for DialectRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl DialectRegistry {
    pub fn new() -> Self {
        Self {
            dialects: vec![
                Arc::new(OceanBaseMySqlDialect),
                Arc::new(OceanBaseOracleDialect),
                Arc::new(OracleDialect),
                Arc::new(MariaDbDialect),
                Arc::new(MySqlDialect),
                Arc::new(DamengDialect),
                Arc::new(PostgreSqlDialect),
                Arc::new(SqlServerDialect),
                Arc::new(SqliteDialect),
                Arc::new(ClickHouseDialect),
                Arc::new(H2Dialect),
                Arc::new(DefaultDialect),
            ],
        }
    }

    pub fn dialect_for(&self, db_type: DbType, jdbc_url: &str) -> Arc<dyn DatabaseDialect> {
        // P2-3: Prefer exact explicit DbType match before URL prefix probing so e.g.
        // `(DbType::H2, "jdbc:postgresql://...")` routes to H2Dialect rather than PostgreSqlDialect.
        let real_count = self.dialects.len().saturating_sub(1);
        if let Some(exact) = self.dialects[..real_count]
            .iter()
            .find(|d| d.db_type() == db_type)
        {
            return Arc::clone(exact);
        }
        self.dialects
            .iter()
            .find(|d| d.supports(db_type, jdbc_url))
            .cloned()
            .expect("DefaultDialect always matches")
    }

    pub fn all_dialects(&self) -> &[Arc<dyn DatabaseDialect>] {
        &self.dialects
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::{ColumnInfo, IndexDesign, SchemaObjectKind};

    #[test]
    fn registry_priority_and_all_11_dialects() {
        let reg = DialectRegistry::new();
        assert_eq!(reg.all_dialects().len(), 12);

        for &db in DbType::ALL {
            let d = reg.dialect_for(db, db.default_url());
            assert_eq!(d.db_type(), db, "dialect mismatch for {db:?}");
        }

        // OceanBase Oracle URL resolves before Oracle/MySQL
        let ob_ora = reg.dialect_for(
            DbType::OceanBaseOracle,
            "jdbc:oceanbase://localhost:2881/demo?compatibleMode=oracle",
        );
        assert_eq!(ob_ora.db_type(), DbType::OceanBaseOracle);
        assert!(!ob_ora.supports_multi_row_values());
        assert!(ob_ora.compilation_errors_sql().is_some());
        assert!(ob_ora.routine_output_enable_sql().is_some());
    }

    #[test]
    fn pagination_and_cast_per_dialect() {
        let reg = DialectRegistry::new();
        let ora = reg.dialect_for(DbType::Oracle, "");
        let paged = ora.page_query("SELECT * FROM emp", 20, 40);
        assert!(paged.contains("ROWNUM <= 60") && paged.contains("> 40"));
        assert_eq!(ora.cast_to_text("amt"), "TO_CHAR(amt)");

        let mssql = reg.dialect_for(DbType::SqlServer, "");
        assert!(
            mssql
                .page_query("SELECT * FROM emp", 10, 5)
                .contains("ORDER BY (SELECT NULL) OFFSET 5 ROWS FETCH NEXT 10 ROWS ONLY")
        );
        assert_eq!(mssql.script_statement_separator(), "\nGO");
        assert!(mssql.supports_column_comments());

        let ch = reg.dialect_for(DbType::ClickHouse, "");
        assert_eq!(ch.cast_to_text("id"), "toString(id)");
    }

    #[test]
    fn mysql_modify_preserves_existing_comment_when_none_and_clears_when_empty() {
        let reg = DialectRegistry::new();
        let mysql = reg.dialect_for(DbType::MySql, "");
        let orig = ObjectDetail {
            schema_name: Some("demo".into()),
            name: "users".into(),
            object_type: "TABLE".into(),
            remarks: None,
            columns: vec![ColumnInfo {
                name: "email".into(),
                type_name: "VARCHAR(100)".into(),
                column_size: Some(100),
                decimal_digits: None,
                nullable: true,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: Some("用户邮箱".into()),
                extra: None,
                generated_expression: None,
            }],
            primary_keys: vec![],
            indexes: vec![],
            foreign_keys: vec![],
            incoming_foreign_keys: vec![],
            structure_version: "v1".into(),
        };

        // remarks == None -> preserves "用户邮箱" when changing type
        let design_preserve = TableDesignRequest {
            schema_name: Some("demo".into()),
            table_name: "users".into(),
            columns: vec![ColumnDesign {
                original_name: Some("email".into()),
                name: "email".into(),
                type_name: "VARCHAR(255)".into(),
                nullable: true,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
            }],
            indexes: vec![IndexDesign {
                original_name: None,
                name: "idx_email".into(),
                unique: true,
                columns: vec!["email".into()],
            }],
            expected_structure_version: None,
            production_confirmation: None,
        };
        let stmts = mysql
            .alter_table_sql(Some("demo"), "users", &orig, &design_preserve)
            .unwrap();
        assert!(stmts[0].contains("MODIFY COLUMN `email` VARCHAR(255) COMMENT '用户邮箱'"));
        assert!(stmts[1].contains("CREATE UNIQUE INDEX `idx_email`"));

        // remarks == Some("") -> clears comment
        let mut design_clear = design_preserve;
        design_clear.columns[0].remarks = Some(String::new());
        let stmts2 = mysql
            .alter_table_sql(Some("demo"), "users", &orig, &design_clear)
            .unwrap();
        assert!(!stmts2[0].contains("COMMENT '用户邮箱'"));
    }

    #[test]
    fn sqlite_rejects_column_comments_and_pg_emits_comment_on() {
        let reg = DialectRegistry::new();
        let design = TableDesignRequest {
            schema_name: Some("public".into()),
            table_name: "t".into(),
            columns: vec![ColumnDesign {
                original_name: None,
                name: "id".into(),
                type_name: "BIGINT".into(),
                nullable: false,
                default_value: None,
                primary_key: true,
                auto_increment: false,
                remarks: Some("主键".into()),
            }],
            indexes: vec![],
            expected_structure_version: None,
            production_confirmation: None,
        };
        let sqlite = reg.dialect_for(DbType::Sqlite, "");
        assert!(sqlite.create_table_sql(None, "t", &design).is_err());

        let pg = reg.dialect_for(DbType::PostgreSql, "");
        let stmts = pg.create_table_sql(Some("public"), "t", &design).unwrap();
        assert!(
            stmts
                .iter()
                .any(|s| s.contains("COMMENT ON COLUMN \"public\".\"t\".\"id\" IS '主键'"))
        );
        assert!(
            pg.schema_objects()
                .refresh_sql(Some("public"), "mv_sales")
                .unwrap()
                .contains("REFRESH MATERIALIZED VIEW")
        );
        assert!(
            pg.schema_objects()
                .list_sql(SchemaObjectKind::Procedure)
                .is_some()
        );
    }

    #[test]
    fn import_conflict_styles_and_kill_session() {
        let reg = DialectRegistry::new();
        let cols = vec!["id".into(), "name".into()];
        let keys = vec!["id".into()];

        let mysql = reg.dialect_for(DbType::MySql, "");
        assert_eq!(
            mysql
                .import_conflict_style(ImportConflictMode::Skip, &cols, &keys)
                .unwrap()
                .insert_keyword,
            "INSERT IGNORE INTO"
        );
        assert!(
            mysql
                .import_conflict_style(ImportConflictMode::Upsert, &cols, &keys)
                .unwrap()
                .conflict_clause
                .contains("ON DUPLICATE KEY UPDATE")
        );

        let pg = reg.dialect_for(DbType::PostgreSql, "");
        assert!(
            pg.import_conflict_style(ImportConflictMode::Upsert, &cols, &keys)
                .unwrap()
                .conflict_clause
                .contains("ON CONFLICT (\"id\") DO UPDATE SET \"name\" = EXCLUDED.\"name\"")
        );

        let ora = reg.dialect_for(DbType::Oracle, "");
        assert_eq!(
            ora.kill_session_sql("12,345").as_deref(),
            Some("ALTER SYSTEM KILL SESSION '12,345' IMMEDIATE")
        );
        assert_eq!(ora.kill_session_sql("bad"), None);

        let h2 = reg.dialect_for(DbType::H2, "");
        assert_eq!(
            h2.import_conflict_style(ImportConflictMode::Upsert, &cols, &keys)
                .unwrap()
                .insert_keyword,
            "MERGE INTO"
        );

        let maria = reg.dialect_for(DbType::MariaDb, "");
        assert!(
            maria
                .blocking_sessions_sql()
                .unwrap()
                .contains("INNODB_LOCK_WAITS")
        );
        assert!(
            maria
                .schema_objects()
                .list_sql(SchemaObjectKind::Sequence)
                .is_some()
        );
    }

    #[test]
    fn all_11_dialects_capabilities_and_object_templates() {
        let reg = DialectRegistry::new();
        for &db in DbType::ALL {
            let d = reg.dialect_for(db, db.default_url());
            let caps = d.capabilities();
            assert!(caps.table_browse);
            assert!(caps.explain);
            // Every dialect supports at least VIEW listing & template
            assert!(
                d.schema_objects()
                    .list_sql(SchemaObjectKind::View)
                    .is_some(),
                "{db:?} missing VIEW list_sql"
            );
            assert!(
                d.schema_objects()
                    .template_ddl(SchemaObjectKind::View, Some("s"), "v_test")
                    .is_some(),
                "{db:?} missing VIEW template"
            );
            assert!(
                d.schema_objects()
                    .drop_sql(SchemaObjectKind::View, Some("s"), "v_test")
                    .is_some(),
                "{db:?} missing VIEW drop_sql"
            );
        }
    }

    #[test]
    fn dialect_accurate_alter_table_for_mssql_oracle_and_sqlite() {
        let reg = DialectRegistry::new();
        let orig = ObjectDetail {
            schema_name: Some("dbo".into()),
            name: "users".into(),
            object_type: "TABLE".into(),
            remarks: None,
            columns: vec![zql_core::ColumnInfo {
                name: "old_name".into(),
                type_name: "VARCHAR(50)".into(),
                column_size: Some(50),
                decimal_digits: None,
                nullable: true,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            }],
            primary_keys: vec![],
            indexes: vec![],
            foreign_keys: vec![],
            incoming_foreign_keys: vec![],
            structure_version: "v1".into(),
        };
        let design = TableDesignRequest {
            schema_name: Some("dbo".into()),
            table_name: "users".into(),
            columns: vec![
                ColumnDesign {
                    original_name: Some("old_name".into()),
                    name: "full_name".into(),
                    type_name: "VARCHAR(120)".into(),
                    nullable: false,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                },
                ColumnDesign {
                    original_name: None,
                    name: "age".into(),
                    type_name: "INT".into(),
                    nullable: true,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                },
            ],
            indexes: vec![],
            expected_structure_version: None,
            production_confirmation: None,
        };

        // SQL Server: sp_rename (bracket-quoted @objname, unbracketed @newname), ALTER COLUMN without DEFAULT, ADD without COLUMN keyword
        let mssql = reg.dialect_for(DbType::SqlServer, "");
        let ms_stmts = mssql
            .alter_table_sql(Some("dbo"), "users", &orig, &design)
            .unwrap();
        assert!(
            ms_stmts.iter().any(|s| s
                .contains("EXEC sp_rename N'[dbo].[users].[old_name]', N'full_name', 'COLUMN'")),
            "got: {ms_stmts:#?}"
        );
        assert!(ms_stmts.iter().any(|s| {
            s.contains("ALTER TABLE [dbo].[users] ALTER COLUMN [full_name] VARCHAR(120) NOT NULL")
        }));
        assert!(
            ms_stmts
                .iter()
                .any(|s| s.contains("ALTER TABLE [dbo].[users] ADD [age] INT")
                    && !s.contains("ADD COLUMN"))
        );

        // Oracle: ADD (...) and MODIFY (...)
        let oracle = reg.dialect_for(DbType::Oracle, "");
        let ora_stmts = oracle
            .alter_table_sql(Some("APP"), "USERS", &orig, &design)
            .unwrap();
        assert!(
            ora_stmts
                .iter()
                .any(|s| s.contains("MODIFY (\"full_name\" VARCHAR(120) NOT NULL)"))
        );
        assert!(ora_stmts.iter().any(|s| s.contains("ADD (\"age\" INT)")));

        // SQLite: modifying column type/nullability rejected cleanly instead of emitting invalid ALTER COLUMN
        let sqlite = reg.dialect_for(DbType::Sqlite, "");
        assert!(
            sqlite
                .alter_table_sql(None, "users", &orig, &design)
                .is_err()
        );
    }

    #[test]
    fn bug09_sqlserver_explain_omits_go_and_provides_showplan_hooks() {
        let mssql = SqlServerDialect;
        let sql = mssql.explain_sql("SELECT * FROM dbo.orders;").unwrap();
        assert!(
            !sql.lines().any(|l| l.trim().eq_ignore_ascii_case("GO")),
            "GO must not appear: {sql}"
        );
        assert!(sql.contains("SET STATISTICS XML ON;"));
        assert!(sql.contains("SELECT * FROM dbo.orders;"));
        assert!(sql.contains("SET STATISTICS XML OFF;"));
        assert_eq!(mssql.explain_setup_sql(), Some("SET SHOWPLAN_XML ON"));
        assert_eq!(mssql.explain_teardown_sql(), Some("SET SHOWPLAN_XML OFF"));
    }

    #[test]
    fn bug11b_has_top_level_order_by_handles_multibyte_utf8_safely() {
        let mssql = SqlServerDialect;
        let q1 = "SELECT 名称, 备注 FROM dbo.订单表 WHERE 名称 = N'测试订单'";
        let paged1 = mssql.page_query(q1, 20, 0);
        assert!(paged1.contains("ORDER BY (SELECT NULL) OFFSET 0 ROWS FETCH NEXT 20 ROWS ONLY"));

        let q2 =
            "SELECT 名称 FROM dbo.订单表 WHERE 备注 = '含中文 ORDER BY 字面量' ORDER BY 名称 DESC";
        let paged2 = mssql.page_query(q2, 10, 5);
        assert!(!paged2.contains("ORDER BY (SELECT NULL)"));
        assert!(paged2.ends_with("OFFSET 5 ROWS FETCH NEXT 10 ROWS ONLY"));

        // ORDER BY only inside string literal must NOT count as top-level ORDER BY
        let q3 = "SELECT '中文 ORDER BY 伪造' AS txt FROM dbo.订单表";
        assert!(!has_top_level_order_by(q3));
    }

    #[test]
    fn bug28_mysql_and_clickhouse_escape_backslashes_in_comments_and_literals() {
        let mysql = MySqlDialect;
        let design = TableDesignRequest {
            schema_name: Some("shop".into()),
            table_name: "notes".into(),
            columns: vec![ColumnDesign {
                original_name: None,
                name: "body".into(),
                type_name: "VARCHAR(100)".into(),
                nullable: true,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: Some(r"path\to\'quoted'".into()),
            }],
            indexes: vec![],
            expected_structure_version: None,
            production_confirmation: None,
        };
        let stmts = mysql
            .create_table_sql(Some("shop"), "notes", &design)
            .unwrap();
        assert!(
            stmts[0].contains(r"COMMENT 'path\\to\\''quoted'''"),
            "got: {}",
            stmts[0]
        );
        assert_eq!(
            mysql.literal(&CellValue::String(r"a\'b".into())),
            r"'a\\''b'"
        );

        let ch = ClickHouseDialect;
        assert_eq!(ch.literal(&CellValue::String(r"a\'b".into())), r"'a\\''b'");
    }

    #[test]
    fn f03_sqlserver_literals_prefix_unicode_strings_with_n() {
        let mssql = SqlServerDialect;
        assert_eq!(
            mssql.script_literal(&CellValue::String("中文😀".into())),
            "N'中文😀'"
        );
        assert_eq!(
            mssql.literal(&CellValue::String("O'Reilly 你好".into())),
            "N'O''Reilly 你好'"
        );
        assert_eq!(
            mssql.script_literal(&CellValue::String("1.50".into())),
            "'1.50'"
        );
        assert_eq!(
            mssql.script_literal(&CellValue::String("plain ascii".into())),
            "'plain ascii'"
        );
    }

    #[test]
    fn f06_clickhouse_declares_no_manual_transactions_and_implicit_ddl() {
        let ch = ClickHouseDialect;
        assert!(!ch.supports_transactions());
        assert!(ch.ddl_commits_implicitly());
        assert!(H2Dialect.ddl_commits_implicitly());
        assert!(H2Dialect.supports_transactions());
        assert!(PostgreSqlDialect.supports_transactions());
    }

    #[test]
    fn alter_table_primary_key_ddl_across_dialects() {
        let reg = DialectRegistry::new();
        let make_orig = |pks: Vec<&str>, pk_idx_name: Option<&str>| ObjectDetail {
            schema_name: Some("app".into()),
            name: "orders".into(),
            object_type: "TABLE".into(),
            remarks: None,
            columns: vec![
                ColumnInfo {
                    name: "id".into(),
                    type_name: "BIGINT".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: false,
                    default_value: None,
                    primary_key: pks.contains(&"id"),
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                    generated_expression: None,
                },
                ColumnInfo {
                    name: "tenant_id".into(),
                    type_name: "BIGINT".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: false,
                    default_value: None,
                    primary_key: pks.contains(&"tenant_id"),
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                    generated_expression: None,
                },
            ],
            primary_keys: pks.into_iter().map(String::from).collect(),
            indexes: pk_idx_name
                .map(|n| {
                    vec![zql_core::IndexInfo {
                        name: n.into(),
                        unique: true,
                        columns: vec!["id".into()],
                        index_type: None,
                        primary_key_backing: true,
                        filter_condition: None,
                        has_expressions: false,
                        definition_sql: None,
                    }]
                })
                .unwrap_or_default(),
            foreign_keys: vec![],
            incoming_foreign_keys: vec![],
            structure_version: "v1".into(),
        };

        let make_design = |pk_id: bool, pk_tenant: bool| TableDesignRequest {
            schema_name: Some("app".into()),
            table_name: "orders".into(),
            columns: vec![
                ColumnDesign {
                    original_name: Some("id".into()),
                    name: "id".into(),
                    type_name: "BIGINT".into(),
                    nullable: false,
                    default_value: None,
                    primary_key: pk_id,
                    auto_increment: false,
                    remarks: None,
                },
                ColumnDesign {
                    original_name: Some("tenant_id".into()),
                    name: "tenant_id".into(),
                    type_name: "BIGINT".into(),
                    nullable: false,
                    default_value: None,
                    primary_key: pk_tenant,
                    auto_increment: false,
                    remarks: None,
                },
            ],
            indexes: vec![],
            expected_structure_version: None,
            production_confirmation: None,
        };

        // MySQL / MariaDB / OB-MySQL: 变更主键为联合主键
        for db in [DbType::MySql, DbType::MariaDb, DbType::OceanBaseMySql] {
            let d = reg.dialect_for(db, "");
            let stmts = d
                .alter_table_sql(
                    Some("app"),
                    "orders",
                    &make_orig(vec!["id"], None),
                    &make_design(true, true),
                )
                .unwrap();
            assert_eq!(
                stmts,
                vec![
                    "ALTER TABLE `app`.`orders` DROP PRIMARY KEY",
                    "ALTER TABLE `app`.`orders` ADD PRIMARY KEY (`id`, `tenant_id`)",
                ]
            );
        }

        // PostgreSQL: 带约束名删除 + 新增主键；无约束名回退 orders_pkey
        let pg = reg.dialect_for(DbType::PostgreSql, "");
        let pg_stmts = pg
            .alter_table_sql(
                Some("app"),
                "orders",
                &make_orig(vec!["id"], Some("pk_orders")),
                &make_design(false, true),
            )
            .unwrap();
        assert_eq!(
            pg_stmts,
            vec![
                "ALTER TABLE \"app\".\"orders\" DROP CONSTRAINT IF EXISTS \"pk_orders\"",
                "ALTER TABLE \"app\".\"orders\" ADD PRIMARY KEY (\"tenant_id\")",
            ]
        );
        let pg_drop_only = pg
            .alter_table_sql(
                Some("app"),
                "orders",
                &make_orig(vec!["id"], None),
                &make_design(false, false),
            )
            .unwrap();
        assert_eq!(
            pg_drop_only,
            vec!["ALTER TABLE \"app\".\"orders\" DROP CONSTRAINT IF EXISTS \"orders_pkey\""]
        );

        // Oracle / OB-Oracle / DM / H2: DROP PRIMARY KEY + ADD PRIMARY KEY
        for db in [
            DbType::Oracle,
            DbType::OceanBaseOracle,
            DbType::Dameng,
            DbType::H2,
        ] {
            let d = reg.dialect_for(db, "");
            let stmts = d
                .alter_table_sql(
                    Some("APP"),
                    "ORDERS",
                    &make_orig(vec!["id"], None),
                    &make_design(true, true),
                )
                .unwrap();
            assert_eq!(
                stmts,
                vec![
                    "ALTER TABLE \"APP\".\"ORDERS\" DROP PRIMARY KEY",
                    "ALTER TABLE \"APP\".\"ORDERS\" ADD PRIMARY KEY (\"id\", \"tenant_id\")",
                ]
            );
        }

        // SQL Server: 有约束名直接 DROP CONSTRAINT；无约束名动态查询 sys.key_constraints
        let mssql = reg.dialect_for(DbType::SqlServer, "");
        let ms_named = mssql
            .alter_table_sql(
                Some("dbo"),
                "orders",
                &make_orig(vec!["id"], Some("PK_orders")),
                &make_design(true, true),
            )
            .unwrap();
        assert_eq!(
            ms_named,
            vec![
                "ALTER TABLE [dbo].[orders] DROP CONSTRAINT [PK_orders]",
                "ALTER TABLE [dbo].[orders] ADD PRIMARY KEY ([id], [tenant_id])",
            ]
        );
        let ms_dyn = mssql
            .alter_table_sql(
                Some("dbo"),
                "orders",
                &make_orig(vec!["id"], None),
                &make_design(false, false),
            )
            .unwrap();
        assert_eq!(ms_dyn.len(), 1);
        assert!(ms_dyn[0].contains("sys.key_constraints") && ms_dyn[0].contains("DROP CONSTRAINT"));

        // 新增主键（原先无主键）
        let ms_add = mssql
            .alter_table_sql(
                Some("dbo"),
                "orders",
                &make_orig(vec![], None),
                &make_design(true, false),
            )
            .unwrap();
        assert_eq!(
            ms_add,
            vec!["ALTER TABLE [dbo].[orders] ADD PRIMARY KEY ([id])"]
        );

        // SQLite 明确返回错误说明（校验错误码与三语提示）
        let sqlite = reg.dialect_for(DbType::Sqlite, "");
        zql_core::i18n::with_locale(zql_core::i18n::Locale::ZhCn, || {
            let err = sqlite
                .alter_table_sql(
                    None,
                    "orders",
                    &make_orig(vec!["id"], None),
                    &make_design(true, true),
                )
                .unwrap_err();
            assert_eq!(err.code, zql_core::ErrorCode::BadRequest);
            assert!(err.message.contains("重建表"));
        });
        zql_core::i18n::with_locale(zql_core::i18n::Locale::ZhTw, || {
            let err = sqlite
                .alter_table_sql(
                    None,
                    "orders",
                    &make_orig(vec!["id"], None),
                    &make_design(true, true),
                )
                .unwrap_err();
            assert_eq!(err.code, zql_core::ErrorCode::BadRequest);
            assert!(err.message.contains("重建資料表"));
        });
        zql_core::i18n::with_locale(zql_core::i18n::Locale::En, || {
            let err = sqlite
                .alter_table_sql(
                    None,
                    "orders",
                    &make_orig(vec!["id"], None),
                    &make_design(true, true),
                )
                .unwrap_err();
            assert_eq!(err.code, zql_core::ErrorCode::BadRequest);
            assert!(err.message.contains("rebuild the table"));
            assert!(!zql_core::i18n::contains_cjk(&err.message));
        });
    }

    #[test]
    fn sqlserver_column_comments_emit_extended_property_procedures() {
        let mssql = SqlServerDialect;
        assert!(mssql.supports_column_comments());

        let create_design = TableDesignRequest {
            schema_name: Some("dbo".into()),
            table_name: "users".into(),
            columns: vec![ColumnDesign {
                original_name: None,
                name: "email".into(),
                type_name: "NVARCHAR(200)".into(),
                nullable: false,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: Some("用户邮箱 O'Brien".into()),
            }],
            indexes: vec![],
            expected_structure_version: None,
            production_confirmation: None,
        };
        let create_stmts = mssql
            .create_table_sql(Some("dbo"), "users", &create_design)
            .unwrap();
        assert!(create_stmts.iter().any(|s| {
            s.contains("EXEC sys.sp_addextendedproperty")
                && s.contains("@name = N'MS_Description'")
                && s.contains("@value = N'用户邮箱 O''Brien'")
                && s.contains("@level2name = N'email'")
        }));

        let orig = ObjectDetail {
            schema_name: Some("dbo".into()),
            name: "users".into(),
            object_type: "TABLE".into(),
            remarks: None,
            columns: vec![
                ColumnInfo {
                    name: "email".into(),
                    type_name: "NVARCHAR(200)".into(),
                    column_size: Some(200),
                    decimal_digits: None,
                    nullable: false,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: Some("旧备注".into()),
                    extra: None,
                    generated_expression: None,
                },
                ColumnInfo {
                    name: "nick".into(),
                    type_name: "NVARCHAR(100)".into(),
                    column_size: Some(100),
                    decimal_digits: None,
                    nullable: true,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                    generated_expression: None,
                },
                ColumnInfo {
                    name: "bio".into(),
                    type_name: "NVARCHAR(500)".into(),
                    column_size: Some(500),
                    decimal_digits: None,
                    nullable: true,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: Some("待删除备注".into()),
                    extra: None,
                    generated_expression: None,
                },
            ],
            primary_keys: vec![],
            indexes: vec![],
            foreign_keys: vec![],
            incoming_foreign_keys: vec![],
            structure_version: "v1".into(),
        };
        let alter_design = TableDesignRequest {
            schema_name: Some("dbo".into()),
            table_name: "users".into(),
            columns: vec![
                ColumnDesign {
                    original_name: Some("email".into()),
                    name: "email".into(),
                    type_name: "NVARCHAR(200)".into(),
                    nullable: false,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: Some("新备注".into()),
                },
                ColumnDesign {
                    original_name: Some("nick".into()),
                    name: "nick".into(),
                    type_name: "NVARCHAR(100)".into(),
                    nullable: true,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: Some("新增备注".into()),
                },
                ColumnDesign {
                    original_name: Some("bio".into()),
                    name: "bio".into(),
                    type_name: "NVARCHAR(500)".into(),
                    nullable: true,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: Some(String::new()),
                },
            ],
            indexes: vec![],
            expected_structure_version: None,
            production_confirmation: None,
        };
        let alter_stmts = mssql
            .alter_table_sql(Some("dbo"), "users", &orig, &alter_design)
            .unwrap();
        assert!(
            alter_stmts
                .iter()
                .any(|s| s.contains("sys.sp_updateextendedproperty")
                    && s.contains("@level2name = N'email'"))
        );
        assert!(alter_stmts.iter().any(
            |s| s.contains("sys.sp_addextendedproperty") && s.contains("@level2name = N'nick'")
        ));
        assert!(alter_stmts.iter().any(
            |s| s.contains("sys.sp_dropextendedproperty") && s.contains("@level2name = N'bio'")
        ));
    }

    #[test]
    fn oracle_ob_oracle_explain_plan_helpers_and_dameng_explain_for() {
        // Oracle uses two-step PLAN_TABLE + DBMS_XPLAN.DISPLAY
        let ora: &dyn DatabaseDialect = &OracleDialect;
        let prep = ora
            .explain_plan_prepare_sql("ZQL_1", "SELECT * FROM emp;")
            .unwrap();
        assert_eq!(
            prep,
            "EXPLAIN PLAN SET STATEMENT_ID = 'ZQL_1' FOR SELECT * FROM emp"
        );
        let fetch = ora.explain_plan_fetch_sql("ZQL_1").unwrap();
        assert_eq!(
            fetch,
            "SELECT PLAN_TABLE_OUTPUT FROM TABLE(DBMS_XPLAN.DISPLAY('PLAN_TABLE', 'ZQL_1', 'ALL'))"
        );
        let cleanup = ora.explain_plan_cleanup_sql("ZQL_1").unwrap();
        assert_eq!(
            cleanup,
            "DELETE FROM PLAN_TABLE WHERE STATEMENT_ID = 'ZQL_1'"
        );

        // R-03: OceanBase-Oracle uses native single-step `EXPLAIN <sql>` without PLAN_TABLE
        let ob_ora: &dyn DatabaseDialect = &OceanBaseOracleDialect;
        assert_eq!(
            ob_ora.explain_sql("SELECT * FROM emp;").as_deref(),
            Some("EXPLAIN SELECT * FROM emp")
        );
        assert_eq!(
            ob_ora.explain_plan_prepare_sql("ZQL_1", "SELECT * FROM emp;"),
            None
        );
        assert_eq!(ob_ora.explain_plan_fetch_sql("ZQL_1"), None);
        assert_eq!(ob_ora.explain_plan_cleanup_sql("ZQL_1"), None);

        let dm = DamengDialect;
        assert_eq!(
            dm.explain_sql("SELECT * FROM emp;").as_deref(),
            Some("EXPLAIN FOR SELECT * FROM emp")
        );
        assert!(dm.oracle_table_storage_sql().is_some());
    }

    #[test]
    fn active_and_blocking_sessions_exclude_self_and_join_all_objects() {
        for d in [
            &MySqlDialect as &dyn DatabaseDialect,
            &MariaDbDialect,
            &OceanBaseMySqlDialect,
        ] {
            let sql = d.active_sessions_sql().unwrap();
            assert!(sql.contains("WHERE ID <> CONNECTION_ID()"), "got: {sql}");
        }

        for d in [
            &OracleDialect as &dyn DatabaseDialect,
            &OceanBaseOracleDialect,
        ] {
            let active = d.active_sessions_sql().unwrap();
            assert!(
                active.contains("AND s.SID <> SYS_CONTEXT('USERENV','SID')"),
                "got: {active}"
            );
            let blocking = d.blocking_sessions_sql().unwrap();
            assert!(
                blocking.contains("BLOCKING_SESSION_STATUS = 'VALID'"),
                "got: {blocking}"
            );
            assert!(blocking.contains("ALL_OBJECTS"), "got: {blocking}");
        }
    }

    #[test]
    fn p1_9_p1_10_fixes_drop_index_schema_clickhouse_ddl_oracle_modify_and_mssql_defaults_rename() {
        let reg = DialectRegistry::new();

        // P1-9: SQL Server non-ASCII rename must NOT emit NN'...' and must bracket-quote @objname
        let mssql = reg.dialect_for(DbType::SqlServer, "");
        assert_eq!(
            mssql.rename_table_sql(Some("dbo"), "用户.表", "新表"),
            "EXEC sp_rename N'[dbo].[用户.表]', N'新表'"
        );
        let orig_ms = ObjectDetail {
            schema_name: Some("dbo".into()),
            name: "用户表".into(),
            object_type: "TABLE".into(),
            remarks: None,
            columns: vec![ColumnInfo {
                name: "旧列".into(),
                type_name: "NVARCHAR(50)".into(),
                column_size: Some(50),
                decimal_digits: None,
                nullable: false,
                default_value: Some("((0))".into()),
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            }],
            primary_keys: vec![],
            indexes: vec![],
            foreign_keys: vec![],
            incoming_foreign_keys: vec![],
            structure_version: "v1".into(),
        };
        let design_ms = TableDesignRequest {
            schema_name: Some("dbo".into()),
            table_name: "用户表".into(),
            columns: vec![ColumnDesign {
                original_name: Some("旧列".into()),
                name: "新列".into(),
                type_name: "NVARCHAR(50)".into(),
                nullable: false,
                default_value: Some("1".into()),
                primary_key: false,
                auto_increment: false,
                remarks: None,
            }],
            indexes: vec![],
            expected_structure_version: None,
            production_confirmation: None,
        };
        let ms_stmts = mssql
            .alter_table_sql(Some("dbo"), "用户表", &orig_ms, &design_ms)
            .unwrap();
        assert!(
            ms_stmts
                .iter()
                .any(|s| s == "EXEC sp_rename N'[dbo].[用户表].[旧列]', N'新列', 'COLUMN'"),
            "got: {ms_stmts:#?}"
        );
        assert!(
            !ms_stmts.iter().any(|s| s.contains("NN'")),
            "must never emit NN': {ms_stmts:#?}"
        );
        assert!(
            ms_stmts
                .iter()
                .any(|s| s.contains("sys.default_constraints") && s.contains("DROP CONSTRAINT")),
            "changing default must drop old default constraint first: {ms_stmts:#?}"
        );
        assert!(
            ms_stmts
                .iter()
                .any(|s| s == "ALTER TABLE [dbo].[用户表] ADD DEFAULT 1 FOR [新列]"),
            "got: {ms_stmts:#?}"
        );

        // Clearing SQL Server default must drop old default constraint without ADD DEFAULT
        let mut design_ms_clear = design_ms.clone();
        design_ms_clear.columns[0].name = "旧列".into();
        design_ms_clear.columns[0].default_value = None;
        let ms_clear = mssql
            .alter_table_sql(Some("dbo"), "用户表", &orig_ms, &design_ms_clear)
            .unwrap();
        assert_eq!(ms_clear.len(), 1);
        assert!(
            ms_clear[0].contains("sys.default_constraints")
                && ms_clear[0].contains("DROP CONSTRAINT")
        );

        // P1-10(1): drop_index_sql qualifies schema on PG/Oracle/DM/H2
        for db in [
            DbType::PostgreSql,
            DbType::Oracle,
            DbType::OceanBaseOracle,
            DbType::Dameng,
            DbType::H2,
        ] {
            let d = reg.dialect_for(db, "");
            let orig_idx = ObjectDetail {
                schema_name: Some("sales".into()),
                name: "orders".into(),
                object_type: "TABLE".into(),
                remarks: None,
                columns: vec![ColumnInfo {
                    name: "id".into(),
                    type_name: "INT".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: false,
                    default_value: None,
                    primary_key: true,
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                    generated_expression: None,
                }],
                primary_keys: vec!["id".into()],
                indexes: vec![zql_core::IndexInfo {
                    name: "idx_orders_code".into(),
                    unique: false,
                    columns: vec!["id".into()],
                    index_type: None,
                    primary_key_backing: false,
                    filter_condition: None,
                    has_expressions: false,
                    definition_sql: None,
                }],
                foreign_keys: vec![],
                incoming_foreign_keys: vec![],
                structure_version: "v1".into(),
            };
            let design_drop_idx = TableDesignRequest {
                schema_name: Some("sales".into()),
                table_name: "orders".into(),
                columns: vec![ColumnDesign {
                    original_name: Some("id".into()),
                    name: "id".into(),
                    type_name: "INT".into(),
                    nullable: false,
                    default_value: None,
                    primary_key: true,
                    auto_increment: false,
                    remarks: None,
                }],
                indexes: vec![],
                expected_structure_version: None,
                production_confirmation: None,
            };
            let stmts = d
                .alter_table_sql(Some("sales"), "orders", &orig_idx, &design_drop_idx)
                .unwrap();
            assert_eq!(
                stmts,
                vec!["DROP INDEX \"sales\".\"idx_orders_code\""],
                "{db:?} must schema-qualify DROP INDEX"
            );
        }

        // P1-10(2): ClickHouse create_table_sql uses ENGINE = MergeTree() PRIMARY KEY (...) ORDER BY (...)
        // with inline COMMENT and never emits invalid inline PRIMARY KEY or COMMENT ON COLUMN
        let ch = reg.dialect_for(DbType::ClickHouse, "");
        let ch_design = TableDesignRequest {
            schema_name: Some("analytics".into()),
            table_name: "events".into(),
            columns: vec![
                ColumnDesign {
                    original_name: None,
                    name: "id".into(),
                    type_name: "Int64".into(),
                    nullable: false,
                    default_value: None,
                    primary_key: true,
                    auto_increment: false,
                    remarks: Some("事件 ID".into()),
                },
                ColumnDesign {
                    original_name: None,
                    name: "msg".into(),
                    type_name: "String".into(),
                    nullable: true,
                    default_value: Some("''".into()),
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                },
            ],
            indexes: vec![],
            expected_structure_version: None,
            production_confirmation: None,
        };
        let ch_stmts = ch
            .create_table_sql(Some("analytics"), "events", &ch_design)
            .unwrap();
        assert_eq!(ch_stmts.len(), 1);
        assert!(
            ch_stmts[0].contains("`id` Int64 COMMENT '事件 ID'"),
            "got: {}",
            ch_stmts[0]
        );
        assert!(
            ch_stmts[0].ends_with(") ENGINE = MergeTree() PRIMARY KEY (`id`) ORDER BY (`id`)"),
            "got: {}",
            ch_stmts[0]
        );
        assert!(!ch_stmts[0].contains("COMMENT ON COLUMN"));

        // P1-10(3): Oracle MODIFY omits NOT NULL when nullability unchanged (prevents ORA-01442)
        // and emits explicit NULL when toggling NOT NULL -> nullable, plus DEFAULT NULL on clear.
        let ora = reg.dialect_for(DbType::Oracle, "");
        let orig_ora = ObjectDetail {
            schema_name: Some("APP".into()),
            name: "USERS".into(),
            object_type: "TABLE".into(),
            remarks: None,
            columns: vec![
                ColumnInfo {
                    name: "CODE".into(),
                    type_name: "VARCHAR2(20)".into(),
                    column_size: Some(20),
                    decimal_digits: None,
                    nullable: false,
                    default_value: Some("'A'".into()),
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                    generated_expression: None,
                },
                ColumnInfo {
                    name: "NICK".into(),
                    type_name: "VARCHAR2(50)".into(),
                    column_size: Some(50),
                    decimal_digits: None,
                    nullable: false,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                    generated_expression: None,
                },
            ],
            primary_keys: vec![],
            indexes: vec![],
            foreign_keys: vec![],
            incoming_foreign_keys: vec![],
            structure_version: "v1".into(),
        };
        let design_ora = TableDesignRequest {
            schema_name: Some("APP".into()),
            table_name: "USERS".into(),
            columns: vec![
                ColumnDesign {
                    original_name: Some("CODE".into()),
                    name: "CODE".into(),
                    type_name: "VARCHAR2(60)".into(),
                    nullable: false,     // unchanged -> must NOT emit NOT NULL
                    default_value: None, // cleared -> emits DEFAULT NULL
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                },
                ColumnDesign {
                    original_name: Some("NICK".into()),
                    name: "NICK".into(),
                    type_name: "VARCHAR2(50)".into(),
                    nullable: true, // NOT NULL -> nullable -> must emit NULL
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                },
            ],
            indexes: vec![],
            expected_structure_version: None,
            production_confirmation: None,
        };
        let ora_stmts = ora
            .alter_table_sql(Some("APP"), "USERS", &orig_ora, &design_ora)
            .unwrap();
        assert!(
            ora_stmts.contains(
                &"ALTER TABLE \"APP\".\"USERS\" MODIFY (\"CODE\" VARCHAR2(60) DEFAULT NULL)"
                    .to_string()
            ),
            "got: {ora_stmts:#?}"
        );
        assert!(
            ora_stmts.contains(
                &"ALTER TABLE \"APP\".\"USERS\" MODIFY (\"NICK\" VARCHAR2(50) NULL)".to_string()
            ),
            "got: {ora_stmts:#?}"
        );

        // SQL Server Error 5074 avoidance: when changing both column type and existing default,
        // DROP CONSTRAINT must precede ALTER COLUMN, which must precede ADD DEFAULT.
        let mssql = reg.dialect_for(DbType::SqlServer, "");
        let orig_ms = ObjectDetail {
            schema_name: Some("dbo".into()),
            name: "items".into(),
            object_type: "TABLE".into(),
            remarks: None,
            columns: vec![ColumnInfo {
                name: "qty".into(),
                type_name: "INT".into(),
                column_size: None,
                decimal_digits: None,
                nullable: false,
                default_value: Some("((0))".into()),
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            }],
            primary_keys: vec![],
            indexes: vec![],
            foreign_keys: vec![],
            incoming_foreign_keys: vec![],
            structure_version: "v1".into(),
        };
        let design_ms = TableDesignRequest {
            schema_name: Some("dbo".into()),
            table_name: "items".into(),
            columns: vec![ColumnDesign {
                original_name: Some("qty".into()),
                name: "qty".into(),
                type_name: "BIGINT".into(),
                nullable: false,
                default_value: Some("1".into()),
                primary_key: false,
                auto_increment: false,
                remarks: None,
            }],
            indexes: vec![],
            expected_structure_version: None,
            production_confirmation: None,
        };
        let ms_stmts = mssql
            .alter_table_sql(Some("dbo"), "items", &orig_ms, &design_ms)
            .unwrap();
        assert_eq!(ms_stmts.len(), 3, "got: {ms_stmts:#?}");
        assert!(
            ms_stmts[0].contains("DROP CONSTRAINT"),
            "got: {ms_stmts:#?}"
        );
        assert!(
            ms_stmts[1].contains("ALTER COLUMN [qty] BIGINT NOT NULL"),
            "got: {ms_stmts:#?}"
        );
        assert!(
            ms_stmts[2].contains("ADD DEFAULT 1 FOR [qty]"),
            "got: {ms_stmts:#?}"
        );
    }

    #[test]
    fn p2_2_p2_3_r02_r14_pagination_registry_priority_and_script_literals() {
        let reg = DialectRegistry::new();

        // P2-3: Explicit DbType::H2 takes priority over PostgreSQL wire-protocol JDBC URL
        let h2_pg = reg.dialect_for(DbType::H2, "jdbc:postgresql://localhost:5435/mem");
        assert_eq!(h2_pg.db_type(), DbType::H2);
        let h2_pg2 = reg.dialect_for(DbType::H2, "postgresql://localhost:5435/mem");
        assert_eq!(h2_pg2.db_type(), DbType::H2);

        // P2-2 + R-02: Oracle offset + limit saturates without overflow, guards trailing `--`
        let ora = reg.dialect_for(DbType::Oracle, "");
        let ora_huge = ora.page_query("SELECT * FROM emp -- note", 100, usize::MAX - 10);
        assert!(ora_huge.contains(&format!("ROWNUM <= {}", usize::MAX)));
        assert!(ora_huge.contains("SELECT * FROM emp -- note\n) dbadmin_page_source"));

        // P2-2 + R-02: SQL Server handles trailing `;`, `--`, TOP, OFFSET, DISTINCT, UNION, limit==0
        let mssql = reg.dialect_for(DbType::SqlServer, "");
        assert!(
            !mssql.page_query("SELECT * FROM emp;", 10, 0).contains(';'),
            "trailing semicolon must be stripped"
        );
        assert!(
            mssql
                .page_query("SELECT * FROM emp -- note", 10, 0)
                .contains("SELECT * FROM emp -- note\nORDER BY (SELECT NULL)"),
        );
        let top_paged = mssql.page_query("SELECT TOP 5 * FROM emp ORDER BY id", 10, 0);
        assert!(top_paged.starts_with(
            "SELECT * FROM (SELECT TOP 5 * FROM emp ORDER BY id) zql_page ORDER BY (SELECT NULL)"
        ));
        let distinct_paged = mssql.page_query("SELECT DISTINCT dept FROM emp", 10, 0);
        assert!(
            distinct_paged.starts_with("SELECT * FROM (SELECT DISTINCT dept FROM emp) zql_page")
        );
        let union_paged = mssql.page_query("SELECT id FROM a UNION SELECT id FROM b", 10, 0);
        assert!(
            union_paged
                .starts_with("SELECT * FROM (SELECT id FROM a UNION SELECT id FROM b) zql_page")
        );
        let zero_paged = mssql.page_query("SELECT * FROM emp", 0, 0);
        assert!(
            !zero_paged.contains("FETCH NEXT 0"),
            "must avoid Error 10744: {zero_paged}"
        );
        assert!(zero_paged.contains("WHERE 1 = 0"));

        // R-14: MySQL script_literal uses _utf8mb4 X'...' for backslash strings; Oracle temporal & binary literals
        let mysql = reg.dialect_for(DbType::MySql, "");
        let hex_expected = zql_core::sql_export::encode_hex_upper(r"C:\data\test".as_bytes());
        assert_eq!(
            mysql.script_literal(&CellValue::String(r"C:\data\test".into())),
            format!("_utf8mb4 X'{hex_expected}'")
        );
        assert_eq!(
            mysql.script_literal(&CellValue::String("O'Reilly".into())),
            "'O''Reilly'"
        );
        assert_eq!(
            ora.script_temporal_literal("2026-09-09T12:34:56.789+08:00"),
            "TO_TIMESTAMP_TZ('2026-09-09 12:34:56.789+08:00', 'YYYY-MM-DD HH24:MI:SS.FF TZH:TZM')"
        );
        assert_eq!(ora.script_binary_literal(&[0xDE, 0xAD]), "HEXTORAW('DEAD')");
        assert_eq!(
            reg.dialect_for(DbType::PostgreSql, "")
                .script_binary_literal(&[0xDE, 0xAD]),
            "E'\\\\xDEAD'::bytea"
        );
        assert_eq!(mssql.script_binary_literal(&[0xDE, 0xAD]), "0xDEAD");
        assert_eq!(
            reg.dialect_for(DbType::ClickHouse, "")
                .script_binary_literal(&[0xDE, 0xAD]),
            "unhex('DEAD')"
        );
    }

    #[test]
    fn create_index_sql_follows_dialect_schema_qualification_rules() {
        let reg = DialectRegistry::new();
        let cols = vec!["code".to_string(), "tenant_id".to_string()];

        // SQLite MUST qualify the index name, never the table name after ON
        let sqlite = reg.dialect_for(DbType::Sqlite, "");
        assert_eq!(
            sqlite.create_index_sql(Some("main"), "items", "idx_items_code", &cols, true),
            r#"CREATE UNIQUE INDEX "main"."idx_items_code" ON "items" ("code", "tenant_id")"#
        );
        assert_eq!(
            sqlite.create_index_sql(None, "items", "idx_items_code", &cols, false),
            r#"CREATE INDEX "idx_items_code" ON "items" ("code", "tenant_id")"#
        );

        // PostgreSQL qualifies the target table, never the index name
        let pg = reg.dialect_for(DbType::PostgreSql, "");
        assert_eq!(
            pg.create_index_sql(Some("public"), "items", "idx_items_code", &cols, true),
            r#"CREATE UNIQUE INDEX "idx_items_code" ON "public"."items" ("code", "tenant_id")"#
        );

        // MySQL qualifies the target table with backticks
        let mysql = reg.dialect_for(DbType::MySql, "");
        assert_eq!(
            mysql.create_index_sql(Some("app"), "items", "idx_items_code", &cols, false),
            "CREATE INDEX `idx_items_code` ON `app`.`items` (`code`, `tenant_id`)"
        );

        // Oracle / Dameng qualify both index name and target table
        let ora = reg.dialect_for(DbType::Oracle, "");
        assert_eq!(
            ora.create_index_sql(Some("HR"), "ITEMS", "IDX_ITEMS_CODE", &cols, true),
            r#"CREATE UNIQUE INDEX "HR"."IDX_ITEMS_CODE" ON "HR"."ITEMS" ("code", "tenant_id")"#
        );
        let dm = reg.dialect_for(DbType::Dameng, "");
        assert_eq!(
            dm.create_index_sql(Some("SYSDBA"), "ITEMS", "IDX_ITEMS_CODE", &cols, false),
            r#"CREATE INDEX "SYSDBA"."IDX_ITEMS_CODE" ON "SYSDBA"."ITEMS" ("code", "tenant_id")"#
        );

        // SQL Server qualifies the target table with brackets
        let mssql = reg.dialect_for(DbType::SqlServer, "");
        assert_eq!(
            mssql.create_index_sql(Some("dbo"), "items", "idx_items_code", &cols, true),
            "CREATE UNIQUE INDEX [idx_items_code] ON [dbo].[items] ([code], [tenant_id])"
        );
    }
}
