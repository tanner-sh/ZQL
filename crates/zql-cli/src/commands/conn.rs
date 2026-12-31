use serde_json::{Value, json};
use zql_core::PASSWORD_MASK;

use crate::client::RequestOptions;
use crate::commands::{CommandContext, resolve_connection};
use crate::errors::{CliError, CliResult};
use crate::format::{format_key_value, format_tabular};
use crate::i18n::CliMsg;
use crate::types::{ConnectionDto, ConnectionTestResponseDto, DatabaseServerInfoDto, OutputFormat};

/// Redact inline passwords from JDBC / database connection URLs before displaying them in CLI
/// tables, details, or JSON/NDJSON/CSV output.
///
/// Covers:
/// - URI authority userinfo (`user:pass@host`, including passwords containing `@` or `:`)
/// - Oracle thin/oci inline credentials (`jdbc:oracle:thin:user/pass@...`)
/// - Query and semicolon parameters (`?password=`, `&password=`, `;password=`, `pwd=`, `passwd=`, `*password=`, etc.)
/// - Oracle TNS descriptors (`(PASSWORD=...)`, `(PWD=...)`)
pub fn sanitize_jdbc_url(raw: &str) -> String {
    let s = redact_oracle_inline_creds(raw);
    let s = redact_authority_password(&s);
    let s = redact_url_param_passwords(&s);
    redact_tns_passwords(&s)
}

fn redact_oracle_inline_creds(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let Some(rest_after_oracle) = lower.strip_prefix("jdbc:oracle:") else {
        return input.to_string();
    };
    let Some(driver_colon) = rest_after_oracle.find(':') else {
        return input.to_string();
    };
    let creds_start = "jdbc:oracle:".len() + driver_colon + 1;
    let rest = &input[creds_start..];
    if rest.starts_with('@') || rest.starts_with("//") || rest.starts_with('(') {
        return input.to_string();
    }

    // Locate the `@` separating `user/pass` from target descriptor/EZConnect/host.
    let at_rel = rest.find("@(").or_else(|| rest.find("@//")).or_else(|| {
        let limit = rest.find(['?', ';']).unwrap_or(rest.len());
        rest[..limit].rfind('@')
    });
    let Some(at_rel) = at_rel else {
        return input.to_string();
    };
    let creds = &rest[..at_rel];
    let Some(slash_rel) = creds.find('/') else {
        return input.to_string();
    };
    if creds[slash_rel + 1..].is_empty() {
        return input.to_string();
    }
    let pass_start = creds_start + slash_rel + 1;
    let pass_end = creds_start + at_rel;
    let mut out = String::with_capacity(input.len());
    out.push_str(&input[..pass_start]);
    out.push_str(PASSWORD_MASK);
    out.push_str(&input[pass_end..]);
    out
}

fn redact_authority_password(input: &str) -> String {
    let Some(auth_start) = input
        .find("://")
        .map(|idx| idx + 3)
        .or_else(|| input.find("@//").map(|idx| idx + 3))
    else {
        return input.to_string();
    };
    let after = &input[auth_start..];
    let auth_len = after.find(['/', '?', ';', '#']).unwrap_or(after.len());
    let authority = &after[..auth_len];
    let Some(at_pos) = authority.rfind('@') else {
        return input.to_string();
    };
    let userinfo = &authority[..at_pos];
    let Some(colon_pos) = userinfo.find(':') else {
        return input.to_string();
    };
    if userinfo[colon_pos + 1..].is_empty() {
        return input.to_string();
    }
    let pass_start = auth_start + colon_pos + 1;
    let pass_end = auth_start + at_pos;
    let mut out = String::with_capacity(input.len());
    out.push_str(&input[..pass_start]);
    out.push_str(PASSWORD_MASK);
    out.push_str(&input[pass_end..]);
    out
}

fn is_sensitive_param_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "password" | "pwd" | "passwd" | "pass" | "secret" | "token" | "access_token" | "auth_token"
    ) || lower.ends_with("password")
        || lower.ends_with("passwd")
        || lower.ends_with("_pwd")
        || lower.ends_with("secret")
        || lower.ends_with("_token")
}

