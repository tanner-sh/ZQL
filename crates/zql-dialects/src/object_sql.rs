use crate::traits::SchemaObjectSql;
use zql_core::SchemaObjectKind;

fn quote_backtick(ident: &str) -> String {
    format!("`{}`", ident.replace('`', "``"))
}

fn quote_double(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

fn quote_bracket(ident: &str) -> String {
    format!("[{}]", ident.replace(']', "]]"))
}

fn qual(ns: Option<&str>, name: &str, quote: fn(&str) -> String) -> String {
    match ns.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => format!("{}.{}", quote(s), quote(name)),
        None => quote(name),
    }
}

pub struct MySqlObjectSql {
    pub mariadb: bool,
}

pub static MYSQL_OBJECT_SQL: MySqlObjectSql = MySqlObjectSql { mariadb: false };
pub static MARIADB_OBJECT_SQL: MySqlObjectSql = MySqlObjectSql { mariadb: true };

impl SchemaObjectSql for MySqlObjectSql {
    fn list_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::View => Some(
                "SELECT TABLE_SCHEMA AS schema_name, TABLE_NAME AS object_name, 'VALID' AS status \
                 FROM information_schema.VIEWS WHERE TABLE_SCHEMA = COALESCE(?, DATABASE()) ORDER BY TABLE_NAME",
            ),
            SchemaObjectKind::Sequence if self.mariadb => Some(
                "SELECT TABLE_SCHEMA AS schema_name, TABLE_NAME AS object_name, 'VALID' AS status \
                 FROM information_schema.TABLES WHERE TABLE_TYPE = 'SEQUENCE' AND TABLE_SCHEMA = COALESCE(?, DATABASE()) ORDER BY TABLE_NAME",
            ),
            SchemaObjectKind::Trigger => Some(
                "SELECT TRIGGER_SCHEMA AS schema_name, TRIGGER_NAME AS object_name, 'VALID' AS status \
                 FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = COALESCE(?, DATABASE()) ORDER BY TRIGGER_NAME",
            ),
            SchemaObjectKind::Procedure => Some(
                "SELECT ROUTINE_SCHEMA AS schema_name, ROUTINE_NAME AS object_name, 'VALID' AS status \
                 FROM information_schema.ROUTINES WHERE ROUTINE_TYPE = 'PROCEDURE' AND ROUTINE_SCHEMA = COALESCE(?, DATABASE()) ORDER BY ROUTINE_NAME",
            ),
            SchemaObjectKind::Function => Some(
                "SELECT ROUTINE_SCHEMA AS schema_name, ROUTINE_NAME AS object_name, 'VALID' AS status \
                 FROM information_schema.ROUTINES WHERE ROUTINE_TYPE = 'FUNCTION' AND ROUTINE_SCHEMA = COALESCE(?, DATABASE()) ORDER BY ROUTINE_NAME",
            ),
            _ => None,
        }
    }

    fn detail_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::View => Some(
                "SELECT VIEW_DEFINITION AS source FROM information_schema.VIEWS \
                 WHERE TABLE_SCHEMA = COALESCE(?, DATABASE()) AND TABLE_NAME = ?",
            ),
            SchemaObjectKind::Trigger => Some(
                "SELECT ACTION_STATEMENT AS source, EVENT_OBJECT_TABLE AS target_table, ACTION_TIMING, EVENT_MANIPULATION \
                 FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = COALESCE(?, DATABASE()) AND TRIGGER_NAME = ?",
            ),
            SchemaObjectKind::Procedure => Some(
                "SELECT ROUTINE_DEFINITION AS source, DATA_TYPE AS return_type, ROUTINE_COMMENT AS remarks \
                 FROM information_schema.ROUTINES WHERE ROUTINE_TYPE = 'PROCEDURE' AND ROUTINE_SCHEMA = COALESCE(?, DATABASE()) AND ROUTINE_NAME = ?",
            ),
            SchemaObjectKind::Function => Some(
                "SELECT ROUTINE_DEFINITION AS source, DATA_TYPE AS return_type, ROUTINE_COMMENT AS remarks \
                 FROM information_schema.ROUTINES WHERE ROUTINE_TYPE = 'FUNCTION' AND ROUTINE_SCHEMA = COALESCE(?, DATABASE()) AND ROUTINE_NAME = ?",
            ),
            SchemaObjectKind::Sequence if self.mariadb => Some(
                "SELECT TABLE_NAME AS object_name FROM information_schema.TABLES \
                 WHERE TABLE_TYPE = 'SEQUENCE' AND TABLE_SCHEMA = COALESCE(?, DATABASE()) AND TABLE_NAME = ?",
            ),
            _ => None,
        }
    }

    fn template_ddl(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String> {
        let q = qual(ns, name, quote_backtick);
        match kind {
            SchemaObjectKind::View => Some(format!("CREATE OR REPLACE VIEW {q} AS\nSELECT 1 AS id;")),
            SchemaObjectKind::Sequence if self.mariadb => Some(format!(
                "CREATE OR REPLACE SEQUENCE {q} START WITH 1 INCREMENT BY 1;"
            )),
            SchemaObjectKind::Trigger => Some(format!(
                "CREATE TRIGGER {q}\nBEFORE INSERT ON `target_table`\nFOR EACH ROW\nBEGIN\n  -- trigger body\nEND;"
            )),
            SchemaObjectKind::Procedure => Some(format!(
                "CREATE PROCEDURE {q}(IN p_id BIGINT)\nBEGIN\n  SELECT p_id;\nEND;"
            )),
            SchemaObjectKind::Function => Some(format!(
                "CREATE FUNCTION {q}(p_val INT)\nRETURNS INT DETERMINISTIC\nBEGIN\n  RETURN p_val;\nEND;"
            )),
            _ => None,
        }
    }

    fn drop_sql(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String> {
        let q = qual(ns, name, quote_backtick);
        match kind {
            SchemaObjectKind::View => Some(format!("DROP VIEW IF EXISTS {q}")),
            SchemaObjectKind::Sequence if self.mariadb => Some(format!("DROP SEQUENCE IF EXISTS {q}")),
            SchemaObjectKind::Trigger => Some(format!("DROP TRIGGER IF EXISTS {q}")),
            SchemaObjectKind::Procedure => Some(format!("DROP PROCEDURE IF EXISTS {q}")),
            SchemaObjectKind::Function => Some(format!("DROP FUNCTION IF EXISTS {q}")),
            _ => None,
        }
    }
}

pub struct PostgreSqlObjectSql;
pub static POSTGRESQL_OBJECT_SQL: PostgreSqlObjectSql = PostgreSqlObjectSql;

impl SchemaObjectSql for PostgreSqlObjectSql {
    fn list_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::View => Some(
                "SELECT table_schema AS schema_name, table_name AS object_name, 'VALID' AS status \
                 FROM information_schema.views WHERE table_schema = COALESCE($1, current_schema()) ORDER BY table_name",
            ),
            SchemaObjectKind::MaterializedView => Some(
                "SELECT schemaname AS schema_name, matviewname AS object_name, 'VALID' AS status \
                 FROM pg_matviews WHERE schemaname = COALESCE($1, current_schema()) ORDER BY matviewname",
            ),
            SchemaObjectKind::Sequence => Some(
                "SELECT schemaname AS schema_name, sequencename AS object_name, 'VALID' AS status \
                 FROM pg_sequences WHERE schemaname = COALESCE($1, current_schema()) ORDER BY sequencename",
            ),
            SchemaObjectKind::Trigger => Some(
                "SELECT n.nspname AS schema_name, t.tgname AS object_name, \
                 CASE WHEN t.tgenabled = 'D' THEN 'DISABLED' ELSE 'ENABLED' END AS status \
                 FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE NOT t.tgisinternal AND n.nspname = COALESCE($1, current_schema()) ORDER BY t.tgname",
            ),
            SchemaObjectKind::Procedure => Some(
                "SELECT n.nspname AS schema_name, p.proname AS object_name, 'VALID' AS status \
                 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                 WHERE p.prokind = 'p' AND n.nspname = COALESCE($1, current_schema()) ORDER BY p.proname",
            ),
            SchemaObjectKind::Function => Some(
                "SELECT n.nspname AS schema_name, p.proname AS object_name, 'VALID' AS status \
                 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                 WHERE p.prokind = 'f' AND n.nspname = COALESCE($1, current_schema()) ORDER BY p.proname",
            ),
        }
    }

    fn detail_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::View => Some(
                "SELECT pg_get_viewdef(c.oid, true) AS source FROM pg_class c \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE c.relkind = 'v' AND n.nspname = COALESCE($1, current_schema()) AND c.relname = $2",
            ),
            SchemaObjectKind::MaterializedView => Some(
                "SELECT definition AS source FROM pg_matviews \
                 WHERE schemaname = COALESCE($1, current_schema()) AND matviewname = $2",
            ),
            SchemaObjectKind::Sequence => Some(
                "SELECT start_value, min_value, max_value, increment_by, cycle, cache_size, last_value \
                 FROM pg_sequences WHERE schemaname = COALESCE($1, current_schema()) AND sequencename = $2",
            ),
            SchemaObjectKind::Trigger => Some(
                "SELECT pg_get_triggerdef(t.oid, true) AS source, c.relname AS target_table \
                 FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE NOT t.tgisinternal AND n.nspname = COALESCE($1, current_schema()) AND t.tgname = $2",
            ),
            SchemaObjectKind::Procedure => Some(
                "SELECT pg_get_functiondef(p.oid) AS source FROM pg_proc p \
                 JOIN pg_namespace n ON n.oid = p.pronamespace \
                 WHERE p.prokind = 'p' AND n.nspname = COALESCE($1, current_schema()) AND p.proname = $2",
            ),
            SchemaObjectKind::Function => Some(
                "SELECT pg_get_functiondef(p.oid) AS source FROM pg_proc p \
                 JOIN pg_namespace n ON n.oid = p.pronamespace \
                 WHERE p.prokind = 'f' AND n.nspname = COALESCE($1, current_schema()) AND p.proname = $2",
            ),
        }
    }

    fn dependencies_sql(&self, _kind: SchemaObjectKind) -> Option<&'static str> {
        Some(
            "SELECT DISTINCT refn.nspname AS ref_schema, refc.relname AS ref_name, refc.relkind AS ref_kind \
             FROM pg_depend d \
             JOIN pg_rewrite r ON r.oid = d.objid \
             JOIN pg_class c ON c.oid = r.ev_class \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             JOIN pg_class refc ON refc.oid = d.refobjid \
             JOIN pg_namespace refn ON refn.oid = refc.relnamespace \
             WHERE n.nspname = COALESCE($1, current_schema()) AND c.relname = $2 AND refc.oid <> c.oid",
        )
    }

    fn template_ddl(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String> {
        let q = qual(ns, name, quote_double);
        match kind {
            SchemaObjectKind::View => Some(format!("CREATE OR REPLACE VIEW {q} AS\nSELECT 1 AS id;")),
            SchemaObjectKind::MaterializedView => {
                Some(format!("CREATE MATERIALIZED VIEW {q} AS\nSELECT 1 AS id;"))
            }
            SchemaObjectKind::Sequence => {
                Some(format!("CREATE SEQUENCE {q} START WITH 1 INCREMENT BY 1;"))
            }
            SchemaObjectKind::Trigger => Some(format!(
                "CREATE OR REPLACE TRIGGER {q}\nBEFORE INSERT ON \"target_table\"\nFOR EACH ROW\nEXECUTE FUNCTION trigger_fn();"
            )),
            SchemaObjectKind::Procedure => Some(format!(
                "CREATE OR REPLACE PROCEDURE {q}(p_id BIGINT)\nLANGUAGE plpgsql\nAS $$\nBEGIN\n  RAISE NOTICE 'id=%', p_id;\nEND;\n$$;"
            )),
            SchemaObjectKind::Function => Some(format!(
                "CREATE OR REPLACE FUNCTION {q}(p_val INTEGER)\nRETURNS INTEGER\nLANGUAGE plpgsql\nAS $$\nBEGIN\n  RETURN p_val;\nEND;\n$$;"
            )),
        }
    }

    fn drop_sql(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String> {
        let q = qual(ns, name, quote_double);
        match kind {
            SchemaObjectKind::View => Some(format!("DROP VIEW IF EXISTS {q}")),
            SchemaObjectKind::MaterializedView => Some(format!("DROP MATERIALIZED VIEW IF EXISTS {q}")),
            SchemaObjectKind::Sequence => Some(format!("DROP SEQUENCE IF EXISTS {q}")),
            SchemaObjectKind::Trigger => Some(format!("DROP TRIGGER IF EXISTS {} ON \"target_table\"", quote_double(name))),
            SchemaObjectKind::Procedure => Some(format!("DROP PROCEDURE IF EXISTS {q}")),
            SchemaObjectKind::Function => Some(format!("DROP FUNCTION IF EXISTS {q}")),
        }
    }

    fn refresh_sql(&self, ns: Option<&str>, name: &str) -> Option<String> {
        Some(format!(
            "REFRESH MATERIALIZED VIEW {}",
            qual(ns, name, quote_double)
        ))
    }

    fn toggle_trigger_sql(&self, ns: Option<&str>, name: &str, enable: bool) -> Option<String> {
        let verb = if enable { "ENABLE" } else { "DISABLE" };
        // `name` encoded as "table.trigger" when available, fallback to trigger identifier
        if let Some((table, trig)) = name.split_once('.') {
            Some(format!(
                "ALTER TABLE {} {verb} TRIGGER {}",
                qual(ns, table, quote_double),
                quote_double(trig)
            ))
        } else {
            Some(format!("ALTER TABLE \"target_table\" {verb} TRIGGER {}", quote_double(name)))
        }
    }
}

pub struct OracleObjectSql;
pub static ORACLE_OBJECT_SQL: OracleObjectSql = OracleObjectSql;

impl SchemaObjectSql for OracleObjectSql {
    fn list_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::View => Some(
                "SELECT OWNER AS schema_name, OBJECT_NAME AS object_name, STATUS AS status \
                 FROM ALL_OBJECTS WHERE OBJECT_TYPE = 'VIEW' \
                 AND UPPER(OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) ORDER BY OBJECT_NAME",
            ),
            SchemaObjectKind::MaterializedView => Some(
                "SELECT OWNER AS schema_name, OBJECT_NAME AS object_name, STATUS AS status \
                 FROM ALL_OBJECTS WHERE OBJECT_TYPE = 'MATERIALIZED VIEW' \
                 AND UPPER(OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) ORDER BY OBJECT_NAME",
            ),
            SchemaObjectKind::Sequence => Some(
                "SELECT SEQUENCE_OWNER AS schema_name, SEQUENCE_NAME AS object_name, 'VALID' AS status \
                 FROM ALL_SEQUENCES WHERE UPPER(SEQUENCE_OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) ORDER BY SEQUENCE_NAME",
            ),
            SchemaObjectKind::Trigger => Some(
                "SELECT OWNER AS schema_name, TRIGGER_NAME AS object_name, STATUS AS status \
                 FROM ALL_TRIGGERS WHERE UPPER(OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) ORDER BY TRIGGER_NAME",
            ),
            SchemaObjectKind::Procedure => Some(
                "SELECT OWNER AS schema_name, OBJECT_NAME AS object_name, STATUS AS status \
                 FROM ALL_OBJECTS WHERE OBJECT_TYPE = 'PROCEDURE' \
                 AND UPPER(OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) ORDER BY OBJECT_NAME",
            ),
            SchemaObjectKind::Function => Some(
                "SELECT OWNER AS schema_name, OBJECT_NAME AS object_name, STATUS AS status \
                 FROM ALL_OBJECTS WHERE OBJECT_TYPE = 'FUNCTION' \
                 AND UPPER(OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) ORDER BY OBJECT_NAME",
            ),
        }
    }

    fn detail_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::View => Some(
                "SELECT TEXT AS source FROM ALL_VIEWS \
                 WHERE UPPER(OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) AND UPPER(VIEW_NAME) = UPPER(?)",
            ),
            SchemaObjectKind::MaterializedView => Some(
                "SELECT QUERY AS source FROM ALL_MVIEWS \
                 WHERE UPPER(OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) AND UPPER(MVIEW_NAME) = UPPER(?)",
            ),
            SchemaObjectKind::Sequence => Some(
                "SELECT MIN_VALUE, MAX_VALUE, INCREMENT_BY, LAST_NUMBER, CACHE_SIZE, CYCLE_FLAG \
                 FROM ALL_SEQUENCES WHERE UPPER(SEQUENCE_OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) AND UPPER(SEQUENCE_NAME) = UPPER(?)",
            ),
            SchemaObjectKind::Trigger => Some(
                "SELECT TEXT AS line_text FROM ALL_SOURCE \
                 WHERE UPPER(OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) AND UPPER(NAME) = UPPER(?) AND TYPE = 'TRIGGER' ORDER BY LINE",
            ),
            SchemaObjectKind::Procedure => Some(
                "SELECT TEXT AS line_text FROM ALL_SOURCE \
                 WHERE UPPER(OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) AND UPPER(NAME) = UPPER(?) AND TYPE = 'PROCEDURE' ORDER BY LINE",
            ),
            SchemaObjectKind::Function => Some(
                "SELECT TEXT AS line_text FROM ALL_SOURCE \
                 WHERE UPPER(OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) AND UPPER(NAME) = UPPER(?) AND TYPE = 'FUNCTION' ORDER BY LINE",
            ),
        }
    }

    fn dependencies_sql(&self, _kind: SchemaObjectKind) -> Option<&'static str> {
        Some(
            "SELECT REFERENCED_OWNER AS ref_schema, REFERENCED_NAME AS ref_name, REFERENCED_TYPE AS ref_kind \
             FROM ALL_DEPENDENCIES \
             WHERE UPPER(OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) AND UPPER(NAME) = UPPER(?)",
        )
    }

    fn template_ddl(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String> {
        let q = qual(ns, name, quote_double);
        match kind {
            SchemaObjectKind::View => Some(format!("CREATE OR REPLACE VIEW {q} AS\nSELECT 1 AS ID FROM DUAL")),
            SchemaObjectKind::MaterializedView => {
                Some(format!("CREATE MATERIALIZED VIEW {q} AS\nSELECT 1 AS ID FROM DUAL"))
            }
            SchemaObjectKind::Sequence => {
                Some(format!("CREATE SEQUENCE {q} START WITH 1 INCREMENT BY 1 NOCACHE"))
            }
            SchemaObjectKind::Trigger => Some(format!(
                "CREATE OR REPLACE TRIGGER {q}\nBEFORE INSERT ON \"TARGET_TABLE\"\nFOR EACH ROW\nBEGIN\n  NULL;\nEND;"
            )),
            SchemaObjectKind::Procedure => Some(format!(
                "CREATE OR REPLACE PROCEDURE {q}(p_id IN NUMBER)\nAS\nBEGIN\n  DBMS_OUTPUT.PUT_LINE('id=' || p_id);\nEND;"
            )),
            SchemaObjectKind::Function => Some(format!(
                "CREATE OR REPLACE FUNCTION {q}(p_val IN NUMBER)\nRETURN NUMBER\nAS\nBEGIN\n  RETURN p_val;\nEND;"
            )),
        }
    }

    fn drop_sql(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String> {
        let q = qual(ns, name, quote_double);
        match kind {
            SchemaObjectKind::View => Some(format!("DROP VIEW {q}")),
            SchemaObjectKind::MaterializedView => Some(format!("DROP MATERIALIZED VIEW {q}")),
            SchemaObjectKind::Sequence => Some(format!("DROP SEQUENCE {q}")),
            SchemaObjectKind::Trigger => Some(format!("DROP TRIGGER {q}")),
            SchemaObjectKind::Procedure => Some(format!("DROP PROCEDURE {q}")),
            SchemaObjectKind::Function => Some(format!("DROP FUNCTION {q}")),
        }
    }

    fn refresh_sql(&self, ns: Option<&str>, name: &str) -> Option<String> {
        let target = match ns.map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => format!("{s}.{name}"),
            None => name.to_string(),
        };
        Some(format!(
            "BEGIN DBMS_MVIEW.REFRESH('{}', 'C'); END;",
            target.replace('\'', "''")
        ))
    }

    fn toggle_trigger_sql(&self, ns: Option<&str>, name: &str, enable: bool) -> Option<String> {
        let verb = if enable { "ENABLE" } else { "DISABLE" };
        Some(format!("ALTER TRIGGER {} {verb}", qual(ns, name, quote_double)))
    }
}

