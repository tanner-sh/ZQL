//! Tier 2 Oracle & OceanBase-Oracle standalone native backend.
//!
//! - Always includes pure-Rust Oracle URL parsing, OCI runtime library probing, and live
//!   pure-Rust TNS CONNECT/ACCEPT/REFUSE/REDIRECT handshake diagnostics.
//! - With `--features oci`, dynamically loads Oracle Instant Client (`libclntsh`) via `libloading`
//!   inside this isolated child process (zero compile-time C/OCI linkage, never enters ZQL core).

use crate::i18n::{self, Locale};
use crate::protocol::{OpenSessionRequest, RpcError, RpcResult};
use crate::server::{AgentBackend, AgentSessionHandle};
use crate::tns::{TnsHandshakeOutcome, probe_tns_endpoint_for};
use crate::url::parse_oracle_url_for;
use async_trait::async_trait;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Fast-path Oracle object listing SQL: skips expensive `ALL_TAB_COMMENTS` LEFT JOINs
/// and fetches all tables + views for the target owner without a 5,000-row cap (`max_rows = 0`).
#[cfg_attr(not(feature = "oci"), allow(dead_code))]
pub(crate) const ORACLE_LIST_OBJECTS_SQL: &str =
    "SELECT OWNER, TABLE_NAME, 'TABLE' FROM ALL_TABLES WHERE OWNER = ? \
     UNION ALL \
     SELECT OWNER, VIEW_NAME, 'VIEW' FROM ALL_VIEWS WHERE OWNER = ? \
     ORDER BY 3, 2";

#[cfg_attr(not(feature = "oci"), allow(dead_code))]
pub(crate) fn normalize_oracle_owner(namespace: Option<&str>, fallback_username: &str) -> String {
    namespace
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_username.trim())
        .to_ascii_uppercase()
}

#[derive(Default)]
pub struct OracleAgentBackend;

impl OracleAgentBackend {
    pub fn new() -> Self {
        Self
    }
}

/// Search common environment variables and standard install paths for Oracle Instant Client.
pub fn find_oci_library() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("ZQL_OCI_LIB_PATH") {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p);
        }
    }

    let filenames: &[&str] = if cfg!(target_os = "macos") {
        &[
            "libclntsh.dylib",
            "libclntsh.dylib.21.1",
            "libclntsh.dylib.19.1",
        ]
    } else if cfg!(windows) {
        &["oci.dll"]
    } else {
        &[
            "libclntsh.so",
            "libclntsh.so.23.1",
            "libclntsh.so.21.1",
            "libclntsh.so.19.1",
            "libclntsh.so.12.1",
        ]
    };

    let mut search_dirs: Vec<PathBuf> = Vec::new();
    for env_key in ["OCI_LIB_DIR", "ORACLE_HOME", "DYLD_LIBRARY_PATH", "LD_LIBRARY_PATH"] {
        if let Ok(val) = std::env::var(env_key) {
            for dir in std::env::split_paths(&val) {
                if !dir.as_os_str().is_empty() {
                    search_dirs.push(dir.clone());
                    search_dirs.push(dir.join("lib"));
                }
            }
        }
    }

    // Common Instant Client directories
    for base in [
        "/opt/oracle",
        "/usr/local/lib",
        "/opt/homebrew/lib",
        "/usr/lib/oracle",
    ] {
        let bp = Path::new(base);
        if bp.is_dir() {
            search_dirs.push(bp.to_path_buf());
            if let Ok(entries) = std::fs::read_dir(bp) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_dir() {
                        search_dirs.push(p.clone());
                        search_dirs.push(p.join("client64").join("lib"));
                    }
                }
            }
        }
    }

    for dir in search_dirs {
        for name in filenames {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[async_trait]
impl AgentBackend for OracleAgentBackend {
    fn agent_name(&self) -> &'static str {
        "zql-agent-oracle"
    }

    fn supported_db_types(&self) -> &'static [&'static str] {
        &["oracle", "oceanbase-oracle"]
    }

    fn runtime_capabilities(&self) -> Value {
        let oci_lib = find_oci_library();
        json!({
            "tnsProbe": true,
            "ociFeatureCompiled": cfg!(feature = "oci"),
            "ociLibraryDetected": oci_lib.as_ref().map(|p| p.display().to_string()),
            "multiResultSet": true,
            "invokeRoutine": true,
            "inspectRoutineParameters": true,
            "dbmsOutput": true,
        })
    }

    async fn open_session(&self, req: OpenSessionRequest) -> RpcResult<Arc<dyn AgentSessionHandle>> {
        let locale = Locale::parse_optional(req.locale.as_deref())
            .unwrap_or_else(i18n::current_locale);
        let target = parse_oracle_url_for(&req.jdbc_url, locale).map_err(RpcError::bad_request)?;
        let oci_lib = find_oci_library();

        #[cfg(feature = "oci")]
        if let Some(ref lib_path) = oci_lib {
            let sess = oci_dyn::OciSession::connect(lib_path, &req, &target, locale).await?;
            return Ok(Arc::new(sess));
        }

        // Pure-Rust TNS live handshake probe for rich diagnostics when OCI is unavailable
        let tns_summary = if let Some((host, port)) = target.host_port() {
            let desc = target.to_tns_descriptor();
            let timeout = Duration::from_secs(req.connect_timeout_secs.clamp(2, 10));
            match probe_tns_endpoint_for(host, port, &desc, timeout, locale).await {
                Ok(TnsHandshakeOutcome::Accepted {
                    protocol_version,
                    sdu_size,
                }) => i18n::tns_accepted(locale, host, port, protocol_version, sdu_size),
                Ok(TnsHandshakeOutcome::Refused { reason }) => {
                    i18n::tns_refused(locale, host, port, &reason)
                }
                Ok(TnsHandshakeOutcome::Redirected { target: redir }) => {
                    i18n::tns_redirected(locale, host, port, &redir)
                }
                Ok(other) => i18n::tns_other_response(locale, host, port, &other),
                Err(err) => i18n::tns_probe_failed(locale, &err),
            }
        } else {
            i18n::tns_probe_skipped_no_host(locale).to_string()
        };

        let db_label = i18n::oracle_db_label(
            locale,
            req.db_type.eq_ignore_ascii_case("oceanbase-oracle"),
        );

        let reason = if !cfg!(feature = "oci") {
            i18n::oracle_diagnostic_no_oci_feature(locale, db_label, &tns_summary)
        } else {
            i18n::oracle_diagnostic_missing_libclntsh(locale, db_label, &tns_summary)
        };

        Err(RpcError::not_implemented_with_details(
            reason,
            json!({
                "dbType": req.db_type,
                "tnsProbe": tns_summary,
                "ociFeatureCompiled": cfg!(feature = "oci"),
                "ociLibraryDetected": oci_lib.map(|p| p.display().to_string()),
                "recommendedFallback": "jdbc-agent (ojdbc11.jar / oceanbase-client-*.jar)",
            }),
        ))
    }
}

