//! Trilingual internationalization dictionaries and typed formatters for `zql-ui-shell`.
//!
//! All user-facing shell strings live under this module using compile-time exhaustive
//! [`zql_core::define_messages!`] tables (`zh-CN` / `zh-TW` / `en`) and typed plural/interpolation
//! helpers.

pub mod explorer;
pub mod modals;
pub mod palettes;
pub mod shell;
pub mod shortcuts;
pub mod status_bar;

pub use explorer::ExplorerMsg;
pub use modals::ModalMsg;
pub use palettes::PaletteMsg;
pub use shell::ShellMsg;
pub use shortcuts::{ShortcutCategory, ShortcutMsg};
pub use status_bar::StatusBarMsg;
pub use zql_core::i18n::{
    LanguagePreference, Locale, current_locale, default_locale, en_plural, enter_locale,
    set_default_locale, with_locale,
};

/// Detect whether an error message indicates a closed or dropped database connection across
/// vendor/SQLSTATE error codes and trilingual (`zh-CN` / `zh-TW` / `en`) error messages.
pub fn is_connection_closed_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    const ASCII_PATTERNS: &[&str] = &[
        "ora-17008",
        "ora-03113",
        "ora-03114",
        "08003",
        "08006",
        "08s01",
        "connection_closed",
        "connection_lost",
        "connection is closed",
        "connection closed",
        "closed connection",
        "connection was closed",
        "connection reset",
        "broken pipe",
        "server closed the connection",
        "lost connection",
        "database connection disconnected",
        "database connection lost",
    ];
    if ASCII_PATTERNS.iter().any(|p| lower.contains(p)) {
        return true;
    }
    const CJK_PATTERNS: &[&str] = &[
        "已关闭连接",
        "连接已断开",
        "连接已关闭",
        "已關閉連線",
        "連線已中斷",
        "連線已關閉",
    ];
    CJK_PATTERNS.iter().any(|p| message.contains(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::{assert_messages_valid, contains_cjk};

    #[test]
    fn all_shell_dictionaries_pass_trilingual_validation() {
        assert_messages_valid(ShellMsg::ALL, ShellMsg::get);
        assert_messages_valid(ExplorerMsg::ALL, ExplorerMsg::get);
        assert_messages_valid(ModalMsg::ALL, ModalMsg::get);
        assert_messages_valid(StatusBarMsg::ALL, StatusBarMsg::get);
        assert_messages_valid(ShortcutMsg::ALL, ShortcutMsg::get);
        assert_messages_valid(PaletteMsg::ALL, PaletteMsg::get);
    }

    #[test]
    fn all_shell_formatters_produce_clean_trilingual_output() {
        for &loc in Locale::ALL {
            let samples = vec![
                shell::format_sql_tab_title(3, loc),
                shell::format_auto_delimiter_label(";", loc),
                shell::format_conn_a11y_label("prod-pg", "PostgreSQL", " PROD", true, loc),
                shell::format_conn_switcher_tooltip("prod-pg", "PostgreSQL", " · PROD", true, loc),
                shell::format_fav_conns_tooltip(0, loc),
                shell::format_fav_conns_tooltip(1, loc),
                shell::format_fav_conns_tooltip(4, loc),
                shell::format_toggle_fav_conn("demo", false, loc),
                shell::format_toggle_fav_conn("demo", true, loc),
                shell::format_fav_conns_heading(2, loc),
                explorer::format_explorer_jump_label("⌘P", loc),
                explorer::format_explorer_jump_label("", loc),
                explorer::format_explorer_schema_tooltip("public", loc),
                explorer::format_explorer_columns_error("timeout", loc),
                explorer::format_explorer_load_more(0, false, loc),
                explorer::format_explorer_load_more(1, false, loc),
                explorer::format_explorer_load_more(25, false, loc),
                explorer::format_explorer_load_more(25, true, loc),
                explorer::format_explorer_server_search("orders", loc),
                explorer::format_table_structure_tab_title("users", loc),
                explorer::format_table_query_tab_title("users", loc),
                modals::format_confirm_prod_title("Execute SQL", loc),
                modals::format_confirm_prod_description("prod-pg", loc),
                modals::format_confirm_unscoped_title("prod-pg", loc),
                modals::format_confirm_high_risk_count(1, loc),
                modals::format_confirm_high_risk_count(3, loc),
                modals::format_cell_viewer_title("payload", 4, loc),
                modals::format_cell_viewer_stats(1, 1, loc),
                modals::format_cell_viewer_stats(12, 420, loc),
                modals::format_invalid_json_error("EOF", loc),
                modals::format_confirm_empty_feedback("prod-pg", loc),
                modals::format_confirm_mismatch_feedback("prod-pg", loc),
                status_bar::format_cursor_position(1, 1, 0, loc),
                status_bar::format_cursor_position(1, 1, 5, loc),
                status_bar::format_active_tx_badge(1, None, loc),
                status_bar::format_active_tx_badge(3, Some("public"), loc),
                status_bar::format_status_schema_tooltip("public", true, loc),
                status_bar::format_status_schema_tooltip("public", false, loc),
                status_bar::format_bell_tooltip(0, 0, loc),
                status_bar::format_bell_tooltip(1, 0, loc),
                status_bar::format_bell_tooltip(3, 0, loc),
                status_bar::format_bell_tooltip(0, 1, loc),
                status_bar::format_bell_tooltip(0, 4, loc),
                status_bar::format_notif_error_badge(1, loc),
                status_bar::format_notif_error_badge(2, loc),
                status_bar::format_update_available_tooltip("v0.2.0", false, loc),
                status_bar::format_update_available_tooltip("v0.2.0", true, loc),
                status_bar::format_auth_user_tooltip("alice", Some("ADMIN"), loc),
                status_bar::format_auth_user_tooltip("bob", Some("USER"), loc),
                status_bar::format_auth_user_tooltip("guest", None, loc),
                palettes::format_switch_conn_title("demo", "SQLite", loc),
                palettes::format_object_count(1, loc),
                palettes::format_object_count(8, loc),
            ];
            for s in samples {
                assert!(!s.trim().is_empty(), "empty formatted output for {loc:?}");
                if loc == Locale::En {
                    assert!(
                        !contains_cjk(&s),
                        "English formatted output contains CJK: {s:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn connection_closed_detector_matches_trilingual_and_structured_codes() {
        for sample in [
            "ORA-17008: Closed Connection",
            "ORA-03113: end-of-file on communication channel",
            "SQLSTATE 08006 failure",
            "Connection is closed",
            "server closed the connection unexpectedly",
            "已关闭连接",
            "数据库连接已断开",
            "已關閉連線",
            "資料庫連線已中斷",
        ] {
            assert!(
                is_connection_closed_message(sample),
                "expected disconnected detection for: {sample}"
            );
        }
        assert!(!is_connection_closed_message(
            "syntax error at or near SELECT"
        ));
        assert!(!is_connection_closed_message(
            "permission denied for relation users"
        ));
    }
}
