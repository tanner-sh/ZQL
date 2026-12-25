package dev.zql.agent;

import java.io.File;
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
import java.util.stream.Stream;

/**
 * Dynamically scans vendor JDBC driver JARs and opens JDBC connections without relying on
 * DriverManager's caller classloader constraints.
 */
public final class DriverLoader {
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
    private Set<String> loadedFingerprint = Collections.emptySet();

    public DriverLoader(Path driversDir, List<Path> extraJars) {
        this.driversDir = driversDir;
        this.extraJars = new ArrayList<>(extraJars);
        reloadIfNeeded(true);
    }

    public synchronized void reloadIfNeeded(boolean force) {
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
        ClassLoader loader = urls.isEmpty()
            ? parent
            : new URLClassLoader(urls.toArray(new URL[0]), parent);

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
        // Always check for newly added companion JARs (e.g. orai18n.jar added after ojdbc11.jar).
        reloadIfNeeded(false);
        Driver driver = findAcceptingDriver(jdbcUrl);
        if (driver == null) {
            String dirHint = driversDir != null
                ? driversDir.toAbsolutePath().toString()
                : I18n.unconfiguredDir(effectiveLocale);
            String loaded = scannedJarNames.isEmpty()
                ? I18n.noneLoaded(effectiveLocale)
                : String.join(", ", scannedJarNames);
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
        // Request column/table remarks reporting from vendor JDBC drivers (Oracle / OceanBase / MySQL / DM)
        if (dbType != null) {
            switch (dbType.toLowerCase(java.util.Locale.ROOT)) {
                case "oracle", "oceanbase-oracle" -> props.setProperty("remarksReporting", "true");
                case "mysql", "mariadb", "oceanbase-mysql" -> {
                    props.setProperty("remarks", "true");
                    props.setProperty("useInformationSchema", "true");
                }
                case "dm" -> props.setProperty("remarksReporting", "true");
                default -> {
                }
            }
        }
        DriverManager.setLoginTimeout(Math.max(1, connectTimeoutSecs));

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

    private static String extractEndpointSummary(String jdbcUrl, I18n.Locale locale) {
        if (jdbcUrl == null || jdbcUrl.isBlank()) {
            return "";
        }
        String sanitized = jdbcUrl;
        int qIdx = sanitized.indexOf('?');
        if (qIdx >= 0) {
            sanitized = sanitized.substring(0, qIdx);
        }
        int atIdx = sanitized.lastIndexOf('@');
        if (atIdx >= 0 && !sanitized.startsWith("jdbc:oracle:thin:@")) {
            sanitized = sanitized.substring(atIdx + 1);
        } else if (sanitized.startsWith("jdbc:oracle:thin:@")) {
            sanitized = sanitized.substring("jdbc:oracle:thin:@".length());
            if (sanitized.startsWith("//")) {
                sanitized = sanitized.substring(2);
            }
        } else {
            int schemeIdx = sanitized.indexOf("://");
            if (schemeIdx >= 0) {
                sanitized = sanitized.substring(schemeIdx + 3);
            }
        }
        return I18n.endpointSummary(locale, sanitized);
    }

    public static final class MissingDriverException extends SQLException {
        public MissingDriverException(String message) {
            super(message);
        }
    }
}