pub struct SqlServerObjectSql;
pub static SQLSERVER_OBJECT_SQL: SqlServerObjectSql = SqlServerObjectSql;

impl SchemaObjectSql for SqlServerObjectSql {
    fn list_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::View => Some(
                "SELECT s.name AS schema_name, v.name AS object_name, 'VALID' AS status \
                 FROM sys.views v JOIN sys.schemas s ON s.schema_id = v.schema_id \
                 WHERE s.name = COALESCE(@P1, SCHEMA_NAME()) ORDER BY v.name",
            ),
            SchemaObjectKind::Sequence => Some(
                "SELECT s.name AS schema_name, seq.name AS object_name, 'VALID' AS status \
                 FROM sys.sequences seq JOIN sys.schemas s ON s.schema_id = seq.schema_id \
                 WHERE s.name = COALESCE(@P1, SCHEMA_NAME()) ORDER BY seq.name",
            ),
            SchemaObjectKind::Trigger => Some(
                "SELECT s.name AS schema_name, t.name AS object_name, \
                 CASE WHEN t.is_disabled = 1 THEN 'DISABLED' ELSE 'ENABLED' END AS status \
                 FROM sys.triggers t JOIN sys.objects o ON o.object_id = t.parent_id JOIN sys.schemas s ON s.schema_id = o.schema_id \
                 WHERE s.name = COALESCE(@P1, SCHEMA_NAME()) ORDER BY t.name",
            ),
            SchemaObjectKind::Procedure => Some(
                "SELECT s.name AS schema_name, p.name AS object_name, 'VALID' AS status \
                 FROM sys.procedures p JOIN sys.schemas s ON s.schema_id = p.schema_id \
                 WHERE s.name = COALESCE(@P1, SCHEMA_NAME()) ORDER BY p.name",
            ),
            SchemaObjectKind::Function => Some(
                "SELECT s.name AS schema_name, o.name AS object_name, 'VALID' AS status \
                 FROM sys.objects o JOIN sys.schemas s ON s.schema_id = o.schema_id \
                 WHERE o.type IN ('FN', 'IF', 'TF') AND s.name = COALESCE(@P1, SCHEMA_NAME()) ORDER BY o.name",
            ),
            _ => None,
        }
    }

    fn detail_sql(&self, _kind: SchemaObjectKind) -> Option<&'static str> {
        Some(
            "SELECT m.definition AS source FROM sys.sql_modules m \
             JOIN sys.objects o ON o.object_id = m.object_id JOIN sys.schemas s ON s.schema_id = o.schema_id \
             WHERE s.name = COALESCE(@P1, SCHEMA_NAME()) AND o.name = @P2",
        )
    }

    fn dependencies_sql(&self, _kind: SchemaObjectKind) -> Option<&'static str> {
        Some(
            "SELECT referenced_schema_name AS ref_schema, referenced_entity_name AS ref_name, referenced_class_desc AS ref_kind \
             FROM sys.sql_expression_dependencies d \
             JOIN sys.objects o ON o.object_id = d.referencing_id JOIN sys.schemas s ON s.schema_id = o.schema_id \
             WHERE s.name = COALESCE(@P1, SCHEMA_NAME()) AND o.name = @P2",
        )
    }

    fn template_ddl(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String> {
        let q = qual(ns, name, quote_bracket);
        match kind {
            SchemaObjectKind::View => Some(format!("CREATE OR ALTER VIEW {q} AS\nSELECT 1 AS id\nGO")),
            SchemaObjectKind::Sequence => Some(format!("CREATE SEQUENCE {q} START WITH 1 INCREMENT BY 1\nGO")),
            SchemaObjectKind::Trigger => Some(format!(
                "CREATE OR ALTER TRIGGER {q}\nON [target_table]\nAFTER INSERT\nAS\nBEGIN\n  SET NOCOUNT ON;\nEND\nGO"
            )),
            SchemaObjectKind::Procedure => Some(format!(
                "CREATE OR ALTER PROCEDURE {q}\n  @p_id BIGINT\nAS\nBEGIN\n  SET NOCOUNT ON;\n  SELECT @p_id;\nEND\nGO"
            )),
            SchemaObjectKind::Function => Some(format!(
                "CREATE OR ALTER FUNCTION {q}(@p_val INT)\nRETURNS INT\nAS\nBEGIN\n  RETURN @p_val;\nEND\nGO"
            )),
            _ => None,
        }
    }

    fn drop_sql(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String> {
        let q = qual(ns, name, quote_bracket);
        match kind {
            SchemaObjectKind::View => Some(format!("DROP VIEW IF EXISTS {q}")),
            SchemaObjectKind::Sequence => Some(format!("DROP SEQUENCE IF EXISTS {q}")),
            SchemaObjectKind::Trigger => Some(format!("DROP TRIGGER IF EXISTS {q}")),
            SchemaObjectKind::Procedure => Some(format!("DROP PROCEDURE IF EXISTS {q}")),
            SchemaObjectKind::Function => Some(format!("DROP FUNCTION IF EXISTS {q}")),
            _ => None,
        }
    }

    fn toggle_trigger_sql(&self, ns: Option<&str>, name: &str, enable: bool) -> Option<String> {
        let verb = if enable { "ENABLE" } else { "DISABLE" };
        if let Some((table, trig)) = name.split_once('.') {
            Some(format!(
                "{verb} TRIGGER {} ON {}",
                qual(ns, trig, quote_bracket),
                qual(ns, table, quote_bracket)
            ))
        } else {
            Some(format!("{verb} TRIGGER {} ON [target_table]", qual(ns, name, quote_bracket)))
        }
    }
}

pub struct SqliteObjectSql;
pub static SQLITE_OBJECT_SQL: SqliteObjectSql = SqliteObjectSql;

impl SchemaObjectSql for SqliteObjectSql {
    fn list_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::View => Some(
                "SELECT 'main' AS schema_name, name AS object_name, 'VALID' AS status \
                 FROM sqlite_master WHERE type = 'view' ORDER BY name",
            ),
            SchemaObjectKind::Trigger => Some(
                "SELECT 'main' AS schema_name, name AS object_name, 'VALID' AS status \
                 FROM sqlite_master WHERE type = 'trigger' ORDER BY name",
            ),
            _ => None,
        }
    }

    fn detail_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::View => Some("SELECT sql AS source FROM sqlite_master WHERE type = 'view' AND name = ?"),
            SchemaObjectKind::Trigger => Some("SELECT sql AS source FROM sqlite_master WHERE type = 'trigger' AND name = ?"),
            _ => None,
        }
    }

    fn template_ddl(&self, kind: SchemaObjectKind, _ns: Option<&str>, name: &str) -> Option<String> {
        let q = quote_double(name);
        match kind {
            SchemaObjectKind::View => Some(format!("CREATE VIEW {q} AS\nSELECT 1 AS id;")),
            SchemaObjectKind::Trigger => Some(format!(
                "CREATE TRIGGER {q}\nAFTER INSERT ON \"target_table\"\nBEGIN\n  SELECT 1;\nEND;"
            )),
            _ => None,
        }
    }

    fn drop_sql(&self, kind: SchemaObjectKind, _ns: Option<&str>, name: &str) -> Option<String> {
        let q = quote_double(name);
        match kind {
            SchemaObjectKind::View => Some(format!("DROP VIEW IF EXISTS {q}")),
            SchemaObjectKind::Trigger => Some(format!("DROP TRIGGER IF EXISTS {q}")),
            _ => None,
        }
    }
}

