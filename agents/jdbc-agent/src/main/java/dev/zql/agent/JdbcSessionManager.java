package dev.zql.agent;

import java.math.BigDecimal;
import java.sql.Blob;
import java.sql.Clob;
import java.sql.Connection;
import java.sql.DatabaseMetaData;
import java.sql.Date;
import java.sql.PreparedStatement;
import java.sql.ResultSet;
import java.sql.ResultSetMetaData;
import java.sql.SQLException;
import java.sql.SQLWarning;
import java.sql.SQLXML;
import java.sql.Statement;
import java.sql.Time;
import java.sql.Timestamp;
import java.sql.Types;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Manages live JDBC sessions, cancellation hooks, resilient value decoding, and metadata inspection.
 */
public final class JdbcSessionManager {
    private final DriverLoader driverLoader;
    private final ConcurrentHashMap<String, SessionHolder> sessions = new ConcurrentHashMap<>();

    public JdbcSessionManager(DriverLoader driverLoader) {
        this.driverLoader = driverLoader;
    }

    public Object dispatch(String method, Map<String, Object> params) throws Exception {
        return switch (method) {
            case "session.open" -> openSession(params);
            case "session.close" -> closeSession(params);
            case "session.ping" -> ping(params);
            case "session.server_info" -> serverInfo(params);
            case "session.query" -> executeQuery(params);
            case "session.update" -> executeUpdate(params);
            case "session.batch" -> executeBatch(params);
            case "session.cancel" -> cancelExecution(params);
            case "session.tx_begin" -> beginTransaction(params);
            case "session.tx_commit" -> commitTransaction(params);
            case "session.tx_rollback" -> rollbackTransaction(params);
            case "session.current_namespace" -> currentNamespace(params);
            case "session.activate_namespace" -> activateNamespace(params);
            case "session.list_namespaces" -> listNamespaces(params);
            case "session.list_objects" -> listObjects(params);
            case "session.inspect_columns" -> inspectColumns(params);
            case "session.inspect_indexes" -> inspectIndexes(params);
            case "session.inspect_foreign_keys" -> inspectForeignKeys(params);
            case "session.inspect_ddl" -> inspectDdl(params);
            default -> throw new RpcException(-32601, 400, "未知的驱动代理方法：" + method);
        };
    }

    public void closeAll() {
        for (SessionHolder holder : sessions.values()) {
            holder.closeQuietly();
        }
        sessions.clear();
    }

    private SessionHolder requireSession(Map<String, Object> params) throws RpcException {
        String sessionId = str(params.get("sessionId"));
        SessionHolder holder = sessionId != null ? sessions.get(sessionId) : null;
        if (holder == null) {
            throw new RpcException(-32002, 502, "外部驱动会话不存在或已关闭：" + sessionId);
        }
        return holder;
    }

    private Map<String, Object> openSession(Map<String, Object> params) throws Exception {
        String dbType = strOrDefault(params.get("dbType"), "unknown");
        String jdbcUrl = str(params.get("jdbcUrl"));
        if (jdbcUrl == null || jdbcUrl.isBlank()) {
            throw new RpcException(-32602, 400, "jdbcUrl 不能为空");
        }
        String username = strOrDefault(params.get("username"), "");
        String password = strOrDefault(params.get("password"), "");
        String defaultSchema = str(params.get("defaultSchema"));
        int connectTimeoutSecs = intOrDefault(params.get("connectTimeoutSecs"), 10);

        Connection conn;
        try {
            conn = driverLoader.openConnection(dbType, jdbcUrl, username, password, connectTimeoutSecs);
        } catch (DriverLoader.MissingDriverException e) {
            throw new RpcException(-32001, 501, e.getMessage());
        } catch (SQLException e) {
            throw new RpcException(-32002, 502, "JDBC 连接失败：" + cleanSqlError(e));
        }

        if (defaultSchema != null && !defaultSchema.isBlank()) {
            tryActivateNamespace(conn, dbType, defaultSchema);
        }

        String sessionId = "jdbc-" + UUID.randomUUID();
        SessionHolder holder = new SessionHolder(sessionId, dbType, conn);
        sessions.put(sessionId, holder);

        Map<String, Object> out = new LinkedHashMap<>();
        out.put("sessionId", sessionId);
        return out;
    }

    private Map<String, Object> closeSession(Map<String, Object> params) {
        String sessionId = str(params.get("sessionId"));
        if (sessionId != null) {
            SessionHolder removed = sessions.remove(sessionId);
            if (removed != null) {
                removed.closeQuietly();
            }
        }
        return Map.of("ok", true);
    }

    private Map<String, Object> ping(Map<String, Object> params) throws Exception {
        SessionHolder holder = requireSession(params);
        synchronized (holder.lock) {
            try {
                if (holder.conn.isValid(5)) {
                    return Map.of("ok", true);
                }
            } catch (Throwable ignored) {
            }
            String probe = isOracleLike(holder.dbType) ? "SELECT 1 FROM DUAL" : "SELECT 1";
            try (Statement st = holder.conn.createStatement()) {
                st.setQueryTimeout(5);
                st.execute(probe);
            }
            return Map.of("ok", true);
        }
    }

