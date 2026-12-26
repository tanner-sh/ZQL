use serde_json::{Value, json};

use crate::client::RequestOptions;
use crate::commands::CommandContext;
use crate::errors::{CliError, CliResult, ExitCode};
use crate::format::format_key_value;
use crate::i18n::CliMsg;
use crate::types::{InstanceSource, OutputFormat, WhoAmIDto};

pub async fn handle_status(ctx: &CommandContext) -> CliResult<()> {
    let locale = ctx.locale();
    let info = ctx.client.probe_system_info(true).await?;
    let whoami: Option<WhoAmIDto> = match ctx
        .client
        .request_json("/api/auth/whoami", &RequestOptions::get())
        .await
    {
        Ok(w) => Some(w),
        Err(err) => {
            if ctx.client.instance.token.is_some() || err.exit_code != ExitCode::AuthError {
                return Err(err);
            }
            None
        }
    };

    if ctx.client.instance.token.is_some()
        && info.auth_mode != "DISABLED"
        && !whoami.as_ref().is_some_and(|w| w.authenticated)
    {
        return Err(CliError::auth(
            "INVALID_ACCESS_TOKEN",
            CliMsg::ConfiguredPatAuthFailed.get(locale),
        ));
    }

    let is_table = ctx.format == OutputFormat::Table;
    let key = |msg: CliMsg, machine: &str| -> String {
        if is_table {
            msg.get(locale).to_string()
        } else {
            machine.to_string()
        }
    };

    let target_text = if ctx.client.instance.source == InstanceSource::Desktop {
        format!("ZQL Desktop ({})", ctx.client.instance.url)
    } else {
        format!(
            "{} ({})",
            ctx.client.instance.label, ctx.client.instance.url
        )
    };

    let mut entries: Vec<(String, Value)> = vec![
        (key(CliMsg::ColTarget, "Target"), Value::String(target_text)),
        (
            key(CliMsg::ColVersion, "Version"),
            Value::String(format!("{} (api v{})", info.version, info.api_version)),
        ),
        (
            key(CliMsg::ColMode, "Mode"),
            Value::String(info.mode.clone()),
        ),
        (
            key(CliMsg::ColAuth, "Auth"),
            Value::String(info.auth_mode.clone()),
        ),
    ];

    if let Some(w) = whoami.as_ref().filter(|w| w.authenticated) {
        let user_str = match (w.username.as_deref(), w.role.as_deref()) {
            (Some(u), Some(r)) => format!("{u} ({r})"),
            (Some(u), None) => u.to_string(),
            _ => "-".to_string(),
        };
        entries.push((key(CliMsg::ColUser, "User"), Value::String(user_str)));
        if w.auth_type == "PAT" {
            let token_desc = format!(
                "{} ({})",
                w.token_name.as_deref().unwrap_or(""),
                w.token_id.as_deref().unwrap_or("")
            )
            .trim()
            .to_string();
            entries.push((key(CliMsg::ColToken, "Token"), Value::String(token_desc)));
            let none_label = if is_table {
                CliMsg::ScopeNone.get(locale)
            } else {
                "none"
            };
            let scope_desc = if w.connection_scope.as_deref() == Some("LISTED") {
                let ids = w
                    .allowed_connection_ids
                    .as_ref()
                    .map(|list| {
                        list.iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| none_label.to_string());
                format!("LISTED ({ids})")
            } else {
                "ALL".to_string()
            };
            entries.push((key(CliMsg::ColScope, "Scope"), Value::String(scope_desc)));
        }
    } else {
        let unauthed = if is_table {
            CliMsg::NotAuthenticated.get(locale)
        } else {
            "not authenticated"
        };
        entries.push((key(CliMsg::ColUser, "User"), Value::String(unauthed.into())));
    }

    let raw_json = json!({
        "instance": {
            "label": ctx.client.instance.label,
            "url": ctx.client.instance.url,
            "source": ctx.client.instance.source.as_str(),
        },
        "system": info,
        "identity": whoami,
    });

    println!(
        "{}",
        format_key_value(ctx.format, &entries, Some(&raw_json))
    );
    Ok(())
}
