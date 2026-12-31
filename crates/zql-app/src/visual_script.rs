//! 视觉验收脚本钩子：`ZQL_VISUAL_SCRIPT` 仅用于自动化截图核验（与 `ZQL_OPEN_MGMT` 同类）。
//!
//! 步骤以 `;` 分隔，按顺序在启动后依次执行，每步之间默认间隔 `ZQL_VISUAL_STEP_MS`（默认 900ms）：
//! - `wait:<ms>`：额外等待；
//! - `table:<name>`：以当前连接与浏览 Schema 打开表数据标签页；
//! - `object:<name>`：打开对象详情（表结构）标签页；
//! - `sql:<text>`：新开 SQL 标签页并填入脚本（不会自动执行）；
//! - `cmd:<id>`：执行命令面板命令（如 `sql.execute`、`sql.history`，执行路径与 UI 完全一致，仍经由 `ExecutionGuard`）；
//! - `mgmt:<section>`：打开管理分区；
//! - `settings:<section>`：打开系统设置分类；
//! - `lang:<tag>`：实时切换界面语言偏好（如 `lang:zh-CN`、`lang:zh-TW`、`lang:en`、`lang:system`）；
//! - `palette` / `objsearch`：打开命令面板 / 对象检索；
//! - `sidebar`：切换侧栏。
//!
//! 钩子只复用既有 `AppState` 入口与 `WorkbenchEvent`，不提供任何绕过安全门禁的能力。

use crate::i18n::AppMsg;
use crate::menus::parse_management_section;
use gpui_kit::{Context, Entity};
use std::time::Duration;
use zql_core::i18n::LanguagePreference;
use zql_ui_shell::{AppState, DocumentTab, DocumentTabId, SettingsSection, WorkbenchEvent};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VisualStep {
    Wait(u64),
    Table(String),
    Object(String),
    Sql(String),
    Command(String),
    Management(String),
    Settings(String),
    Lang(String),
    Palette,
    ObjectSearch,
    ToggleSidebar,
}

pub fn parse_visual_script(raw: &str) -> Vec<VisualStep> {
    raw.split(';')
        .filter_map(|step| {
            let step = step.trim();
            if step.is_empty() {
                return None;
            }
            let (head, arg) = step.split_once(':').unwrap_or((step, ""));
            let arg = arg.trim().to_string();
            match head.trim() {
                "wait" => arg.parse().ok().map(VisualStep::Wait),
                "table" if !arg.is_empty() => Some(VisualStep::Table(arg)),
                "object" if !arg.is_empty() => Some(VisualStep::Object(arg)),
                "sql" => Some(VisualStep::Sql(arg)),
                "cmd" if !arg.is_empty() => Some(VisualStep::Command(arg)),
                "mgmt" if !arg.is_empty() => Some(VisualStep::Management(arg)),
                "settings" => Some(VisualStep::Settings(arg)),
                "lang" if !arg.is_empty() => Some(VisualStep::Lang(arg)),
                "palette" => Some(VisualStep::Palette),
                "objsearch" => Some(VisualStep::ObjectSearch),
                "sidebar" => Some(VisualStep::ToggleSidebar),
                _ => None,
            }
        })
        .collect()
}

/// Spawn the optional `ZQL_VISUAL_SCRIPT` sequence (no-op when unset).
pub fn spawn_from_env<V: 'static>(app_state: Entity<AppState>, cx: &mut Context<V>) {
    let Ok(raw) = std::env::var("ZQL_VISUAL_SCRIPT") else {
        return;
    };
    let steps = parse_visual_script(&raw);
    if steps.is_empty() {
        return;
    }
    let step_ms = std::env::var("ZQL_VISUAL_STEP_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(900);
    cx.spawn(async move |_, cx| {
        for step in steps {
            let delay = match step {
                VisualStep::Wait(ms) => ms,
                _ => step_ms,
            };
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            app_state.update(cx, |s, cx| apply_step(s, &step, cx));
        }
    })
    .detach();
}

fn parse_settings_section(raw: &str) -> Option<SettingsSection> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "appearance" => Some(SettingsSection::Appearance),
        "format" | "sql-format" | "sql_format" => Some(SettingsSection::SqlFormat),
        "mcp" => Some(SettingsSection::Mcp),
        "archive" | "config-archive" | "config_archive" => Some(SettingsSection::ConfigArchive),
        "shortcuts" => Some(SettingsSection::Shortcuts),
        "about" => Some(SettingsSection::About),
        "general" | "" => Some(SettingsSection::General),
        _ => None,
    }
}

