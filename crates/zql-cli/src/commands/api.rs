use reqwest::Method;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs;

use crate::cli::ApiArgs;
use crate::client::RequestOptions;
use crate::commands::CommandContext;
use crate::config::profiles::parse_header_spec;
use crate::errors::{CliError, CliResult};

pub async fn handle_api(ctx: &CommandContext, args: &ApiArgs) -> CliResult<()> {
    let method = parse_allowed_method(&args.method)?;
    validate_relative_api_path(&args.path)?;

    if args.data.is_some() && !args.fields.is_empty() {
        return Err(CliError::usage(
            "CONFLICTING_API_BODY",
            "Cannot specify both --data and -f/--field.",
        ));
    }

    let mut headers = BTreeMap::new();
    for raw_hdr in &args.headers {
        let (k, v) = parse_header_spec(raw_hdr)?;
        headers.insert(k, v);
    }

    let raw_body: Option<Vec<u8>> = if let Some(data_spec) = args.data.as_deref() {
        let text = if let Some(path) = data_spec.strip_prefix('@') {
            fs::read_to_string(path).map_err(|err| {
                CliError::usage(
                    "FILE_READ_FAILED",
                    format!("Failed to read --data file '{path}': {err}"),
                )
            })?
        } else {
            data_spec.to_string()
        };
        headers
            .entry("Content-Type".to_string())
            .or_insert_with(|| "application/json".to_string());
        Some(text.into_bytes())
    } else if !args.fields.is_empty() {
        let mut obj = Map::new();
        for pair in &args.fields {
            let Some(eq) = pair.find('=') else {
                return Err(CliError::usage(
                    "INVALID_FIELD",
                    format!("Field must be formatted as key=value: '{pair}'."),
                ));
            };
            let key = pair[..eq].trim();
            if key.is_empty() {
                return Err(CliError::usage(
                    "INVALID_FIELD",
                    format!("Field name cannot be empty: '{pair}'."),
                ));
            }
            let val = parse_typed_field_value(&pair[eq + 1..]);
            obj.insert(key.to_string(), val);
        }
        headers
            .entry("Content-Type".to_string())
            .or_insert_with(|| "application/json".to_string());
        let encoded = serde_json::to_vec(&Value::Object(obj)).map_err(|err| {
            CliError::execution("JSON_ENCODE_FAILED", format!("Failed to encode fields: {err}"))
        })?;
        Some(encoded)
    } else {
        None
    };

    let opts = RequestOptions {
        method,
        headers,
        json_body: None,
        raw_body,
        timeout: None,
        include_auth: true,
        production_confirmation: args.confirm_prod.clone(),
    };

    let resp = ctx.client.request_raw(&args.path, &opts).await?;
    if resp.body.is_empty() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&resp.body);
    if text.ends_with('\n') {
        print!("{text}");
    } else {
        println!("{text}");
    }
    Ok(())
}

pub fn parse_allowed_method(raw: &str) -> CliResult<Method> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "GET" => Ok(Method::GET),
        "POST" => Ok(Method::POST),
        "PUT" => Ok(Method::PUT),
        "PATCH" => Ok(Method::PATCH),
        "DELETE" => Ok(Method::DELETE),
        "HEAD" => Ok(Method::HEAD),
        other => Err(CliError::usage(
            "INVALID_HTTP_METHOD",
            format!("Unsupported HTTP method '{other}' (expected GET, POST, PUT, PATCH, DELETE, HEAD)."),
        )),
    }
}

/// Validate that `zql api` only targets `/api/*` relative paths (never full URLs,
/// protocol-relative paths, or `..` path traversal segments).
pub fn validate_relative_api_path(api_path: &str) -> CliResult<()> {
    let trimmed = api_path.trim();
    if trimmed.starts_with("//") || has_uri_scheme(trimmed) {
        return Err(CliError::usage(
            "INVALID_API_PATH",
            format!("`zql api` only accepts relative /api/ paths, not full URLs: '{api_path}'."),
        ));
    }
    if !trimmed.starts_with("/api/") {
        return Err(CliError::usage(
            "INVALID_API_PATH",
            format!("`zql api` path must start with '/api/': '{api_path}'."),
        ));
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(CliError::usage(
            "INVALID_API_PATH",
            format!("`zql api` path contains invalid whitespace or control characters: '{api_path}'."),
        ));
    }
    let path_only = trimmed
        .split(['?', '#'])
        .next()
        .unwrap_or(trimmed);
    if path_only.contains('\\') {
        return Err(CliError::usage(
            "INVALID_API_PATH",
            format!("`zql api` path must not contain backslashes: '{api_path}'."),
        ));
    }
    for segment in path_only.split('/') {
        let decoded = percent_decode_ascii(segment);
        if segment == ".."
            || decoded == ".."
            || decoded.contains('/')
            || decoded.contains('\\')
            || decoded.contains('\0')
        {
            return Err(CliError::usage(
                "INVALID_API_PATH",
                format!("`zql api` path must not contain path traversal segments ('..'): '{api_path}'."),
            ));
        }
    }
    Ok(())
}

fn percent_decode_ascii(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn has_uri_scheme(s: &str) -> bool {
    let Some(colon) = s.find(':') else {
        return false;
    };
    if colon == 0 {
        return false;
    }
    let scheme = &s[..colon];
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

pub fn parse_typed_field_value(raw: &str) -> Value {
    match raw {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "null" => Value::Null,
        _ => {
            if let Ok(i) = raw.parse::<i64>() {
                return Value::Number(i.into());
            }
            if let Ok(f) = raw.parse::<f64>()
                && f.is_finite()
                && let Some(num) = serde_json::Number::from_f64(f)
            {
                return Value::Number(num);
            }
            if ((raw.starts_with('{') && raw.ends_with('}'))
                || (raw.starts_with('[') && raw.ends_with(']')))
                && let Ok(parsed) = serde_json::from_str::<Value>(raw)
            {
                return parsed;
            }
            Value::String(raw.to_string())
        }
    }
}
