use super::{
    ConnectParams, DatabaseServerInfo, DbParam, DbSession, RawObjectSummary, RawQueryResult,
    parse_endpoint, sanitize_jdbc_url_for_display,
};
use crate::i18n::drivers::{
    DriverMsg, format_init_tls_config_failed, format_pg_cancelled_or_timeout,
    format_pg_connect_failed, format_pg_db_error, format_pg_exec_failed,
    format_pg_int_out_of_range, format_pg_numeric_invalid_exp, format_pg_numeric_invalid_value,
    format_pg_param_adapt_failed, format_pg_parse_type_failed, format_pg_parse_type_with_err,
    format_pg_parse_url_failed, format_pg_timestamptz_missing_tz, format_pg_tls_connect_failed,
    format_sql_timeout,
};
use async_trait::async_trait;
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use futures::TryStreamExt as _;
use std::collections::HashMap;
use std::error::Error as StdError;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio_postgres::types::private::BytesMut;
use tokio_postgres::types::{FromSql, IsNull, Kind, ToSql, Type, to_sql_checked};
use tokio_postgres::{AsyncMessage, CancelToken, Client, Column, Config, NoTls, Row};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zql_core::{
    CellValue, ColumnInfo, DbType, ErrorCode, ForeignKeyInfo, IndexInfo, ResultColumn, ZqlError,
    ZqlResult,
};

pub struct PostgresSession {
    client: Client,
    notices: Arc<Mutex<Vec<String>>>,
    db_type: DbType,
    tls_config: Option<rustls::ClientConfig>,
    broken: AtomicBool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PgSslMode {
    Disable,
    Allow,
    Prefer,
    Require,
    VerifyCa,
    VerifyFull,
}

pub(crate) fn parse_pg_ssl_mode(raw: Option<&str>) -> PgSslMode {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("disable") => PgSslMode::Disable,
        Some("allow") => PgSslMode::Allow,
        Some("require") => PgSslMode::Require,
        Some("verify-ca") => PgSslMode::VerifyCa,
        Some("verify-full") => PgSslMode::VerifyFull,
        Some("prefer") | None => PgSslMode::Prefer,
        _ => PgSslMode::Prefer,
    }
}

static PG_TLS_CONFIG: std::sync::OnceLock<rustls::ClientConfig> = std::sync::OnceLock::new();

fn build_pg_tls_config() -> ZqlResult<rustls::ClientConfig> {
    let mut root_store = rustls::RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let native = rustls_native_certs::load_native_certs();
    for cert in native.certs {
        let _ = root_store.add(cert);
    }
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| ZqlError::internal(format_init_tls_config_failed(e)))?
        .with_root_certificates(root_store)
        .with_no_client_auth()
        .pipe_ok()
}

async fn cached_pg_tls_config() -> ZqlResult<rustls::ClientConfig> {
    if let Some(cfg) = PG_TLS_CONFIG.get() {
        return Ok(cfg.clone());
    }
    let locale = zql_core::i18n::current_locale();
    let cfg = tokio::task::spawn_blocking(move || {
        zql_core::i18n::with_locale(locale, build_pg_tls_config)
    })
    .await
    .map_err(|e| ZqlError::internal(format_init_tls_config_failed(e)))??;
    Ok(PG_TLS_CONFIG.get_or_init(|| cfg).clone())
}

trait PipeOk: Sized {
    fn pipe_ok(self) -> ZqlResult<Self> {
        Ok(self)
    }
}
impl PipeOk for rustls::ClientConfig {}

enum PgTlsConnectError {
    TlsInit(ZqlError),
    Connect(tokio_postgres::Error, bool),
}

async fn connect_pg_tls(
    cfg: &Config,
    notices: Arc<Mutex<Vec<String>>>,
) -> Result<(Client, rustls::ClientConfig), PgTlsConnectError> {
    let tls_cfg = cached_pg_tls_config()
        .await
        .map_err(PgTlsConnectError::TlsInit)?;
    let tls = tokio_postgres_rustls::MakeRustlsConnect::new(tls_cfg.clone());
    match cfg.connect(tls).await {
        Ok((client, mut conn)) => {
            tokio::spawn(async move {
                while let Some(msg) = futures::future::poll_fn(|cx| conn.poll_message(cx)).await {
                    if let Ok(AsyncMessage::Notice(n)) = msg
                        && let Ok(mut guard) = notices.lock()
                    {
                        guard.push(n.message().to_string());
                    }
                }
            });
            Ok((client, tls_cfg))
        }
        Err(err) => {
            let is_db_error = err.as_db_error().is_some();
            Err(PgTlsConnectError::Connect(err, is_db_error))
        }
    }
}

async fn connect_pg_plain(
    cfg: &Config,
    notices: Arc<Mutex<Vec<String>>>,
) -> Result<Client, (tokio_postgres::Error, bool)> {
    match cfg.connect(NoTls).await {
        Ok((client, mut conn)) => {
            tokio::spawn(async move {
                while let Some(msg) = futures::future::poll_fn(|cx| conn.poll_message(cx)).await {
                    if let Ok(AsyncMessage::Notice(n)) = msg
                        && let Ok(mut guard) = notices.lock()
                    {
                        guard.push(n.message().to_string());
                    }
                }
            });
            Ok(client)
        }
        Err(err) => {
            let is_db_error = err.as_db_error().is_some();
            Err((err, is_db_error))
        }
    }
}

impl PostgresSession {
    pub async fn connect(params: &ConnectParams) -> ZqlResult<Self> {
        let ep = parse_endpoint(params.db_type, &params.jdbc_url).ok_or_else(|| {
            ZqlError::bad_request(format_pg_parse_url_failed(&sanitize_jdbc_url_for_display(
                &params.jdbc_url,
            )))
        })?;
        let mut cfg = Config::new();
        cfg.host(&ep.host);
        cfg.port(ep.port);
        if !ep.database.is_empty() {
            cfg.dbname(&ep.database);
        }
        if !params.username.is_empty() {
            cfg.user(&params.username);
        }
        if !params.password.is_empty() {
            cfg.password(&params.password);
        }
        cfg.connect_timeout(std::time::Duration::from_secs(
            params.connect_timeout_secs.max(1),
        ));

        let ssl_mode_raw = ep
            .params
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("sslmode"))
            .map(|(_, v)| v.as_str());
        let ssl_mode = parse_pg_ssl_mode(ssl_mode_raw);

        let notices: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

        let (client, tls_config) = match ssl_mode {
            PgSslMode::Require | PgSslMode::VerifyCa | PgSslMode::VerifyFull => {
                let (client, tls_cfg) =
                    connect_pg_tls(&cfg, notices.clone())
                        .await
                        .map_err(|e| match e {
                            PgTlsConnectError::TlsInit(zerr) => zerr,
                            PgTlsConnectError::Connect(err, _) => ZqlError::new(
                                502,
                                ErrorCode::ConnectionTestFailed,
                                format_pg_tls_connect_failed(err),
                            ),
                        })?;
                (client, Some(tls_cfg))
            }
            PgSslMode::Prefer => match connect_pg_tls(&cfg, notices.clone()).await {
                Ok((client, tls_cfg)) => (client, Some(tls_cfg)),
                Err(PgTlsConnectError::TlsInit(zerr)) => return Err(zerr),
                Err(PgTlsConnectError::Connect(tls_err, true)) => {
                    // TLS succeeded and Postgres rejected credentials/database; do not retry plaintext
                    return Err(ZqlError::new(
                        502,
                        ErrorCode::ConnectionTestFailed,
                        format_pg_tls_connect_failed(tls_err),
                    ));
                }
                Err(PgTlsConnectError::Connect(tls_err, false)) => {
                    tracing::debug!(error = %tls_err, "PostgreSQL sslmode=prefer TLS handshake failed; falling back to plaintext");
                    let client =
                        connect_pg_plain(&cfg, notices.clone())
                            .await
                            .map_err(|(e, _)| {
                                ZqlError::new(
                                    502,
                                    ErrorCode::ConnectionTestFailed,
                                    format_pg_connect_failed(e),
                                )
                            })?;
                    (client, None)
                }
            },
            PgSslMode::Allow => match connect_pg_plain(&cfg, notices.clone()).await {
                Ok(client) => (client, None),
                Err((plain_err, true)) => {
                    return Err(ZqlError::new(
                        502,
                        ErrorCode::ConnectionTestFailed,
                        format_pg_connect_failed(plain_err),
                    ));
                }
                Err((_, false)) => {
                    let (client, tls_cfg) =
                        connect_pg_tls(&cfg, notices.clone())
                            .await
                            .map_err(|e| match e {
                                PgTlsConnectError::TlsInit(zerr) => zerr,
                                PgTlsConnectError::Connect(err, _) => ZqlError::new(
                                    502,
                                    ErrorCode::ConnectionTestFailed,
                                    format_pg_tls_connect_failed(err),
                                ),
                            })?;
                    (client, Some(tls_cfg))
                }
            },
            PgSslMode::Disable => {
                let client = connect_pg_plain(&cfg, notices.clone())
                    .await
                    .map_err(|(e, _)| {
                        ZqlError::new(
                            502,
                            ErrorCode::ConnectionTestFailed,
                            format_pg_connect_failed(e),
                        )
                    })?;
                (client, None)
            }
        };

        Ok(Self {
            client,
            notices,
            db_type: params.db_type,
            tls_config,
            broken: AtomicBool::new(false),
        })
    }

    fn drain_notices(&self) -> Vec<String> {
        self.notices
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default()
    }

    async fn send_cancel(&self, cancel_tok: CancelToken) {
        let cancel_timeout = std::time::Duration::from_secs(5);
        if let Some(ref tls_cfg) = self.tls_config {
            let tls = tokio_postgres_rustls::MakeRustlsConnect::new(tls_cfg.clone());
            let _ = tokio::time::timeout(cancel_timeout, cancel_tok.cancel_query(tls)).await;
        } else {
            let _ = tokio::time::timeout(cancel_timeout, cancel_tok.cancel_query(NoTls)).await;
        }
    }

    fn handle_pg_err(&self, err: tokio_postgres::Error) -> ZqlError {
        let should_mark_broken = err.is_closed()
            || err.as_db_error().is_none()
            || err.as_db_error().is_some_and(|d| {
                matches!(
                    d.code().code(),
                    "25P02" | "57014" | "57P01" | "57P02" | "57P03"
                )
            });
        if should_mark_broken {
            self.broken.store(true, Ordering::Release);
        }
        pg_err(err)
    }
}

fn pg_err(err: tokio_postgres::Error) -> ZqlError {
    if let Some(db_err) = err.as_db_error() {
        if db_err.code().code() == "57014" {
            return ZqlError::new(
                408,
                ErrorCode::SqlTimeout,
                format_pg_cancelled_or_timeout(db_err.message()),
            );
        }
        return ZqlError::bad_request(format_pg_db_error(db_err.code().code(), db_err.message()));
    }
    ZqlError::bad_request(format_pg_exec_failed(err))
}

// ── PostgreSQL Binary Wire Codecs (zero extra external crates) ───────────────

/// Universal SQL NULL parameter that `tokio-postgres` accepts for ANY column/parameter type.
#[derive(Debug)]
struct PgNull;

impl ToSql for PgNull {
    fn to_sql(
        &self,
        _ty: &Type,
        _out: &mut BytesMut,
    ) -> Result<IsNull, Box<dyn StdError + Sync + Send>> {
        Ok(IsNull::Yes)
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }

    to_sql_checked!();
}

/// Decodes PostgreSQL binary `NUMERIC` wire format into an exact decimal string without precision loss.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PgNumeric(String);