fn apply_step(s: &mut AppState, step: &VisualStep, cx: &mut Context<AppState>) {
    let cid = s.active_connection_id;
    let schema = s.explorer_schema.clone();
    match step {
        VisualStep::Wait(_) => {}
        VisualStep::Table(name) => {
            if let Some(cid) = cid {
                let tab = DocumentTab {
                    id: DocumentTabId::TableData {
                        connection_id: cid,
                        schema: schema.clone(),
                        table: name.clone(),
                    },
                    title: name.clone(),
                    connection_id: cid,
                    execution_schema: schema,
                    dirty: false,
                    initial_sql: None,
                };
                s.open_or_activate_tab(tab, cx);
            }
        }
        VisualStep::Object(name) => {
            if let Some(cid) = cid {
                let tab = DocumentTab {
                    id: DocumentTabId::ObjectDetail {
                        connection_id: cid,
                        schema: schema.clone(),
                        name: name.clone(),
                        object_type: "TABLE".into(),
                    },
                    title: name.clone(),
                    connection_id: cid,
                    execution_schema: schema,
                    dirty: false,
                    initial_sql: None,
                };
                s.open_or_activate_tab(tab, cx);
            }
        }
        VisualStep::Sql(sql) => {
            if let Some(cid) = cid {
                let title = AppMsg::VisualScriptTabTitle.get(s.locale()).to_string();
                cx.emit(WorkbenchEvent::OpenSqlWithScript {
                    connection_id: cid,
                    schema,
                    title,
                    sql: sql.clone(),
                });
            }
        }
        VisualStep::Command(id) => cx.emit(WorkbenchEvent::ExecuteCommand(id.clone())),
        VisualStep::Management(raw) => {
            if let Some(section) = parse_management_section(raw) {
                s.open_management(section, cx);
            }
        }
        VisualStep::Settings(raw) => {
            s.open_settings(parse_settings_section(raw), cx);
        }
        VisualStep::Lang(tag) => {
            s.set_language_preference(LanguagePreference::parse(tag), cx);
        }
        VisualStep::Palette => s.open_command_palette(cx),
        VisualStep::ObjectSearch => s.open_object_search(cx),
        VisualStep::ToggleSidebar => s.toggle_explorer(cx),
    }
    cx.notify();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_visual_script_steps_and_skips_unknown() {
        let steps = parse_visual_script(
            "settings:general; settings:format; lang:zh-TW; lang:en; lang:system; lang:; table:orders; wait:300 ;cmd:sql.execute;bogus;sql:SELECT 1",
        );
        assert_eq!(
            steps,
            vec![
                VisualStep::Settings("general".into()),
                VisualStep::Settings("format".into()),
                VisualStep::Lang("zh-TW".into()),
                VisualStep::Lang("en".into()),
                VisualStep::Lang("system".into()),
                VisualStep::Table("orders".into()),
                VisualStep::Wait(300),
                VisualStep::Command("sql.execute".into()),
                VisualStep::Sql("SELECT 1".into()),
            ]
        );
    }

    #[test]
    fn resolves_all_seven_settings_sections_and_aliases() {
        assert_eq!(parse_settings_section(""), Some(SettingsSection::General));
        assert_eq!(
            parse_settings_section("general"),
            Some(SettingsSection::General)
        );
        assert_eq!(
            parse_settings_section("appearance"),
            Some(SettingsSection::Appearance)
        );
        assert_eq!(
            parse_settings_section("format"),
            Some(SettingsSection::SqlFormat)
        );
        assert_eq!(
            parse_settings_section("sql-format"),
            Some(SettingsSection::SqlFormat)
        );
        assert_eq!(
            parse_settings_section("sql_format"),
            Some(SettingsSection::SqlFormat)
        );
        assert_eq!(parse_settings_section("mcp"), Some(SettingsSection::Mcp));
        assert_eq!(
            parse_settings_section("archive"),
            Some(SettingsSection::ConfigArchive)
        );
        assert_eq!(
            parse_settings_section("config-archive"),
            Some(SettingsSection::ConfigArchive)
        );
        assert_eq!(
            parse_settings_section("shortcuts"),
            Some(SettingsSection::Shortcuts)
        );
        assert_eq!(
            parse_settings_section("about"),
            Some(SettingsSection::About)
        );
        assert_eq!(parse_settings_section("unknown"), None);
    }

    #[test]
    fn visual_script_parses_and_resolves_mgmt_pool() {
        let steps = parse_visual_script("mgmt:pool;wait:300");
        assert_eq!(
            steps,
            vec![
                VisualStep::Management("pool".into()),
                VisualStep::Wait(300),
            ]
        );
        assert_eq!(
            parse_management_section("pool"),
            Some(zql_core::ManagementSection::Pool)
        );
    }
}
