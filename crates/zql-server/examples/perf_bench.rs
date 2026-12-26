#![allow(clippy::result_large_err)]

use reqwest::Client;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use uuid::Uuid;
use zql_core::codec::{RowLocatorCodec, RowLocatorPayload};
use zql_core::er_layout::build_er_model;
use zql_core::sql_export::{ExportOptions, export_result};
use zql_core::{
    CellValue, ConnectionProfile, ConnectionRequest, DbType, DiagramRelation, DiagramTable,
    Environment, ExecutionGuard, ExportFormat, McpAccessLevel, ResultColumn, SchemaDiagram,
    SshTunnelSummary, StatementKind, TableQuery,
};
use zql_dialects::{
    DialectRegistry, SqlClassifier, SqlFormatter, SqlParameters, SqlResultPushdown, SqlSplitter,
};
use zql_engine::{DataChangeBatch, RowUpdateChange, SqlExecuteRequest, TableDataRequest};
use zql_ops::{AppServices, PackageSchema, ZqlPackageReader, ZqlPackageWriter, ZqlbCell};
use zql_server::{ZqlServer, ZqlServerConfig};
use zql_store::{AppHome, ConfigArchiveCrypto, CryptoService, NewAuditEvent, Store};

fn fmt_us(d: Duration) -> String {
    let us = d.as_secs_f64() * 1_000_000.0;
    if us < 1000.0 {
        format!("{us:8.2} µs")
    } else if us < 1_000_000.0 {
        format!("{:8.2} ms", us / 1000.0)
    } else {
        format!("{:8.3} s ", us / 1_000_000.0)
    }
}

// 取第 ceil(n × p / 100) 个样本，顺序与并发测试使用同一分位数定义。
fn percentile(sorted: &[Duration], p: usize) -> Duration {
    sorted[(sorted.len() * p).div_ceil(100) - 1]
}

fn summarize_latencies(name: &str, mut samples: Vec<Duration>, extra: &str) {
    samples.sort_unstable();
    let n = samples.len();
    let sum: Duration = samples.iter().copied().sum();
    let mean = sum / (n.max(1) as u32);
    let p50 = percentile(&samples, 50);
    let p95 = percentile(&samples, 95);
    let p99 = percentile(&samples, 99);
    let qps = if sum.as_secs_f64() > 0.0 {
        n as f64 / sum.as_secs_f64()
    } else {
        0.0
    };
    println!(
        "{name:44} | n={n:5} | mean={} | p50={} | p95={} | p99={} | {:10.1} ops/s {extra}",
        fmt_us(mean),
        fmt_us(p50),
        fmt_us(p95),
        fmt_us(p99),
        qps
    );
}

fn bench_sync<F: FnMut()>(name: &str, warmup: usize, iters: usize, mut f: F) {
    for _ in 0..warmup {
        f();
    }
    let mut samples = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t0 = Instant::now();
        f();
        samples.push(t0.elapsed());
    }
    summarize_latencies(name, samples, "");
}

fn sample_export_dataset(rows: usize) -> (Vec<ResultColumn>, Vec<Vec<CellValue>>) {
    let cols = vec![
        ResultColumn {
            key: "id".into(),
            label: "id".into(),
            type_name: Some("INTEGER".into()),
            nullable: false,
            source_table: Some("bench_orders".into()),
            source_column: Some("id".into()),
            editable: true,
            remarks: None,
        },
        ResultColumn {
            key: "order_no".into(),
            label: "order_no".into(),
            type_name: Some("TEXT".into()),
            nullable: false,
            source_table: Some("bench_orders".into()),
            source_column: Some("order_no".into()),
            editable: true,
            remarks: None,
        },
        ResultColumn {
            key: "customer".into(),
            label: "customer".into(),
            type_name: Some("TEXT".into()),
            nullable: false,
            source_table: Some("bench_orders".into()),
            source_column: Some("customer".into()),
            editable: true,
            remarks: None,
        },
        ResultColumn {
            key: "amount".into(),
            label: "amount".into(),
            type_name: Some("REAL".into()),
            nullable: false,
            source_table: Some("bench_orders".into()),
            source_column: Some("amount".into()),
            editable: true,
            remarks: None,
        },
        ResultColumn {
            key: "status".into(),
            label: "status".into(),
            type_name: Some("TEXT".into()),
            nullable: false,
            source_table: Some("bench_orders".into()),
            source_column: Some("status".into()),
            editable: true,
            remarks: None,
        },
        ResultColumn {
            key: "region".into(),
            label: "region".into(),
            type_name: Some("TEXT".into()),
            nullable: true,
            source_table: Some("bench_orders".into()),
            source_column: Some("region".into()),
            editable: true,
            remarks: None,
        },
        ResultColumn {
            key: "is_vip".into(),
            label: "is_vip".into(),
            type_name: Some("BOOLEAN".into()),
            nullable: false,
            source_table: Some("bench_orders".into()),
            source_column: Some("is_vip".into()),
            editable: true,
            remarks: None,
        },
        ResultColumn {
            key: "remark".into(),
            label: "remark".into(),
            type_name: Some("TEXT".into()),
            nullable: true,
            source_table: Some("bench_orders".into()),
            source_column: Some("remark".into()),
            editable: true,
            remarks: None,
        },
    ];
    let statuses = ["PAID", "PENDING", "SHIPPED", "COMPLETED", "REFUNDED"];
    let regions = ["cn-east", "cn-north", "cn-south", "us-west", "eu-central"];
    let mut data = Vec::with_capacity(rows);
    for i in 0..rows {
        let remark = if i % 5 == 0 {
            CellValue::Null
        } else {
            CellValue::from(format!("Order #{i}, note with \"quotes\" & <tag> | pipe"))
        };
        data.push(vec![
            CellValue::Int((i + 1) as i64),
            CellValue::from(format!("ORD-2026-{i:08}")),
            CellValue::from(format!("Customer_{}", i % 2000)),
            CellValue::Float((i % 10_000) as f64 * 0.37 + 9.99),
            CellValue::String(statuses[i % statuses.len()].into()),
            CellValue::String(regions[i % regions.len()].into()),
            CellValue::Bool(i % 7 == 0),
            remark,
        ]);
    }
    (cols, data)
}