#[cfg(feature = "oci")]
mod oci_dyn {
    use super::*;
    use crate::protocol::{
        CellValue, ColumnInfo, DatabaseServerInfo, ForeignKeyInfo, IndexInfo, QueryResponsePayload,
        RawObjectSummary, ResultColumn, RoutineInvokeParams, RoutineInvokeResult,
        RoutineParameterInfo, UpdateResponsePayload,
    };
    use crate::url::OracleConnectTarget;
    use libloading::Library;
    use std::ffi::{CStr, CString, c_char, c_int, c_short, c_uchar, c_uint, c_ushort, c_void};
    use std::ptr;
    use tokio::sync::Mutex;
    use tokio_util::sync::CancellationToken;

    // Standard OCI constants (Oracle Call Interface)
    const OCI_DEFAULT: u32 = 0;
    const OCI_THREADED: u32 = 1;
    const OCI_OBJECT: u32 = 2;
    const OCI_HTYPE_ENV: u32 = 1;
    const OCI_HTYPE_ERROR: u32 = 2;
    const OCI_HTYPE_SVCCTX: u32 = 3;
    const OCI_HTYPE_STMT: u32 = 4;
    const OCI_HTYPE_DESCRIBE: u32 = 14;
    const OCI_DTYPE_PARAM: u32 = 53;

    const OCI_NTV_SYNTAX: u32 = 1;
    const OCI_COMMIT_ON_SUCCESS: u32 = 0x20;
    const OCI_FETCH_NEXT: u16 = 0x02;

    const OCI_ATTR_PARAM_COUNT: u32 = 18;
    const OCI_ATTR_STMT_TYPE: u32 = 24;
    const OCI_ATTR_ROW_COUNT: u32 = 9;
    const OCI_ATTR_NAME: u32 = 4;
    const OCI_ATTR_DATA_TYPE: u32 = 2;
    const OCI_ATTR_IS_NULL: u32 = 7;

    const OCI_STMT_SELECT: u16 = 1;
    const SQLT_STR: u16 = 5;

    const OCI_SUCCESS: i32 = 0;
    const OCI_SUCCESS_WITH_INFO: i32 = 1;
    const OCI_NO_DATA: i32 = 100;

    type FnOciEnvCreate = unsafe extern "C" fn(
        envhpp: *mut *mut c_void,
        mode: u32,
        ctxp: *mut c_void,
        malocfp: *mut c_void,
        ralocfp: *mut c_void,
        mfreefp: *mut c_void,
        xtramemsz: usize,
        usrmempp: *mut *mut c_void,
    ) -> i32;

    type FnOciHandleAlloc = unsafe extern "C" fn(
        parenth: *const c_void,
        hndlpp: *mut *mut c_void,
        htype: u32,
        xtramem_sz: usize,
        usrmempp: *mut *mut c_void,
    ) -> i32;

    type FnOciHandleFree = unsafe extern "C" fn(hndlp: *mut c_void, htype: u32) -> i32;

    type FnOciErrorGet = unsafe extern "C" fn(
        hndlp: *mut c_void,
        recordno: u32,
        sqlstate: *mut c_uchar,
        errcodep: *mut i32,
        bufp: *mut c_uchar,
        bufsiz: u32,
        htype: u32,
    ) -> i32;

    type FnOciLogon2 = unsafe extern "C" fn(
        envhp: *mut c_void,
        errhp: *mut c_void,
        svchp: *mut *mut c_void,
        username: *const c_uchar,
        uname_len: u32,
        password: *const c_uchar,
        passwd_len: u32,
        dbname: *const c_uchar,
        dbname_len: u32,
        mode: u32,
    ) -> i32;

    type FnOciLogoff = unsafe extern "C" fn(svchp: *mut c_void, errhp: *mut c_void) -> i32;

    type FnOciServerVersion = unsafe extern "C" fn(
        hndlp: *mut c_void,
        errhp: *mut c_void,
        bufp: *mut c_uchar,
        bufsz: u32,
        hndltype: u8,
    ) -> i32;

    type FnOciStmtPrepare2 = unsafe extern "C" fn(
        svchp: *mut c_void,
        stmthp: *mut *mut c_void,
        errhp: *mut c_void,
        stmttext: *const c_uchar,
        stmt_len: u32,
        key: *const c_uchar,
        key_len: u32,
        language: u32,
        mode: u32,
    ) -> i32;

    type FnOciStmtRelease = unsafe extern "C" fn(
        stmthp: *mut c_void,
        errhp: *mut c_void,
        key: *const c_uchar,
        key_len: u32,
        mode: u32,
    ) -> i32;

    type FnOciStmtExecute = unsafe extern "C" fn(
        svchp: *mut c_void,
        stmthp: *mut c_void,
        errhp: *mut c_void,
        iters: u32,
        rowoff: u32,
        snap_in: *const c_void,
        snap_out: *mut c_void,
        mode: u32,
    ) -> i32;

    type FnOciAttrGet = unsafe extern "C" fn(
        trgthndlp: *const c_void,
        trghndltyp: u32,
        attributep: *mut c_void,
        sizep: *mut u32,
        attrtype: u32,
        errhp: *mut c_void,
    ) -> i32;

