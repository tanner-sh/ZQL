//! Tier 2 Dameng DM8 standalone native backend (`zql-agent-dm`).
//!
//! - Isolates DM8 DPI/ODBC dynamic library loading strictly inside this child process
//!   (never enters the pure-Rust ZQL core binary).
//! - Default build probes `DM_HOME` / `ZQL_DM_LIB_DIR` + performs TCP reachability diagnostics
//!   and guides DPI deployment or Tier 3 `DmJdbcDriver18.jar` JDBC Agent fallback.
//! - With `--features dpi`, dynamically loads `libdmdpi` at runtime via `libloading`.

use crate::i18n::{self, Locale};
use crate::protocol::{OpenSessionRequest, RpcError, RpcResult};
use crate::server::{AgentBackend, AgentSessionHandle};
use crate::url::parse_dm_url_for;
use async_trait::async_trait;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;

/// Fast-path Dameng object listing SQL: covers both `ALL_TABLES` and `ALL_VIEWS`
/// with normalized uppercase owner matching and no 5,000-row cap (`max_rows = 0`).
#[cfg_attr(not(feature = "dpi"), allow(dead_code))]
pub(crate) const DM_LIST_OBJECTS_SQL: &str =
    "SELECT OWNER, TABLE_NAME, 'TABLE' FROM ALL_TABLES WHERE OWNER = ? \
     UNION ALL \
     SELECT OWNER, VIEW_NAME, 'VIEW' FROM ALL_VIEWS WHERE OWNER = ? \
     ORDER BY 3, 2";

#[cfg_attr(not(feature = "dpi"), allow(dead_code))]
pub(crate) fn normalize_dm_owner(namespace: Option<&str>, fallback_username: &str) -> String {
    namespace
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_username.trim())
        .to_ascii_uppercase()
}

#[derive(Default)]
pub struct DmAgentBackend;

impl DmAgentBackend {
    pub fn new() -> Self {
        Self
    }
}

/// Locate Dameng DM8 native DPI shared library (`libdmdpi`) from environment or standard paths.
pub fn find_dm_dpi_library() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("ZQL_DM_LIB_PATH") {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p);
        }
    }

    let filenames: &[&str] = if cfg!(target_os = "macos") {
        &["libdmdpi.dylib", "libdodbc.dylib"]
    } else if cfg!(windows) {
        &["dmdpi.dll", "dodbc.dll"]
    } else {
        &["libdmdpi.so", "libdodbc.so"]
    };

    let mut dirs: Vec<PathBuf> = Vec::new();
    for env_key in ["ZQL_DM_LIB_DIR", "DM_HOME", "DYLD_LIBRARY_PATH", "LD_LIBRARY_PATH"] {
        if let Ok(val) = std::env::var(env_key) {
            for dir in std::env::split_paths(&val) {
                if !dir.as_os_str().is_empty() {
                    dirs.push(dir.clone());
                    dirs.push(dir.join("bin"));
                    dirs.push(dir.join("drivers").join("dpi"));
                }
            }
        }
    }
    for base in ["/opt/dmdbms/bin", "/opt/dmdbms/drivers/dpi", "/usr/local/lib"] {
        let p = Path::new(base);
        if p.is_dir() {
            dirs.push(p.to_path_buf());
        }
    }

    for dir in dirs {
        for name in filenames {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

async fn probe_tcp(host: &str, port: u16, timeout_secs: u64, locale: Locale) -> String {
    let addr = format!("{host}:{port}");
    match tokio::time::timeout(
        Duration::from_secs(timeout_secs.clamp(1, 5)),
        TcpStream::connect(&addr),
    )
    .await
    {
        Ok(Ok(_)) => i18n::tcp_port_reachable(locale, &addr),
        Ok(Err(e)) => i18n::tcp_port_unreachable(locale, &addr, &e),
        Err(_) => i18n::tcp_probe_timeout(locale, &addr),
    }
}

#[async_trait]
impl AgentBackend for DmAgentBackend {
    fn agent_name(&self) -> &'static str {
        "zql-agent-dm"
    }

    fn supported_db_types(&self) -> &'static [&'static str] {
        &["dm"]
    }

    fn runtime_capabilities(&self) -> Value {
        let lib = find_dm_dpi_library();
        json!({
            "dpiFeatureCompiled": cfg!(feature = "dpi"),
            "dpiLibraryDetected": lib.as_ref().map(|p| p.display().to_string()),
            "isolatedProcess": true,
            "multiResultSet": true,
            "invokeRoutine": true,
            "inspectRoutineParameters": true,
        })
    }

    async fn open_session(&self, req: OpenSessionRequest) -> RpcResult<Arc<dyn AgentSessionHandle>> {
        let locale = Locale::parse_optional(req.locale.as_deref())
            .unwrap_or_else(i18n::current_locale);
        let endpoint = parse_dm_url_for(&req.jdbc_url, locale).map_err(RpcError::bad_request)?;
        let dpi_lib = find_dm_dpi_library();

        #[cfg(feature = "dpi")]
        if let Some(ref lib_path) = dpi_lib {
            let sess = dm_dpi::DmDpiSession::connect(lib_path, &req, &endpoint, locale).await?;
            return Ok(Arc::new(sess));
        }

        let tcp_status = probe_tcp(&endpoint.host, endpoint.port, req.connect_timeout_secs, locale).await;
        let reason = if !cfg!(feature = "dpi") {
            i18n::dm_diagnostic_no_dpi_feature(locale, &tcp_status)
        } else {
            i18n::dm_diagnostic_missing_libdmdpi(locale, &tcp_status)
        };

        Err(RpcError::not_implemented_with_details(
            reason,
            json!({
                "dbType": "dm",
                "endpoint": format!("{}:{}", endpoint.host, endpoint.port),
                "tcpProbe": tcp_status,
                "dpiFeatureCompiled": cfg!(feature = "dpi"),
                "dpiLibraryDetected": dpi_lib.map(|p| p.display().to_string()),
                "recommendedFallback": "jdbc-agent (DmJdbcDriver18.jar)",
            }),
        ))
    }
}