impl PgNumeric {
    fn decode_wire(raw: &[u8]) -> Result<String, Box<dyn StdError + Sync + Send>> {
        if raw.len() < 8 {
            return Err("invalid PostgreSQL numeric header length".into());
        }
        let ndigits = u16::from_be_bytes([raw[0], raw[1]]) as usize;
        let weight = i16::from_be_bytes([raw[2], raw[3]]) as i32;
        let sign = u16::from_be_bytes([raw[4], raw[5]]);
        let dscale = u16::from_be_bytes([raw[6], raw[7]]) as usize;

        if raw.len() < 8 + ndigits * 2 {
            return Err("truncated PostgreSQL numeric digits".into());
        }

        match sign {
            0xC000 => return Ok("NaN".into()),
            0xD000 => return Ok("Infinity".into()),
            0xF000 => return Ok("-Infinity".into()),
            0x0000 | 0x4000 => {}
            other => return Err(format!("unknown PostgreSQL numeric sign 0x{other:04x}").into()),
        }

        // Guard against corrupt huge weights/dscales
        if !(-10_000..=10_000).contains(&weight) || dscale > 20_000 {
            return Err("PostgreSQL numeric weight/dscale out of safe display range".into());
        }

        let mut digits = Vec::with_capacity(ndigits);
        for i in 0..ndigits {
            let off = 8 + i * 2;
            let d = u16::from_be_bytes([raw[off], raw[off + 1]]);
            if d > 9999 {
                return Err(format!("invalid PostgreSQL numeric base-10000 digit {d}").into());
            }
            digits.push(d);
        }

        let mut out = String::new();
        if sign == 0x4000 {
            out.push('-');
        }

        if weight < 0 || ndigits == 0 {
            out.push('0');
        } else {
            for idx in 0..=(weight as usize) {
                let d = digits.get(idx).copied().unwrap_or(0);
                if idx == 0 {
                    out.push_str(&d.to_string());
                } else {
                    out.push_str(&format!("{d:04}"));
                }
            }
        }

        if dscale > 0 {
            out.push('.');
            let groups = dscale.div_ceil(4);
            let mut frac = String::with_capacity(groups * 4);
            for g in 0..groups {
                let k = weight + 1 + g as i32;
                let d = if k < 0 || (k as usize) >= ndigits {
                    0u16
                } else {
                    digits[k as usize]
                };
                frac.push_str(&format!("{d:04}"));
            }
            out.push_str(&frac[..dscale]);
        }

        Ok(out)
    }

    fn encode_wire(s: &str) -> Result<Vec<u8>, String> {
        let trimmed = s.trim();
        if trimmed.eq_ignore_ascii_case("nan") {
            let mut out = Vec::with_capacity(8);
            out.extend_from_slice(&0u16.to_be_bytes());
            out.extend_from_slice(&0i16.to_be_bytes());
            out.extend_from_slice(&0xC000u16.to_be_bytes());
            out.extend_from_slice(&0u16.to_be_bytes());
            return Ok(out);
        }
        if trimmed.eq_ignore_ascii_case("infinity") || trimmed.eq_ignore_ascii_case("+infinity") {
            let mut out = Vec::with_capacity(8);
            out.extend_from_slice(&0u16.to_be_bytes());
            out.extend_from_slice(&0i16.to_be_bytes());
            out.extend_from_slice(&0xD000u16.to_be_bytes());
            out.extend_from_slice(&0u16.to_be_bytes());
            return Ok(out);
        }
        if trimmed.eq_ignore_ascii_case("-infinity") {
            let mut out = Vec::with_capacity(8);
            out.extend_from_slice(&0u16.to_be_bytes());
            out.extend_from_slice(&0i16.to_be_bytes());
            out.extend_from_slice(&0xF000u16.to_be_bytes());
            out.extend_from_slice(&0u16.to_be_bytes());
            return Ok(out);
        }

        let (neg, body) = if let Some(rest) = trimmed.strip_prefix('-') {
            (true, rest)
        } else if let Some(rest) = trimmed.strip_prefix('+') {
            (false, rest)
        } else {
            (false, trimmed)
        };
        if body.is_empty() {
            return Err(DriverMsg::PgNumericEmpty.text().into());
        }

        // Expand scientific notation safely with strict bounds BEFORE zero-fill to prevent OOM & overflow (P1-11)
        const MAX_PG_NUMERIC_SCALE: usize = 16_383;
        const MAX_PG_NUMERIC_INT_DIGITS: usize = 40_000;

        let (mantissa, exp10): (&str, i64) = if let Some(pos) = body.find(['e', 'E']) {
            let exp: i64 = body[pos + 1..]
                .parse()
                .map_err(|_| format_pg_numeric_invalid_exp(trimmed))?;
            (&body[..pos], exp)
        } else {
            (body, 0)
        };

        let (int_raw, frac_raw) = match mantissa.split_once('.') {
            Some((a, b)) => (a, b),
            None => (mantissa, ""),
        };
        if !int_raw.bytes().all(|b| b.is_ascii_digit())
            || !frac_raw.bytes().all(|b| b.is_ascii_digit())
            || (int_raw.is_empty() && frac_raw.is_empty())
        {
            return Err(format_pg_numeric_invalid_value(trimmed));
        }

        let mut all_digits = String::with_capacity(int_raw.len() + frac_raw.len());
        all_digits.push_str(int_raw);
        all_digits.push_str(frac_raw);

        // Compute decimal point position using checked i64 arithmetic (avoids i32 overflow on e.g. `.1e-2147483648`)
        let int_len = i64::try_from(int_raw.len())
            .map_err(|_| DriverMsg::PgNumericWeightOutOfRange.text().to_string())?;
        let dec_pos = int_len
            .checked_add(exp10)
            .ok_or_else(|| DriverMsg::PgNumericWeightOutOfRange.text().to_string())?;

        let (int_part, frac_part) = if dec_pos <= 0 {
            let zeros = dec_pos
                .checked_neg()
                .and_then(|z| usize::try_from(z).ok())
                .ok_or_else(|| DriverMsg::PgNumericScaleTooLong.text().to_string())?;
            let total_scale = zeros
                .checked_add(all_digits.len())
                .ok_or_else(|| DriverMsg::PgNumericScaleTooLong.text().to_string())?;
            if total_scale > MAX_PG_NUMERIC_SCALE {
                return Err(DriverMsg::PgNumericScaleTooLong.text().to_string());
            }
            let mut f = String::with_capacity(total_scale);
            for _ in 0..zeros {
                f.push('0');
            }
            f.push_str(&all_digits);
            (String::new(), f)
        } else {
            let dec_usize = usize::try_from(dec_pos)
                .map_err(|_| DriverMsg::PgNumericWeightOutOfRange.text().to_string())?;
            if dec_usize >= all_digits.len() {
                let first_nz = all_digits.bytes().position(|b| b != b'0');
                let sig_int_digits = match first_nz {
                    None => 0,
                    Some(idx) => dec_usize.saturating_sub(idx),
                };
                if sig_int_digits > MAX_PG_NUMERIC_INT_DIGITS {
                    return Err(DriverMsg::PgNumericWeightOutOfRange.text().to_string());
                }
                if first_nz.is_none() {
                    (String::new(), String::new())
                } else {
                    let zeros = dec_usize - all_digits.len();
                    let mut i_s = all_digits;
                    i_s.reserve(zeros);
                    for _ in 0..zeros {
                        i_s.push('0');
                    }
                    (i_s, String::new())
                }
            } else {
                let int_slice = &all_digits[..dec_usize];
                let frac_slice = &all_digits[dec_usize..];
                let sig_int = int_slice.trim_start_matches('0');
                if sig_int.len() > MAX_PG_NUMERIC_INT_DIGITS {
                    return Err(DriverMsg::PgNumericWeightOutOfRange.text().to_string());
                }
                if frac_slice.len() > MAX_PG_NUMERIC_SCALE {
                    return Err(DriverMsg::PgNumericScaleTooLong.text().to_string());
                }
                (int_slice.to_string(), frac_slice.to_string())
            }
        };

        let dscale = u16::try_from(frac_part.len())
            .map_err(|_| DriverMsg::PgNumericScaleTooLong.text().to_string())?;
        let int_trimmed = int_part.trim_start_matches('0');

        // Build base-10000 groups for integer part (right-aligned) and fractional part (left-aligned)
        let mut int_groups: Vec<u16> = Vec::new();
        if !int_trimmed.is_empty() {
            let rem = int_trimmed.len() % 4;
            let mut idx = 0;
            if rem > 0 {
                let v = int_trimmed[..rem]
                    .parse::<u16>()
                    .map_err(|_| format_pg_numeric_invalid_value(trimmed))?;
                int_groups.push(v);
                idx = rem;
            }
            while idx < int_trimmed.len() {
                let v = int_trimmed[idx..idx + 4]
                    .parse::<u16>()
                    .map_err(|_| format_pg_numeric_invalid_value(trimmed))?;
                int_groups.push(v);
                idx += 4;
            }
        }

        let mut frac_groups: Vec<u16> = Vec::new();
        if !frac_part.is_empty() {
            let mut idx = 0;
            while idx < frac_part.len() {
                let end = (idx + 4).min(frac_part.len());
                let chunk = &frac_part[idx..end];
                let mut val = chunk
                    .parse::<u16>()
                    .map_err(|_| format_pg_numeric_invalid_value(trimmed))?;
                for _ in 0..(4 - chunk.len()) {
                    val *= 10;
                }
                frac_groups.push(val);
                idx += 4;
            }
        }

        let mut combined: Vec<u16> = Vec::with_capacity(int_groups.len() + frac_groups.len());
        let mut weight: i32 = int_groups.len() as i32 - 1;
        combined.extend_from_slice(&int_groups);
        combined.extend_from_slice(&frac_groups);

        // Strip leading zero groups (adjusting weight) and trailing zero groups
        let first_nz = combined.iter().position(|&d| d != 0);
        let (final_digits, final_weight, sign) = match first_nz {
            None => (Vec::new(), 0i16, 0x0000u16),
            Some(start) => {
                weight -= start as i32;
                let mut slice = combined[start..].to_vec();
                while slice.last() == Some(&0) {
                    slice.pop();
                }
                let w = i16::try_from(weight)
                    .map_err(|_| DriverMsg::PgNumericWeightOutOfRange.text().to_string())?;
                (slice, w, if neg { 0x4000u16 } else { 0x0000u16 })
            }
        };

        let ndigits = u16::try_from(final_digits.len())
            .map_err(|_| DriverMsg::PgNumericTooManyDigits.text().to_string())?;
        let mut out = Vec::with_capacity(8 + final_digits.len() * 2);
        out.extend_from_slice(&ndigits.to_be_bytes());
        out.extend_from_slice(&final_weight.to_be_bytes());
        out.extend_from_slice(&sign.to_be_bytes());
        out.extend_from_slice(&dscale.to_be_bytes());
        for d in final_digits {
            out.extend_from_slice(&d.to_be_bytes());
        }
        Ok(out)
    }
}

impl<'a> FromSql<'a> for PgNumeric {
    fn from_sql(_ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn StdError + Sync + Send>> {
        Ok(Self(Self::decode_wire(raw)?))
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::NUMERIC
    }
}

impl ToSql for PgNumeric {
    fn to_sql(
        &self,
        _ty: &Type,
        out: &mut BytesMut,
    ) -> Result<IsNull, Box<dyn StdError + Sync + Send>> {
        let encoded = Self::encode_wire(&self.0)?;
        out.extend_from_slice(&encoded);
        Ok(IsNull::No)
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::NUMERIC
    }