pub struct ClickHouseObjectSql;
pub static CLICKHOUSE_OBJECT_SQL: ClickHouseObjectSql = ClickHouseObjectSql;

impl SchemaObjectSql for ClickHouseObjectSql {
    fn list_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::View => Some(
                "SELECT database AS schema_name, name AS object_name, 'VALID' AS status \
                 FROM system.tables WHERE engine = 'View' AND database = currentDatabase() ORDER BY name",
            ),
            SchemaObjectKind::MaterializedView => Some(
                "SELECT database AS schema_name, name AS object_name, 'VALID' AS status \
                 FROM system.tables WHERE engine = 'MaterializedView' AND database = currentDatabase() ORDER BY name",
            ),
            SchemaObjectKind::Function => Some(
                "SELECT '' AS schema_name, name AS object_name, 'VALID' AS status \
                 FROM system.functions WHERE origin = 'SQLUserDefined' ORDER BY name",
            ),
            _ => None,
        }
    }

    fn detail_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::View | SchemaObjectKind::MaterializedView => Some(
                "SELECT create_table_query AS source FROM system.tables WHERE database = currentDatabase() AND name = ?",
            ),
            SchemaObjectKind::Function => Some(
                "SELECT create_query AS source FROM system.functions WHERE origin = 'SQLUserDefined' AND name = ?",
            ),
            _ => None,
        }
    }

    fn template_ddl(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String> {
        let q = qual(ns, name, quote_backtick);
        match kind {
            SchemaObjectKind::View => Some(format!("CREATE OR REPLACE VIEW {q} AS\nSELECT 1 AS id;")),
            SchemaObjectKind::MaterializedView => {
                Some(format!("CREATE MATERIALIZED VIEW {q} ENGINE = Memory AS\nSELECT 1 AS id;"))
            }
            SchemaObjectKind::Function => {
                Some(format!("CREATE OR REPLACE FUNCTION {} AS (x) -> x + 1;", quote_backtick(name)))
            }
            _ => None,
        }
    }

    fn drop_sql(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String> {
        let q = qual(ns, name, quote_backtick);
        match kind {
            SchemaObjectKind::View | SchemaObjectKind::MaterializedView => Some(format!("DROP VIEW IF EXISTS {q}")),
            SchemaObjectKind::Function => Some(format!("DROP FUNCTION IF EXISTS {}", quote_backtick(name))),
            _ => None,
        }
    }

    fn refresh_sql(&self, ns: Option<&str>, name: &str) -> Option<String> {
        Some(format!("SYSTEM REFRESH VIEW {}", qual(ns, name, quote_backtick)))
    }
}

pub struct H2ObjectSql;
pub static H2_OBJECT_SQL: H2ObjectSql = H2ObjectSql;

impl SchemaObjectSql for H2ObjectSql {
    fn list_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::View => Some(
                "SELECT TABLE_SCHEMA AS schema_name, TABLE_NAME AS object_name, 'VALID' AS status \
                 FROM INFORMATION_SCHEMA.VIEWS WHERE TABLE_SCHEMA = COALESCE(?, SCHEMA()) ORDER BY TABLE_NAME",
            ),
            SchemaObjectKind::Sequence => Some(
                "SELECT SEQUENCE_SCHEMA AS schema_name, SEQUENCE_NAME AS object_name, 'VALID' AS status \
                 FROM INFORMATION_SCHEMA.SEQUENCES WHERE SEQUENCE_SCHEMA = COALESCE(?, SCHEMA()) ORDER BY SEQUENCE_NAME",
            ),
            SchemaObjectKind::Trigger => Some(
                "SELECT TRIGGER_SCHEMA AS schema_name, TRIGGER_NAME AS object_name, 'VALID' AS status \
                 FROM INFORMATION_SCHEMA.TRIGGERS WHERE TRIGGER_SCHEMA = COALESCE(?, SCHEMA()) ORDER BY TRIGGER_NAME",
            ),
            SchemaObjectKind::Function => Some(
                "SELECT ROUTINE_SCHEMA AS schema_name, ROUTINE_NAME AS object_name, 'VALID' AS status \
                 FROM INFORMATION_SCHEMA.ROUTINES WHERE ROUTINE_SCHEMA = COALESCE(?, SCHEMA()) ORDER BY ROUTINE_NAME",
            ),
            _ => None,
        }
    }

    fn detail_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::View => Some(
                "SELECT VIEW_DEFINITION AS source FROM INFORMATION_SCHEMA.VIEWS \
                 WHERE TABLE_SCHEMA = COALESCE(?, SCHEMA()) AND TABLE_NAME = ?",
            ),
            SchemaObjectKind::Sequence => Some(
                "SELECT START_VALUE, INCREMENT, CACHE FROM INFORMATION_SCHEMA.SEQUENCES \
                 WHERE SEQUENCE_SCHEMA = COALESCE(?, SCHEMA()) AND SEQUENCE_NAME = ?",
            ),
            SchemaObjectKind::Trigger => Some(
                "SELECT JAVA_CLASS AS source FROM INFORMATION_SCHEMA.TRIGGERS \
                 WHERE TRIGGER_SCHEMA = COALESCE(?, SCHEMA()) AND TRIGGER_NAME = ?",
            ),
            SchemaObjectKind::Function => Some(
                "SELECT ROUTINE_DEFINITION AS source FROM INFORMATION_SCHEMA.ROUTINES \
                 WHERE ROUTINE_SCHEMA = COALESCE(?, SCHEMA()) AND ROUTINE_NAME = ?",
            ),
            _ => None,
        }
    }

    fn template_ddl(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String> {
        let q = qual(ns, name, quote_double);
        match kind {
            SchemaObjectKind::View => Some(format!("CREATE OR REPLACE VIEW {q} AS\nSELECT 1 AS ID;")),
            SchemaObjectKind::Sequence => Some(format!("CREATE SEQUENCE {q} START WITH 1 INCREMENT BY 1;")),
            SchemaObjectKind::Trigger => Some(format!("CREATE TRIGGER {q} AFTER INSERT ON \"TARGET_TABLE\" FOR EACH ROW CALL \"com.example.MyTrigger\";")),
            SchemaObjectKind::Function => Some(format!("CREATE ALIAS {q} AS $$ int f(int x) {{ return x; }} $$;")),
            _ => None,
        }
    }

    fn drop_sql(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String> {
        let q = qual(ns, name, quote_double);
        match kind {
            SchemaObjectKind::View => Some(format!("DROP VIEW IF EXISTS {q}")),
            SchemaObjectKind::Sequence => Some(format!("DROP SEQUENCE IF EXISTS {q}")),
            SchemaObjectKind::Trigger => Some(format!("DROP TRIGGER IF EXISTS {q}")),
            SchemaObjectKind::Function => Some(format!("DROP ALIAS IF EXISTS {q}")),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bug28_oracle_all_source_detail_sql_filters_by_object_type() {
        let trig = ORACLE_OBJECT_SQL.detail_sql(SchemaObjectKind::Trigger).unwrap();
        assert!(trig.contains("ALL_SOURCE") && trig.contains("AND TYPE = 'TRIGGER'"));
        assert_eq!(trig.matches('?').count(), 2);

        let proc_sql = ORACLE_OBJECT_SQL.detail_sql(SchemaObjectKind::Procedure).unwrap();
        assert!(proc_sql.contains("ALL_SOURCE") && proc_sql.contains("AND TYPE = 'PROCEDURE'"));
        assert_eq!(proc_sql.matches('?').count(), 2);

        let fn_sql = ORACLE_OBJECT_SQL.detail_sql(SchemaObjectKind::Function).unwrap();
        assert!(fn_sql.contains("ALL_SOURCE") && fn_sql.contains("AND TYPE = 'FUNCTION'"));
        assert_eq!(fn_sql.matches('?').count(), 2);
    }
}