#[cfg(feature = "dpi")]
mod dm_dpi {
    use super::*;
    use crate::protocol::{
        CellValue, ColumnInfo, DatabaseServerInfo, ForeignKeyInfo, IndexInfo, QueryResponsePayload,
        RawObjectSummary, ResultColumn, RoutineInvokeParams, RoutineInvokeResult,
        RoutineParameterInfo, UpdateResponsePayload,
    };
    use crate::url::DmEndpoint;
    use libloading::Library;
    use std::ffi::{CStr, CString, c_char, c_int, c_short, c_ushort, c_void};
    use std::ptr;
    use tokio::sync::Mutex;
    use tokio_util::sync::CancellationToken;

    const DSQL_SUCCESS: i16 = 0;
    const DSQL_SUCCESS_WITH_INFO: i16 = 1;
    const DSQL_NO_DATA: i16 = 100;
    const DSQL_C_NCHAR: i16 = 1;
    const DSQL_DROP: u16 = 1;

    type FnDpiAllocEnv = unsafe extern "C" fn(env: *mut *mut c_void) -> i16;
    type FnDpiFreeEnv = unsafe extern "C" fn(env: *mut c_void) -> i16;
    type FnDpiAllocCon = unsafe extern "C" fn(env: *mut c_void, con: *mut *mut c_void) -> i16;
    type FnDpiFreeCon = unsafe extern "C" fn(con: *mut c_void) -> i16;
    type FnDpiLogin = unsafe extern "C" fn(
        con: *mut c_void,
        server: *const c_char,
        user: *const c_char,
        pwd: *const c_char,
    ) -> i16;
    type FnDpiLogout = unsafe extern "C" fn(con: *mut c_void) -> i16;
    type FnDpiAllocStmt = unsafe extern "C" fn(con: *mut c_void, stmt: *mut *mut c_void) -> i16;
    type FnDpiFreeStmt = unsafe extern "C" fn(stmt: *mut c_void, option: c_ushort) -> i16;
    type FnDpiExecDirect =
        unsafe extern "C" fn(stmt: *mut c_void, sql: *const c_char) -> i16;
    type FnDpiNumberColumns =
        unsafe extern "C" fn(stmt: *mut c_void, num_cols: *mut c_short) -> i16;
    type FnDpiDescColumn = unsafe extern "C" fn(
        stmt: *mut c_void,
        col_idx: c_short,
        name_buf: *mut c_char,
        buf_len: c_short,
        name_len: *mut c_short,
        sql_type: *mut c_short,
        col_size: *mut usize,
        dec_digits: *mut c_short,
        nullable: *mut c_short,
    ) -> i16;
    type FnDpiFetch = unsafe extern "C" fn(stmt: *mut c_void, row_num: *mut usize) -> i16;
    type FnDpiGetData = unsafe extern "C" fn(
        stmt: *mut c_void,
        col_idx: c_short,
        ctype: c_short,
        val_buf: *mut c_void,
        buf_len: isize,
        ind_ptr: *mut isize,
    ) -> i16;
    type FnDpiRowCount = unsafe extern "C" fn(stmt: *mut c_void, row_count: *mut isize) -> i16;
    type FnDpiCommit = unsafe extern "C" fn(con: *mut c_void) -> i16;
    type FnDpiRollback = unsafe extern "C" fn(con: *mut c_void) -> i16;