    type FnOciParamGet = unsafe extern "C" fn(
        hndlp: *const c_void,
        htype: u32,
        errhp: *mut c_void,
        parmdpp: *mut *mut c_void,
        pos: u32,
    ) -> i32;

    type FnOciDefineByPos = unsafe extern "C" fn(
        stmtp: *mut c_void,
        defnpp: *mut *mut c_void,
        errhp: *mut c_void,
        position: u32,
        valuep: *mut c_void,
        value_sz: c_int,
        dty: c_ushort,
        indp: *mut c_short,
        rlenp: *mut c_ushort,
        rcodep: *mut c_ushort,
        mode: u32,
    ) -> i32;

    type FnOciBindByPos = unsafe extern "C" fn(
        stmtp: *mut c_void,
        bindpp: *mut *mut c_void,
        errhp: *mut c_void,
        position: u32,
        valuep: *mut c_void,
        value_sz: c_int,
        dty: c_ushort,
        indp: *mut c_short,
        alenp: *mut c_ushort,
        rcodep: *mut c_ushort,
        maxarr_len: c_uint,
        curelep: *mut c_uint,
        mode: u32,
    ) -> i32;

    type FnOciStmtFetch2 = unsafe extern "C" fn(
        stmtp: *mut c_void,
        errhp: *mut c_void,
        nrows: u32,
        orientation: u16,
        fetch_offset: i32,
        mode: u32,
    ) -> i32;

    type FnOciTransCommit =
        unsafe extern "C" fn(svchp: *mut c_void, errhp: *mut c_void, flags: u32) -> i32;
    type FnOciTransRollback =
        unsafe extern "C" fn(svchp: *mut c_void, errhp: *mut c_void, flags: u32) -> i32;
    type FnOciBreak = unsafe extern "C" fn(hndlp: *mut c_void, errhp: *mut c_void) -> i32;

    struct OciSymbols {
        _lib: Library,
        env_create: FnOciEnvCreate,
        handle_alloc: FnOciHandleAlloc,
        handle_free: FnOciHandleFree,
        error_get: FnOciErrorGet,
        logon2: FnOciLogon2,
        logoff: FnOciLogoff,
        server_version: FnOciServerVersion,
        stmt_prepare2: FnOciStmtPrepare2,
        stmt_release: FnOciStmtRelease,
        stmt_execute: FnOciStmtExecute,
        attr_get: FnOciAttrGet,
        param_get: FnOciParamGet,
        define_by_pos: FnOciDefineByPos,
        bind_by_pos: FnOciBindByPos,
        stmt_fetch2: FnOciStmtFetch2,
        trans_commit: FnOciTransCommit,
        trans_rollback: FnOciTransRollback,
        oci_break: FnOciBreak,
    }

    impl OciSymbols {
        fn load(path: &Path, locale: Locale) -> RpcResult<Self> {
            unsafe {
                let lib = Library::new(path).map_err(|e| {
                    RpcError::bad_gateway(i18n::oci_load_lib_failed(locale, &path.display(), &e))
                })?;

                macro_rules! sym {
                    ($name:literal, $ty:ty) => {{
                        *lib.get::<$ty>($name).map_err(|e| {
                            let sym_name = String::from_utf8_lossy($name);
                            RpcError::bad_gateway(i18n::oci_missing_symbol(locale, &sym_name, &e))
                        })?
                    }};
                }

                let env_create = sym!(b"OCIEnvCreate\0", FnOciEnvCreate);
                let handle_alloc = sym!(b"OCIHandleAlloc\0", FnOciHandleAlloc);
                let handle_free = sym!(b"OCIHandleFree\0", FnOciHandleFree);
                let error_get = sym!(b"OCIErrorGet\0", FnOciErrorGet);
                let logon2 = sym!(b"OCILogon2\0", FnOciLogon2);
                let logoff = sym!(b"OCILogoff\0", FnOciLogoff);
                let server_version = sym!(b"OCIServerVersion\0", FnOciServerVersion);
                let stmt_prepare2 = sym!(b"OCIStmtPrepare2\0", FnOciStmtPrepare2);
                let stmt_release = sym!(b"OCIStmtRelease\0", FnOciStmtRelease);
                let stmt_execute = sym!(b"OCIStmtExecute\0", FnOciStmtExecute);
                let attr_get = sym!(b"OCIAttrGet\0", FnOciAttrGet);
                let param_get = sym!(b"OCIParamGet\0", FnOciParamGet);
                let define_by_pos = sym!(b"OCIDefineByPos\0", FnOciDefineByPos);
                let bind_by_pos = sym!(b"OCIBindByPos\0", FnOciBindByPos);
                let stmt_fetch2 = sym!(b"OCIStmtFetch2\0", FnOciStmtFetch2);
                let trans_commit = sym!(b"OCITransCommit\0", FnOciTransCommit);
                let trans_rollback = sym!(b"OCITransRollback\0", FnOciTransRollback);
                let oci_break = sym!(b"OCIBreak\0", FnOciBreak);

                Ok(Self {
                    _lib: lib,
                    env_create,
                    handle_alloc,
                    handle_free,
                    error_get,
                    logon2,
                    logoff,
                    server_version,
                    stmt_prepare2,
                    stmt_release,
                    stmt_execute,
                    attr_get,
                    param_get,
                    define_by_pos,
                    bind_by_pos,
                    stmt_fetch2,
                    trans_commit,
                    trans_rollback,
                    oci_break,
                })
            }
        }
    }

    struct OciHandleState {
        syms: OciSymbols,
        envhp: *mut c_void,
        errhp: *mut c_void,
        svchp: *mut c_void,
        in_tx: bool,
        closed: bool,
    }

    // SAFETY: All access to OCI handles is serialized behind `tokio::sync::Mutex` and OCI is
    // initialized with `OCI_THREADED`.
    unsafe impl Send for OciHandleState {}

