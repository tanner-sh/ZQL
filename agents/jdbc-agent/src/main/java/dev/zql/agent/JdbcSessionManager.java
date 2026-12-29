package dev.zql.agent;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.math.BigDecimal;
import java.math.BigInteger;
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
import java.time.OffsetDateTime;
import java.time.OffsetTime;
import java.time.ZonedDateTime;
import java.util.ArrayList;
import java.util.Base64;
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
import java.util.concurrent.TimeUnit;
import java.util.concurrent.locks.ReentrantLock;

/**
 * Manages live JDBC sessions, cancellation hooks, multi-result sets, CallableStatement routine
 * invocation, resilient value decoding, and metadata inspection.
 */
public final class JdbcSessionManager {
    private static final int MAX_EXTRA_RESULT_SETS = 20;
    private static final int MAX_ROUTINE_RESULT_SETS = 20;
    private static final int MAX_WARNINGS = 50;
    private static final int MAX_DBMS_OUTPUT_LINES = 2000;
    private static final int MAX_LOB_SIZE = 16 * 1024 * 1024;
    private static final int MAX_UPDATE_BATCH_ITERATIONS = 1000;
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
        if (this.driverLoader != null) {
            this.driverLoader.setActiveSessionsChecker(() -> !this.sessions.isEmpty());
        }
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
        List<SessionHolder> snapshot = new ArrayList<>(sessions.values());
        sessions.clear();
        for (SessionHolder holder : snapshot) {
            holder.closeQuietly();
        }
        if (driverLoader != null) {
            driverLoader.close();
        }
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