    to_sql_checked!();
}

/// Decodes PostgreSQL `INET` / `CIDR` binary wire format.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PgInet(String);

impl PgInet {
    fn decode_wire(raw: &[u8]) -> Result<String, Box<dyn StdError + Sync + Send>> {
        if raw.len() < 4 {
            return Err("invalid PostgreSQL inet/cidr header".into());
        }
        let family = raw[0];
        let bits = raw[1];
        let is_cidr = raw[2];
        let addr_len = raw[3] as usize;
        if raw.len() < 4 + addr_len {
            return Err("truncated PostgreSQL inet/cidr payload".into());
        }
        let (ip, max_bits) = match (family, addr_len) {
            (2, 4) => (
                IpAddr::V4(Ipv4Addr::new(raw[4], raw[5], raw[6], raw[7])),
                32u8,
            ),
            (3, 16) => {
                let mut oct = [0u8; 16];
                oct.copy_from_slice(&raw[4..20]);
                (IpAddr::V6(Ipv6Addr::from(oct)), 128u8)
            }
            _ => return Err(format!("unsupported PG inet family={family} len={addr_len}").into()),
        };
        if is_cidr != 0 || bits != max_bits {
            Ok(format!("{ip}/{bits}"))
        } else {
            Ok(ip.to_string())
        }
    }
}

impl<'a> FromSql<'a> for PgInet {
    fn from_sql(_ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn StdError + Sync + Send>> {
        Ok(Self(Self::decode_wire(raw)?))
    }

    fn accepts(ty: &Type) -> bool {
        matches!(*ty, Type::INET | Type::CIDR)
    }
}

fn read_be_i32(raw: &[u8], offset: usize) -> Option<i32> {
    let bytes: [u8; 4] = raw.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    Some(i32::from_be_bytes(bytes))
}

fn read_be_u32(raw: &[u8], offset: usize) -> Option<u32> {
    let bytes: [u8; 4] = raw.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_be_bytes(bytes))
}

fn read_be_i64(raw: &[u8], offset: usize) -> Option<i64> {
    let bytes: [u8; 8] = raw.get(offset..offset.checked_add(8)?)?.try_into().ok()?;
    Some(i64::from_be_bytes(bytes))
}

fn read_be_f32(raw: &[u8], offset: usize) -> Option<f32> {
    let bytes: [u8; 4] = raw.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    Some(f32::from_be_bytes(bytes))
}

fn read_be_f64(raw: &[u8], offset: usize) -> Option<f64> {
    let bytes: [u8; 8] = raw.get(offset..offset.checked_add(8)?)?.try_into().ok()?;
    Some(f64::from_be_bytes(bytes))
}

/// Decodes PostgreSQL `TIMETZ` binary wire format (8-byte microsec + 4-byte tz offset).
#[derive(Debug, Clone, PartialEq, Eq)]
struct PgTimeTz(String);

impl PgTimeTz {
    fn decode_wire(raw: &[u8]) -> Result<String, Box<dyn StdError + Sync + Send>> {
        let micros = read_be_i64(raw, 0).ok_or("invalid PostgreSQL timetz length")?;
        let pg_tz_secs = read_be_i32(raw, 8).ok_or("invalid PostgreSQL timetz length")?;
        let secs = (micros / 1_000_000).rem_euclid(86_400) as u32;
        let nanos = ((micros % 1_000_000).unsigned_abs() as u32) * 1_000;
        let time = NaiveTime::from_num_seconds_from_midnight_opt(secs, nanos)
            .ok_or("invalid PostgreSQL timetz time")?;
        // PG stores timezone offset as seconds WEST of UTC; ISO 8601 is EAST of UTC.
        // Widen to i64 before negating to avoid i32::MIN overflow.
        let iso_secs = -i64::from(pg_tz_secs);
        let sign = if iso_secs < 0 { '-' } else { '+' };
        let abs = iso_secs.unsigned_abs();
        let hh = abs / 3600;
        let mm = (abs % 3600) / 60;
        let ss = abs % 60;
        if ss == 0 {
            Ok(format!("{time}{sign}{hh:02}:{mm:02}"))
        } else {
            Ok(format!("{time}{sign}{hh:02}:{mm:02}:{ss:02}"))
        }
    }
}

impl<'a> FromSql<'a> for PgTimeTz {
    fn from_sql(_ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn StdError + Sync + Send>> {
        Ok(Self(Self::decode_wire(raw)?))
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::TIMETZ
    }
}

/// Decodes PostgreSQL `INTERVAL` binary wire format (8-byte usec + 4-byte days + 4-byte months).
#[derive(Debug, Clone, PartialEq, Eq)]
struct PgInterval(String);

impl PgInterval {
    fn decode_wire(raw: &[u8]) -> Result<String, Box<dyn StdError + Sync + Send>> {
        let micros = read_be_i64(raw, 0).ok_or("invalid PostgreSQL interval length")?;
        let days = read_be_i32(raw, 8).ok_or("invalid PostgreSQL interval length")?;
        let months = read_be_i32(raw, 12).ok_or("invalid PostgreSQL interval length")?;

        let mut parts = Vec::new();
        let years = months / 12;
        let rem_months = months % 12;
        if years != 0 {
            parts.push(format!(
                "{years} {}",
                if years.unsigned_abs() == 1 {
                    "year"
                } else {
                    "years"
                }
            ));
        }
        if rem_months != 0 {
            parts.push(format!(
                "{rem_months} {}",
                if rem_months.unsigned_abs() == 1 {
                    "mon"
                } else {
                    "mons"
                }
            ));
        }
        if days != 0 {
            parts.push(format!(
                "{days} {}",
                if days.unsigned_abs() == 1 {
                    "day"
                } else {
                    "days"
                }
            ));
        }
        if micros != 0 || parts.is_empty() {
            let sign = if micros < 0 { "-" } else { "" };
            let abs = micros.unsigned_abs();
            let total_secs = abs / 1_000_000;
            let rem_us = abs % 1_000_000;
            let hh = total_secs / 3600;
            let mm = (total_secs % 3600) / 60;
            let ss = total_secs % 60;
            if rem_us > 0 {
                parts.push(format!("{sign}{hh:02}:{mm:02}:{ss:02}.{rem_us:06}"));
            } else {
                parts.push(format!("{sign}{hh:02}:{mm:02}:{ss:02}"));
            }
        }
        Ok(parts.join(" "))
    }
}

impl<'a> FromSql<'a> for PgInterval {
    fn from_sql(_ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn StdError + Sync + Send>> {
        Ok(Self(Self::decode_wire(raw)?))
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::INTERVAL
    }
}

/// Zero-DOM `JSON` / `JSONB` decoder that reads the raw UTF-8 wire slice directly
/// instead of parsing into `serde_json::Value` and re-serializing back to `String`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PgRawJson(String);

impl<'a> FromSql<'a> for PgRawJson {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn StdError + Sync + Send>> {
        let slice = if *ty == Type::JSONB {
            match raw.first() {
                Some(&1) => &raw[1..],
                Some(&v) => return Err(format!("unsupported PostgreSQL jsonb version: {v}").into()),
                None => return Err("empty PostgreSQL jsonb payload".into()),
            }
        } else {
            raw
        };
        let text = std::str::from_utf8(slice)?;
        Ok(Self(text.to_owned()))
    }

