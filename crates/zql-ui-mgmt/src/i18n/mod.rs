//! Trilingual internationalization dictionaries and typed formatters for `zql-ui-mgmt`.
//!
//! Each management panel domain owns its own submodule under `src/i18n/` using compile-time
//! exhaustive [`zql_core::define_messages!`] tables (`zh-CN` / `zh-TW` / `en`) and typed
//! interpolation/plural formatters.

pub mod backup;
pub mod connections;
pub mod data;
pub mod governance;
pub mod mcp;
pub mod migration;
pub mod ops;
pub mod settings;

pub use backup::BackupMsg;
pub use connections::ConnectionsMsg;
pub use data::DataMsg;
pub use governance::GovernanceMsg;
pub use mcp::McpMsg;
pub use migration::MigrationMsg;
pub use ops::OpsMsg;
pub use settings::SettingsMsg;
pub use zql_core::i18n::{LanguagePreference, Locale, current_locale, en_plural};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_mgmt_dictionaries_and_formatters_pass_trilingual_validation() {
        settings::assert_all_valid();
        ops::assert_all_valid();
        connections::assert_all_valid();
        data::assert_all_valid();
        backup::assert_all_valid();
        governance::assert_all_valid();
        migration::assert_all_valid();
        mcp::assert_all_valid();
    }
}