fn redact_url_param_passwords(input: &str) -> String {
    let Some(first_delim) = input.find(['?', ';']) else {
        return input.to_string();
    };
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(input.len());
    out.push_str(&input[..first_delim]);

    let mut i = first_delim;
    let mut in_query = false;
    while i < len {
        let delim = bytes[i];
        out.push(delim as char);
        if delim == b'?' {
            in_query = true;
        }
        i += 1;

        let seg_start = i;
        // Find key up to '=' or next parameter delimiter.
        let mut eq_pos = None;
        let mut scan = seg_start;
        while scan < len {
            let b = bytes[scan];
            if b == b'=' {
                eq_pos = Some(scan);
                break;
            }
            if b == b';' || b == b'&' || b == b'?' || (in_query && b == b'#') {
                break;
            }
            scan += 1;
        }

        let Some(eq) = eq_pos else {
            out.push_str(&input[seg_start..scan]);
            i = scan;
            continue;
        };

        let key = &input[seg_start..eq];
        let val_start = eq + 1;
        let mut val_end = val_start;
        if val_start < len && bytes[val_start] == b'{' && !in_query {
            // SQL Server / ODBC braced parameter value e.g. `;password={my;secret};`
            val_end = val_start + 1;
            while val_end < len {
                if bytes[val_end] == b'}' {
                    val_end += 1;
                    if val_end < len && bytes[val_end] == b'}' {
                        val_end += 1;
                        continue;
                    }
                    break;
                }
                val_end += 1;
            }
        } else {
            while val_end < len {
                let b = bytes[val_end];
                if !in_query && b == b';' {
                    break;
                }
                if in_query {
                    if matches!(b, b'&' | b'#') {
                        break;
                    }
                    if b == b';' {
                        // In `?query` mode, treat `;` as a separator only when followed by another `key=val`
                        // parameter so passwords containing `;` (e.g. `?password=foo;bar&ssl=true`) are fully masked.
                        let rest = &input[val_end + 1..];
                        let next_stop = rest.find(['&', ';', '#']).unwrap_or(rest.len());
                        if rest[..next_stop].contains('=') {
                            break;
                        }
                    }
                }
                val_end += 1;
            }
        }

        out.push_str(key);
        out.push('=');
        if is_sensitive_param_key(key) && val_end > val_start {
            out.push_str(PASSWORD_MASK);
        } else {
            out.push_str(&input[val_start..val_end]);
        }
        i = val_end;
    }

    out
}

