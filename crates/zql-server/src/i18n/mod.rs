//! Trilingual message catalogs (`zh-CN` / `zh-TW` / `en`), request-level locale
//! resolution middleware, and dynamic formatters for `zql-server`.

pub mod api;
pub mod auth;
pub mod mcp;
pub mod web;

use axum::extract::{Request, State};
use axum::http::HeaderMap;
use axum::middleware::Next;
use axum::response::Response;
use zql_core::i18n::{Locale, default_locale};

pub use zql_ops::i18n::{ScopedLocaleFuture, with_locale_async};

use crate::auth::{ServerMode, ServerState};

/// Canonical HTTP header for explicit per-request display language selection.
pub const ZQL_LANG_HEADER: &str = "x-zql-lang";

/// Environment variable specifying the default locale for standalone `zql-web`.
pub const ZQL_LANG_ENV: &str = "ZQL_LANG";

/// Parse an explicit `X-Zql-Lang` or `ZQL_LANG` string value.
///
/// - Empty / `"system"` / `"auto"` returns `None` so resolution falls through.
/// - Recognized Chinese/English BCP-47 tags return `Some(locale)`.
/// - Explicit unsupported tags (e.g. `"fr-FR"`, `"ja-JP"`) return `Some(Locale::En)`.
fn parse_explicit_lang(raw: &str) -> Option<Locale> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("system")
        || trimmed.eq_ignore_ascii_case("auto")
    {
        return None;
    }
    Some(Locale::from_bcp47_tag(trimmed).unwrap_or(Locale::En))
}

/// Return `true` if `Accept-Language` explicitly lists at least one non-wildcard language tag
/// with a positive valid `q=` weight (so an unmatched explicit preference like `fr-FR, ja;q=0.8`
/// falls back to `Locale::En` rather than a server-wide non-English default).
fn accept_language_has_explicit_tag(header: &str) -> bool {
    for raw_item in header.split(',') {
        let item = raw_item.trim();
        if item.is_empty() {
            continue;
        }
        let mut parts = item.split(';');
        let range = parts.next().unwrap_or("").trim();
        if range.is_empty() || range == "*" {
            continue;
        }
        let mut weight: f32 = 1.0;
        let mut valid = true;
        for param in parts {
            let param = param.trim();
            if param.is_empty() {
                continue;
            }
            if let Some((key, val)) = param.split_once('=')
                && key.trim().eq_ignore_ascii_case("q")
            {
                match val.trim().parse::<f32>() {
                    Ok(q) if q.is_finite() && (0.0..=1.0).contains(&q) => weight = q,
                    _ => {
                        valid = false;
                        break;
                    }
                }
            }
        }
        if valid && weight > 0.0 {
            return true;
        }
    }
    false
}

/// Resolve the effective [`Locale`] for an incoming HTTP request.
///
/// Resolution order:
/// 1. `X-Zql-Lang` request header (non-zh/en explicit values fall back to `Locale::En`);
/// 2. `Accept-Language` request header via `Locale::from_accept_language` (explicit non-zh/en
///    values without match fall back to `Locale::En`; `*` falls through to server default);
/// 3. Mode default:
///    - `ServerMode::Desktop`: `default_override` or `zql_core::i18n::default_locale()`;
///    - `ServerMode::Web`: `default_override`, `ZQL_LANG`, or `Locale::En`.
pub fn resolve_request_locale(
    headers: &HeaderMap,
    mode: ServerMode,
    default_override: Option<Locale>,
    zql_lang_env: Option<&str>,
) -> Locale {
    if let Some(raw_lang) = headers.get(ZQL_LANG_HEADER).and_then(|v| v.to_str().ok())
        && let Some(locale) = parse_explicit_lang(raw_lang)
    {
        return locale;
    }

    if let Some(raw_accept) = headers
        .get(axum::http::header::ACCEPT_LANGUAGE)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(locale) = Locale::from_accept_language(raw_accept) {
            return locale;
        }
        if accept_language_has_explicit_tag(raw_accept) {
            return Locale::En;
        }
    }

    match mode {
        ServerMode::Desktop => default_override.unwrap_or_else(default_locale),
        ServerMode::Web => default_override
            .or_else(|| zql_lang_env.and_then(parse_explicit_lang))
            .unwrap_or(Locale::En),
    }
}