    private Map<String, Object> serverInfo(Map<String, Object> params) throws Exception {
        SessionHolder holder = requireSession(params);
        synchronized (holder.lock) {
            DatabaseMetaData md = holder.conn.getMetaData();
            String product = safeMeta(() -> md.getDatabaseProductName(), holder.dbType);
            String version = safeMeta(() -> md.getDatabaseProductVersion(), "unknown");
            String driverName = safeMeta(() -> md.getDriverName(), "jdbc")
                + " " + safeMeta(() -> md.getDriverVersion(), "");
            String currentNs = detectCurrentNamespace(holder.conn, holder.dbType);
            String currentUser = safeMeta(() -> md.getUserName(), null);

            Map<String, Object> out = new LinkedHashMap<>();
            out.put("dbType", holder.dbType);
            out.put("productName", product);
            out.put("productVersion", version);
            out.put("driverName", "jdbc-agent (" + driverName.trim() + ")");
            out.put("currentNamespace", currentNs);
            out.put("currentUser", currentUser);
            return out;
        }
    }

    private Map<String, Object> executeQuery(Map<String, Object> params) throws Exception {
        SessionHolder holder = requireSession(params);
        String sql = strOrDefault(params.get("sql"), "");
        String requestId = strOrDefault(params.get("requestId"), UUID.randomUUID().toString());
        List<?> bindParams = asList(params.get("params"));
        int maxRows = intOrDefault(params.get("maxRows"), 0);
        int timeoutSecs = Math.max(1, intOrDefault(params.get("timeoutSecs"), 30));

        synchronized (holder.lock) {
            Statement stmt = null;
            try {
                boolean hasResultSet;
                if (bindParams.isEmpty()) {
                    stmt = holder.conn.createStatement();
                    stmt.setQueryTimeout(timeoutSecs);
                    if (maxRows > 0) {
                        stmt.setMaxRows(maxRows + 1);
                    }
                    holder.activeStatements.put(requestId, stmt);
                    hasResultSet = stmt.execute(sql);
                } else {
                    PreparedStatement ps = holder.conn.prepareStatement(sql);
                    stmt = ps;
                    ps.setQueryTimeout(timeoutSecs);
                    if (maxRows > 0) {
                        ps.setMaxRows(maxRows + 1);
                    }
                    bindParameters(ps, bindParams);
                    holder.activeStatements.put(requestId, ps);
                    hasResultSet = ps.execute();
                }

                List<Map<String, Object>> columns = new ArrayList<>();
                List<List<Object>> rows = new ArrayList<>();
                long affectedRows = 0;
                boolean hasMore = false;

                if (hasResultSet) {
                    try (ResultSet rs = stmt.getResultSet()) {
                        ResultSetMetaData rmd = rs.getMetaData();
                        int colCount = rmd.getColumnCount();
                        Map<String, Integer> seen = new HashMap<>();
                        for (int i = 1; i <= colCount; i++) {
                            final int colIdx = i;
                            String label = rmd.getColumnLabel(colIdx);
                            if (label == null || label.isEmpty()) {
                                label = rmd.getColumnName(colIdx);
                            }
                            if (label == null || label.isEmpty()) {
                                label = "col_" + colIdx;
                            }
                            int count = seen.getOrDefault(label, 0) + 1;
                            seen.put(label, count);
                            String key = count == 1 ? label : label + "_" + count;

                            Map<String, Object> col = new LinkedHashMap<>();
                            col.put("key", key);
                            col.put("label", label);
                            col.put("typeName", safeMeta(() -> rmd.getColumnTypeName(colIdx), null));
                            col.put("nullable", rmd.isNullable(colIdx) != ResultSetMetaData.columnNoNulls);
                            col.put("sourceTable", blankToNull(safeMeta(() -> rmd.getTableName(colIdx), null)));
                            col.put("sourceColumn", blankToNull(safeMeta(() -> rmd.getColumnName(colIdx), null)));
                            col.put("editable", false);
                            columns.add(col);
                        }

                        while (rs.next()) {
                            if (maxRows > 0 && rows.size() >= maxRows) {
                                hasMore = true;
                                break;
                            }
                            List<Object> row = new ArrayList<>(colCount);
                            for (int i = 1; i <= colCount; i++) {
                                row.add(decodeCell(rs, rmd, i));
                            }
                            rows.add(row);
                        }
                    }
                } else {
                    affectedRows = Math.max(0, stmt.getLargeUpdateCount());
                }

                List<String> warnings = collectWarnings(stmt.getWarnings());
                Map<String, Object> out = new LinkedHashMap<>();
                out.put("columns", columns);
                out.put("rows", rows);
                out.put("affectedRows", affectedRows);
                out.put("hasMore", hasMore);
                out.put("warnings", warnings);
                return out;
            } catch (SQLException e) {
                throw mapSqlException(e);
            } finally {
                holder.activeStatements.remove(requestId);
                if (stmt != null) {
                    try {
                        stmt.close();
                    } catch (Throwable ignored) {
                    }
                }
            }
        }
    }

