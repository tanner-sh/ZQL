package dev.zql.agent;

import java.math.BigDecimal;
import java.sql.Blob;
import java.sql.CallableStatement;
import java.sql.Clob;
import java.sql.Connection;
import java.sql.DatabaseMetaData;
import java.sql.Date;
import java.sql.PreparedStatement;
import java.sql.ResultSet;
import java.sql.ResultSetMetaData;
import java.sql.SQLException;
import java.sql.SQLFeatureNotSupportedException;
import java.sql.SQLWarning;
import java.sql.SQLXML;
import java.sql.Statement;
import java.sql.Time;
import java.sql.Timestamp;
import java.sql.Types;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Manages live JDBC sessions, cancellation hooks, multi-result sets, CallableStatement routine
 * invocation, resilient value decoding, and metadata inspection.
 */
public final class JdbcSessionManager {
    private static final int MAX_EXTRA_RESULT_SETS = 20;
    private static final int MAX_ROUTINE_RESULT_SETS = 20;
    private static final int MAX_WARNINGS = 50;
    private static final int MAX_DBMS_OUTPUT_LINES = 2000;
    private static final int ORACLE_CURSOR_TYPE = -10;
    private static final Object MISSING_SCALAR_RETURN = new Object();

    private final DriverLoader driverLoader;
    private final I18n.Locale defaultLocale;
    private final ConcurrentHashMap<String, SessionHolder> sessions = new ConcurrentHashMap<>();

    public JdbcSessionManager(DriverLoader driverLoader) {
        this(driverLoader, I18n.fromEnv());
    }

    public JdbcSessionManager(DriverLoader driverLoader, I18n.Locale defaultLocale) {
        this.driverLoader = driverLoader;
        this.defaultLocale = defaultLocale != null ? defaultLocale : I18n.Locale.EN;
    }

    public I18n.Locale getDefaultLocale() {
        return defaultLocale;
    }

    /**
     * Resolve effective locale for a JSON-RPC request:
     * {@code params.locale} -&gt; top-level {@code locale} -&gt; cached session locale -&gt; process default ({@code ZQL_LANG} -&gt; {@code en}).
     */
    I18n.Locale resolveLocale(Map<String, Object> params, I18n.Locale topLevelLocale) {
        if (params != null) {
            I18n.Locale paramLocale = I18n.parseOptional(params.get("locale"));
            if (paramLocale != null) {
                return paramLocale;
            }
        }
        if (topLevelLocale != null) {
            return topLevelLocale;
        }
        if (params != null) {
            String sessionId = str(params.get("sessionId"));
            if (sessionId != null && !sessionId.isBlank()) {
                SessionHolder holder = sessions.get(sessionId);
                if (holder != null) {
                    return holder.locale;
                }
            }
        }
        return defaultLocale;
    }

    /**
     * Package-private hook allowing unit tests to attach custom/mock JDBC connections directly.
     */
    String registerSessionForTest(String dbType, Connection conn) {
        return registerSessionForTest(dbType, conn, defaultLocale);
    }

    String registerSessionForTest(String dbType, Connection conn, I18n.Locale locale) {
        String sessionId = "jdbc-test-" + UUID.randomUUID();
        I18n.Locale effective = locale != null ? locale : defaultLocale;
        sessions.put(sessionId, new SessionHolder(sessionId, dbType, conn, effective));
        return sessionId;
    }

    public Object dispatch(String method, Map<String, Object> params) throws Exception {
        return dispatch(method, params, null);
    }

    public Object dispatch(String method, Map<String, Object> params, I18n.Locale topLevelLocale) throws Exception {
        I18n.Locale locale = resolveLocale(params, topLevelLocale);
        return switch (method) {
            case "session.open", "open" -> openSession(params, locale);
            case "session.close", "close" -> closeSession(params);
            case "session.ping", "ping" -> ping(params, locale);
            case "session.server_info", "serverInfo" -> serverInfo(params, locale);
            case "session.query", "session.multi_query", "query", "executeQuery", "executeMultiQuery" -> executeQuery(params, locale);
            case "session.update", "update", "execute" -> executeUpdate(params, locale);
            case "session.batch", "batch" -> executeBatch(params, locale);
            case "session.cancel", "cancel" -> cancelExecution(params);
            case "session.tx_begin", "beginTx" -> beginTransaction(params, locale);
            case "session.tx_commit", "commit" -> commitTransaction(params, locale);
            case "session.tx_rollback", "rollback" -> rollbackTransaction(params, locale);
            case "session.current_namespace", "currentNamespace" -> currentNamespace(params, locale);
            case "session.activate_namespace", "activateNamespace" -> activateNamespace(params, locale);
            case "session.list_namespaces", "listNamespaces" -> listNamespaces(params, locale);
            case "session.list_objects", "listObjects" -> listObjects(params, locale);
            case "session.inspect_columns", "inspectColumns" -> inspectColumns(params, locale);
            case "session.inspect_indexes", "inspectIndexes" -> inspectIndexes(params, locale);
            case "session.inspect_foreign_keys", "inspectForeignKeys" -> inspectForeignKeys(params, locale);
            case "session.inspect_ddl", "inspectDdl" -> inspectDdl(params, locale);
            case "session.invoke_routine", "invokeRoutine" -> invokeRoutine(params, locale);
            case "session.inspect_routine_parameters", "inspectRoutineParameters" -> inspectRoutineParameters(params, locale);
            default -> throw new RpcException(-32601, 400, I18n.unknownAgentMethod(locale, method));
        };
    }

    public void closeAll() {
        for (SessionHolder holder : sessions.values()) {
            holder.closeQuietly();
        }
        sessions.clear();
    }

    private SessionHolder requireSession(Map<String, Object> params, I18n.Locale locale) throws RpcException {
        String sessionId = str(params.get("sessionId"));
        SessionHolder holder = sessionId != null ? sessions.get(sessionId) : null;
        if (holder == null) {
            throw new RpcException(-32002, 502, I18n.sessionNotFound(locale, sessionId));
        }
        return holder;
    }