    impl OciHandleState {
        fn last_error(&self, locale: Locale) -> String {
            let mut err_code: i32 = 0;
            let mut buf = [0u8; 1024];
            unsafe {
                let status = (self.syms.error_get)(
                    self.errhp,
                    1,
                    ptr::null_mut(),
                    &mut err_code,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    OCI_HTYPE_ERROR,
                );
                if status == OCI_SUCCESS || status == OCI_SUCCESS_WITH_INFO {
                    let msg = CStr::from_ptr(buf.as_ptr() as *const c_char)
                        .to_string_lossy()
                        .trim()
                        .to_string();
                    if !msg.is_empty() {
                        return msg;
                    }
                }
            }
            i18n::oci_error_code(locale, err_code)
        }

        fn check(&self, rc: i32, ctx: &str, locale: Locale) -> RpcResult<()> {
            if rc == OCI_SUCCESS || rc == OCI_SUCCESS_WITH_INFO {
                Ok(())
            } else {
                Err(RpcError::sql_error(i18n::oci_with_context(
                    locale,
                    ctx,
                    &self.last_error(locale),
                )))
            }
        }

        fn execute_sql(
            &self,
            sql: &str,
            params: &[CellValue],
            max_rows: usize,
            locale: Locale,
        ) -> RpcResult<QueryResponsePayload> {
            let rewritten = rewrite_qmark_to_oci_binds(sql);
            let mut stmthp: *mut c_void = ptr::null_mut();
            let rc = unsafe {
                (self.syms.stmt_prepare2)(
                    self.svchp,
                    &mut stmthp,
                    self.errhp,
                    rewritten.as_ptr(),
                    rewritten.len() as u32,
                    ptr::null(),
                    0,
                    OCI_NTV_SYNTAX,
                    OCI_DEFAULT,
                )
            };
            self.check(rc, i18n::oci_prepare_failed(locale), locale)?;

            // Keep CString buffers alive across execute
            let mut bound_cstrings: Vec<CString> = Vec::with_capacity(params.len());
            let mut indicators: Vec<c_short> = vec![0; params.len()];
            for (idx, p) in params.iter().enumerate() {
                let pos = (idx + 1) as u32;
                let mut bindp: *mut c_void = ptr::null_mut();
                let (ptr_val, len_val) = match p.as_text() {
                    Some(text) => {
                        let cs = CString::new(text.replace('\0', "")).unwrap_or_default();
                        let len = (cs.as_bytes_with_nul().len()) as c_int;
                        bound_cstrings.push(cs);
                        (
                            bound_cstrings.last().unwrap().as_ptr() as *mut c_void,
                            len,
                        )
                    }
                    None => {
                        indicators[idx] = -1;
                        bound_cstrings.push(CString::default());
                        (ptr::null_mut(), 0)
                    }
                };
                let brc = unsafe {
                    (self.syms.bind_by_pos)(
                        stmthp,
                        &mut bindp,
                        self.errhp,
                        pos,
                        ptr_val,
                        len_val,
                        SQLT_STR,
                        &mut indicators[idx],
                        ptr::null_mut(),
                        ptr::null_mut(),
                        0,
                        ptr::null_mut(),
                        OCI_DEFAULT,
                    )
                };
                if brc != OCI_SUCCESS && brc != OCI_SUCCESS_WITH_INFO {
                    unsafe {
                        (self.syms.stmt_release)(stmthp, self.errhp, ptr::null(), 0, OCI_DEFAULT);
                    }
                    return Err(RpcError::sql_error(i18n::oci_bind_failed(
                        locale,
                        pos,
                        &self.last_error(locale),
                    )));
                }
            }

            let mut stmt_type: u16 = 0;
            unsafe {
                let mut sz = std::mem::size_of::<u16>() as u32;
                (self.syms.attr_get)(
                    stmthp,
                    OCI_HTYPE_STMT,
                    &mut stmt_type as *mut u16 as *mut c_void,
                    &mut sz,
                    OCI_ATTR_STMT_TYPE,
                    self.errhp,
                );
            }

            let is_select = stmt_type == OCI_STMT_SELECT;
            let iters = if is_select { 0 } else { 1 };
            let exec_mode = if !is_select && !self.in_tx {
                OCI_COMMIT_ON_SUCCESS
            } else {
                OCI_DEFAULT
            };

            let exec_rc = unsafe {
                (self.syms.stmt_execute)(
                    self.svchp,
                    stmthp,
                    self.errhp,
                    iters,
                    0,
                    ptr::null(),
                    ptr::null_mut(),
                    exec_mode,
                )
            };
            if exec_rc != OCI_SUCCESS && exec_rc != OCI_SUCCESS_WITH_INFO {
                let err_msg = self.last_error(locale);
                unsafe {
                    (self.syms.stmt_release)(stmthp, self.errhp, ptr::null(), 0, OCI_DEFAULT);
                }
                return Err(RpcError::sql_error(err_msg));
            }

            if !is_select {
                let mut affected: u32 = 0;
                unsafe {
                    let mut sz = std::mem::size_of::<u32>() as u32;
                    (self.syms.attr_get)(
                        stmthp,
                        OCI_HTYPE_STMT,
                        &mut affected as *mut u32 as *mut c_void,
                        &mut sz,
                        OCI_ATTR_ROW_COUNT,
                        self.errhp,
                    );
                    (self.syms.stmt_release)(stmthp, self.errhp, ptr::null(), 0, OCI_DEFAULT);
                }
                return Ok(QueryResponsePayload {
                    columns: vec![],
                    rows: vec![],
                    affected_rows: affected as i64,
                    has_more: false,
                    warnings: vec![],
                    extra_result_sets: vec![],
                });
            }

            // Describe columns
            let mut col_count: u32 = 0;
            unsafe {
                let mut sz = std::mem::size_of::<u32>() as u32;
                (self.syms.attr_get)(
                    stmthp,
                    OCI_HTYPE_STMT,
                    &mut col_count as *mut u32 as *mut c_void,
                    &mut sz,
                    OCI_ATTR_PARAM_COUNT,
                    self.errhp,
                );
            }

            let mut columns = Vec::with_capacity(col_count as usize);
            let mut buffers: Vec<Vec<u8>> = Vec::with_capacity(col_count as usize);
            let mut fetch_inds: Vec<c_short> = vec![0; col_count as usize];
            let mut fetch_lens: Vec<c_ushort> = vec![0; col_count as usize];
            let mut seen = std::collections::HashMap::<String, usize>::new();

            for pos in 1..=col_count {
                let mut parmp: *mut c_void = ptr::null_mut();
                unsafe {
                    (self.syms.param_get)(
                        stmthp,
                        OCI_HTYPE_STMT,
                        self.errhp,
                        &mut parmp,
                        pos,
                    );
                }
                let mut name_ptr: *mut c_char = ptr::null_mut();
                let mut name_len: u32 = 0;
                let mut dtype: u16 = 0;
                let mut is_null: u8 = 1;
                unsafe {
                    (self.syms.attr_get)(
                        parmp,
                        OCI_DTYPE_PARAM,
                        &mut name_ptr as *mut *mut c_char as *mut c_void,
                        &mut name_len,
                        OCI_ATTR_NAME,
                        self.errhp,
                    );
                    let mut dsz = std::mem::size_of::<u16>() as u32;
                    (self.syms.attr_get)(
                        parmp,
                        OCI_DTYPE_PARAM,
                        &mut dtype as *mut u16 as *mut c_void,
                        &mut dsz,
                        OCI_ATTR_DATA_TYPE,
                        self.errhp,
                    );
                    let mut nsz = std::mem::size_of::<u8>() as u32;
                    (self.syms.attr_get)(
                        parmp,
                        OCI_DTYPE_PARAM,
                        &mut is_null as *mut u8 as *mut c_void,
                        &mut nsz,
                        OCI_ATTR_IS_NULL,
                        self.errhp,
                    );
                }
                let label = if !name_ptr.is_null() && name_len > 0 {
                    let slice = unsafe {
                        std::slice::from_raw_parts(name_ptr as *const u8, name_len as usize)
                    };
                    String::from_utf8_lossy(slice).to_string()
                } else {
                    format!("COL_{pos}")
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
                    type_name: Some(oci_type_name(dtype).to_string()),
                    nullable: is_null != 0,
                    source_table: None,
                    source_column: Some(label),
                    editable: false,
                });

                buffers.push(vec![0u8; 4096]);
            }