    private Map<String, Object> executeUpdate(Map<String, Object> params) throws Exception {
        SessionHolder holder = requireSession(params);
        String sql = strOrDefault(params.get("sql"), "");
        String requestId = strOrDefault(params.get("requestId"), UUID.randomUUID().toString());
        List<?> bindParams = asList(params.get("params"));
        int timeoutSecs = Math.max(1, intOrDefault(params.get("timeoutSecs"), 30));

        synchronized (holder.lock) {
            Statement stmt = null;
            try {
                long affected;
                if (bindParams.isEmpty()) {
                    stmt = holder.conn.createStatement();
                    stmt.setQueryTimeout(timeoutSecs);
                    holder.activeStatements.put(requestId, stmt);
                    boolean isRs = stmt.execute(sql);
                    affected = isRs ? 0 : Math.max(0, stmt.getLargeUpdateCount());
                } else {
                    PreparedStatement ps = holder.conn.prepareStatement(sql);
                    stmt = ps;
                    ps.setQueryTimeout(timeoutSecs);
                    bindParameters(ps, bindParams);
                    holder.activeStatements.put(requestId, ps);
                    affected = Math.max(0, ps.executeLargeUpdate());
                }
                return Map.of("affectedRows", affected);
            } catch (SQLException e) {
                throw mapSqlException(e);
            } finally {
                holder.activeStatements.remove(requestId);
                if (stmt != null) {
                    try {
                        stmt.close();
                    } catch (Throwable ignored) {
                    }
                }
            }
        }
    }

    private Map<String, Object> executeBatch(Map<String, Object> params) throws Exception {
        SessionHolder holder = requireSession(params);
        String sql = strOrDefault(params.get("sql"), "");
        synchronized (holder.lock) {
            try (Statement stmt = holder.conn.createStatement()) {
                stmt.setQueryTimeout(15);
                stmt.execute(sql);
                return Map.of("ok", true);
            } catch (SQLException e) {
                throw mapSqlException(e);
            }
        }
    }

    private Map<String, Object> cancelExecution(Map<String, Object> params) {
        String sessionId = str(params.get("sessionId"));
        String targetRequestId = str(params.get("targetRequestId"));
        SessionHolder holder = sessionId != null ? sessions.get(sessionId) : null;
        boolean cancelled = false;
        if (holder != null) {
            if (targetRequestId != null) {
                Statement st = holder.activeStatements.get(targetRequestId);
                if (st != null) {
                    try {
                        st.cancel();
                        cancelled = true;
                    } catch (Throwable ignored) {
                    }
                }
            } else {
                for (Statement st : holder.activeStatements.values()) {
                    try {
                        st.cancel();
                        cancelled = true;
                    } catch (Throwable ignored) {
                    }
                }
            }
        }
        return Map.of("cancelled", cancelled);
    }

    private Map<String, Object> beginTransaction(Map<String, Object> params) throws Exception {
        SessionHolder holder = requireSession(params);
        synchronized (holder.lock) {
            holder.conn.setAutoCommit(false);
            return Map.of("ok", true);
        }
    }

    private Map<String, Object> commitTransaction(Map<String, Object> params) throws Exception {
        SessionHolder holder = requireSession(params);
        synchronized (holder.lock) {
            if (!holder.conn.getAutoCommit()) {
                holder.conn.commit();
                holder.conn.setAutoCommit(true);
            }
            return Map.of("ok", true);
        }
    }

    private Map<String, Object> rollbackTransaction(Map<String, Object> params) throws Exception {
        SessionHolder holder = requireSession(params);
        synchronized (holder.lock) {
            if (!holder.conn.getAutoCommit()) {
                holder.conn.rollback();
                holder.conn.setAutoCommit(true);
            }
            return Map.of("ok", true);
        }
    }

    private Map<String, Object> currentNamespace(Map<String, Object> params) throws Exception {
        SessionHolder holder = requireSession(params);
        synchronized (holder.lock) {
            Map<String, Object> out = new LinkedHashMap<>();
            out.put("namespace", detectCurrentNamespace(holder.conn, holder.dbType));
            return out;
        }
    }

    private Map<String, Object> activateNamespace(Map<String, Object> params) throws Exception {
        SessionHolder holder = requireSession(params);
        String namespace = strOrDefault(params.get("namespace"), "");
        synchronized (holder.lock) {
            if (!namespace.isBlank()) {
                tryActivateNamespace(holder.conn, holder.dbType, namespace);
            }
            return Map.of("ok", true);
        }
    }