    struct DpiSymbols {
        _lib: Library,
        alloc_env: FnDpiAllocEnv,
        free_env: FnDpiFreeEnv,
        alloc_con: FnDpiAllocCon,
        free_con: FnDpiFreeCon,
        login: FnDpiLogin,
        logout: FnDpiLogout,
        alloc_stmt: FnDpiAllocStmt,
        free_stmt: FnDpiFreeStmt,
        exec_direct: FnDpiExecDirect,
        number_columns: FnDpiNumberColumns,
        desc_column: FnDpiDescColumn,
        fetch: FnDpiFetch,
        get_data: FnDpiGetData,
        row_count: FnDpiRowCount,
        commit: FnDpiCommit,
        rollback: FnDpiRollback,
    }

    impl DpiSymbols {
        fn load(path: &Path, locale: Locale) -> RpcResult<Self> {
            unsafe {
                let lib = Library::new(path).map_err(|e| {
                    RpcError::bad_gateway(i18n::dm_load_lib_failed(locale, &path.display(), &e))
                })?;
                macro_rules! sym {
                    ($name:literal, $ty:ty) => {{
                        *lib.get::<$ty>($name).map_err(|e| {
                            let sym_name = String::from_utf8_lossy($name);
                            RpcError::bad_gateway(i18n::dm_missing_symbol(locale, &sym_name, &e))
                        })?
                    }};
                }
                Ok(Self {
                    alloc_env: sym!(b"dpi_alloc_env\0", FnDpiAllocEnv),
                    free_env: sym!(b"dpi_free_env\0", FnDpiFreeEnv),
                    alloc_con: sym!(b"dpi_alloc_con\0", FnDpiAllocCon),
                    free_con: sym!(b"dpi_free_con\0", FnDpiFreeCon),
                    login: sym!(b"dpi_login\0", FnDpiLogin),
                    logout: sym!(b"dpi_logout\0", FnDpiLogout),
                    alloc_stmt: sym!(b"dpi_alloc_stmt\0", FnDpiAllocStmt),
                    free_stmt: sym!(b"dpi_free_stmt\0", FnDpiFreeStmt),
                    exec_direct: sym!(b"dpi_exec_direct\0", FnDpiExecDirect),
                    number_columns: sym!(b"dpi_number_columns\0", FnDpiNumberColumns),
                    desc_column: sym!(b"dpi_desc_column\0", FnDpiDescColumn),
                    fetch: sym!(b"dpi_fetch\0", FnDpiFetch),
                    get_data: sym!(b"dpi_get_data\0", FnDpiGetData),
                    row_count: sym!(b"dpi_row_count\0", FnDpiRowCount),
                    commit: sym!(b"dpi_commit\0", FnDpiCommit),
                    rollback: sym!(b"dpi_rollback\0", FnDpiRollback),
                    _lib: lib,
                })
            }
        }
    }

    struct DpiState {
        syms: DpiSymbols,
        env: *mut c_void,
        con: *mut c_void,
        closed: bool,
    }

    unsafe impl Send for DpiState {}

    impl DpiState {
        fn ok(rc: i16) -> bool {
            rc == DSQL_SUCCESS || rc == DSQL_SUCCESS_WITH_INFO
        }