    private Map<String, Object> openSession(Map<String, Object> params, I18n.Locale locale) throws Exception {
        String dbType = strOrDefault(params.get("dbType"), "unknown");
        String jdbcUrl = str(params.get("jdbcUrl"));
        if (jdbcUrl == null || jdbcUrl.isBlank()) {
            throw new RpcException(-32602, 400, I18n.jdbcUrlEmpty(locale));
        }
        String username = strOrDefault(params.get("username"), "");
        String password = strOrDefault(params.get("password"), "");
        String defaultSchema = str(params.get("defaultSchema"));
        int connectTimeoutSecs = intOrDefault(params.get("connectTimeoutSecs"), 10);

        Connection conn;
        try {
            conn = driverLoader.openConnection(dbType, jdbcUrl, username, password, connectTimeoutSecs, locale);
        } catch (DriverLoader.MissingDriverException e) {
            throw new RpcException(-32001, 501, e.getMessage());
        } catch (SQLException e) {
            String errMsg = cleanSqlError(e);
            if (errMsg.contains("ORA-17056") || errMsg.contains("orai18n.jar")) {
                errMsg = errMsg + I18n.oracleOrai18nHint(locale);
            }
            throw new RpcException(-32002, 502, I18n.jdbcConnectFailed(locale, errMsg));
        }

        if (defaultSchema != null && !defaultSchema.isBlank()) {
            try {
                activateConnectionNamespace(conn, dbType, defaultSchema, locale);
            } catch (SQLException e) {
                try {
                    conn.close();
                } catch (SQLException closeError) {
                    e.addSuppressed(closeError);
                }
                throw e;
            }
        }

        String sessionId = "jdbc-" + UUID.randomUUID();
        SessionHolder holder = new SessionHolder(sessionId, dbType, conn, locale);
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

    private Map<String, Object> ping(Map<String, Object> params, I18n.Locale locale) throws Exception {
        String sessionId = str(params.get("sessionId"));
        if (sessionId == null || sessionId.isBlank()) {
            Map<String, Object> out = new LinkedHashMap<>();
            out.put("ok", true);
            out.put("agent", "zql-jdbc-agent");
            out.put("protocolVersion", "2.0");
            return out;
        }
        SessionHolder holder = requireSession(params, locale);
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

    private Map<String, Object> serverInfo(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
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

    private Map<String, Object> executeQuery(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String sql = strOrDefault(params.get("sql"), "");
        String requestId = strOrDefault(params.get("requestId"), UUID.randomUUID().toString());
        List<?> bindParams = asList(params.get("params"));
        int maxRows = intOrDefault(params.get("maxRows"), 0);
        int timeoutSecs = Math.max(1, intOrDefault(params.get("timeoutSecs"), 30));

        synchronized (holder.lock) {
            Statement stmt = null;
            try {
                clearWarningsQuietly(holder.conn);
                boolean hasResultSet;
                if (bindParams.isEmpty()) {
                    stmt = holder.conn.createStatement();
                    stmt.setQueryTimeout(timeoutSecs);
                    if (maxRows > 0) {
                        stmt.setMaxRows(maxRows + 1);
                    }
                    clearWarningsQuietly(stmt);
                    holder.activeStatements.put(requestId, stmt);
                    hasResultSet = stmt.execute(sql);
                } else {
                    PreparedStatement ps = holder.conn.prepareStatement(sql);
                    stmt = ps;
                    ps.setQueryTimeout(timeoutSecs);
                    if (maxRows > 0) {
                        ps.setMaxRows(maxRows + 1);
                    }
                    clearWarningsQuietly(ps);
                    bindParameters(ps, bindParams);
                    holder.activeStatements.put(requestId, ps);
                    hasResultSet = ps.execute();
                }

                List<Map<String, Object>> columns = new ArrayList<>();
                List<List<Object>> rows = new ArrayList<>();
                long affectedRows = 0;
                boolean hasMore = false;
                boolean primaryPopulated = false;
                List<Map<String, Object>> extraResultSets = new ArrayList<>();

                if (hasResultSet) {
                    try (ResultSet rs = stmt.getResultSet()) {
                        if (rs != null) {
                            ResultSetPayload primary = readResultSetPayload(rs, maxRows, null, locale);
                            columns = primary.columns;
                            rows = primary.rows;
                            hasMore = primary.hasMore;
                            primaryPopulated = true;
                        }
                    }
                } else {
                    long uc = getSafeUpdateCount(stmt);
                    if (uc > 0) {
                        affectedRows = uc;
                    }
                }

                // Drain additional result sets (up to MAX_EXTRA_RESULT_SETS = 20)
                while (extraResultSets.size() < MAX_EXTRA_RESULT_SETS) {
                    boolean nextIsRs;
                    try {
                        nextIsRs = stmt.getMoreResults();
                    } catch (SQLException | UnsupportedOperationException ignored) {
                        break;
                    }
                    if (nextIsRs) {
                        try (ResultSet rs = stmt.getResultSet()) {
                            if (rs != null) {
                                ResultSetPayload payload = readResultSetPayload(rs, maxRows, null, locale);
                                if (!primaryPopulated) {
                                    columns = payload.columns;
                                    rows = payload.rows;
                                    hasMore = payload.hasMore;
                                    primaryPopulated = true;
                                } else {
                                    extraResultSets.add(payload.toMap());
                                }
                            }
                        }
                    } else {
                        long nextUc = getSafeUpdateCount(stmt);
                        if (nextUc == -1L) {
                            break;
                        }
                        if (nextUc > 0) {
                            affectedRows += nextUc;
                        }
                    }
                }

                List<String> warnings = collectAllWarnings(stmt, holder.conn);
                Map<String, Object> out = new LinkedHashMap<>();
                out.put("columns", columns);
                out.put("rows", rows);
                out.put("affectedRows", affectedRows);
                out.put("hasMore", hasMore);
                out.put("warnings", warnings);
                out.put("extraResultSets", extraResultSets);
                return out;
            } catch (SQLException e) {
                throw mapSqlException(e, locale);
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

    private Map<String, Object> executeUpdate(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String sql = strOrDefault(params.get("sql"), "");
        String requestId = strOrDefault(params.get("requestId"), UUID.randomUUID().toString());
        List<?> bindParams = asList(params.get("params"));
        int timeoutSecs = Math.max(1, intOrDefault(params.get("timeoutSecs"), 30));

        synchronized (holder.lock) {
            Statement stmt = null;
            try {
                clearWarningsQuietly(holder.conn);
                long affected;
                if (bindParams.isEmpty()) {
                    stmt = holder.conn.createStatement();
                    stmt.setQueryTimeout(timeoutSecs);
                    clearWarningsQuietly(stmt);
                    holder.activeStatements.put(requestId, stmt);
                    boolean isRs = stmt.execute(sql);
                    affected = isRs ? 0 : Math.max(0, getSafeUpdateCount(stmt));
                } else {
                    PreparedStatement ps = holder.conn.prepareStatement(sql);
                    stmt = ps;
                    ps.setQueryTimeout(timeoutSecs);
                    clearWarningsQuietly(ps);
                    bindParameters(ps, bindParams);
                    holder.activeStatements.put(requestId, ps);
                    affected = Math.max(0, executeSafeLargeUpdate(ps));
                }
                List<String> warnings = collectAllWarnings(stmt, holder.conn);
                Map<String, Object> out = new LinkedHashMap<>();
                out.put("affectedRows", affected);
                out.put("warnings", warnings);
                return out;
            } catch (SQLException e) {
                throw mapSqlException(e, locale);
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

    private Map<String, Object> executeBatch(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String sql = strOrDefault(params.get("sql"), "");
        synchronized (holder.lock) {
            try (Statement stmt = holder.conn.createStatement()) {
                stmt.setQueryTimeout(15);
                stmt.execute(sql);
                return Map.of("ok", true);
            } catch (SQLException e) {
                throw mapSqlException(e, locale);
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

    private Map<String, Object> beginTransaction(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        synchronized (holder.lock) {
            holder.conn.setAutoCommit(false);
            return Map.of("ok", true);
        }
    }

    private Map<String, Object> commitTransaction(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        synchronized (holder.lock) {
            if (!holder.conn.getAutoCommit()) {
                holder.conn.commit();
                holder.conn.setAutoCommit(true);
            }
            return Map.of("ok", true);
        }
    }

    private Map<String, Object> rollbackTransaction(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        synchronized (holder.lock) {
            if (!holder.conn.getAutoCommit()) {
                holder.conn.rollback();
                holder.conn.setAutoCommit(true);
            }
            return Map.of("ok", true);
        }
    }

    private Map<String, Object> currentNamespace(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        synchronized (holder.lock) {
            Map<String, Object> out = new LinkedHashMap<>();
            out.put("namespace", detectCurrentNamespace(holder.conn, holder.dbType));
            return out;
        }
    }

    private Map<String, Object> activateNamespace(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String namespace = strOrDefault(params.get("namespace"), "");
        synchronized (holder.lock) {
            if (!namespace.isBlank()) {
                activateConnectionNamespace(holder.conn, holder.dbType, namespace, locale);
            }
            return Map.of("ok", true);
        }
    }

    private Map<String, Object> listNamespaces(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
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

    private Map<String, Object> listObjects(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String ns = blankToNull(str(params.get("namespace")));
        boolean includeRemarks = Boolean.TRUE.equals(params.get("includeRemarks"));
        synchronized (holder.lock) {
            DatabaseMetaData md = holder.conn.getMetaData();
            String catalog = isCatalogNamespace(holder.dbType) ? ns : null;
            String schema = isCatalogNamespace(holder.dbType) ? null : resolveSchemaPattern(holder.conn, holder.dbType, ns);
            String schemaPattern = escapeMetadataPattern(md, schema);

            List<Map<String, Object>> objects = new ArrayList<>();
            String[] types = new String[] {"TABLE", "VIEW", "MATERIALIZED VIEW", "BASE TABLE"};
            boolean missingAnyRemarks = false;
            try (ResultSet rs = md.getTables(catalog, schemaPattern, "%", types)) {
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
                    String remarks = blankToNull(rs.getString("REMARKS"));
                    if (remarks == null) {
                        missingAnyRemarks = true;
                    }
                    Map<String, Object> obj = new LinkedHashMap<>();
                    obj.put("schemaName", isCatalogNamespace(holder.dbType) ? tableCat : tableSchem);
                    obj.put("name", tableName);
                    obj.put("objectType", objType);
                    obj.put("remarks", remarks);
                    objects.add(obj);
                }
            }

            // Skip secondary full-schema ALL_TAB_COMMENTS query by default so initial object
            // listing stays lightweight on large Oracle/DM schemas; only run when explicitly requested.
            if (includeRemarks && missingAnyRemarks && isOracleOrDameng(holder.dbType) && !objects.isEmpty()) {
                Map<String, String> tabComments = fetchOracleTableComments(holder.conn, schema);
                if (!tabComments.isEmpty()) {
                    for (Map<String, Object> obj : objects) {
                        if (obj.get("remarks") == null) {
                            String name = str(obj.get("name"));
                            if (name != null) {
                                String cmt = tabComments.get(name);
                                if (cmt == null) {
                                    cmt = tabComments.get(name.toUpperCase(Locale.ROOT));
                                }
                                if (cmt != null) {
                                    obj.put("remarks", cmt);
                                }
                            }
                        }
                    }
                }
            }

            return Map.of("objects", objects);
        }
    }

    private Map<String, Object> inspectColumns(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String ns = blankToNull(str(params.get("namespace")));
        String table = strOrDefault(params.get("table"), "");
        synchronized (holder.lock) {
            DatabaseMetaData md = holder.conn.getMetaData();
            String catalog = isCatalogNamespace(holder.dbType) ? ns : null;
            String schema = isCatalogNamespace(holder.dbType) ? null : resolveSchemaPattern(holder.conn, holder.dbType, ns);
            String schemaPattern = escapeMetadataPattern(md, schema);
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
            boolean missingAnyRemarks = false;
            try (ResultSet rs = md.getColumns(catalog, schemaPattern, escapeMetadataPattern(md, resolvedTable), "%")) {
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
                    if (remarks == null) {
                        missingAnyRemarks = true;
                    }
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

            // Best-effort Oracle/DM column comments fallback when JDBC driver omitted REMARKS
            if (missingAnyRemarks && isOracleOrDameng(holder.dbType) && !columns.isEmpty()) {
                Map<String, String> colComments = fetchOracleColumnComments(holder.conn, schema, resolvedTable);
                if (!colComments.isEmpty()) {
                    for (Map<String, Object> col : columns) {
                        if (col.get("remarks") == null) {
                            String colName = str(col.get("name"));
                            if (colName != null) {
                                String cmt = colComments.get(colName);
                                if (cmt == null) {
                                    cmt = colComments.get(colName.toUpperCase(Locale.ROOT));
                                }
                                if (cmt != null) {
                                    col.put("remarks", cmt);
                                }
                            }
                        }
                    }
                }
            }

            return Map.of("columns", columns);
        }
    }

    private Map<String, Object> inspectIndexes(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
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
                    short ordinal = safeMeta(() -> rs.getShort("ORDINAL_POSITION"), (short) 0);
                    String idxType = mapIndexType(type);
                    IndexAccum item = accum.computeIfAbsent(
                        idxName,
                        k -> new IndexAccum(
                            k,
                            unique,
                            idxType,
                            pkNames.contains(k) || k.toUpperCase(Locale.ROOT).startsWith("PRIMARY")
                        )
                    );
                    item.orderedColumns.add(new OrderedColumn(ordinal, colName));
                }
            } catch (Throwable ignored) {
            }

            List<Map<String, Object>> indexes = new ArrayList<>();
            for (IndexAccum item : accum.values()) {
                item.orderedColumns.sort(Comparator.comparingInt(c -> c.ordinal));
                List<String> cols = new ArrayList<>(item.orderedColumns.size());
                for (OrderedColumn oc : item.orderedColumns) {
                    cols.add(oc.name);
                }
                Map<String, Object> m = new LinkedHashMap<>();
                m.put("name", item.name);
                m.put("unique", item.unique);
                m.put("columns", cols);
                m.put("indexType", item.indexType);
                m.put("primaryKeyBacking", item.pkBacking);
                indexes.add(m);
            }
            return Map.of("indexes", indexes);
        }
    }

    private Map<String, Object> inspectForeignKeys(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String ns = blankToNull(str(params.get("namespace")));
        String table = strOrDefault(params.get("table"), "");
        synchronized (holder.lock) {
            DatabaseMetaData md = holder.conn.getMetaData();
            String catalog = isCatalogNamespace(holder.dbType) ? ns : null;
            String schema = isCatalogNamespace(holder.dbType) ? null : resolveSchemaPattern(holder.conn, holder.dbType, ns);
            String resolvedTable = resolveTableName(md, catalog, schema, table);

            List<OrderedFk> rawFks = new ArrayList<>();
            try (ResultSet rs = md.getImportedKeys(catalog, schema, resolvedTable)) {
                while (rs.next()) {
                    Map<String, Object> fk = new LinkedHashMap<>();
                    String fkName = blankToNull(rs.getString("FK_NAME"));
                    fk.put("name", fkName);
                    fk.put("column", rs.getString("FKCOLUMN_NAME"));
                    String refSchema = isCatalogNamespace(holder.dbType)
                        ? blankToNull(rs.getString("PKTABLE_CAT"))
                        : blankToNull(rs.getString("PKTABLE_SCHEM"));
                    fk.put("referencedSchema", refSchema);
                    fk.put("referencedTable", rs.getString("PKTABLE_NAME"));
                    fk.put("referencedColumn", rs.getString("PKCOLUMN_NAME"));
                    short keySeq = safeMeta(() -> rs.getShort("KEY_SEQ"), (short) 0);
                    rawFks.add(new OrderedFk(fkName == null ? "" : fkName, keySeq, fk));
                }
            } catch (Throwable ignored) {
            }
            rawFks.sort(Comparator.comparing((OrderedFk f) -> f.name).thenComparingInt(f -> f.keySeq));
            List<Map<String, Object>> fks = new ArrayList<>(rawFks.size());
            for (OrderedFk item : rawFks) {
                fks.add(item.payload);
            }
            return Map.of("foreignKeys", fks);
        }
    }

    private Map<String, Object> inspectDdl(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String ns = blankToNull(str(params.get("namespace")));
        String objectName = strOrDefault(params.get("objectName"), "");
        String objectType = blankToNull(str(params.get("objectType")));
        synchronized (holder.lock) {
            String nativeDdl = tryFetchNativeDdl(holder, ns, objectName, objectType);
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
            ), locale);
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
                Integer dec = (Integer) c.get("decimalDigits");
                boolean nullable = Boolean.TRUE.equals(c.get("nullable"));
                boolean pk = Boolean.TRUE.equals(c.get("primaryKey"));
                String defVal = str(c.get("defaultValue"));
                if (pk) {
                    pks.add("\"" + colName.replace("\"", "\"\"") + "\"");
                }
                ddl.append("    \"").append(colName.replace("\"", "\"\"")).append("\" ").append(typeName);
                if (size != null && size > 0 && needsLength(typeName)) {
                    ddl.append('(').append(size).append(')');
                } else if (size != null && size > 0 && needsPrecisionScale(typeName)) {
                    ddl.append('(').append(size);
                    if (dec != null && dec > 0) {
                        ddl.append(',').append(dec);
                    }
                    ddl.append(')');
                }
                if (defVal != null && !defVal.isBlank()) {
                    ddl.append(" DEFAULT ").append(defVal);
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

    /**
     * Parameterized stored procedure / function invocation via JDBC {@link CallableStatement}.
     * Supports IN / OUT / INOUT / RETURN parameters, Oracle/DM SYS_REFCURSOR result sets,
     * multi-result sets, SQLWarning collection, and Oracle/DM DBMS_OUTPUT capture.
     */
    private Map<String, Object> invokeRoutine(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String kind = strOrDefault(params.get("kind"), "PROCEDURE").toUpperCase(Locale.ROOT);
        boolean isFunction = "FUNCTION".equals(kind);
        String schemaName = blankToNull(str(params.get("schemaName")));
        if (schemaName == null) {
            schemaName = blankToNull(str(params.get("namespace")));
        }
        String routineName = str(params.get("name"));
        if (routineName == null || routineName.isBlank()) {
            throw new RpcException(-32602, 400, I18n.routineNameEmpty(locale));
        }
        String requestId = strOrDefault(params.get("requestId"), UUID.randomUUID().toString());
        int maxRows = intOrDefault(params.get("maxRows"), 5000);
        int timeoutSecs = Math.max(1, intOrDefault(params.get("timeoutSecs"), 60));

        List<RoutineParamSpec> paramSpecs = parseRoutineParams(asList(params.get("params")));
        RoutineParamSpec explicitReturn = null;
        List<RoutineParamSpec> callArgs = new ArrayList<>();
        for (RoutineParamSpec spec : paramSpecs) {
            if ("RETURN".equals(spec.mode) && explicitReturn == null) {
                explicitReturn = spec;
                isFunction = true;
            } else {
                callArgs.add(spec);
            }
        }

        String qualified = formatQualifiedRoutineName(schemaName, routineName);
        StringBuilder placeholders = new StringBuilder();
        for (int i = 0; i < callArgs.size(); i++) {
            if (i > 0) {
                placeholders.append(", ");
            }
            placeholders.append('?');
        }
        String callSql = isFunction
            ? "{? = call " + qualified + "(" + placeholders + ")}"
            : "{call " + qualified + "(" + placeholders + ")}";

        long startedNanos = System.nanoTime();
        synchronized (holder.lock) {
            CallableStatement cs = null;
            try {
                if (isOracleOrDameng(holder.dbType)) {
                    enableDbmsOutputQuietly(holder.conn);
                }
                clearWarningsQuietly(holder.conn);

                cs = holder.conn.prepareCall(callSql);
                cs.setQueryTimeout(timeoutSecs);
                if (maxRows > 0) {
                    cs.setMaxRows(maxRows + 1);
                }
                clearWarningsQuietly(cs);

                int offset = isFunction ? 1 : 0;
                if (isFunction) {
                    String retType = explicitReturn != null ? explicitReturn.sqlType : null;
                    Integer retJdbcType = explicitReturn != null ? explicitReturn.jdbcType : null;
                    registerOutParameterSafe(cs, 1, holder.dbType, retType, retJdbcType);
                }

                for (int i = 0; i < callArgs.size(); i++) {
                    RoutineParamSpec spec = callArgs.get(i);
                    int sqlIdx = i + 1 + offset;
                    switch (spec.mode) {
                        case "IN" -> bindCallableInput(cs, sqlIdx, spec.value, resolveJdbcType(spec.sqlType, spec.jdbcType));
                        case "OUT" -> registerOutParameterSafe(cs, sqlIdx, holder.dbType, spec.sqlType, spec.jdbcType);
                        case "INOUT" -> {
                            bindCallableInput(cs, sqlIdx, spec.value, resolveJdbcType(spec.sqlType, spec.jdbcType));
                            registerOutParameterSafe(cs, sqlIdx, holder.dbType, spec.sqlType, spec.jdbcType);
                        }
                        default -> bindCallableInput(cs, sqlIdx, spec.value, resolveJdbcType(spec.sqlType, spec.jdbcType));
                    }
                }

                holder.activeStatements.put(requestId, cs);
                boolean hasResultSet = cs.execute();

                List<Map<String, Object>> resultSets = new ArrayList<>();
                long totalAffected = 0;

                if (hasResultSet) {
                    try (ResultSet rs = cs.getResultSet()) {
                        if (rs != null) {
                            resultSets.add(readResultSetPayload(rs, maxRows, null, locale).toMap());
                        }
                    }
                } else {
                    long uc = getSafeUpdateCount(cs);
                    if (uc > 0) {
                        totalAffected += uc;
                    }
                }

                while (resultSets.size() < MAX_ROUTINE_RESULT_SETS) {
                    boolean nextIsRs;
                    try {
                        nextIsRs = cs.getMoreResults();
                    } catch (SQLException | UnsupportedOperationException ignored) {
                        break;
                    }
                    if (nextIsRs) {
                        try (ResultSet rs = cs.getResultSet()) {
                            if (rs != null) {
                                resultSets.add(readResultSetPayload(rs, maxRows, null, locale).toMap());
                            }
                        }
                    } else {
                        long uc = getSafeUpdateCount(cs);
                        if (uc == -1L) {
                            break;
                        }
                        if (uc > 0) {
                            totalAffected += uc;
                        }
                    }
                }

                Object returnValue = null;
                if (isFunction) {
                    try {
                        Object rawRet = readCallableOutValue(cs, 1);
                        if (rawRet instanceof ResultSet cursorRs) {
                            try (ResultSet rs = cursorRs) {
                                ResultSetPayload payload = readResultSetPayload(rs, maxRows, "returnValue", locale);
                                if (resultSets.size() < MAX_ROUTINE_RESULT_SETS) {
                                    resultSets.add(payload.toMap());
                                }
                                returnValue = "<CURSOR: " + payload.rows.size() + " rows>";
                            }
                        } else {
                            returnValue = decodeStandaloneValue(rawRet);
                        }
                    } catch (SQLException retErr) {
                        // Drivers like H2 materialize `{? = call fn(...)}` as a 1x1 ResultSet that was
                        // already drained above before reading OUT parameters.
                        Object extracted = extractScalarFunctionReturn(resultSets);
                        if (extracted != MISSING_SCALAR_RETURN) {
                            returnValue = extracted;
                        } else {
                            throw retErr;
                        }
                    }
                }

                List<Map<String, Object>> outParams = new ArrayList<>();
                for (int i = 0; i < callArgs.size(); i++) {
                    RoutineParamSpec spec = callArgs.get(i);
                    if (!"OUT".equals(spec.mode) && !"INOUT".equals(spec.mode)) {
                        continue;
                    }
                    int sqlIdx = i + 1 + offset;
                    Object rawOut = readCallableOutValue(cs, sqlIdx);
                    Object decodedOut;
                    if (rawOut instanceof ResultSet cursorRs) {
                        try (ResultSet rs = cursorRs) {
                            ResultSetPayload payload = readResultSetPayload(rs, maxRows, spec.name, locale);
                            if (resultSets.size() < MAX_ROUTINE_RESULT_SETS) {
                                resultSets.add(payload.toMap());
                            }
                            decodedOut = "<CURSOR: " + payload.rows.size() + " rows>";
                        }
                    } else {
                        decodedOut = decodeStandaloneValue(rawOut);
                    }
                    Map<String, Object> outEntry = new LinkedHashMap<>();
                    outEntry.put("name", spec.name);
                    outEntry.put("value", decodedOut);
                    outParams.add(outEntry);
                }

                List<String> warnings = collectAllWarnings(cs, holder.conn);
                List<String> outputLines = new ArrayList<>(warnings);
                if (isOracleOrDameng(holder.dbType)) {
                    outputLines.addAll(fetchDbmsOutputQuietly(holder.conn));
                }

                long elapsedMs = (System.nanoTime() - startedNanos) / 1_000_000L;
                Map<String, Object> out = new LinkedHashMap<>();
                out.put("elapsedMs", elapsedMs);
                out.put("returnValue", returnValue);
                out.put("outParams", outParams);
                out.put("resultSets", resultSets);
                out.put("outputLines", outputLines);
                out.put("warnings", warnings);
                out.put("affectedRows", totalAffected);
                return out;
            } catch (SQLException e) {
                throw mapSqlException(e, locale);
            } finally {
                holder.activeStatements.remove(requestId);
                if (cs != null) {
                    try {
                        cs.close();
                    } catch (Throwable ignored) {
                    }
                }
            }
        }
    }

    /**
     * Introspect stored procedure / function parameters via JDBC DatabaseMetaData,
     * supporting optional {@code specificName} overload filtering.
     */
    private Map<String, Object> inspectRoutineParameters(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String kind = blankToNull(str(params.get("kind")));
        String ns = blankToNull(str(params.get("schemaName")));
        if (ns == null) {
            ns = blankToNull(str(params.get("namespace")));
        }
        String routineName = str(params.get("name"));
        if (routineName == null || routineName.isBlank()) {
            throw new RpcException(-32602, 400, I18n.routineNameEmpty(locale));
        }
        String specificName = blankToNull(str(params.get("specificName")));

        synchronized (holder.lock) {
            DatabaseMetaData md = holder.conn.getMetaData();
            String catalog = isCatalogNamespace(holder.dbType) ? ns : null;
            String schema = isCatalogNamespace(holder.dbType) ? null : resolveSchemaPattern(holder.conn, holder.dbType, ns);

            boolean preferFunction = "FUNCTION".equalsIgnoreCase(kind);
            List<Map<String, Object>> parameters = new ArrayList<>();
            if (preferFunction) {
                parameters.addAll(queryFunctionColumnsWithCaseFallback(md, catalog, schema, routineName, specificName));
                if (parameters.isEmpty()) {
                    // Drivers such as H2 expose CREATE ALIAS functions via getProcedureColumns
                    parameters.addAll(queryProcedureColumnsWithCaseFallback(md, catalog, schema, routineName, specificName));
                }
            } else {
                parameters.addAll(queryProcedureColumnsWithCaseFallback(md, catalog, schema, routineName, specificName));
                if (parameters.isEmpty()) {
                    parameters.addAll(queryFunctionColumnsWithCaseFallback(md, catalog, schema, routineName, specificName));
                }
            }

            parameters.sort(Comparator.comparingInt(p -> intOrDefault(p.get("ordinalPosition"), 0)));
            return Map.of("parameters", parameters);
        }
    }

    private List<Map<String, Object>> queryProcedureColumnsWithCaseFallback(
        DatabaseMetaData md,
        String catalog,
        String schema,
        String routineName,
        String specificName
    ) {
        List<Map<String, Object>> res = queryProcedureColumns(md, catalog, schema, routineName, specificName);
        if (res.isEmpty()) {
            String upper = routineName.toUpperCase(Locale.ROOT);
            String upperSchema = schema != null ? schema.toUpperCase(Locale.ROOT) : null;
            if (!upper.equals(routineName) || (schema != null && !schema.equals(upperSchema))) {
                res = queryProcedureColumns(md, catalog, upperSchema, upper, specificName);
            }
        }
        return res;
    }

    private List<Map<String, Object>> queryFunctionColumnsWithCaseFallback(
        DatabaseMetaData md,
        String catalog,
        String schema,
        String routineName,
        String specificName
    ) {
        List<Map<String, Object>> res = queryFunctionColumns(md, catalog, schema, routineName, specificName);
        if (res.isEmpty()) {
            String upper = routineName.toUpperCase(Locale.ROOT);
            String upperSchema = schema != null ? schema.toUpperCase(Locale.ROOT) : null;
            if (!upper.equals(routineName) || (schema != null && !schema.equals(upperSchema))) {
                res = queryFunctionColumns(md, catalog, upperSchema, upper, specificName);
            }
        }
        return res;
    }

    private List<Map<String, Object>> queryProcedureColumns(
        DatabaseMetaData md,
        String catalog,
        String schema,
        String namePattern,
        String specificNameFilter
    ) {
        List<Map<String, Object>> out = new ArrayList<>();
        try (ResultSet rs = md.getProcedureColumns(catalog, schema, namePattern, "%")) {
            while (rs.next()) {
                String specName = blankToNull(safeMeta(() -> rs.getString("SPECIFIC_NAME"), null));
                if (specificNameFilter != null && (specName == null || !specificNameFilter.equalsIgnoreCase(specName))) {
                    continue;
                }
                short colType = safeMeta(() -> rs.getShort("COLUMN_TYPE"), (short) DatabaseMetaData.procedureColumnUnknown);
                String mode = mapProcedureColumnMode(colType);
                String colName = blankToNull(safeMeta(() -> rs.getString("COLUMN_NAME"), null));
                if (colName == null) {
                    colName = "RETURN".equals(mode) ? "returnValue" : "param";
                }
                int dataType = safeMeta(() -> rs.getInt("DATA_TYPE"), Types.OTHER);
                String typeName = strOrDefault(safeMeta(() -> rs.getString("TYPE_NAME"), null), jdbcTypeToName(dataType));
                int ordinal = safeMeta(() -> rs.getInt("ORDINAL_POSITION"), out.size() + 1);
                short nullableFlag = safeMeta(() -> rs.getShort("NULLABLE"), (short) DatabaseMetaData.procedureNullableUnknown);
                boolean nullable = nullableFlag != DatabaseMetaData.procedureNoNulls;
                Integer precision = getNullableInt(rs, "PRECISION");
                Integer scale = getNullableInt(rs, "SCALE");
                String remarks = blankToNull(safeMeta(() -> rs.getString("REMARKS"), null));

                Map<String, Object> item = new LinkedHashMap<>();
                item.put("name", colName);
                item.put("mode", mode);
                item.put("typeName", typeName);
                item.put("jdbcType", dataType);
                item.put("ordinalPosition", ordinal);
                item.put("nullable", nullable);
                item.put("precision", precision);
                item.put("scale", scale);
                item.put("specificName", specName);
                item.put("remarks", remarks);
                out.add(item);
            }
        } catch (Throwable ignored) {
        }
        return out;
    }

    private List<Map<String, Object>> queryFunctionColumns(
        DatabaseMetaData md,
        String catalog,
        String schema,
        String namePattern,
        String specificNameFilter
    ) {
        List<Map<String, Object>> out = new ArrayList<>();
        try (ResultSet rs = md.getFunctionColumns(catalog, schema, namePattern, "%")) {
            while (rs.next()) {
                String specName = blankToNull(safeMeta(() -> rs.getString("SPECIFIC_NAME"), null));
                if (specificNameFilter != null && (specName == null || !specificNameFilter.equalsIgnoreCase(specName))) {
                    continue;
                }
                short colType = safeMeta(() -> rs.getShort("COLUMN_TYPE"), (short) DatabaseMetaData.functionColumnUnknown);
                String mode = mapFunctionColumnMode(colType);
                String colName = blankToNull(safeMeta(() -> rs.getString("COLUMN_NAME"), null));
                if (colName == null) {
                    colName = "RETURN".equals(mode) ? "returnValue" : "param";
                }
                int dataType = safeMeta(() -> rs.getInt("DATA_TYPE"), Types.OTHER);
                String typeName = strOrDefault(safeMeta(() -> rs.getString("TYPE_NAME"), null), jdbcTypeToName(dataType));
                int ordinal = safeMeta(() -> rs.getInt("ORDINAL_POSITION"), out.size() + 1);
                short nullableFlag = safeMeta(() -> rs.getShort("NULLABLE"), (short) DatabaseMetaData.functionNullableUnknown);
                boolean nullable = nullableFlag != DatabaseMetaData.functionNoNulls;
                Integer precision = getNullableInt(rs, "PRECISION");
                Integer scale = getNullableInt(rs, "SCALE");
                String remarks = blankToNull(safeMeta(() -> rs.getString("REMARKS"), null));

                Map<String, Object> item = new LinkedHashMap<>();
                item.put("name", colName);
                item.put("mode", mode);
                item.put("typeName", typeName);
                item.put("jdbcType", dataType);
                item.put("ordinalPosition", ordinal);
                item.put("nullable", nullable);
                item.put("precision", precision);
                item.put("scale", scale);
                item.put("specificName", specName);
                item.put("remarks", remarks);
                out.add(item);
            }
        } catch (Throwable ignored) {
        }
        return out;
    }

    private static ResultSetPayload readResultSetPayload(
        ResultSet rs,
        int maxRows,
        String name,
        I18n.Locale locale
    ) throws SQLException {
        ResultSetMetaData rmd = rs.getMetaData();
        int colCount = rmd.getColumnCount();
        List<Map<String, Object>> columns = new ArrayList<>(colCount);
        Map<String, Integer> seen = new HashMap<>();
        for (int i = 1; i <= colCount; i++) {
            final int colIdx = i;
            String label = safeMeta(() -> rmd.getColumnLabel(colIdx), null);
            String colName = safeMeta(() -> rmd.getColumnName(colIdx), null);
            if (label == null || label.isEmpty()) {
                label = colName;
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
            col.put("nullable", safeMeta(() -> rmd.isNullable(colIdx), ResultSetMetaData.columnNullableUnknown) != ResultSetMetaData.columnNoNulls);
            col.put("sourceTable", blankToNull(safeMeta(() -> rmd.getTableName(colIdx), null)));
            col.put("sourceColumn", blankToNull(colName));
            col.put("editable", false);
            columns.add(col);
        }

        List<List<Object>> rows = new ArrayList<>();
        boolean hasMore = false;
        while (rs.next()) {
            if (maxRows > 0 && rows.size() >= maxRows) {
                hasMore = true;
                break;
            }
            List<Object> row = new ArrayList<>(colCount);
            for (int i = 1; i <= colCount; i++) {
                row.add(decodeCell(rs, rmd, i, locale));
            }
            rows.add(row);
        }
        return new ResultSetPayload(name, columns, rows, 0L, hasMore, collectWarnings(safeMeta(rs::getWarnings, null)));
    }

    private String tryFetchNativeDdl(SessionHolder holder, String ns, String objectName, String objectType) {
        if (objectName.isBlank()) {
            return null;
        }
        String db = holder.dbType.toLowerCase(Locale.ROOT);
        String resolvedType = normalizeDdlObjectType(objectType);
        try {
            if ("oracle".equals(db) || "oceanbase-oracle".equals(db)) {
                String owner = ns != null ? ns.toUpperCase(Locale.ROOT) : detectCurrentNamespace(holder.conn, holder.dbType);
                try (PreparedStatement ps = holder.conn.prepareStatement(
                    "SELECT DBMS_METADATA.GET_DDL(?, ?, ?) FROM DUAL"
                )) {
                    ps.setString(1, resolvedType);
                    ps.setString(2, objectName.toUpperCase(Locale.ROOT));
                    ps.setString(3, owner != null ? owner.toUpperCase(Locale.ROOT) : null);
                    try (ResultSet rs = ps.executeQuery()) {
                        if (rs.next()) {
                            return rs.getString(1);
                        }
                    }
                }
            } else if ("dm".equals(db)) {
                String owner = ns != null ? ns : detectCurrentNamespace(holder.conn, holder.dbType);
                try (PreparedStatement ps = holder.conn.prepareStatement(
                    "SELECT DBMS_METADATA.GET_DDL(?, ?, ?) FROM DUAL"
                )) {
                    ps.setString(1, resolvedType);
                    ps.setString(2, objectName);
                    ps.setString(3, owner);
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

    private static Map<String, String> fetchOracleTableComments(Connection conn, String schema) {
        Map<String, String> comments = new HashMap<>();
        String owner = schema != null ? schema.toUpperCase(Locale.ROOT) : null;
        String sql = owner != null
            ? "SELECT TABLE_NAME, COMMENTS FROM ALL_TAB_COMMENTS WHERE OWNER = ? AND COMMENTS IS NOT NULL"
            : "SELECT TABLE_NAME, COMMENTS FROM USER_TAB_COMMENTS WHERE COMMENTS IS NOT NULL";
        try (PreparedStatement ps = conn.prepareStatement(sql)) {
            if (owner != null) {
                ps.setString(1, owner);
            }
            try (ResultSet rs = ps.executeQuery()) {
                while (rs.next()) {
                    String t = rs.getString(1);
                    String c = blankToNull(rs.getString(2));
                    if (t != null && c != null) {
                        comments.put(t, c);
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return comments;
    }

    private static Map<String, String> fetchOracleColumnComments(Connection conn, String schema, String table) {
        Map<String, String> comments = new HashMap<>();
        if (table == null || table.isBlank()) {
            return comments;
        }
        String owner = schema != null ? schema.toUpperCase(Locale.ROOT) : null;
        String sql = owner != null
            ? "SELECT COLUMN_NAME, COMMENTS FROM ALL_COL_COMMENTS WHERE OWNER = ? AND TABLE_NAME = ? AND COMMENTS IS NOT NULL"
            : "SELECT COLUMN_NAME, COMMENTS FROM USER_COL_COMMENTS WHERE TABLE_NAME = ? AND COMMENTS IS NOT NULL";
        try (PreparedStatement ps = conn.prepareStatement(sql)) {
            if (owner != null) {
                ps.setString(1, owner);
                ps.setString(2, table);
            } else {
                ps.setString(1, table);
            }
            try (ResultSet rs = ps.executeQuery()) {
                while (rs.next()) {
                    String col = rs.getString(1);
                    String c = blankToNull(rs.getString(2));
                    if (col != null && c != null) {
                        comments.put(col, c);
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return comments;
    }

    private static void enableDbmsOutputQuietly(Connection conn) {
        try (CallableStatement enable = conn.prepareCall("{call DBMS_OUTPUT.ENABLE(NULL)}")) {
            enable.execute();
            return;
        } catch (Throwable ignored) {
        }
        try (CallableStatement enable = conn.prepareCall("{call DBMS_OUTPUT.ENABLE(1000000)}")) {
            enable.execute();
        } catch (Throwable ignored) {
        }
    }

    private static List<String> fetchDbmsOutputQuietly(Connection conn) {
        List<String> lines = new ArrayList<>();
        try (CallableStatement getLine = conn.prepareCall("{call DBMS_OUTPUT.GET_LINE(?, ?)}")) {
            getLine.registerOutParameter(1, Types.VARCHAR);
            getLine.registerOutParameter(2, Types.INTEGER);
            for (int i = 0; i < MAX_DBMS_OUTPUT_LINES; i++) {
                getLine.execute();
                int status = getLine.getInt(2);
                if (status != 0) {
                    break;
                }
                String line = getLine.getString(1);
                lines.add(line != null ? line : "");
            }
        } catch (Throwable ignored) {
            // Best-effort capture: never interrupt a successful routine invocation.
        }
        return lines;
    }

    private static void registerOutParameterSafe(
        CallableStatement cs,
        int sqlIdx,
        String dbType,
        String sqlTypeName,
        Integer explicitJdbcType
    ) throws SQLException {
        if (isCursorType(sqlTypeName, explicitJdbcType)) {
            if (isOracleOrDameng(dbType)) {
                try {
                    cs.registerOutParameter(sqlIdx, Types.REF_CURSOR);
                    return;
                } catch (SQLException | UnsupportedOperationException ignored) {
                    cs.registerOutParameter(sqlIdx, ORACLE_CURSOR_TYPE);
                    return;
                }
            }
            try {
                cs.registerOutParameter(sqlIdx, Types.REF_CURSOR);
            } catch (SQLException | UnsupportedOperationException ignored) {
                cs.registerOutParameter(sqlIdx, Types.OTHER);
            }
            return;
        }

        int jdbcType = resolveJdbcType(sqlTypeName, explicitJdbcType);
        try {
            cs.registerOutParameter(sqlIdx, jdbcType);
        } catch (SQLException e) {
            if (jdbcType != Types.VARCHAR) {
                cs.registerOutParameter(sqlIdx, Types.VARCHAR);
            } else {
                throw e;
            }
        }
    }

    @SuppressWarnings("unchecked")
    private static Object extractScalarFunctionReturn(List<Map<String, Object>> resultSets) {
        if (resultSets.size() != 1) {
            return MISSING_SCALAR_RETURN;
        }
        Map<String, Object> first = resultSets.get(0);
        List<?> cols = asList(first.get("columns"));
        List<?> rows = asList(first.get("rows"));
        if (cols.size() == 1 && rows.size() == 1) {
            List<Object> row0 = (List<Object>) rows.get(0);
            if (row0.size() == 1) {
                resultSets.remove(0);
                return row0.get(0);
            }
        }
        return MISSING_SCALAR_RETURN;
    }

    private static Object readCallableOutValue(CallableStatement cs, int sqlIdx) throws SQLException {
        try {
            return cs.getObject(sqlIdx);
        } catch (SQLException firstErr) {
            try {
                return cs.getString(sqlIdx);
            } catch (SQLException ignored) {
                throw firstErr;
            }
        }
    }

    private static void bindCallableInput(CallableStatement cs, int sqlIdx, Object value, int jdbcType) throws SQLException {
        if (value == null) {
            try {
                cs.setNull(sqlIdx, jdbcType == Types.OTHER ? Types.VARCHAR : jdbcType);
            } catch (SQLException ignored) {
                cs.setObject(sqlIdx, null);
            }
            return;
        }
        if (value instanceof Boolean b) {
            cs.setBoolean(sqlIdx, b);
        } else if (value instanceof Long l) {
            if (jdbcType == Types.INTEGER || jdbcType == Types.SMALLINT || jdbcType == Types.TINYINT) {
                cs.setInt(sqlIdx, l.intValue());
            } else {
                cs.setLong(sqlIdx, l);
            }
        } else if (value instanceof Integer n) {
            cs.setInt(sqlIdx, n);
        } else if (value instanceof Double d) {
            cs.setDouble(sqlIdx, d);
        } else {
            String text = value.toString();
            if (jdbcType == Types.NUMERIC || jdbcType == Types.DECIMAL) {
                try {
                    cs.setBigDecimal(sqlIdx, new BigDecimal(text.trim()));
                    return;
                } catch (NumberFormatException ignored) {
                }
            } else if (jdbcType == Types.INTEGER || jdbcType == Types.BIGINT) {
                try {
                    cs.setLong(sqlIdx, Long.parseLong(text.trim()));
                    return;
                } catch (NumberFormatException ignored) {
                }
            }
            cs.setString(sqlIdx, text);
        }
    }

    private static Object decodeStandaloneValue(Object obj) {
        if (obj == null) {
            return null;
        }
        if (obj instanceof Boolean || obj instanceof Integer || obj instanceof Long || obj instanceof Short || obj instanceof Byte) {
            return obj;
        }
        if (obj instanceof Double d) {
            return Double.isFinite(d) ? d : d.toString();
        }
        if (obj instanceof Float f) {
            return Float.isFinite(f) ? f.doubleValue() : f.toString();
        }
        if (obj instanceof BigDecimal bd) {
            return bd.toPlainString();
        }
        if (obj instanceof byte[] bytes) {
            return toHex(bytes);
        }
        try {
            if (obj instanceof Clob clob) {
                long len = clob.length();
                int readLen = (int) Math.min(len, 262144);
                return clob.getSubString(1, readLen);
            }
            if (obj instanceof Blob blob) {
                long len = blob.length();
                int readLen = (int) Math.min(len, 65536);
                String hex = toHex(blob.getBytes(1, readLen));
                return len > readLen ? hex + "... (" + len + " bytes)" : hex;
            }
            if (obj instanceof SQLXML xml) {
                return xml.getString();
            }
        } catch (Throwable ignored) {
        }
        return obj.toString();
    }

    private static boolean isCursorType(String sqlTypeName, Integer explicitJdbcType) {
        if (explicitJdbcType != null && (explicitJdbcType == Types.REF_CURSOR || explicitJdbcType == ORACLE_CURSOR_TYPE)) {
            return true;
        }
        if (sqlTypeName == null) {
            return false;
        }
        String upper = sqlTypeName.trim().toUpperCase(Locale.ROOT);
        return upper.contains("CURSOR");
    }

    private static int resolveJdbcType(String sqlTypeName, Integer explicitJdbcType) {
        if (explicitJdbcType != null) {
            return explicitJdbcType;
        }
        if (sqlTypeName == null || sqlTypeName.isBlank()) {
            return Types.VARCHAR;
        }
        String upper = sqlTypeName.trim().toUpperCase(Locale.ROOT);
        int paren = upper.indexOf('(');
        if (paren > 0) {
            upper = upper.substring(0, paren).trim();
        }
        if (upper.contains("CURSOR")) {
            return Types.REF_CURSOR;
        }
        return switch (upper) {
            case "INT", "INTEGER", "INT4", "MEDIUMINT", "PLS_INTEGER", "BINARY_INTEGER" -> Types.INTEGER;
            case "BIGINT", "INT8" -> Types.BIGINT;
            case "SMALLINT", "INT2" -> Types.SMALLINT;
            case "TINYINT" -> Types.TINYINT;
            case "DECIMAL", "NUMERIC", "NUMBER", "DEC", "MONEY" -> Types.DECIMAL;
            case "FLOAT", "REAL", "BINARY_FLOAT" -> Types.FLOAT;
            case "DOUBLE", "DOUBLE PRECISION", "BINARY_DOUBLE" -> Types.DOUBLE;
            case "BOOL", "BOOLEAN", "BIT" -> Types.BOOLEAN;
            case "DATE" -> Types.DATE;
            case "TIME" -> Types.TIME;
            case "TIMESTAMP", "DATETIME", "DATETIME2", "TIMESTAMP WITH TIME ZONE" -> Types.TIMESTAMP;
            case "CLOB", "NCLOB", "TEXT", "LONGTEXT" -> Types.CLOB;
            case "BLOB", "RAW", "BINARY", "VARBINARY", "BYTEA" -> Types.VARBINARY;
            case "CHAR", "NCHAR" -> Types.CHAR;
            case "NVARCHAR", "NVARCHAR2" -> Types.NVARCHAR;
            default -> Types.VARCHAR;
        };
    }

    private static String jdbcTypeToName(int jdbcType) {
        return switch (jdbcType) {
            case Types.INTEGER -> "INTEGER";
            case Types.BIGINT -> "BIGINT";
            case Types.SMALLINT -> "SMALLINT";
            case Types.TINYINT -> "TINYINT";
            case Types.NUMERIC -> "NUMERIC";
            case Types.DECIMAL -> "DECIMAL";
            case Types.FLOAT, Types.REAL -> "FLOAT";
            case Types.DOUBLE -> "DOUBLE";
            case Types.BOOLEAN, Types.BIT -> "BOOLEAN";
            case Types.DATE -> "DATE";
            case Types.TIME -> "TIME";
            case Types.TIMESTAMP -> "TIMESTAMP";
            case Types.CLOB -> "CLOB";
            case Types.BLOB -> "BLOB";
            case Types.BINARY, Types.VARBINARY, Types.LONGVARBINARY -> "VARBINARY";
            case Types.REF_CURSOR, ORACLE_CURSOR_TYPE -> "SYS_REFCURSOR";
            case Types.CHAR -> "CHAR";
            case Types.NVARCHAR -> "NVARCHAR";
            default -> "VARCHAR";
        };
    }

    private static String mapProcedureColumnMode(short colType) {
        return switch (colType) {
            case DatabaseMetaData.procedureColumnIn -> "IN";
            case DatabaseMetaData.procedureColumnInOut -> "INOUT";
            case DatabaseMetaData.procedureColumnOut -> "OUT";
            case DatabaseMetaData.procedureColumnReturn -> "RETURN";
            case DatabaseMetaData.procedureColumnResult -> "RESULT";
            default -> "UNKNOWN";
        };
    }

    private static String mapFunctionColumnMode(short colType) {
        return switch (colType) {
            case DatabaseMetaData.functionColumnIn -> "IN";
            case DatabaseMetaData.functionColumnInOut -> "INOUT";
            case DatabaseMetaData.functionColumnOut -> "OUT";
            case DatabaseMetaData.functionReturn -> "RETURN";
            case DatabaseMetaData.functionColumnResult -> "RESULT";
            default -> "UNKNOWN";
        };
    }

    private static String mapIndexType(short type) {
        return switch (type) {
            case DatabaseMetaData.tableIndexClustered -> "CLUSTERED";
            case DatabaseMetaData.tableIndexHashed -> "HASHED";
            case DatabaseMetaData.tableIndexOther -> "BTREE";
            default -> "BTREE";
        };
    }

    private static String normalizeDdlObjectType(String objectType) {
        if (objectType == null || objectType.isBlank()) {
            return "TABLE";
        }
        String upper = objectType.trim().toUpperCase(Locale.ROOT);
        return switch (upper) {
            case "TABLE", "VIEW", "MATERIALIZED_VIEW", "PROCEDURE", "FUNCTION", "TRIGGER", "PACKAGE", "SEQUENCE", "INDEX" ->
                "MATERIALIZED_VIEW".equals(upper) ? "MATERIALIZED_VIEW" : upper;
            default -> "TABLE";
        };
    }

    private static String formatQualifiedRoutineName(String schemaName, String routineName) {
        if (schemaName == null || schemaName.isBlank()) {
            return routineName.trim();
        }
        String trimmedName = routineName.trim();
        if (trimmedName.contains(".")) {
            // Could be schema.proc or package.proc; prefix schema only if not already prefixed with same schema
            String firstSeg = trimmedName.substring(0, trimmedName.indexOf('.')).replace("\"", "");
            if (firstSeg.equalsIgnoreCase(schemaName.trim())) {
                return trimmedName;
            }
        }
        return "\"" + schemaName.trim().replace("\"", "\"\"") + "\"." + trimmedName;
    }

    private static List<RoutineParamSpec> parseRoutineParams(List<?> rawList) {
        List<RoutineParamSpec> specs = new ArrayList<>();
        for (int i = 0; i < rawList.size(); i++) {
            Object item = rawList.get(i);
            if (!(item instanceof Map<?, ?> m)) {
                continue;
            }
            String name = strOrDefault(m.get("name"), "param_" + (i + 1));
            String mode = strOrDefault(m.get("mode"), "IN").trim().toUpperCase(Locale.ROOT);
            Object value = m.get("value");
            String sqlType = blankToNull(str(m.get("sqlType")));
            if (sqlType == null) {
                sqlType = blankToNull(str(m.get("typeName")));
            }
            Integer jdbcType = m.get("jdbcType") instanceof Number n ? n.intValue() : null;
            specs.add(new RoutineParamSpec(name, mode, value, sqlType, jdbcType));
        }
        return specs;
    }

    private static boolean needsLength(String typeName) {
        String upper = typeName.toUpperCase(Locale.ROOT);
        return upper.contains("CHAR") && !upper.contains("(");
    }

    private static boolean needsPrecisionScale(String typeName) {
        String upper = typeName.toUpperCase(Locale.ROOT);
        return (upper.contains("DECIMAL") || upper.contains("NUMERIC") || upper.equals("NUMBER"))
            && !upper.contains("(");
    }

    /**
     * Resilient cell value decoder: never fails the entire row on exotic vendor column types.
     */
    private static Object decodeCell(ResultSet rs, ResultSetMetaData rmd, int idx, I18n.Locale locale) throws SQLException {
        int jdbcType = rmd.getColumnType(idx);
        try {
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
                    if (len > 16 * 1024 * 1024) {
                        throw new SQLException(I18n.blobTooLarge(locale));
                    }
                    try (var input = blob.getBinaryStream()) {
                        byte[] bytes = input.readNBytes((int) len);
                        if (bytes.length != len || input.read() != -1) {
                            throw new SQLException(I18n.blobLengthMismatch(locale));
                        }
                        return toHex(bytes);
                    }
                }
                case Types.CLOB, Types.NCLOB -> {
                    Clob clob = rs.getClob(idx);
                    if (clob == null) {
                        return null;
                    }
                    long len = clob.length();
                    if (len > 16 * 1024 * 1024) {
                        throw new SQLException(I18n.clobTooLarge(locale));
                    }
                    try (var reader = clob.getCharacterStream()) {
                        StringBuilder value = new StringBuilder((int) len);
                        char[] buffer = new char[8192];
                        int count;
                        while ((count = reader.read(buffer)) != -1) {
                            value.append(buffer, 0, count);
                            if (value.length() > 16 * 1024 * 1024) {
                                throw new SQLException(I18n.clobTooLarge(locale));
                            }
                        }
                        if (value.length() != len && value.codePointCount(0, value.length()) != len) {
                            throw new SQLException(I18n.clobLengthMismatch(locale));
                        }
                        return value.toString();
                    }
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
            if (jdbcType == Types.BLOB || jdbcType == Types.CLOB || jdbcType == Types.NCLOB) {
                throw new SQLException(I18n.lobReadFailed(locale), fallbackErr);
            }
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

    private static long getSafeUpdateCount(Statement stmt) throws SQLException {
        try {
            return stmt.getLargeUpdateCount();
        } catch (SQLFeatureNotSupportedException | UnsupportedOperationException | AbstractMethodError ignored) {
            return stmt.getUpdateCount();
        }
    }

    private static long executeSafeLargeUpdate(PreparedStatement ps) throws SQLException {
        try {
            return ps.executeLargeUpdate();
        } catch (SQLFeatureNotSupportedException | UnsupportedOperationException | AbstractMethodError ignored) {
            return ps.executeUpdate();
        }
    }

    private static void clearWarningsQuietly(Statement stmt) {
        try {
            stmt.clearWarnings();
        } catch (Throwable ignored) {
        }
    }

    private static void clearWarningsQuietly(Connection conn) {
        try {
            conn.clearWarnings();
        } catch (Throwable ignored) {
        }
    }

    private static List<String> collectAllWarnings(Statement stmt, Connection conn) {
        LinkedHashSet<String> merged = new LinkedHashSet<>();
        if (stmt != null) {
            merged.addAll(collectWarnings(safeMeta(stmt::getWarnings, null)));
        }
        if (conn != null) {
            merged.addAll(collectWarnings(safeMeta(conn::getWarnings, null)));
        }
        clearWarningsQuietly(stmt);
        clearWarningsQuietly(conn);
        return new ArrayList<>(merged);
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

    private static void activateConnectionNamespace(
        Connection conn,
        String dbType,
        String namespace,
        I18n.Locale locale
    ) throws SQLException {
        boolean catalog = isCatalogNamespace(dbType);
        try {
            if (catalog) {
                conn.setCatalog(namespace);
            } else {
                conn.setSchema(namespace);
            }
            // 某些驱动会静默忽略 setSchema，不能在默认库继续执行。
            if (namespace.equals(catalog ? conn.getCatalog() : conn.getSchema())) {
                return;
            }
        } catch (SQLException | AbstractMethodError | UnsupportedOperationException ex) {
            if (!isOracleLike(dbType) && !"h2".equalsIgnoreCase(dbType) && !"dm".equalsIgnoreCase(dbType)) {
                throw new SQLException(I18n.namespaceSwitchFailed(locale), ex);
            }
        }
        String escaped = namespace.replace("\"", "\"\"");
        try (Statement st = conn.createStatement()) {
            if (isOracleLike(dbType)) {
                st.execute("ALTER SESSION SET CURRENT_SCHEMA = \"" + escaped + "\"");
            } else if ("h2".equalsIgnoreCase(dbType) || "dm".equalsIgnoreCase(dbType)) {
                st.execute("SET SCHEMA \"" + escaped + "\"");
            } else {
                throw new SQLException(I18n.driverDidNotSwitchNamespace(locale));
            }
        }
    }

    private static String resolveSchemaPattern(Connection conn, String dbType, String ns) {
        if (ns != null && !ns.isBlank()) {
            return ns;
        }
        return detectCurrentNamespace(conn, dbType);
    }

    /**
     * Escape JDBC LIKE wildcards ({@code %}, {@code _}) and the driver's search-string escape
     * character so literal schema / table names containing underscores never match sibling schemas.
     */
    static String escapeMetadataPattern(String literal, String escape) {
        if (literal == null || literal.isEmpty() || escape == null || escape.isEmpty()) {
            return literal;
        }
        StringBuilder sb = new StringBuilder(literal.length() + 4);
        int escLen = escape.length();
        for (int i = 0; i < literal.length(); ) {
            if (literal.startsWith(escape, i)) {
                sb.append(escape).append(escape);
                i += escLen;
                continue;
            }
            char c = literal.charAt(i);
            if (c == '%' || c == '_') {
                sb.append(escape).append(c);
            } else {
                sb.append(c);
            }
            i++;
        }
        return sb.toString();
    }

    private static String escapeMetadataPattern(DatabaseMetaData md, String literal) {
        if (literal == null || literal.isEmpty()) {
            return literal;
        }
        try {
            return escapeMetadataPattern(literal, md.getSearchStringEscape());
        } catch (Throwable ignored) {
            return literal;
        }
    }

    private static String resolveTableName(DatabaseMetaData md, String catalog, String schema, String table) {
        if (table == null || table.isBlank()) {
            return table;
        }
        String schemaPattern = escapeMetadataPattern(md, schema);
        try (ResultSet rs = md.getTables(catalog, schemaPattern, escapeMetadataPattern(md, table), null)) {
            if (rs.next()) {
                return rs.getString("TABLE_NAME");
            }
        } catch (Throwable ignored) {
        }
        // Fallback for case-folding dialects (Oracle / Dameng / H2 uppercase identifiers)
        String upper = table.toUpperCase(Locale.ROOT);
        if (!upper.equals(table)) {
            try (ResultSet rs = md.getTables(catalog, schemaPattern, escapeMetadataPattern(md, upper), null)) {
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

    private static boolean isOracleOrDameng(String dbType) {
        if (dbType == null) {
            return false;
        }
        return switch (dbType.toLowerCase(Locale.ROOT)) {
            case "oracle", "oceanbase-oracle", "dm" -> true;
            default -> false;
        };
    }

    private static List<String> collectWarnings(SQLWarning w) {
        List<String> out = new ArrayList<>();
        int guard = 0;
        while (w != null && guard++ < MAX_WARNINGS) {
            if (w.getMessage() != null && !w.getMessage().isBlank()) {
                out.add(w.getMessage());
            }
            w = w.getNextWarning();
        }
        return out;
    }

    private static Integer getNullableInt(ResultSet rs, String colLabel) {
        try {
            int val = rs.getInt(colLabel);
            return rs.wasNull() ? null : val;
        } catch (Throwable ignored) {
            return null;
        }
    }

    private static RpcException mapSqlException(SQLException e, I18n.Locale locale) {
        String state = e.getSQLState() != null ? e.getSQLState() : "";
        String msg = cleanSqlError(e);
        if ("57014".equals(state) || msg.toLowerCase(Locale.ROOT).contains("cancel")) {
            return new RpcException(-32009, 409, I18n.sqlCancelledWithDetail(locale, msg));
        }
        if (msg.toLowerCase(Locale.ROOT).contains("timeout")) {
            return new RpcException(-32008, 408, I18n.sqlTimeoutWithDetail(locale, msg));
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

    private static final class ResultSetPayload {
        final String name;
        final List<Map<String, Object>> columns;
        final List<List<Object>> rows;
        final long affectedRows;
        final boolean hasMore;
        final List<String> warnings;

        ResultSetPayload(
            String name,
            List<Map<String, Object>> columns,
            List<List<Object>> rows,
            long affectedRows,
            boolean hasMore,
            List<String> warnings
        ) {
            this.name = name;
            this.columns = columns;
            this.rows = rows;
            this.affectedRows = affectedRows;
            this.hasMore = hasMore;
            this.warnings = warnings;
        }

        Map<String, Object> toMap() {
            Map<String, Object> m = new LinkedHashMap<>();
            if (name != null) {
                m.put("name", name);
            }
            m.put("columns", columns);
            m.put("rows", rows);
            m.put("affectedRows", affectedRows);
            m.put("hasMore", hasMore);
            m.put("warnings", warnings);
            return m;
        }
    }

    private static final class RoutineParamSpec {
        final String name;
        final String mode;
        final Object value;
        final String sqlType;
        final Integer jdbcType;

        RoutineParamSpec(String name, String mode, Object value, String sqlType, Integer jdbcType) {
            this.name = name;
            this.mode = mode;
            this.value = value;
            this.sqlType = sqlType;
            this.jdbcType = jdbcType;
        }
    }

    private static final class OrderedColumn {
        final int ordinal;
        final String name;

        OrderedColumn(int ordinal, String name) {
            this.ordinal = ordinal;
            this.name = name;
        }
    }

    private static final class OrderedFk {
        final String name;
        final int keySeq;
        final Map<String, Object> payload;

        OrderedFk(String name, int keySeq, Map<String, Object> payload) {
            this.name = name;
            this.keySeq = keySeq;
            this.payload = payload;
        }
    }

    private static final class IndexAccum {
        final String name;
        final boolean unique;
        final String indexType;
        final boolean pkBacking;
        final List<OrderedColumn> orderedColumns = new ArrayList<>();

        IndexAccum(String name, boolean unique, String indexType, boolean pkBacking) {
            this.name = name;
            this.unique = unique;
            this.indexType = indexType;
            this.pkBacking = pkBacking;
        }
    }

    private static final class SessionHolder {
        final String sessionId;
        final String dbType;
        final Connection conn;
        final I18n.Locale locale;
        final Object lock = new Object();
        final ConcurrentHashMap<String, Statement> activeStatements = new ConcurrentHashMap<>();

        SessionHolder(String sessionId, String dbType, Connection conn, I18n.Locale locale) {
            this.sessionId = sessionId;
            this.dbType = dbType;
            this.conn = conn;
            this.locale = locale != null ? locale : I18n.Locale.EN;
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