    private Map<String, Object> listNamespaces(Map<String, Object> params) throws Exception {
        SessionHolder holder = requireSession(params);
        synchronized (holder.lock) {
            List<String> namespaces = new ArrayList<>();
            Set<String> seen = new HashSet<>();
            DatabaseMetaData md = holder.conn.getMetaData();
            boolean useCatalog = isCatalogNamespace(holder.dbType);

            if (useCatalog) {
                try (ResultSet rs = md.getCatalogs()) {
                    while (rs.next()) {
                        String cat = rs.getString(1);
                        if (cat != null && !cat.isBlank() && seen.add(cat)) {
                            namespaces.add(cat);
                        }
                    }
                } catch (Throwable ignored) {
                }
            } else {
                try (ResultSet rs = md.getSchemas()) {
                    while (rs.next()) {
                        String sch = rs.getString("TABLE_SCHEM");
                        if (sch != null && !sch.isBlank() && seen.add(sch)) {
                            namespaces.add(sch);
                        }
                    }
                } catch (Throwable ignored) {
                }
            }

            if (namespaces.isEmpty()) {
                String current = detectCurrentNamespace(holder.conn, holder.dbType);
                if (current != null && !current.isBlank()) {
                    namespaces.add(current);
                }
            }
            return Map.of("namespaces", namespaces);
        }
    }

    private Map<String, Object> listObjects(Map<String, Object> params) throws Exception {
        SessionHolder holder = requireSession(params);
        String ns = blankToNull(str(params.get("namespace")));
        synchronized (holder.lock) {
            DatabaseMetaData md = holder.conn.getMetaData();
            String catalog = isCatalogNamespace(holder.dbType) ? ns : null;
            String schema = isCatalogNamespace(holder.dbType) ? null : resolveSchemaPattern(holder.conn, holder.dbType, ns);

            List<Map<String, Object>> objects = new ArrayList<>();
            String[] types = new String[] {"TABLE", "VIEW", "MATERIALIZED VIEW", "BASE TABLE"};
            try (ResultSet rs = md.getTables(catalog, schema, "%", types)) {
                while (rs.next()) {
                    String tableName = rs.getString("TABLE_NAME");
                    if (tableName == null || tableName.isBlank()) {
                        continue;
                    }
                    String tableSchem = blankToNull(rs.getString("TABLE_SCHEM"));
                    String tableCat = blankToNull(rs.getString("TABLE_CAT"));
                    String objType = strOrDefault(rs.getString("TABLE_TYPE"), "TABLE").toUpperCase(Locale.ROOT);
                    if (objType.contains("VIEW")) {
                        objType = objType.contains("MATERIALIZED") ? "MATERIALIZED_VIEW" : "VIEW";
                    } else {
                        objType = "TABLE";
                    }
                    Map<String, Object> obj = new LinkedHashMap<>();
                    obj.put("schemaName", isCatalogNamespace(holder.dbType) ? tableCat : tableSchem);
                    obj.put("name", tableName);
                    obj.put("objectType", objType);
                    obj.put("remarks", blankToNull(rs.getString("REMARKS")));
                    objects.add(obj);
                }
            }
            return Map.of("objects", objects);
        }
    }

    private Map<String, Object> inspectColumns(Map<String, Object> params) throws Exception {
        SessionHolder holder = requireSession(params);
        String ns = blankToNull(str(params.get("namespace")));
        String table = strOrDefault(params.get("table"), "");
        synchronized (holder.lock) {
            DatabaseMetaData md = holder.conn.getMetaData();
            String catalog = isCatalogNamespace(holder.dbType) ? ns : null;
            String schema = isCatalogNamespace(holder.dbType) ? null : resolveSchemaPattern(holder.conn, holder.dbType, ns);
            String resolvedTable = resolveTableName(md, catalog, schema, table);

            Set<String> pkCols = new HashSet<>();
            try (ResultSet rs = md.getPrimaryKeys(catalog, schema, resolvedTable)) {
                while (rs.next()) {
                    String col = rs.getString("COLUMN_NAME");
                    if (col != null) {
                        pkCols.add(col);
                    }
                }
            } catch (Throwable ignored) {
            }

            List<Map<String, Object>> columns = new ArrayList<>();
            try (ResultSet rs = md.getColumns(catalog, schema, resolvedTable, "%")) {
                while (rs.next()) {
                    String colName = rs.getString("COLUMN_NAME");
                    if (colName == null) {
                        continue;
                    }
                    String typeName = strOrDefault(rs.getString("TYPE_NAME"), "VARCHAR");
                    int size = rs.getInt("COLUMN_SIZE");
                    Integer colSize = rs.wasNull() ? null : size;
                    int dec = rs.getInt("DECIMAL_DIGITS");
                    Integer decDigits = rs.wasNull() ? null : dec;
                    int nullableFlag = rs.getInt("NULLABLE");
                    boolean nullable = nullableFlag != DatabaseMetaData.columnNoNulls;
                    String defVal = rs.getString("COLUMN_DEF");
                    String remarks = blankToNull(rs.getString("REMARKS"));
                    String autoIncRaw = safeMeta(() -> rs.getString("IS_AUTOINCREMENT"), "NO");
                    boolean autoInc = "YES".equalsIgnoreCase(autoIncRaw);

                    Map<String, Object> col = new LinkedHashMap<>();
                    col.put("name", colName);
                    col.put("typeName", typeName);
                    col.put("columnSize", colSize);
                    col.put("decimalDigits", decDigits);
                    col.put("nullable", nullable);
                    col.put("defaultValue", defVal);
                    col.put("primaryKey", pkCols.contains(colName));
                    col.put("autoIncrement", autoInc);
                    col.put("remarks", remarks);
                    col.put("extra", autoInc ? "AUTO_INCREMENT" : null);
                    columns.add(col);
                }
            }
            return Map.of("columns", columns);
        }
    }

