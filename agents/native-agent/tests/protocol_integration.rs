use async_trait::async_trait;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use zql_native_agent::dm_backend::DmAgentBackend;
use zql_native_agent::h2_backend::H2AgentBackend;
use zql_native_agent::i18n::{self, Locale};
use zql_native_agent::oracle_backend::OracleAgentBackend;
use zql_native_agent::protocol::{
    CellValue, ColumnInfo, DatabaseServerInfo, ForeignKeyInfo, IndexInfo, OpenSessionRequest,
    QueryResponsePayload, RawObjectSummary, ResultColumn, ResultSetPayload, RoutineInvokeParams,
    RoutineInvokeResult, RoutineOutParam, RoutineParameterInfo, RpcError, RpcResult,
    UpdateResponsePayload,
};
use zql_native_agent::server::{AgentBackend, AgentDispatcher, AgentSessionHandle, serve_io};
use zql_native_agent::tns::{TNS_HEADER_LEN, TnsPacketType, read_tns_packet};

struct MockBackend;
struct MockSession {
    db_type: String,
}

#[async_trait]
impl AgentBackend for MockBackend {
    fn agent_name(&self) -> &'static str {
        "zql-agent-mock"
    }

    fn supported_db_types(&self) -> &'static [&'static str] {
        &["oracle", "dm", "h2"]
    }

    fn runtime_capabilities(&self) -> Value {
        json!({ "mock": true })
    }

    async fn open_session(&self, req: OpenSessionRequest) -> RpcResult<Arc<dyn AgentSessionHandle>> {
        Ok(Arc::new(MockSession {
            db_type: req.db_type,
        }))
    }
}

#[async_trait]
impl AgentSessionHandle for MockSession {
    async fn ping(&self) -> RpcResult<()> {
        Ok(())
    }

    async fn server_info(&self) -> RpcResult<DatabaseServerInfo> {
        Ok(DatabaseServerInfo {
            db_type: self.db_type.clone(),
            product_name: "MockDB".into(),
            product_version: "19c".into(),
            driver_name: "zql-agent-mock".into(),
            current_namespace: Some("HR".into()),
            current_user: Some("DEMO_USER".into()),
        })
    }

    async fn execute_query(
        &self,
        sql: &str,
        _params: &[CellValue],
        _max_rows: usize,
        _timeout_secs: u64,
        cancel: CancellationToken,
    ) -> RpcResult<QueryResponsePayload> {
        if sql.contains("WAIT_CANCEL") {
            tokio::select! {
                _ = cancel.cancelled() => return Err(RpcError::cancelled(i18n::sql_cancelled(i18n::current_locale()))),
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
            }
        }
        Ok(QueryResponsePayload {
            columns: vec![ResultColumn {
                key: "ID".into(),
                label: "ID".into(),
                type_name: Some("NUMBER".into()),
                nullable: false,
                source_table: Some("USERS".into()),
                source_column: Some("ID".into()),
                editable: false,
            }],
            rows: vec![vec![CellValue::Int(1)]],
            affected_rows: 0,
            has_more: false,
            warnings: vec!["sample warning".into()],
            extra_result_sets: vec![ResultSetPayload {
                name: None,
                columns: vec![ResultColumn {
                    key: "TOTAL".into(),
                    label: "TOTAL".into(),
                    type_name: Some("INTEGER".into()),
                    nullable: false,
                    source_table: None,
                    source_column: Some("TOTAL".into()),
                    editable: false,
                }],
                rows: vec![vec![CellValue::Int(42)]],
                affected_rows: 0,
                has_more: false,
                warnings: vec![],
            }],
        })
    }

    async fn execute_update(
        &self,
        _sql: &str,
        _params: &[CellValue],
        _timeout_secs: u64,
        _cancel: CancellationToken,
    ) -> RpcResult<UpdateResponsePayload> {
        Ok(UpdateResponsePayload {
            affected_rows: 3,
            warnings: vec![],
        })
    }

    async fn execute_batch(&self, _sql: &str) -> RpcResult<()> {
        Ok(())
    }

    async fn begin_transaction(&self) -> RpcResult<()> {
        Ok(())
    }

    async fn commit_transaction(&self) -> RpcResult<()> {
        Ok(())
    }