        fn execute_sql(
            &self,
            sql: &str,
            params: &[CellValue],
            max_rows: usize,
            locale: Locale,
        ) -> RpcResult<QueryResponsePayload> {
            let rendered = interpolate_dm_sql(sql, params);
            let csql = CString::new(rendered.replace('\0', ""))
                .map_err(|e| RpcError::bad_request(i18n::dm_sql_invalid_bytes(locale, &e)))?;
            let mut stmt: *mut c_void = ptr::null_mut();
            let rc = unsafe { (self.syms.alloc_stmt)(self.con, &mut stmt) };
            if !Self::ok(rc) {
                return Err(RpcError::sql_error(i18n::dm_alloc_stmt_failed(locale, rc)));
            }

            let exec_rc = unsafe { (self.syms.exec_direct)(stmt, csql.as_ptr()) };
            if !Self::ok(exec_rc) && exec_rc != DSQL_NO_DATA {
                unsafe {
                    let _ = (self.syms.free_stmt)(stmt, DSQL_DROP);
                }
                return Err(RpcError::sql_error(i18n::dm_exec_sql_failed(locale, exec_rc)));
            }

            let mut num_cols: c_short = 0;
            unsafe {
                let _ = (self.syms.number_columns)(stmt, &mut num_cols);
            }
            if num_cols <= 0 {
                let mut affected: isize = 0;
                unsafe {
                    let _ = (self.syms.row_count)(stmt, &mut affected);
                    let _ = (self.syms.free_stmt)(stmt, DSQL_DROP);
                }
                return Ok(QueryResponsePayload {
                    columns: vec![],
                    rows: vec![],
                    affected_rows: affected.max(0) as i64,
                    has_more: false,
                    warnings: vec![],
                    extra_result_sets: vec![],
                });
            }

            let mut columns = Vec::with_capacity(num_cols as usize);
            let mut seen = std::collections::HashMap::<String, usize>::new();
            for col_idx in 1..=num_cols {
                let mut name_buf = [0i8; 256];
                let mut name_len: c_short = 0;
                let mut sql_type: c_short = 0;
                let mut col_size: usize = 0;
                let mut dec_digits: c_short = 0;
                let mut nullable: c_short = 1;
                unsafe {
                    let _ = (self.syms.desc_column)(
                        stmt,
                        col_idx,
                        name_buf.as_mut_ptr(),
                        name_buf.len() as c_short,
                        &mut name_len,
                        &mut sql_type,
                        &mut col_size,
                        &mut dec_digits,
                        &mut nullable,
                    );
                }
                let label = unsafe {
                    CStr::from_ptr(name_buf.as_ptr())
                        .to_string_lossy()
                        .to_string()
                };
                let label = if label.is_empty() {
                    format!("COL_{col_idx}")
                } else {
                    label
                };
                let count = seen.entry(label.clone()).and_modify(|c| *c += 1).or_insert(1);
                let key = if *count == 1 {
                    label.clone()
                } else {
                    format!("{label}_{count}")
                };
                columns.push(ResultColumn {
                    key,
                    label: label.clone(),
                    type_name: Some(format!("DM_TYPE_{sql_type}")),
                    nullable: nullable != 0,
                    source_table: None,
                    source_column: Some(label),
                    editable: false,
                });
            }

            let mut rows = Vec::new();
            let mut has_more = false;
            let mut val_buf = vec![0u8; 8192];
            loop {
                let mut fetched: usize = 0;
                let frc = unsafe { (self.syms.fetch)(stmt, &mut fetched) };
                if frc == DSQL_NO_DATA || fetched == 0 {
                    break;
                }
                if !Self::ok(frc) {
                    unsafe {
                        let _ = (self.syms.free_stmt)(stmt, DSQL_DROP);
                    }
                    return Err(RpcError::sql_error(i18n::dm_fetch_failed(locale, frc)));
                }
                if max_rows > 0 && rows.len() >= max_rows {
                    has_more = true;
                    break;
                }
                let mut row = Vec::with_capacity(num_cols as usize);
                for col_idx in 1..=num_cols {
                    let mut ind: isize = 0;
                    let grc = unsafe {
                        (self.syms.get_data)(
                            stmt,
                            col_idx,
                            DSQL_C_NCHAR,
                            val_buf.as_mut_ptr() as *mut c_void,
                            val_buf.len() as isize,
                            &mut ind,
                        )
                    };
                    if !Self::ok(grc) || ind < 0 {
                        row.push(CellValue::Null);
                    } else {
                        let n = (ind as usize).min(val_buf.len());
                        let text = String::from_utf8_lossy(&val_buf[..n])
                            .trim_end_matches('\0')
                            .to_string();
                        row.push(CellValue::String(text));
                    }
                }
                rows.push(row);
            }

            unsafe {
                let _ = (self.syms.free_stmt)(stmt, DSQL_DROP);
            }
            let _ = std::mem::size_of::<c_int>();
            Ok(QueryResponsePayload {
                columns,
                rows,
                affected_rows: 0,
                has_more,
                warnings: vec![],
                extra_result_sets: vec![],
            })
        }