    private Map<String, Object> inspectIndexes(Map<String, Object> params) throws Exception {
        SessionHolder holder = requireSession(params);
        String ns = blankToNull(str(params.get("namespace")));
        String table = strOrDefault(params.get("table"), "");
        synchronized (holder.lock) {
            DatabaseMetaData md = holder.conn.getMetaData();
            String catalog = isCatalogNamespace(holder.dbType) ? ns : null;
            String schema = isCatalogNamespace(holder.dbType) ? null : resolveSchemaPattern(holder.conn, holder.dbType, ns);
            String resolvedTable = resolveTableName(md, catalog, schema, table);

            Set<String> pkNames = new HashSet<>();
            try (ResultSet rs = md.getPrimaryKeys(catalog, schema, resolvedTable)) {
                while (rs.next()) {
                    String pkName = rs.getString("PK_NAME");
                    if (pkName != null) {
                        pkNames.add(pkName);
                    }
                }
            } catch (Throwable ignored) {
            }

            Map<String, IndexAccum> accum = new LinkedHashMap<>();
            try (ResultSet rs = md.getIndexInfo(catalog, schema, resolvedTable, false, true)) {
                while (rs.next()) {
                    short type = rs.getShort("TYPE");
                    if (type == DatabaseMetaData.tableIndexStatistic) {
                        continue;
                    }
                    String idxName = rs.getString("INDEX_NAME");
                    String colName = rs.getString("COLUMN_NAME");
                    if (idxName == null || colName == null) {
                        continue;
                    }
                    boolean unique = !rs.getBoolean("NON_UNIQUE");
                    IndexAccum item = accum.computeIfAbsent(
                        idxName,
                        k -> new IndexAccum(k, unique, pkNames.contains(k) || k.toUpperCase(Locale.ROOT).startsWith("PRIMARY"))
                    );
                    item.columns.add(colName);
                }
            } catch (Throwable ignored) {
            }

            List<Map<String, Object>> indexes = new ArrayList<>();
            for (IndexAccum item : accum.values()) {
                Map<String, Object> m = new LinkedHashMap<>();
                m.put("name", item.name);
                m.put("unique", item.unique);
                m.put("columns", item.columns);
                m.put("indexType", "BTREE");
                m.put("primaryKeyBacking", item.pkBacking);
                indexes.add(m);
            }
            return Map.of("indexes", indexes);
        }
    }

    private Map<String, Object> inspectForeignKeys(Map<String, Object> params) throws Exception {
        SessionHolder holder = requireSession(params);
        String ns = blankToNull(str(params.get("namespace")));
        String table = strOrDefault(params.get("table"), "");
        synchronized (holder.lock) {
            DatabaseMetaData md = holder.conn.getMetaData();
            String catalog = isCatalogNamespace(holder.dbType) ? ns : null;
            String schema = isCatalogNamespace(holder.dbType) ? null : resolveSchemaPattern(holder.conn, holder.dbType, ns);
            String resolvedTable = resolveTableName(md, catalog, schema, table);

            List<Map<String, Object>> fks = new ArrayList<>();
            try (ResultSet rs = md.getImportedKeys(catalog, schema, resolvedTable)) {
                while (rs.next()) {
                    Map<String, Object> fk = new LinkedHashMap<>();
                    fk.put("name", blankToNull(rs.getString("FK_NAME")));
                    fk.put("column", rs.getString("FKCOLUMN_NAME"));
                    String refSchema = isCatalogNamespace(holder.dbType)
                        ? blankToNull(rs.getString("PKTABLE_CAT"))
                        : blankToNull(rs.getString("PKTABLE_SCHEM"));
                    fk.put("referencedSchema", refSchema);
                    fk.put("referencedTable", rs.getString("PKTABLE_NAME"));
                    fk.put("referencedColumn", rs.getString("PKCOLUMN_NAME"));
                    fks.add(fk);
                }
            } catch (Throwable ignored) {
            }
            return Map.of("foreignKeys", fks);
        }
    }