#[tokio::main]
async fn main() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let tmp_root = std::env::temp_dir().join(format!("zql-perf-bench-{}", Uuid::new_v4()));
    std::fs::create_dir(&tmp_root).expect("创建临时目录");

    println!(
        "=========================================================================================="
    );
    println!(
        "ZQL 全栈性能基准（独立临时目录，debug_assertions={}）",
        cfg!(debug_assertions)
    );
    println!(
        "=========================================================================================="
    );

    // =========================================================================
    // 1. zql-core & zql-dialects (Pure CPU / Zero I/O)
    // =========================================================================
    println!("\n[1] Core & Dialects (CPU / Zero-I/O)");

    let mut script_100 = String::new();
    for i in 0..100 {
        script_100.push_str(&format!(
            "-- stmt {i}\nSELECT u.id, o.amount FROM users u JOIN orders o ON o.user_id = u.id WHERE u.id = {i} AND o.remark != 'a;b''c';\n"
        ));
    }
    let mut script_5000 = String::with_capacity(script_100.len() * 50);
    for _ in 0..50 {
        script_5000.push_str(&script_100);
    }

    bench_sync("SqlSplitter::split (100 stmts PG)", 20, 500, || {
        let spans = SqlSplitter::split(&script_100, DbType::PostgreSql, None);
        std::hint::black_box(spans.len());
    });

    bench_sync("SqlSplitter::split (5,000 stmts PG)", 3, 20, || {
        let spans = SqlSplitter::split(&script_5000, DbType::PostgreSql, None);
        std::hint::black_box(spans.len());
    });

    let complex_sql = "WITH active_users AS (SELECT id, name, tier FROM users WHERE status = 'ACTIVE' AND created_at >= :since) \
        SELECT au.id, au.name, COUNT(o.id) AS order_cnt, SUM(o.amount) AS total_amt \
        FROM active_users au LEFT JOIN orders o ON o.user_id = au.id AND o.region = :region \
        WHERE au.tier IN ('GOLD', 'PLATINUM') GROUP BY au.id, au.name HAVING SUM(o.amount) > :min_amt ORDER BY total_amt DESC LIMIT 100";

    bench_sync("SqlClassifier::classify (complex SELECT)", 50, 2000, || {
        let r = SqlClassifier::classify(complex_sql, DbType::PostgreSql);
        std::hint::black_box(r.readonly_safe);
    });

    bench_sync(
        "SqlClassifier::classify (unscoped DELETE)",
        50,
        2000,
        || {
            let r = SqlClassifier::classify("DELETE FROM orders", DbType::MySql);
            std::hint::black_box(r.is_unscoped_mutation);
        },
    );

    bench_sync("SqlFormatter::format (complex CTE+JOIN)", 50, 2000, || {
        let s = SqlFormatter::format(complex_sql, DbType::PostgreSql);
        std::hint::black_box(s.len());
    });

    let mut bind_params = HashMap::new();
    bind_params.insert("since".into(), CellValue::String("2026-01-01".into()));
    bind_params.insert("region".into(), CellValue::String("cn-east".into()));
    bind_params.insert("min_amt".into(), CellValue::Int(500));
    bench_sync("SqlParameters::bind (3 named params)", 50, 5000, || {
        let b = SqlParameters::bind(complex_sql, &bind_params, true).unwrap();
        std::hint::black_box(b.sql.len());
    });

    let registry = DialectRegistry::default();
    let pg_dialect =
        registry.dialect_for(DbType::PostgreSql, "jdbc:postgresql://localhost:5432/db");
    let tq = TableQuery::default();
    bench_sync("SqlResultPushdown::wrap (PG page)", 50, 5000, || {
        let w = SqlResultPushdown::wrap(
            pg_dialect.as_ref(),
            "SELECT id, name, amount FROM bench_orders",
            &tq,
            true,
        )
        .unwrap();
        std::hint::black_box(w.sql.len());
    });

    let prod_conn = ConnectionProfile {
        id: 1,
        name: "prod-orders".into(),
        db_type: DbType::PostgreSql,
        jdbc_url: "jdbc:postgresql://localhost:5432/orders".into(),
        username: "app".into(),
        environment: Environment::Prod,
        readonly: false,
        driver_mode: zql_core::DriverMode::Auto,
        group_name: None,
        tags: vec![],
        default_schema: None,
        init_sql: None,
        description: None,
        ssh: SshTunnelSummary::default(),
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
    };
    bench_sync(
        "ExecutionGuard::check_execution (prod ok)",
        100,
        10_000,
        || {
            let res = ExecutionGuard::check_execution(
                std::hint::black_box(&prod_conn),
                StatementKind::Mutation,
                Some("prod-orders"),
                &[],
                false,
            );
            res.unwrap();
        },
    );

    let hmac_key = [42u8; 32];
    let payload = RowLocatorPayload {
        connection_id: 1,
        schema_name: Some("public".into()),
        table_name: "bench_orders".into(),
        keys: vec![("id".into(), CellValue::Int(123456))],
        key_is_binary: Vec::new(),
        original_binary_cols: Default::default(),
    };
    bench_sync("RowLocatorCodec encode + decode (HMAC)", 100, 5000, || {
        let tok = RowLocatorCodec::encode(&payload, &hmac_key).unwrap();
        let dec = RowLocatorCodec::decode(&tok, &hmac_key).unwrap();
        std::hint::black_box(dec.connection_id);
    });

    // ER diagram layout for 50 tables, 120 relations
    let er_tables: Vec<DiagramTable> = (0..50)
        .map(|i| DiagramTable {
            name: format!("table_{i:02}"),
            schema_name: "public".into(),
            key_columns: vec![],
            column_count: 10 + (i % 8),
        })
        .collect();
    let er_rels: Vec<DiagramRelation> = (0..120)
        .map(|i| {
            let from = (i % 49) + 1;
            let to = i % from;
            DiagramRelation {
                constraint_name: Some(format!("fk_{i}")),
                from_table: format!("table_{from:02}"),
                from_column: "parent_id".into(),
                to_table: format!("table_{to:02}"),
                to_column: "id".into(),
            }
        })
        .collect();
    let diagram = SchemaDiagram {
        schema_name: Some("public".into()),
        tables: er_tables,
        relations: er_rels,
    };
    bench_sync("er_layout::build_er_model (50 tbl, 120 FK)", 5, 100, || {
        let m = build_er_model(&diagram);
        std::hint::black_box(m.nodes.len());
    });

    // 6-format export benchmark on 10,000 rows x 8 columns
    println!("\n[2] Result Export (10,000 rows x 8 cols across 6 formats)");
    let (exp_cols, exp_rows) = sample_export_dataset(10_000);
    let exp_opts = ExportOptions {
        csv_bom: true,
        target_table: Some("bench_orders".into()),
        sheet_name: Some("Orders".into()),
    };
    for (fmt_name, fmt) in [
        ("CSV (BOM)", ExportFormat::Csv),
        ("JSON (pretty)", ExportFormat::Json),
        ("SQL INSERT", ExportFormat::Sql),
        ("XML", ExportFormat::Xml),
        ("Markdown", ExportFormat::Markdown),
        ("XLSX (OOXML zip)", ExportFormat::Xlsx),
    ] {
        let iters = if fmt == ExportFormat::Xlsx { 5 } else { 10 };
        let mut samples = Vec::with_capacity(iters);
        let mut out_len = 0usize;
        for _ in 0..iters {
            let t0 = Instant::now();
            let bytes = export_result(fmt, &exp_cols, &exp_rows, &exp_opts).unwrap();
            samples.push(t0.elapsed());
            out_len = bytes.len();
        }
        let mean_s = samples.iter().map(|d| d.as_secs_f64()).sum::<f64>() / iters as f64;
        let mb_s = (out_len as f64 / (1024.0 * 1024.0)) / mean_s;
        let rows_s = 10_000.0 / mean_s;
        summarize_latencies(
            &format!("export_result {fmt_name} (10k rows)"),
            samples,
            &format!(
                "| out={:6.2} MiB | {:7.1} MiB/s | {:9.0} rows/s",
                out_len as f64 / 1048576.0,
                mb_s,
                rows_s
            ),
        );
    }

    // =========================================================================
    // 3. zql-store (SQLite WAL Init, Crypto, Audit Hash Chain)
    // =========================================================================
    println!("\n[3] Local Metadata Store, Crypto & Tamper-Evident Audit Chain");

    let mut store_init_samples = Vec::new();
    for i in 0..10 {
        let dir = tmp_root.join(format!("store-init-{i}"));
        let t0 = Instant::now();
        let _store = Store::open_with_crypto(
            AppHome::new(dir),
            Arc::new(CryptoService::new("bench-master-key")),
        )
        .unwrap();
        store_init_samples.push(t0.elapsed());
    }
    summarize_latencies(
        "Store::open (SQLite WAL + 34 tbl migrate)",
        store_init_samples,
        "",
    );

    let crypto = CryptoService::new("bench-master-key-material");
    let plaintext = "x".repeat(128);
    bench_sync(
        "CryptoService AES-256-GCM enc+dec (128B)",
        100,
        10_000,
        || {
            let ct = crypto.encrypt(&plaintext).unwrap();
            assert_eq!(crypto.decrypt(&ct).unwrap(), plaintext);
        },
    );

    let archive_payload = json!({
        "connections": (0..50).map(|i| json!({"name": format!("conn-{i}"), "url": "jdbc:postgresql://localhost:5432/db"})).collect::<Vec<_>>()
    }).to_string();
    let mut enc_samples = Vec::new();
    let mut dec_samples = Vec::new();
    for _ in 0..5 {
        let t0 = Instant::now();
        let arch =
            ConfigArchiveCrypto::encrypt(&archive_payload, "Str0ngPassphrase!2026", None).unwrap();
        enc_samples.push(t0.elapsed());
        let t1 = Instant::now();
        let pt = ConfigArchiveCrypto::decrypt(&arch, "Str0ngPassphrase!2026").unwrap();
        dec_samples.push(t1.elapsed());
        assert_eq!(pt.len(), archive_payload.len());
    }
    summarize_latencies(
        "ConfigArchiveCrypto::encrypt (PBKDF2 210k)",
        enc_samples,
        "",
    );
    summarize_latencies(
        "ConfigArchiveCrypto::decrypt (PBKDF2 210k)",
        dec_samples,
        "",
    );

    let audit_home = AppHome::new(tmp_root.join("audit-store"));
    let audit_store =
        Store::open_with_crypto(audit_home, Arc::new(CryptoService::new("bench-audit-key")))
            .unwrap();
    let t_audit = Instant::now();
    let mut audit_samples = Vec::with_capacity(1000);
    for i in 0..1000 {
        let t0 = Instant::now();
        audit_store
            .append_audit_log(&NewAuditEvent {
                actor: "bench-user".into(),
                action: "SQL_EXECUTE".into(),
                connection_id: Some(1),
                target: Some("bench_orders".into()),
                detail: Some(format!("SELECT * FROM bench_orders WHERE id = {i}")),
                remote_address: Some("127.0.0.1".into()),
                forwarded_for: None,
                user_agent: Some("zql-bench/1.0".into()),
                request_id: Some(format!("req-{i}")),
            })
            .unwrap();
        audit_samples.push(t0.elapsed());
    }
    let audit_total = t_audit.elapsed();
    summarize_latencies(
        "Store::append_audit_log (1,000 chained)",
        audit_samples,
        &format!("| total={}", fmt_us(audit_total)),
    );

    bench_sync("Store::verify_audit_chain (1,000 events)", 2, 20, || {
        let v = audit_store.verify_audit_chain().unwrap();
        assert_eq!(v.status, zql_store::AuditChainStatus::Valid);
        assert_eq!(v.checked_count, 1000);
    });

    // =========================================================================
    // 4. zql-engine (Isolated SQLite Target DB: 50,000 rows + 20 tables)
    // =========================================================================
    println!("\n[4] Database Engine (SQLite Native Driver, 50,000-row table + 20 schema tables)");

    let app_home = AppHome::new(tmp_root.join("engine-home"));
    let store = Arc::new(
        Store::open_with_crypto(
            app_home.clone(),
            Arc::new(CryptoService::new("bench-engine-key")),
        )
        .unwrap(),
    );
    let services = AppServices::from_store(store.clone());

    let target_db_path = tmp_root.join("target_bench.sqlite");
    let conn_profile = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "bench-sqlite".into(),
                db_type: DbType::Sqlite,
                jdbc_url: format!("jdbc:sqlite:{}", target_db_path.display()),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: zql_core::DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            },
            "bench",
        )
        .unwrap();
    let conn_id = conn_profile.id;

    // Seed 50,000 rows + 20 related tables through ZQL's own SQLite driver
    let seed_t0 = Instant::now();
    {
        let mut ddl = String::from(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE bench_orders (
                id INTEGER PRIMARY KEY,
                order_no TEXT NOT NULL,
                customer TEXT NOT NULL,
                amount REAL NOT NULL,
                status TEXT NOT NULL,
                region TEXT,
                remark TEXT
             );
             CREATE INDEX idx_bench_orders_customer ON bench_orders(customer);
             CREATE INDEX idx_bench_orders_status ON bench_orders(status);",
        );
        for t in 1..=19 {
            ddl.push_str(&format!(
                "CREATE TABLE ref_table_{t:02} (
                    id INTEGER PRIMARY KEY,
                    code TEXT NOT NULL,
                    label TEXT,
                    parent_order_id INTEGER REFERENCES bench_orders(id)
                );"
            ));
        }
        services
            .engine
            .sql
            .execute_script(&zql_engine::SqlScriptRequest {
                connection_id: conn_id,
                script: ddl,
                ..Default::default()
            })
            .await
            .unwrap();

        let statuses = ["PAID", "PENDING", "SHIPPED", "COMPLETED", "REFUNDED"];
        let regions = ["cn-east", "cn-north", "cn-south", "us-west", "eu-central"];
        let batch_size = 500i64;
        for batch in 0..(50_000 / batch_size) {
            let mut sql = String::with_capacity(48 * 1024);
            sql.push_str("INSERT INTO bench_orders (id, order_no, customer, amount, status, region, remark) VALUES ");
            for j in 0..batch_size {
                let i = batch * batch_size + j + 1;
                if j > 0 {
                    sql.push(',');
                }
                let st = statuses[(i as usize) % statuses.len()];
                let rg = regions[(i as usize) % regions.len()];
                let amt = (i % 10_000) as f64 * 0.37 + 9.99;
                if i % 5 == 0 {
                    sql.push_str(&format!(
                        "({i},'ORD-2026-{i:08}','Customer_{}',{amt:.2},'{st}','{rg}',NULL)",
                        i % 2000
                    ));
                } else {
                    sql.push_str(&format!(
                        "({i},'ORD-2026-{i:08}','Customer_{}',{amt:.2},'{st}','{rg}','remark-{i}')",
                        i % 2000
                    ));
                }
            }
            services
                .engine
                .sql
                .execute(
                    &SqlExecuteRequest {
                        connection_id: conn_id,
                        sql,
                        ..Default::default()
                    },
                    false,
                )
                .await
                .unwrap();
        }
    }
    let seed_dt = seed_t0.elapsed();
    println!(
        "{:44} | total={} | {:9.0} rows/s (100 batches x 500 rows + 20 DDL)",
        "Engine SQLite bulk insert (50,000 rows)",
        fmt_us(seed_dt),
        50_000.0 / seed_dt.as_secs_f64()
    );

    // Warm up connection pool
    let _ = services
        .engine
        .sql
        .execute(
            &SqlExecuteRequest {
                connection_id: conn_id,
                sql: "SELECT 1".into(),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap();

    // Point query
    let mut point_samples = Vec::with_capacity(200);
    for i in 1..=200 {
        let t0 = Instant::now();
        let r = services
            .engine
            .sql
            .execute(
                &SqlExecuteRequest {
                    connection_id: conn_id,
                    sql: format!(
                        "SELECT * FROM bench_orders WHERE id = {}",
                        (i * 173) % 50_000 + 1
                    ),
                    max_rows: Some(10),
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap();
        assert_eq!(r.rows.len(), 1);
        point_samples.push(t0.elapsed());
    }
    summarize_latencies("SqlService::execute (point PK lookup)", point_samples, "");

    // Medium query (500 rows)
    let mut med_samples = Vec::with_capacity(50);
    for _ in 0..50 {
        let t0 = Instant::now();
        let r = services
            .engine
            .sql
            .execute(
                &SqlExecuteRequest {
                    connection_id: conn_id,
                    sql: "SELECT * FROM bench_orders ORDER BY id LIMIT 500".into(),
                    max_rows: Some(500),
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap();
        assert_eq!(r.rows.len(), 500);
        med_samples.push(t0.elapsed());
    }
    summarize_latencies("SqlService::execute (500 rows)", med_samples, "");

    // Large query (10,000 rows = HARD_SQL_MAX_ROWS)
    let mut large_samples = Vec::with_capacity(15);
    for _ in 0..15 {
        let t0 = Instant::now();
        let r = services
            .engine
            .sql
            .execute(
                &SqlExecuteRequest {
                    connection_id: conn_id,
                    sql: "SELECT * FROM bench_orders ORDER BY id LIMIT 10000".into(),
                    max_rows: Some(10_000),
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap();
        assert_eq!(r.rows.len(), 10_000);
        large_samples.push(t0.elapsed());
    }
    let lmean =
        large_samples.iter().map(|d| d.as_secs_f64()).sum::<f64>() / large_samples.len() as f64;
    summarize_latencies(
        "SqlService::execute (10,000 rows max)",
        large_samples,
        &format!("| {:9.0} rows/s", 10_000.0 / lmean),
    );

    // Metadata cold vs moka cache hit
    let mut meta_cold = Vec::with_capacity(10);
    for _ in 0..10 {
        services
            .engine
            .metadata
            .invalidate_connection(conn_id)
            .await;
        let t0 = Instant::now();
        let objs = services
            .engine
            .metadata
            .list_all_objects(conn_id, None)
            .await
            .unwrap();
        assert!(objs.len() >= 20);
        meta_cold.push(t0.elapsed());
    }
    summarize_latencies("Metadata::list_all_objects (cold, 20 tbl)", meta_cold, "");

    let mut meta_hot = Vec::with_capacity(1000);
    for _ in 0..1000 {
        let t0 = Instant::now();
        let objs = services
            .engine
            .metadata
            .list_all_objects(conn_id, None)
            .await
            .unwrap();
        std::hint::black_box(objs.len());
        meta_hot.push(t0.elapsed());
    }
    summarize_latencies("Metadata::list_all_objects (moka hit)", meta_hot, "");

    // Keyset pagination browsing (page_size = 200)
    let mut browse_samples = Vec::with_capacity(30);
    let mut cursor: Option<String> = None;
    let mut first_page = None;
    for p in 0..30 {
        let t0 = Instant::now();
        let page = services
            .engine
            .data_edit
            .browse_table(&TableDataRequest {
                connection_id: conn_id,
                schema_name: None,
                table_name: "bench_orders".into(),
                page_size: Some(200),
                cursor: cursor.clone(),
                offset: None,
                query: TableQuery::default(),
                actor: Some("bench".into()),
            })
            .await
            .unwrap();
        browse_samples.push(t0.elapsed());
        assert_eq!(page.rows.len(), 200);
        assert_eq!(page.rows[0][0], CellValue::Int(p * 200 + 1));
        assert!(page.next_cursor.is_some());
        cursor = page.next_cursor.clone();
        if p == 0 {
            first_page = Some(page);
        }
    }
    summarize_latencies(
        "DataEdit::browse_table (Keyset 200 rows)",
        browse_samples,
        "",
    );

    // Batch inline edit with HMAC locator + optimistic concurrency (100 rows)
    let page0 = first_page.unwrap();
    let mut updates = Vec::new();
    for (row, locator_opt) in page0.rows.iter().zip(page0.row_locators.iter()).take(100) {
        if let Some(locator) = locator_opt {
            let mut orig = HashMap::new();
            for (c, v) in page0.columns.iter().zip(row.iter()) {
                orig.insert(c.name.clone(), v.clone());
            }
            let mut upd = HashMap::new();
            upd.insert("status".into(), CellValue::String("VERIFIED".into()));
            updates.push(RowUpdateChange {
                row_locator: locator.clone(),
                original_values: orig,
                updates: upd,
            });
        }
    }
    assert_eq!(updates.len(), 100);
    let t_edit = Instant::now();
    let commit = services
        .engine
        .data_edit
        .commit_changes(&DataChangeBatch {
            connection_id: conn_id,
            schema_name: None,
            table_name: "bench_orders".into(),
            inserts: vec![],
            updates,
            deletes: vec![],
            production_confirmation: None,
            actor: Some("bench".into()),
        })
        .await
        .unwrap();
    assert_eq!(commit.updated, 100);
    println!(
        "{:44} | n=    1 | total={} | updated={} rows (optimistic lock + HMAC)",
        "DataEdit::commit_changes (100 rows batch)",
        fmt_us(t_edit.elapsed()),
        commit.updated
    );

    // =========================================================================
    // 5. zql-ops (Schema Snapshot, Drift, .zqlpkg v1 Migration Package)
    // =========================================================================
    println!("\n[5] Operations: Schema Snapshot, Drift & .zqlpkg v1 Binary Package");

    let mut snap_samples = Vec::with_capacity(10);
    let mut last_snap_id = 0i64;
    for i in 0..10 {
        let t0 = Instant::now();
        let (snap_res, _) = services
            .ops
            .snapshots
            .capture(conn_id, "main", Some(&format!("snap-{i}")), "bench")
            .await
            .unwrap();
        snap_samples.push(t0.elapsed());
        last_snap_id = snap_res.snapshot.id;
    }
    summarize_latencies("SchemaSnapshot::capture (20 tables)", snap_samples, "");

    let mut drift_samples = Vec::with_capacity(10);
    for _ in 0..10 {
        let t0 = Instant::now();
        let drift = services
            .ops
            .snapshots
            .drift(conn_id, last_snap_id, "bench")
            .await
            .unwrap();
        assert_eq!(drift.diff.added_tables, 0);
        drift_samples.push(t0.elapsed());
    }
    summarize_latencies("SchemaSnapshot::drift (20 tables)", drift_samples, "");

    // .zqlpkg v1 binary write / verify / read for 50,000 rows x 6 cols
    let pkg_path = tmp_root.join("bench_50k.zqlpkg");
    let pkg_cols: Vec<String> = vec![
        "id".into(),
        "order_no".into(),
        "customer".into(),
        "amount".into(),
        "status".into(),
        "remark".into(),
    ];
    let pkg_rows: Vec<Vec<ZqlbCell>> = (0..50_000i64)
        .map(|i| {
            vec![
                ZqlbCell::Int64(i + 1),
                ZqlbCell::String(format!("ORD-2026-{i:08}")),
                ZqlbCell::String(format!("Customer_{}", i % 2000)),
                ZqlbCell::Double((i % 10_000) as f64 * 0.37 + 9.99),
                ZqlbCell::String("COMPLETED".into()),
                if i % 5 == 0 {
                    ZqlbCell::Null
                } else {
                    ZqlbCell::String(format!("payload-remark-entry-{i}"))
                },
            ]
        })
        .collect();

    let t_pkg_w = Instant::now();
    {
        let mut writer = ZqlPackageWriter::create(
            &pkg_path,
            DbType::Sqlite,
            Some("3.49".into()),
            Some("main".into()),
        )
        .unwrap();
        writer
            .write_schema(&PackageSchema {
                source_db_type: DbType::Sqlite,
                source_schema: Some("main".into()),
                tables: vec![],
            })
            .unwrap();
        writer
            .write_table_rows(
                "t001",
                Some("main".into()),
                "bench_orders",
                &pkg_cols,
                &pkg_rows,
            )
            .unwrap();
        writer.finish().unwrap();
    }
    let pkg_w_dt = t_pkg_w.elapsed();
    let pkg_size = std::fs::metadata(&pkg_path).unwrap().len();

    let t_pkg_v = Instant::now();
    let mut reader = ZqlPackageReader::open(&pkg_path).unwrap();
    reader.verify_checksums().unwrap();
    let pkg_v_dt = t_pkg_v.elapsed();

    let t_pkg_r = Instant::now();
    let read_back = reader.read_table_rows("t001").unwrap();
    let pkg_r_dt = t_pkg_r.elapsed();
    assert_eq!(read_back.len(), 50_000);

    println!(
        "{:44} | total={} | size={:.2} MiB | {:9.0} rows/s",
        ".zqlpkg v1 write (50k rows x 6 cols)",
        fmt_us(pkg_w_dt),
        pkg_size as f64 / 1048576.0,
        50_000.0 / pkg_w_dt.as_secs_f64()
    );
    println!(
        "{:44} | total={} | SHA-256 manifest + parts verified",
        ".zqlpkg v1 verify_checksums",
        fmt_us(pkg_v_dt)
    );
    println!(
        "{:44} | total={} | {:9.0} rows/s",
        ".zqlpkg v1 read_table_rows (50k rows)",
        fmt_us(pkg_r_dt),
        50_000.0 / pkg_r_dt.as_secs_f64()
    );

    // =========================================================================
    // 6. zql-server (Embedded Axum HTTP REST + Streamable HTTP MCP Load Test)
    // =========================================================================
    println!("\n[6] Embedded HTTP REST & MCP Server (Loopback 127.0.0.1)");

    let mut mcp_settings = services.store.get_mcp_settings().unwrap();
    mcp_settings.enabled = true;
    services.store.update_mcp_settings(&mcp_settings).unwrap();
    let created_agent = services
        .store
        .create_mcp_agent(
            "bench-agent",
            false,
            false,
            &[(conn_id, McpAccessLevel::ReadOnly)],
        )
        .unwrap();
    let mcp_key = created_agent.api_key;

    // 禁止基准任务从宿主环境继承外部告警目的地。
    store.configure_alerts(false, Default::default());
    let server_handle = ZqlServer::start_with_config(
        services.clone(),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        ZqlServerConfig::default(),
    )
    .await
    .unwrap();
    let base = server_handle.base_url().to_string();
    let client = Client::builder()
        .no_proxy()
        .pool_max_idle_per_host(32)
        .build()
        .unwrap();

    // 6.1 REST /api/system/info serial & 16-concurrency
    let mut info_serial = Vec::with_capacity(200);
    for _ in 0..200 {
        let t0 = Instant::now();
        let resp = client
            .get(format!("{base}/api/system/info"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let _ = resp.bytes().await.unwrap();
        info_serial.push(t0.elapsed());
    }
    summarize_latencies("HTTP GET /api/system/info (serial)", info_serial, "");

    {
        let c = client.clone();
        let u = format!("{base}/api/system/info");
        run_concurrent_http(
            "HTTP GET /api/system/info (c=16, n=1600)",
            16,
            100,
            move || {
                let c = c.clone();
                let u = u.clone();
                async move {
                    let r = c.get(&u).send().await.unwrap();
                    assert_eq!(r.status(), 200);
                    let _ = r.bytes().await.unwrap();
                }
            },
        )
        .await;
    }

    // 6.2 REST /api/sql/query (50 rows) serial & 16-concurrency
    let sql_body = json!({
        "connectionId": conn_id,
        "sql": "SELECT id, order_no, customer, amount, status FROM bench_orders ORDER BY id LIMIT 50",
        "maxRows": 50
    });
    let mut sql_serial = Vec::with_capacity(100);
    for _ in 0..100 {
        let t0 = Instant::now();
        let r = client
            .post(format!("{base}/api/sql/query"))
            .json(&sql_body)
            .send()
            .await
            .unwrap();
        check_sql_rows(r).await;
        sql_serial.push(t0.elapsed());
    }
    summarize_latencies("HTTP POST /api/sql/query 50 rows (serial)", sql_serial, "");

    {
        let c = client.clone();
        let u = format!("{base}/api/sql/query");
        let b = sql_body.clone();
        run_concurrent_http(
            "HTTP POST /api/sql/query 50r (c=16, n=800)",
            16,
            50,
            move || {
                let c = c.clone();
                let u = u.clone();
                let b = b.clone();
                async move {
                    let r = c.post(&u).json(&b).send().await.unwrap();
                    check_sql_rows(r).await;
                }
            },
        )
        .await;
    }

    // 6.3 REST /api/metadata/{id}/objects (cached) 16-concurrency
    {
        let c = client.clone();
        let u = format!("{base}/api/metadata/{conn_id}/objects");
        run_concurrent_http(
            "HTTP GET /api/metadata/objects (c=16,n=1600)",
            16,
            100,
            move || {
                let c = c.clone();
                let u = u.clone();
                async move {
                    let r = c.get(&u).send().await.unwrap();
                    assert_eq!(r.status(), 200);
                    let _ = r.bytes().await.unwrap();
                }
            },
        )
        .await;
    }

    // 6.4 MCP 并发共用一个会话。计时包含客户端 JSON 解码和业务结果校验。
    let init_resp = client
        .post(format!("{base}/mcp"))
        .header("Authorization", format!("Bearer {mcp_key}"))
        .json(&json!({"jsonrpc":"2.0","id":"init","method":"initialize","params":{}}))
        .send()
        .await
        .unwrap();
    assert_eq!(init_resp.status(), 200);
    let session_id = init_resp
        .headers()
        .get("mcp-session-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();

    let init = init_resp.json::<Value>().await.unwrap();
    assert_eq!(init["result"]["serverInfo"]["name"], "ZQL");

    let mcp_url = format!("{base}/mcp");
    let mcp_request = move |method: &'static str, params: Value| {
        // 服务端以会话和请求编号追踪执行与取消，并发时不可复用编号。
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let request = client
            .post(&mcp_url)
            .bearer_auth(&mcp_key)
            .header("Mcp-Session-Id", &session_id)
            .json(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        async move {
            let response = request.send().await.unwrap();
            assert_eq!(response.status(), 200);
            let mut body = response.json::<Value>().await.unwrap();
            assert_eq!(body["id"], id);
            assert!(body.get("error").is_none());
            body["result"].take()
        }
    };

    let list_request = mcp_request.clone();
    run_concurrent_http(
        "MCP POST /mcp tools/list (c=16, n=800)",
        16,
        50,
        move || {
            let response = list_request("tools/list", json!({}));
            async move {
                let result = response.await;
                let tools = result["tools"].as_array().unwrap();
                assert!(tools.iter().any(|t| t["name"] == "db_query"));
            }
        },
    )
    .await;

    let params = json!({
        "name": "db_query",
        "arguments":{
            "connectionId": conn_id,
            "query": "SELECT id, order_no, amount FROM bench_orders ORDER BY id LIMIT 20"
        }
    });
    let query = move || {
        let response = mcp_request("tools/call", params.clone());
        async move {
            let result = response.await;
            assert_eq!(result["isError"], false);
            assert_eq!(
                result["structuredContent"]["rows"]
                    .as_array()
                    .unwrap()
                    .len(),
                20
            );
        }
    };
    query().await;
    run_concurrent_http("MCP /mcp tools/call db_query (c=16,n=640)", 16, 40, query).await;

    server_handle.shutdown().await;
    assert!(!app_home.cli_endpoint_path().exists());
    drop((reader, services, store, audit_store));
    std::fs::remove_dir_all(&tmp_root).expect("清理基准临时目录");
    println!("\n基准完成，已清理临时目录。");
}

async fn check_sql_rows(response: reqwest::Response) {
    assert_eq!(response.status(), 200);
    let result = response.json::<Value>().await.unwrap();
    assert_eq!(result["rows"].as_array().unwrap().len(), 50);
}

async fn run_concurrent_http<F, Fut>(name: &str, concurrency: usize, per_worker: usize, make_req: F)
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = ()> + Send,
{
    let make_req = Arc::new(make_req);
    let wall_t0 = Instant::now();
    let mut handles = Vec::with_capacity(concurrency);
    for _ in 0..concurrency {
        let f = make_req.clone();
        handles.push(tokio::spawn(async move {
            let mut local = Vec::with_capacity(per_worker);
            for _ in 0..per_worker {
                let t0 = Instant::now();
                f().await;
                local.push(t0.elapsed());
            }
            local
        }));
    }
    let mut all = Vec::with_capacity(concurrency * per_worker);
    for h in handles {
        all.extend(h.await.unwrap());
    }
    let wall = wall_t0.elapsed();
    let total_reqs = all.len();
    let wall_qps = total_reqs as f64 / wall.as_secs_f64();
    all.sort_unstable();
    let p50 = percentile(&all, 50);
    let p95 = percentile(&all, 95);
    let p99 = percentile(&all, 99);
    let sum: Duration = all.iter().copied().sum();
    let mean = sum / (total_reqs as u32);
    println!(
        "{name:44} | n={total_reqs:5} | mean={} | p50={} | p95={} | p99={} | {:10.1} req/s (wall={})",
        fmt_us(mean),
        fmt_us(p50),
        fmt_us(p95),
        fmt_us(p99),
        wall_qps,
        fmt_us(wall)
    );
}
