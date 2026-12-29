package dev.zql.agent;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.PrintStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Entry point for ZQL Generic JDBC Driver Agent (Java 17+).
 * Reads newline-delimited JSON-RPC 2.0 requests from stdin and writes responses to stdout.
 */
public final class Main {
    private static final Object STDOUT_LOCK = new Object();
    // Set core == max with allowCoreThreadTimeOut(true) so Java's ThreadPoolExecutor actually
    // scales up to 32 concurrent workers immediately instead of stalling behind a 256-item queue
    // once 4 threads are busy on slow JDBC metadata or query calls.
    private static final int WORKER_MAX_THREADS = 32;
    private static final int WORKER_QUEUE_CAPACITY = 256;

    private Main() {}

    static ThreadPoolExecutor createWorkerExecutor() {
        AtomicInteger workerSeq = new AtomicInteger(1);
        ThreadPoolExecutor executor = new ThreadPoolExecutor(
            WORKER_MAX_THREADS,
            WORKER_MAX_THREADS,
            60L,
            TimeUnit.SECONDS,
            new LinkedBlockingQueue<>(WORKER_QUEUE_CAPACITY),
            runnable -> {
                Thread thread = new Thread(runnable, "zql-jdbc-worker-" + workerSeq.getAndIncrement());
                thread.setDaemon(true);
                return thread;
            },
            new ThreadPoolExecutor.AbortPolicy()
        );
        executor.allowCoreThreadTimeOut(true);
        return executor;
    }

    private static ExecutorService createControlExecutor() {
        AtomicInteger ctrlSeq = new AtomicInteger(1);
        return Executors.newCachedThreadPool(runnable -> {
            Thread thread = new Thread(runnable, "zql-jdbc-ctrl-" + ctrlSeq.getAndIncrement());
            thread.setDaemon(true);
            return thread;
        });
    }

    static boolean isControlFrame(String frame) {
        int keyIdx = frame.indexOf("\"method\"");
        if (keyIdx < 0) {
            return false;
        }
        int colonIdx = frame.indexOf(':', keyIdx + 8);
        if (colonIdx < 0) {
            return false;
        }
        int i = colonIdx + 1;
        while (i < frame.length() && Character.isWhitespace(frame.charAt(i))) {
            i++;
        }
        if (i >= frame.length() || frame.charAt(i) != '"') {
            return false;
        }
        int endQuote = frame.indexOf('"', i + 1);
        if (endQuote < 0) {
            return false;
        }
        String method = frame.substring(i + 1, endQuote);
        return "session.cancel".equals(method)
            || "cancel".equals(method)
            || "session.close".equals(method)
            || "close".equals(method);
    }

