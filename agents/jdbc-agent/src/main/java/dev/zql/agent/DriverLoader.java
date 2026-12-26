package dev.zql.agent;

import java.io.Closeable;
import java.io.File;
import java.io.IOException;
import java.net.URL;
import java.net.URLClassLoader;
import java.nio.file.Files;
import java.nio.file.Path;
import java.sql.Connection;
import java.sql.Driver;
import java.sql.DriverManager;
import java.sql.SQLException;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Properties;
import java.util.ServiceLoader;
import java.util.Set;
import java.util.function.BooleanSupplier;
import java.util.stream.Stream;

/**
 * Dynamically scans vendor JDBC driver JARs and opens JDBC connections without relying on
 * DriverManager's caller classloader constraints.
 */
public final class DriverLoader implements Closeable {
    private static final List<String> KNOWN_DRIVER_CLASSES = List.of(
        "oracle.jdbc.OracleDriver",
        "com.oceanbase.jdbc.Driver",
        "dm.jdbc.driver.DmDriver",
        "org.h2.Driver",
        "com.microsoft.sqlserver.jdbc.SQLServerDriver",
        "net.sourceforge.jtds.jdbc.Driver",
        "org.postgresql.Driver",
        "com.mysql.cj.jdbc.Driver",
        "org.mariadb.jdbc.Driver",
        "com.clickhouse.jdbc.ClickHouseDriver",
        "org.sqlite.JDBC"
    );

    private final Path driversDir;
    private final List<Path> extraJars;
    private final List<Driver> loadedDrivers = new ArrayList<>();
    private final List<String> scannedJarNames = new ArrayList<>();
    private final List<URLClassLoader> retiredLoaders = new ArrayList<>();
    private URLClassLoader activeClassLoader;
    private BooleanSupplier activeSessionsChecker = () -> false;
    private int inFlightOpens = 0;
    private Set<String> loadedFingerprint = Collections.emptySet();

    public DriverLoader(Path driversDir, List<Path> extraJars) {
        this.driversDir = driversDir;
        this.extraJars = new ArrayList<>(extraJars);
        reloadIfNeeded(true);
    }

    synchronized void setActiveSessionsChecker(BooleanSupplier checker) {
        this.activeSessionsChecker = checker != null ? checker : () -> false;
    }

    private boolean isBusy() {
        return inFlightOpens > 0 || activeSessionsChecker.getAsBoolean();
    }

    synchronized AutoCloseable acquireOpenLease() {
        inFlightOpens++;
        java.util.concurrent.atomic.AtomicBoolean released = new java.util.concurrent.atomic.AtomicBoolean(false);
        return () -> {
            if (released.compareAndSet(false, true)) {
                releaseOpenLease();
            }
        };
    }

    private synchronized void releaseOpenLease() {
        inFlightOpens = Math.max(0, inFlightOpens - 1);
        reclaimRetiredLoadersIfIdle();
    }

    synchronized void reclaimRetiredLoadersIfIdle() {
        if (!isBusy()) {
            closeRetiredLoaders();
        }
    }

    private void closeRetiredLoaders() {
        for (URLClassLoader old : retiredLoaders) {
            closeQuietly(old);
        }
        retiredLoaders.clear();
    }

    private static void closeQuietly(URLClassLoader loader) {
        if (loader != null) {
            try {
                loader.close();
            } catch (IOException ignored) {
            }
        }
    }

    synchronized int getRetiredLoaderCountForTest() {
        return retiredLoaders.size();
    }

    @Override
    public synchronized void close() {
        loadedDrivers.clear();
        scannedJarNames.clear();
        loadedFingerprint = Collections.emptySet();
        closeRetiredLoaders();
        closeQuietly(activeClassLoader);
        activeClassLoader = null;
    }