    fn accepts(ty: &Type) -> bool {
        matches!(*ty, Type::JSON | Type::JSONB)
    }
}

/// Decodes PostgreSQL `MACADDR` / `MACADDR8` and `MONEY`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PgMacAddr(String);

impl<'a> FromSql<'a> for PgMacAddr {
    fn from_sql(_ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn StdError + Sync + Send>> {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let cap = raw.len().saturating_mul(3).saturating_sub(1);
        let mut out = String::with_capacity(cap);
        for (i, &b) in raw.iter().enumerate() {
            if i > 0 {
                out.push(':');
            }
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
        Ok(Self(out))
    }

    fn accepts(ty: &Type) -> bool {
        matches!(*ty, Type::MACADDR | Type::MACADDR8)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PgMoney(String);

impl<'a> FromSql<'a> for PgMoney {
    fn from_sql(_ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn StdError + Sync + Send>> {
        if raw.len() != 8 {
            return Err("invalid PostgreSQL money length".into());
        }
        let cents = read_be_i64(raw, 0).ok_or("invalid PostgreSQL money length")?;
        let sign = if cents < 0 { "-" } else { "" };
        let abs = cents.unsigned_abs();
        Ok(Self(format!("{sign}{}.{:02}", abs / 100, abs % 100)))
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::MONEY
    }
}

fn format_pg_array_element(val: &str) -> String {
    let needs_quotes = val.is_empty()
        || val.eq_ignore_ascii_case("null")
        || val
            .chars()
            .any(|c| matches!(c, ',' | '{' | '}' | '"' | '\\') || c.is_ascii_whitespace());
    if !needs_quotes {
        return val.to_string();
    }
    let mut out = String::with_capacity(val.len() + 2);
    out.push('"');
    for c in val.chars() {
        if c == '\\' || c == '"' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn format_pg_array_dims(dims: &[usize], items: &[String], cursor: &mut usize, out: &mut String) {
    out.push('{');
    if let Some((&dim_len, rest)) = dims.split_first() {
        for i in 0..dim_len {
            if i > 0 {
                out.push(',');
            }
            if rest.is_empty() {
                if let Some(elem) = items.get(*cursor) {
                    out.push_str(elem);
                }
                *cursor += 1;
            } else {
                format_pg_array_dims(rest, items, cursor, out);
            }
        }
    }
    out.push('}');
}

/// Generic PostgreSQL binary array decoder supporting arbitrary element types,
/// multi-dimensional arrays, and proper PostgreSQL element quoting/escaping (P2-2).
#[derive(Debug, Clone, PartialEq, Eq)]
struct PgGenericArray(String);

impl PgGenericArray {
    fn decode_wire(elem_ty: &Type, raw: &[u8]) -> Result<String, Box<dyn StdError + Sync + Send>> {
        let ndim = read_be_i32(raw, 0).ok_or("invalid PostgreSQL array header")?;
        if raw.len() < 12 {
            return Err("invalid PostgreSQL array header".into());
        }
        if !(0..=64).contains(&ndim) {
            return Err(format!("invalid PostgreSQL array ndim={ndim}").into());
        }
        let mut pos = 12usize;
        let mut dims: Vec<usize> = Vec::with_capacity(ndim as usize);
        let mut total_elems: usize = if ndim == 0 { 0 } else { 1 };
        for _ in 0..ndim {
            let dim = read_be_i32(raw, pos).ok_or("truncated PostgreSQL array dimensions")?;
            if pos + 8 > raw.len() {
                return Err("truncated PostgreSQL array dimensions".into());
            }
            if dim < 0 {
                return Err("negative PostgreSQL array dimension".into());
            }
            let udim = dim as usize;
            dims.push(udim);
            total_elems = total_elems
                .checked_mul(udim)
                .ok_or("PostgreSQL array element count overflow")?;
            pos += 8;
        }
        // Guard against forged huge dimensions before allocating `items`
        let min_elem_bytes = total_elems
            .checked_mul(4)
            .ok_or("PostgreSQL array element count overflow")?;
        if pos.saturating_add(min_elem_bytes) > raw.len() {
            return Err("truncated PostgreSQL array elements".into());
        }

        let mut items = Vec::with_capacity(total_elems);
        for _ in 0..total_elems {
            let len = read_be_i32(raw, pos).ok_or("truncated PostgreSQL array element length")?;
            pos += 4;
            if len < 0 {
                items.push("NULL".to_string());
                continue;
            }
            let ulen = len as usize;
            let end = pos
                .checked_add(ulen)
                .filter(|&e| e <= raw.len())
                .ok_or("truncated PostgreSQL array element bytes")?;
            let slice = &raw[pos..end];
            pos = end;
            let decoded = decode_single_wire_value(elem_ty, slice);
            items.push(format_pg_array_element(&decoded));
        }
        if dims.is_empty() {
            return Ok("{}".into());
        }
        let mut out = String::new();
        let mut cursor = 0usize;
        format_pg_array_dims(&dims, &items, &mut cursor, &mut out);
        Ok(out)
    }
}

impl<'a> FromSql<'a> for PgGenericArray {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn StdError + Sync + Send>> {
        if let Kind::Array(elem_ty) = ty.kind() {
            Ok(Self(Self::decode_wire(elem_ty, raw)?))
        } else {
            Err("expected PostgreSQL array type".into())
        }
    }

    fn accepts(ty: &Type) -> bool {
        matches!(ty.kind(), Kind::Array(_))
    }
}

/// Universal non-null fallback decoder: accepts ANY PostgreSQL type so non-null values NEVER silently turn into `CellValue::Null`.
#[derive(Debug, Clone)]
struct PgFallbackValue(String);

impl<'a> FromSql<'a> for PgFallbackValue {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn StdError + Sync + Send>> {
        Ok(Self(decode_single_wire_value(ty, raw)))
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }
}

fn decode_single_wire_value(ty: &Type, raw: &[u8]) -> String {
    match *ty {
        Type::BOOL => {
            if raw.first().copied().unwrap_or(0) != 0 {
                "true".into()
            } else {
                "false".into()
            }
        }
        Type::INT2 if raw.len() == 2 => i16::from_be_bytes([raw[0], raw[1]]).to_string(),
        Type::INT4 if raw.len() == 4 => read_be_i32(raw, 0)
            .map(|v| v.to_string())
            .unwrap_or_else(|| format_pg_hex(raw)),
        Type::INT8 if raw.len() == 8 => read_be_i64(raw, 0)
            .map(|v| v.to_string())
            .unwrap_or_else(|| format_pg_hex(raw)),
        Type::OID if raw.len() == 4 => read_be_u32(raw, 0)
            .map(|v| v.to_string())
            .unwrap_or_else(|| format_pg_hex(raw)),
        Type::FLOAT4 if raw.len() == 4 => read_be_f32(raw, 0)
            .map(|v| v.to_string())
            .unwrap_or_else(|| format_pg_hex(raw)),
        Type::FLOAT8 if raw.len() == 8 => read_be_f64(raw, 0)
            .map(|v| v.to_string())
            .unwrap_or_else(|| format_pg_hex(raw)),
        Type::NUMERIC => PgNumeric::decode_wire(raw).unwrap_or_else(|_| format_pg_hex(raw)),
        Type::UUID if raw.len() == 16 => Uuid::from_slice(raw)
            .map(|u| u.to_string())
            .unwrap_or_else(|_| format_pg_hex(raw)),
        Type::DATE => {
            if let Some(days) = read_be_i32(raw, 0)
                && raw.len() == 4
            {
                if days == i32::MAX {
                    return "infinity".into();
                }
                if days == i32::MIN {
                    return "-infinity".into();
                }
            }
            NaiveDate::from_sql(ty, raw)
                .map(|d| d.format("%Y-%m-%d").to_string())
                .unwrap_or_else(|_| format_pg_hex(raw))
        }
        Type::TIME => NaiveTime::from_sql(ty, raw)
            .map(|t| t.to_string())
            .unwrap_or_else(|_| format_pg_hex(raw)),
        Type::TIMETZ => PgTimeTz::decode_wire(raw).unwrap_or_else(|_| format_pg_hex(raw)),
        Type::TIMESTAMP => {
            if let Some(us) = read_be_i64(raw, 0)
                && raw.len() == 8
            {
                if us == i64::MAX {
                    return "infinity".into();
                }
                if us == i64::MIN {
                    return "-infinity".into();
                }
            }
            NaiveDateTime::from_sql(ty, raw)
                .map(|dt| dt.to_string())
                .unwrap_or_else(|_| format_pg_hex(raw))
        }
        Type::TIMESTAMPTZ => {
            if let Some(us) = read_be_i64(raw, 0)
                && raw.len() == 8
            {
                if us == i64::MAX {
                    return "infinity".into();
                }
                if us == i64::MIN {
                    return "-infinity".into();
                }
            }
            DateTime::<Utc>::from_sql(ty, raw)
                .map(|dt| dt.to_rfc3339())
                .unwrap_or_else(|_| format_pg_hex(raw))
        }
        Type::INET | Type::CIDR => PgInet::decode_wire(raw).unwrap_or_else(|_| format_pg_hex(raw)),
        Type::INTERVAL => PgInterval::decode_wire(raw).unwrap_or_else(|_| format_pg_hex(raw)),
        Type::JSONB => {
            // JSONB binary format starts with 1-byte version (0x01) followed by UTF-8 JSON
            let json_bytes = if raw.first() == Some(&1) {
                &raw[1..]
            } else {
                raw
            };
            String::from_utf8(json_bytes.to_vec()).unwrap_or_else(|_| format_pg_hex(raw))
        }
        Type::BYTEA => format_pg_hex(raw),
        _ => {
            if let Ok(s) = std::str::from_utf8(raw)
                && !s
                    .bytes()
                    .any(|b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r'))
            {
                s.to_string()
            } else {
                format_pg_hex(raw)
            }
        }
    }
}

fn format_pg_hex(bytes: &[u8]) -> String {
    super::encode_hex_prefixed("\\x", bytes)
}

// ── Type-aware Parameter Binding (BUG-06) ────────────────────────────────────

#[derive(Debug)]
enum PgBind {
    Null(PgNull),
    Bool(bool),
    Int2(i16),
    Int4(i32),
    Int8(i64),
    Oid(u32),
    Float4(f32),
    Float8(f64),
    Numeric(PgNumeric),
    Date(NaiveDate),
    Time(NaiveTime),
    Timestamp(NaiveDateTime),
    Timestamptz(DateTime<Utc>),
    Uuid(Uuid),
    Json(serde_json::Value),
    Bytes(Vec<u8>),
    Text(String),
}

fn adapt_pg_param(val: &CellValue, target_ty: Option<&Type>, idx: usize) -> ZqlResult<PgBind> {
    let bad = |msg: String| ZqlError::bad_request(format_pg_param_adapt_failed(idx + 1, &msg));
    match val {
        CellValue::Null => Ok(PgBind::Null(PgNull)),
        CellValue::Bool(b) => match target_ty {
            Some(ty) if *ty == Type::INT2 => Ok(PgBind::Int2(i16::from(*b))),
            Some(ty) if *ty == Type::INT4 => Ok(PgBind::Int4(i32::from(*b))),
            Some(ty) if *ty == Type::INT8 => Ok(PgBind::Int8(i64::from(*b))),
            Some(ty) if matches!(*ty, Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME) => {
                Ok(PgBind::Text(if *b { "true" } else { "false" }.into()))
            }
            _ => Ok(PgBind::Bool(*b)),
        },
        CellValue::Int(n) => match target_ty {
            Some(ty) if *ty == Type::INT2 => i16::try_from(*n)
                .map(PgBind::Int2)
                .map_err(|_| bad(format_pg_int_out_of_range(*n, "INT2"))),
            Some(ty) if *ty == Type::INT4 => i32::try_from(*n)
                .map(PgBind::Int4)
                .map_err(|_| bad(format_pg_int_out_of_range(*n, "INT4"))),
            Some(ty) if *ty == Type::INT8 => Ok(PgBind::Int8(*n)),
            Some(ty) if *ty == Type::OID => u32::try_from(*n)
                .map(PgBind::Oid)
                .map_err(|_| bad(format_pg_int_out_of_range(*n, "OID"))),
            Some(ty) if *ty == Type::FLOAT4 => Ok(PgBind::Float4(*n as f32)),
            Some(ty) if *ty == Type::FLOAT8 => Ok(PgBind::Float8(*n as f64)),
            Some(ty) if *ty == Type::NUMERIC => Ok(PgBind::Numeric(PgNumeric(n.to_string()))),
            Some(ty) if *ty == Type::BOOL => Ok(PgBind::Bool(*n != 0)),
            Some(ty) if matches!(*ty, Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME) => {
                Ok(PgBind::Text(n.to_string()))
            }
            _ => Ok(PgBind::Int8(*n)),
        },
        CellValue::Float(f) => match target_ty {
            Some(ty) if *ty == Type::FLOAT4 => Ok(PgBind::Float4(*f as f32)),
            Some(ty) if *ty == Type::FLOAT8 => Ok(PgBind::Float8(*f)),
            Some(ty) if *ty == Type::NUMERIC => Ok(PgBind::Numeric(PgNumeric(f.to_string()))),
            Some(ty) if *ty == Type::INT2 => Ok(PgBind::Int2(*f as i16)),
            Some(ty) if *ty == Type::INT4 => Ok(PgBind::Int4(*f as i32)),
            Some(ty) if *ty == Type::INT8 => Ok(PgBind::Int8(*f as i64)),
            Some(ty) if matches!(*ty, Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME) => {
                Ok(PgBind::Text(f.to_string()))
            }
            _ => Ok(PgBind::Float8(*f)),
        },
        CellValue::String(s) => match target_ty {
            Some(ty) if *ty == Type::INT2 => s
                .trim()
                .parse::<i16>()
                .map(PgBind::Int2)
                .map_err(|e| bad(format_pg_parse_type_with_err(s, "INT2", e))),
            Some(ty) if *ty == Type::INT4 => s
                .trim()
                .parse::<i32>()
                .map(PgBind::Int4)
                .map_err(|e| bad(format_pg_parse_type_with_err(s, "INT4", e))),
            Some(ty) if *ty == Type::INT8 => s
                .trim()
                .parse::<i64>()
                .map(PgBind::Int8)
                .map_err(|e| bad(format_pg_parse_type_with_err(s, "INT8", e))),
            Some(ty) if *ty == Type::OID => s
                .trim()
                .parse::<u32>()
                .map(PgBind::Oid)
                .map_err(|e| bad(format_pg_parse_type_with_err(s, "OID", e))),
            Some(ty) if *ty == Type::FLOAT4 => s
                .trim()
                .parse::<f32>()
                .map(PgBind::Float4)
                .map_err(|e| bad(format_pg_parse_type_with_err(s, "FLOAT4", e))),
            Some(ty) if *ty == Type::FLOAT8 => s
                .trim()
                .parse::<f64>()
                .map(PgBind::Float8)
                .map_err(|e| bad(format_pg_parse_type_with_err(s, "FLOAT8", e))),
            Some(ty) if *ty == Type::NUMERIC => {
                PgNumeric::encode_wire(s).map_err(bad)?;
                Ok(PgBind::Numeric(PgNumeric(s.trim().to_string())))
            }
            Some(ty) if *ty == Type::BOOL => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "t" | "1" | "yes" | "on" => Ok(PgBind::Bool(true)),
                "false" | "f" | "0" | "no" | "off" => Ok(PgBind::Bool(false)),
                _ => Err(bad(format_pg_parse_type_failed(s, "BOOL"))),
            },
            Some(ty) if *ty == Type::UUID => Uuid::parse_str(s.trim())
                .map(PgBind::Uuid)
                .map_err(|e| bad(format_pg_parse_type_with_err(s, "UUID", e))),
            Some(ty) if *ty == Type::DATE => NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
                .map(PgBind::Date)
                .map_err(|e| bad(format_pg_parse_type_with_err(s, "DATE", e))),
            Some(ty) if *ty == Type::TIME => parse_pg_time(s.trim())
                .map(PgBind::Time)
                .ok_or_else(|| bad(format_pg_parse_type_failed(s, "TIME"))),
            Some(ty) if *ty == Type::TIMESTAMP => parse_pg_timestamp(s.trim())
                .map(PgBind::Timestamp)
                .ok_or_else(|| bad(format_pg_parse_type_failed(s, "TIMESTAMP"))),
            Some(ty) if *ty == Type::TIMESTAMPTZ => parse_pg_timestamptz(s.trim())
                .map(PgBind::Timestamptz)
                .ok_or_else(|| {
                    if parse_pg_timestamp(s.trim()).is_some() {
                        bad(format_pg_timestamptz_missing_tz(s))
                    } else {
                        bad(format_pg_parse_type_failed(s, "TIMESTAMPTZ"))
                    }
                }),
            Some(ty) if matches!(*ty, Type::JSON | Type::JSONB) => serde_json::from_str(s)
                .map(PgBind::Json)
                .map_err(|e| bad(format_pg_parse_type_with_err(s, "JSON", e))),
            Some(ty) if *ty == Type::BYTEA => Ok(PgBind::Bytes(decode_pg_bytea_param(s))),
            _ => Ok(PgBind::Text(s.to_string())),
        },
    }
}

fn parse_pg_time(s: &str) -> Option<NaiveTime> {
    for fmt in ["%H:%M:%S%.f", "%H:%M:%S", "%H:%M"] {
        if let Ok(t) = NaiveTime::parse_from_str(s, fmt) {
            return Some(t);
        }
    }
    None
}

fn parse_pg_timestamp(s: &str) -> Option<NaiveDateTime> {
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
    ] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(dt);
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return d.and_hms_opt(0, 0, 0);
    }
    None
}

/// Parse a PostgreSQL `TIMESTAMPTZ` literal strictly requiring an explicit timezone offset
/// (e.g. `Z`, `+08:00`, `-05:00`, `+0800`, `+08`). Naive timestamps without timezone are rejected
/// instead of silently assuming UTC (`and_utc()`) (P-02).
fn parse_pg_timestamptz(s: &str) -> Option<DateTime<Utc>> {
    if let Ok(dt) = DateTime::<FixedOffset>::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f%#z",
        "%Y-%m-%d %H:%M:%S%#z",
        "%Y-%m-%dT%H:%M:%S%.f%#z",
        "%Y-%m-%dT%H:%M:%S%#z",
    ] {
        if let Ok(dt) = DateTime::<FixedOffset>::parse_from_str(s, fmt) {
            return Some(dt.with_timezone(&Utc));
        }
    }
    None
}

fn decode_pg_bytea_param(s: &str) -> Vec<u8> {
    if let Some(hex) = s.strip_prefix("\\x").or_else(|| s.strip_prefix("0x"))
        && hex.len().is_multiple_of(2)
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        let mut out = Vec::with_capacity(hex.len() / 2);
        for chunk in hex.as_bytes().as_chunks::<2>().0 {
            if let Ok(hs) = std::str::from_utf8(chunk)
                && let Ok(b) = u8::from_str_radix(hs, 16)
            {
                out.push(b);
            }
        }
        return out;
    }
    s.as_bytes().to_vec()
}

fn to_pg_binds(params: &[CellValue], param_types: &[Type]) -> ZqlResult<Vec<PgBind>> {
    params
        .iter()
        .enumerate()
        .map(|(idx, v)| adapt_pg_param(v, param_types.get(idx), idx))
        .collect()
}

fn to_pg_binds_typed(params: &[DbParam], param_types: &[Type]) -> ZqlResult<Vec<PgBind>> {
    params
        .iter()
        .enumerate()
        .map(|(idx, p)| match p {
            DbParam::Cell(v) => adapt_pg_param(v, param_types.get(idx), idx),
            DbParam::Bytes(b) => Ok(PgBind::Bytes(b.clone())),
        })
        .collect()
}

fn as_sql_refs(binds: &[PgBind]) -> Vec<&(dyn ToSql + Sync)> {
    binds
        .iter()
        .map(|b| match b {
            PgBind::Null(v) => v as &(dyn ToSql + Sync),
            PgBind::Bool(v) => v as &(dyn ToSql + Sync),
            PgBind::Int2(v) => v as &(dyn ToSql + Sync),
            PgBind::Int4(v) => v as &(dyn ToSql + Sync),
            PgBind::Int8(v) => v as &(dyn ToSql + Sync),
            PgBind::Oid(v) => v as &(dyn ToSql + Sync),
            PgBind::Float4(v) => v as &(dyn ToSql + Sync),
            PgBind::Float8(v) => v as &(dyn ToSql + Sync),
            PgBind::Numeric(v) => v as &(dyn ToSql + Sync),
            PgBind::Date(v) => v as &(dyn ToSql + Sync),
            PgBind::Time(v) => v as &(dyn ToSql + Sync),
            PgBind::Timestamp(v) => v as &(dyn ToSql + Sync),
            PgBind::Timestamptz(v) => v as &(dyn ToSql + Sync),
            PgBind::Uuid(v) => v as &(dyn ToSql + Sync),
            PgBind::Json(v) => v as &(dyn ToSql + Sync),
            PgBind::Bytes(v) => v as &(dyn ToSql + Sync),
            PgBind::Text(v) => v as &(dyn ToSql + Sync),
        })
        .collect()
}

fn build_result_columns(pg_cols: &[Column]) -> Vec<ResultColumn> {
    let mut columns = Vec::with_capacity(pg_cols.len());
    let mut seen: HashMap<String, usize> = HashMap::new();
    for col in pg_cols {
        let label = col.name().to_string();
        let entry = seen.entry(label.clone()).or_insert(0);
        *entry += 1;
        let key = if *entry == 1 {
            label.clone()
        } else {
            format!("{label}_{}", *entry)
        };
        columns.push(ResultColumn {
            key,
            label,
            type_name: Some(col.type_().name().to_string()),
            nullable: true,
            source_table: None,
            source_column: None,
            editable: false,
            remarks: None,
        });
    }
    columns
}

/// Decode a typed PostgreSQL cell while strictly preserving non-NULL values:
/// genuine SQL `NULL` (`Ok(None)`) returns `CellValue::Null`, whereas a `FromSql` decoding
/// error on a non-NULL value (such as `'infinity'` / `'-infinity'` dates/timestamps) falls back
/// to `PgFallbackValue` rather than silently corrupting the value into `NULL` (P1-11).
fn get_pg_or_fallback<'a, T, F>(row: &'a Row, idx: usize, map: F) -> CellValue
where
    T: FromSql<'a>,
    F: FnOnce(T) -> CellValue,
{
    match row.try_get::<_, Option<T>>(idx) {
        Ok(Some(v)) => map(v),
        Ok(None) => CellValue::Null,
        Err(_) => row
            .try_get::<_, Option<PgFallbackValue>>(idx)
            .ok()
            .flatten()
            .map(|v| CellValue::from(v.0))
            .unwrap_or(CellValue::Null),
    }
}

fn extract_pg_cell(row: &Row, idx: usize, ty: &Type) -> CellValue {
    match *ty {
        Type::BOOL => get_pg_or_fallback(row, idx, CellValue::Bool),
        Type::INT2 => get_pg_or_fallback::<i16, _>(row, idx, |v| CellValue::Int(i64::from(v))),
        Type::INT4 => get_pg_or_fallback::<i32, _>(row, idx, |v| CellValue::Int(i64::from(v))),
        Type::INT8 => get_pg_or_fallback::<i64, _>(row, idx, CellValue::Int),
        Type::OID => get_pg_or_fallback::<u32, _>(row, idx, |v| CellValue::Int(i64::from(v))),
        Type::FLOAT4 => get_pg_or_fallback::<f32, _>(row, idx, |v| CellValue::Float(f64::from(v))),
        Type::FLOAT8 => get_pg_or_fallback::<f64, _>(row, idx, CellValue::Float),
        Type::NUMERIC => get_pg_or_fallback::<PgNumeric, _>(row, idx, |v| CellValue::from(v.0)),
        Type::DATE => get_pg_or_fallback::<NaiveDate, _>(row, idx, |d| {
            CellValue::from(d.format("%Y-%m-%d").to_string())
        }),
        Type::TIME => {
            get_pg_or_fallback::<NaiveTime, _>(row, idx, |t| CellValue::from(t.to_string()))
        }
        Type::TIMETZ => get_pg_or_fallback::<PgTimeTz, _>(row, idx, |t| CellValue::from(t.0)),
        Type::TIMESTAMP => {
            get_pg_or_fallback::<NaiveDateTime, _>(row, idx, |dt| CellValue::from(dt.to_string()))
        }
        Type::TIMESTAMPTZ => {
            get_pg_or_fallback::<DateTime<Utc>, _>(row, idx, |dt| CellValue::from(dt.to_rfc3339()))
        }
        Type::UUID => get_pg_or_fallback::<Uuid, _>(row, idx, |u| CellValue::from(u.to_string())),
        Type::INET | Type::CIDR => {
            get_pg_or_fallback::<PgInet, _>(row, idx, |v| CellValue::from(v.0))
        }
        Type::INTERVAL => get_pg_or_fallback::<PgInterval, _>(row, idx, |v| CellValue::from(v.0)),
        Type::MACADDR | Type::MACADDR8 => {
            get_pg_or_fallback::<PgMacAddr, _>(row, idx, |v| CellValue::from(v.0))
        }
        Type::MONEY => get_pg_or_fallback::<PgMoney, _>(row, idx, |v| CellValue::from(v.0)),
        Type::JSON | Type::JSONB => {
            get_pg_or_fallback::<PgRawJson, _>(row, idx, |v| CellValue::from(v.0))
        }
        Type::BYTEA => get_pg_or_fallback::<Vec<u8>, _>(row, idx, |bytes| {
            CellValue::from(format_pg_hex(&bytes))
        }),
        _ if matches!(ty.kind(), Kind::Array(_)) => {
            get_pg_or_fallback::<PgGenericArray, _>(row, idx, |arr| CellValue::from(arr.0))
        }
        _ => get_pg_or_fallback::<String, _>(row, idx, CellValue::from),
    }
}

/// Fast-path object listing SQL for PostgreSQL: fetches schema, name, and kind without
/// invoking per-row `obj_description(c.oid, 'pg_class')` lookups across tens of thousands of tables.
pub(crate) const PG_LIST_OBJECTS_SQL: &str = "SELECT n.nspname, c.relname, \
     CASE c.relkind WHEN 'r' THEN 'TABLE' WHEN 'p' THEN 'TABLE' WHEN 'v' THEN 'VIEW' WHEN 'm' THEN 'MATERIALIZED_VIEW' ELSE 'TABLE' END \
     FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE c.relkind IN ('r','p','v','m') AND n.nspname = COALESCE($1, current_schema()) \
     ORDER BY c.relkind, c.relname";

/// On-demand batch table/view remarks query for PostgreSQL (joins `pg_description` once).
pub(crate) const PG_LIST_OBJECT_REMARKS_SQL: &str = "SELECT c.relname, d.description \
     FROM pg_class c \
     JOIN pg_namespace n ON n.oid = c.relnamespace \
     JOIN pg_description d ON d.objoid = c.oid AND d.classoid = 'pg_class'::regclass AND d.objsubid = 0 \
     WHERE c.relkind IN ('r','p','v','m') AND n.nspname = COALESCE($1, current_schema()) \
     AND d.description IS NOT NULL AND d.description <> ''";

#[async_trait]
impl DbSession for PostgresSession {
    async fn ping(&self) -> ZqlResult<()> {
        self.client
            .simple_query("SELECT 1")
            .await
            .map_err(|e| self.handle_pg_err(e))?;
        Ok(())
    }

    async fn server_info(&self) -> ZqlResult<DatabaseServerInfo> {
        let row = self
            .client
            .query_one("SELECT version(), current_schema(), current_user", &[])
            .await
            .map_err(|e| self.handle_pg_err(e))?;
        Ok(DatabaseServerInfo {
            db_type: self.db_type,
            product_name: "PostgreSQL".into(),
            product_version: row.get::<_, String>(0),
            driver_name: "tokio-postgres (rustls)".into(),
            current_namespace: row.get::<_, Option<String>>(1),
            current_user: row.get::<_, Option<String>>(2),
        })
    }

    async fn execute_query(
        &self,
        sql: &str,
        params: &[CellValue],
        max_rows: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<RawQueryResult> {
        let typed: Vec<DbParam> = params.iter().cloned().map(DbParam::Cell).collect();
        self.execute_query_typed(sql, &typed, max_rows, timeout_secs, cancel)
            .await
    }

    async fn execute_query_typed(
        &self,
        sql: &str,
        params: &[DbParam],
        max_rows: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<RawQueryResult> {
        let _ = self.drain_notices();
        let cancel_tok = self.client.cancel_token();
        let deadline =
            tokio::time::Instant::now() + std::time::Duration::from_secs(timeout_secs.max(1));

        // Prepare statement first so we obtain exact parameter types (BUG-06) AND column metadata for 0-row results (BUG-23).
        let stmt = tokio::select! {
            res = self.client.prepare(sql) => res.map_err(|e| self.handle_pg_err(e))?,
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                self.send_cancel(cancel_tok).await;
                return Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()));
            }
            _ = tokio::time::sleep_until(deadline) => {
                self.broken.store(true, Ordering::Release);
                self.send_cancel(cancel_tok).await;
                return Err(ZqlError::new(408, ErrorCode::SqlTimeout, format_sql_timeout(timeout_secs)));
            }
        };

        let binds = to_pg_binds_typed(params, stmt.params())?;
        let refs = as_sql_refs(&binds);
        let stmt_columns = if !stmt.columns().is_empty() {
            Some(build_result_columns(stmt.columns()))
        } else {
            None
        };

        // Decode rows directly from the wire stream into contiguous `CellRows` without buffering raw
        // `tokio_postgres::Row` frames or per-row `Vec<CellValue>`, stopping once `max_rows + 1` is seen.
        let fut = async {
            let stream = self.client.query_raw(&stmt, refs.iter().copied()).await?;
            futures::pin_mut!(stream);
            let mut columns = stmt_columns;
            let initial_cols = columns.as_ref().map_or(0, Vec::len);
            let mut rows = zql_core::CellRows::with_capacity(
                if max_rows > 0 { max_rows.min(4096) } else { 0 },
                initial_cols,
            );
            let mut binary_cells: Option<Vec<u8>> = Some(Vec::new());
            let mut has_more = false;
            while let Some(row) = stream.try_next().await? {
                if columns.is_none() {
                    columns = Some(build_result_columns(row.columns()));
                }
                if max_rows > 0 && rows.len() >= max_rows {
                    has_more = true;
                    break;
                }
                let row_idx = rows.len();
                let col_count = row.columns().len();
                rows.push_row_with(|out| {
                    for (idx, col) in row.columns().iter().enumerate() {
                        let cell = extract_pg_cell(&row, idx, col.type_());
                        if *col.type_() == Type::BYTEA && !cell.is_null() {
                            zql_core::binary_cell_bit_set(
                                &mut binary_cells,
                                col_count,
                                row_idx,
                                idx,
                            );
                        }
                        out.push(cell);
                    }
                });
            }
            Ok::<_, tokio_postgres::Error>((
                columns.unwrap_or_default(),
                rows,
                binary_cells,
                has_more,
            ))
        };

        let (columns, rows, binary_cells, has_more) = tokio::select! {
            res = fut => res.map_err(|e| self.handle_pg_err(e))?,
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                self.send_cancel(cancel_tok).await;
                return Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()));
            }
            _ = tokio::time::sleep_until(deadline) => {
                self.broken.store(true, Ordering::Release);
                self.send_cancel(cancel_tok).await;
                return Err(ZqlError::new(408, ErrorCode::SqlTimeout, format_sql_timeout(timeout_secs)));
            }
        };