        try (AutoCloseable openLease = driverLoader.acquireOpenLease()) {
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
                    throw mapSqlException(e, locale);
                }
            }

            String sessionId = "jdbc-" + UUID.randomUUID();
            SessionHolder holder = new SessionHolder(sessionId, dbType, conn, locale);
            sessions.put(sessionId, holder);

            Map<String, Object> out = new LinkedHashMap<>();
            out.put("sessionId", sessionId);
            return out;
        }
    }

    private Map<String, Object> closeSession(Map<String, Object> params) {
        String sessionId = str(params.get("sessionId"));
        if (sessionId != null) {
            SessionHolder removed = sessions.remove(sessionId);
            if (removed != null) {
                removed.closeQuietly();
            }
            if (driverLoader != null) {
                driverLoader.reclaimRetiredLoadersIfIdle();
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
        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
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
            } catch (SQLException e) {
                throw mapSqlException(e, locale);
            }
            return Map.of("ok", true);
        }
    }

    private Map<String, Object> serverInfo(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            try {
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
            } catch (SQLException e) {
                throw mapSqlException(e, locale);
            }
        }
    }

    private static int safeMaxRowsLimit(int maxRows) {
        return maxRows >= Integer.MAX_VALUE ? Integer.MAX_VALUE : maxRows + 1;
    }

    private Map<String, Object> executeQuery(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String sql = strOrDefault(params.get("sql"), "");
        String requestId = strOrDefault(params.get("requestId"), UUID.randomUUID().toString());
        List<?> bindParams = asList(params.get("params"));
        int maxRows = intOrDefault(params.get("maxRows"), 0);
        int timeoutSecs = Math.max(1, intOrDefault(params.get("timeoutSecs"), 30));

        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            Statement stmt = null;
            try {
                clearWarningsQuietly(holder.conn);
                boolean hasResultSet;
                if (bindParams.isEmpty()) {
                    stmt = holder.conn.createStatement();
                    stmt.setQueryTimeout(timeoutSecs);
                    if (isOracleOrDameng(holder.dbType)) {
                        setFetchSizeQuietly(stmt, maxRows > 0 ? Math.min(maxRows + 1, 500) : 500);
                    }
                    if (maxRows > 0) {
                        stmt.setMaxRows(safeMaxRowsLimit(maxRows));
                    }
                    clearWarningsQuietly(stmt);
                    holder.activeStatements.put(requestId, stmt);
                    hasResultSet = stmt.execute(sql);
                } else {
                    PreparedStatement ps = holder.conn.prepareStatement(sql);
                    stmt = ps;
                    ps.setQueryTimeout(timeoutSecs);
                    if (isOracleOrDameng(holder.dbType)) {
                        setFetchSizeQuietly(ps, maxRows > 0 ? Math.min(maxRows + 1, 500) : 500);
                    }
                    if (maxRows > 0) {
                        ps.setMaxRows(safeMaxRowsLimit(maxRows));
                    }
                    clearWarningsQuietly(ps);
                    bindParameters(ps, bindParams, locale);
                    holder.activeStatements.put(requestId, ps);
                    hasResultSet = ps.execute();
                }

                List<Map<String, Object>> columns = new ArrayList<>();
                List<List<Object>> rows = new ArrayList<>();
                List<Integer> binaryCells = null;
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
                            binaryCells = primary.binaryCells;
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
                                    binaryCells = payload.binaryCells;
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
                if (binaryCells != null && !binaryCells.isEmpty()) {
                    out.put("binaryCells", binaryCells);
                }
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

        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            Statement stmt = null;
            try {
                clearWarningsQuietly(holder.conn);
                long affected = 0;
                if (bindParams.isEmpty()) {
                    stmt = holder.conn.createStatement();
                    stmt.setQueryTimeout(timeoutSecs);
                    clearWarningsQuietly(stmt);
                    holder.activeStatements.put(requestId, stmt);
                    boolean isRs = stmt.execute(sql);
                    if (isRs) {
                        try (ResultSet ignoredRs = stmt.getResultSet()) {
                            // Drain/close initial result set if any
                        }
                    } else {
                        long uc = getSafeUpdateCount(stmt);
                        if (uc > 0) {
                            affected += uc;
                        }
                    }
                    for (int iter = 0; iter < MAX_UPDATE_BATCH_ITERATIONS; iter++) {
                        boolean nextIsRs;
                        try {
                            nextIsRs = stmt.getMoreResults();
                        } catch (SQLException | UnsupportedOperationException ignored) {
                            break;
                        }
                        if (nextIsRs) {
                            try (ResultSet ignoredRs = stmt.getResultSet()) {
                                // Drain/close any intermediate result set
                            }
                        } else {
                            long nextUc = getSafeUpdateCount(stmt);
                            if (nextUc == -1L) {
                                break;
                            }
                            if (nextUc > 0) {
                                affected += nextUc;
                            }
                        }
                    }
                } else {
                    PreparedStatement ps = holder.conn.prepareStatement(sql);
                    stmt = ps;
                    ps.setQueryTimeout(timeoutSecs);
                    clearWarningsQuietly(ps);
                    bindParameters(ps, bindParams, locale);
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
        String requestId = strOrDefault(params.get("requestId"), UUID.randomUUID().toString());
        int timeoutSecs = Math.max(1, intOrDefault(params.get("timeoutSecs"), 30));
        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            Statement stmt = null;
            try {
                stmt = holder.conn.createStatement();
                stmt.setQueryTimeout(timeoutSecs);
                holder.activeStatements.put(requestId, stmt);
                stmt.execute(sql);
                return Map.of("ok", true);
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
        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            try {
                holder.conn.setAutoCommit(false);
                return Map.of("ok", true);
            } catch (SQLException e) {
                throw mapSqlException(e, locale);
            }
        }
    }

    private Map<String, Object> commitTransaction(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            try {
                if (!holder.conn.getAutoCommit()) {
                    holder.conn.commit();
                    holder.conn.setAutoCommit(true);
                }
                return Map.of("ok", true);
            } catch (SQLException e) {
                throw mapSqlException(e, locale);
            }
        }
    }

    private Map<String, Object> rollbackTransaction(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            try {
                if (!holder.conn.getAutoCommit()) {
                    holder.conn.rollback();
                    holder.conn.setAutoCommit(true);
                }
                return Map.of("ok", true);
            } catch (SQLException e) {
                throw mapSqlException(e, locale);
            }
        }
    }

    private Map<String, Object> currentNamespace(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            Map<String, Object> out = new LinkedHashMap<>();
            out.put("namespace", detectCurrentNamespace(holder.conn, holder.dbType));
            return out;
        }
    }

    private Map<String, Object> activateNamespace(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String namespace = strOrDefault(params.get("namespace"), "");
        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            if (!namespace.isBlank()) {
                try {
                    activateConnectionNamespace(holder.conn, holder.dbType, namespace, locale);
                } catch (SQLException e) {
                    throw mapSqlException(e, locale);
                }
            }
            return Map.of("ok", true);
        }
    }

    private Map<String, Object> listNamespaces(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            try {
                List<String> namespaces = new ArrayList<>();
                Set<String> seen = new HashSet<>();
                DatabaseMetaData md = holder.conn.getMetaData();
                boolean useCatalog = isCatalogNamespace(holder.dbType);

                if (useCatalog) {
                    try (ResultSet rs = md.getCatalogs()) {
                        while (rs != null && rs.next()) {
                            String cat = rs.getString(1);
                            if (cat != null && !cat.isBlank() && seen.add(cat)) {
                                namespaces.add(cat);
                            }
                        }
                    } catch (SQLFeatureNotSupportedException | UnsupportedOperationException | AbstractMethodError ignored) {
                    } catch (SQLException e) {
                        if (!isMetadataUnsupportedSqlException(e)) {
                            logMetadataWarning("getCatalogs", e);
                            throw mapSqlException(e, locale);
                        }
                    }
                } else {
                    try (ResultSet rs = md.getSchemas()) {
                        while (rs != null && rs.next()) {
                            // JDBC DatabaseMetaData.getSchemas(): 1 = TABLE_SCHEM
                            String sch = rs.getString("TABLE_SCHEM");
                            if (sch != null && !sch.isBlank() && seen.add(sch)) {
                                namespaces.add(sch);
                            }
                        }
                    } catch (SQLFeatureNotSupportedException | UnsupportedOperationException | AbstractMethodError ignored) {
                    } catch (SQLException e) {
                        if (!isMetadataUnsupportedSqlException(e)) {
                            logMetadataWarning("getSchemas", e);
                            throw mapSqlException(e, locale);
                        }
                    }
                }

                if (namespaces.isEmpty()) {
                    String current = detectCurrentNamespace(holder.conn, holder.dbType);
                    if (current != null && !current.isBlank()) {
                        namespaces.add(current);
                    }
                }
                return Map.of("namespaces", namespaces);
            } catch (SQLException e) {
                throw mapSqlException(e, locale);
            }
        }
    }

    private Map<String, Object> listObjects(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String ns = blankToNull(str(params.get("namespace")));
        boolean includeRemarks = Boolean.TRUE.equals(params.get("includeRemarks"));
        String requestId = strOrDefault(params.get("requestId"), UUID.randomUUID().toString());
        int timeoutSecs = Math.max(1, intOrDefault(params.get("timeoutSecs"), 55));
        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            try {
                // Fast-path direct dictionary SQL for Oracle / OceanBase-Oracle / Dameng:
                // avoids `DatabaseMetaData.getTables()` which joins `ALL_TAB_COMMENTS` with
                // `LIKE ... ESCAPE` (especially slow on OceanBase when schema names contain `_`)
                // and frequently exceeds 30s on large schemas.
                if (isOracleOrDameng(holder.dbType)) {
                    List<Map<String, Object>> fastObjects = tryListOracleOrDamengObjects(
                        holder,
                        ns,
                        includeRemarks,
                        requestId,
                        timeoutSecs
                    );
                    if (fastObjects != null) {
                        return Map.of("objects", fastObjects);
                    }
                }

                DatabaseMetaData md = holder.conn.getMetaData();
                String catalog = isCatalogNamespace(holder.dbType) ? ns : null;
                String schema = isCatalogNamespace(holder.dbType) ? null : resolveSchemaPattern(holder.conn, holder.dbType, ns);
                String schemaPattern = escapeMetadataPattern(md, schema);

                List<Map<String, Object>> objects = new ArrayList<>();
                String[] types = new String[] {"TABLE", "VIEW", "MATERIALIZED VIEW", "BASE TABLE"};
                boolean missingAnyRemarks = false;
                try (ResultSet rs = md.getTables(catalog, schemaPattern, "%", types)) {
                    while (rs != null && rs.next()) {
                        // Strict ascending JDBC getTables column order:
                        // 1: TABLE_CAT, 2: TABLE_SCHEM, 3: TABLE_NAME, 4: TABLE_TYPE, 5: REMARKS
                        String tableCat = blankToNull(rs.getString("TABLE_CAT"));
                        String tableSchem = blankToNull(rs.getString("TABLE_SCHEM"));
                        String tableName = rs.getString("TABLE_NAME");
                        String tableTypeRaw = rs.getString("TABLE_TYPE");
                        String remarks = blankToNull(rs.getString("REMARKS"));
                        if (tableName == null || tableName.isBlank()) {
                            continue;
                        }
                        String objType = strOrDefault(tableTypeRaw, "TABLE").toUpperCase(Locale.ROOT);
                        if (objType.contains("VIEW")) {
                            objType = objType.contains("MATERIALIZED") ? "MATERIALIZED_VIEW" : "VIEW";
                        } else {
                            objType = "TABLE";
                        }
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
                    Map<String, String> tabComments = fetchOracleTableComments(holder.conn, schema, false);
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
            } catch (SQLException e) {
                throw mapSqlException(e, locale);
            }
        }
    }

    private List<Map<String, Object>> tryListOracleOrDamengObjects(
        SessionHolder holder,
        String requestedNs,
        boolean includeRemarks,
        String requestId,
        int timeoutSecs
    ) {
        String currentUser = querySingleStringPreparedQuietly(holder.conn, "SELECT USER FROM DUAL");
        if (currentUser == null) {
            // Mock JDBC connections or drivers without `prepareStatement` fall back to `DatabaseMetaData.getTables`.
            return null;
        }
        String effectiveOwner = requestedNs != null
            ? requestedNs
            : detectCurrentNamespace(holder.conn, holder.dbType);
        if (effectiveOwner == null || effectiveOwner.isBlank()) {
            effectiveOwner = currentUser;
        }
        boolean isSelfOwner = effectiveOwner.equalsIgnoreCase(currentUser);
        String resolvedOwner = isSelfOwner ? currentUser : effectiveOwner;

        List<Map<String, Object>> objects = new ArrayList<>();
        Map<String, Map<String, Object>> byUpperName = new HashMap<>();

        if (isSelfOwner) {
            String sql = "SELECT TABLE_NAME, 'TABLE' AS OBJECT_TYPE FROM USER_TABLES "
                + "UNION ALL "
                + "SELECT VIEW_NAME, 'VIEW' AS OBJECT_TYPE FROM USER_VIEWS "
                + "ORDER BY 2, 1";
            if (!runOracleObjectListQuery(
                holder,
                sql,
                null,
                resolvedOwner,
                requestId,
                timeoutSecs,
                objects,
                byUpperName
            )) {
                return null;
            }
            // Best-effort materialized views (skip quietly if USER_MVIEWS is unavailable, e.g. DM8).
            runOracleMviewListQuery(
                holder,
                "SELECT MVIEW_NAME FROM USER_MVIEWS ORDER BY MVIEW_NAME",
                null,
                resolvedOwner,
                requestId,
                timeoutSecs,
                objects,
                byUpperName
            );
        } else {
            String sql = "SELECT OWNER, TABLE_NAME, 'TABLE' AS OBJECT_TYPE FROM ALL_TABLES WHERE OWNER = ? "
                + "UNION ALL "
                + "SELECT OWNER, VIEW_NAME, 'VIEW' AS OBJECT_TYPE FROM ALL_VIEWS WHERE OWNER = ? "
                + "ORDER BY 3, 2";
            if (!runOracleObjectListQuery(
                holder,
                sql,
                resolvedOwner,
                resolvedOwner,
                requestId,
                timeoutSecs,
                objects,
                byUpperName
            )) {
                return null;
            }
            String upperOwner = resolvedOwner.toUpperCase(Locale.ROOT);
            if (objects.isEmpty() && !upperOwner.equals(resolvedOwner)) {
                resolvedOwner = upperOwner;
                runOracleObjectListQuery(
                    holder,
                    sql,
                    resolvedOwner,
                    resolvedOwner,
                    requestId,
                    timeoutSecs,
                    objects,
                    byUpperName
                );
            }
            runOracleMviewListQuery(
                holder,
                "SELECT OWNER, MVIEW_NAME FROM ALL_MVIEWS WHERE OWNER = ? ORDER BY MVIEW_NAME",
                resolvedOwner,
                resolvedOwner,
                requestId,
                timeoutSecs,
                objects,
                byUpperName
            );
        }

        if (includeRemarks && !objects.isEmpty()) {
            Map<String, String> tabComments = fetchOracleTableComments(holder.conn, resolvedOwner, isSelfOwner);
            if (!tabComments.isEmpty()) {
                for (Map<String, Object> obj : objects) {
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
        return objects;
    }

    private boolean runOracleObjectListQuery(
        SessionHolder holder,
        String sql,
        String ownerBind,
        String fallbackOwner,
        String requestId,
        int timeoutSecs,
        List<Map<String, Object>> objects,
        Map<String, Map<String, Object>> byUpperName
    ) {
        PreparedStatement ps = null;
        try {
            ps = holder.conn.prepareStatement(sql);
            if (ps == null) {
                return false;
            }
            setQueryTimeoutQuietly(ps, timeoutSecs);
            setFetchSizeQuietly(ps, 1000);
            if (ownerBind != null) {
                ps.setString(1, ownerBind);
                ps.setString(2, ownerBind);
            }
            holder.activeStatements.put(requestId, ps);
            try (ResultSet rs = ps.executeQuery()) {
                if (rs == null) {
                    return false;
                }
                while (rs.next()) {
                    String schemaName;
                    String name;
                    String objType;
                    if (ownerBind != null) {
                        schemaName = blankToNull(rs.getString(1));
                        name = blankToNull(rs.getString(2));
                        objType = strOrDefault(rs.getString(3), "TABLE");
                    } else {
                        schemaName = fallbackOwner;
                        name = blankToNull(rs.getString(1));
                        objType = strOrDefault(rs.getString(2), "TABLE");
                    }
                    if (name == null) {
                        continue;
                    }
                    Map<String, Object> obj = new LinkedHashMap<>();
                    obj.put("schemaName", schemaName != null ? schemaName : fallbackOwner);
                    obj.put("name", name);
                    obj.put("objectType", objType);
                    obj.put("remarks", null);
                    objects.add(obj);
                    byUpperName.put(name.toUpperCase(Locale.ROOT), obj);
                }
            }
            return true;
        } catch (Throwable ignored) {
            return false;
        } finally {
            holder.activeStatements.remove(requestId);
            if (ps != null) {
                try {
                    ps.close();
                } catch (Throwable ignored) {
                }
            }
        }
    }

    private void runOracleMviewListQuery(
        SessionHolder holder,
        String sql,
        String ownerBind,
        String fallbackOwner,
        String requestId,
        int timeoutSecs,
        List<Map<String, Object>> objects,
        Map<String, Map<String, Object>> byUpperName
    ) {
        PreparedStatement ps = null;
        try {
            ps = holder.conn.prepareStatement(sql);
            if (ps == null) {
                return;
            }
            setQueryTimeoutQuietly(ps, timeoutSecs);
            setFetchSizeQuietly(ps, 1000);
            if (ownerBind != null) {
                ps.setString(1, ownerBind);
            }
            holder.activeStatements.put(requestId, ps);
            try (ResultSet rs = ps.executeQuery()) {
                if (rs == null) {
                    return;
                }
                while (rs.next()) {
                    String schemaName = ownerBind != null ? blankToNull(rs.getString(1)) : fallbackOwner;
                    String mvName = ownerBind != null ? blankToNull(rs.getString(2)) : blankToNull(rs.getString(1));
                    if (mvName == null) {
                        continue;
                    }
                    Map<String, Object> existing = byUpperName.get(mvName.toUpperCase(Locale.ROOT));
                    if (existing != null && "TABLE".equals(existing.get("objectType"))) {
                        // Materialized views also have a container table in ALL_TABLES/USER_TABLES;
                        // surface it cleanly as MATERIALIZED_VIEW instead of duplicating it.
                        existing.put("objectType", "MATERIALIZED_VIEW");
                    } else if (existing == null) {
                        Map<String, Object> obj = new LinkedHashMap<>();
                        obj.put("schemaName", schemaName != null ? schemaName : fallbackOwner);
                        obj.put("name", mvName);
                        obj.put("objectType", "MATERIALIZED_VIEW");
                        obj.put("remarks", null);
                        objects.add(obj);
                        byUpperName.put(mvName.toUpperCase(Locale.ROOT), obj);
                    }
                }
            }
        } catch (Throwable ignored) {
            // Optional dictionary view (e.g. older versions or missing privileges)
        } finally {
            holder.activeStatements.remove(requestId);
            if (ps != null) {
                try {
                    ps.close();
                } catch (Throwable ignored) {
                }
            }
        }
    }

    private static String querySingleStringPreparedQuietly(Connection conn, String sql) {
        try (PreparedStatement ps = conn.prepareStatement(sql)) {
            if (ps == null) {
                return null;
            }
            try (ResultSet rs = ps.executeQuery()) {
                if (rs != null && rs.next()) {
                    return blankToNull(rs.getString(1));
                }
            }
        } catch (Throwable ignored) {
        }
        return null;
    }

    private static void setFetchSizeQuietly(Statement stmt, int fetchSize) {
        try {
            stmt.setFetchSize(fetchSize);
        } catch (Throwable ignored) {
        }
    }

    private static void setQueryTimeoutQuietly(Statement stmt, int timeoutSecs) {
        try {
            stmt.setQueryTimeout(Math.max(1, timeoutSecs));
        } catch (Throwable ignored) {
        }
    }

    private Map<String, Object> inspectColumns(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String ns = blankToNull(str(params.get("namespace")));
        String table = strOrDefault(params.get("table"), "");
        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            try {
                DatabaseMetaData md = holder.conn.getMetaData();
                String catalog = isCatalogNamespace(holder.dbType) ? ns : null;
                String schema = isCatalogNamespace(holder.dbType) ? null : resolveSchemaPattern(holder.conn, holder.dbType, ns);
                String schemaPattern = escapeMetadataPattern(md, schema);
                String resolvedTable = resolveTableName(holder.conn, md, holder.dbType, catalog, schema, table);

                Set<String> pkCols = new HashSet<>();
                try (ResultSet rs = md.getPrimaryKeys(catalog, schema, resolvedTable)) {
                    while (rs != null && rs.next()) {
                        // JDBC getPrimaryKeys column 4: COLUMN_NAME
                        String col = rs.getString("COLUMN_NAME");
                        if (col != null) {
                            pkCols.add(col);
                        }
                    }
                } catch (SQLFeatureNotSupportedException | UnsupportedOperationException | AbstractMethodError ignored) {
                } catch (SQLException e) {
                    if (!isMetadataUnsupportedSqlException(e)) {
                        logMetadataWarning("getPrimaryKeys", e);
                        throw mapSqlException(e, locale);
                    }
                }

                List<Map<String, Object>> columns = new ArrayList<>();
                boolean missingAnyRemarks = false;
                try (ResultSet rs = md.getColumns(catalog, schemaPattern, escapeMetadataPattern(md, resolvedTable), "%")) {
                    while (rs != null && rs.next()) {
                        // Strict ascending JDBC getColumns column order (avoids Oracle ORA-17027 when
                        // reading COLUMN_DEF (13, LONG) before REMARKS (12)):
                        // 4: COLUMN_NAME, 6: TYPE_NAME, 7: COLUMN_SIZE, 9: DECIMAL_DIGITS,
                        // 11: NULLABLE, 12: REMARKS, 13: COLUMN_DEF, 23: IS_AUTOINCREMENT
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
                        String remarks = blankToNull(rs.getString("REMARKS"));
                        String defVal = rs.getString("COLUMN_DEF");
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
            } catch (SQLException e) {
                throw mapSqlException(e, locale);
            }
        }
    }

    private Map<String, Object> inspectIndexes(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String ns = blankToNull(str(params.get("namespace")));
        String table = strOrDefault(params.get("table"), "");
        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            try {
                DatabaseMetaData md = holder.conn.getMetaData();
                String catalog = isCatalogNamespace(holder.dbType) ? ns : null;
                String schema = isCatalogNamespace(holder.dbType) ? null : resolveSchemaPattern(holder.conn, holder.dbType, ns);
                String resolvedTable = resolveTableName(holder.conn, md, holder.dbType, catalog, schema, table);

                Set<String> pkNames = new HashSet<>();
                try (ResultSet rs = md.getPrimaryKeys(catalog, schema, resolvedTable)) {
                    while (rs != null && rs.next()) {
                        // JDBC getPrimaryKeys column 6: PK_NAME
                        String pkName = rs.getString("PK_NAME");
                        if (pkName != null) {
                            pkNames.add(pkName);
                        }
                    }
                } catch (SQLFeatureNotSupportedException | UnsupportedOperationException | AbstractMethodError ignored) {
                } catch (SQLException e) {
                    if (!isMetadataUnsupportedSqlException(e)) {
                        logMetadataWarning("getPrimaryKeys", e);
                        throw mapSqlException(e, locale);
                    }
                }

                Map<String, IndexAccum> accum = new LinkedHashMap<>();
                try (ResultSet rs = md.getIndexInfo(catalog, schema, resolvedTable, false, true)) {
                    while (rs != null && rs.next()) {
                        // Strict ascending JDBC getIndexInfo column order (avoids Oracle ORA-17027):
                        // 4: NON_UNIQUE, 6: INDEX_NAME, 7: TYPE, 8: ORDINAL_POSITION, 9: COLUMN_NAME
                        boolean nonUnique = rs.getBoolean("NON_UNIQUE");
                        String idxName = rs.getString("INDEX_NAME");
                        short type = rs.getShort("TYPE");
                        short ordinal = safeMeta(() -> rs.getShort("ORDINAL_POSITION"), (short) 0);
                        String colName = rs.getString("COLUMN_NAME");
                        if (type == DatabaseMetaData.tableIndexStatistic || idxName == null || colName == null) {
                            continue;
                        }
                        boolean unique = !nonUnique;
                        String idxType = mapIndexType(type);
                        IndexAccum item = accum.computeIfAbsent(
                            idxName,
                            k -> new IndexAccum(
                                k,
                                unique,
                                idxType,
                                isPrimaryKeyBackingIndex(k, unique, pkNames)
                            )
                        );
                        item.orderedColumns.add(new OrderedColumn(ordinal, colName));
                    }
                } catch (SQLFeatureNotSupportedException | UnsupportedOperationException | AbstractMethodError ignored) {
                } catch (SQLException e) {
                    if (!isMetadataUnsupportedSqlException(e)) {
                        logMetadataWarning("getIndexInfo", e);
                        throw mapSqlException(e, locale);
                    }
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
            } catch (SQLException e) {
                throw mapSqlException(e, locale);
            }
        }
    }

    private Map<String, Object> inspectForeignKeys(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String ns = blankToNull(str(params.get("namespace")));
        String table = strOrDefault(params.get("table"), "");
        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            try {
                DatabaseMetaData md = holder.conn.getMetaData();
                String catalog = isCatalogNamespace(holder.dbType) ? ns : null;
                String schema = isCatalogNamespace(holder.dbType) ? null : resolveSchemaPattern(holder.conn, holder.dbType, ns);
                String resolvedTable = resolveTableName(holder.conn, md, holder.dbType, catalog, schema, table);

                List<OrderedFk> rawFks = new ArrayList<>();
                try (ResultSet rs = md.getImportedKeys(catalog, schema, resolvedTable)) {
                    while (rs != null && rs.next()) {
                        // Strict ascending JDBC getImportedKeys column order (avoids Oracle ORA-17027):
                        // 1: PKTABLE_CAT, 2: PKTABLE_SCHEM, 3: PKTABLE_NAME, 4: PKCOLUMN_NAME,
                        // 8: FKCOLUMN_NAME, 9: KEY_SEQ, 12: FK_NAME
                        String refSchema = isCatalogNamespace(holder.dbType)
                            ? blankToNull(rs.getString("PKTABLE_CAT"))
                            : blankToNull(rs.getString("PKTABLE_SCHEM"));
                        String refTable = rs.getString("PKTABLE_NAME");
                        String refColumn = rs.getString("PKCOLUMN_NAME");
                        String fkColumn = rs.getString("FKCOLUMN_NAME");
                        short keySeq = safeMeta(() -> rs.getShort("KEY_SEQ"), (short) 0);
                        String fkName = blankToNull(rs.getString("FK_NAME"));

                        Map<String, Object> fk = new LinkedHashMap<>();
                        fk.put("name", fkName);
                        fk.put("column", fkColumn);
                        fk.put("referencedSchema", refSchema);
                        fk.put("referencedTable", refTable);
                        fk.put("referencedColumn", refColumn);
                        rawFks.add(new OrderedFk(fkName == null ? "" : fkName, keySeq, fk));
                    }
                } catch (SQLFeatureNotSupportedException | UnsupportedOperationException | AbstractMethodError ignored) {
                } catch (SQLException e) {
                    if (!isMetadataUnsupportedSqlException(e)) {
                        logMetadataWarning("getImportedKeys", e);
                        throw mapSqlException(e, locale);
                    }
                }
                rawFks.sort(Comparator.comparing((OrderedFk f) -> f.name).thenComparingInt(f -> f.keySeq));
                List<Map<String, Object>> fks = new ArrayList<>(rawFks.size());
                for (OrderedFk item : rawFks) {
                    fks.add(item.payload);
                }
                return Map.of("foreignKeys", fks);
            } catch (SQLException e) {
                throw mapSqlException(e, locale);
            }
        }
    }

    private Map<String, Object> inspectDdl(Map<String, Object> params, I18n.Locale locale) throws Exception {
        SessionHolder holder = requireSession(params, locale);
        String ns = blankToNull(str(params.get("namespace")));
        String objectName = strOrDefault(params.get("objectName"), "");
        String objectType = blankToNull(str(params.get("objectType")));
        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            String nativeDdl;
            try {
                nativeDdl = tryFetchNativeDdl(holder, ns, objectName, objectType, locale);
            } catch (SQLException e) {
                throw mapSqlException(e, locale);
            }
            if (nativeDdl != null && !nativeDdl.isBlank()) {
                Map<String, Object> out = new LinkedHashMap<>();
                out.put("ddl", nativeDdl);
                return out;
            }
            String normalizedType = objectType == null ? "TABLE" : objectType.trim().toUpperCase(Locale.ROOT);
            if ("VIEW".equals(normalizedType) || "MATERIALIZED_VIEW".equals(normalizedType)) {
                String viewDdl = tryFetchViewDdl(holder, ns, objectName);
                Map<String, Object> out = new LinkedHashMap<>();
                out.put("ddl", viewDdl);
                return out;
            }
            // Only synthesize CREATE TABLE DDL for tables; never fabricate CREATE TABLE for views/routines/sequences.
            if (!"TABLE".equals(normalizedType) && !"BASE TABLE".equals(normalizedType)) {
                Map<String, Object> out = new LinkedHashMap<>();
                out.put("ddl", null);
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

            // Append standalone non-PK indexes so logical backups & DDL inspection retain unique/secondary indexes.
            // Real SQL/permission errors from getIndexInfo/getPrimaryKeys propagate out of inspectIndexes, while
            // drivers genuinely lacking metadata support still return an empty list inside inspectIndexes.
            Map<String, Object> idxRes = inspectIndexes(Map.of(
                "sessionId", holder.sessionId,
                "namespace", ns == null ? "" : ns,
                "table", objectName
            ), locale);
            @SuppressWarnings("unchecked")
            List<Map<String, Object>> indexes = (List<Map<String, Object>>) idxRes.get("indexes");
            if (indexes != null) {
                for (Map<String, Object> idx : indexes) {
                    if (Boolean.TRUE.equals(idx.get("primaryKeyBacking"))) {
                        continue;
                    }
                    String idxName = blankToNull(str(idx.get("name")));
                    @SuppressWarnings("unchecked")
                    List<String> idxCols = (List<String>) idx.get("columns");
                    if (idxName == null || idxCols == null || idxCols.isEmpty()) {
                        continue;
                    }
                    boolean unique = Boolean.TRUE.equals(idx.get("unique"));
                    List<String> quotedCols = new ArrayList<>(idxCols.size());
                    for (String col : idxCols) {
                        quotedCols.add("\"" + col.replace("\"", "\"\"") + "\"");
                    }
                    ddl.append('\n')
                        .append(unique ? "CREATE UNIQUE INDEX " : "CREATE INDEX ")
                        .append('"').append(idxName.replace("\"", "\"\"")).append('"')
                        .append(" ON ");
                    if (ns != null && !ns.isBlank()) {
                        ddl.append('"').append(ns.replace("\"", "\"\"")).append("\".");
                    }
                    ddl.append('"').append(objectName.replace("\"", "\"\"")).append("\" (")
                        .append(String.join(", ", quotedCols))
                        .append(");");
                }
            }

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

        String qualified = formatQualifiedRoutineName(schemaName, routineName, locale);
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
        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            CallableStatement cs = null;
            try {
                if (isOracleOrDameng(holder.dbType)) {
                    enableDbmsOutputQuietly(holder.conn);
                }
                clearWarningsQuietly(holder.conn);

                cs = holder.conn.prepareCall(callSql);
                cs.setQueryTimeout(timeoutSecs);
                if (maxRows > 0) {
                    cs.setMaxRows(safeMaxRowsLimit(maxRows));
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
                        case "IN" -> bindCallableInput(cs, sqlIdx, spec.value, resolveJdbcType(spec.sqlType, spec.jdbcType), locale);
                        case "OUT" -> registerOutParameterSafe(cs, sqlIdx, holder.dbType, spec.sqlType, spec.jdbcType);
                        case "INOUT" -> {
                            bindCallableInput(cs, sqlIdx, spec.value, resolveJdbcType(spec.sqlType, spec.jdbcType), locale);
                            registerOutParameterSafe(cs, sqlIdx, holder.dbType, spec.sqlType, spec.jdbcType);
                        }
                        default -> bindCallableInput(cs, sqlIdx, spec.value, resolveJdbcType(spec.sqlType, spec.jdbcType), locale);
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
                            returnValue = decodeStandaloneValue(rawRet, locale);
                        }
                    } catch (SQLException retErr) {
                        if (retErr instanceof LobValidationException) {
                            throw retErr;
                        }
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
                        decodedOut = decodeStandaloneValue(rawOut, locale);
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

        try (SessionHolder.LockGuard sessionLock = holder.acquireLock()) {
            holder.ensureOpen(locale);
            try {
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
            } catch (SQLException e) {
                throw mapSqlException(e, locale);
            }
        }
    }

    private List<Map<String, Object>> queryProcedureColumnsWithCaseFallback(
        DatabaseMetaData md,
        String catalog,
        String schema,
        String routineName,
        String specificName
    ) throws SQLException {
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
    ) throws SQLException {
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
    ) throws SQLException {
        List<Map<String, Object>> out = new ArrayList<>();
        String escapedSchema = escapeMetadataPattern(md, schema);
        String escapedName = escapeMetadataPattern(md, namePattern);
        try (ResultSet rs = md.getProcedureColumns(catalog, escapedSchema, escapedName, "%")) {
            while (rs != null && rs.next()) {
                // Strict ascending JDBC getProcedureColumns order:
                // 4: COLUMN_NAME, 5: COLUMN_TYPE, 6: DATA_TYPE, 7: TYPE_NAME, 8: PRECISION,
                // 10: SCALE, 12: NULLABLE, 13: REMARKS, 18: ORDINAL_POSITION, 20: SPECIFIC_NAME
                String colName = blankToNull(safeMeta(() -> rs.getString("COLUMN_NAME"), null));
                short colType = safeMeta(() -> rs.getShort("COLUMN_TYPE"), (short) DatabaseMetaData.procedureColumnUnknown);
                int dataType = safeMeta(() -> rs.getInt("DATA_TYPE"), Types.OTHER);
                String typeName = strOrDefault(safeMeta(() -> rs.getString("TYPE_NAME"), null), jdbcTypeToName(dataType));
                Integer precision = getNullableInt(rs, "PRECISION");
                Integer scale = getNullableInt(rs, "SCALE");
                short nullableFlag = safeMeta(() -> rs.getShort("NULLABLE"), (short) DatabaseMetaData.procedureNullableUnknown);
                String remarks = blankToNull(safeMeta(() -> rs.getString("REMARKS"), null));
                int ordinal = safeMeta(() -> rs.getInt("ORDINAL_POSITION"), out.size() + 1);
                String specName = blankToNull(safeMeta(() -> rs.getString("SPECIFIC_NAME"), null));

                if (specificNameFilter != null && (specName == null || !specificNameFilter.equalsIgnoreCase(specName))) {
                    continue;
                }
                String mode = mapProcedureColumnMode(colType);
                if (colName == null) {
                    colName = "RETURN".equals(mode) ? "returnValue" : "param";
                }
                boolean nullable = nullableFlag != DatabaseMetaData.procedureNoNulls;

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
        } catch (SQLFeatureNotSupportedException | UnsupportedOperationException | AbstractMethodError ignored) {
        } catch (SQLException e) {
            if (!isMetadataUnsupportedSqlException(e)) {
                logMetadataWarning("getProcedureColumns", e);
                throw e;
            }
        }
        return out;
    }

    private List<Map<String, Object>> queryFunctionColumns(
        DatabaseMetaData md,
        String catalog,
        String schema,
        String namePattern,
        String specificNameFilter
    ) throws SQLException {
        List<Map<String, Object>> out = new ArrayList<>();
        String escapedSchema = escapeMetadataPattern(md, schema);
        String escapedName = escapeMetadataPattern(md, namePattern);
        try (ResultSet rs = md.getFunctionColumns(catalog, escapedSchema, escapedName, "%")) {
            while (rs != null && rs.next()) {
                // Strict ascending JDBC getFunctionColumns order:
                // 4: COLUMN_NAME, 5: COLUMN_TYPE, 6: DATA_TYPE, 7: TYPE_NAME, 8: PRECISION,
                // 10: SCALE, 12: NULLABLE, 13: REMARKS, 15: ORDINAL_POSITION, 17: SPECIFIC_NAME
                String colName = blankToNull(safeMeta(() -> rs.getString("COLUMN_NAME"), null));
                short colType = safeMeta(() -> rs.getShort("COLUMN_TYPE"), (short) DatabaseMetaData.functionColumnUnknown);
                int dataType = safeMeta(() -> rs.getInt("DATA_TYPE"), Types.OTHER);
                String typeName = strOrDefault(safeMeta(() -> rs.getString("TYPE_NAME"), null), jdbcTypeToName(dataType));
                Integer precision = getNullableInt(rs, "PRECISION");
                Integer scale = getNullableInt(rs, "SCALE");
                short nullableFlag = safeMeta(() -> rs.getShort("NULLABLE"), (short) DatabaseMetaData.functionNullableUnknown);
                String remarks = blankToNull(safeMeta(() -> rs.getString("REMARKS"), null));
                int ordinal = safeMeta(() -> rs.getInt("ORDINAL_POSITION"), out.size() + 1);
                String specName = blankToNull(safeMeta(() -> rs.getString("SPECIFIC_NAME"), null));

                if (specificNameFilter != null && (specName == null || !specificNameFilter.equalsIgnoreCase(specName))) {
                    continue;
                }
                String mode = mapFunctionColumnMode(colType);
                if (colName == null) {
                    colName = "RETURN".equals(mode) ? "returnValue" : "param";
                }
                boolean nullable = nullableFlag != DatabaseMetaData.functionNoNulls;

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
        } catch (SQLFeatureNotSupportedException | UnsupportedOperationException | AbstractMethodError ignored) {
        } catch (SQLException e) {
            if (!isMetadataUnsupportedSqlException(e)) {
                logMetadataWarning("getFunctionColumns", e);
                throw e;
            }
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
        List<Integer> binaryCells = null;
        boolean[] cellIsBinary = new boolean[1];
        boolean hasMore = false;
        int rowIndex = 0;
        while (rs.next()) {
            if (maxRows > 0 && rows.size() >= maxRows) {
                hasMore = true;
                break;
            }
            List<Object> row = new ArrayList<>(colCount);
            for (int i = 1; i <= colCount; i++) {
                cellIsBinary[0] = false;
                row.add(decodeCell(rs, rmd, i, locale, cellIsBinary));
                if (cellIsBinary[0]) {
                    if (binaryCells == null) {
                        binaryCells = new ArrayList<>();
                    }
                    binaryCells.add(Math.toIntExact((long) rowIndex * colCount + (i - 1)));
                }
            }
            rows.add(row);
            rowIndex++;
        }
        return new ResultSetPayload(
            name,
            columns,
            rows,
            binaryCells,
            0L,
            hasMore,
            collectWarnings(safeMeta(rs::getWarnings, null))
        );
    }

    private String tryFetchNativeDdl(
        SessionHolder holder,
        String ns,
        String objectName,
        String objectType,
        I18n.Locale locale
    ) throws SQLException {
        if (objectName.isBlank()) {
            return null;
        }
        String db = holder.dbType.toLowerCase(Locale.ROOT);
        String resolvedType = normalizeDdlObjectType(objectType);
        if ("oracle".equals(db) || "oceanbase-oracle".equals(db) || "dm".equals(db)) {
            String owner = ns != null ? ns : detectCurrentNamespace(holder.conn, holder.dbType);
            // Try exact casing first (preserves quoted mixed/lower-case identifiers), then uppercase fallback.
            String resolvedName = objectName;
            String resolvedOwner = owner;
            String nativeDdl = queryDbmsMetadataDdl(holder.conn, resolvedType, objectName, owner, locale, false);
            if (nativeDdl == null || nativeDdl.isBlank()) {
                String upperName = objectName.toUpperCase(Locale.ROOT);
                String upperOwner = owner != null ? owner.toUpperCase(Locale.ROOT) : null;
                if (!upperName.equals(objectName) || (owner != null && !owner.equals(upperOwner))) {
                    nativeDdl = queryDbmsMetadataDdl(holder.conn, resolvedType, upperName, upperOwner, locale, false);
                    resolvedName = upperName;
                    resolvedOwner = upperOwner;
                }
            }
            if (nativeDdl != null && !nativeDdl.isBlank()) {
                if ("TABLE".equals(resolvedType)) {
                    List<String> indexDdls = queryOracleStandaloneIndexDdls(
                        holder.conn,
                        resolvedOwner,
                        resolvedName,
                        locale
                    );
                    if (!indexDdls.isEmpty()) {
                        StringBuilder combined = new StringBuilder(stripTrailingSemicolon(nativeDdl.trim()));
                        combined.append(';');
                        for (String idxDdl : indexDdls) {
                            String cleaned = stripTrailingSemicolon(idxDdl.trim());
                            if (!cleaned.isEmpty()) {
                                combined.append('\n').append(cleaned).append(';');
                            }
                        }
                        return combined.toString();
                    }
                }
                return nativeDdl;
            }
        }
        return null;
    }

    private static String stripTrailingSemicolon(String sql) {
        int end = sql.length();
        while (end > 0 && (sql.charAt(end - 1) == ';' || Character.isWhitespace(sql.charAt(end - 1)))) {
            end--;
        }
        return sql.substring(0, end);
    }

    private static List<String> queryOracleStandaloneIndexDdls(
        Connection conn,
        String owner,
        String tableName,
        I18n.Locale locale
    ) throws SQLException {
        List<String[]> idxRefs = new ArrayList<>();
        String sql = owner != null
            ? "SELECT i.OWNER, i.INDEX_NAME FROM ALL_INDEXES i "
                + "WHERE i.TABLE_OWNER = ? AND i.TABLE_NAME = ? "
                + "AND i.GENERATED = 'N' "
                + "AND UPPER(NVL(i.INDEX_TYPE, '')) NOT LIKE 'LOB%' "
                + "AND NOT EXISTS ("
                + "  SELECT 1 FROM ALL_CONSTRAINTS c "
                + "  WHERE c.OWNER = i.TABLE_OWNER AND c.TABLE_NAME = i.TABLE_NAME "
                + "  AND c.INDEX_NAME = i.INDEX_NAME"
                + ") ORDER BY i.INDEX_NAME"
            : "SELECT USER AS OWNER, i.INDEX_NAME FROM USER_INDEXES i "
                + "WHERE i.TABLE_NAME = ? "
                + "AND i.GENERATED = 'N' "
                + "AND UPPER(NVL(i.INDEX_TYPE, '')) NOT LIKE 'LOB%' "
                + "AND NOT EXISTS ("
                + "  SELECT 1 FROM USER_CONSTRAINTS c "
                + "  WHERE c.TABLE_NAME = i.TABLE_NAME AND c.INDEX_NAME = i.INDEX_NAME"
                + ") ORDER BY i.INDEX_NAME";
        try (PreparedStatement ps = conn.prepareStatement(sql)) {
            if (owner != null) {
                ps.setString(1, owner);
                ps.setString(2, tableName);
            } else {
                ps.setString(1, tableName);
            }
            try (ResultSet rs = ps.executeQuery()) {
                while (rs.next()) {
                    String idxOwner = blankToNull(rs.getString(1));
                    String idxName = blankToNull(rs.getString(2));
                    if (idxName != null) {
                        idxRefs.add(new String[] {idxOwner != null ? idxOwner : owner, idxName});
                    }
                }
            }
        } catch (SQLException e) {
            logMetadataWarning(owner != null ? "ALL_INDEXES" : "USER_INDEXES", e);
            throw e;
        }
        List<String> ddls = new ArrayList<>(idxRefs.size());
        for (String[] ref : idxRefs) {
            String idxOwner = ref[0];
            String idxName = ref[1];
            String idxDisplayName = idxOwner != null ? idxOwner + "." + idxName : idxName;
            String idxDdl;
            try {
                idxDdl = queryDbmsMetadataDdl(conn, "INDEX", idxName, idxOwner, locale, true);
            } catch (SQLException e) {
                logMetadataWarning("DBMS_METADATA.GET_DDL(INDEX " + idxDisplayName + ")", e);
                throw new SQLException(
                    I18n.indexDdlFetchFailed(locale, idxDisplayName, cleanSqlError(e)),
                    e.getSQLState(),
                    e.getErrorCode(),
                    e
                );
            }
            if (idxDdl == null || idxDdl.isBlank()) {
                throw new SQLException(I18n.indexDdlEmpty(locale, idxDisplayName));
            }
            ddls.add(idxDdl.trim());
        }
        return ddls;
    }

    private static String queryDbmsMetadataDdl(
        Connection conn,
        String objType,
        String objName,
        String owner,
        I18n.Locale locale,
        boolean propagateErrors
    ) throws SQLException {
        try (PreparedStatement ps = conn.prepareStatement("SELECT DBMS_METADATA.GET_DDL(?, ?, ?) FROM DUAL")) {
            ps.setString(1, objType);
            ps.setString(2, objName);
            if (owner == null) {
                ps.setNull(3, Types.VARCHAR);
            } else {
                ps.setString(3, owner);
            }
            try (ResultSet rs = ps.executeQuery()) {
                if (rs.next()) {
                    Object raw = rs.getObject(1);
                    if (raw == null) {
                        return null;
                    }
                    if (raw instanceof Clob clob) {
                        // Reuse readClobText (handles length <= 0, 16 MiB cap, and .free() in finally)
                        // and NEVER re-read column 1 via rs.getString(1) (avoids Oracle ORA-17027).
                        return readClobText(clob, locale);
                    }
                    return raw.toString();
                }
            }
        } catch (LobValidationException lobEx) {
            throw lobEx;
        } catch (SQLException sqlEx) {
            if (propagateErrors) {
                throw sqlEx;
            }
        } catch (Throwable err) {
            if (propagateErrors) {
                String msg = err.getMessage();
                throw new SQLException(
                    (msg != null && !msg.isBlank()) ? msg : err.getClass().getSimpleName(),
                    err
                );
            }
        }
        return null;
    }

    private static String tryFetchViewDdl(SessionHolder holder, String ns, String objectName) {
        if (objectName == null || objectName.isBlank()) {
            return null;
        }
        String schema = ns != null ? ns : detectCurrentNamespace(holder.conn, holder.dbType);
        String sql = schema != null
            ? "SELECT VIEW_DEFINITION FROM INFORMATION_SCHEMA.VIEWS WHERE UPPER(TABLE_SCHEMA) = UPPER(?) AND UPPER(TABLE_NAME) = UPPER(?)"
            : "SELECT VIEW_DEFINITION FROM INFORMATION_SCHEMA.VIEWS WHERE UPPER(TABLE_NAME) = UPPER(?)";
        try (PreparedStatement ps = holder.conn.prepareStatement(sql)) {
            if (schema != null) {
                ps.setString(1, schema);
                ps.setString(2, objectName);
            } else {
                ps.setString(1, objectName);
            }
            try (ResultSet rs = ps.executeQuery()) {
                if (rs.next()) {
                    String def = blankToNull(rs.getString(1));
                    if (def != null) {
                        String trimmed = def.trim();
                        if (trimmed.toUpperCase(Locale.ROOT).startsWith("CREATE ")) {
                            return trimmed;
                        }
                        StringBuilder sb = new StringBuilder("CREATE VIEW ");
                        if (schema != null && !schema.isBlank()) {
                            sb.append('"').append(schema.replace("\"", "\"\"")).append("\".");
                        }
                        sb.append('"').append(objectName.replace("\"", "\"\"")).append("\" AS\n").append(trimmed);
                        return sb.toString();
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return null;
    }

    private static Map<String, String> fetchOracleTableComments(Connection conn, String schema, boolean useUserView) {
        Map<String, String> comments = new HashMap<>();
        String owner = schema != null ? schema.toUpperCase(Locale.ROOT) : null;
        boolean queryUserView = useUserView || owner == null;
        String sql = queryUserView
            ? "SELECT TABLE_NAME, COMMENTS FROM USER_TAB_COMMENTS WHERE COMMENTS IS NOT NULL"
            : "SELECT TABLE_NAME, COMMENTS FROM ALL_TAB_COMMENTS WHERE OWNER = ? AND COMMENTS IS NOT NULL";
        try (PreparedStatement ps = conn.prepareStatement(sql)) {
            if (ps == null) {
                return comments;
            }
            setFetchSizeQuietly(ps, 1000);
            if (!queryUserView) {
                ps.setString(1, owner);
            }
            try (ResultSet rs = ps.executeQuery()) {
                while (rs != null && rs.next()) {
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

    private static void bindCallableInput(
        CallableStatement cs,
        int sqlIdx,
        Object value,
        int jdbcType,
        I18n.Locale locale
    ) throws SQLException, RpcException {
        if (value == null) {
            try {
                cs.setNull(sqlIdx, jdbcType == Types.OTHER ? Types.VARCHAR : jdbcType);
            } catch (SQLException ignored) {
                cs.setObject(sqlIdx, null);
            }
            return;
        }
        if (value instanceof Map<?, ?> map && map.containsKey("$zqlBytes")) {
            cs.setBytes(sqlIdx, decodeBytesParameter(map, sqlIdx, locale));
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

    static Object decodeStandaloneValue(Object obj, I18n.Locale locale) throws SQLException {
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
        if (obj instanceof BigInteger bi) {
            return bi.toString();
        }
        if (obj instanceof OffsetDateTime odt) {
            return odt.toString();
        }
        if (obj instanceof ZonedDateTime zdt) {
            return zdt.toOffsetDateTime().toString();
        }
        if (obj instanceof OffsetTime ot) {
            return ot.toString();
        }
        if (obj instanceof Timestamp ts) {
            return formatTimestamp(ts);
        }
        if (obj instanceof byte[] bytes) {
            if (bytes.length > MAX_LOB_SIZE) {
                throw new LobValidationException(I18n.blobTooLarge(locale));
            }
            return toHex(bytes);
        }
        if (obj instanceof Clob clob) {
            return readClobText(clob, locale);
        }
        if (obj instanceof Blob blob) {
            return readBlobHex(blob, locale);
        }
        if (obj instanceof SQLXML xml) {
            return readSqlXmlText(xml, locale);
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

    static boolean isPrimaryKeyBackingIndex(String indexName, boolean unique, Set<String> pkNames) {
        if (indexName == null) {
            return false;
        }
        if (pkNames != null && pkNames.contains(indexName)) {
            return true;
        }
        if (!unique) {
            return false;
        }
        String upper = indexName.toUpperCase(Locale.ROOT);
        return "PRIMARY".equals(upper) || upper.startsWith("PRIMARY_KEY_");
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

    static String formatQualifiedRoutineName(
        String schemaName,
        String routineName,
        I18n.Locale locale
    ) throws RpcException {
        if (routineName == null || routineName.isBlank()) {
            throw new RpcException(-32602, 400, I18n.routineNameEmpty(locale));
        }
        List<String> routineSegments = parseIdentifierSegments(routineName, 3, locale);
        List<String> allSegments = new ArrayList<>(3);
        if (schemaName != null && !schemaName.isBlank()) {
            List<String> schemaSegments = parseIdentifierSegments(schemaName, 1, locale);
            String schemaSeg = schemaSegments.get(0);
            if (routineSegments.size() >= 2 && routineSegments.get(0).equalsIgnoreCase(schemaSeg)) {
                allSegments.addAll(routineSegments);
            } else {
                allSegments.add(schemaSeg);
                allSegments.addAll(routineSegments);
            }
        } else {
            allSegments.addAll(routineSegments);
        }
        if (allSegments.isEmpty() || allSegments.size() > 3) {
            throw new RpcException(-32602, 400, I18n.invalidRoutineName(locale, "expected 1..3 identifier segments"));
        }
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < allSegments.size(); i++) {
            if (i > 0) {
                sb.append('.');
            }
            sb.append('"').append(allSegments.get(i).replace("\"", "\"\"")).append('"');
        }
        return sb.toString();
    }

    private static List<String> parseIdentifierSegments(
        String raw,
        int maxSegments,
        I18n.Locale locale
    ) throws RpcException {
        String trimmed = raw.trim();
        if (trimmed.isEmpty()) {
            throw new RpcException(-32602, 400, I18n.invalidRoutineName(locale, "empty identifier"));
        }
        for (int i = 0; i < trimmed.length(); i++) {
            char c = trimmed.charAt(i);
            if (c == '\0' || c == '\r' || c == '\n') {
                throw new RpcException(-32602, 400, I18n.invalidRoutineName(locale, "control characters are forbidden"));
            }
        }

        List<String> segments = new ArrayList<>();
        int idx = 0;
        int n = trimmed.length();
        while (idx < n) {
            while (idx < n && Character.isWhitespace(trimmed.charAt(idx))) {
                idx++;
            }
            if (idx >= n) {
                throw new RpcException(-32602, 400, I18n.invalidRoutineName(locale, "trailing separator"));
            }
            String seg;
            boolean quoted;
            if (trimmed.charAt(idx) == '"') {
                quoted = true;
                idx++;
                StringBuilder sb = new StringBuilder();
                boolean closed = false;
                while (idx < n) {
                    char c = trimmed.charAt(idx++);
                    if (c == '"') {
                        if (idx < n && trimmed.charAt(idx) == '"') {
                            sb.append('"');
                            idx++;
                        } else {
                            closed = true;
                            break;
                        }
                    } else {
                        sb.append(c);
                    }
                }
                if (!closed) {
                    throw new RpcException(-32602, 400, I18n.invalidRoutineName(locale, "unclosed double quote"));
                }
                seg = sb.toString();
                while (idx < n && Character.isWhitespace(trimmed.charAt(idx))) {
                    idx++;
                }
                if (idx < n) {
                    if (trimmed.charAt(idx) != '.') {
                        throw new RpcException(-32602, 400, I18n.invalidRoutineName(locale, "unexpected trailing token"));
                    }
                    idx++;
                    if (idx >= n) {
                        throw new RpcException(-32602, 400, I18n.invalidRoutineName(locale, "trailing dot"));
                    }
                }
            } else {
                quoted = false;
                int start = idx;
                while (idx < n && trimmed.charAt(idx) != '.') {
                    if (trimmed.charAt(idx) == '"') {
                        throw new RpcException(-32602, 400, I18n.invalidRoutineName(locale, "unpaired double quote"));
                    }
                    idx++;
                }
                seg = trimmed.substring(start, idx).trim();
                if (idx < n) {
                    // Consume '.'
                    idx++;
                    if (idx >= n) {
                        throw new RpcException(-32602, 400, I18n.invalidRoutineName(locale, "trailing dot"));
                    }
                }
            }

            if (seg.isEmpty()) {
                throw new RpcException(-32602, 400, I18n.invalidRoutineName(locale, "empty identifier segment"));
            }
            validateIdentifierSegment(seg, quoted, locale);
            segments.add(seg);
            if (segments.size() > maxSegments) {
                throw new RpcException(-32602, 400, I18n.invalidRoutineName(locale, "too many identifier segments"));
            }
        }
        return segments;
    }

    private static void validateIdentifierSegment(
        String seg,
        boolean quoted,
        I18n.Locale locale
    ) throws RpcException {
        if (seg.contains(";") || seg.contains("--") || seg.contains("/*") || seg.contains("*/")
            || seg.indexOf('{') >= 0 || seg.indexOf('}') >= 0) {
            throw new RpcException(-32602, 400, I18n.invalidRoutineName(locale, "forbidden SQL/escape delimiter"));
        }
        if (!quoted) {
            for (int i = 0; i < seg.length(); i++) {
                char c = seg.charAt(i);
                if (Character.isWhitespace(c) || c == '\'' || c == '(' || c == ')' || c == '?' || c == '=' || c == ',') {
                    throw new RpcException(-32602, 400, I18n.invalidRoutineName(locale, "illegal unquoted character '" + c + "'"));
                }
            }
        }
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

    static String formatTimestamp(Timestamp ts) {
        String s = ts.toString();
        if (s.endsWith(".0")) {
            return s.substring(0, s.length() - 2);
        }
        return s;
    }

    private static String readBlobHex(Blob blob, I18n.Locale locale) throws SQLException {
        try {
            long declaredLen = -1;
            try {
                declaredLen = blob.length();
            } catch (SQLException | UnsupportedOperationException | AbstractMethodError ignored) {
            }
            if (declaredLen > MAX_LOB_SIZE) {
                throw new LobValidationException(I18n.blobTooLarge(locale));
            }
            try (var input = blob.getBinaryStream()) {
                if (input == null) {
                    return null;
                }
                int initCap = declaredLen > 0 ? (int) Math.min(declaredLen, 65536L) : 1024;
                ByteArrayOutputStream out = new ByteArrayOutputStream(initCap);
                byte[] buffer = new byte[8192];
                int read;
                long total = 0;
                while ((read = input.read(buffer)) != -1) {
                    total += read;
                    if (total > MAX_LOB_SIZE) {
                        throw new LobValidationException(I18n.blobTooLarge(locale));
                    }
                    out.write(buffer, 0, read);
                }
                if (declaredLen >= 0 && total != declaredLen) {
                    throw new LobValidationException(I18n.blobLengthMismatch(locale));
                }
                return toHex(out.toByteArray());
            } catch (IOException ioEx) {
                throw new SQLException(I18n.lobReadFailed(locale), ioEx);
            }
        } finally {
            freeQuietly(blob);
        }
    }

    private static String readClobText(Clob clob, I18n.Locale locale) throws SQLException {
        try {
            long declaredLen = -1;
            try {
                declaredLen = clob.length();
            } catch (SQLException | UnsupportedOperationException | AbstractMethodError ignored) {
            }
            if (declaredLen > MAX_LOB_SIZE) {
                throw new LobValidationException(I18n.clobTooLarge(locale));
            }
            try (var reader = clob.getCharacterStream()) {
                if (reader == null) {
                    return null;
                }
                int initCap = declaredLen > 0 ? (int) Math.min(declaredLen, 65536L) : 1024;
                StringBuilder value = new StringBuilder(initCap);
                char[] buffer = new char[8192];
                int count;
                while ((count = reader.read(buffer)) != -1) {
                    if (value.length() + count > MAX_LOB_SIZE) {
                        throw new LobValidationException(I18n.clobTooLarge(locale));
                    }
                    value.append(buffer, 0, count);
                }
                if (declaredLen >= 0
                    && value.length() != declaredLen
                    && value.codePointCount(0, value.length()) != declaredLen) {
                    throw new LobValidationException(I18n.clobLengthMismatch(locale));
                }
                return value.toString();
            } catch (IOException ioEx) {
                throw new SQLException(I18n.lobReadFailed(locale), ioEx);
            }
        } finally {
            freeQuietly(clob);
        }
    }

    private static String readSqlXmlText(SQLXML xml, I18n.Locale locale) throws SQLException {
        try {
            String value = xml.getString();
            if (value != null && value.length() > MAX_LOB_SIZE) {
                throw new LobValidationException(I18n.clobTooLarge(locale));
            }
            return value;
        } finally {
            freeQuietly(xml);
        }
    }

    private static void freeQuietly(Blob blob) {
        if (blob != null) {
            try {
                blob.free();
            } catch (Throwable ignored) {
            }
        }
    }

    private static void freeQuietly(Clob clob) {
        if (clob != null) {
            try {
                clob.free();
            } catch (Throwable ignored) {
            }
        }
    }

    private static void freeQuietly(SQLXML xml) {
        if (xml != null) {
            try {
                xml.free();
            } catch (Throwable ignored) {
            }
        }
    }

    /**
     * Type-preserving cell value decoder with timezone retention, TEMP LOB release,
     * and structured error propagation.
     */
    private static Object decodeCell(
        ResultSet rs,
        ResultSetMetaData rmd,
        int idx,
        I18n.Locale locale,
        boolean[] cellIsBinary
    ) throws SQLException {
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
                case Types.TIME -> {
                    Time t = rs.getTime(idx);
                    return t == null ? null : t.toString();
                }
                case Types.TIME_WITH_TIMEZONE -> {
                    try {
                        OffsetTime ot = rs.getObject(idx, OffsetTime.class);
                        return ot == null ? null : ot.toString();
                    } catch (SQLException | UnsupportedOperationException | AbstractMethodError ignored) {
                        String raw = rs.getString(idx);
                        if (raw != null || rs.wasNull()) {
                            return raw;
                        }
                        Time t = rs.getTime(idx);
                        return t == null ? null : t.toString();
                    }
                }
                case Types.TIMESTAMP -> {
                    Timestamp ts = rs.getTimestamp(idx);
                    return ts == null ? null : formatTimestamp(ts);
                }
                case Types.TIMESTAMP_WITH_TIMEZONE -> {
                    try {
                        OffsetDateTime odt = rs.getObject(idx, OffsetDateTime.class);
                        return odt == null ? null : odt.toString();
                    } catch (SQLException | UnsupportedOperationException | AbstractMethodError ignored) {
                        try {
                            ZonedDateTime zdt = rs.getObject(idx, ZonedDateTime.class);
                            return zdt == null ? null : zdt.toOffsetDateTime().toString();
                        } catch (SQLException | UnsupportedOperationException | AbstractMethodError ignored2) {
                            String raw = rs.getString(idx);
                            if (raw != null || rs.wasNull()) {
                                return raw;
                            }
                            Timestamp ts = rs.getTimestamp(idx);
                            return ts == null ? null : formatTimestamp(ts);
                        }
                    }
                }
                case Types.BINARY, Types.VARBINARY, Types.LONGVARBINARY -> {
                    byte[] bytes = rs.getBytes(idx);
                    if (bytes == null) {
                        return null;
                    }
                    cellIsBinary[0] = true;
                    return toHex(bytes);
                }
                case Types.BLOB -> {
                    Blob blob = rs.getBlob(idx);
                    if (blob == null) {
                        return null;
                    }
                    String hex = readBlobHex(blob, locale);
                    if (hex != null) {
                        cellIsBinary[0] = true;
                    }
                    return hex;
                }
                case Types.CLOB, Types.NCLOB -> {
                    Clob clob = rs.getClob(idx);
                    return clob == null ? null : readClobText(clob, locale);
                }
                case Types.SQLXML -> {
                    SQLXML xml = rs.getSQLXML(idx);
                    return xml == null ? null : readSqlXmlText(xml, locale);
                }
                default -> {
                    Object obj = rs.getObject(idx);
                    if (obj == null) {
                        return null;
                    }
                    if (obj instanceof OffsetDateTime odt) {
                        return odt.toString();
                    }
                    if (obj instanceof ZonedDateTime zdt) {
                        return zdt.toOffsetDateTime().toString();
                    }
                    if (obj instanceof OffsetTime ot) {
                        return ot.toString();
                    }
                    if (obj instanceof Timestamp ts) {
                        return formatTimestamp(ts);
                    }
                    if (obj instanceof byte[] bytes) {
                        cellIsBinary[0] = true;
                        return toHex(bytes);
                    }
                    if (obj instanceof Clob clob) {
                        return readClobText(clob, locale);
                    }
                    if (obj instanceof Blob blob) {
                        String hex = readBlobHex(blob, locale);
                        if (hex != null) {
                            cellIsBinary[0] = true;
                        }
                        return hex;
                    }
                    if (obj instanceof SQLXML xml) {
                        return readSqlXmlText(xml, locale);
                    }
                    return obj.toString();
                }
            }
        } catch (LobValidationException lobEx) {
            cellIsBinary[0] = false;
            throw lobEx;
        } catch (Throwable fallbackErr) {
            cellIsBinary[0] = false;
            if (jdbcType == Types.BLOB || jdbcType == Types.CLOB || jdbcType == Types.NCLOB || jdbcType == Types.SQLXML) {
                throw new SQLException(I18n.lobReadFailed(locale), fallbackErr);
            }
            try {
                String text = rs.getString(idx);
                if (text != null) {
                    return text;
                }
                if (rs.wasNull()) {
                    return null;
                }
            } catch (Throwable ignored) {
            }
            throw new SQLException(
                I18n.cellReadFailed(locale, idx, fallbackErr.getClass().getSimpleName()),
                fallbackErr
            );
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

    private static byte[] decodeBytesParameter(Map<?, ?> map, int paramIdx, I18n.Locale locale) throws RpcException {
        Object raw = map.get("$zqlBytes");
        if (!(raw instanceof String encoded)) {
            throw new RpcException(
                -32602,
                400,
                I18n.invalidBinaryParameter(locale, paramIdx, "expected Base64 string")
            );
        }
        if (encoded.isEmpty()) {
            return new byte[0];
        }
        try {
            return Base64.getDecoder().decode(encoded);
        } catch (IllegalArgumentException ex) {
            String detail = ex.getMessage() != null && !ex.getMessage().isBlank()
                ? ex.getMessage()
                : "invalid Base64";
            throw new RpcException(-32602, 400, I18n.invalidBinaryParameter(locale, paramIdx, detail));
        }
    }

    private static void bindParameters(PreparedStatement ps, List<?> params, I18n.Locale locale)
        throws SQLException, RpcException {
        for (int i = 0; i < params.size(); i++) {
            Object v = params.get(i);
            int paramIdx = i + 1;
            if (v == null) {
                int sqlType = Types.VARCHAR;
                try {
                    int metaType = ps.getParameterMetaData().getParameterType(paramIdx);
                    if (metaType != Types.OTHER && metaType != Types.NULL) {
                        sqlType = metaType;
                    }
                } catch (Throwable ignored) {
                    // Drivers such as Oracle JDBC do not support ParameterMetaData.getParameterType.
                }
                try {
                    ps.setNull(paramIdx, sqlType);
                } catch (SQLException e) {
                    if (sqlType != Types.VARCHAR) {
                        ps.setNull(paramIdx, Types.VARCHAR);
                    } else {
                        throw e;
                    }
                }
            } else if (v instanceof Map<?, ?> map && map.containsKey("$zqlBytes")) {
                ps.setBytes(paramIdx, decodeBytesParameter(map, paramIdx, locale));
            } else if (v instanceof Boolean b) {
                ps.setBoolean(paramIdx, b);
            } else if (v instanceof Long l) {
                ps.setLong(paramIdx, l);
            } else if (v instanceof Integer n) {
                ps.setInt(paramIdx, n);
            } else if (v instanceof Double d) {
                ps.setDouble(paramIdx, d);
            } else if (v instanceof Float f) {
                ps.setFloat(paramIdx, f);
            } else if (v instanceof BigDecimal bd) {
                ps.setBigDecimal(paramIdx, bd);
            } else if (v instanceof BigInteger bi) {
                ps.setBigDecimal(paramIdx, new BigDecimal(bi));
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

    private static String querySingleStringQuietly(Connection conn, String sql) {
        try (Statement st = conn.createStatement(); ResultSet rs = st.executeQuery(sql)) {
            if (rs != null && rs.next()) {
                return blankToNull(rs.getString(1));
            }
        } catch (Throwable ignored) {
        }
        return null;
    }

    static String detectCurrentNamespace(Connection conn, String dbType) {
        if (isCatalogNamespace(dbType)) {
            return blankToNull(safeMeta(conn::getCatalog, null));
        }
        String schema = blankToNull(safeMeta(conn::getSchema, null));
        if (schema != null) {
            return schema;
        }
        if (isOracleOrDameng(dbType)) {
            String sqlSchema = querySingleStringQuietly(
                conn,
                "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM DUAL"
            );
            if (sqlSchema != null) {
                return sqlSchema;
            }
        } else if ("h2".equalsIgnoreCase(dbType)) {
            String sqlSchema = querySingleStringQuietly(conn, "SELECT SCHEMA()");
            if (sqlSchema != null) {
                return sqlSchema;
            }
        }
        return blankToNull(safeMeta(conn::getCatalog, null));
    }

    private static boolean namespaceMatches(String requested, String actual, boolean explicitlyQuoted) {
        if (actual == null) {
            return false;
        }
        return explicitlyQuoted ? requested.equals(actual) : requested.equalsIgnoreCase(actual);
    }

    private static void activateConnectionNamespace(
        Connection conn,
        String dbType,
        String namespace,
        I18n.Locale locale
    ) throws SQLException {
        String trimmed = namespace.trim();
        boolean explicitlyQuoted = trimmed.length() >= 2 && trimmed.startsWith("\"") && trimmed.endsWith("\"");
        String target = explicitlyQuoted
            ? trimmed.substring(1, trimmed.length() - 1).replace("\"\"", "\"")
            : trimmed;
        boolean uppercaseFoldDialect = isOracleOrDameng(dbType) || "h2".equalsIgnoreCase(dbType);
        boolean catalog = isCatalogNamespace(dbType);

        try {
            if (catalog) {
                conn.setCatalog(target);
            } else {
                // For Oracle/DM/H2, passing unquoted lowercase to setSchema may be treated literally by some drivers;
                // try driver setSchema first and verify via detectCurrentNamespace (supports OB-Oracle/ojdbc6 fallback).
                String candidate = (!explicitlyQuoted && uppercaseFoldDialect)
                    ? target.toUpperCase(Locale.ROOT)
                    : target;
                conn.setSchema(candidate);
            }
            String current = detectCurrentNamespace(conn, dbType);
            if (namespaceMatches(target, current, explicitlyQuoted)) {
                return;
            }
            // If uppercase candidate did not match, try exact casing via setSchema when unquoted lowercase schema exists.
            if (!catalog && !explicitlyQuoted && uppercaseFoldDialect && !target.equals(target.toUpperCase(Locale.ROOT))) {
                conn.setSchema(target);
                current = detectCurrentNamespace(conn, dbType);
                if (namespaceMatches(target, current, false)) {
                    return;
                }
            }
        } catch (SQLException | AbstractMethodError | UnsupportedOperationException ex) {
            if (!uppercaseFoldDialect) {
                throw new SQLException(I18n.namespaceSwitchFailed(locale), ex);
            }
        }

        if (!uppercaseFoldDialect) {
            throw new SQLException(I18n.driverDidNotSwitchNamespace(locale));
        }

        List<String> candidates = new ArrayList<>(2);
        if (explicitlyQuoted) {
            candidates.add(target);
        } else {
            String upper = target.toUpperCase(Locale.ROOT);
            candidates.add(upper);
            if (!upper.equals(target)) {
                candidates.add(target);
            }
        }

        SQLException lastError = null;
        for (String candidate : candidates) {
            String escaped = candidate.replace("\"", "\"\"");
            String sql = isOracleLike(dbType)
                ? "ALTER SESSION SET CURRENT_SCHEMA = \"" + escaped + "\""
                : "SET SCHEMA \"" + escaped + "\"";
            try (Statement st = conn.createStatement()) {
                st.execute(sql);
                return;
            } catch (SQLException ex) {
                lastError = ex;
            }
        }
        throw lastError != null ? lastError : new SQLException(I18n.driverDidNotSwitchNamespace(locale));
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

    private static String resolveTableName(
        Connection conn,
        DatabaseMetaData md,
        String dbType,
        String catalog,
        String schema,
        String table
    ) {
        if (table == null || table.isBlank()) {
            return table;
        }
        if (isOracleOrDameng(dbType)) {
            String resolved = resolveOracleTableNameFast(conn, schema, table);
            if (resolved != null) {
                return resolved;
            }
        }
        String schemaPattern = escapeMetadataPattern(md, schema);
        String[] types = new String[] {"TABLE", "VIEW", "MATERIALIZED VIEW", "BASE TABLE"};
        try (ResultSet rs = md.getTables(catalog, schemaPattern, escapeMetadataPattern(md, table), types)) {
            if (rs != null && rs.next()) {
                return rs.getString("TABLE_NAME");
            }
        } catch (Throwable ignored) {
        }
        // Fallback for case-folding dialects (Oracle / Dameng / H2 uppercase identifiers)
        String upper = table.toUpperCase(Locale.ROOT);
        if (!upper.equals(table)) {
            try (ResultSet rs = md.getTables(catalog, schemaPattern, escapeMetadataPattern(md, upper), types)) {
                if (rs != null && rs.next()) {
                    return rs.getString("TABLE_NAME");
                }
            } catch (Throwable ignored) {
            }
        }
        return table;
    }

    private static String resolveOracleTableNameFast(Connection conn, String schema, String table) {
        String sql = schema != null && !schema.isBlank()
            ? "SELECT OBJECT_NAME FROM ALL_OBJECTS WHERE OWNER = ? AND OBJECT_NAME = ? "
                + "AND OBJECT_TYPE IN ('TABLE', 'VIEW', 'MATERIALIZED VIEW')"
            : "SELECT OBJECT_NAME FROM USER_OBJECTS WHERE OBJECT_NAME = ? "
                + "AND OBJECT_TYPE IN ('TABLE', 'VIEW', 'MATERIALIZED VIEW')";
        String owner = schema != null ? schema.toUpperCase(Locale.ROOT) : null;
        String upper = table.toUpperCase(Locale.ROOT);
        String[] candidates = upper.equals(table) ? new String[] {table} : new String[] {table, upper};
        for (String candidate : candidates) {
            try (PreparedStatement ps = conn.prepareStatement(sql)) {
                if (ps == null) {
                    return null;
                }
                if (owner != null) {
                    ps.setString(1, owner);
                    ps.setString(2, candidate);
                } else {
                    ps.setString(1, candidate);
                }
                try (ResultSet rs = ps.executeQuery()) {
                    if (rs != null && rs.next()) {
                        String found = blankToNull(rs.getString(1));
                        if (found != null) {
                            return found;
                        }
                    }
                }
            } catch (Throwable ignored) {
                return null;
            }
        }
        return null;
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
        final List<Integer> binaryCells;
        final long affectedRows;
        final boolean hasMore;
        final List<String> warnings;

        ResultSetPayload(
            String name,
            List<Map<String, Object>> columns,
            List<List<Object>> rows,
            List<Integer> binaryCells,
            long affectedRows,
            boolean hasMore,
            List<String> warnings
        ) {
            this.name = name;
            this.columns = columns;
            this.rows = rows;
            this.binaryCells = binaryCells;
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
            if (binaryCells != null && !binaryCells.isEmpty()) {
                m.put("binaryCells", binaryCells);
            }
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

    private static boolean isMetadataUnsupportedSqlException(SQLException e) {
        String state = e.getSQLState();
        if (state != null && state.startsWith("0A")) {
            return true;
        }
        String msg = e.getMessage();
        if (msg == null) {
            return false;
        }
        String lower = msg.toLowerCase(Locale.ROOT);
        return lower.contains("not supported") || lower.contains("unimplemented");
    }

    private static void logMetadataWarning(String operation, Throwable err) {
        String msg = err.getMessage();
        System.err.println(
            "[zql-jdbc-agent] metadata " + operation + " failed: "
                + err.getClass().getSimpleName()
                + (msg != null && !msg.isBlank() ? ": " + msg : "")
        );
    }

    private static final class LobValidationException extends SQLException {
        LobValidationException(String reason) {
            super(reason);
        }
    }

    private static final class SessionHolder {
        private static final long CLOSE_LOCK_WAIT_MS = 2000L;

        final String sessionId;
        final String dbType;
        final Connection conn;
        final I18n.Locale locale;
        final ReentrantLock lock = new ReentrantLock();
        final ConcurrentHashMap<String, Statement> activeStatements = new ConcurrentHashMap<>();
        volatile boolean closed = false;

        final class LockGuard implements AutoCloseable {
            @Override
            public void close() {
                lock.unlock();
            }
        }

        LockGuard acquireLock() {
            lock.lock();
            return new LockGuard();
        }

        SessionHolder(String sessionId, String dbType, Connection conn, I18n.Locale locale) {
            this.sessionId = sessionId;
            this.dbType = dbType;
            this.conn = conn;
            this.locale = locale != null ? locale : I18n.Locale.EN;
        }

        void ensureOpen(I18n.Locale reqLocale) throws RpcException {
            if (closed) {
                throw new RpcException(-32002, 502, I18n.sessionNotFound(reqLocale, sessionId));
            }
        }

        void closeQuietly() {
            closed = true;
            // Cancel in-flight statements first without holding `lock` so blocked JDBC calls unblock cleanly.
            for (Statement st : activeStatements.values()) {
                try {
                    st.cancel();
                } catch (Throwable ignored) {
                }
            }
            boolean acquired = false;
            try {
                acquired = lock.tryLock(CLOSE_LOCK_WAIT_MS, TimeUnit.MILLISECONDS);
            } catch (InterruptedException ignored) {
                Thread.currentThread().interrupt();
            }
            if (acquired) {
                try {
                    closeStatementsAndConnection();
                } finally {
                    lock.unlock();
                }
            } else {
                // Avoid pinning a worker/control thread indefinitely when a JDBC driver ignores
                // Statement.cancel() during a hung socket read: abort and close asynchronously.
                Thread closer = new Thread(() -> {
                    try {
                        conn.abort(Runnable::run);
                    } catch (Throwable ignored) {
                    }
                    closeStatementsAndConnection();
                }, "zql-jdbc-abort-close");
                closer.setDaemon(true);
                closer.start();
            }
        }

        private void closeStatementsAndConnection() {
            for (Statement st : activeStatements.values()) {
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