    public synchronized void reloadIfNeeded(boolean force) {
        reclaimRetiredLoadersIfIdle();
        List<Path> jarPaths = discoverJars();
        Set<String> fingerprint = new LinkedHashSet<>();
        for (Path p : jarPaths) {
            try {
                fingerprint.add(
                    p.toAbsolutePath() + "@" + Files.getLastModifiedTime(p).toMillis() + ":" + Files.size(p)
                );
            } catch (Exception ignored) {
                fingerprint.add(p.toAbsolutePath().toString());
            }
        }
        if (!force && fingerprint.equals(loadedFingerprint)) {
            return;
        }

        if (activeClassLoader != null) {
            if (!isBusy()) {
                closeQuietly(activeClassLoader);
            } else {
                retiredLoaders.add(activeClassLoader);
            }
            activeClassLoader = null;
        }

        loadedDrivers.clear();
        scannedJarNames.clear();

        List<URL> urls = new ArrayList<>();
        for (Path p : jarPaths) {
            try {
                urls.add(p.toUri().toURL());
                scannedJarNames.add(p.getFileName().toString());
            } catch (Exception ignored) {
            }
        }

        ClassLoader parent = DriverLoader.class.getClassLoader();
        ClassLoader loader;
        if (urls.isEmpty()) {
            loader = parent;
        } else {
            URLClassLoader urlLoader = new URLClassLoader(urls.toArray(new URL[0]), parent);
            activeClassLoader = urlLoader;
            loader = urlLoader;
        }

        Set<String> seenClasses = new LinkedHashSet<>();
        // 1. Standard SPI discovery
        try {
            ServiceLoader<Driver> sl = ServiceLoader.load(Driver.class, loader);
            for (Driver d : sl) {
                if (seenClasses.add(d.getClass().getName())) {
                    loadedDrivers.add(d);
                }
            }
        } catch (Throwable ignored) {
        }

        // 2. Fallback to system/classpath DriverManager drivers
        try {
            for (Driver d : Collections.list(DriverManager.getDrivers())) {
                if (seenClasses.add(d.getClass().getName())) {
                    loadedDrivers.add(d);
                }
            }
        } catch (Throwable ignored) {
        }

        // 3. Explicit well-known vendor driver classes (covers older JARs without META-INF/services)
        for (String className : KNOWN_DRIVER_CLASSES) {
            if (seenClasses.contains(className)) {
                continue;
            }
            try {
                Class<?> cls = Class.forName(className, true, loader);
                if (Driver.class.isAssignableFrom(cls)) {
                    Driver d = (Driver) cls.getDeclaredConstructor().newInstance();
                    seenClasses.add(className);
                    loadedDrivers.add(d);
                }
            } catch (Throwable ignored) {
            }
        }

        loadedFingerprint = fingerprint;
    }

    synchronized List<String> getScannedJarNames() {
        return List.copyOf(scannedJarNames);
    }

    public Connection openConnection(
        String dbType,
        String jdbcUrl,
        String username,
        String password,
        int connectTimeoutSecs
    ) throws SQLException {
        return openConnection(dbType, jdbcUrl, username, password, connectTimeoutSecs, I18n.fromEnv());
    }

    public Connection openConnection(
        String dbType,
        String jdbcUrl,
        String username,
        String password,
        int connectTimeoutSecs,
        I18n.Locale locale
    ) throws SQLException {
        I18n.Locale effectiveLocale = locale != null ? locale : I18n.Locale.EN;
        Driver driver;
        String loaded;
        synchronized (this) {
            // Always check for newly added companion JARs (e.g. orai18n.jar added after ojdbc11.jar).
            reloadIfNeeded(false);
            driver = findAcceptingDriver(jdbcUrl);
            if (driver == null) {
                loaded = scannedJarNames.isEmpty()
                    ? I18n.noneLoaded(effectiveLocale)
                    : String.join(", ", scannedJarNames);
            } else {
                loaded = null;
                inFlightOpens++;
            }
        }
        if (driver == null) {
            String dirHint = driversDir != null
                ? driversDir.toAbsolutePath().toString()
                : I18n.unconfiguredDir(effectiveLocale);
            String label = I18n.friendlyDbLabel(dbType, effectiveLocale);
            String endpoint = extractEndpointSummary(jdbcUrl, effectiveLocale);
            throw new MissingDriverException(
                I18n.missingJdbcDriver(effectiveLocale, label, endpoint, dirHint, loaded)
            );
        }

        Properties props = new Properties();
        if (username != null && !username.isEmpty()) {
            props.setProperty("user", username);
        }
        if (password != null && !password.isEmpty()) {
            props.setProperty("password", password);
        }
        // Request column/table remarks reporting and per-connection login/connect timeouts via Properties
        // (avoids mutating global DriverManager.setLoginTimeout across concurrent session.open calls).
        int timeoutSecs = Math.max(1, connectTimeoutSecs);
        String timeoutSecsStr = String.valueOf(timeoutSecs);
        String timeoutMsStr = String.valueOf(timeoutSecs * 1000L);
        String normalizedDb = dbType != null ? dbType.toLowerCase(java.util.Locale.ROOT) : "";
        switch (normalizedDb) {
            case "oracle", "oceanbase-oracle" -> {
                props.setProperty("remarksReporting", "true");
                props.setProperty("oracle.net.CONNECT_TIMEOUT", timeoutMsStr);
                props.setProperty("connectTimeout", timeoutMsStr);
            }
            case "mysql", "mariadb", "oceanbase-mysql" -> {
                props.setProperty("remarks", "true");
                props.setProperty("useInformationSchema", "true");
                props.setProperty("connectTimeout", timeoutMsStr);
            }
            case "dm" -> {
                props.setProperty("remarksReporting", "true");
                props.setProperty("connectTimeout", timeoutMsStr);
                props.setProperty("loginTimeout", timeoutSecsStr);
            }
            case "postgresql" -> props.setProperty("connectTimeout", timeoutSecsStr);
            case "sqlserver" -> props.setProperty("loginTimeout", timeoutSecsStr);
            case "clickhouse" -> props.setProperty("connect_timeout", timeoutSecsStr);
            case "h2" -> props.setProperty("LOGIN_TIMEOUT", timeoutSecsStr);
            default -> props.setProperty("loginTimeout", timeoutSecsStr);
        }

        ClassLoader prevTccl = Thread.currentThread().getContextClassLoader();
        ClassLoader driverLoader = driver.getClass().getClassLoader();
        if (driverLoader != null) {
            Thread.currentThread().setContextClassLoader(driverLoader);
        }
        try {
            Connection conn = driver.connect(jdbcUrl, props);
            if (conn == null) {
                throw new SQLException(I18n.driverRejectedUrl(effectiveLocale, driver.getClass().getName()));
            }
            return conn;
        } finally {
            Thread.currentThread().setContextClassLoader(prevTccl);
            releaseOpenLease();
        }
    }

