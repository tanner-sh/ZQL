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
use crate::sql_util::format_host_port;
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
    let addr = format_host_port(host, port);
    match tokio::time::timeout(
        Duration::from_secs(timeout_secs.clamp(1, 5)),
        TcpStream::connect((host, port)),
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
            "multiResultSet": false,
            "invokeRoutine": cfg!(feature = "dpi"),
            "inspectRoutineParameters": false,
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
    use crate::sql_util::{
        extract_bounded_c_string, format_host_port, format_qualified_routine_name,
        namespace_candidates, quote_double_ident,
    };
    use crate::url::DmEndpoint;
    use libloading::Library;
    use std::ffi::{CString, c_char, c_int, c_short, c_ushort, c_void};
    use std::ptr;
    use std::sync::Mutex as StdMutex;
    use tokio::sync::Mutex;
    use tokio_util::sync::CancellationToken;

    const DSQL_SUCCESS: i16 = 0;
    const DSQL_SUCCESS_WITH_INFO: i16 = 1;
    const DSQL_NO_DATA: i16 = 100;
    const DSQL_NULL_DATA: isize = -1;
    const DSQL_NO_TOTAL: isize = -4;
    const DSQL_PARAM_INPUT: c_short = 1;
    const DSQL_C_NCHAR: c_short = 1;
    const DSQL_VARCHAR: c_short = 12;
    const DSQL_DROP: u16 = 1;
    const DSQL_ATTR_QUERY_TIMEOUT: c_int = 0;
    const DSQL_ATTR_AUTOCOMMIT: c_int = 102;
    const DSQL_AUTOCOMMIT_OFF: usize = 0;
    const DSQL_AUTOCOMMIT_ON: usize = 1;
    const MAX_CELL_BYTES: usize = 16 * 1024 * 1024;

    type FnDpiAllocEnv = unsafe extern "C" fn(env: *mut *mut c_void) -> i16;
    type FnDpiFreeEnv = unsafe extern "C" fn(env: *mut c_void) -> i16;
    type FnDpiAllocCon = unsafe extern "C" fn(env: *mut c_void, con: *mut *mut c_void) -> i16;
    type FnDpiFreeCon = unsafe extern "C" fn(con: *mut c_void) -> i16;
    type FnDpiSetConAttr = unsafe extern "C" fn(
        con: *mut c_void,
        attr: c_int,
        value: *mut c_void,
        val_len: c_int,
    ) -> i16;
    type FnDpiLogin = unsafe extern "C" fn(
        con: *mut c_void,
        server: *const c_char,
        user: *const c_char,
        pwd: *const c_char,
    ) -> i16;
    type FnDpiLogout = unsafe extern "C" fn(con: *mut c_void) -> i16;
    type FnDpiAllocStmt = unsafe extern "C" fn(con: *mut c_void, stmt: *mut *mut c_void) -> i16;
    type FnDpiFreeStmt = unsafe extern "C" fn(stmt: *mut c_void, option: c_ushort) -> i16;
    type FnDpiSetStmtAttr = unsafe extern "C" fn(
        stmt: *mut c_void,
        attr: c_int,
        value: *mut c_void,
        val_len: c_int,
    ) -> i16;
    type FnDpiCancel = unsafe extern "C" fn(stmt: *mut c_void) -> i16;
    type FnDpiExecDirect = unsafe extern "C" fn(stmt: *mut c_void, sql: *const c_char) -> i16;
    type FnDpiPrepare = unsafe extern "C" fn(stmt: *mut c_void, sql: *const c_char) -> i16;
    type FnDpiBindParam = unsafe extern "C" fn(
        stmt: *mut c_void,
        ipar: c_ushort,
        param_type: c_short,
        ctype: c_short,
        sql_type: c_short,
        col_def: usize,
        dec_digits: c_short,
        val_ptr: *mut c_void,
        buf_len: isize,
        ind_ptr: *mut isize,
    ) -> i16;
    type FnDpiExec = unsafe extern "C" fn(stmt: *mut c_void) -> i16;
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
        _lib: Option<Library>,
        alloc_env: FnDpiAllocEnv,
        free_env: FnDpiFreeEnv,
        alloc_con: FnDpiAllocCon,
        free_con: FnDpiFreeCon,
        set_con_attr: FnDpiSetConAttr,
        login: FnDpiLogin,
        logout: FnDpiLogout,
        alloc_stmt: FnDpiAllocStmt,
        free_stmt: FnDpiFreeStmt,
        set_stmt_attr: Option<FnDpiSetStmtAttr>,
        cancel: Option<FnDpiCancel>,
        exec_direct: FnDpiExecDirect,
        prepare: FnDpiPrepare,
        bind_param: FnDpiBindParam,
        exec: FnDpiExec,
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
                let set_stmt_attr = lib.get::<FnDpiSetStmtAttr>(b"dpi_set_stmt_attr\0").ok().map(|s| *s);
                let cancel = lib.get::<FnDpiCancel>(b"dpi_cancel\0").ok().map(|s| *s);
                Ok(Self {
                    alloc_env: sym!(b"dpi_alloc_env\0", FnDpiAllocEnv),
                    free_env: sym!(b"dpi_free_env\0", FnDpiFreeEnv),
                    alloc_con: sym!(b"dpi_alloc_con\0", FnDpiAllocCon),
                    free_con: sym!(b"dpi_free_con\0", FnDpiFreeCon),
                    set_con_attr: sym!(b"dpi_set_con_attr\0", FnDpiSetConAttr),
                    login: sym!(b"dpi_login\0", FnDpiLogin),
                    logout: sym!(b"dpi_logout\0", FnDpiLogout),
                    alloc_stmt: sym!(b"dpi_alloc_stmt\0", FnDpiAllocStmt),
                    free_stmt: sym!(b"dpi_free_stmt\0", FnDpiFreeStmt),
                    set_stmt_attr,
                    cancel,
                    exec_direct: sym!(b"dpi_exec_direct\0", FnDpiExecDirect),
                    prepare: sym!(b"dpi_prepare\0", FnDpiPrepare),
                    bind_param: sym!(b"dpi_bind_param\0", FnDpiBindParam),
                    exec: sym!(b"dpi_exec\0", FnDpiExec),
                    number_columns: sym!(b"dpi_number_columns\0", FnDpiNumberColumns),
                    desc_column: sym!(b"dpi_desc_column\0", FnDpiDescColumn),
                    fetch: sym!(b"dpi_fetch\0", FnDpiFetch),
                    get_data: sym!(b"dpi_get_data\0", FnDpiGetData),
                    row_count: sym!(b"dpi_row_count\0", FnDpiRowCount),
                    commit: sym!(b"dpi_commit\0", FnDpiCommit),
                    rollback: sym!(b"dpi_rollback\0", FnDpiRollback),
                    _lib: Some(lib),
                })
            }
        }
    }

    struct ActiveDmStmt {
        stmt: *mut c_void,
        cancel_fn: FnDpiCancel,
    }

    // SAFETY: `dpi_cancel` is invoked under `cancel_ctx` mutex which is cleared BEFORE
    // `dpi_free_stmt` runs in `DpiStmtGuard::drop`, guaranteeing no use-after-free.
    unsafe impl Send for ActiveDmStmt {}

    type SharedCancelCtx = Arc<StdMutex<Option<ActiveDmStmt>>>;

    async fn trigger_dm_cancel(cancel_ctx: &SharedCancelCtx) {
        let ctx = cancel_ctx.clone();
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            tokio::task::spawn_blocking(move || {
                if let Ok(guard) = ctx.lock()
                    && let Some(ref active) = *guard
                {
                    unsafe {
                        let _ = (active.cancel_fn)(active.stmt);
                    }
                }
            }),
        )
        .await;
    }

    struct DpiStmtGuard<'a> {
        state: &'a DpiState,
        stmt: *mut c_void,
    }

    impl Drop for DpiStmtGuard<'_> {
        fn drop(&mut self) {
            if let Ok(mut guard) = self.state.cancel_ctx.lock() {
                *guard = None;
            }
            if !self.stmt.is_null() {
                unsafe {
                    let _ = (self.state.syms.free_stmt)(self.stmt, DSQL_DROP);
                }
            }
        }
    }

    struct DpiState {
        syms: DpiSymbols,
        env: *mut c_void,
        con: *mut c_void,
        logged_in: bool,
        in_tx: bool,
        closed: bool,
        cancel_ctx: SharedCancelCtx,
    }

    unsafe impl Send for DpiState {}

    impl DpiState {
        fn ok(rc: i16) -> bool {
            rc == DSQL_SUCCESS || rc == DSQL_SUCCESS_WITH_INFO
        }

        fn set_autocommit(&mut self, enable: bool, locale: Locale) -> RpcResult<()> {
            let val = if enable {
                DSQL_AUTOCOMMIT_ON
            } else {
                DSQL_AUTOCOMMIT_OFF
            };
            let rc = unsafe {
                (self.syms.set_con_attr)(
                    self.con,
                    DSQL_ATTR_AUTOCOMMIT,
                    val as *mut c_void,
                    0,
                )
            };
            if Self::ok(rc) {
                self.in_tx = !enable;
                Ok(())
            } else {
                Err(RpcError::sql_error(i18n::dm_autocommit_failed(locale, rc)))
            }
        }

        fn activate_schema(&self, namespace: &str, locale: Locale) -> RpcResult<()> {
            let candidates = namespace_candidates(namespace, true);
            if candidates.is_empty() {
                return Ok(());
            }
            let mut last_err = None;
            for candidate in candidates {
                let quoted = quote_double_ident(&candidate);
                match self.execute_sql(&format!("SET SCHEMA {quoted}"), &[], 0, 15, locale) {
                    Ok(_) => return Ok(()),
                    Err(e) => last_err = Some(e),
                }
            }
            Err(last_err.unwrap_or_else(|| RpcError::sql_error("failed to switch schema")))
        }

        fn execute_sql(
            &self,
            sql: &str,
            params: &[CellValue],
            max_rows: usize,
            timeout_secs: u64,
            locale: Locale,
        ) -> RpcResult<QueryResponsePayload> {
            let csql = CString::new(sql.replace('\0', ""))
                .map_err(|e| RpcError::bad_request(i18n::dm_sql_invalid_bytes(locale, &e)))?;
            let mut stmt: *mut c_void = ptr::null_mut();
            let rc = unsafe { (self.syms.alloc_stmt)(self.con, &mut stmt) };
            if !Self::ok(rc) {
                return Err(RpcError::sql_error(i18n::dm_alloc_stmt_failed(locale, rc)));
            }
            let stmt_guard = DpiStmtGuard { state: self, stmt };

            if timeout_secs > 0
                && let Some(set_stmt_attr) = self.syms.set_stmt_attr
            {
                unsafe {
                    let _ = (set_stmt_attr)(
                        stmt_guard.stmt,
                        DSQL_ATTR_QUERY_TIMEOUT,
                        (timeout_secs as usize) as *mut c_void,
                        0,
                    );
                }
            }

            if let Some(cancel_fn) = self.syms.cancel
                && let Ok(mut guard) = self.cancel_ctx.lock()
            {
                *guard = Some(ActiveDmStmt {
                    stmt: stmt_guard.stmt,
                    cancel_fn,
                });
            }

            let exec_rc = if params.is_empty() {
                unsafe { (self.syms.exec_direct)(stmt_guard.stmt, csql.as_ptr()) }
            } else {
                let prc = unsafe { (self.syms.prepare)(stmt_guard.stmt, csql.as_ptr()) };
                if !Self::ok(prc) {
                    return Err(RpcError::sql_error(i18n::dm_exec_sql_failed(locale, prc)));
                }
                let mut bound_bufs: Vec<Vec<u8>> = Vec::with_capacity(params.len());
                let mut indicators: Vec<isize> = vec![0; params.len()];
                for (idx, p) in params.iter().enumerate() {
                    let ipar = (idx + 1) as c_ushort;
                    let (val_ptr, buf_len, col_def) = match p {
                        CellValue::Null => {
                            indicators[idx] = DSQL_NULL_DATA;
                            bound_bufs.push(Vec::new());
                            (ptr::null_mut(), 0isize, 1usize)
                        }
                        other => {
                            let text = match other {
                                CellValue::Bool(b) => {
                                    if *b { "1".to_string() } else { "0".to_string() }
                                }
                                CellValue::Int(n) => n.to_string(),
                                CellValue::Float(f) => {
                                    if !f.is_finite() {
                                        return Err(RpcError::bad_request(i18n::dm_bind_failed(
                                            locale, ipar, -1,
                                        )));
                                    }
                                    f.to_string()
                                }
                                CellValue::String(s) => s.replace('\0', ""),
                                CellValue::Null => unreachable!(),
                            };
                            let byte_len = text.len();
                            let mut bytes = text.into_bytes();
                            bytes.push(0);
                            let cap = bytes.len() as isize;
                            indicators[idx] = byte_len as isize;
                            bound_bufs.push(bytes);
                            let ptr_mut = bound_bufs.last_mut().unwrap().as_mut_ptr() as *mut c_void;
                            (ptr_mut, cap, byte_len.max(1))
                        }
                    };
                    let brc = unsafe {
                        (self.syms.bind_param)(
                            stmt_guard.stmt,
                            ipar,
                            DSQL_PARAM_INPUT,
                            DSQL_C_NCHAR,
                            DSQL_VARCHAR,
                            col_def,
                            0,
                            val_ptr,
                            buf_len,
                            &mut indicators[idx],
                        )
                    };
                    if !Self::ok(brc) {
                        return Err(RpcError::sql_error(i18n::dm_bind_failed(locale, ipar, brc)));
                    }
                }
                unsafe { (self.syms.exec)(stmt_guard.stmt) }
            };

            if !Self::ok(exec_rc) && exec_rc != DSQL_NO_DATA {
                return Err(RpcError::sql_error(i18n::dm_exec_sql_failed(locale, exec_rc)));
            }

            let mut num_cols: c_short = 0;
            unsafe {
                let _ = (self.syms.number_columns)(stmt_guard.stmt, &mut num_cols);
            }
            if num_cols <= 0 {
                let mut affected: isize = 0;
                unsafe {
                    let _ = (self.syms.row_count)(stmt_guard.stmt, &mut affected);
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
                let mut name_buf = [0u8; 256];
                let mut name_len: c_short = 0;
                let mut sql_type: c_short = 0;
                let mut col_size: usize = 0;
                let mut dec_digits: c_short = 0;
                let mut nullable: c_short = 1;
                unsafe {
                    let _ = (self.syms.desc_column)(
                        stmt_guard.stmt,
                        col_idx,
                        name_buf.as_mut_ptr() as *mut c_char,
                        name_buf.len() as c_short,
                        &mut name_len,
                        &mut sql_type,
                        &mut col_size,
                        &mut dec_digits,
                        &mut nullable,
                    );
                }
                let reported = usize::try_from(name_len).ok().filter(|&n| n > 0);
                let label = extract_bounded_c_string(&name_buf, reported);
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
                let frc = unsafe { (self.syms.fetch)(stmt_guard.stmt, &mut fetched) };
                if frc == DSQL_NO_DATA || fetched == 0 {
                    break;
                }
                if !Self::ok(frc) {
                    return Err(RpcError::sql_error(i18n::dm_fetch_failed(locale, frc)));
                }
                if max_rows > 0 && rows.len() >= max_rows {
                    has_more = true;
                    break;
                }
                let mut row = Vec::with_capacity(num_cols as usize);
                for col_idx in 1..=num_cols {
                    let cell = self.read_column_cell(stmt_guard.stmt, col_idx, &mut val_buf, locale)?;
                    row.push(cell);
                }
                rows.push(row);
            }

            Ok(QueryResponsePayload {
                columns,
                rows,
                affected_rows: 0,
                has_more,
                warnings: vec![],
                extra_result_sets: vec![],
            })
        }

        fn read_column_cell(
            &self,
            stmt: *mut c_void,
            col_idx: c_short,
            val_buf: &mut [u8],
            locale: Locale,
        ) -> RpcResult<CellValue> {
            let mut accum = Vec::<u8>::new();
            let mut first_chunk = true;
            loop {
                // Zero buffer before every chunk fetch so stale bytes from prior columns/rows
                // can never leak if a driver returns short or un-terminated data.
                val_buf.fill(0);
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
                if grc == DSQL_NO_DATA {
                    if first_chunk {
                        return Ok(CellValue::Null);
                    }
                    break;
                }
                if !Self::ok(grc) {
                    return Err(RpcError::sql_error(i18n::dm_get_data_failed(
                        locale, col_idx, grc,
                    )));
                }
                if first_chunk && ind == DSQL_NULL_DATA {
                    return Ok(CellValue::Null);
                }
                first_chunk = false;

                // Handle exact indicator lengths (0 <= ind < val_buf.len()) strictly by `ind`,
                // and handle DSQL_NO_TOTAL (-4) / truncated chunks safely.
                let chunk_len = if ind == DSQL_NO_TOTAL || ind < 0 || (ind as usize) >= val_buf.len()
                {
                    let usable = val_buf.len().saturating_sub(1);
                    val_buf[..usable]
                        .iter()
                        .position(|&b| b == 0)
                        .unwrap_or(usable)
                } else {
                    let n = ind as usize;
                    val_buf[..n]
                        .iter()
                        .position(|&b| b == 0)
                        .unwrap_or(n)
                };

                if accum.len().saturating_add(chunk_len) > MAX_CELL_BYTES {
                    return Err(RpcError::sql_error(i18n::dm_cell_too_large(locale, col_idx)));
                }
                accum.extend_from_slice(&val_buf[..chunk_len]);

                if grc == DSQL_SUCCESS || (grc == DSQL_SUCCESS_WITH_INFO && chunk_len == 0) {
                    break;
                }
            }
            Ok(CellValue::String(
                String::from_utf8_lossy(&accum).into_owned(),
            ))
        }

        fn close_handles(&mut self) {
            if self.closed {
                return;
            }
            self.closed = true;
            if let Ok(mut guard) = self.cancel_ctx.lock() {
                *guard = None;
            }
            unsafe {
                if !self.con.is_null() {
                    if self.logged_in {
                        let _ = (self.syms.logout)(self.con);
                        self.logged_in = false;
                    }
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
        cancel_ctx: SharedCancelCtx,
    }

    impl DmDpiSession {
        pub async fn connect(
            lib_path: &Path,
            req: &OpenSessionRequest,
            ep: &DmEndpoint,
            locale: Locale,
        ) -> RpcResult<Self> {
            let lib_path = lib_path.to_path_buf();
            let server = format_host_port(&ep.host, ep.port);
            let username = req.username.clone();
            let password = req.password.clone();
            let schema = req.default_schema.clone().or_else(|| ep.schema.clone());
            let cancel_ctx: SharedCancelCtx = Arc::new(StdMutex::new(None));
            let cancel_ctx_init = cancel_ctx.clone();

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

                let mut state = DpiState {
                    syms,
                    env,
                    con,
                    logged_in: false,
                    in_tx: false,
                    closed: false,
                    cancel_ctx: cancel_ctx_init,
                };
                let c_srv = CString::new(server).unwrap_or_default();
                let c_usr = CString::new(username).unwrap_or_default();
                let c_pwd = CString::new(password).unwrap_or_default();
                let rc = unsafe {
                    (state.syms.login)(state.con, c_srv.as_ptr(), c_usr.as_ptr(), c_pwd.as_ptr())
                };
                if !DpiState::ok(rc) {
                    return Err(RpcError::bad_gateway(i18n::dm_login_failed(locale, rc)));
                }
                state.logged_in = true;

                if let Some(ns) = schema.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    state.activate_schema(ns, locale).map_err(|err| {
                        RpcError::bad_gateway(i18n::dm_default_schema_failed(
                            locale,
                            ns,
                            &err.message,
                        ))
                    })?;
                }
                Ok(state)
            })
            .await
            .map_err(|e| RpcError::bad_gateway(i18n::dm_connect_task_failed(locale, &e)))??;

            Ok(Self {
                username: req.username.clone(),
                state: Arc::new(Mutex::new(state)),
                cancel_ctx,
            })
        }

        async fn run_blocking<T, F>(&self, locale: Locale, f: F) -> RpcResult<T>
        where
            T: Send + 'static,
            F: FnOnce(&mut DpiState) -> RpcResult<T> + Send + 'static,
        {
            let mut guard = self.state.clone().lock_owned().await;
            tokio::task::spawn_blocking(move || f(&mut guard))
                .await
                .map_err(|e| RpcError::bad_gateway(i18n::dm_task_failed(locale, &e)))?
        }

        async fn run_blocking_cancellable<T, F>(
            &self,
            timeout_secs: u64,
            cancel: CancellationToken,
            locale: Locale,
            is_routine: bool,
            f: F,
        ) -> RpcResult<T>
        where
            T: Send + 'static,
            F: FnOnce(&mut DpiState) -> RpcResult<T> + Send + 'static,
        {
            let cancel_msg = || {
                if is_routine {
                    i18n::routine_cancelled(locale)
                } else {
                    i18n::sql_cancelled(locale)
                }
            };
            if cancel.is_cancelled() {
                return Err(RpcError::cancelled(cancel_msg()));
            }
            let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs.max(1));

            let mut guard = tokio::select! {
                g = self.state.clone().lock_owned() => g,
                _ = cancel.cancelled() => return Err(RpcError::cancelled(cancel_msg())),
                _ = tokio::time::sleep_until(deadline) => {
                    return Err(RpcError::timeout(i18n::sql_timeout(locale, timeout_secs)));
                }
            };

            let mut task = tokio::task::spawn_blocking(move || f(&mut guard));
            tokio::select! {
                res = &mut task => {
                    res.map_err(|e| RpcError::bad_gateway(i18n::dm_task_failed(locale, &e)))?
                }
                _ = cancel.cancelled() => {
                    trigger_dm_cancel(&self.cancel_ctx).await;
                    Err(RpcError::cancelled(cancel_msg()))
                }
                _ = tokio::time::sleep_until(deadline) => {
                    trigger_dm_cancel(&self.cancel_ctx).await;
                    Err(RpcError::timeout(i18n::sql_timeout(locale, timeout_secs)))
                }
            }
        }
    }

    fn owner_table_candidates(
        namespace: Option<&str>,
        fallback_username: &str,
        table: &str,
    ) -> Vec<(String, String)> {
        let exact_owner = namespace
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_username.trim())
            .to_string();
        let exact_tbl = table.trim().to_string();
        let upper_owner = exact_owner.to_ascii_uppercase();
        let upper_tbl = exact_tbl.to_ascii_uppercase();
        let mut out = vec![(exact_owner.clone(), exact_tbl.clone())];
        if (upper_owner != exact_owner || upper_tbl != exact_tbl)
            && !out.iter().any(|(o, t)| o == &upper_owner && t == &upper_tbl)
        {
            out.push((upper_owner, upper_tbl));
        }
        out
    }

    #[async_trait]
    impl AgentSessionHandle for DmDpiSession {
        async fn ping(&self) -> RpcResult<()> {
            let locale = i18n::current_locale();
            self.run_blocking(locale, move |state| {
                state.execute_sql("SELECT 1 FROM DUAL", &[], 1, 5, locale)?;
                Ok(())
            })
            .await
        }

        async fn server_info(&self) -> RpcResult<DatabaseServerInfo> {
            let locale = i18n::current_locale();
            let username = self.username.clone();
            self.run_blocking(locale, move |state| {
                let ver = state
                    .execute_sql(
                        "SELECT ID_CODE FROM V$VERSION WHERE ROWNUM = 1",
                        &[],
                        1,
                        10,
                        locale,
                    )
                    .ok()
                    .and_then(|r| r.rows.into_iter().next())
                    .and_then(|r| r.into_iter().next())
                    .and_then(|v| v.as_text())
                    .unwrap_or_else(|| "DM8".into());
                let cur_ns = state
                    .execute_sql(
                        "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM DUAL",
                        &[],
                        1,
                        10,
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
                    current_user: Some(username),
                })
            })
            .await
        }

        async fn execute_query(
            &self,
            sql: &str,
            params: &[CellValue],
            max_rows: usize,
            timeout_secs: u64,
            cancel: CancellationToken,
        ) -> RpcResult<QueryResponsePayload> {
            let locale = i18n::current_locale();
            let sql_owned = sql.to_string();
            let params_owned = params.to_vec();
            self.run_blocking_cancellable(timeout_secs, cancel, locale, false, move |state| {
                state.execute_sql(&sql_owned, &params_owned, max_rows, timeout_secs, locale)
            })
            .await
        }

        async fn execute_update(
            &self,
            sql: &str,
            params: &[CellValue],
            timeout_secs: u64,
            cancel: CancellationToken,
        ) -> RpcResult<UpdateResponsePayload> {
            let locale = i18n::current_locale();
            let sql_owned = sql.to_string();
            let params_owned = params.to_vec();
            self.run_blocking_cancellable(timeout_secs, cancel, locale, false, move |state| {
                let res = state.execute_sql(&sql_owned, &params_owned, 0, timeout_secs, locale)?;
                Ok(UpdateResponsePayload {
                    affected_rows: res.affected_rows,
                    warnings: res.warnings,
                })
            })
            .await
        }

        async fn execute_batch(&self, sql: &str) -> RpcResult<()> {
            let locale = i18n::current_locale();
            let sql_owned = sql.to_string();
            self.run_blocking(locale, move |state| {
                state.execute_sql(&sql_owned, &[], 0, 30, locale)?;
                Ok(())
            })
            .await
        }

        async fn begin_transaction(&self) -> RpcResult<()> {
            let locale = i18n::current_locale();
            self.run_blocking(locale, move |state| state.set_autocommit(false, locale))
                .await
        }

        async fn commit_transaction(&self) -> RpcResult<()> {
            let locale = i18n::current_locale();
            self.run_blocking(locale, move |state| {
                let rc = unsafe { (state.syms.commit)(state.con) };
                if !DpiState::ok(rc) {
                    return Err(RpcError::sql_error(i18n::dm_commit_failed(locale, rc)));
                }
                state.set_autocommit(true, locale)
            })
            .await
        }

        async fn rollback_transaction(&self) -> RpcResult<()> {
            let locale = i18n::current_locale();
            self.run_blocking(locale, move |state| {
                let rc = unsafe { (state.syms.rollback)(state.con) };
                let _ = state.set_autocommit(true, locale);
                if DpiState::ok(rc) {
                    Ok(())
                } else {
                    Err(RpcError::sql_error(i18n::dm_rollback_failed(locale, rc)))
                }
            })
            .await
        }

        async fn current_namespace(&self) -> RpcResult<Option<String>> {
            let locale = i18n::current_locale();
            self.run_blocking(locale, move |state| {
                let res = state.execute_sql(
                    "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM DUAL",
                    &[],
                    1,
                    15,
                    locale,
                )?;
                Ok(res
                    .rows
                    .into_iter()
                    .next()
                    .and_then(|r| r.into_iter().next())
                    .and_then(|v| v.as_text()))
            })
            .await
        }

        async fn activate_namespace(&self, namespace: &str) -> RpcResult<()> {
            let locale = i18n::current_locale();
            let ns_owned = namespace.to_string();
            self.run_blocking(locale, move |state| state.activate_schema(&ns_owned, locale))
                .await
        }

        async fn list_namespaces(&self) -> RpcResult<Vec<String>> {
            let locale = i18n::current_locale();
            self.run_blocking(locale, move |state| {
                let res = state.execute_sql(
                    "SELECT NAME FROM SYS.SYSOBJECTS WHERE TYPE$ = 'SCH' ORDER BY NAME",
                    &[],
                    2000,
                    15,
                    locale,
                )?;
                Ok(res
                    .rows
                    .into_iter()
                    .filter_map(|r| r.into_iter().next().and_then(|v| v.as_text()))
                    .collect())
            })
            .await
        }

        async fn list_objects(&self, namespace: Option<&str>) -> RpcResult<Vec<RawObjectSummary>> {
            let locale = i18n::current_locale();
            let ns_owned = namespace.map(ToString::to_string);
            let username = self.username.clone();
            self.run_blocking(locale, move |state| {
                let exact_owner = ns_owned
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(username.trim())
                    .to_string();
                let upper_owner = super::normalize_dm_owner(ns_owned.as_deref(), &username);
                let mut owners = vec![exact_owner.clone()];
                if upper_owner != exact_owner {
                    owners.push(upper_owner);
                }
                for owner in owners {
                    let res = state.execute_sql(
                        super::DM_LIST_OBJECTS_SQL,
                        &[CellValue::String(owner.clone()), CellValue::String(owner)],
                        0,
                        30,
                        locale,
                    )?;
                    if !res.rows.is_empty() {
                        return Ok(res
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
                            .collect());
                    }
                }
                Ok(vec![])
            })
            .await
        }

        async fn inspect_columns(
            &self,
            namespace: Option<&str>,
            table: &str,
        ) -> RpcResult<Vec<ColumnInfo>> {
            let locale = i18n::current_locale();
            let candidates = owner_table_candidates(namespace, &self.username, table);
            self.run_blocking(locale, move |state| {
                for (owner, tbl) in candidates {
                    let res = state.execute_sql(
                        "SELECT col.COLUMN_NAME, col.DATA_TYPE, col.DATA_LENGTH, col.DATA_SCALE, col.NULLABLE, col.DATA_DEFAULT, com.COMMENTS FROM ALL_TAB_COLUMNS col LEFT JOIN ALL_COL_COMMENTS com ON com.OWNER = col.OWNER AND com.TABLE_NAME = col.TABLE_NAME AND com.COLUMN_NAME = col.COLUMN_NAME WHERE col.OWNER = ? AND col.TABLE_NAME = ? ORDER BY col.COLUMN_ID",
                        &[CellValue::String(owner.clone()), CellValue::String(tbl.clone())],
                        2000,
                        30,
                        locale,
                    )?;
                    if res.rows.is_empty() {
                        continue;
                    }
                    let pk_res = state.execute_sql(
                        "SELECT cc.COLUMN_NAME FROM ALL_CONSTRAINTS c JOIN ALL_CONS_COLUMNS cc ON c.OWNER = cc.OWNER AND c.CONSTRAINT_NAME = cc.CONSTRAINT_NAME WHERE c.CONSTRAINT_TYPE = 'P' AND c.OWNER = ? AND c.TABLE_NAME = ?",
                        &[CellValue::String(owner), CellValue::String(tbl)],
                        500,
                        15,
                        locale,
                    )?;
                    let pks: std::collections::HashSet<String> = pk_res
                        .rows
                        .into_iter()
                        .filter_map(|r| r.into_iter().next().and_then(|v| v.as_text()))
                        .collect();

                    return Ok(res
                        .rows
                        .into_iter()
                        .filter_map(|r| {
                            let name = r.first()?.as_text()?;
                            let primary_key = pks.contains(&name);
                            Some(ColumnInfo {
                                name,
                                type_name: r
                                    .get(1)
                                    .and_then(CellValue::as_text)
                                    .unwrap_or_else(|| "VARCHAR".into()),
                                column_size: r
                                    .get(2)
                                    .and_then(CellValue::as_text)
                                    .and_then(|s| s.parse().ok()),
                                decimal_digits: r
                                    .get(3)
                                    .and_then(CellValue::as_text)
                                    .and_then(|s| s.parse().ok()),
                                nullable: r.get(4).and_then(CellValue::as_text).as_deref()
                                    != Some("N"),
                                default_value: r.get(5).and_then(CellValue::as_text),
                                primary_key,
                                auto_increment: false,
                                remarks: r.get(6).and_then(CellValue::as_text),
                                extra: None,
                            })
                        })
                        .collect());
                }
                Ok(vec![])
            })
            .await
        }

        async fn inspect_indexes(
            &self,
            namespace: Option<&str>,
            table: &str,
        ) -> RpcResult<Vec<IndexInfo>> {
            let locale = i18n::current_locale();
            let candidates = owner_table_candidates(namespace, &self.username, table);
            self.run_blocking(locale, move |state| {
                for (owner, tbl) in candidates {
                    let res = state.execute_sql(
                        "SELECT i.INDEX_NAME, i.UNIQUENESS, ic.COLUMN_NAME FROM ALL_INDEXES i JOIN ALL_IND_COLUMNS ic ON i.OWNER = ic.INDEX_OWNER AND i.INDEX_NAME = ic.INDEX_NAME WHERE i.TABLE_OWNER = ? AND i.TABLE_NAME = ? ORDER BY i.INDEX_NAME, ic.COLUMN_POSITION",
                        &[CellValue::String(owner.clone()), CellValue::String(tbl.clone())],
                        2000,
                        30,
                        locale,
                    )?;
                    if res.rows.is_empty() {
                        continue;
                    }
                    let pk_names: std::collections::HashSet<String> = state
                        .execute_sql(
                            "SELECT CONSTRAINT_NAME, INDEX_NAME FROM ALL_CONSTRAINTS WHERE CONSTRAINT_TYPE = 'P' AND OWNER = ? AND TABLE_NAME = ?",
                            &[CellValue::String(owner), CellValue::String(tbl)],
                            50,
                            15,
                            locale,
                        )
                        .map(|r| {
                            r.rows
                                .into_iter()
                                .flat_map(|row| row.into_iter().filter_map(|v| v.as_text()))
                                .collect()
                        })
                        .unwrap_or_default();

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
                            let pk_backing = pk_names.contains(&idx_name);
                            out.push(IndexInfo {
                                name: idx_name,
                                unique: r.get(1).and_then(CellValue::as_text).as_deref()
                                    == Some("UNIQUE"),
                                columns: vec![col],
                                index_type: Some("BTREE".into()),
                                primary_key_backing: pk_backing,
                            });
                        }
                    }
                    return Ok(out);
                }
                Ok(vec![])
            })
            .await
        }

        async fn inspect_foreign_keys(
            &self,
            namespace: Option<&str>,
            table: &str,
        ) -> RpcResult<Vec<ForeignKeyInfo>> {
            let locale = i18n::current_locale();
            let candidates = owner_table_candidates(namespace, &self.username, table);
            self.run_blocking(locale, move |state| {
                for (owner, tbl) in candidates {
                    let res = state.execute_sql(
                        "SELECT a.CONSTRAINT_NAME, a.COLUMN_NAME, c_pk.OWNER, c_pk.TABLE_NAME, b.COLUMN_NAME FROM ALL_CONS_COLUMNS a JOIN ALL_CONSTRAINTS c ON a.OWNER = c.OWNER AND a.CONSTRAINT_NAME = c.CONSTRAINT_NAME JOIN ALL_CONSTRAINTS c_pk ON c.R_OWNER = c_pk.OWNER AND c.R_CONSTRAINT_NAME = c_pk.CONSTRAINT_NAME JOIN ALL_CONS_COLUMNS b ON c_pk.OWNER = b.OWNER AND c_pk.CONSTRAINT_NAME = b.CONSTRAINT_NAME AND a.POSITION = b.POSITION WHERE c.CONSTRAINT_TYPE = 'R' AND c.OWNER = ? AND c.TABLE_NAME = ? ORDER BY a.CONSTRAINT_NAME, a.POSITION",
                        &[CellValue::String(owner), CellValue::String(tbl)],
                        1000,
                        30,
                        locale,
                    )?;
                    if !res.rows.is_empty() {
                        return Ok(res
                            .rows
                            .into_iter()
                            .filter_map(|r| {
                                Some(ForeignKeyInfo {
                                    name: r.first().and_then(CellValue::as_text),
                                    column: r.get(1)?.as_text()?,
                                    referenced_schema: r.get(2).and_then(CellValue::as_text),
                                    referenced_table: r.get(3)?.as_text()?,
                                    referenced_column: r.get(4)?.as_text()?,
                                })
                            })
                            .collect());
                    }
                }
                Ok(vec![])
            })
            .await
        }

        async fn inspect_ddl(
            &self,
            namespace: Option<&str>,
            object_name: &str,
            object_type: Option<&str>,
        ) -> RpcResult<Option<String>> {
            let locale = i18n::current_locale();
            let candidates = owner_table_candidates(namespace, &self.username, object_name);
            let obj_type = object_type.unwrap_or("TABLE").to_ascii_uppercase();
            self.run_blocking(locale, move |state| {
                let mut last_err = None;
                for (owner, obj) in candidates {
                    match state.execute_sql(
                        "SELECT DBMS_METADATA.GET_DDL(?, ?, ?) FROM DUAL",
                        &[
                            CellValue::String(obj_type.clone()),
                            CellValue::String(obj),
                            CellValue::String(owner),
                        ],
                        1,
                        15,
                        locale,
                    ) {
                        Ok(res) => {
                            if let Some(ddl) = res
                                .rows
                                .into_iter()
                                .next()
                                .and_then(|r| r.into_iter().next())
                                .and_then(|v| v.as_text())
                            {
                                return Ok(Some(ddl));
                            }
                        }
                        Err(e) => last_err = Some(e),
                    }
                }
                if let Some(err) = last_err {
                    Err(err)
                } else {
                    Ok(None)
                }
            })
            .await
        }

        async fn invoke_routine(
            &self,
            req: &RoutineInvokeParams,
            cancel: CancellationToken,
        ) -> RpcResult<RoutineInvokeResult> {
            let locale = i18n::current_locale();
            let qualified =
                format_qualified_routine_name(req.schema_name.as_deref(), &req.name, locale)?;
            let is_fn = req.kind.eq_ignore_ascii_case("FUNCTION");
            let in_binds: Vec<CellValue> = req
                .params
                .iter()
                .filter(|p| !p.mode.eq_ignore_ascii_case("RETURN"))
                .map(|p| p.value.clone())
                .collect();
            let placeholders = vec!["?"; in_binds.len()].join(", ");
            let sql = if is_fn {
                format!("SELECT {qualified}({placeholders}) FROM DUAL")
            } else {
                format!("CALL {qualified}({placeholders})")
            };
            let max_rows = req.max_rows;
            let timeout_secs = req.timeout_secs;
            let started = std::time::Instant::now();

            self.run_blocking_cancellable(timeout_secs, cancel, locale, true, move |state| {
                let q = state.execute_sql(&sql, &in_binds, max_rows, timeout_secs, locale)?;
                let ret = if is_fn {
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
            })
            .await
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
            let mut guard = self.state.clone().lock_owned().await;
            let _ = tokio::task::spawn_blocking(move || {
                guard.close_handles();
            })
            .await;
        }
    }

    #[cfg(test)]
    mod ffi_tests {
        use super::*;
        use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

        static LOGOUT_CALLS: AtomicUsize = AtomicUsize::new(0);
        static FREE_CON_CALLS: AtomicUsize = AtomicUsize::new(0);
        static FREE_ENV_CALLS: AtomicUsize = AtomicUsize::new(0);
        static LAST_AUTOCOMMIT: AtomicI32 = AtomicI32::new(-1);
        static GET_DATA_STEP: AtomicUsize = AtomicUsize::new(0);

        unsafe extern "C" fn mock_alloc_env(_: *mut *mut c_void) -> i16 { DSQL_SUCCESS }
        unsafe extern "C" fn mock_free_env(_: *mut c_void) -> i16 {
            FREE_ENV_CALLS.fetch_add(1, Ordering::SeqCst);
            DSQL_SUCCESS
        }
        unsafe extern "C" fn mock_alloc_con(_: *mut c_void, _: *mut *mut c_void) -> i16 { DSQL_SUCCESS }
        unsafe extern "C" fn mock_free_con(_: *mut c_void) -> i16 {
            FREE_CON_CALLS.fetch_add(1, Ordering::SeqCst);
            DSQL_SUCCESS
        }
        unsafe extern "C" fn mock_set_con_attr(
            _: *mut c_void, attr: c_int, value: *mut c_void, _: c_int,
        ) -> i16 {
            if attr == DSQL_ATTR_AUTOCOMMIT {
                LAST_AUTOCOMMIT.store(value as usize as i32, Ordering::SeqCst);
            }
            DSQL_SUCCESS
        }
        unsafe extern "C" fn mock_login(
            _: *mut c_void, _: *const c_char, _: *const c_char, _: *const c_char,
        ) -> i16 { DSQL_SUCCESS }
        unsafe extern "C" fn mock_logout(_: *mut c_void) -> i16 {
            LOGOUT_CALLS.fetch_add(1, Ordering::SeqCst);
            DSQL_SUCCESS
        }
        unsafe extern "C" fn mock_alloc_stmt(_: *mut c_void, stmt: *mut *mut c_void) -> i16 {
            unsafe { *stmt = 0x5000 as *mut c_void; }
            DSQL_SUCCESS
        }
        unsafe extern "C" fn mock_free_stmt(_: *mut c_void, _: c_ushort) -> i16 { DSQL_SUCCESS }
        unsafe extern "C" fn mock_exec_direct(_: *mut c_void, _: *const c_char) -> i16 { DSQL_SUCCESS }
        unsafe extern "C" fn mock_prepare(_: *mut c_void, _: *const c_char) -> i16 { DSQL_SUCCESS }
        unsafe extern "C" fn mock_bind_param(
            _: *mut c_void, _: c_ushort, _: c_short, _: c_short, _: c_short,
            _: usize, _: c_short, _: *mut c_void, _: isize, _: *mut isize,
        ) -> i16 { DSQL_SUCCESS }
        unsafe extern "C" fn mock_exec(_: *mut c_void) -> i16 { DSQL_SUCCESS }
        unsafe extern "C" fn mock_num_cols(_: *mut c_void, n: *mut c_short) -> i16 {
            unsafe { *n = 0; }
            DSQL_SUCCESS
        }
        unsafe extern "C" fn mock_desc_col(
            _: *mut c_void, _: c_short, _: *mut c_char, _: c_short, _: *mut c_short,
            _: *mut c_short, _: *mut usize, _: *mut c_short, _: *mut c_short,
        ) -> i16 { DSQL_SUCCESS }
        unsafe extern "C" fn mock_fetch(_: *mut c_void, _: *mut usize) -> i16 { DSQL_NO_DATA }
        unsafe extern "C" fn mock_get_data(
            _: *mut c_void, col_idx: c_short, _: c_short, val_buf: *mut c_void,
            _buf_len: isize, ind_ptr: *mut isize,
        ) -> i16 {
            // col 1: multi-chunk DSQL_NO_TOTAL (-4) split mid-UTF-8 ("你好")
            // col 2: DSQL_NULL_DATA (-1)
            // col 3: DSQL_ERROR (-1)
            let out = val_buf as *mut u8;
            unsafe {
                match col_idx {
                    1 => {
                        let full = "你好世界".as_bytes(); // 12 bytes
                        let step = GET_DATA_STEP.fetch_add(1, Ordering::SeqCst);
                        if step == 0 {
                            // Split right inside 3-byte UTF-8 char (5 bytes + NUL) with DSQL_NO_TOTAL (-4)!
                            std::ptr::copy_nonoverlapping(full.as_ptr(), out, 5);
                            *out.add(5) = 0;
                            *ind_ptr = DSQL_NO_TOTAL;
                            DSQL_SUCCESS_WITH_INFO
                        } else {
                            let rem = &full[5..];
                            std::ptr::copy_nonoverlapping(rem.as_ptr(), out, rem.len());
                            *out.add(rem.len()) = 0;
                            *ind_ptr = rem.len() as isize;
                            DSQL_SUCCESS
                        }
                    }
                    2 => {
                        *ind_ptr = DSQL_NULL_DATA;
                        DSQL_SUCCESS
                    }
                    4 => {
                        // Driver writes 2 bytes without NUL terminator into a pre-dirtied buffer
                        std::ptr::copy_nonoverlapping(b"OK".as_ptr(), out, 2);
                        *ind_ptr = 2;
                        DSQL_SUCCESS
                    }
                    5 => {
                        // Misbehaving driver returns DSQL_SUCCESS_WITH_INFO with 0 bytes: must NOT infinite-loop
                        *ind_ptr = 0;
                        DSQL_SUCCESS_WITH_INFO
                    }
                    _ => -1,
                }
            }
        }
        unsafe extern "C" fn mock_row_count(_: *mut c_void, r: *mut isize) -> i16 {
            unsafe { *r = 0; }
            DSQL_SUCCESS
        }
        unsafe extern "C" fn mock_commit_rb(_: *mut c_void) -> i16 { DSQL_SUCCESS }

        fn mock_syms() -> DpiSymbols {
            DpiSymbols {
                _lib: None,
                alloc_env: mock_alloc_env,
                free_env: mock_free_env,
                alloc_con: mock_alloc_con,
                free_con: mock_free_con,
                set_con_attr: mock_set_con_attr,
                login: mock_login,
                logout: mock_logout,
                alloc_stmt: mock_alloc_stmt,
                free_stmt: mock_free_stmt,
                set_stmt_attr: None,
                cancel: None,
                exec_direct: mock_exec_direct,
                prepare: mock_prepare,
                bind_param: mock_bind_param,
                exec: mock_exec,
                number_columns: mock_num_cols,
                desc_column: mock_desc_col,
                fetch: mock_fetch,
                get_data: mock_get_data,
                row_count: mock_row_count,
                commit: mock_commit_rb,
                rollback: mock_commit_rb,
            }
        }

        #[test]
        fn dm_drop_skips_logout_when_unlogged_toggles_autocommit_and_reassembles_dsql_no_total() {
            LOGOUT_CALLS.store(0, Ordering::SeqCst);
            FREE_CON_CALLS.store(0, Ordering::SeqCst);
            FREE_ENV_CALLS.store(0, Ordering::SeqCst);
            LAST_AUTOCOMMIT.store(-1, Ordering::SeqCst);
            GET_DATA_STEP.store(0, Ordering::SeqCst);

            // 1. Failed login: logged_in == false must NOT invoke dpi_logout on Drop
            {
                let _unlogged = DpiState {
                    syms: mock_syms(),
                    env: 0x10 as *mut c_void,
                    con: 0x20 as *mut c_void,
                    logged_in: false,
                    in_tx: false,
                    closed: false,
                    cancel_ctx: Arc::new(StdMutex::new(None)),
                };
            }
            assert_eq!(LOGOUT_CALLS.load(Ordering::SeqCst), 0);
            assert_eq!(FREE_CON_CALLS.load(Ordering::SeqCst), 1);
            assert_eq!(FREE_ENV_CALLS.load(Ordering::SeqCst), 1);

            // 2. Autocommit toggling + chunked DSQL_NO_TOTAL UTF-8 reassembly + DSQL_NULL_DATA + error propagation
            {
                let mut state = DpiState {
                    syms: mock_syms(),
                    env: 0x10 as *mut c_void,
                    con: 0x20 as *mut c_void,
                    logged_in: true,
                    in_tx: false,
                    closed: false,
                    cancel_ctx: Arc::new(StdMutex::new(None)),
                };
                state.set_autocommit(false, Locale::En).unwrap();
                assert_eq!(LAST_AUTOCOMMIT.load(Ordering::SeqCst), DSQL_AUTOCOMMIT_OFF as i32);
                assert!(state.in_tx);

                state.set_autocommit(true, Locale::En).unwrap();
                assert_eq!(LAST_AUTOCOMMIT.load(Ordering::SeqCst), DSQL_AUTOCOMMIT_ON as i32);
                assert!(!state.in_tx);

                let mut buf = vec![0u8; 64];
                // Col 1: DSQL_NO_TOTAL (-4) split across UTF-8 character boundary -> full "你好世界" (NOT NULL!)
                let cell1 = state
                    .read_column_cell(0x5000 as *mut c_void, 1, &mut buf, Locale::En)
                    .unwrap();
                assert_eq!(cell1, CellValue::String("你好世界".into()));

                // Col 2: DSQL_NULL_DATA (-1) -> CellValue::Null
                let cell2 = state
                    .read_column_cell(0x5000 as *mut c_void, 2, &mut buf, Locale::En)
                    .unwrap();
                assert_eq!(cell2, CellValue::Null);

                // Col 3: DSQL_ERROR -> explicit Err (NOT silent CellValue::Null!)
                let err3 = state
                    .read_column_cell(0x5000 as *mut c_void, 3, &mut buf, Locale::En)
                    .unwrap_err();
                assert!(err3.message.contains("column #3"), "err={err3}");

                // Col 4: dirty buffer reused across columns must NOT leak stale bytes
                buf.fill(b'X');
                let cell4 = state
                    .read_column_cell(0x5000 as *mut c_void, 4, &mut buf, Locale::En)
                    .unwrap();
                assert_eq!(cell4, CellValue::String("OK".into()));

                // Col 5: DSQL_SUCCESS_WITH_INFO with empty chunk must terminate instead of spinning
                let cell5 = state
                    .read_column_cell(0x5000 as *mut c_void, 5, &mut buf, Locale::En)
                    .unwrap();
                assert_eq!(cell5, CellValue::String(String::new()));
            }
            assert_eq!(LOGOUT_CALLS.load(Ordering::SeqCst), 1);
        }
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