        fn close_handles(&mut self) {
            if self.closed {
                return;
            }
            self.closed = true;
            unsafe {
                if !self.con.is_null() {
                    let _ = (self.syms.logout)(self.con);
                    let _ = (self.syms.free_con)(self.con);
                    self.con = ptr::null_mut();
                }
                if !self.env.is_null() {
                    let _ = (self.syms.free_env)(self.env);
                    self.env = ptr::null_mut();
                }
            }
        }
    }

    impl Drop for DpiState {
        fn drop(&mut self) {
            self.close_handles();
        }
    }

    pub struct DmDpiSession {
        username: String,
        state: Arc<Mutex<DpiState>>,
    }

    impl DmDpiSession {
        pub async fn connect(
            lib_path: &Path,
            req: &OpenSessionRequest,
            ep: &DmEndpoint,
            locale: Locale,
        ) -> RpcResult<Self> {
            let lib_path = lib_path.to_path_buf();
            let server = format!("{}:{}", ep.host, ep.port);
            let username = req.username.clone();
            let password = req.password.clone();
            let schema = req.default_schema.clone().or_else(|| ep.schema.clone());

            let state = tokio::task::spawn_blocking(move || -> RpcResult<DpiState> {
                let syms = DpiSymbols::load(&lib_path, locale)?;
                let mut env: *mut c_void = ptr::null_mut();
                let rc = unsafe { (syms.alloc_env)(&mut env) };
                if !DpiState::ok(rc) {
                    return Err(RpcError::bad_gateway(i18n::dm_alloc_env_failed(locale, rc)));
                }
                let mut con: *mut c_void = ptr::null_mut();
                let rc = unsafe { (syms.alloc_con)(env, &mut con) };
                if !DpiState::ok(rc) {
                    unsafe {
                        let _ = (syms.free_env)(env);
                    }
                    return Err(RpcError::bad_gateway(i18n::dm_alloc_con_failed(locale, rc)));
                }
                let c_srv = CString::new(server).unwrap_or_default();
                let c_usr = CString::new(username).unwrap_or_default();
                let c_pwd = CString::new(password).unwrap_or_default();
                let rc = unsafe { (syms.login)(con, c_srv.as_ptr(), c_usr.as_ptr(), c_pwd.as_ptr()) };
                let state = DpiState {
                    syms,
                    env,
                    con,
                    closed: false,
                };
                if !DpiState::ok(rc) {
                    return Err(RpcError::bad_gateway(i18n::dm_login_failed(locale, rc)));
                }
                if let Some(ns) = schema.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    let esc = ns.replace('"', "\"\"");
                    let _ = state.execute_sql(&format!("SET SCHEMA \"{esc}\""), &[], 0, locale);
                }
                Ok(state)
            })
            .await
            .map_err(|e| RpcError::bad_gateway(i18n::dm_connect_task_failed(locale, &e)))??;