fn redact_tns_passwords(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;

    while i < len {
        if bytes[i] == b'(' {
            let mut j = i + 1;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let key_start = j;
            while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            let key_end = j;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < len && bytes[j] == b'=' && is_sensitive_param_key(&input[key_start..key_end]) {
                let eq_pos = j;
                let mut val_start = eq_pos + 1;
                while val_start < len && bytes[val_start].is_ascii_whitespace() {
                    val_start += 1;
                }
                let mut val_end = val_start;
                if val_start < len && matches!(bytes[val_start], b'"' | b'\'') {
                    let quote = bytes[val_start];
                    val_end = val_start + 1;
                    while val_end < len {
                        if bytes[val_end] == quote {
                            val_end += 1;
                            break;
                        }
                        val_end += 1;
                    }
                    while val_end < len && bytes[val_end] != b')' {
                        val_end += 1;
                    }
                } else {
                    while val_end < len && bytes[val_end] != b')' {
                        val_end += 1;
                    }
                }

                out.push_str(&input[i..val_start]);
                if val_end > val_start {
                    out.push_str(PASSWORD_MASK);
                }
                i = val_end;
                continue;
            }
        }

        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn sanitize_connection_for_display(conn: &ConnectionDto) -> ConnectionDto {
    let mut sanitized = conn.clone();
    sanitized.jdbc_url = sanitize_jdbc_url(&conn.jdbc_url);
    sanitized
}

pub async fn handle_conn_ls(ctx: &CommandContext) -> CliResult<()> {
    let locale = ctx.locale();
    let connections: Vec<ConnectionDto> = ctx
        .client
        .request_json("/api/connections", &RequestOptions::get())
        .await?;
    let safe_connections: Vec<ConnectionDto> = connections
        .iter()
        .map(sanitize_connection_for_display)
        .collect();

    let is_human = ctx.format.is_human();
    let headers = if is_human {
        vec![
            CliMsg::ColId.get(locale).to_string(),
            CliMsg::ColName.get(locale).to_string(),
            CliMsg::ColType.get(locale).to_string(),
            CliMsg::ColEnv.get(locale).to_string(),
            CliMsg::ColMode.get(locale).to_string(),
            CliMsg::ColJdbcUrl.get(locale).to_string(),
        ]
    } else {
        vec![
            "ID".to_string(),
            "Name".to_string(),
            "Type".to_string(),
            "Env".to_string(),
            "Mode".to_string(),
            "JDBC URL".to_string(),
        ]
    };

    let rows: Vec<Vec<Value>> = safe_connections
        .iter()
        .map(|c| {
            let mode = if is_human {
                if c.readonly {
                    CliMsg::ModeReadonly.get(locale)
                } else {
                    CliMsg::ModeReadwrite.get(locale)
                }
            } else if c.readonly {
                "readonly"
            } else {
                "readwrite"
            };
            vec![
                Value::Number(c.id.into()),
                Value::String(c.name.clone()),
                Value::String(c.db_type.clone()),
                Value::String(c.environment.clone()),
                Value::String(mode.into()),
                Value::String(c.jdbc_url.clone()),
            ]
        })
        .collect();

    let raw = serde_json::to_value(&safe_connections).ok();
    println!(
        "{}",
        format_tabular(ctx.format, &headers, &rows, raw.as_ref())
    );
    Ok(())
}

pub async fn handle_conn_info(ctx: &CommandContext, conn_ref: &str) -> CliResult<()> {
    let locale = ctx.locale();
    let connection =
        sanitize_connection_for_display(&resolve_connection(&ctx.client, conn_ref).await?);
    let server_info: Option<DatabaseServerInfoDto> = ctx
        .client
        .request_json(
            &format!("/api/connections/{}/server-info", connection.id),
            &RequestOptions::get(),
        )
        .await
        .ok();

    let is_human = ctx.format.is_human();
    let key = |msg: CliMsg, machine: &str| -> String {
        if is_human {
            msg.get(locale).to_string()
        } else {
            machine.to_string()
        }
    };

    let mut entries: Vec<(String, Value)> = vec![
        (
            key(CliMsg::ColId, "ID"),
            Value::Number(connection.id.into()),
        ),
        (
            key(CliMsg::ColName, "Name"),
            Value::String(connection.name.clone()),
        ),
        (
            key(CliMsg::ColType, "Type"),
            Value::String(connection.db_type.clone()),
        ),
        (
            key(CliMsg::ColEnv, "Env"),
            Value::String(connection.environment.clone()),
        ),
        (
            key(CliMsg::ColReadonly, "Readonly"),
            Value::Bool(connection.readonly),
        ),
        (
            key(CliMsg::ColJdbcUrl, "JDBC URL"),
            Value::String(connection.jdbc_url.clone()),
        ),
    ];

    if let Some(info) = &server_info {
        let product = info.product.as_deref().or(info.product_name.as_deref());
        let version = info.version.as_deref().or(info.product_version.as_deref());
        if product.is_some() || version.is_some() {
            let label = format!("{} {}", product.unwrap_or(""), version.unwrap_or(""))
                .trim()
                .to_string();
            entries.push((key(CliMsg::ColServer, "Server"), Value::String(label)));
        }
        if let Some(db) = &info.database_name {
            entries.push((
                key(CliMsg::ColDatabase, "Database"),
                Value::String(db.clone()),
            ));
        }
        if let Some(schema) = &info.current_schema {
            entries.push((
                key(CliMsg::ColCurrentSchema, "Current Schema"),
                Value::String(schema.clone()),
            ));
        }
        if let Some(user) = &info.current_user {
            entries.push((
                key(CliMsg::ColDbUser, "DB User"),
                Value::String(user.clone()),
            ));
        }
    }

    let raw = json!({
        "connection": connection,
        "serverInfo": server_info,
    });
    println!("{}", format_key_value(ctx.format, &entries, Some(&raw)));
    Ok(())
}

pub async fn handle_conn_test(ctx: &CommandContext, conn_ref: &str) -> CliResult<()> {
    let locale = ctx.locale();
    let connection = resolve_connection(&ctx.client, conn_ref).await?;
    let result: ConnectionTestResponseDto = ctx
        .client
        .request_json(
            &format!("/api/connections/{}/test", connection.id),
            &RequestOptions::post(),
        )
        .await?;

    match ctx.format {
        OutputFormat::Json | OutputFormat::Ndjson => {
            let payload = json!({
                "connection": { "id": connection.id, "name": connection.name },
                "ok": result.ok,
                "message": result.message,
                "steps": result.steps,
            });
            if ctx.format == OutputFormat::Json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).unwrap_or_default()
                );
            } else {
                println!("{}", serde_json::to_string(&payload).unwrap_or_default());
            }
        }
        OutputFormat::Table | OutputFormat::Csv | OutputFormat::Markdown => {
            let icon = if result.ok { "OK" } else { "FAIL" };
            let msg = if result.message.is_empty() {
                if result.ok {
                    CliMsg::ConnTestSucceeded.get(locale)
                } else {
                    CliMsg::ConnTestFailed.get(locale)
                }
            } else {
                result.message.as_str()
            };
            println!("[{icon}] {}: {msg}", connection.name);
            for step in &result.steps {
                let mark = if step.ok == Some(false) { "x" } else { "-" };
                let label = step
                    .stage
                    .as_deref()
                    .or(step.label.as_deref())
                    .or(step.name.as_deref())
                    .unwrap_or_else(|| CliMsg::ConnTestStepFallback.get(locale));
                let timing = step
                    .elapsed_ms
                    .map(|ms| format!(" ({ms}ms)"))
                    .unwrap_or_default();
                let detail = step
                    .detail
                    .as_deref()
                    .or(step.message.as_deref())
                    .filter(|s| !s.is_empty())
                    .map(|s| format!(": {s}"))
                    .unwrap_or_default();
                println!("  {mark} {label}{timing}{detail}");
            }
        }
    }

    if !result.ok {
        let details = json!({ "steps": result.steps });
        return Err(CliError::execution(
            "CONNECTION_TEST_FAILED",
            if result.message.is_empty() {
                CliMsg::ConnTestFailedErr.get(locale).to_string()
            } else {
                result.message
            },
        )
        .with_details(details));
    }

    Ok(())
}