/// Resolve the effective [`Locale`] for an incoming HTTP request using [`ServerState`] and `ZQL_LANG`.
pub fn resolve_request_locale_from_state(headers: &HeaderMap, state: &ServerState) -> Locale {
    let env_lang = if state.mode == ServerMode::Web && state.default_locale.is_none() {
        std::env::var(ZQL_LANG_ENV).ok()
    } else {
        None
    };
    resolve_request_locale(
        headers,
        state.mode,
        state.default_locale,
        env_lang.as_deref(),
    )
}

/// Axum middleware binding the resolved per-request [`Locale`] to every `Future::poll`
/// of the inner handler (covering both `/api/*`, `/mcp`, and static fallback routes)
/// without holding `!Send` guards across `.await` points or mutating global locale state.
pub async fn locale_middleware(
    State(state): State<ServerState>,
    req: Request,
    next: Next,
) -> Response {
    let locale = resolve_request_locale_from_state(req.headers(), &state);
    with_locale_async(locale, next.run(req)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use zql_core::i18n::{assert_messages_valid, contains_cjk, current_locale, with_locale};
    use zql_core::{ConnectionPermission, McpAccessLevel};

    fn assert_trilingual_formatter(name: &str, f: impl Fn() -> String) {
        let zh_cn = with_locale(Locale::ZhCn, &f);
        let zh_tw = with_locale(Locale::ZhTw, &f);
        let en = with_locale(Locale::En, &f);
        assert!(
            !zh_cn.trim().is_empty(),
            "{name}: zh-CN output must not be empty"
        );
        assert!(
            !zh_tw.trim().is_empty(),
            "{name}: zh-TW output must not be empty"
        );
        assert!(!en.trim().is_empty(), "{name}: en output must not be empty");
        assert!(
            !contains_cjk(&en),
            "{name}: English formatter leaked CJK: {en:?}"
        );
    }

    #[test]
    fn all_server_dictionaries_are_complete_and_english_is_cjk_free() {
        assert_messages_valid(api::ApiMsg::ALL, api::ApiMsg::get);
        assert_messages_valid(auth::AuthMsg::ALL, auth::AuthMsg::get);
        assert_messages_valid(mcp::McpMsg::ALL, mcp::McpMsg::get);
        assert_messages_valid(web::WebMsg::ALL, web::WebMsg::get);
    }

    #[test]
    fn all_server_formatters_are_valid_in_all_locales() {
        // auth formatters
        assert_trilingual_formatter("auth_conn_admin", || {
            auth::format_connection_admin_denied(7)
        });
        assert_trilingual_formatter("auth_pat_conn", || auth::format_pat_connection_denied(7));
        assert_trilingual_formatter("auth_conn_op", || {
            auth::format_connection_operation_denied(7)
        });
        assert_trilingual_formatter("auth_conn_access", || {
            auth::format_connection_access_denied(7)
        });
        assert_trilingual_formatter("auth_conn_perm", || {
            auth::format_connection_missing_permission(7, ConnectionPermission::Query)
        });
        assert_trilingual_formatter("auth_conn_any", || {
            auth::format_connection_missing_any_permission(7)
        });
        assert_trilingual_formatter("cors_invalid", || {
            auth::format_cors_invalid_origin("bad://x")
        });
        assert_trilingual_formatter("cors_parts", || {
            auth::format_cors_origin_components_only("https://example.com/path")
        });
        assert_trilingual_formatter("cors_hdr", || {
            auth::format_cors_invalid_header_value("https://example.com")
        });

        // mcp formatters
        assert_trilingual_formatter("mcp_origin", || {
            mcp::format_origin_not_allowed("https://evil.example")
        });
        assert_trilingual_formatter("mcp_unauth", || {
            mcp::format_agent_conn_unauthorized("agent-1", 4)
        });
        assert_trilingual_formatter("mcp_level", || {
            mcp::format_agent_conn_level_insufficient(
                "agent-1",
                4,
                McpAccessLevel::ReadOnly,
                McpAccessLevel::DataWrite,
            )
        });
        assert_trilingual_formatter("mcp_prod", || {
            mcp::format_agent_prod_denied("agent-1", "prod-db")
        });
        assert_trilingual_formatter("mcp_mgmt", || mcp::format_agent_conn_mgmt_denied("agent-1"));
        assert_trilingual_formatter("mcp_sql_len_1", || mcp::format_sql_too_long(1));
        assert_trilingual_formatter("mcp_sql_len_n", || mcp::format_sql_too_long(1000));
        assert_trilingual_formatter("mcp_req_int", || {
            mcp::format_missing_required_int("connectionId")
        });
        assert_trilingual_formatter("mcp_req_str", || mcp::format_missing_required_str("query"));
        assert_trilingual_formatter("mcp_trunc_cells_1", || mcp::format_truncation_max_cells(1));
        assert_trilingual_formatter("mcp_trunc_cells_n", || {
            mcp::format_truncation_max_cells(500)
        });
        assert_trilingual_formatter("mcp_trunc_cell_chars_1", || {
            mcp::format_truncation_max_cell_chars(1)
        });
        assert_trilingual_formatter("mcp_trunc_cell_chars_n", || {
            mcp::format_truncation_max_cell_chars(256)
        });
        assert_trilingual_formatter("mcp_trunc_text_1", || {
            mcp::format_truncation_max_text_chars(1)
        });
        assert_trilingual_formatter("mcp_trunc_text_n", || {
            mcp::format_truncation_max_text_chars(1024)
        });
        assert_trilingual_formatter("mcp_export_1", || mcp::format_export_size_exceeded(1, 64));
        assert_trilingual_formatter("mcp_export_n", || {
            mcp::format_export_size_exceeded(99_999, 64)
        });
        assert_trilingual_formatter("mcp_tx_mode", || {
            mcp::format_invalid_transaction_mode("BAD")
        });
        assert_trilingual_formatter("mcp_eof", || mcp::format_invalid_eof_action("BAD"));
        assert_trilingual_formatter("mcp_script_q", || {
            mcp::format_agent_script_query_denied("agent-1", 9)
        });
        assert_trilingual_formatter("mcp_script_c", || {
            mcp::format_agent_script_cancel_denied("agent-1", 9)
        });
        assert_trilingual_formatter("mcp_dbtype", || mcp::format_unsupported_db_type("foo"));
        assert_trilingual_formatter("mcp_dmode", || mcp::format_unsupported_driver_mode("foo"));
        assert_trilingual_formatter("mcp_cprod", || {
            mcp::format_create_prod_confirm_required("prod-db")
        });
        assert_trilingual_formatter("mcp_uprod", || {
            mcp::format_update_prod_confirm_required("prod-db")
        });
        assert_trilingual_formatter("mcp_del_conf", || {
            mcp::format_delete_confirm_mismatch("dev-db")
        });
        assert_trilingual_formatter("mcp_unknown_tool", || mcp::format_unknown_tool("db_magic"));
        assert_trilingual_formatter("mcp_obj_kind", || {
            mcp::format_unsupported_object_kind("SYNONYM")
        });
        assert_trilingual_formatter("mcp_obj_key", || mcp::format_invalid_object_key("bad"));
        assert_trilingual_formatter("mcp_env", || mcp::format_invalid_environment("qa"));
        assert_trilingual_formatter("mcp_filters", || {
            mcp::format_invalid_browse_filters("missing field `column`")
        });
        assert_trilingual_formatter("mcp_sorts", || {
            mcp::format_invalid_browse_sorts("missing field `direction`")
        });
        assert_trilingual_formatter("mcp_method", || {
            mcp::format_mcp_unsupported_method("foo/bar")
        });

        // api formatters
        assert_trilingual_formatter("api_drv_probe", || {
            api::format_driver_overview_probe_failed("join error")
        });
        assert_trilingual_formatter("api_drv_ser", || {
            api::format_serialize_driver_overview_failed("ser error")
        });
        assert_trilingual_formatter("api_drv_b64", || {
            api::format_driver_import_invalid_base64("pad")
        });
        assert_trilingual_formatter("api_drv_dir", || {
            api::format_driver_staging_dir_failed("io")
        });
        assert_trilingual_formatter("api_drv_wr", || {
            api::format_driver_staging_write_failed("io")
        });
        assert_trilingual_formatter("api_drv_st", || {
            api::format_serialize_driver_state_failed("ser")
        });
        assert_trilingual_formatter("api_rate_1", || api::format_login_rate_limited(1));
        assert_trilingual_formatter("api_rate_30", || api::format_login_rate_limited(30));
        assert_trilingual_formatter("api_script_title", || {
            api::format_sql_script_op_title("dev-db")
        });
        assert_trilingual_formatter("api_exp_fmt", || {
            api::format_unsupported_export_format("yaml")
        });
        assert_trilingual_formatter("api_up_read", || {
            api::format_read_upload_stream_failed("eof")
        });
        assert_trilingual_formatter("api_up_write", || api::format_write_sql_file_failed("io"));
        assert_trilingual_formatter("api_up_flush", || api::format_flush_sql_file_failed("io"));
        assert_trilingual_formatter("api_up_pub", || api::format_publish_sql_file_failed("io"));
        assert_trilingual_formatter("api_up_mode", || {
            api::format_update_sql_file_mode_failed("busy")
        });
        assert_trilingual_formatter("api_confirm_obj", || {
            api::format_confirm_full_object_name("public.users")
        });
        assert_trilingual_formatter("api_invoke_title", || {
            api::format_invoke_routine_title("calc_total")
        });
        assert_trilingual_formatter("api_routine_ok_1", || {
            api::format_routine_succeeded_detail("calc_total", 12, 1, 1, 1)
        });
        assert_trilingual_formatter("api_routine_ok_n", || {
            api::format_routine_succeeded_detail("calc_total", 12, 2, 5, 3)
        });
        assert_trilingual_formatter("api_routine_sum", || {
            api::format_routine_succeeded_summary("calc_total", 12)
        });

        // web formatters
        assert_trilingual_formatter("web_env", || {
            web::format_env_var_unreadable("ZQL_MASTER_KEY")
        });
        assert_trilingual_formatter("web_stdin", || {
            web::format_read_master_key_stdin_failed("eof")
        });
        assert_trilingual_formatter("web_adopt_ser", || {
            web::format_serialize_adopt_report_failed("json")
        });
        assert_trilingual_formatter("web_host", || web::format_invalid_listen_host("not-an-ip"));
    }

    #[test]
    fn request_locale_resolution_priority_and_fallbacks() {
        let mut h = HeaderMap::new();
        // No headers -> Desktop uses default_locale (ZhCn in tests); Web uses ZQL_LANG or En
        assert_eq!(
            resolve_request_locale(&h, ServerMode::Desktop, None, None),
            default_locale()
        );
        assert_eq!(
            resolve_request_locale(&h, ServerMode::Web, None, None),
            Locale::En
        );
        assert_eq!(
            resolve_request_locale(&h, ServerMode::Web, None, Some("zh-TW")),
            Locale::ZhTw
        );
        assert_eq!(
            resolve_request_locale(&h, ServerMode::Web, None, Some("fr-FR")),
            Locale::En
        );
        assert_eq!(
            resolve_request_locale(&h, ServerMode::Web, Some(Locale::ZhCn), Some("en")),
            Locale::ZhCn
        );

        // Accept-Language q-weights
        h.insert(
            axum::http::header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("zh-CN;q=0.5, zh-TW;q=0.9, en;q=0.8"),
        );
        assert_eq!(
            resolve_request_locale(&h, ServerMode::Desktop, None, None),
            Locale::ZhTw
        );

        // Accept-Language unmatched non-zh/en falls back to En even in Desktop mode
        h.insert(
            axum::http::header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("fr-FR, de-DE;q=0.8, ja;q=0.5"),
        );
        assert_eq!(
            resolve_request_locale(&h, ServerMode::Desktop, None, None),
            Locale::En
        );

        // Accept-Language wildcard falls through to server default
        h.insert(
            axum::http::header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("*"),
        );
        assert_eq!(
            resolve_request_locale(&h, ServerMode::Desktop, None, None),
            default_locale()
        );
        assert_eq!(
            resolve_request_locale(&h, ServerMode::Web, None, Some("zh-TW")),
            Locale::ZhTw
        );

        // X-Zql-Lang overrides Accept-Language
        h.insert(
            axum::http::header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("en-US, en;q=0.9"),
        );
        h.insert(ZQL_LANG_HEADER, HeaderValue::from_static("zh-TW"));
        assert_eq!(
            resolve_request_locale(&h, ServerMode::Web, None, None),
            Locale::ZhTw
        );

        // X-Zql-Lang: system delegates to Accept-Language
        h.insert(ZQL_LANG_HEADER, HeaderValue::from_static("system"));
        assert_eq!(
            resolve_request_locale(&h, ServerMode::Desktop, None, None),
            Locale::En
        );

        // Explicit unsupported X-Zql-Lang falls back to En
        h.insert(ZQL_LANG_HEADER, HeaderValue::from_static("ja-JP"));
        assert_eq!(
            resolve_request_locale(&h, ServerMode::Desktop, None, None),
            Locale::En
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn scoped_locale_future_isolates_concurrent_tasks_across_awaits() {
        let f_cn = with_locale_async(Locale::ZhCn, async {
            assert_eq!(current_locale(), Locale::ZhCn);
            tokio::task::yield_now().await;
            assert_eq!(current_locale(), Locale::ZhCn);
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            assert_eq!(current_locale(), Locale::ZhCn);
            current_locale()
        });
        let f_tw = with_locale_async(Locale::ZhTw, async {
            assert_eq!(current_locale(), Locale::ZhTw);
            tokio::task::yield_now().await;
            assert_eq!(current_locale(), Locale::ZhTw);
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            assert_eq!(current_locale(), Locale::ZhTw);
            current_locale()
        });
        let f_en = with_locale_async(Locale::En, async {
            assert_eq!(current_locale(), Locale::En);
            tokio::task::yield_now().await;
            assert_eq!(current_locale(), Locale::En);
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            assert_eq!(current_locale(), Locale::En);
            current_locale()
        });

        let (r_cn, r_tw, r_en) = tokio::join!(f_cn, f_tw, f_en);
        assert_eq!((r_cn, r_tw, r_en), (Locale::ZhCn, Locale::ZhTw, Locale::En));
    }

    #[test]
    fn embedded_web_ui_contains_trilingual_dict_selector_and_header() {
        let html = crate::web_static::EMBEDDED_WEB_INDEX_HTML;
        // Built-in trilingual dictionary markers
        assert!(html.contains("const I18N = {"), "missing I18N dictionary");
        assert!(html.contains("'zh-CN': {"), "missing zh-CN dictionary");
        assert!(html.contains("'zh-TW': {"), "missing zh-TW dictionary");
        assert!(html.contains("'en': {"), "missing en dictionary");
        // Native language selectors in header and login view
        assert!(
            html.contains("id=\"langSelect\""),
            "missing header langSelect"
        );
        assert!(
            html.contains("id=\"loginLangSelect\""),
            "missing login langSelect"
        );
        // localStorage persistence & X-Zql-Lang propagation
        assert!(
            html.contains("localStorage"),
            "missing localStorage persistence"
        );
        assert!(
            html.contains("X-Zql-Lang"),
            "missing X-Zql-Lang header in api()"
        );
        assert!(
            html.contains("document.documentElement.lang"),
            "missing document.documentElement.lang update"
        );

        // Extract the I18N dictionary bounds and verify zero bare CJK outside I18N + selector endonyms
        let dict_start = html
            .find("/* I18N_DICT_START */")
            .expect("missing I18N_DICT_START marker");
        let dict_end = html
            .find("/* I18N_DICT_END */")
            .expect("missing I18N_DICT_END marker");
        let outside = format!("{}{}", &html[..dict_start], &html[dict_end..]);
        let outside_without_endonyms = outside.replace("简体中文", "").replace("繁體中文", "");
        assert!(
            !contains_cjk(&outside_without_endonyms),
            "web_ui/index.html contains untranslated CJK outside I18N dictionary"
        );

        // Verify the English dictionary section contains zero CJK characters
        let dict_block = &html[dict_start..dict_end];
        let en_start = dict_block.find("'en': {").expect("missing en dict start");
        let en_section = &dict_block[en_start..];
        assert!(
            !contains_cjk(en_section),
            "web_ui/index.html English I18N dictionary contains CJK characters"
        );

        // All 11 DbType codes (including oceanbase-mysql and oceanbase-oracle) must be present
        for db_type in zql_core::DbType::ALL {
            let opt = format!(r#"value="{}""#, db_type.code());
            assert!(
                html.contains(&opt),
                "web_ui/index.html missing connection type option {opt}"
            );
        }
        for key in [
            "dbTypeOceanBaseMySql",
            "dbTypeOceanBaseOracle",
            "dbTypeDameng",
        ] {
            assert!(
                dict_block.matches(&format!("{key}:")).count() == 3,
                "web_ui/index.html must define {key} in all 3 locales"
            );
        }
    }
}