    public static void main(String[] args) throws Exception {
        Path driversDir = null;
        List<Path> extraJars = Collections.emptyList();

        for (int i = 0; i < args.length; i++) {
            if ("--drivers-dir".equals(args[i]) && i + 1 < args.length) {
                driversDir = Path.of(args[++i]);
            } else if ("--extra-jars".equals(args[i]) && i + 1 < args.length) {
                extraJars = DriverLoader.splitJarPaths(args[++i]);
            }
        }

        PrintStream rpcOut = new PrintStream(System.out, true, StandardCharsets.UTF_8);
        // Redirect System.out to stderr so noisy vendor JDBC drivers never corrupt JSON-RPC stdout frames.
        System.setOut(System.err);

        DriverLoader loader = new DriverLoader(driversDir, extraJars);
        JdbcSessionManager manager = new JdbcSessionManager(loader);
        Runtime.getRuntime().addShutdownHook(new Thread(manager::closeAll, "zql-jdbc-shutdown"));

        ThreadPoolExecutor executor = createWorkerExecutor();
        ExecutorService controlExecutor = createControlExecutor();

        try (BufferedReader reader = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8))) {
            String line;
            while ((line = reader.readLine()) != null) {
                String trimmed = line.trim();
                if (trimmed.isEmpty()) {
                    continue;
                }
                final String frame = trimmed;
                ExecutorService target = isControlFrame(frame) ? controlExecutor : executor;
                try {
                    target.submit(() -> handleFrame(frame, manager, rpcOut));
                } catch (RejectedExecutionException rejected) {
                    writeOverloadError(frame, manager, rpcOut);
                }
            }
        } finally {
            controlExecutor.shutdown();
            executor.shutdown();
            try {
                if (!executor.awaitTermination(3, TimeUnit.SECONDS)) {
                    executor.shutdownNow();
                }
                if (!controlExecutor.awaitTermination(2, TimeUnit.SECONDS)) {
                    controlExecutor.shutdownNow();
                }
            } catch (InterruptedException ignored) {
                executor.shutdownNow();
                controlExecutor.shutdownNow();
                Thread.currentThread().interrupt();
            }
            manager.closeAll();
        }
    }

    @SuppressWarnings("unchecked")
    private static void writeOverloadError(String frame, JdbcSessionManager manager, PrintStream rpcOut) {
        Object id = null;
        I18n.Locale locale = manager.getDefaultLocale();
        try {
            Object parsed = JsonCodec.parse(frame);
            if (parsed instanceof Map<?, ?> rawMap) {
                Map<String, Object> req = (Map<String, Object>) rawMap;
                id = req.get("id");
                Map<String, Object> params = req.get("params") instanceof Map<?, ?> m
                    ? (Map<String, Object>) m
                    : Collections.emptyMap();
                locale = manager.resolveLocale(params, I18n.parseOptional(req.get("locale")));
            }
        } catch (Throwable ignored) {
        }
        writeError(rpcOut, id, -32000, 503, I18n.agentBusy(locale), locale);
    }

    @SuppressWarnings("unchecked")
    static void handleFrame(String frame, JdbcSessionManager manager, PrintStream rpcOut) {
        Object id = null;
        I18n.Locale errorLocale = manager.getDefaultLocale();
        try {
            Object parsed = JsonCodec.parse(frame);
            if (!(parsed instanceof Map<?, ?> rawMap)) {
                writeError(rpcOut, null, -32600, 400, I18n.jsonRpcRequestMustBeObject(errorLocale), errorLocale);
                return;
            }
            Map<String, Object> req = (Map<String, Object>) rawMap;
            id = req.get("id");
            Map<String, Object> params = req.get("params") instanceof Map<?, ?> m
                ? (Map<String, Object>) m
                : Collections.emptyMap();
            I18n.Locale topLevelLocale = I18n.parseOptional(req.get("locale"));
            errorLocale = manager.resolveLocale(params, topLevelLocale);

            Object methodObj = req.get("method");
            if (!(methodObj instanceof String method) || method.isBlank()) {
                writeError(rpcOut, id, -32600, 400, I18n.jsonRpcMissingMethod(errorLocale), errorLocale);
                return;
            }

            Object result = manager.dispatch(method, params, topLevelLocale);
            writeResult(rpcOut, id, result);
        } catch (JdbcSessionManager.RpcException rpcEx) {
            writeError(rpcOut, id, rpcEx.code, rpcEx.httpStatus, rpcEx.getMessage(), errorLocale);
        } catch (Throwable ex) {
            String msg = ex.getMessage();
            if (msg == null || msg.isBlank()) {
                msg = ex.getClass().getSimpleName();
            }
            writeError(rpcOut, id, -32603, 500, msg, errorLocale);
        }
    }

    private static void writeResult(PrintStream out, Object id, Object result) {
        Map<String, Object> resp = new LinkedHashMap<>();
        resp.put("jsonrpc", "2.0");
        resp.put("id", id);
        resp.put("result", result);
        emitLine(out, JsonCodec.stringify(resp));
    }

    private static void writeError(
        PrintStream out,
        Object id,
        int code,
        int httpStatus,
        String message,
        I18n.Locale locale
    ) {
        Map<String, Object> err = new LinkedHashMap<>();
        err.put("code", code);
        err.put("message", message == null ? I18n.unknownError(locale) : message);
        err.put("data", Map.of("httpStatus", httpStatus));

        Map<String, Object> resp = new LinkedHashMap<>();
        resp.put("jsonrpc", "2.0");
        resp.put("id", id);
        resp.put("error", err);
        emitLine(out, JsonCodec.stringify(resp));
    }

    private static void emitLine(PrintStream out, String jsonLine) {
        synchronized (STDOUT_LOCK) {
            out.println(jsonLine);
            out.flush();
        }
    }
}