    async fn rollback_transaction(&self) -> RpcResult<()> {
        Ok(())
    }

    async fn current_namespace(&self) -> RpcResult<Option<String>> {
        Ok(Some("HR".into()))
    }

    async fn activate_namespace(&self, _namespace: &str) -> RpcResult<()> {
        Ok(())
    }

    async fn list_namespaces(&self) -> RpcResult<Vec<String>> {
        Ok(vec!["HR".into(), "SALES".into()])
    }

    async fn list_objects(&self, _namespace: Option<&str>) -> RpcResult<Vec<RawObjectSummary>> {
        Ok(vec![RawObjectSummary {
            schema_name: Some("HR".into()),
            name: "EMPLOYEES".into(),
            object_type: "TABLE".into(),
            remarks: Some("员工表".into()),
        }])
    }

    async fn inspect_columns(
        &self,
        _namespace: Option<&str>,
        _table: &str,
    ) -> RpcResult<Vec<ColumnInfo>> {
        Ok(vec![ColumnInfo {
            name: "EMP_ID".into(),
            type_name: "NUMBER".into(),
            column_size: Some(10),
            decimal_digits: Some(0),
            nullable: false,
            default_value: None,
            primary_key: true,
            auto_increment: false,
            remarks: Some("主键".into()),
            extra: None,
        }])
    }

    async fn inspect_indexes(
        &self,
        _namespace: Option<&str>,
        _table: &str,
    ) -> RpcResult<Vec<IndexInfo>> {
        Ok(vec![IndexInfo {
            name: "PK_EMPLOYEES".into(),
            unique: true,
            columns: vec!["EMP_ID".into()],
            index_type: Some("BTREE".into()),
            primary_key_backing: true,
        }])
    }

    async fn inspect_foreign_keys(
        &self,
        _namespace: Option<&str>,
        _table: &str,
    ) -> RpcResult<Vec<ForeignKeyInfo>> {
        Ok(vec![ForeignKeyInfo {
            name: Some("FK_EMP_DEPT".into()),
            column: "DEPT_ID".into(),
            referenced_schema: Some("HR".into()),
            referenced_table: "DEPARTMENTS".into(),
            referenced_column: "DEPT_ID".into(),
        }])
    }

    async fn inspect_ddl(
        &self,
        _namespace: Option<&str>,
        object_name: &str,
        _object_type: Option<&str>,
    ) -> RpcResult<Option<String>> {
        Ok(Some(format!("CREATE TABLE \"{object_name}\" (\"EMP_ID\" NUMBER PRIMARY KEY);")))
    }

    async fn invoke_routine(
        &self,
        req: &RoutineInvokeParams,
        _cancel: CancellationToken,
    ) -> RpcResult<RoutineInvokeResult> {
        Ok(RoutineInvokeResult {
            elapsed_ms: 5,
            return_value: if req.kind.eq_ignore_ascii_case("FUNCTION") {
                Some(CellValue::Int(100))
            } else {
                None
            },
            out_params: vec![RoutineOutParam {
                name: "p_status".into(),
                value: CellValue::String("OK".into()),
            }],
            result_sets: vec![ResultSetPayload {
                name: Some("p_cursor".into()),
                columns: vec![ResultColumn {
                    key: "EMP_ID".into(),
                    label: "EMP_ID".into(),
                    type_name: Some("NUMBER".into()),
                    nullable: false,
                    source_table: None,
                    source_column: Some("EMP_ID".into()),
                    editable: false,
                }],
                rows: vec![vec![CellValue::Int(7)]],
                affected_rows: 0,
                has_more: false,
                warnings: vec![],
            }],
            output_lines: vec!["DBMS_OUTPUT test line".into()],
            warnings: vec![],
            affected_rows: 0,
        })
    }