            for (idx, buf) in buffers.iter_mut().enumerate() {
                let mut defnp: *mut c_void = ptr::null_mut();
                let rc = unsafe {
                    (self.syms.define_by_pos)(
                        stmthp,
                        &mut defnp,
                        self.errhp,
                        (idx + 1) as u32,
                        buf.as_mut_ptr() as *mut c_void,
                        buf.len() as c_int,
                        SQLT_STR,
                        &mut fetch_inds[idx],
                        &mut fetch_lens[idx],
                        ptr::null_mut(),
                        OCI_DEFAULT,
                    )
                };
                if rc != OCI_SUCCESS && rc != OCI_SUCCESS_WITH_INFO {
                    unsafe {
                        (self.syms.stmt_release)(stmthp, self.errhp, ptr::null(), 0, OCI_DEFAULT);
                    }
                    return Err(RpcError::sql_error(i18n::oci_define_column_failed(
                        locale,
                        &self.last_error(locale),
                    )));
                }
            }

            let mut rows = Vec::new();
            let mut has_more = false;
            loop {
                let frc = unsafe {
                    (self.syms.stmt_fetch2)(stmthp, self.errhp, 1, OCI_FETCH_NEXT, 0, OCI_DEFAULT)
                };
                if frc == OCI_NO_DATA {
                    break;
                }
                if frc != OCI_SUCCESS && frc != OCI_SUCCESS_WITH_INFO {
                    let err_msg = self.last_error(locale);
                    unsafe {
                        (self.syms.stmt_release)(stmthp, self.errhp, ptr::null(), 0, OCI_DEFAULT);
                    }
                    return Err(RpcError::sql_error(err_msg));
                }
                if max_rows > 0 && rows.len() >= max_rows {
                    has_more = true;
                    break;
                }
                let mut row = Vec::with_capacity(col_count as usize);
                for idx in 0..(col_count as usize) {
                    if fetch_inds[idx] == -1 {
                        row.push(CellValue::Null);
                    } else {
                        let len = (fetch_lens[idx] as usize).min(buffers[idx].len());
                        let text = String::from_utf8_lossy(&buffers[idx][..len]).to_string();
                        row.push(CellValue::String(text));
                    }
                }
                rows.push(row);
            }

            unsafe {
                (self.syms.stmt_release)(stmthp, self.errhp, ptr::null(), 0, OCI_DEFAULT);
            }