    private Map<String, Object> inspectDdl(Map<String, Object> params) throws Exception {
        SessionHolder holder = requireSession(params);
        String ns = blankToNull(str(params.get("namespace")));
        String objectName = strOrDefault(params.get("objectName"), "");
        synchronized (holder.lock) {
            String nativeDdl = tryFetchNativeDdl(holder, ns, objectName);
            if (nativeDdl != null && !nativeDdl.isBlank()) {
                Map<String, Object> out = new LinkedHashMap<>();
                out.put("ddl", nativeDdl);
                return out;
            }
            // Synthesize portable CREATE TABLE DDL from JDBC metadata as universal fallback
            Map<String, Object> colsRes = inspectColumns(Map.of(
                "sessionId", holder.sessionId,
                "namespace", ns == null ? "" : ns,
                "table", objectName
            ));
            @SuppressWarnings("unchecked")
            List<Map<String, Object>> cols = (List<Map<String, Object>>) colsRes.get("columns");
            if (cols == null || cols.isEmpty()) {
                Map<String, Object> out = new LinkedHashMap<>();
                out.put("ddl", null);
                return out;
            }

            StringBuilder ddl = new StringBuilder();
            ddl.append("CREATE TABLE ");
            if (ns != null && !ns.isBlank()) {
                ddl.append('"').append(ns.replace("\"", "\"\"")).append("\".");
            }
            ddl.append('"').append(objectName.replace("\"", "\"\"")).append("\" (\n");
            List<String> pks = new ArrayList<>();
            for (int i = 0; i < cols.size(); i++) {
                Map<String, Object> c = cols.get(i);
                String colName = String.valueOf(c.get("name"));
                String typeName = String.valueOf(c.get("typeName"));
                Integer size = (Integer) c.get("columnSize");
                boolean nullable = Boolean.TRUE.equals(c.get("nullable"));
                boolean pk = Boolean.TRUE.equals(c.get("primaryKey"));
                if (pk) {
                    pks.add("\"" + colName.replace("\"", "\"\"") + "\"");
                }
                ddl.append("    \"").append(colName.replace("\"", "\"\"")).append("\" ").append(typeName);
                if (size != null && size > 0 && needsLength(typeName)) {
                    ddl.append('(').append(size).append(')');
                }
                if (!nullable) {
                    ddl.append(" NOT NULL");
                }
                if (i + 1 < cols.size() || !pks.isEmpty()) {
                    ddl.append(',');
                }
                ddl.append('\n');
            }
            if (!pks.isEmpty()) {
                ddl.append("    PRIMARY KEY (").append(String.join(", ", pks)).append(")\n");
            }
            ddl.append(");");
            Map<String, Object> out = new LinkedHashMap<>();
            out.put("ddl", ddl.toString());
            return out;
        }
    }

