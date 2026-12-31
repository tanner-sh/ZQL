#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(clippy::result_large_err)]

mod app;
mod assets;
mod i18n;
mod log_filter;
mod menus;
mod runtime;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod tray;
mod updates;
mod visual_script;
mod workbench;

use runtime::DesktopRuntime;
use zql_core::i18n::{LanguagePreference, Locale, current_locale, set_default_locale};

/// Resolve an early startup locale before `AppState` initializes so fatal boot errors
/// (e.g. single-instance lock conflict) honor `ZQL_LANG`, persisted preferences, or POSIX env.
/// Also returns any already-loaded [`zql_store::UserPreferences`] so `app::run_desktop_app`
/// can reuse it without reading `preferences.json` a second time on cold startup.
fn resolve_early_startup_locale() -> (Option<Locale>, Option<zql_store::UserPreferences>) {
    if let Ok(raw) = std::env::var("ZQL_LANG")
        && let Some(loc) = Locale::from_bcp47_tag(&raw)
    {
        return (Some(loc), None);
    }
    let mut preloaded_prefs = None;
    if let Ok(home) = zql_store::AppHome::resolve()
        && let Ok(prefs) = zql_store::PreferencesStore::new(home.preferences_path()).load()
    {
        let pref_locale = match prefs.language_preference() {
            LanguagePreference::ZhCn => Some(Locale::ZhCn),
            LanguagePreference::ZhTw => Some(Locale::ZhTw),
            LanguagePreference::En => Some(Locale::En),
            LanguagePreference::System => None,
        };
        preloaded_prefs = Some(prefs);
        if pref_locale.is_some() {
            return (pref_locale, preloaded_prefs);
        }
    }
    let env_tags: Vec<String> = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|k| std::env::var(k).ok())
        .filter(|v| !v.trim().is_empty())
        .collect();
    (Locale::from_bcp47_tags(&env_tags), preloaded_prefs)
}

fn main() {
    // Must be installed before any TLS connection (mysql_async / tokio-postgres-rustls / tiberius / suppaftp)
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let (early_locale, preloaded_prefs) = resolve_early_startup_locale();
    if let Some(locale) = early_locale {
        set_default_locale(locale);
    }

    let runtime = match DesktopRuntime::boot() {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!(
                "{}",
                i18n::format_startup_failed(err.code, &err.message, current_locale())
            );
            std::process::exit(1);
        }
    };

    app::run_desktop_app(runtime, preloaded_prefs);
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use std::sync::Mutex;
    use zql_core::ManagementSection;
    use zql_store::AppHome;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn cron_due_helper_evaluates_5_and_6_field_schedules_and_timezones() {
        let start = Utc.with_ymd_and_hms(2026, 6, 1, 10, 0, 0).unwrap();
        let now_due = Utc.with_ymd_and_hms(2026, 6, 1, 10, 5, 10).unwrap();
        let now_before = Utc.with_ymd_and_hms(2026, 6, 1, 10, 4, 59).unwrap();

        // 5-field cron: every 5 minutes
        assert!(runtime::is_cron_due(
            "*/5 * * * *",
            Some("UTC"),
            None,
            start,
            now_due
        ));
        assert!(!runtime::is_cron_due(
            "*/5 * * * *",
            Some("UTC"),
            None,
            start,
            now_before
        ));

        // Already ran at 10:05:00 -> should not fire again at 10:05:10
        let last = Utc
            .with_ymd_and_hms(2026, 6, 1, 10, 5, 0)
            .unwrap()
            .to_rfc3339();
        assert!(!runtime::is_cron_due(
            "*/5 * * * *",
            Some("UTC"),
            Some(&last),
            start,
            now_due
        ));

        // Timezone aware: 18:05 Asia/Shanghai == 10:05 UTC
        assert!(runtime::is_cron_due(
            "5 18 * * *",
            Some("Asia/Shanghai"),
            None,
            start,
            now_due
        ));

        // Invalid cron never fires
        assert!(!runtime::is_cron_due(
            "not-a-cron",
            None,
            None,
            start,
            now_due
        ));
    }

    #[test]
    fn instance_lock_is_scoped_per_home_and_cleans_up_on_drop() {
        let dir = std::env::temp_dir().join(format!("zql-app-lock-{}", uuid::Uuid::new_v4()));
        let home = AppHome::new(&dir);
        let lock = runtime::InstanceLock::acquire(&home).expect("acquire lock");
        let lock_path = lock.path().to_path_buf();
        assert!(lock_path.exists(), "lock file must exist while held");
        assert!(runtime::InstanceLock::acquire(&home).is_err());
        drop(lock);
        assert!(!lock_path.exists(), "lock file must be removed on drop");
        std::fs::write(&lock_path, b"{").unwrap();
        let restarted = runtime::InstanceLock::acquire(&home).expect("损坏的实例信息不应阻止启动");
        drop(restarted);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parse_management_section_handles_aliases() {
        assert_eq!(
            menus::parse_management_section("connections"),
            Some(ManagementSection::Connections)
        );
        assert_eq!(
            menus::parse_management_section("migration"),
            Some(ManagementSection::DatabaseMigration)
        );
        assert_eq!(
            menus::parse_management_section("schema-snapshots"),
            Some(ManagementSection::SchemaSnapshots)
        );
        assert_eq!(
            menus::parse_management_section("mcp"),
            Some(ManagementSection::Mcp)
        );
        assert_eq!(
            menus::parse_management_section("pool"),
            Some(ManagementSection::Pool)
        );
        assert_eq!(
            menus::parse_management_section("connection-pool"),
            Some(ManagementSection::Pool)
        );
        assert_eq!(menus::parse_management_section("unknown"), None);
    }

    #[test]
    fn desktop_runtime_boots_writes_cli_endpoint_and_cleans_up_on_shutdown() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("zql-app-boot-{}", uuid::Uuid::new_v4()));
        // SAFETY: serialized by ENV_LOCK in unit test
        unsafe {
            std::env::set_var("ZQL_HOME", &dir);
            std::env::set_var("ZQL_MASTER_KEY", "zql-app-unit-test-key");
            std::env::set_var("ZQL_PORT", "0");
        }

        let rt = DesktopRuntime::boot().expect("desktop runtime boot");
        let ep_path = rt.home.cli_endpoint_path();
        assert!(ep_path.exists(), "cli-endpoint.json must exist after boot");
        assert!(
            rt.server_base_url.starts_with("http://127.0.0.1:"),
            "unexpected server base url: {}",
            rt.server_base_url
        );
        assert!(rt.home.db_path().exists(), "sqlite db must be initialized");

        rt.shutdown();
        assert!(
            !ep_path.exists(),
            "cli-endpoint.json must be removed after shutdown"
        );
        assert!(
            !rt.home.app_lock_path().exists(),
            "app.lock must be removed after shutdown"
        );
        drop(rt);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