            Ok(Self {
                username: req.username.clone(),
                state: Arc::new(Mutex::new(state)),
            })
        }
    }

    #[async_trait]
    impl AgentSessionHandle for DmDpiSession {
        async fn ping(&self) -> RpcResult<()> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            guard.execute_sql("SELECT 1 FROM DUAL", &[], 1, locale)?;
            Ok(())
        }

        async fn server_info(&self) -> RpcResult<DatabaseServerInfo> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            let ver = guard
                .execute_sql("SELECT ID_CODE FROM V$VERSION WHERE ROWNUM = 1", &[], 1, locale)
                .ok()
                .and_then(|r| r.rows.into_iter().next())
                .and_then(|r| r.into_iter().next())
                .and_then(|v| v.as_text())
                .unwrap_or_else(|| "DM8".into());
            let cur_ns = guard
                .execute_sql(
                    "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM DUAL",
                    &[],
                    1,
                    locale,
                )
                .ok()
                .and_then(|r| r.rows.into_iter().next())
                .and_then(|r| r.into_iter().next())
                .and_then(|v| v.as_text());
            Ok(DatabaseServerInfo {
                db_type: "dm".into(),
                product_name: "Dameng DM8".into(),
                product_version: ver,
                driver_name: "zql-agent-dm (DPI dynamic)".into(),
                current_namespace: cur_ns,
                current_user: Some(self.username.clone()),
            })
        }

        async fn execute_query(
            &self,
            sql: &str,
            params: &[CellValue],
            max_rows: usize,
            _timeout_secs: u64,
            cancel: CancellationToken,
        ) -> RpcResult<QueryResponsePayload> {
            let locale = i18n::current_locale();
            if cancel.is_cancelled() {
                return Err(RpcError::cancelled(i18n::sql_cancelled(locale)));
            }
            let guard = self.state.lock().await;
            guard.execute_sql(sql, params, max_rows, locale)
        }

        async fn execute_update(
            &self,
            sql: &str,
            params: &[CellValue],
            _timeout_secs: u64,
            cancel: CancellationToken,
        ) -> RpcResult<UpdateResponsePayload> {
            let locale = i18n::current_locale();
            if cancel.is_cancelled() {
                return Err(RpcError::cancelled(i18n::sql_cancelled(locale)));
            }
            let guard = self.state.lock().await;
            let res = guard.execute_sql(sql, params, 0, locale)?;
            Ok(UpdateResponsePayload {
                affected_rows: res.affected_rows,
                warnings: res.warnings,
            })
        }

        async fn execute_batch(&self, sql: &str) -> RpcResult<()> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            guard.execute_sql(sql, &[], 0, locale)?;
            Ok(())
        }

        async fn begin_transaction(&self) -> RpcResult<()> {
            Ok(())
        }

        async fn commit_transaction(&self) -> RpcResult<()> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            let rc = unsafe { (guard.syms.commit)(guard.con) };
            if DpiState::ok(rc) {
                Ok(())
            } else {
                Err(RpcError::sql_error(i18n::dm_commit_failed(locale, rc)))
            }
        }

        async fn rollback_transaction(&self) -> RpcResult<()> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            let rc = unsafe { (guard.syms.rollback)(guard.con) };
            if DpiState::ok(rc) {
                Ok(())
            } else {
                Err(RpcError::sql_error(i18n::dm_rollback_failed(locale, rc)))
            }
        }

        async fn current_namespace(&self) -> RpcResult<Option<String>> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            let res = guard.execute_sql(
                "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM DUAL",
                &[],
                1,
                locale,
            )?;
            Ok(res
                .rows
                .into_iter()
                .next()
                .and_then(|r| r.into_iter().next())
                .and_then(|v| v.as_text()))
        }

        async fn activate_namespace(&self, namespace: &str) -> RpcResult<()> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            let esc = namespace.replace('"', "\"\"");
            guard.execute_sql(&format!("SET SCHEMA \"{esc}\""), &[], 0, locale)?;
            Ok(())
        }

        async fn list_namespaces(&self) -> RpcResult<Vec<String>> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            let res = guard.execute_sql(
                "SELECT NAME FROM SYS.SYSOBJECTS WHERE TYPE$ = 'SCH' ORDER BY NAME",
                &[],
                2000,
                locale,
            )?;
            Ok(res
                .rows
                .into_iter()
                .filter_map(|r| r.into_iter().next().and_then(|v| v.as_text()))
                .collect())
        }

        async fn list_objects(&self, namespace: Option<&str>) -> RpcResult<Vec<RawObjectSummary>> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            let owner = super::normalize_dm_owner(namespace, &self.username);
            let res = guard.execute_sql(
                super::DM_LIST_OBJECTS_SQL,
                &[CellValue::String(owner.clone()), CellValue::String(owner)],
                0,
                locale,
            )?;
            Ok(res
                .rows
                .into_iter()
                .filter_map(|r| {
                    Some(RawObjectSummary {
                        schema_name: r.first().and_then(CellValue::as_text),
                        name: r.get(1)?.as_text()?,
                        object_type: r
                            .get(2)
                            .and_then(CellValue::as_text)
                            .unwrap_or_else(|| "TABLE".into()),
                        remarks: None,
                    })
                })
                .collect())
        }

        async fn inspect_columns(
            &self,
            namespace: Option<&str>,
            table: &str,
        ) -> RpcResult<Vec<ColumnInfo>> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            let owner = super::normalize_dm_owner(namespace, &self.username);
            let res = guard.execute_sql(
                "SELECT COLUMN_NAME, DATA_TYPE, DATA_LENGTH, DATA_SCALE, NULLABLE, DATA_DEFAULT FROM ALL_TAB_COLUMNS WHERE OWNER = ? AND TABLE_NAME = ? ORDER BY COLUMN_ID",
                &[CellValue::String(owner), CellValue::String(table.to_string())],
                2000,
                locale,
            )?;
            Ok(res
                .rows
                .into_iter()
                .filter_map(|r| {
                    Some(ColumnInfo {
                        name: r.first()?.as_text()?,
                        type_name: r
                            .get(1)
                            .and_then(CellValue::as_text)
                            .unwrap_or_else(|| "VARCHAR".into()),
                        column_size: r.get(2).and_then(CellValue::as_text).and_then(|s| s.parse().ok()),
                        decimal_digits: r.get(3).and_then(CellValue::as_text).and_then(|s| s.parse().ok()),
                        nullable: r.get(4).and_then(CellValue::as_text).as_deref() != Some("N"),
                        default_value: r.get(5).and_then(CellValue::as_text),
                        primary_key: false,
                        auto_increment: false,
                        remarks: None,
                        extra: None,
                    })
                })
                .collect())
        }

        async fn inspect_indexes(
            &self,
            namespace: Option<&str>,
            table: &str,
        ) -> RpcResult<Vec<IndexInfo>> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            let owner = super::normalize_dm_owner(namespace, &self.username);
            let res = guard.execute_sql(
                "SELECT i.INDEX_NAME, i.UNIQUENESS, ic.COLUMN_NAME FROM ALL_INDEXES i JOIN ALL_IND_COLUMNS ic ON i.OWNER = ic.INDEX_OWNER AND i.INDEX_NAME = ic.INDEX_NAME WHERE i.TABLE_OWNER = ? AND i.TABLE_NAME = ? ORDER BY i.INDEX_NAME, ic.COLUMN_POSITION",
                &[CellValue::String(owner), CellValue::String(table.to_string())],
                2000,
                locale,
            )?;
            let mut out: Vec<IndexInfo> = Vec::new();
            for r in res.rows {
                let Some(idx_name) = r.first().and_then(CellValue::as_text) else {
                    continue;
                };
                let Some(col) = r.get(2).and_then(CellValue::as_text) else {
                    continue;
                };
                if let Some(existing) = out.iter_mut().find(|i| i.name == idx_name) {
                    existing.columns.push(col);
                } else {
                    out.push(IndexInfo {
                        name: idx_name,
                        unique: r.get(1).and_then(CellValue::as_text).as_deref() == Some("UNIQUE"),
                        columns: vec![col],
                        index_type: Some("BTREE".into()),
                        primary_key_backing: false,
                    });
                }
            }
            Ok(out)
        }

        async fn inspect_foreign_keys(
            &self,
            _namespace: Option<&str>,
            _table: &str,
        ) -> RpcResult<Vec<ForeignKeyInfo>> {
            Ok(vec![])
        }

        async fn inspect_ddl(
            &self,
            namespace: Option<&str>,
            object_name: &str,
            object_type: Option<&str>,
        ) -> RpcResult<Option<String>> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            let owner = super::normalize_dm_owner(namespace, &self.username);
            let obj_type = object_type.unwrap_or("TABLE").to_ascii_uppercase();
            let res = guard.execute_sql(
                "SELECT DBMS_METADATA.GET_DDL(?, ?, ?) FROM DUAL",
                &[
                    CellValue::String(obj_type),
                    CellValue::String(object_name.to_string()),
                    CellValue::String(owner),
                ],
                1,
                locale,
            )?;
            Ok(res
                .rows
                .into_iter()
                .next()
                .and_then(|r| r.into_iter().next())
                .and_then(|v| v.as_text()))
        }

        async fn invoke_routine(
            &self,
            req: &RoutineInvokeParams,
            cancel: CancellationToken,
        ) -> RpcResult<RoutineInvokeResult> {
            let locale = i18n::current_locale();
            if cancel.is_cancelled() {
                return Err(RpcError::cancelled(i18n::routine_cancelled(locale)));
            }
            let started = std::time::Instant::now();
            let guard = self.state.lock().await;
            let qualified = match req.schema_name.as_deref() {
                Some(s) if !s.is_empty() => format!("\"{}\".{}", s.replace('"', "\"\""), req.name),
                _ => req.name.clone(),
            };
            let in_binds: Vec<CellValue> = req
                .params
                .iter()
                .filter(|p| !p.mode.eq_ignore_ascii_case("RETURN"))
                .map(|p| p.value.clone())
                .collect();
            let placeholders = vec!["?"; in_binds.len()].join(", ");
            let sql = if req.kind.eq_ignore_ascii_case("FUNCTION") {
                format!("SELECT {qualified}({placeholders}) FROM DUAL")
            } else {
                format!("CALL {qualified}({placeholders})")
            };
            let q = guard.execute_sql(&sql, &in_binds, req.max_rows, locale)?;
            let ret = if req.kind.eq_ignore_ascii_case("FUNCTION") {
                q.rows.first().and_then(|r| r.first()).cloned()
            } else {
                None
            };
            Ok(RoutineInvokeResult {
                elapsed_ms: started.elapsed().as_millis() as u64,
                return_value: ret,
                out_params: vec![],
                result_sets: vec![],
                output_lines: vec![],
                warnings: vec![],
                affected_rows: q.affected_rows,
            })
        }

        async fn inspect_routine_parameters(
            &self,
            _kind: Option<&str>,
            _schema_name: Option<&str>,
            _name: &str,
            _specific_name: Option<&str>,
        ) -> RpcResult<Vec<RoutineParameterInfo>> {
            Ok(vec![])
        }

        async fn close(&self) {
            let mut guard = self.state.lock().await;
            guard.close_handles();
        }
    }

    fn interpolate_dm_sql(sql: &str, params: &[CellValue]) -> String {
        if params.is_empty() {
            return sql.to_string();
        }
        let mut out = String::with_capacity(sql.len() + params.len() * 16);
        let mut in_single = false;
        let mut idx = 0usize;
        for ch in sql.chars() {
            if ch == '\'' {
                in_single = !in_single;
                out.push(ch);
            } else if ch == '?' && !in_single && idx < params.len() {
                match &params[idx] {
                    CellValue::Null => out.push_str("NULL"),
                    CellValue::Bool(b) => out.push_str(if *b { "1" } else { "0" }),
                    CellValue::Int(n) => out.push_str(&n.to_string()),
                    CellValue::Float(f) => out.push_str(&f.to_string()),
                    CellValue::String(s) => {
                        out.push('\'');
                        out.push_str(&s.replace('\'', "''"));
                        out.push('\'');
                    }
                }
                idx += 1;
            } else {
                out.push(ch);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dm_list_objects_includes_views_and_has_no_rownum_cap() {
        assert!(DM_LIST_OBJECTS_SQL.contains("ALL_TABLES"));
        assert!(DM_LIST_OBJECTS_SQL.contains("ALL_VIEWS"));
        assert!(!DM_LIST_OBJECTS_SQL.to_ascii_uppercase().contains("ROWNUM"));
        assert_eq!(DM_LIST_OBJECTS_SQL.matches('?').count(), 2);
    }

    #[test]
    fn normalize_dm_owner_unifies_case_and_blank_fallback() {
        assert_eq!(normalize_dm_owner(Some("sysdba"), "dmuser"), "SYSDBA");
        assert_eq!(normalize_dm_owner(Some("  app_hr  "), "dmuser"), "APP_HR");
        assert_eq!(normalize_dm_owner(Some(""), "dmuser"), "DMUSER");
        assert_eq!(normalize_dm_owner(None, "dmuser"), "DMUSER");
    }
}