    async fn inspect_routine_parameters(
        &self,
        _kind: Option<&str>,
        _schema_name: Option<&str>,
        _name: &str,
        specific_name: Option<&str>,
    ) -> RpcResult<Vec<RoutineParameterInfo>> {
        let mut all = vec![
            RoutineParameterInfo {
                name: "p_id".into(),
                mode: "IN".into(),
                type_name: "NUMBER".into(),
                jdbc_type: 2,
                ordinal_position: 1,
                nullable: false,
                precision: Some(10),
                scale: Some(0),
                specific_name: Some("OV_1".into()),
                remarks: None,
            },
            RoutineParameterInfo {
                name: "p_cursor".into(),
                mode: "OUT".into(),
                type_name: "SYS_REFCURSOR".into(),
                jdbc_type: 2012,
                ordinal_position: 2,
                nullable: true,
                precision: None,
                scale: None,
                specific_name: Some("OV_1".into()),
                remarks: None,
            },
        ];
        if let Some(filter) = specific_name {
            all.retain(|p| p.specific_name.as_deref() == Some(filter));
        }
        Ok(all)
    }
}

#[tokio::test]
async fn full_jsonrpc_protocol_roundtrip_and_cancellation() {
    let (mut client_w, server_r) = tokio::io::duplex(64 * 1024);
    let (server_w, client_r) = tokio::io::duplex(64 * 1024);

    let srv_handle = tokio::spawn(async move {
        serve_io(Arc::new(MockBackend), BufReader::new(server_r), server_w)
            .await
            .unwrap();
    });

    let mut resp_lines = BufReader::new(client_r).lines();

    async fn rpc(
        w: &mut tokio::io::DuplexStream,
        r: &mut tokio::io::Lines<BufReader<tokio::io::DuplexStream>>,
        id: u64,
        method: &str,
        params: Value,
    ) -> Value {
        let line = format!(
            "{}\n",
            json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
        );
        w.write_all(line.as_bytes()).await.unwrap();
        w.flush().await.unwrap();
        let raw = r.next_line().await.unwrap().unwrap();
        serde_json::from_str(&raw).unwrap()
    }

    // 1. Sessionless ping
    let p0 = rpc(&mut client_w, &mut resp_lines, 1, "ping", json!({})).await;
    assert_eq!(p0["result"]["ok"], true);
    assert_eq!(p0["result"]["agent"], "zql-agent-mock");

    // 2. Open session (canonical + verify sessionId)
    let opened = rpc(
        &mut client_w,
        &mut resp_lines,
        2,
        "session.open",
        json!({
            "dbType": "oracle",
            "jdbcUrl": "jdbc:oracle:thin:@//localhost:1521/ORCLPDB1",
            "username": "demo",
            "password": "dummy-test-value"
        }),
    )
    .await;
    let sid = opened["result"]["sessionId"].as_str().unwrap().to_string();

    // 3. Query + multi-result set + warnings
    let q = rpc(
        &mut client_w,
        &mut resp_lines,
        3,
        "session.query",
        json!({ "sessionId": sid, "sql": "SELECT 1 FROM DUAL", "params": [], "maxRows": 100 }),
    )
    .await;
    assert_eq!(q["result"]["columns"][0]["sourceTable"], "USERS");
    assert_eq!(q["result"]["extraResultSets"][0]["rows"][0][0], 42);
    assert_eq!(q["result"]["warnings"][0], "sample warning");

    // 4. Short camelCase aliases (execute, beginTx, commit, inspectIndexes, inspectForeignKeys, inspectDdl)
    let upd = rpc(
        &mut client_w,
        &mut resp_lines,
        4,
        "execute",
        json!({ "sessionId": sid, "sql": "UPDATE t SET x = 1" }),
    )
    .await;
    assert_eq!(upd["result"]["affectedRows"], 3);

    assert_eq!(
        rpc(&mut client_w, &mut resp_lines, 5, "beginTx", json!({ "sessionId": sid })).await
            ["result"]["ok"],
        true
    );
    assert_eq!(
        rpc(&mut client_w, &mut resp_lines, 6, "commit", json!({ "sessionId": sid })).await
            ["result"]["ok"],
        true
    );
    assert_eq!(
        rpc(
            &mut client_w,
            &mut resp_lines,
            7,
            "inspectIndexes",
            json!({ "sessionId": sid, "namespace": "HR", "table": "EMPLOYEES" })
        )
        .await["result"]["indexes"][0]["name"],
        "PK_EMPLOYEES"
    );
    assert_eq!(
        rpc(
            &mut client_w,
            &mut resp_lines,
            8,
            "inspectForeignKeys",
            json!({ "sessionId": sid, "namespace": "HR", "table": "EMPLOYEES" })
        )
        .await["result"]["foreignKeys"][0]["referencedTable"],
        "DEPARTMENTS"
    );
    assert!(
        rpc(
            &mut client_w,
            &mut resp_lines,
            9,
            "inspectDdl",
            json!({ "sessionId": sid, "namespace": "HR", "objectName": "EMPLOYEES" })
        )
        .await["result"]["ddl"]
            .as_str()
            .unwrap()
            .contains("CREATE TABLE")
    );

    // 5. Routine parameter introspection + invocation
    let rparams = rpc(
        &mut client_w,
        &mut resp_lines,
        10,
        "session.inspect_routine_parameters",
        json!({ "sessionId": sid, "schemaName": "HR", "name": "GET_EMP", "specificName": "OV_1" }),
    )
    .await;
    assert_eq!(rparams["result"]["parameters"].as_array().unwrap().len(), 2);

    let rinv = rpc(
        &mut client_w,
        &mut resp_lines,
        11,
        "invokeRoutine",
        json!({
            "sessionId": sid,
            "kind": "PROCEDURE",
            "schemaName": "HR",
            "name": "GET_EMP",
            "params": [{ "name": "p_id", "mode": "IN", "value": 7 }]
        }),
    )
    .await;
    assert_eq!(rinv["result"]["outParams"][0]["value"], "OK");
    assert_eq!(rinv["result"]["resultSets"][0]["name"], "p_cursor");
    assert_eq!(rinv["result"]["outputLines"][0], "DBMS_OUTPUT test line");

    // 6. Concurrent cancellation
    let slow_frame = format!(
        "{}\n",
        json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "session.query",
            "params": { "sessionId": sid, "requestId": "req-slow-20", "sql": "SELECT WAIT_CANCEL" }
        })
    );
    client_w.write_all(slow_frame.as_bytes()).await.unwrap();
    client_w.flush().await.unwrap();

    tokio::time::sleep(Duration::from_millis(50)).await;
    let cancel_frame = format!(
        "{}\n",
        json!({
            "jsonrpc": "2.0",
            "id": 21,
            "method": "session.cancel",
            "params": { "sessionId": sid, "targetRequestId": "req-slow-20" }
        })
    );
    client_w.write_all(cancel_frame.as_bytes()).await.unwrap();
    client_w.flush().await.unwrap();

    let mut responses = Vec::new();
    for _ in 0..2 {
        let raw = resp_lines.next_line().await.unwrap().unwrap();
        responses.push(serde_json::from_str::<Value>(&raw).unwrap());
    }
    let cancel_resp = responses.iter().find(|v| v["id"] == 21).unwrap();
    assert_eq!(cancel_resp["result"]["cancelled"], true);
    let slow_resp = responses.iter().find(|v| v["id"] == 20).unwrap();
    assert_eq!(slow_resp["error"]["code"], -32009);
    assert_eq!(slow_resp["error"]["data"]["httpStatus"], 409);

    // 7. Close & shutdown
    let closed = rpc(
        &mut client_w,
        &mut resp_lines,
        30,
        "session.close",
        json!({ "sessionId": sid }),
    )
    .await;
    assert_eq!(closed["result"]["ok"], true);
    drop(client_w);
    srv_handle.await.unwrap();
}

