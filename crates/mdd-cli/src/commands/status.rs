use serde_json::{Value, json};

use crate::client::RequestOptions;
use crate::commands::CommandContext;
use crate::errors::{CliError, CliResult, ExitCode};
use crate::format::format_key_value;
use crate::types::{InstanceSource, WhoAmIDto};

pub async fn handle_status(ctx: &CommandContext) -> CliResult<()> {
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
            "Configured Personal Access Token failed authentication.",
        ));
    }

    let target_text = if ctx.client.instance.source == InstanceSource::Desktop {
        format!("MyDataDev Desktop ({})", ctx.client.instance.url)
    } else {
        format!("{} ({})", ctx.client.instance.label, ctx.client.instance.url)
    };

    let mut entries: Vec<(String, Value)> = vec![
        ("Target".into(), Value::String(target_text)),
        (
            "Version".into(),
            Value::String(format!("{} (api v{})", info.version, info.api_version)),
        ),
        ("Mode".into(), Value::String(info.mode.clone())),
        ("Auth".into(), Value::String(info.auth_mode.clone())),
    ];

    if let Some(w) = whoami.as_ref().filter(|w| w.authenticated) {
        let user_str = match (w.username.as_deref(), w.role.as_deref()) {
            (Some(u), Some(r)) => format!("{u} ({r})"),
            (Some(u), None) => u.to_string(),
            _ => "-".to_string(),
        };
        entries.push(("User".into(), Value::String(user_str)));
        if w.auth_type == "PAT" {
            let token_desc = format!(
                "{} ({})",
                w.token_name.as_deref().unwrap_or(""),
                w.token_id.as_deref().unwrap_or("")
            )
            .trim()
            .to_string();
            entries.push(("Token".into(), Value::String(token_desc)));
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
                    .unwrap_or_else(|| "none".to_string());
                format!("LISTED ({ids})")
            } else {
                "ALL".to_string()
            };
            entries.push(("Scope".into(), Value::String(scope_desc)));
        }
    } else {
        entries.push(("User".into(), Value::String("not authenticated".into())));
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

    println!("{}", format_key_value(ctx.format, &entries, Some(&raw_json)));
    Ok(())
}