        let warnings = self.drain_notices();

        Ok(RawQueryResult {
            columns,
            rows,
            affected_rows: 0,
            has_more,
            warnings,
            extra_result_sets: vec![],
            binary_cells,
        })
    }

    async fn describe_query_columns(
        &self,
        sql: &str,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<Vec<ResultColumn>> {
        let cancel_tok = self.client.cancel_token();
        let deadline =
            tokio::time::Instant::now() + std::time::Duration::from_secs(timeout_secs.max(1));
        let stmt = tokio::select! {
            res = self.client.prepare(sql) => res.map_err(|e| self.handle_pg_err(e))?,
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                self.send_cancel(cancel_tok).await;
                return Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()));
            }
            _ = tokio::time::sleep_until(deadline) => {
                self.broken.store(true, Ordering::Release);
                self.send_cancel(cancel_tok).await;
                return Err(ZqlError::new(408, ErrorCode::SqlTimeout, format_sql_timeout(timeout_secs)));
            }
        };
        Ok(build_result_columns(stmt.columns()))
    }

    fn supports_streaming_batches(&self) -> bool {
        true
    }

    async fn query_batches(
        &self,
        sql: &str,
        params: &[CellValue],
        max_rows: usize,
        batch_size: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
        tx: tokio::sync::mpsc::Sender<super::QueryBatch>,
    ) -> ZqlResult<super::QueryBatchSummary> {
        let _ = self.drain_notices();
        let cancel_tok = self.client.cancel_token();
        let deadline =
            tokio::time::Instant::now() + std::time::Duration::from_secs(timeout_secs.max(1));

        let stmt = tokio::select! {
            res = self.client.prepare(sql) => res.map_err(|e| self.handle_pg_err(e))?,
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                self.send_cancel(cancel_tok).await;
                return Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()));
            }
            _ = tokio::time::sleep_until(deadline) => {
                self.broken.store(true, Ordering::Release);
                self.send_cancel(cancel_tok).await;
                return Err(ZqlError::new(408, ErrorCode::SqlTimeout, format_sql_timeout(timeout_secs)));
            }
        };

        let binds = to_pg_binds(params, stmt.params())?;
        let refs = as_sql_refs(&binds);
        let step = batch_size.max(1);
        let mut columns = if !stmt.columns().is_empty() {
            Some(Arc::new(build_result_columns(stmt.columns())))
        } else {
            None
        };

        let fut = async {
            let stream = self.client.query_raw(&stmt, refs.iter().copied()).await?;
            futures::pin_mut!(stream);
            let mut batch: Vec<Vec<CellValue>> = Vec::with_capacity(step.min(4096));
            let mut batch_binary: Option<Vec<u8>> = Some(Vec::new());
            let mut total_rows = 0u64;
            let mut has_more = false;

            while let Some(row) = stream.try_next().await? {
                if columns.is_none() {
                    columns = Some(Arc::new(build_result_columns(row.columns())));
                }
                if max_rows > 0 && total_rows >= max_rows as u64 {
                    has_more = true;
                    break;
                }
                let batch_row_idx = batch.len();
                let col_count = row.columns().len();
                let mut vals = Vec::with_capacity(col_count);
                for (idx, col) in row.columns().iter().enumerate() {
                    let cell = extract_pg_cell(&row, idx, col.type_());
                    if *col.type_() == Type::BYTEA && !cell.is_null() {
                        zql_core::binary_cell_bit_set(
                            &mut batch_binary,
                            col_count,
                            batch_row_idx,
                            idx,
                        );
                    }
                    vals.push(cell);
                }
                batch.push(vals);
                total_rows += 1;

                if batch.len() >= step {
                    let cols_arc = columns.clone().unwrap_or_else(|| Arc::new(Vec::new()));
                    let out = std::mem::replace(&mut batch, Vec::with_capacity(step.min(4096)));
                    let out_bin = batch_binary.replace(Vec::new());
                    if tx
                        .send(super::QueryBatch {
                            columns: cols_arc,
                            rows: out,
                            binary_cells: out_bin,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }

            if !batch.is_empty() {
                let cols_arc = columns.clone().unwrap_or_else(|| Arc::new(Vec::new()));
                let _ = tx
                    .send(super::QueryBatch {
                        columns: cols_arc,
                        rows: batch,
                        binary_cells: batch_binary.take(),
                    })
                    .await;
            }
            Ok::<_, tokio_postgres::Error>((
                columns.map(|c| (*c).clone()).unwrap_or_default(),
                total_rows,
                has_more,
            ))
        };

        let (cols_out, total_rows, has_more) = tokio::select! {
            res = fut => res.map_err(|e| self.handle_pg_err(e))?,
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                self.send_cancel(cancel_tok).await;
                return Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()));
            }
            _ = tokio::time::sleep_until(deadline) => {
                self.broken.store(true, Ordering::Release);
                self.send_cancel(cancel_tok).await;
                return Err(ZqlError::new(408, ErrorCode::SqlTimeout, format_sql_timeout(timeout_secs)));
            }
        };

        let warnings = self.drain_notices();
        Ok(super::QueryBatchSummary {
            columns: cols_out,
            total_rows,
            has_more,
            warnings,
        })
    }

    async fn execute_update(
        &self,
        sql: &str,
        params: &[CellValue],
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<i64> {
        let typed: Vec<DbParam> = params.iter().cloned().map(DbParam::Cell).collect();
        self.execute_update_typed(sql, &typed, timeout_secs, cancel)
            .await
    }

    async fn execute_update_typed(
        &self,
        sql: &str,
        params: &[DbParam],
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<i64> {
        let cancel_tok = self.client.cancel_token();
        let deadline =
            tokio::time::Instant::now() + std::time::Duration::from_secs(timeout_secs.max(1));

        // When no parameters are passed and statement is a multi-statement or DDL utility script,
        // still try prepare first so typed binds work; if prepare succeeds execute via prepared stmt.
        let stmt = tokio::select! {
            res = self.client.prepare(sql) => res.map_err(|e| self.handle_pg_err(e))?,
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                self.send_cancel(cancel_tok).await;
                return Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()));
            }
            _ = tokio::time::sleep_until(deadline) => {
                self.broken.store(true, Ordering::Release);
                self.send_cancel(cancel_tok).await;
                return Err(ZqlError::new(408, ErrorCode::SqlTimeout, format_sql_timeout(timeout_secs)));
            }
        };

        let binds = to_pg_binds_typed(params, stmt.params())?;
        let refs = as_sql_refs(&binds);
        let fut = self.client.execute(&stmt, &refs);
        let affected = tokio::select! {
            res = fut => res.map_err(|e| self.handle_pg_err(e))?,
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                self.send_cancel(cancel_tok).await;
                return Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()));
            }
            _ = tokio::time::sleep_until(deadline) => {
                self.broken.store(true, Ordering::Release);
                self.send_cancel(cancel_tok).await;
                return Err(ZqlError::new(408, ErrorCode::SqlTimeout, format_sql_timeout(timeout_secs)));
            }
        };
        Ok(affected as i64)
    }

    async fn begin_transaction(&self) -> ZqlResult<()> {
        self.client
            .batch_execute("BEGIN")
            .await
            .map_err(|e| self.handle_pg_err(e))
    }

    async fn commit_transaction(&self) -> ZqlResult<()> {
        self.client
            .batch_execute("COMMIT")
            .await
            .map_err(|e| self.handle_pg_err(e))
    }

    async fn rollback_transaction(&self) -> ZqlResult<()> {
        self.client
            .batch_execute("ROLLBACK")
            .await
            .map_err(|e| self.handle_pg_err(e))
    }

    async fn clear_session_warnings(&self) {
        let _ = self.drain_notices();
    }

    async fn drain_session_warnings(&self) -> Vec<String> {
        self.drain_notices()
    }

    async fn current_namespace(&self) -> ZqlResult<Option<String>> {
        let row = self
            .client
            .query_one("SELECT current_schema()", &[])
            .await
            .map_err(|e| self.handle_pg_err(e))?;
        Ok(row.get(0))
    }

    async fn activate_namespace(&self, namespace: &str) -> ZqlResult<()> {
        let q = format!("SET search_path TO \"{}\"", namespace.replace('"', "\"\""));
        self.client
            .batch_execute(&q)
            .await
            .map_err(|e| self.handle_pg_err(e))?;
        // PostgreSQL 接受不存在的 search_path 项，必须确认实际生效的 Schema。
        if self.current_namespace().await?.as_deref() != Some(namespace) {
            return Err(ZqlError::bad_request(
                DriverMsg::PgTargetSchemaInvalidOrDenied.text(),
            ));
        }
        Ok(())
    }

    async fn list_namespaces(&self) -> ZqlResult<Vec<String>> {
        let rows = self
            .client
            .query(
                "SELECT schema_name FROM information_schema.schemata \
                 WHERE schema_name NOT LIKE 'pg_%' AND schema_name <> 'information_schema' ORDER BY schema_name",
                &[],
            )
            .await
            .map_err(|e| self.handle_pg_err(e))?;
        Ok(rows.into_iter().map(|r| r.get(0)).collect())
    }

    async fn list_objects(&self, namespace: Option<&str>) -> ZqlResult<Vec<RawObjectSummary>> {
        let rows = self
            .client
            .query(PG_LIST_OBJECTS_SQL, &[&namespace])
            .await
            .map_err(|e| self.handle_pg_err(e))?;
        Ok(rows
            .into_iter()
            .map(|r| RawObjectSummary {
                schema_name: Some(r.get(0)),
                name: r.get(1),
                object_type: r.get(2),
                remarks: None,
            })
            .collect())
    }

    async fn list_object_remarks(
        &self,
        namespace: Option<&str>,
    ) -> ZqlResult<std::collections::HashMap<String, String>> {
        let rows = self
            .client
            .query(PG_LIST_OBJECT_REMARKS_SQL, &[&namespace])
            .await
            .map_err(|e| self.handle_pg_err(e))?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let name: String = r.get(0);
                let desc: Option<String> = r.get(1);
                desc.filter(|d| !d.is_empty()).map(|d| (name, d))
            })
            .collect())
    }

    async fn inspect_columns(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<ColumnInfo>> {
        let rows = self
            .client
            .query(
                "SELECT a.attname, format_type(a.atttypid, a.atttypmod), NOT a.attnotnull, \
                 pg_get_expr(ad.adbin, ad.adrelid), \
                 EXISTS(SELECT 1 FROM pg_index i WHERE i.indrelid = c.oid AND i.indisprimary AND a.attnum = ANY(i.indkey)), \
                 col_description(c.oid, a.attnum), \
                 a.attidentity::text, a.attgenerated::text \
                 FROM pg_attribute a \
                 JOIN pg_class c ON c.oid = a.attrelid \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 LEFT JOIN pg_attrdef ad ON ad.adrelid = a.attrelid AND ad.adnum = a.attnum \
                 WHERE n.nspname = COALESCE($1, current_schema()) AND c.relname = $2 \
                 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
                &[&namespace, &table],
            )
            .await
            .map_err(|e| self.handle_pg_err(e))?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let dflt: Option<String> = r.get(3);
                let identity: Option<String> = r.get(6);
                let generated: Option<String> = r.get(7);
                let is_generated = generated.as_deref() == Some("s");
                let auto_inc = matches!(identity.as_deref(), Some("a" | "d"))
                    || (!is_generated
                        && dflt.as_deref().is_some_and(|d| d.starts_with("nextval(")));
                let extra = match (identity.as_deref(), generated.as_deref()) {
                    (Some("a"), _) => Some("GENERATED ALWAYS AS IDENTITY".into()),
                    (Some("d"), _) => Some("GENERATED BY DEFAULT AS IDENTITY".into()),
                    (_, Some("s")) => Some("GENERATED ALWAYS AS STORED".into()),
                    _ => None,
                };
                let generated_expression = if is_generated { dflt.clone() } else { None };
                ColumnInfo {
                    name: r.get(0),
                    type_name: r.get(1),
                    column_size: None,
                    decimal_digits: None,
                    nullable: r.get(2),
                    default_value: if is_generated { None } else { dflt },
                    primary_key: r.get(4),
                    auto_increment: auto_inc,
                    remarks: r.get(5),
                    extra,
                    generated_expression,
                }
            })
            .collect())
    }

    async fn inspect_indexes(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<IndexInfo>> {
        let rows = self
            .client
            .query(
                "SELECT ic.relname, i.indisunique, i.indisprimary, \
                 ARRAY(SELECT CASE WHEN k.attnum > 0 THEN a.attname ELSE pg_get_indexdef(i.indexrelid, k.ord::int, true) END \
                       FROM unnest(i.indkey) WITH ORDINALITY AS k(attnum, ord) \
                       LEFT JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = k.attnum \
                       ORDER BY k.ord), \
                 UPPER(am.amname), \
                 pg_get_expr(i.indpred, i.indrelid), \
                 EXISTS(SELECT 1 FROM unnest(i.indkey) AS k(attnum) WHERE k.attnum = 0), \
                 pg_get_indexdef(i.indexrelid) \
                 FROM pg_index i \
                 JOIN pg_class t ON t.oid = i.indrelid \
                 JOIN pg_class ic ON ic.oid = i.indexrelid \
                 JOIN pg_am am ON am.oid = ic.relam \
                 JOIN pg_namespace n ON n.oid = t.relnamespace \
                 WHERE n.nspname = COALESCE($1, current_schema()) AND t.relname = $2",
                &[&namespace, &table],
            )
            .await
            .map_err(|e| self.handle_pg_err(e))?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let am_name: Option<String> = r.get(4);
                let filter_condition: Option<String> = r.get(5);
                let has_expressions: bool = r.get(6);
                let definition_sql: Option<String> = r.get(7);
                IndexInfo {
                    name: r.get(0),
                    unique: r.get(1),
                    primary_key_backing: r.get(2),
                    columns: r.get(3),
                    index_type: am_name
                        .filter(|s| !s.is_empty())
                        .or_else(|| Some("BTREE".into())),
                    filter_condition: filter_condition.filter(|s| !s.trim().is_empty()),
                    has_expressions,
                    definition_sql: definition_sql.filter(|s| !s.trim().is_empty()),
                }
            })
            .collect())
    }

    async fn inspect_foreign_keys(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<ForeignKeyInfo>> {
        let rows = self
            .client
            .query(
                "SELECT con.conname, a.attname, fn.nspname, ft.relname, fa.attname \
                 FROM pg_constraint con \
                 JOIN pg_class t ON t.oid = con.conrelid \
                 JOIN pg_namespace n ON n.oid = t.relnamespace \
                 JOIN pg_class ft ON ft.oid = con.confrelid \
                 JOIN pg_namespace fn ON fn.oid = ft.relnamespace \
                 JOIN unnest(con.conkey, con.confkey) AS cols(att, fatt) ON true \
                 JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = cols.att \
                 JOIN pg_attribute fa ON fa.attrelid = ft.oid AND fa.attnum = cols.fatt \
                 WHERE con.contype = 'f' AND n.nspname = COALESCE($1, current_schema()) AND t.relname = $2",
                &[&namespace, &table],
            )
            .await
            .map_err(|e| self.handle_pg_err(e))?;
        Ok(rows
            .into_iter()
            .map(|r| ForeignKeyInfo {
                name: Some(r.get(0)),
                column: r.get(1),
                referenced_schema: Some(r.get(2)),
                referenced_table: r.get(3),
                referenced_column: r.get(4),
            })
            .collect())
    }

    async fn inspect_schema_columns_and_fks(
        &self,
        namespace: Option<&str>,
    ) -> ZqlResult<Option<super::SchemaColumnsAndFks>> {
        let col_rows = self
            .client
            .query(
                "SELECT c.relname, a.attname, format_type(a.atttypid, a.atttypmod), NOT a.attnotnull, \
                 pg_get_expr(ad.adbin, ad.adrelid), \
                 EXISTS(SELECT 1 FROM pg_index i WHERE i.indrelid = c.oid AND i.indisprimary AND a.attnum = ANY(i.indkey)), \
                 col_description(c.oid, a.attnum), \
                 a.attidentity::text, a.attgenerated::text \
                 FROM pg_attribute a \
                 JOIN pg_class c ON c.oid = a.attrelid \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 LEFT JOIN pg_attrdef ad ON ad.adrelid = a.attrelid AND ad.adnum = a.attnum \
                 WHERE n.nspname = COALESCE($1, current_schema()) \
                   AND c.relkind IN ('r','p') \
                   AND a.attnum > 0 AND NOT a.attisdropped \
                 ORDER BY c.relname, a.attnum",
                &[&namespace],
            )
            .await
            .map_err(|e| self.handle_pg_err(e))?;

        let mut cols_by_table: HashMap<String, Vec<ColumnInfo>> = HashMap::new();
        for r in col_rows {
            let table_name: String = r.get(0);
            let dflt: Option<String> = r.get(4);
            let identity: Option<String> = r.get(7);
            let generated: Option<String> = r.get(8);
            let is_generated = generated.as_deref() == Some("s");
            let auto_inc = matches!(identity.as_deref(), Some("a" | "d"))
                || (!is_generated && dflt.as_deref().is_some_and(|d| d.starts_with("nextval(")));
            let extra = match (identity.as_deref(), generated.as_deref()) {
                (Some("a"), _) => Some("GENERATED ALWAYS AS IDENTITY".into()),
                (Some("d"), _) => Some("GENERATED BY DEFAULT AS IDENTITY".into()),
                (_, Some("s")) => Some("GENERATED ALWAYS AS STORED".into()),
                _ => None,
            };
            let generated_expression = if is_generated { dflt.clone() } else { None };
            cols_by_table
                .entry(table_name)
                .or_default()
                .push(ColumnInfo {
                    name: r.get(1),
                    type_name: r.get(2),
                    column_size: None,
                    decimal_digits: None,
                    nullable: r.get(3),
                    default_value: if is_generated { None } else { dflt },
                    primary_key: r.get(5),
                    auto_increment: auto_inc,
                    remarks: r.get(6),
                    extra,
                    generated_expression,
                });
        }

        let fk_rows = self
            .client
            .query(
                "SELECT t.relname, con.conname, a.attname, fn.nspname, ft.relname, fa.attname \
                 FROM pg_constraint con \
                 JOIN pg_class t ON t.oid = con.conrelid \
                 JOIN pg_namespace n ON n.oid = t.relnamespace \
                 JOIN pg_class ft ON ft.oid = con.confrelid \
                 JOIN pg_namespace fn ON fn.oid = ft.relnamespace \
                 JOIN unnest(con.conkey, con.confkey) AS cols(att, fatt) ON true \
                 JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = cols.att \
                 JOIN pg_attribute fa ON fa.attrelid = ft.oid AND fa.attnum = cols.fatt \
                 WHERE con.contype = 'f' AND n.nspname = COALESCE($1, current_schema()) \
                 ORDER BY t.relname, con.conname",
                &[&namespace],
            )
            .await
            .map_err(|e| self.handle_pg_err(e))?;

        let mut fks_by_table: HashMap<String, Vec<ForeignKeyInfo>> = HashMap::new();
        for r in fk_rows {
            let table_name: String = r.get(0);
            fks_by_table
                .entry(table_name)
                .or_default()
                .push(ForeignKeyInfo {
                    name: Some(r.get(1)),
                    column: r.get(2),
                    referenced_schema: Some(r.get(3)),
                    referenced_table: r.get(4),
                    referenced_column: r.get(5),
                });
        }

        Ok(Some((cols_by_table, fks_by_table)))
    }

    async fn inspect_ddl(
        &self,
        namespace: Option<&str>,
        object_name: &str,
    ) -> ZqlResult<Option<String>> {
        self.inspect_ddl_with_type(namespace, object_name, None)
            .await
    }

    async fn inspect_ddl_with_type(
        &self,
        namespace: Option<&str>,
        object_name: &str,
        object_type: Option<&str>,
    ) -> ZqlResult<Option<String>> {
        if let Some(ot) = object_type.map(|s| s.trim().to_ascii_uppercase()) {
            match ot.as_str() {
                "FUNCTION" | "PROCEDURE" => {
                    let row = self
                        .client
                        .query_opt(
                            "SELECT pg_get_functiondef(p.oid) FROM pg_proc p \
                             JOIN pg_namespace n ON n.oid = p.pronamespace \
                             WHERE n.nspname = COALESCE($1, current_schema()) AND p.proname = $2 LIMIT 1",
                            &[&namespace, &object_name],
                        )
                        .await
                        .map_err(|e| self.handle_pg_err(e))?;
                    return Ok(row.map(|r| r.get::<_, String>(0)));
                }
                "TRIGGER" => {
                    let row = self
                        .client
                        .query_opt(
                            "SELECT pg_get_triggerdef(t.oid, true) FROM pg_trigger t \
                             JOIN pg_class c ON c.oid = t.tgrelid \
                             JOIN pg_namespace n ON n.oid = c.relnamespace \
                             WHERE NOT t.tgisinternal AND n.nspname = COALESCE($1, current_schema()) AND t.tgname = $2 LIMIT 1",
                            &[&namespace, &object_name],
                        )
                        .await
                        .map_err(|e| self.handle_pg_err(e))?;
                    return Ok(row.map(|r| r.get::<_, String>(0)));
                }
                _ => {}
            }
        }

        let class_row = self
            .client
            .query_opt(
                "SELECT c.oid, n.nspname, c.relkind::text, obj_description(c.oid, 'pg_class') \
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE c.relkind IN ('r','p','v','m') AND n.nspname = COALESCE($1, current_schema()) AND c.relname = $2",
                &[&namespace, &object_name],
            )
            .await
            .map_err(|e| self.handle_pg_err(e))?;

        let Some(row) = class_row else {
            return Ok(None);
        };
        let oid: u32 = row.get(0);
        let schema_name: String = row.get(1);
        let relkind: String = row.get(2);
        let table_comment: Option<String> = row.get(3);
        let q_ident = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
        let qualified = format!("{}.{}", q_ident(&schema_name), q_ident(object_name));

        match relkind.as_str() {
            "v" => {
                let def_row = self
                    .client
                    .query_opt("SELECT pg_get_viewdef($1::oid, true)", &[&oid])
                    .await
                    .map_err(|e| self.handle_pg_err(e))?;
                Ok(def_row.map(|r| {
                    format!(
                        "CREATE OR REPLACE VIEW {qualified} AS\n{};",
                        r.get::<_, String>(0).trim_end_matches(';')
                    )
                }))
            }
            "m" => {
                let def_row = self
                    .client
                    .query_opt("SELECT pg_get_viewdef($1::oid, true)", &[&oid])
                    .await
                    .map_err(|e| self.handle_pg_err(e))?;
                Ok(def_row.map(|r| {
                    format!(
                        "CREATE MATERIALIZED VIEW {qualified} AS\n{};",
                        r.get::<_, String>(0).trim_end_matches(';')
                    )
                }))
            }
            "r" | "p" => {
                let col_rows = self
                    .client
                    .query(
                        "SELECT a.attname, format_type(a.atttypid, a.atttypmod), a.attnotnull, \
                         pg_get_expr(ad.adbin, ad.adrelid), a.attidentity::text, a.attgenerated::text, \
                         col_description(a.attrelid, a.attnum) \
                         FROM pg_attribute a \
                         LEFT JOIN pg_attrdef ad ON ad.adrelid = a.attrelid AND ad.adnum = a.attnum \
                         WHERE a.attrelid = $1::oid AND a.attnum > 0 AND NOT a.attisdropped \
                         ORDER BY a.attnum",
                        &[&oid],
                    )
                    .await
                    .map_err(|e| self.handle_pg_err(e))?;

                let mut defs: Vec<String> = Vec::new();
                let mut comment_stmts: Vec<String> = Vec::new();
                for cr in col_rows {
                    let col_name: String = cr.get(0);
                    let col_type: String = cr.get(1);
                    let not_null: bool = cr.get(2);
                    let default_expr: Option<String> = cr.get(3);
                    let identity: Option<String> = cr.get(4);
                    let generated: Option<String> = cr.get(5);
                    let col_comment: Option<String> = cr.get(6);

                    let mut line = format!("  {} {}", q_ident(&col_name), col_type);
                    match (identity.as_deref(), generated.as_deref()) {
                        (Some("a"), _) => line.push_str(" GENERATED ALWAYS AS IDENTITY"),
                        (Some("d"), _) => line.push_str(" GENERATED BY DEFAULT AS IDENTITY"),
                        (_, Some("s")) => {
                            if let Some(expr) = default_expr.as_deref().filter(|s| !s.is_empty()) {
                                line.push_str(&format!(" GENERATED ALWAYS AS ({expr}) STORED"));
                            }
                        }
                        _ => {
                            if let Some(dflt) = default_expr.as_deref().filter(|s| !s.is_empty()) {
                                line.push_str(&format!(" DEFAULT {dflt}"));
                            }
                        }
                    }
                    if not_null {
                        line.push_str(" NOT NULL");
                    }
                    defs.push(line);
                    if let Some(comment) = col_comment.filter(|c| !c.is_empty()) {
                        comment_stmts.push(format!(
                            "COMMENT ON COLUMN {}.{} IS '{}';",
                            qualified,
                            q_ident(&col_name),
                            comment.replace('\'', "''")
                        ));
                    }
                }

                let con_rows = self
                    .client
                    .query(
                        "SELECT conname, pg_get_constraintdef(oid, true) \
                         FROM pg_constraint \
                         WHERE conrelid = $1::oid AND contype IN ('p','u','f','c') \
                         ORDER BY CASE contype WHEN 'p' THEN 1 WHEN 'u' THEN 2 WHEN 'c' THEN 3 ELSE 4 END, conname",
                        &[&oid],
                    )
                    .await
                    .map_err(|e| self.handle_pg_err(e))?;
                for con in con_rows {
                    let cname: String = con.get(0);
                    let cdef: String = con.get(1);
                    defs.push(format!("  CONSTRAINT {} {}", q_ident(&cname), cdef));
                }

                let mut ddl = format!("CREATE TABLE {qualified} (\n{}\n);", defs.join(",\n"));

                let idx_rows = self
                    .client
                    .query(
                        "SELECT pg_get_indexdef(i.indexrelid) \
                         FROM pg_index i \
                         LEFT JOIN pg_constraint con ON con.conindid = i.indexrelid \
                         WHERE i.indrelid = $1::oid AND NOT i.indisprimary AND con.oid IS NULL \
                         ORDER BY i.indexrelid",
                        &[&oid],
                    )
                    .await
                    .map_err(|e| self.handle_pg_err(e))?;
                for idx in idx_rows {
                    let idef: String = idx.get(0);
                    ddl.push_str(&format!("\n{idef};"));
                }

                if let Some(t_comment) = table_comment.filter(|c| !c.is_empty()) {
                    ddl.push_str(&format!(
                        "\nCOMMENT ON TABLE {} IS '{}';",
                        qualified,
                        t_comment.replace('\'', "''")
                    ));
                }
                for cs in comment_stmts {
                    ddl.push('\n');
                    ddl.push_str(&cs);
                }

                Ok(Some(ddl))
            }
            _ => Ok(None),
        }
    }

    fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Acquire) || self.client.is_closed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pg_numeric_wire_encode_decode_roundtrip() {
        for sample in [
            "0",
            "0.00",
            "12345.67",
            "-0.00005",
            "1000000",
            "99999999999999999999.123456789",
            "-42.50",
            "NaN",
            "Infinity",
            "-Infinity",
        ] {
            let encoded = PgNumeric::encode_wire(sample).expect(sample);
            let decoded = PgNumeric::decode_wire(&encoded).expect(sample);
            assert_eq!(decoded, sample);
        }
    }

    #[test]
    fn pg_inet_timetz_interval_and_array_wire_decoders() {
        // IPv4 host 192.168.1.10/32 (inet) -> 192.168.1.10
        assert_eq!(
            PgInet::decode_wire(&[2, 32, 0, 4, 192, 168, 1, 10]).unwrap(),
            "192.168.1.10"
        );
        // IPv4 CIDR 10.0.0.0/24 -> 10.0.0.0/24
        assert_eq!(
            PgInet::decode_wire(&[2, 24, 1, 4, 10, 0, 0, 0]).unwrap(),
            "10.0.0.0/24"
        );
        // TIMETZ 08:30:00+08:00 (PG tz_secs = -28800)
        let mut timetz = Vec::new();
        timetz.extend_from_slice(&((8 * 3600 + 30 * 60) * 1_000_000i64).to_be_bytes());
        timetz.extend_from_slice(&(-28800i32).to_be_bytes());
        assert_eq!(PgTimeTz::decode_wire(&timetz).unwrap(), "08:30:00+08:00");

        // INTERVAL 1 year 2 mons 3 days 04:05:06
        let mut interval = Vec::new();
        interval.extend_from_slice(&((4 * 3600 + 5 * 60 + 6) * 1_000_000i64).to_be_bytes());
        interval.extend_from_slice(&3i32.to_be_bytes());
        interval.extend_from_slice(&14i32.to_be_bytes());
        assert_eq!(
            PgInterval::decode_wire(&interval).unwrap(),
            "1 year 2 mons 3 days 04:05:06"
        );

        // INT4 array {10,NULL,20}
        let mut arr = Vec::new();
        arr.extend_from_slice(&1i32.to_be_bytes()); // ndim
        arr.extend_from_slice(&1i32.to_be_bytes()); // has_null
        arr.extend_from_slice(&23u32.to_be_bytes()); // int4 oid
        arr.extend_from_slice(&3i32.to_be_bytes()); // dim len
        arr.extend_from_slice(&1i32.to_be_bytes()); // lbound
        arr.extend_from_slice(&4i32.to_be_bytes());
        arr.extend_from_slice(&10i32.to_be_bytes());
        arr.extend_from_slice(&(-1i32).to_be_bytes());
        arr.extend_from_slice(&4i32.to_be_bytes());
        arr.extend_from_slice(&20i32.to_be_bytes());
        assert_eq!(
            PgGenericArray::decode_wire(&Type::INT4, &arr).unwrap(),
            "{10,NULL,20}"
        );
    }

    #[test]
    fn parses_pg_ssl_modes_with_prefer_default() {
        assert_eq!(parse_pg_ssl_mode(None), PgSslMode::Prefer);
        assert_eq!(parse_pg_ssl_mode(Some("prefer")), PgSslMode::Prefer);
        assert_eq!(parse_pg_ssl_mode(Some("DISABLE")), PgSslMode::Disable);
        assert_eq!(parse_pg_ssl_mode(Some("allow")), PgSslMode::Allow);
        assert_eq!(parse_pg_ssl_mode(Some("require")), PgSslMode::Require);
        assert_eq!(parse_pg_ssl_mode(Some("verify-ca")), PgSslMode::VerifyCa);
        assert_eq!(
            parse_pg_ssl_mode(Some("verify-full")),
            PgSslMode::VerifyFull
        );
    }

    #[test]
    fn pg_bind_adapts_int2_int4_int8_float4_numeric_and_null() {
        assert!(matches!(
            adapt_pg_param(&CellValue::Int(42), Some(&Type::INT2), 0).unwrap(),
            PgBind::Int2(42)
        ));
        assert!(matches!(
            adapt_pg_param(&CellValue::Int(42), Some(&Type::INT4), 0).unwrap(),
            PgBind::Int4(42)
        ));
        assert!(matches!(
            adapt_pg_param(&CellValue::Int(42), Some(&Type::INT8), 0).unwrap(),
            PgBind::Int8(42)
        ));
        assert!(adapt_pg_param(&CellValue::Int(100_000), Some(&Type::INT2), 0).is_err());
        assert!(matches!(
            adapt_pg_param(&CellValue::Float(1.5), Some(&Type::FLOAT4), 0).unwrap(),
            PgBind::Float4(_)
        ));
        assert!(matches!(
            adapt_pg_param(&CellValue::String("12.34".into()), Some(&Type::NUMERIC), 0).unwrap(),
            PgBind::Numeric(_)
        ));
        assert!(PgNull::accepts(&Type::INT4));
        assert!(PgNull::accepts(&Type::DATE));
        assert!(PgNull::accepts(&Type::NUMERIC));
    }

    #[test]
    fn pg_list_objects_fast_path_skips_per_row_obj_description() {
        assert!(!PG_LIST_OBJECTS_SQL.contains("obj_description"));
        assert!(PG_LIST_OBJECTS_SQL.contains("pg_class"));
        assert!(PG_LIST_OBJECTS_SQL.contains("MATERIALIZED_VIEW"));
        assert!(PG_LIST_OBJECT_REMARKS_SQL.contains("pg_description"));
    }

    #[test]
    fn pg_raw_json_and_macaddr_decode_without_dom_or_per_byte_alloc() {
        assert!(PgRawJson::accepts(&Type::JSON));
        assert!(PgRawJson::accepts(&Type::JSONB));
        assert!(!PgRawJson::accepts(&Type::TEXT));

        let json_payload = br#"{"k":1,"empty":"","nil":null,"uni":"ok"}"#;
        let decoded_json = PgRawJson::from_sql(&Type::JSON, json_payload).unwrap();
        assert_eq!(
            decoded_json.0,
            r#"{"k":1,"empty":"","nil":null,"uni":"ok"}"#
        );

        let mut jsonb_payload = vec![1u8];
        jsonb_payload.extend_from_slice(json_payload);
        let decoded_jsonb = PgRawJson::from_sql(&Type::JSONB, &jsonb_payload).unwrap();
        assert_eq!(decoded_jsonb.0, decoded_json.0);

        assert!(PgRawJson::from_sql(&Type::JSONB, &[]).is_err());
        assert!(PgRawJson::from_sql(&Type::JSONB, &[2u8, b'{', b'}']).is_err());

        let mac =
            PgMacAddr::from_sql(&Type::MACADDR, &[0x08, 0x00, 0x2b, 0x01, 0x02, 0x03]).unwrap();
        assert_eq!(mac.0, "08:00:2b:01:02:03");
        assert_eq!(format_pg_hex(&[0xde, 0xad, 0x00, 0x0f]), "\\xdead000f");
    }

    #[test]
    fn pg_numeric_rejects_oom_exponents_and_integer_overflows() {
        // Huge positive exponent must fail cleanly before zero expansion (P1-11)
        assert!(PgNumeric::encode_wire("1e1000000000").is_err());
        // Extreme negative exponent must not overflow `-dec_pos`
        assert!(PgNumeric::encode_wire(".1e-2147483648").is_err());
        assert!(PgNumeric::encode_wire("1e-20000").is_err());
        // Zero with huge exponent still encodes safely without allocating
        let encoded_zero = PgNumeric::encode_wire("0e1000000000").unwrap();
        assert_eq!(PgNumeric::decode_wire(&encoded_zero).unwrap(), "0");
        // Corrupt base-10000 digit (> 9999) rejected cleanly
        let mut corrupt = Vec::new();
        corrupt.extend_from_slice(&1u16.to_be_bytes());
        corrupt.extend_from_slice(&0i16.to_be_bytes());
        corrupt.extend_from_slice(&0u16.to_be_bytes());
        corrupt.extend_from_slice(&0u16.to_be_bytes());
        corrupt.extend_from_slice(&10_000u16.to_be_bytes());
        assert!(PgNumeric::decode_wire(&corrupt).is_err());
    }

    #[test]
    fn pg_multidim_array_escaping_and_special_date_infinity_wire_decoding() {
        // 2x2 TEXT array with elements requiring quotes/escaping: [["a,b", "NULL"], ["x\"y", NULL]]
        let mut arr = Vec::new();
        arr.extend_from_slice(&2i32.to_be_bytes()); // ndim = 2
        arr.extend_from_slice(&1i32.to_be_bytes()); // has_null
        arr.extend_from_slice(&25u32.to_be_bytes()); // text oid
        arr.extend_from_slice(&2i32.to_be_bytes()); // dim[0] = 2
        arr.extend_from_slice(&1i32.to_be_bytes()); // lbound[0]
        arr.extend_from_slice(&2i32.to_be_bytes()); // dim[1] = 2
        arr.extend_from_slice(&1i32.to_be_bytes()); // lbound[1]
        for elem in [Some("a,b"), Some("NULL"), Some("x\"y"), None] {
            match elem {
                Some(s) => {
                    arr.extend_from_slice(&(s.len() as i32).to_be_bytes());
                    arr.extend_from_slice(s.as_bytes());
                }
                None => arr.extend_from_slice(&(-1i32).to_be_bytes()),
            }
        }
        assert_eq!(
            PgGenericArray::decode_wire(&Type::TEXT, &arr).unwrap(),
            r#"{{"a,b","NULL"},{"x\"y",NULL}}"#
        );

        // Forged huge dimension must fail immediately without OOM
        let mut forged = Vec::new();
        forged.extend_from_slice(&1i32.to_be_bytes());
        forged.extend_from_slice(&0i32.to_be_bytes());
        forged.extend_from_slice(&23u32.to_be_bytes());
        forged.extend_from_slice(&1_000_000_000i32.to_be_bytes());
        forged.extend_from_slice(&1i32.to_be_bytes());
        assert!(PgGenericArray::decode_wire(&Type::INT4, &forged).is_err());

        // Binary DATE / TIMESTAMP / TIMESTAMPTZ infinity & -infinity decode cleanly via fallback (P1-11)
        assert_eq!(
            decode_single_wire_value(&Type::DATE, &i32::MAX.to_be_bytes()),
            "infinity"
        );
        assert_eq!(
            decode_single_wire_value(&Type::DATE, &i32::MIN.to_be_bytes()),
            "-infinity"
        );
        assert_eq!(
            decode_single_wire_value(&Type::TIMESTAMP, &i64::MAX.to_be_bytes()),
            "infinity"
        );
        assert_eq!(
            decode_single_wire_value(&Type::TIMESTAMPTZ, &i64::MIN.to_be_bytes()),
            "-infinity"
        );
    }

    #[test]
    fn pg_timestamptz_requires_explicit_timezone_offset() {
        assert!(parse_pg_timestamptz("2026-03-15T10:20:30Z").is_some());
        assert!(parse_pg_timestamptz("2026-03-15 10:20:30+08:00").is_some());
        assert!(parse_pg_timestamptz("2026-03-15 10:20:30.123456-05:00").is_some());
        // Naive timestamp without timezone offset must be rejected rather than silently assuming UTC (P-02)
        assert!(parse_pg_timestamptz("2026-03-15 10:20:30").is_none());
        assert!(parse_pg_timestamptz("2026-03-15").is_none());
        let err = adapt_pg_param(
            &CellValue::String("2026-03-15 10:20:30".into()),
            Some(&Type::TIMESTAMPTZ),
            0,
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::BadRequest);
    }
}
