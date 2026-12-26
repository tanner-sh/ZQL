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
                "SELECT TRIGGER_SCHEMA AS schema_name, TRIGGER_NAME AS object_name, 'VALID' AS status, \
                 EVENT_OBJECT_TABLE AS subtype \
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
            SchemaObjectKind::View => {
                Some(format!("CREATE OR REPLACE VIEW {q} AS\nSELECT 1 AS id;"))
            }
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
            SchemaObjectKind::Sequence if self.mariadb => {
                Some(format!("DROP SEQUENCE IF EXISTS {q}"))
            }
            SchemaObjectKind::Trigger => Some(format!("DROP TRIGGER IF EXISTS {q}")),
            SchemaObjectKind::Procedure => Some(format!("DROP PROCEDURE IF EXISTS {q}")),
            SchemaObjectKind::Function => Some(format!("DROP FUNCTION IF EXISTS {q}")),
            _ => None,
        }
    }

    fn routine_parameters_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::Procedure => Some(
                "SELECT PARAMETER_NAME AS param_name, \
                 COALESCE(PARAMETER_MODE, 'RETURN') AS param_mode, \
                 DTD_IDENTIFIER AS data_type, \
                 1 AS nullable, \
                 NULL AS default_value, \
                 ORDINAL_POSITION AS ordinal_position, \
                 SPECIFIC_NAME AS specific_name \
                 FROM information_schema.PARAMETERS \
                 WHERE SPECIFIC_SCHEMA = COALESCE(?, DATABASE()) \
                 AND SPECIFIC_NAME = ? AND ROUTINE_TYPE = 'PROCEDURE' \
                 ORDER BY ORDINAL_POSITION",
            ),
            SchemaObjectKind::Function => Some(
                "SELECT COALESCE(PARAMETER_NAME, 'RETURN_VALUE') AS param_name, \
                 COALESCE(PARAMETER_MODE, 'RETURN') AS param_mode, \
                 DTD_IDENTIFIER AS data_type, \
                 1 AS nullable, \
                 NULL AS default_value, \
                 ORDINAL_POSITION AS ordinal_position, \
                 SPECIFIC_NAME AS specific_name \
                 FROM information_schema.PARAMETERS \
                 WHERE SPECIFIC_SCHEMA = COALESCE(?, DATABASE()) \
                 AND SPECIFIC_NAME = ? AND ROUTINE_TYPE = 'FUNCTION' \
                 ORDER BY ORDINAL_POSITION",
            ),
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
                 CASE WHEN t.tgenabled = 'D' THEN 'DISABLED' ELSE 'ENABLED' END AS status, \
                 c.relname AS subtype \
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

    fn dependencies_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::View | SchemaObjectKind::MaterializedView => Some(
                "SELECT DISTINCT refn.nspname AS ref_schema, refc.relname AS ref_name, refc.relkind::text AS ref_kind \
                 FROM pg_depend d \
                 JOIN pg_rewrite r ON r.oid = d.objid \
                 JOIN pg_class c ON c.oid = r.ev_class \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 JOIN pg_class refc ON refc.oid = d.refobjid \
                 JOIN pg_namespace refn ON refn.oid = refc.relnamespace \
                 WHERE n.nspname = COALESCE($1, current_schema()) AND c.relname = $2 AND refc.oid <> c.oid",
            ),
            SchemaObjectKind::Sequence => Some(
                "SELECT DISTINCT refn.nspname AS ref_schema, refc.relname AS ref_name, refc.relkind::text AS ref_kind \
                 FROM pg_class c \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 JOIN pg_depend d ON d.classid = 'pg_class'::regclass AND d.objid = c.oid \
                 JOIN pg_class refc ON d.refclassid = 'pg_class'::regclass AND refc.oid = d.refobjid \
                 JOIN pg_namespace refn ON refn.oid = refc.relnamespace \
                 WHERE c.relkind = 'S' AND n.nspname = COALESCE($1, current_schema()) AND c.relname = $2 AND refc.oid <> c.oid",
            ),
            SchemaObjectKind::Trigger => Some(
                "SELECT DISTINCT ref_schema, ref_name, ref_kind FROM ( \
                   SELECT refn.nspname AS ref_schema, refc.relname AS ref_name, refc.relkind::text AS ref_kind \
                   FROM pg_trigger t \
                   JOIN pg_class c ON c.oid = t.tgrelid \
                   JOIN pg_namespace n ON n.oid = c.relnamespace \
                   JOIN pg_depend d ON d.classid = 'pg_trigger'::regclass AND d.objid = t.oid \
                   JOIN pg_class refc ON d.refclassid = 'pg_class'::regclass AND refc.oid = d.refobjid \
                   JOIN pg_namespace refn ON refn.oid = refc.relnamespace \
                   WHERE NOT t.tgisinternal AND n.nspname = COALESCE($1, current_schema()) AND t.tgname = $2 \
                   UNION \
                   SELECT fn.nspname AS ref_schema, p.proname AS ref_name, 'f' AS ref_kind \
                   FROM pg_trigger t \
                   JOIN pg_class c ON c.oid = t.tgrelid \
                   JOIN pg_namespace n ON n.oid = c.relnamespace \
                   JOIN pg_proc p ON p.oid = t.tgfoid \
                   JOIN pg_namespace fn ON fn.oid = p.pronamespace \
                   WHERE NOT t.tgisinternal AND n.nspname = COALESCE($1, current_schema()) AND t.tgname = $2 \
                 ) deps",
            ),
            SchemaObjectKind::Procedure => Some(
                "SELECT DISTINCT ref_schema, ref_name, ref_kind FROM ( \
                   SELECT refn.nspname AS ref_schema, refc.relname AS ref_name, refc.relkind::text AS ref_kind \
                   FROM pg_proc p \
                   JOIN pg_namespace n ON n.oid = p.pronamespace \
                   JOIN pg_depend d ON d.classid = 'pg_proc'::regclass AND d.objid = p.oid \
                   JOIN pg_class refc ON d.refclassid = 'pg_class'::regclass AND refc.oid = d.refobjid \
                   JOIN pg_namespace refn ON refn.oid = refc.relnamespace \
                   WHERE p.prokind = 'p' AND n.nspname = COALESCE($1, current_schema()) AND p.proname = $2 \
                   UNION \
                   SELECT refn.nspname AS ref_schema, refp.proname AS ref_name, refp.prokind::text AS ref_kind \
                   FROM pg_proc p \
                   JOIN pg_namespace n ON n.oid = p.pronamespace \
                   JOIN pg_depend d ON d.classid = 'pg_proc'::regclass AND d.objid = p.oid \
                   JOIN pg_proc refp ON d.refclassid = 'pg_proc'::regclass AND refp.oid = d.refobjid \
                   JOIN pg_namespace refn ON refn.oid = refp.pronamespace \
                   WHERE p.prokind = 'p' AND n.nspname = COALESCE($1, current_schema()) AND p.proname = $2 AND refp.oid <> p.oid \
                 ) deps",
            ),
            SchemaObjectKind::Function => Some(
                "SELECT DISTINCT ref_schema, ref_name, ref_kind FROM ( \
                   SELECT refn.nspname AS ref_schema, refc.relname AS ref_name, refc.relkind::text AS ref_kind \
                   FROM pg_proc p \
                   JOIN pg_namespace n ON n.oid = p.pronamespace \
                   JOIN pg_depend d ON d.classid = 'pg_proc'::regclass AND d.objid = p.oid \
                   JOIN pg_class refc ON d.refclassid = 'pg_class'::regclass AND refc.oid = d.refobjid \
                   JOIN pg_namespace refn ON refn.oid = refc.relnamespace \
                   WHERE p.prokind = 'f' AND n.nspname = COALESCE($1, current_schema()) AND p.proname = $2 \
                   UNION \
                   SELECT refn.nspname AS ref_schema, refp.proname AS ref_name, refp.prokind::text AS ref_kind \
                   FROM pg_proc p \
                   JOIN pg_namespace n ON n.oid = p.pronamespace \
                   JOIN pg_depend d ON d.classid = 'pg_proc'::regclass AND d.objid = p.oid \
                   JOIN pg_proc refp ON d.refclassid = 'pg_proc'::regclass AND refp.oid = d.refobjid \
                   JOIN pg_namespace refn ON refn.oid = refp.pronamespace \
                   WHERE p.prokind = 'f' AND n.nspname = COALESCE($1, current_schema()) AND p.proname = $2 AND refp.oid <> p.oid \
                 ) deps",
            ),
        }
    }

    fn template_ddl(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String> {
        let q = qual(ns, name, quote_double);
        match kind {
            SchemaObjectKind::View => {
                Some(format!("CREATE OR REPLACE VIEW {q} AS\nSELECT 1 AS id;"))
            }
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
            SchemaObjectKind::MaterializedView => {
                Some(format!("DROP MATERIALIZED VIEW IF EXISTS {q}"))
            }
            SchemaObjectKind::Sequence => Some(format!("DROP SEQUENCE IF EXISTS {q}")),
            SchemaObjectKind::Trigger => {
                // PostgreSQL DROP TRIGGER 必须指定真实表名；支持 "table.trigger" 编码，拒绝硬编码占位表名
                let (table, trig) = name.split_once('.')?;
                let table = table.trim();
                let trig = trig.trim();
                if table.is_empty() || trig.is_empty() {
                    return None;
                }
                Some(format!(
                    "DROP TRIGGER IF EXISTS {} ON {}",
                    quote_double(trig),
                    qual(ns, table, quote_double)
                ))
            }
            SchemaObjectKind::Procedure => Some(format!("DROP PROCEDURE IF EXISTS {q}")),
            SchemaObjectKind::Function => Some(format!("DROP FUNCTION IF EXISTS {q}")),
        }
    }

    fn drop_sql_for_table(
        &self,
        kind: SchemaObjectKind,
        ns: Option<&str>,
        name: &str,
        table_name: Option<&str>,
    ) -> Option<String> {
        if kind == SchemaObjectKind::Trigger
            && let Some(table) = table_name.map(str::trim).filter(|s| !s.is_empty())
        {
            let trig = name
                .split_once('.')
                .map(|(_, t)| t.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or(name.trim());
            if trig.is_empty() {
                return None;
            }
            return Some(format!(
                "DROP TRIGGER IF EXISTS {} ON {}",
                quote_double(trig),
                qual(ns, table, quote_double)
            ));
        }
        self.drop_sql(kind, ns, name)
    }

    fn refresh_sql(&self, ns: Option<&str>, name: &str) -> Option<String> {
        Some(format!(
            "REFRESH MATERIALIZED VIEW {}",
            qual(ns, name, quote_double)
        ))
    }

    fn toggle_trigger_sql(&self, ns: Option<&str>, name: &str, enable: bool) -> Option<String> {
        let verb = if enable { "ENABLE" } else { "DISABLE" };
        let (table, trig) = name.split_once('.')?;
        let table = table.trim();
        let trig = trig.trim();
        if table.is_empty() || trig.is_empty() {
            return None;
        }
        Some(format!(
            "ALTER TABLE {} {verb} TRIGGER {}",
            qual(ns, table, quote_double),
            quote_double(trig)
        ))
    }

    fn toggle_trigger_sql_for_table(
        &self,
        ns: Option<&str>,
        name: &str,
        table_name: Option<&str>,
        enable: bool,
    ) -> Option<String> {
        let verb = if enable { "ENABLE" } else { "DISABLE" };
        if let Some(table) = table_name.map(str::trim).filter(|s| !s.is_empty()) {
            let trig = name
                .split_once('.')
                .map(|(_, t)| t.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or(name.trim());
            if trig.is_empty() {
                return None;
            }
            return Some(format!(
                "ALTER TABLE {} {verb} TRIGGER {}",
                qual(ns, table, quote_double),
                quote_double(trig)
            ));
        }
        self.toggle_trigger_sql(ns, name, enable)
    }

    fn routine_parameters_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::Procedure => Some(
                "SELECT COALESCE(NULLIF(p.proargnames[s.i], ''), 'arg_' || s.i::text) AS param_name, \
                 CASE COALESCE(p.proargmodes[s.i], 'i') \
                   WHEN 'i' THEN 'IN' WHEN 'o' THEN 'OUT' WHEN 'b' THEN 'INOUT' \
                   WHEN 'v' THEN 'IN' WHEN 't' THEN 'OUT' ELSE 'IN' END AS param_mode, \
                 format_type(COALESCE(p.proallargtypes[s.i], p.proargtypes[s.i - 1]), NULL) AS data_type, \
                 true AS nullable, \
                 NULL AS default_value, \
                 s.i AS ordinal_position, \
                 p.oid::text AS specific_name \
                 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                 CROSS JOIN LATERAL generate_series(1, COALESCE(array_length(p.proallargtypes, 1), p.pronargs)) AS s(i) \
                 WHERE p.prokind = 'p' AND n.nspname = COALESCE($1, current_schema()) AND p.proname = $2 \
                 ORDER BY p.oid, s.i",
            ),
            SchemaObjectKind::Function => Some(
                "SELECT COALESCE(NULLIF(p.proargnames[s.i], ''), 'arg_' || s.i::text) AS param_name, \
                 CASE COALESCE(p.proargmodes[s.i], 'i') \
                   WHEN 'i' THEN 'IN' WHEN 'o' THEN 'OUT' WHEN 'b' THEN 'INOUT' \
                   WHEN 'v' THEN 'IN' WHEN 't' THEN 'OUT' ELSE 'IN' END AS param_mode, \
                 format_type(COALESCE(p.proallargtypes[s.i], p.proargtypes[s.i - 1]), NULL) AS data_type, \
                 true AS nullable, \
                 NULL AS default_value, \
                 s.i AS ordinal_position, \
                 p.oid::text AS specific_name \
                 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                 CROSS JOIN LATERAL generate_series(1, COALESCE(array_length(p.proallargtypes, 1), p.pronargs)) AS s(i) \
                 WHERE p.prokind = 'f' AND n.nspname = COALESCE($1, current_schema()) AND p.proname = $2 \
                 ORDER BY p.oid, s.i",
            ),
            _ => None,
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
                "SELECT OWNER AS schema_name, TRIGGER_NAME AS object_name, STATUS AS status, \
                 TABLE_NAME AS subtype \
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
            SchemaObjectKind::View => Some(format!(
                "CREATE OR REPLACE VIEW {q} AS\nSELECT 1 AS ID FROM DUAL"
            )),
            SchemaObjectKind::MaterializedView => Some(format!(
                "CREATE MATERIALIZED VIEW {q} AS\nSELECT 1 AS ID FROM DUAL"
            )),
            SchemaObjectKind::Sequence => Some(format!(
                "CREATE SEQUENCE {q} START WITH 1 INCREMENT BY 1 NOCACHE"
            )),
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
        let target = qual(ns, name, quote_double);
        Some(format!(
            "BEGIN DBMS_MVIEW.REFRESH('{}', 'C'); END;",
            target.replace('\'', "''")
        ))
    }

    fn toggle_trigger_sql(&self, ns: Option<&str>, name: &str, enable: bool) -> Option<String> {
        let verb = if enable { "ENABLE" } else { "DISABLE" };
        Some(format!(
            "ALTER TRIGGER {} {verb}",
            qual(ns, name, quote_double)
        ))
    }

    fn routine_parameters_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::Procedure | SchemaObjectKind::Function => Some(
                "SELECT NVL(ARGUMENT_NAME, 'RETURN_VALUE') AS param_name, \
                 CASE WHEN POSITION = 0 THEN 'RETURN' \
                      WHEN IN_OUT = 'IN/OUT' THEN 'INOUT' \
                      ELSE IN_OUT END AS param_mode, \
                 DATA_TYPE AS data_type, \
                 1 AS nullable, \
                 DEFAULT_VALUE AS default_value, \
                 POSITION AS ordinal_position, \
                 OVERLOAD AS specific_name \
                 FROM ALL_ARGUMENTS \
                 WHERE UPPER(OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) \
                 AND UPPER(OBJECT_NAME) = UPPER(?) \
                 AND PACKAGE_NAME IS NULL AND DATA_LEVEL = 0 \
                 ORDER BY NVL(OVERLOAD, '0'), POSITION",
            ),
            _ => None,
        }
    }

    fn oracle_table_storage_sql(&self) -> Option<&'static str> {
        Some(
            "SELECT t.OWNER AS owner, t.TABLE_NAME AS table_name, t.TABLESPACE_NAME AS tablespace_name, \
             t.PARTITIONED AS partitioned, t.TEMPORARY AS temporary, t.COMPRESSION AS compression, \
             t.PCT_FREE AS pct_free, t.INITIAL_EXTENT AS initial_extent, t.NEXT_EXTENT AS next_extent, \
             t.NUM_ROWS AS num_rows, t.BLOCKS AS blocks, \
             p.PARTITIONING_TYPE AS partitioning_type, p.SUBPARTITIONING_TYPE AS subpartitioning_type, \
             p.PARTITION_COUNT AS partition_count \
             FROM ALL_TABLES t \
             LEFT JOIN ALL_PART_TABLES p ON p.OWNER = t.OWNER AND p.TABLE_NAME = t.TABLE_NAME \
             WHERE UPPER(t.OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) \
             AND UPPER(t.TABLE_NAME) = UPPER(?)",
        )
    }

    fn oracle_table_partitions_sql(&self) -> Option<&'static str> {
        Some(
            "SELECT PARTITION_NAME AS partition_name, PARTITION_POSITION AS partition_position, \
             TABLESPACE_NAME AS tablespace_name, HIGH_VALUE AS high_value, \
             NUM_ROWS AS num_rows, COMPRESSION AS compression \
             FROM ALL_TAB_PARTITIONS \
             WHERE UPPER(TABLE_OWNER) = UPPER(NVL(?, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))) \
             AND UPPER(TABLE_NAME) = UPPER(?) \
             ORDER BY PARTITION_POSITION",
        )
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
                 CASE WHEN t.is_disabled = 1 THEN 'DISABLED' ELSE 'ENABLED' END AS status, \
                 o.name AS subtype \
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

    fn detail_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::Sequence => Some(
                "SELECT CONCAT('CREATE SEQUENCE ', QUOTENAME(s.name), '.', QUOTENAME(seq.name), \
                 ' START WITH ', CAST(seq.start_value AS NVARCHAR(64)), \
                 ' INCREMENT BY ', CAST(seq.increment AS NVARCHAR(64)), \
                 ' MINVALUE ', CAST(seq.minimum_value AS NVARCHAR(64)), \
                 ' MAXVALUE ', CAST(seq.maximum_value AS NVARCHAR(64)), \
                 CASE WHEN seq.is_cycling = 1 THEN ' CYCLE' ELSE ' NO CYCLE' END, \
                 CASE WHEN seq.cache_size IS NOT NULL THEN CONCAT(' CACHE ', seq.cache_size) ELSE '' END, \
                 ';') AS source, \
                 CAST(seq.start_value AS NVARCHAR(64)) AS start_value, \
                 CAST(seq.minimum_value AS NVARCHAR(64)) AS min_value, \
                 CAST(seq.maximum_value AS NVARCHAR(64)) AS max_value, \
                 CAST(seq.increment AS NVARCHAR(64)) AS increment_by, \
                 seq.is_cycling AS cycle, \
                 seq.cache_size AS cache_size, \
                 CAST(seq.current_value AS NVARCHAR(64)) AS last_value \
                 FROM sys.sequences seq \
                 JOIN sys.schemas s ON s.schema_id = seq.schema_id \
                 WHERE s.name = COALESCE(@P1, SCHEMA_NAME()) AND seq.name = @P2",
            ),
            SchemaObjectKind::View
            | SchemaObjectKind::Trigger
            | SchemaObjectKind::Procedure
            | SchemaObjectKind::Function => Some(
                "SELECT m.definition AS source FROM sys.sql_modules m \
                 JOIN sys.objects o ON o.object_id = m.object_id JOIN sys.schemas s ON s.schema_id = o.schema_id \
                 WHERE s.name = COALESCE(@P1, SCHEMA_NAME()) AND o.name = @P2",
            ),
            _ => None,
        }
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
            SchemaObjectKind::View => {
                Some(format!("CREATE OR ALTER VIEW {q} AS\nSELECT 1 AS id\nGO"))
            }
            SchemaObjectKind::Sequence => Some(format!(
                "CREATE SEQUENCE {q} START WITH 1 INCREMENT BY 1\nGO"
            )),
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
        let (table, trig) = name.split_once('.')?;
        let table = table.trim();
        let trig = trig.trim();
        if table.is_empty() || trig.is_empty() {
            return None;
        }
        Some(format!(
            "{verb} TRIGGER {} ON {}",
            qual(ns, trig, quote_bracket),
            qual(ns, table, quote_bracket)
        ))
    }

    fn toggle_trigger_sql_for_table(
        &self,
        ns: Option<&str>,
        name: &str,
        table_name: Option<&str>,
        enable: bool,
    ) -> Option<String> {
        let verb = if enable { "ENABLE" } else { "DISABLE" };
        if let Some(table) = table_name.map(str::trim).filter(|s| !s.is_empty()) {
            let trig = name
                .split_once('.')
                .map(|(_, t)| t.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or(name.trim());
            if trig.is_empty() {
                return None;
            }
            return Some(format!(
                "{verb} TRIGGER {} ON {}",
                qual(ns, trig, quote_bracket),
                qual(ns, table, quote_bracket)
            ));
        }
        self.toggle_trigger_sql(ns, name, enable)
    }

    fn routine_parameters_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::Procedure | SchemaObjectKind::Function => Some(
                "SELECT COALESCE(NULLIF(pm.name, ''), 'RETURN_VALUE') AS param_name, \
                 CASE WHEN pm.parameter_id = 0 THEN 'RETURN' \
                      WHEN pm.is_output = 1 THEN 'INOUT' \
                      ELSE 'IN' END AS param_mode, \
                 TYPE_NAME(pm.user_type_id) AS data_type, \
                 pm.is_nullable AS nullable, \
                 CAST(pm.default_value AS NVARCHAR(MAX)) AS default_value, \
                 pm.parameter_id AS ordinal_position, \
                 o.name AS specific_name \
                 FROM sys.parameters pm \
                 JOIN sys.objects o ON o.object_id = pm.object_id \
                 JOIN sys.schemas s ON s.schema_id = o.schema_id \
                 WHERE s.name = COALESCE(@P1, SCHEMA_NAME()) AND o.name = @P2 \
                 ORDER BY pm.parameter_id",
            ),
            _ => None,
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
                "SELECT 'main' AS schema_name, name AS object_name, 'VALID' AS status, tbl_name AS subtype \
                 FROM sqlite_master WHERE type = 'trigger' ORDER BY name",
            ),
            _ => None,
        }
    }

    fn detail_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::View => {
                Some("SELECT sql AS source FROM sqlite_master WHERE type = 'view' AND name = ?")
            }
            SchemaObjectKind::Trigger => {
                Some("SELECT sql AS source FROM sqlite_master WHERE type = 'trigger' AND name = ?")
            }
            _ => None,
        }
    }

    fn template_ddl(
        &self,
        kind: SchemaObjectKind,
        _ns: Option<&str>,
        name: &str,
    ) -> Option<String> {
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
                 FROM system.tables WHERE engine = 'View' AND database = coalesce(?, currentDatabase()) ORDER BY name",
            ),
            SchemaObjectKind::MaterializedView => Some(
                "SELECT database AS schema_name, name AS object_name, 'VALID' AS status \
                 FROM system.tables WHERE engine = 'MaterializedView' AND database = coalesce(?, currentDatabase()) ORDER BY name",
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
                "SELECT create_table_query AS source FROM system.tables WHERE database = coalesce(?, currentDatabase()) AND name = ?",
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
            SchemaObjectKind::View => {
                Some(format!("CREATE OR REPLACE VIEW {q} AS\nSELECT 1 AS id;"))
            }
            SchemaObjectKind::MaterializedView => Some(format!(
                "CREATE MATERIALIZED VIEW {q} ENGINE = Memory AS\nSELECT 1 AS id;"
            )),
            SchemaObjectKind::Function => Some(format!(
                "CREATE OR REPLACE FUNCTION {} AS (x) -> x + 1;",
                quote_backtick(name)
            )),
            _ => None,
        }
    }

    fn drop_sql(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String> {
        let q = qual(ns, name, quote_backtick);
        match kind {
            SchemaObjectKind::View | SchemaObjectKind::MaterializedView => {
                Some(format!("DROP VIEW IF EXISTS {q}"))
            }
            SchemaObjectKind::Function => {
                Some(format!("DROP FUNCTION IF EXISTS {}", quote_backtick(name)))
            }
            _ => None,
        }
    }

    fn refresh_sql(&self, ns: Option<&str>, name: &str) -> Option<String> {
        Some(format!(
            "SYSTEM REFRESH VIEW {}",
            qual(ns, name, quote_backtick)
        ))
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
                "SELECT TRIGGER_SCHEMA AS schema_name, TRIGGER_NAME AS object_name, 'VALID' AS status, \
                 TABLE_NAME AS subtype \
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
            SchemaObjectKind::View => {
                Some(format!("CREATE OR REPLACE VIEW {q} AS\nSELECT 1 AS ID;"))
            }
            SchemaObjectKind::Sequence => {
                Some(format!("CREATE SEQUENCE {q} START WITH 1 INCREMENT BY 1;"))
            }
            SchemaObjectKind::Trigger => Some(format!(
                "CREATE TRIGGER {q} AFTER INSERT ON \"TARGET_TABLE\" FOR EACH ROW CALL \"com.example.MyTrigger\";"
            )),
            SchemaObjectKind::Function => Some(format!(
                "CREATE ALIAS {q} AS $$ int f(int x) {{ return x; }} $$;"
            )),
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

    fn routine_parameters_sql(&self, kind: SchemaObjectKind) -> Option<&'static str> {
        match kind {
            SchemaObjectKind::Function => Some(
                "SELECT PARAMETER_NAME AS param_name, \
                 COALESCE(PARAMETER_MODE, 'IN') AS param_mode, \
                 DATA_TYPE AS data_type, \
                 1 AS nullable, \
                 PARAMETER_DEFAULT AS default_value, \
                 ORDINAL_POSITION AS ordinal_position, \
                 SPECIFIC_NAME AS specific_name \
                 FROM INFORMATION_SCHEMA.PARAMETERS \
                 WHERE SPECIFIC_SCHEMA = COALESCE(?, SCHEMA()) AND SPECIFIC_NAME = ? \
                 ORDER BY ORDINAL_POSITION",
            ),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bug28_oracle_all_source_detail_sql_filters_by_object_type() {
        let trig = ORACLE_OBJECT_SQL
            .detail_sql(SchemaObjectKind::Trigger)
            .unwrap();
        assert!(trig.contains("ALL_SOURCE") && trig.contains("AND TYPE = 'TRIGGER'"));
        assert_eq!(trig.matches('?').count(), 2);

        let proc_sql = ORACLE_OBJECT_SQL
            .detail_sql(SchemaObjectKind::Procedure)
            .unwrap();
        assert!(proc_sql.contains("ALL_SOURCE") && proc_sql.contains("AND TYPE = 'PROCEDURE'"));
        assert_eq!(proc_sql.matches('?').count(), 2);

        let fn_sql = ORACLE_OBJECT_SQL
            .detail_sql(SchemaObjectKind::Function)
            .unwrap();
        assert!(fn_sql.contains("ALL_SOURCE") && fn_sql.contains("AND TYPE = 'FUNCTION'"));
        assert_eq!(fn_sql.matches('?').count(), 2);
    }

    #[test]
    fn pg_and_mssql_triggers_require_real_table_name_without_hardcoded_placeholder() {
        let pg_list = POSTGRESQL_OBJECT_SQL
            .list_sql(SchemaObjectKind::Trigger)
            .unwrap();
        assert!(pg_list.contains("c.relname AS subtype"));
        assert_eq!(
            POSTGRESQL_OBJECT_SQL.drop_sql(SchemaObjectKind::Trigger, Some("public"), "trg_audit"),
            None
        );
        assert_eq!(
            POSTGRESQL_OBJECT_SQL
                .drop_sql(
                    SchemaObjectKind::Trigger,
                    Some("public"),
                    "orders.trg_audit"
                )
                .as_deref(),
            Some("DROP TRIGGER IF EXISTS \"trg_audit\" ON \"public\".\"orders\"")
        );
        assert_eq!(
            POSTGRESQL_OBJECT_SQL
                .drop_sql_for_table(
                    SchemaObjectKind::Trigger,
                    Some("public"),
                    "trg_audit",
                    Some("orders")
                )
                .as_deref(),
            Some("DROP TRIGGER IF EXISTS \"trg_audit\" ON \"public\".\"orders\"")
        );
        assert_eq!(
            POSTGRESQL_OBJECT_SQL.toggle_trigger_sql(Some("public"), "trg_audit", false),
            None
        );
        assert_eq!(
            POSTGRESQL_OBJECT_SQL
                .toggle_trigger_sql_for_table(Some("public"), "trg_audit", Some("orders"), false)
                .as_deref(),
            Some("ALTER TABLE \"public\".\"orders\" DISABLE TRIGGER \"trg_audit\"")
        );

        let ms_list = SQLSERVER_OBJECT_SQL
            .list_sql(SchemaObjectKind::Trigger)
            .unwrap();
        assert!(ms_list.contains("o.name AS subtype"));
        assert_eq!(
            SQLSERVER_OBJECT_SQL.toggle_trigger_sql(Some("dbo"), "trg_audit", true),
            None
        );
        assert_eq!(
            SQLSERVER_OBJECT_SQL
                .toggle_trigger_sql_for_table(Some("dbo"), "trg_audit", Some("orders"), true)
                .as_deref(),
            Some("ENABLE TRIGGER [dbo].[trg_audit] ON [dbo].[orders]")
        );
    }

    #[test]
    fn clickhouse_list_and_detail_honor_schema_parameter() {
        let view_list = CLICKHOUSE_OBJECT_SQL
            .list_sql(SchemaObjectKind::View)
            .unwrap();
        assert!(view_list.contains("coalesce(?, currentDatabase())"));
        assert_eq!(view_list.matches('?').count(), 1);

        let mv_list = CLICKHOUSE_OBJECT_SQL
            .list_sql(SchemaObjectKind::MaterializedView)
            .unwrap();
        assert!(mv_list.contains("coalesce(?, currentDatabase())"));

        let view_detail = CLICKHOUSE_OBJECT_SQL
            .detail_sql(SchemaObjectKind::View)
            .unwrap();
        assert!(view_detail.contains("coalesce(?, currentDatabase())"));
        assert_eq!(view_detail.matches('?').count(), 2);
    }

    #[test]
    fn routine_parameters_and_oracle_table_storage_sql_available() {
        assert!(
            MYSQL_OBJECT_SQL
                .routine_parameters_sql(SchemaObjectKind::Procedure)
                .is_some()
        );
        assert!(
            MYSQL_OBJECT_SQL
                .routine_parameters_sql(SchemaObjectKind::Function)
                .is_some()
        );
        assert!(
            POSTGRESQL_OBJECT_SQL
                .routine_parameters_sql(SchemaObjectKind::Procedure)
                .is_some()
        );
        assert!(
            POSTGRESQL_OBJECT_SQL
                .routine_parameters_sql(SchemaObjectKind::Function)
                .is_some()
        );
        assert!(
            ORACLE_OBJECT_SQL
                .routine_parameters_sql(SchemaObjectKind::Procedure)
                .is_some()
        );
        assert!(
            ORACLE_OBJECT_SQL
                .routine_parameters_sql(SchemaObjectKind::Function)
                .is_some()
        );
        assert!(
            SQLSERVER_OBJECT_SQL
                .routine_parameters_sql(SchemaObjectKind::Procedure)
                .is_some()
        );
        assert!(
            H2_OBJECT_SQL
                .routine_parameters_sql(SchemaObjectKind::Function)
                .is_some()
        );

        let storage = ORACLE_OBJECT_SQL.oracle_table_storage_sql().unwrap();
        assert!(storage.contains("ALL_TABLES") && storage.contains("ALL_PART_TABLES"));
        assert_eq!(storage.matches('?').count(), 2);
        let parts = ORACLE_OBJECT_SQL.oracle_table_partitions_sql().unwrap();
        assert!(parts.contains("ALL_TAB_PARTITIONS"));
        assert_eq!(parts.matches('?').count(), 2);
    }

    #[test]
    fn p2_4_fixes_mssql_sequence_detail_pg_non_view_dependencies_and_oracle_mv_refresh_quoting() {
        // SQL Server Sequence detail must query sys.sequences (not sys.sql_modules)
        let seq_sql = SQLSERVER_OBJECT_SQL
            .detail_sql(SchemaObjectKind::Sequence)
            .unwrap();
        assert!(seq_sql.contains("sys.sequences"));
        assert!(!seq_sql.contains("sys.sql_modules"));
        assert!(seq_sql.contains("@P1") && seq_sql.contains("@P2"));
        assert_eq!(
            SQLSERVER_OBJECT_SQL.detail_sql(SchemaObjectKind::MaterializedView),
            None
        );

        // PostgreSQL dependencies_sql must support non-view objects without requiring pg_rewrite
        let pg_seq_dep = POSTGRESQL_OBJECT_SQL
            .dependencies_sql(SchemaObjectKind::Sequence)
            .unwrap();
        assert!(!pg_seq_dep.contains("pg_rewrite") && pg_seq_dep.contains("c.relkind = 'S'"));
        let pg_trig_dep = POSTGRESQL_OBJECT_SQL
            .dependencies_sql(SchemaObjectKind::Trigger)
            .unwrap();
        assert!(!pg_trig_dep.contains("pg_rewrite") && pg_trig_dep.contains("pg_trigger"));
        let pg_fn_dep = POSTGRESQL_OBJECT_SQL
            .dependencies_sql(SchemaObjectKind::Function)
            .unwrap();
        assert!(!pg_fn_dep.contains("pg_rewrite") && pg_fn_dep.contains("p.prokind = 'f'"));
        let pg_proc_dep = POSTGRESQL_OBJECT_SQL
            .dependencies_sql(SchemaObjectKind::Procedure)
            .unwrap();
        assert!(!pg_proc_dep.contains("pg_rewrite") && pg_proc_dep.contains("p.prokind = 'p'"));

        // Oracle MV refresh_sql must double-quote schema and object name (prevents case/comma issues)
        assert_eq!(
            ORACLE_OBJECT_SQL
                .refresh_sql(Some("App"), "mv_sales")
                .as_deref(),
            Some("BEGIN DBMS_MVIEW.REFRESH('\"App\".\"mv_sales\"', 'C'); END;")
        );
        assert_eq!(
            ORACLE_OBJECT_SQL
                .refresh_sql(Some("HR"), "mv_a,mv_b")
                .as_deref(),
            Some("BEGIN DBMS_MVIEW.REFRESH('\"HR\".\"mv_a,mv_b\"', 'C'); END;")
        );
        assert_eq!(
            ORACLE_OBJECT_SQL.refresh_sql(None, "mv'1").as_deref(),
            Some("BEGIN DBMS_MVIEW.REFRESH('\"mv''1\"', 'C'); END;")
        );
    }
}