            let _ = OCI_HTYPE_DESCRIBE;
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
                if !self.svchp.is_null() {
                    let _ = (self.syms.logoff)(self.svchp, self.errhp);
                    self.svchp = ptr::null_mut();
                }
                if !self.errhp.is_null() {
                    let _ = (self.syms.handle_free)(self.errhp, OCI_HTYPE_ERROR);
                    self.errhp = ptr::null_mut();
                }
                if !self.envhp.is_null() {
                    let _ = (self.syms.handle_free)(self.envhp, OCI_HTYPE_ENV);
                    self.envhp = ptr::null_mut();
                }
            }
        }
    }

    impl Drop for OciHandleState {
        fn drop(&mut self) {
            self.close_handles();
        }
    }

    pub struct OciSession {
        db_type: String,
        username: String,
        state: Arc<Mutex<OciHandleState>>,
    }

    impl OciSession {
        pub async fn connect(
            lib_path: &Path,
            req: &OpenSessionRequest,
            target: &OracleConnectTarget,
            locale: Locale,
        ) -> RpcResult<Self> {
            let lib_path = lib_path.to_path_buf();
            let username = req.username.clone();
            let password = req.password.clone();
            let connect_str = target.to_oci_connect_string();
            let default_schema = req.default_schema.clone();
            let db_type = if req.db_type.is_empty() {
                "oracle".to_string()
            } else {
                req.db_type.clone()
            };

            let state = tokio::task::spawn_blocking(move || -> RpcResult<OciHandleState> {
                let syms = OciSymbols::load(&lib_path, locale)?;
                let mut envhp: *mut c_void = ptr::null_mut();
                let rc = unsafe {
                    (syms.env_create)(
                        &mut envhp,
                        OCI_THREADED | OCI_OBJECT,
                        ptr::null_mut(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                        0,
                        ptr::null_mut(),
                    )
                };
                if rc != OCI_SUCCESS && rc != OCI_SUCCESS_WITH_INFO {
                    return Err(RpcError::bad_gateway(i18n::oci_env_create_failed(locale, rc)));
                }

                let mut errhp: *mut c_void = ptr::null_mut();
                let rc = unsafe {
                    (syms.handle_alloc)(envhp, &mut errhp, OCI_HTYPE_ERROR, 0, ptr::null_mut())
                };
                if rc != OCI_SUCCESS {
                    unsafe {
                        (syms.handle_free)(envhp, OCI_HTYPE_ENV);
                    }
                    return Err(RpcError::bad_gateway(i18n::oci_alloc_error_handle_failed(
                        locale,
                    )));
                }

                let mut svchp: *mut c_void = ptr::null_mut();
                let rc = unsafe {
                    (syms.logon2)(
                        envhp,
                        errhp,
                        &mut svchp,
                        username.as_ptr(),
                        username.len() as u32,
                        password.as_ptr(),
                        password.len() as u32,
                        connect_str.as_ptr(),
                        connect_str.len() as u32,
                        OCI_DEFAULT,
                    )
                };
                let state = OciHandleState {
                    syms,
                    envhp,
                    errhp,
                    svchp,
                    in_tx: false,
                    closed: false,
                };
                if rc != OCI_SUCCESS && rc != OCI_SUCCESS_WITH_INFO {
                    return Err(RpcError::bad_gateway(i18n::oci_login_failed(
                        locale,
                        &state.last_error(locale),
                    )));
                }
                if let Some(ns) = default_schema.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    let esc = ns.replace('"', "\"\"");
                    let _ = state.execute_sql(
                        &format!("ALTER SESSION SET CURRENT_SCHEMA = \"{esc}\""),
                        &[],
                        0,
                        locale,
                    );
                }
                Ok(state)
            })
            .await
            .map_err(|e| RpcError::bad_gateway(i18n::oci_connect_task_failed(locale, &e)))??;

            Ok(Self {
                db_type,
                username: req.username.clone(),
                state: Arc::new(Mutex::new(state)),
            })
        }
    }

    #[async_trait]
    impl AgentSessionHandle for OciSession {
        async fn ping(&self) -> RpcResult<()> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            guard.execute_sql("SELECT 1 FROM DUAL", &[], 1, locale)?;
            Ok(())
        }

        async fn server_info(&self) -> RpcResult<DatabaseServerInfo> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            let mut buf = [0u8; 512];
            let version = unsafe {
                let rc = (guard.syms.server_version)(
                    guard.svchp,
                    guard.errhp,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    OCI_HTYPE_SVCCTX as u8,
                );
                if rc == OCI_SUCCESS || rc == OCI_SUCCESS_WITH_INFO {
                    CStr::from_ptr(buf.as_ptr() as *const c_char)
                        .to_string_lossy()
                        .trim()
                        .to_string()
                } else {
                    "Oracle OCI".to_string()
                }
            };
            let current_ns = guard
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
                db_type: self.db_type.clone(),
                product_name: if self.db_type == "oceanbase-oracle" {
                    "OceanBase (Oracle Mode)".into()
                } else {
                    "Oracle".into()
                },
                product_version: version,
                driver_name: "zql-agent-oracle (OCI dynamic)".into(),
                current_namespace: current_ns,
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
            let _ = &guard.syms.oci_break;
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
            let mut guard = self.state.lock().await;
            guard.in_tx = true;
            Ok(())
        }

        async fn commit_transaction(&self) -> RpcResult<()> {
            let locale = i18n::current_locale();
            let mut guard = self.state.lock().await;
            let rc = unsafe { (guard.syms.trans_commit)(guard.svchp, guard.errhp, OCI_DEFAULT) };
            guard.in_tx = false;
            guard.check(rc, i18n::oci_commit_failed(locale), locale)
        }

        async fn rollback_transaction(&self) -> RpcResult<()> {
            let locale = i18n::current_locale();
            let mut guard = self.state.lock().await;
            let rc = unsafe { (guard.syms.trans_rollback)(guard.svchp, guard.errhp, OCI_DEFAULT) };
            guard.in_tx = false;
            guard.check(rc, i18n::oci_rollback_failed(locale), locale)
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
            guard.execute_sql(
                &format!("ALTER SESSION SET CURRENT_SCHEMA = \"{esc}\""),
                &[],
                0,
                locale,
            )?;
            Ok(())
        }

        async fn list_namespaces(&self) -> RpcResult<Vec<String>> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            let res = guard.execute_sql(
                "SELECT USERNAME FROM ALL_USERS ORDER BY USERNAME",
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
            let owner = super::normalize_oracle_owner(namespace, &self.username);
            let res = guard.execute_sql(
                super::ORACLE_LIST_OBJECTS_SQL,
                &[CellValue::String(owner.clone()), CellValue::String(owner)],
                0,
                locale,
            )?;
            Ok(res
                .rows
                .into_iter()
                .filter_map(|r| {
                    let name = r.get(1)?.as_text()?;
                    Some(RawObjectSummary {
                        schema_name: r.first().and_then(CellValue::as_text),
                        name,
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
            let owner = namespace
                .map(|s| s.to_ascii_uppercase())
                .unwrap_or_else(|| self.username.to_ascii_uppercase());
            let tbl = table.to_ascii_uppercase();

            let pk_res = guard.execute_sql(
                "SELECT cc.COLUMN_NAME FROM ALL_CONSTRAINTS c JOIN ALL_CONS_COLUMNS cc ON c.OWNER = cc.OWNER AND c.CONSTRAINT_NAME = cc.CONSTRAINT_NAME WHERE c.CONSTRAINT_TYPE = 'P' AND c.OWNER = ? AND c.TABLE_NAME = ?",
                &[CellValue::String(owner.clone()), CellValue::String(tbl.clone())],
                500,
                locale,
            )?;
            let pks: std::collections::HashSet<String> = pk_res
                .rows
                .into_iter()
                .filter_map(|r| r.into_iter().next().and_then(|v| v.as_text()))
                .collect();

            let res = guard.execute_sql(
                "SELECT col.COLUMN_NAME, col.DATA_TYPE, col.DATA_LENGTH, col.DATA_SCALE, col.NULLABLE, col.DATA_DEFAULT, com.COMMENTS FROM ALL_TAB_COLUMNS col LEFT JOIN ALL_COL_COMMENTS com ON com.OWNER = col.OWNER AND com.TABLE_NAME = col.TABLE_NAME AND com.COLUMN_NAME = col.COLUMN_NAME WHERE col.OWNER = ? AND col.TABLE_NAME = ? ORDER BY col.COLUMN_ID",
                &[CellValue::String(owner), CellValue::String(tbl)],
                2000,
                locale,
            )?;
            Ok(res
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
                            .unwrap_or_else(|| "VARCHAR2".into()),
                        column_size: r.get(2).and_then(CellValue::as_text).and_then(|s| s.parse().ok()),
                        decimal_digits: r.get(3).and_then(CellValue::as_text).and_then(|s| s.parse().ok()),
                        nullable: r.get(4).and_then(CellValue::as_text).as_deref() != Some("N"),
                        default_value: r.get(5).and_then(CellValue::as_text),
                        primary_key,
                        auto_increment: false,
                        remarks: r.get(6).and_then(CellValue::as_text),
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
            let owner = namespace
                .map(|s| s.to_ascii_uppercase())
                .unwrap_or_else(|| self.username.to_ascii_uppercase());
            let tbl = table.to_ascii_uppercase();
            let res = guard.execute_sql(
                "SELECT i.INDEX_NAME, i.UNIQUENESS, i.INDEX_TYPE, ic.COLUMN_NAME FROM ALL_INDEXES i JOIN ALL_IND_COLUMNS ic ON i.OWNER = ic.INDEX_OWNER AND i.INDEX_NAME = ic.INDEX_NAME WHERE i.TABLE_OWNER = ? AND i.TABLE_NAME = ? ORDER BY i.INDEX_NAME, ic.COLUMN_POSITION",
                &[CellValue::String(owner), CellValue::String(tbl)],
                2000,
                locale,
            )?;
            let mut map: Vec<IndexInfo> = Vec::new();
            for r in res.rows {
                let Some(idx_name) = r.first().and_then(CellValue::as_text) else {
                    continue;
                };
                let Some(col_name) = r.get(3).and_then(CellValue::as_text) else {
                    continue;
                };
                if let Some(existing) = map.iter_mut().find(|i| i.name == idx_name) {
                    existing.columns.push(col_name);
                } else {
                    let unique = r.get(1).and_then(CellValue::as_text).as_deref() == Some("UNIQUE");
                    let idx_type = r.get(2).and_then(CellValue::as_text);
                    map.push(IndexInfo {
                        name: idx_name,
                        unique,
                        columns: vec![col_name],
                        index_type: idx_type,
                        primary_key_backing: false,
                    });
                }
            }
            Ok(map)
        }

        async fn inspect_foreign_keys(
            &self,
            namespace: Option<&str>,
            table: &str,
        ) -> RpcResult<Vec<ForeignKeyInfo>> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            let owner = namespace
                .map(|s| s.to_ascii_uppercase())
                .unwrap_or_else(|| self.username.to_ascii_uppercase());
            let tbl = table.to_ascii_uppercase();
            let res = guard.execute_sql(
                "SELECT a.CONSTRAINT_NAME, a.COLUMN_NAME, c_pk.OWNER, c_pk.TABLE_NAME, b.COLUMN_NAME FROM ALL_CONS_COLUMNS a JOIN ALL_CONSTRAINTS c ON a.OWNER = c.OWNER AND a.CONSTRAINT_NAME = c.CONSTRAINT_NAME JOIN ALL_CONSTRAINTS c_pk ON c.R_OWNER = c_pk.OWNER AND c.R_CONSTRAINT_NAME = c_pk.CONSTRAINT_NAME JOIN ALL_CONS_COLUMNS b ON c_pk.OWNER = b.OWNER AND c_pk.CONSTRAINT_NAME = b.CONSTRAINT_NAME AND a.POSITION = b.POSITION WHERE c.CONSTRAINT_TYPE = 'R' AND c.OWNER = ? AND c.TABLE_NAME = ? ORDER BY a.CONSTRAINT_NAME, a.POSITION",
                &[CellValue::String(owner), CellValue::String(tbl)],
                1000,
                locale,
            )?;
            Ok(res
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
                .collect())
        }

        async fn inspect_ddl(
            &self,
            namespace: Option<&str>,
            object_name: &str,
            object_type: Option<&str>,
        ) -> RpcResult<Option<String>> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            let owner = namespace
                .map(|s| s.to_ascii_uppercase())
                .unwrap_or_else(|| self.username.to_ascii_uppercase());
            let obj_type = object_type.unwrap_or("TABLE").to_ascii_uppercase();
            let res = guard.execute_sql(
                "SELECT DBMS_METADATA.GET_DDL(?, ?, ?) FROM DUAL",
                &[
                    CellValue::String(obj_type),
                    CellValue::String(object_name.to_ascii_uppercase()),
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
            let _ = guard.execute_sql("BEGIN DBMS_OUTPUT.ENABLE(NULL); END;", &[], 0, locale);

            let qualified = match req.schema_name.as_deref() {
                Some(s) if !s.is_empty() => format!("\"{}\".{}", s.replace('"', "\"\""), req.name),
                _ => req.name.clone(),
            };
            let is_fn = req.kind.eq_ignore_ascii_case("FUNCTION");
            let mut in_binds = Vec::new();
            let mut placeholders = Vec::new();
            for p in &req.params {
                if !p.mode.eq_ignore_ascii_case("RETURN") {
                    in_binds.push(p.value.clone());
                    placeholders.push("?");
                }
            }
            let args = placeholders.join(", ");
            let (return_value, result_sets, affected_rows) = if is_fn {
                let sql = format!("SELECT {qualified}({args}) AS RETURN_VALUE FROM DUAL");
                let q = guard.execute_sql(&sql, &in_binds, req.max_rows, locale)?;
                let ret = q.rows.first().and_then(|r| r.first()).cloned();
                (ret, vec![], q.affected_rows)
            } else {
                let sql = format!("BEGIN {qualified}({args}); END;");
                let q = guard.execute_sql(&sql, &in_binds, 0, locale)?;
                (None, vec![], q.affected_rows)
            };

            Ok(RoutineInvokeResult {
                elapsed_ms: started.elapsed().as_millis() as u64,
                return_value,
                out_params: vec![],
                result_sets,
                output_lines: vec![],
                warnings: vec![],
                affected_rows,
            })
        }

        async fn inspect_routine_parameters(
            &self,
            _kind: Option<&str>,
            schema_name: Option<&str>,
            name: &str,
            specific_name: Option<&str>,
        ) -> RpcResult<Vec<RoutineParameterInfo>> {
            let locale = i18n::current_locale();
            let guard = self.state.lock().await;
            let owner = schema_name
                .map(|s| s.to_ascii_uppercase())
                .unwrap_or_else(|| self.username.to_ascii_uppercase());
            let (pkg_name, proc_name) = match name.split_once('.') {
                Some((p, n)) => (Some(p.to_ascii_uppercase()), n.to_ascii_uppercase()),
                None => (None, name.to_ascii_uppercase()),
            };
            let res = if let Some(pkg) = pkg_name {
                guard.execute_sql(
                    "SELECT ARGUMENT_NAME, IN_OUT, DATA_TYPE, POSITION, DATA_PRECISION, DATA_SCALE, OVERLOAD FROM ALL_ARGUMENTS WHERE OWNER = ? AND PACKAGE_NAME = ? AND OBJECT_NAME = ? ORDER BY POSITION",
                    &[CellValue::String(owner), CellValue::String(pkg), CellValue::String(proc_name)],
                    500,
                    locale,
                )?
            } else {
                guard.execute_sql(
                    "SELECT ARGUMENT_NAME, IN_OUT, DATA_TYPE, POSITION, DATA_PRECISION, DATA_SCALE, OVERLOAD FROM ALL_ARGUMENTS WHERE OWNER = ? AND PACKAGE_NAME IS NULL AND OBJECT_NAME = ? ORDER BY POSITION",
                    &[CellValue::String(owner), CellValue::String(proc_name)],
                    500,
                    locale,
                )?
            };

            let mut out = Vec::new();
            for r in res.rows {
                let overload = r.get(6).and_then(CellValue::as_text);
                if let Some(filter) = specific_name
                    && overload.as_deref() != Some(filter)
                {
                    continue;
                }
                let pos: i32 = r
                    .get(3)
                    .and_then(CellValue::as_text)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                let raw_name = r.first().and_then(CellValue::as_text);
                let mode = if pos == 0 && raw_name.is_none() {
                    "RETURN".to_string()
                } else {
                    match r.get(1).and_then(CellValue::as_text).as_deref() {
                        Some("IN/OUT") => "INOUT".to_string(),
                        Some("OUT") => "OUT".to_string(),
                        _ => "IN".to_string(),
                    }
                };
                out.push(RoutineParameterInfo {
                    name: raw_name.unwrap_or_else(|| "returnValue".to_string()),
                    mode,
                    type_name: r
                        .get(2)
                        .and_then(CellValue::as_text)
                        .unwrap_or_else(|| "VARCHAR2".to_string()),
                    jdbc_type: 12,
                    ordinal_position: pos,
                    nullable: true,
                    precision: r.get(4).and_then(CellValue::as_text).and_then(|s| s.parse().ok()),
                    scale: r.get(5).and_then(CellValue::as_text).and_then(|s| s.parse().ok()),
                    specific_name: overload,
                    remarks: None,
                });
            }
            Ok(out)
        }

        async fn close(&self) {
            let mut guard = self.state.lock().await;
            guard.close_handles();
        }
    }

    fn rewrite_qmark_to_oci_binds(sql: &str) -> String {
        let mut out = String::with_capacity(sql.len() + 16);
        let mut in_single = false;
        let mut idx = 1usize;
        for ch in sql.chars() {
            if ch == '\'' {
                in_single = !in_single;
                out.push(ch);
            } else if ch == '?' && !in_single {
                out.push(':');
                out.push_str(&idx.to_string());
                idx += 1;
            } else {
                out.push(ch);
            }
        }
        out
    }

    fn oci_type_name(dtype: u16) -> &'static str {
        match dtype {
            1 => "VARCHAR2",
            2 => "NUMBER",
            8 => "LONG",
            12 => "DATE",
            23 => "RAW",
            96 => "CHAR",
            100 => "BINARY_FLOAT",
            101 => "BINARY_DOUBLE",
            112 => "CLOB",
            113 => "BLOB",
            180 => "TIMESTAMP",
            181 => "TIMESTAMP WITH TIME ZONE",
            _ => "OTHER",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oracle_list_objects_fast_path_skips_comments_and_rownum_cap() {
        assert!(!ORACLE_LIST_OBJECTS_SQL.contains("ALL_TAB_COMMENTS"));
        assert!(!ORACLE_LIST_OBJECTS_SQL.to_ascii_uppercase().contains("ROWNUM"));
        assert!(ORACLE_LIST_OBJECTS_SQL.contains("ALL_TABLES"));
        assert!(ORACLE_LIST_OBJECTS_SQL.contains("ALL_VIEWS"));
        assert_eq!(ORACLE_LIST_OBJECTS_SQL.matches('?').count(), 2);
    }

    #[test]
    fn normalize_oracle_owner_trims_uppercases_and_falls_back() {
        assert_eq!(normalize_oracle_owner(Some("  hr "), "scott"), "HR");
        assert_eq!(normalize_oracle_owner(Some("   "), "scott"), "SCOTT");
        assert_eq!(normalize_oracle_owner(None, "scott"), "SCOTT");
    }
}