    private synchronized Driver findAcceptingDriver(String jdbcUrl) {
        for (Driver d : loadedDrivers) {
            try {
                if (d.acceptsURL(jdbcUrl)) {
                    return d;
                }
            } catch (Throwable ignored) {
            }
        }
        return null;
    }

    private List<Path> discoverJars() {
        List<Path> out = new ArrayList<>();
        if (driversDir != null && Files.isDirectory(driversDir)) {
            try (Stream<Path> stream = Files.list(driversDir)) {
                stream
                    .filter(Files::isRegularFile)
                    .filter(p -> p.getFileName().toString().toLowerCase().endsWith(".jar"))
                    .sorted()
                    .forEach(out::add);
            } catch (Exception ignored) {
            }
        }
        for (Path extra : extraJars) {
            if (extra != null && Files.isRegularFile(extra) && !out.contains(extra)) {
                out.add(extra);
            }
        }
        return out;
    }

    public static List<Path> splitJarPaths(String raw) {
        if (raw == null || raw.isBlank()) {
            return Collections.emptyList();
        }
        List<Path> paths = new ArrayList<>();
        for (String part : raw.split(java.util.regex.Pattern.quote(File.pathSeparator))) {
            String trimmed = part.trim();
            if (!trimmed.isEmpty()) {
                paths.add(Path.of(trimmed));
            }
        }
        return paths;
    }

    static String extractEndpointSummary(String jdbcUrl, I18n.Locale locale) {
        if (jdbcUrl == null || jdbcUrl.isBlank()) {
            return "";
        }
        String sanitized = jdbcUrl.trim();
        // Strip query parameters (?...) and semicolon-delimited connection properties (;password=...)
        int qIdx = sanitized.indexOf('?');
        int semiIdx = sanitized.indexOf(';');
        int cutIdx = -1;
        if (qIdx >= 0 && semiIdx >= 0) {
            cutIdx = Math.min(qIdx, semiIdx);
        } else if (qIdx >= 0) {
            cutIdx = qIdx;
        } else if (semiIdx >= 0) {
            cutIdx = semiIdx;
        }
        if (cutIdx >= 0) {
            sanitized = sanitized.substring(0, cutIdx);
        }

        String lower = sanitized.toLowerCase(java.util.Locale.ROOT);
        if (lower.startsWith("jdbc:oracle:thin:") || lower.startsWith("jdbc:oracle:oci:")) {
            // Redact TNS (PASSWORD=...) first so '@' inside TNS passwords never skews target lookup.
            sanitized = sanitized.replaceAll("(?i)\\(\\s*PASSWORD\\s*=[^)]*\\)", "(PASSWORD=***)");
            // Use the last '@' before any TNS '(' so inline passwords containing '@' are fully stripped.
            int parenIdx = sanitized.indexOf('(');
            int searchEnd = parenIdx >= 0 ? parenIdx : sanitized.length();
            int atIdx = searchEnd > 0 ? sanitized.lastIndexOf('@', searchEnd - 1) : -1;
            if (atIdx >= 0) {
                sanitized = sanitized.substring(atIdx + 1);
            } else {
                sanitized = sanitized.substring(sanitized.indexOf(':', "jdbc:oracle:".length()) + 1);
            }
            if (sanitized.startsWith("//")) {
                sanitized = sanitized.substring(2);
            }
        } else {
            int schemeIdx = sanitized.indexOf("://");
            if (schemeIdx >= 0) {
                sanitized = sanitized.substring(schemeIdx + 3);
                int slashIdx = sanitized.indexOf('/');
                String authority = slashIdx >= 0 ? sanitized.substring(0, slashIdx) : sanitized;
                String pathPart = slashIdx >= 0 ? sanitized.substring(slashIdx) : "";
                int atIdx = authority.lastIndexOf('@');
                if (atIdx >= 0) {
                    authority = authority.substring(atIdx + 1);
                }
                sanitized = authority + pathPart;
            } else {
                int atIdx = sanitized.lastIndexOf('@');
                if (atIdx >= 0) {
                    sanitized = sanitized.substring(atIdx + 1);
                }
            }
        }
        return I18n.endpointSummary(locale, sanitized.trim());
    }

    public static final class MissingDriverException extends SQLException {
        public MissingDriverException(String message) {
            super(message);
        }
    }
}