#[tokio::test]
async fn oracle_dm_and_h2_backends_return_structured_diagnostics() {
    // Oracle backend probes live TNS listener and reports structured 501 when OCI is absent
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let tns_srv = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let req = read_tns_packet(&mut sock).await.unwrap();
        assert_eq!(req.packet_type, TnsPacketType::Connect);
        let accept_payload = [0x01, 0x3B, 0x00, 0x00, 0x20, 0x00];
        let len = (TNS_HEADER_LEN + accept_payload.len()) as u16;
        let mut resp = Vec::with_capacity(len as usize);
        resp.extend_from_slice(&len.to_be_bytes());
        resp.extend_from_slice(&0u16.to_be_bytes());
        resp.push(TnsPacketType::Accept as u8);
        resp.push(0);
        resp.extend_from_slice(&0u16.to_be_bytes());
        resp.extend_from_slice(&accept_payload);
        sock.write_all(&resp).await.unwrap();
    });

    let ora_disp = AgentDispatcher::with_default_locale(Arc::new(OracleAgentBackend::new()), Locale::En);
    let ping = ora_disp.dispatch("ping", json!({})).await.unwrap();
    assert_eq!(ping["agent"], "zql-agent-oracle");
    assert_eq!(ping["capabilities"]["tnsProbe"], true);

    // Without locale -> falls back to English
    let ora_err = ora_disp
        .dispatch(
            "session.open",
            json!({
                "dbType": "oracle",
                "jdbcUrl": format!("jdbc:oracle:thin:@//127.0.0.1:{port}/ORCLPDB1"),
                "username": "system",
                "password": "dummy-value",
                "connectTimeoutSecs": 3
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(ora_err.http_status, 501);
    assert_eq!(ora_err.code, -32001);
    assert!(ora_err.message.contains("TNS handshake succeeded"));
    tns_srv.await.unwrap();

    // DM8 backend returns structured 501 diagnostic across all 3 locales
    let dm_disp = AgentDispatcher::with_default_locale(Arc::new(DmAgentBackend::new()), Locale::En);
    let dm_ping = dm_disp.dispatch("ping", json!({})).await.unwrap();
    assert_eq!(dm_ping["agent"], "zql-agent-dm");
    let dm_err_en = dm_disp
        .dispatch(
            "session.open",
            json!({
                "dbType": "dm",
                "jdbcUrl": "jdbc:dm://127.0.0.1:59999/SYSDBA",
                "username": "SYSDBA",
                "password": "dummy-value",
                "connectTimeoutSecs": 1
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(dm_err_en.http_status, 501);
    assert!(dm_err_en.message.contains("DmJdbcDriver18.jar"));
    assert!(dm_err_en.message.contains("Dameng DM8"));

    let dm_err_zh_cn = dm_disp
        .dispatch(
            "session.open",
            json!({
                "dbType": "dm",
                "jdbcUrl": "jdbc:dm://127.0.0.1:59999/SYSDBA",
                "username": "SYSDBA",
                "password": "dummy-value",
                "connectTimeoutSecs": 1,
                "locale": "zh-CN"
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(dm_err_zh_cn.http_status, 501);
    assert!(dm_err_zh_cn.message.contains("达梦 DM8"));

    let dm_err_zh_tw = dm_disp
        .dispatch(
            "session.open",
            json!({
                "dbType": "dm",
                "jdbcUrl": "jdbc:dm://127.0.0.1:59999/SYSDBA",
                "username": "SYSDBA",
                "password": "dummy-value",
                "connectTimeoutSecs": 1,
                "locale": "zh-Hant-TW"
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(dm_err_zh_tw.http_status, 501);
    assert!(dm_err_zh_tw.message.contains("達夢 DM8"));

    // H2 backend gives clear embedded guidance in all 3 locales
    let h2_disp = AgentDispatcher::with_default_locale(Arc::new(H2AgentBackend::new()), Locale::En);
    let h2_ping = h2_disp.dispatch("ping", json!({})).await.unwrap();
    assert_eq!(h2_ping["agent"], "zql-agent-h2");
    assert_eq!(h2_ping["capabilities"]["pgWireLive"], cfg!(feature = "h2"));
    let h2_err_en = h2_disp
        .dispatch(
            "session.open",
            json!({
                "dbType": "h2",
                "jdbcUrl": "jdbc:h2:mem:testdb",
                "username": "sa",
                "password": ""
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(h2_err_en.http_status, 501);
    assert!(h2_err_en.message.contains("org.h2.tools.Server -pg"));
    assert!(h2_err_en.message.contains("embedded H2 URL"));

    let h2_err_zh_cn = h2_disp
        .dispatch(
            "session.open",
            json!({
                "dbType": "h2",
                "jdbcUrl": "jdbc:h2:mem:testdb",
                "username": "sa",
                "password": "",
                "locale": "zh_CN.UTF-8"
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(h2_err_zh_cn.http_status, 501);
    assert!(h2_err_zh_cn.message.contains("嵌入式 URL"));

    let h2_err_zh_tw = h2_disp
        .dispatch(
            "session.open",
            json!({
                "dbType": "h2",
                "jdbcUrl": "jdbc:h2:mem:testdb",
                "username": "sa",
                "password": "",
                "locale": "zh-TW"
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(h2_err_zh_tw.http_status, 501);
    assert!(h2_err_zh_tw.message.contains("內嵌式 URL"));
}

#[tokio::test]
async fn trilingual_session_locale_caching_and_per_request_override() {
    let disp = AgentDispatcher::with_default_locale(Arc::new(MockBackend), Locale::En);

    // 1. Default locale (en) when locale omitted
    let err_default = disp.dispatch("unknown.op", json!({})).await.unwrap_err();
    assert_eq!(err_default.code, -32601);
    assert!(err_default.message.contains("Unknown driver agent method"));

    // 2. Request-level locale in zh-CN, zh-TW, and unsupported tag fallback -> en
    let err_cn = disp
        .dispatch("unknown.op", json!({ "locale": "zh-CN" }))
        .await
        .unwrap_err();
    assert!(err_cn.message.contains("未知的驱动代理方法"));

    let err_tw = disp
        .dispatch("unknown.op", json!({ "locale": "zh-HK" }))
        .await
        .unwrap_err();
    assert!(err_tw.message.contains("未知的驅動程式代理方法"));

    let err_ja_fallback = disp
        .dispatch("unknown.op", json!({ "locale": "ja-JP" }))
        .await
        .unwrap_err();
    assert!(err_ja_fallback.message.contains("Unknown driver agent method"));

    // 3. Session-level locale cached during session.open (zh-TW)
    let opened = disp
        .dispatch(
            "session.open",
            json!({
                "dbType": "oracle",
                "jdbcUrl": "jdbc:oracle:thin:@//localhost:1521/ORCL",
                "locale": "zh-TW"
            }),
        )
        .await
        .unwrap();
    let sid = opened["sessionId"].as_str().unwrap().to_string();

    // Subsequent call without locale inherits cached zh-TW
    let err_inherited = disp
        .dispatch("session.inspect_routine_parameters", json!({ "sessionId": sid }))
        .await
        .unwrap_err();
    assert_eq!(err_inherited.code, -32602);
    assert!(err_inherited.message.contains("常式名稱 name 不可為空"));

    // Per-request locale override (zh-CN) does not mutate cached session locale
    let err_override = disp
        .dispatch(
            "session.inspect_routine_parameters",
            json!({ "sessionId": sid, "locale": "zh-CN" }),
        )
        .await
        .unwrap_err();
    assert!(err_override.message.contains("例程名称 name 不能为空"));

    // Next call without locale still uses cached zh-TW
    let err_still_tw = disp
        .dispatch("session.inspect_routine_parameters", json!({ "sessionId": sid }))
        .await
        .unwrap_err();
    assert!(err_still_tw.message.contains("常式名稱 name 不可為空"));

    // Non-string or null locale is gracefully ignored (100% backward compatible)
    let err_null_locale = disp
        .dispatch(
            "session.inspect_routine_parameters",
            json!({ "sessionId": sid, "locale": null }),
        )
        .await
        .unwrap_err();
    assert!(err_null_locale.message.contains("常式名稱 name 不可為空"));

    // 4. Top-level locale and invalid JSON parse error via handle_line
    let bad_json_tw = AgentDispatcher::with_default_locale(Arc::new(MockBackend), Locale::ZhTw)
        .handle_line("{bad-json")
        .await;
    assert_eq!(bad_json_tw["error"]["code"], -32602);
    assert!(
        bad_json_tw["error"]["message"]
            .as_str()
            .unwrap()
            .contains("無法解析 JSON-RPC 2.0 請求")
    );

    let top_level_resp = disp
        .handle_line(r#"{"jsonrpc":"2.0","id":99,"method":"unknown.op","locale":"zh-TW","params":{}}"#)
        .await;
    assert_eq!(top_level_resp["error"]["code"], -32601);
    assert!(
        top_level_resp["error"]["message"]
            .as_str()
            .unwrap()
            .contains("未知的驅動程式代理方法")
    );

    // 5. Oracle TNS handshake diagnostics in zh-CN & zh-TW
    for (tag, expected_fragment) in [
        ("zh-CN", "TNS 握手成功"),
        ("zh-TW", "TNS 交握成功"),
        ("en", "TNS handshake succeeded"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let _ = read_tns_packet(&mut sock).await.unwrap();
            let accept_payload = [0x01, 0x3B, 0x00, 0x00, 0x20, 0x00];
            let len = (TNS_HEADER_LEN + accept_payload.len()) as u16;
            let mut resp = Vec::with_capacity(len as usize);
            resp.extend_from_slice(&len.to_be_bytes());
            resp.extend_from_slice(&0u16.to_be_bytes());
            resp.push(TnsPacketType::Accept as u8);
            resp.push(0);
            resp.extend_from_slice(&0u16.to_be_bytes());
            resp.extend_from_slice(&accept_payload);
            sock.write_all(&resp).await.unwrap();
        });
        let ora = AgentDispatcher::with_default_locale(Arc::new(OracleAgentBackend::new()), Locale::En);
        let err = ora
            .dispatch(
                "session.open",
                json!({
                    "dbType": "oceanbase-oracle",
                    "jdbcUrl": format!("jdbc:oracle:thin:@//127.0.0.1:{port}/ORCL"),
                    "locale": tag,
                    "connectTimeoutSecs": 3
                }),
            )
            .await
            .unwrap_err();
        assert_eq!(err.http_status, 501);
        assert!(
            err.message.contains(expected_fragment),
            "tag={tag}, msg={}",
            err.message
        );
        srv.await.unwrap();
    }
}

#[cfg(not(feature = "h2"))]
#[tokio::test]
async fn h2_pg_wire_returns_trilingual_501_when_h2_feature_disabled() {
    let h2_disp = AgentDispatcher::with_default_locale(Arc::new(H2AgentBackend::new()), Locale::En);
    for (tag, expected) in [
        ("en", "built without the `h2`"),
        ("zh-CN", "未启用 `h2`"),
        ("zh-TW", "未啟用 `h2`"),
    ] {
        let err = h2_disp
            .dispatch(
                "session.open",
                json!({
                    "dbType": "h2",
                    "jdbcUrl": "jdbc:h2:pg://127.0.0.1:5435/test",
                    "locale": tag
                }),
            )
            .await
            .unwrap_err();
        assert_eq!(err.http_status, 501);
        assert!(err.message.contains(expected), "tag={tag}, msg={}", err.message);
    }
}

#[test]
fn single_binary_cli_routing_supports_subcommands_flags_and_argv0_symlinks() {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    let bin = env!("CARGO_BIN_EXE_zql-native-agent");

    fn ping_process(program: &std::path::Path, args: &[&str]) -> Value {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn zql-native-agent");
        {
            let mut stdin = child.stdin.take().unwrap();
            stdin
                .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\",\"params\":{}}\n")
                .unwrap();
        }
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "process exited with {} (stderr: {})",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        let first = stdout.lines().next().expect("jsonrpc response line");
        serde_json::from_str(first).unwrap()
    }

    // 1. Explicit subcommands and --backend flag
    for (args, expected_agent) in [
        (&["oracle"][..], "zql-agent-oracle"),
        (&["dm"][..], "zql-agent-dm"),
        (&["h2"][..], "zql-agent-h2"),
        (&["--backend", "oracle"][..], "zql-agent-oracle"),
        (&["--backend=dm"][..], "zql-agent-dm"),
        (&["-b", "h2"][..], "zql-agent-h2"),
    ] {
        let resp = ping_process(std::path::Path::new(bin), args);
        assert_eq!(resp["result"]["ok"], true);
        assert_eq!(resp["result"]["agent"], expected_agent);
        assert_eq!(resp["result"]["protocolVersion"], "2.0");
    }

    // 2. --help / --version exit 0; bare invocation without argv[0] match exits 2
    let help = Command::new(bin).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("zql-native-agent"));

    let ver = Command::new(bin).arg("--version").output().unwrap();
    assert!(ver.status.success());
    assert!(String::from_utf8_lossy(&ver.stdout).contains("zql-native-agent"));

    let missing = Command::new(bin).output().unwrap();
    assert_eq!(missing.status.code(), Some(2));

    // 3. Unix argv[0] symlink dispatch (exact sidecar discovery contract used by zql-engine)
    #[cfg(unix)]
    {
        let tmp = std::env::temp_dir().join(format!(
            "zql-native-agent-symlink-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        for link_name in ["zql-agent-oracle", "zql-agent-dm", "zql-agent-h2"] {
            let link_path = tmp.join(link_name);
            std::os::unix::fs::symlink(bin, &link_path).unwrap();
            let resp = ping_process(&link_path, &[]);
            assert_eq!(resp["result"]["ok"], true);
            assert_eq!(resp["result"]["agent"], link_name);
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

#[tokio::test]
async fn dispatcher_cleans_active_cancels_on_drop_and_cancels_on_session_close() {
    let disp = Arc::new(AgentDispatcher::with_default_locale(
        Arc::new(MockBackend),
        Locale::En,
    ));
    let opened = disp
        .dispatch(
            "session.open",
            json!({
                "dbType": "oracle",
                "jdbcUrl": "jdbc:oracle:thin:@//localhost:1521/ORCL"
            }),
        )
        .await
        .unwrap();
    let sid = opened["sessionId"].as_str().unwrap().to_string();

    // 1. Dropping an in-flight request future must immediately clean up active_cancels via RAII guard
    let disp_drop = disp.clone();
    let sid_drop = sid.clone();
    let handle = tokio::spawn(async move {
        let _ = disp_drop
            .dispatch(
                "session.query",
                json!({
                    "sessionId": sid_drop,
                    "requestId": "req-abort-1",
                    "sql": "SELECT WAIT_CANCEL"
                }),
            )
            .await;
    });
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(disp.active_cancel_count(), 1);
    handle.abort();
    let _ = handle.await;
    assert_eq!(disp.active_cancel_count(), 0);

    // 2. Closing a session must cancel in-flight requests on that session
    let disp_close = disp.clone();
    let sid_close = sid.clone();
    let slow_task = tokio::spawn(async move {
        disp_close
            .dispatch(
                "session.query",
                json!({
                    "sessionId": sid_close,
                    "requestId": "req-close-1",
                    "sql": "SELECT WAIT_CANCEL"
                }),
            )
            .await
    });
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(disp.active_cancel_count(), 1);

    let close_res = disp
        .dispatch("session.close", json!({ "sessionId": sid }))
        .await
        .unwrap();
    assert_eq!(close_res["ok"], true);

    let slow_err = slow_task.await.unwrap().unwrap_err();
    assert_eq!(slow_err.code, -32009);
    assert_eq!(slow_err.http_status, 409);
    assert_eq!(disp.active_cancel_count(), 0);
}

#[tokio::test]
async fn backend_capabilities_are_honest_and_h2_rejects_unsupported_tls_mode() {
    let ora = AgentDispatcher::with_default_locale(Arc::new(OracleAgentBackend::new()), Locale::En);
    let ora_ping = ora.dispatch("ping", json!({})).await.unwrap();
    assert_eq!(ora_ping["capabilities"]["multiResultSet"], false);
    assert_eq!(ora_ping["capabilities"]["dbmsOutput"], false);
    assert_eq!(
        ora_ping["capabilities"]["invokeRoutine"],
        cfg!(feature = "oci")
    );

    let dm = AgentDispatcher::with_default_locale(Arc::new(DmAgentBackend::new()), Locale::En);
    let dm_ping = dm.dispatch("ping", json!({})).await.unwrap();
    assert_eq!(dm_ping["capabilities"]["multiResultSet"], false);
    assert_eq!(dm_ping["capabilities"]["inspectRoutineParameters"], false);
    assert_eq!(
        dm_ping["capabilities"]["invokeRoutine"],
        cfg!(feature = "dpi")
    );

    let h2 = AgentDispatcher::with_default_locale(Arc::new(H2AgentBackend::new()), Locale::En);
    let h2_ping = h2.dispatch("ping", json!({})).await.unwrap();
    assert_eq!(h2_ping["capabilities"]["multiResultSet"], false);

    let tls_err = h2
        .dispatch(
            "session.open",
            json!({
                "dbType": "h2",
                "jdbcUrl": "jdbc:postgresql://127.0.0.1:5435/demo?sslmode=require",
                "username": "sa",
                "password": ""
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(tls_err.http_status, 501);
    assert_eq!(tls_err.code, -32001);
    assert!(tls_err.message.contains("TLS"), "msg={}", tls_err.message);
}