    private String tryFetchNativeDdl(SessionHolder holder, String ns, String objectName) {
        if (objectName.isBlank()) {
            return null;
        }
        String db = holder.dbType.toLowerCase(Locale.ROOT);
        try {
            if ("oracle".equals(db) || "oceanbase-oracle".equals(db)) {
                try (PreparedStatement ps = holder.conn.prepareStatement(
                    "SELECT DBMS_METADATA.GET_DDL('TABLE', ?, ?) FROM DUAL"
                )) {
                    ps.setString(1, objectName.toUpperCase(Locale.ROOT));
                    ps.setString(2, ns != null ? ns.toUpperCase(Locale.ROOT) : detectCurrentNamespace(holder.conn, holder.dbType));
                    try (ResultSet rs = ps.executeQuery()) {
                        if (rs.next()) {
                            return rs.getString(1);
                        }
                    }
                }
            } else if ("dm".equals(db)) {
                String owner = ns != null ? ns : detectCurrentNamespace(holder.conn, holder.dbType);
                try (PreparedStatement ps = holder.conn.prepareStatement(
                    "SELECT DBMS_METADATA.GET_DDL('TABLE', ?, ?) FROM DUAL"
                )) {
                    ps.setString(1, objectName);
                    ps.setString(2, owner);
                    try (ResultSet rs = ps.executeQuery()) {
                        if (rs.next()) {
                            return rs.getString(1);
                        }
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return null;
    }

    private static boolean needsLength(String typeName) {
        String upper = typeName.toUpperCase(Locale.ROOT);
        return upper.contains("CHAR") && !upper.contains("(");
    }

    /**
     * Resilient cell value decoder: never fails the entire row on exotic vendor column types.
     */
    private static Object decodeCell(ResultSet rs, ResultSetMetaData rmd, int idx) {
        try {
            int jdbcType = rmd.getColumnType(idx);
            switch (jdbcType) {
                case Types.NULL -> {
                    return null;
                }
                case Types.BOOLEAN, Types.BIT -> {
                    boolean b = rs.getBoolean(idx);
                    return rs.wasNull() ? null : b;
                }
                case Types.TINYINT, Types.SMALLINT, Types.INTEGER, Types.BIGINT -> {
                    long v = rs.getLong(idx);
                    return rs.wasNull() ? null : v;
                }
                case Types.FLOAT, Types.REAL, Types.DOUBLE -> {
                    double d = rs.getDouble(idx);
                    if (rs.wasNull()) {
                        return null;
                    }
                    return Double.isFinite(d) ? d : Double.toString(d);
                }
                case Types.NUMERIC, Types.DECIMAL -> {
                    BigDecimal bd = rs.getBigDecimal(idx);
                    return bd == null ? null : bd.toPlainString();
                }
                case Types.DATE -> {
                    Date d = rs.getDate(idx);
                    return d == null ? null : d.toString();
                }
                case Types.TIME, Types.TIME_WITH_TIMEZONE -> {
                    Time t = rs.getTime(idx);
                    return t == null ? null : t.toString();
                }
                case Types.TIMESTAMP, Types.TIMESTAMP_WITH_TIMEZONE -> {
                    Timestamp ts = rs.getTimestamp(idx);
                    return ts == null ? null : ts.toString();
                }
                case Types.BINARY, Types.VARBINARY, Types.LONGVARBINARY -> {
                    byte[] bytes = rs.getBytes(idx);
                    return bytes == null ? null : toHex(bytes);
                }
                case Types.BLOB -> {
                    Blob blob = rs.getBlob(idx);
                    if (blob == null) {
                        return null;
                    }
                    long len = blob.length();
                    int readLen = (int) Math.min(len, 65536);
                    byte[] bytes = blob.getBytes(1, readLen);
                    String hex = toHex(bytes);
                    return len > readLen ? hex + "... (" + len + " bytes)" : hex;
                }
                case Types.CLOB, Types.NCLOB -> {
                    Clob clob = rs.getClob(idx);
                    if (clob == null) {
                        return null;
                    }
                    long len = clob.length();
                    int readLen = (int) Math.min(len, 262144);
                    return clob.getSubString(1, readLen);
                }
                case Types.SQLXML -> {
                    SQLXML xml = rs.getSQLXML(idx);
                    return xml == null ? null : xml.getString();
                }
                default -> {
                    Object obj = rs.getObject(idx);
                    if (obj == null) {
                        return null;
                    }
                    if (obj instanceof byte[] bytes) {
                        return toHex(bytes);
                    }
                    return obj.toString();
                }
            }
        } catch (Throwable fallbackErr) {
            try {
                String text = rs.getString(idx);
                if (text != null) {
                    return text;
                }
            } catch (Throwable ignored) {
            }
            return "<unreadable:" + fallbackErr.getClass().getSimpleName() + ">";
        }
    }

    private static String toHex(byte[] bytes) {
        StringBuilder sb = new StringBuilder(2 + bytes.length * 2);
        sb.append("0x");
        for (byte b : bytes) {
            sb.append(String.format("%02x", b & 0xFF));
        }
        return sb.toString();
    }

    private static void bindParameters(PreparedStatement ps, List<?> params) throws SQLException {
        for (int i = 0; i < params.size(); i++) {
            Object v = params.get(i);
            int paramIdx = i + 1;
            if (v == null) {
                ps.setObject(paramIdx, null);
            } else if (v instanceof Boolean b) {
                ps.setBoolean(paramIdx, b);
            } else if (v instanceof Long l) {
                ps.setLong(paramIdx, l);
            } else if (v instanceof Integer n) {
                ps.setInt(paramIdx, n);
            } else if (v instanceof Double d) {
                ps.setDouble(paramIdx, d);
            } else {
                ps.setString(paramIdx, v.toString());
            }
        }
    }

    private static String detectCurrentNamespace(Connection conn, String dbType) {
        if (isCatalogNamespace(dbType)) {
            return blankToNull(safeMeta(conn::getCatalog, null));
        }
        String schema = blankToNull(safeMeta(conn::getSchema, null));
        if (schema != null) {
            return schema;
        }
        return blankToNull(safeMeta(conn::getCatalog, null));
    }

    private static void tryActivateNamespace(Connection conn, String dbType, String namespace) {
        try {
            if (isCatalogNamespace(dbType)) {
                conn.setCatalog(namespace);
            } else {
                conn.setSchema(namespace);
            }
            return;
        } catch (Throwable ignored) {
        }
        try (Statement st = conn.createStatement()) {
            String escaped = namespace.replace("\"", "\"\"");
            if (isOracleLike(dbType)) {
                st.execute("ALTER SESSION SET CURRENT_SCHEMA = \"" + escaped + "\"");
            } else if ("h2".equalsIgnoreCase(dbType) || "dm".equalsIgnoreCase(dbType)) {
                st.execute("SET SCHEMA \"" + escaped + "\"");
            }
        } catch (Throwable ignored) {
        }
    }

    private static String resolveSchemaPattern(Connection conn, String dbType, String ns) {
        if (ns != null && !ns.isBlank()) {
            return ns;
        }
        return detectCurrentNamespace(conn, dbType);
    }

    private static String resolveTableName(DatabaseMetaData md, String catalog, String schema, String table) {
        if (table == null || table.isBlank()) {
            return table;
        }
        try (ResultSet rs = md.getTables(catalog, schema, table, null)) {
            if (rs.next()) {
                return rs.getString("TABLE_NAME");
            }
        } catch (Throwable ignored) {
        }
        // Fallback for case-folding dialects (Oracle / Dameng / H2 uppercase identifiers)
        String upper = table.toUpperCase(Locale.ROOT);
        if (!upper.equals(table)) {
            try (ResultSet rs = md.getTables(catalog, schema, upper, null)) {
                if (rs.next()) {
                    return rs.getString("TABLE_NAME");
                }
            } catch (Throwable ignored) {
            }
        }
        return table;
    }

    private static boolean isCatalogNamespace(String dbType) {
        if (dbType == null) {
            return false;
        }
        return switch (dbType.toLowerCase(Locale.ROOT)) {
            case "mysql", "mariadb", "oceanbase-mysql", "clickhouse" -> true;
            default -> false;
        };
    }

    private static boolean isOracleLike(String dbType) {
        if (dbType == null) {
            return false;
        }
        return switch (dbType.toLowerCase(Locale.ROOT)) {
            case "oracle", "oceanbase-oracle" -> true;
            default -> false;
        };
    }

    private static List<String> collectWarnings(SQLWarning w) {
        List<String> out = new ArrayList<>();
        int guard = 0;
        while (w != null && guard++ < 20) {
            if (w.getMessage() != null && !w.getMessage().isBlank()) {
                out.add(w.getMessage());
            }
            w = w.getNextWarning();
        }
        return out;
    }

    private static RpcException mapSqlException(SQLException e) {
        String state = e.getSQLState() != null ? e.getSQLState() : "";
        String msg = cleanSqlError(e);
        if ("57014".equals(state) || msg.toLowerCase(Locale.ROOT).contains("cancel")) {
            return new RpcException(-32009, 409, "SQL 执行已被取消：" + msg);
        }
        if (msg.toLowerCase(Locale.ROOT).contains("timeout")) {
            return new RpcException(-32008, 408, "SQL 执行超时：" + msg);
        }
        return new RpcException(-32000, 400, msg);
    }

    private static String cleanSqlError(SQLException e) {
        String msg = e.getMessage();
        return (msg == null || msg.isBlank()) ? e.getClass().getSimpleName() : msg.trim();
    }

    @FunctionalInterface
    private interface MetaSupplier<T> {
        T get() throws Exception;
    }

    private static <T> T safeMeta(MetaSupplier<T> supplier, T fallback) {
        try {
            T v = supplier.get();
            return v != null ? v : fallback;
        } catch (Throwable ignored) {
            return fallback;
        }
    }

    private static String str(Object v) {
        return v == null ? null : v.toString();
    }

    private static String strOrDefault(Object v, String def) {
        return v == null ? def : v.toString();
    }

    private static String blankToNull(String s) {
        return (s == null || s.isBlank()) ? null : s;
    }

    private static int intOrDefault(Object v, int def) {
        if (v instanceof Number n) {
            return n.intValue();
        }
        if (v instanceof String s) {
            try {
                return Integer.parseInt(s.trim());
            } catch (NumberFormatException ignored) {
            }
        }
        return def;
    }

    private static List<?> asList(Object v) {
        return v instanceof List<?> list ? list : List.of();
    }

    private static final class IndexAccum {
        final String name;
        final boolean unique;
        final boolean pkBacking;
        final List<String> columns = new ArrayList<>();

        IndexAccum(String name, boolean unique, boolean pkBacking) {
            this.name = name;
            this.unique = unique;
            this.pkBacking = pkBacking;
        }
    }

    private static final class SessionHolder {
        final String sessionId;
        final String dbType;
        final Connection conn;
        final Object lock = new Object();
        final ConcurrentHashMap<String, Statement> activeStatements = new ConcurrentHashMap<>();

        SessionHolder(String sessionId, String dbType, Connection conn) {
            this.sessionId = sessionId;
            this.dbType = dbType;
            this.conn = conn;
        }

        void closeQuietly() {
            for (Statement st : activeStatements.values()) {
                try {
                    st.cancel();
                } catch (Throwable ignored) {
                }
                try {
                    st.close();
                } catch (Throwable ignored) {
                }
            }
            activeStatements.clear();
            try {
                conn.close();
            } catch (Throwable ignored) {
            }
        }
    }

    public static final class RpcException extends Exception {
        public final int code;
        public final int httpStatus;

        public RpcException(int code, int httpStatus, String message) {
            super(message);
            this.code = code;
            this.httpStatus = httpStatus;
        }
    }
}
