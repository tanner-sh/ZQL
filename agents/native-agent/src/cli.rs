//! Single-binary CLI and `argv[0]` symlink router for `zql-native-agent`.
//!
//! Supports both:
//! - Transparent `argv[0]` dispatch when invoked via compatibility symlinks/copies
//!   (`zql-agent-oracle`, `zql-agent-dm`, `zql-agent-h2`) by `zql-engine`;
//! - Explicit subcommand or flag (`zql-native-agent oracle|dm|h2` or
//!   `zql-native-agent --backend oracle|dm|h2`) for debugging and testing.

use crate::dm_backend::DmAgentBackend;
use crate::h2_backend::H2AgentBackend;
use crate::oracle_backend::OracleAgentBackend;
use crate::server::AgentBackend;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentKind {
    Oracle,
    Dm,
    H2,
}

impl AgentKind {
    pub fn agent_name(self) -> &'static str {
        match self {
            Self::Oracle => "zql-agent-oracle",
            Self::Dm => "zql-agent-dm",
            Self::H2 => "zql-agent-h2",
        }
    }

    pub fn build_backend(self) -> Arc<dyn AgentBackend> {
        match self {
            Self::Oracle => Arc::new(OracleAgentBackend::new()),
            Self::Dm => Arc::new(DmAgentBackend::new()),
            Self::H2 => Arc::new(H2AgentBackend::new()),
        }
    }

    pub fn parse_name(raw: &str) -> Option<Self> {
        let normalized = raw.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "oracle"
            | "oceanbase-oracle"
            | "oceanbase_oracle"
            | "zql-agent-oracle"
            | "zql-agent-oceanbase-oracle"
            | "zql-agent-oceanbase_oracle" => Some(Self::Oracle),
            "dm" | "dm8" | "dameng" | "zql-agent-dm" | "zql-agent-dameng" => Some(Self::Dm),
            "h2" | "zql-agent-h2" => Some(Self::H2),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CliAction {
    Run(AgentKind),
    Help,
    Version,
}

fn extract_binary_stem(argv0: &str) -> String {
    let base = argv0
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(argv0)
        .trim();
    let lower = base.to_ascii_lowercase();
    lower
        .strip_suffix(".exe")
        .unwrap_or(&lower)
        .to_string()
}

/// Resolve the target backend from `argv[0]` and CLI arguments.
///
/// Explicit arguments (`oracle|dm|h2` or `--backend <kind>` / `-b <kind>`) take
/// precedence over `argv[0]`. When invoked with no arguments (the standard
/// `zql-engine` sidecar launch path), `argv[0]` basename selects the backend.
pub fn resolve_cli(argv0: Option<&str>, args: &[String]) -> Result<CliAction, String> {
    if args.is_empty() {
        if let Some(stem) = argv0.map(extract_binary_stem)
            && let Some(kind) = AgentKind::parse_name(&stem)
        {
            return Ok(CliAction::Run(kind));
        }
        return Err(
            "Unable to infer backend from argv[0]; pass a subcommand (`oracle`, `dm`, `h2`) or `--backend <kind>`."
                .into(),
        );
    }

    let first = args[0].as_str();
    match first {
        "-h" | "--help" => return Ok(CliAction::Help),
        "-V" | "--version" => return Ok(CliAction::Version),
        _ => {}
    }

    if let Some(val) = first.strip_prefix("--backend=") {
        if args.len() > 1 {
            return Err(format!("Unexpected extra argument: {}", args[1]));
        }
        return AgentKind::parse_name(val)
            .map(CliAction::Run)
            .ok_or_else(|| format!("Unknown backend `{val}` (expected `oracle`, `dm`, or `h2`)."));
    }

    if first == "--backend" || first == "-b" {
        let Some(val) = args.get(1) else {
            return Err(format!("Option `{first}` requires a backend value (`oracle`, `dm`, or `h2`)."));
        };
        if args.len() > 2 {
            return Err(format!("Unexpected extra argument: {}", args[2]));
        }
        return AgentKind::parse_name(val)
            .map(CliAction::Run)
            .ok_or_else(|| format!("Unknown backend `{val}` (expected `oracle`, `dm`, or `h2`)."));
    }

    if args.len() > 1 {
        return Err(format!("Unexpected extra argument: {}", args[1]));
    }

    AgentKind::parse_name(first)
        .map(CliAction::Run)
        .ok_or_else(|| format!("Unknown argument `{first}` (expected `oracle`, `dm`, `h2`, or `--backend <kind>`)."))
}

pub fn usage_text() -> &'static str {
    "Usage:\n  zql-native-agent <oracle|dm|h2>\n  zql-native-agent --backend <oracle|dm|h2>\n  zql-agent-oracle | zql-agent-dm | zql-agent-h2   (auto-dispatched via argv[0] symlink)\n\nOptions:\n  -b, --backend <kind>  Select driver backend (oracle, dm, h2)\n  -h, --help            Print help\n  -V, --version         Print version"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|v| (*v).to_string()).collect()
    }

    #[test]
    fn infers_backend_from_argv0_paths_and_windows_exe() {
        assert_eq!(
            resolve_cli(Some("/opt/zql/drivers/agents/zql-agent-oracle"), &[]),
            Ok(CliAction::Run(AgentKind::Oracle))
        );
        assert_eq!(
            resolve_cli(Some("/opt/zql/drivers/agents/zql-agent-oceanbase-oracle"), &[]),
            Ok(CliAction::Run(AgentKind::Oracle))
        );
        assert_eq!(
            resolve_cli(Some(r"C:\ZQL\drivers\agents\zql-agent-dm.EXE"), &[]),
            Ok(CliAction::Run(AgentKind::Dm))
        );
        assert_eq!(
            resolve_cli(Some("./zql-agent-h2"), &[]),
            Ok(CliAction::Run(AgentKind::H2))
        );
        assert!(resolve_cli(Some("zql-native-agent"), &[]).is_err());
        assert!(resolve_cli(None, &[]).is_err());
    }

    #[test]
    fn supports_explicit_subcommands_flags_and_help_version() {
        assert_eq!(
            resolve_cli(Some("zql-native-agent"), &s(&["oracle"])),
            Ok(CliAction::Run(AgentKind::Oracle))
        );
        assert_eq!(
            resolve_cli(Some("zql-native-agent"), &s(&["dm"])),
            Ok(CliAction::Run(AgentKind::Dm))
        );
        assert_eq!(
            resolve_cli(Some("zql-native-agent"), &s(&["h2"])),
            Ok(CliAction::Run(AgentKind::H2))
        );
        assert_eq!(
            resolve_cli(Some("zql-native-agent"), &s(&["--backend", "oracle"])),
            Ok(CliAction::Run(AgentKind::Oracle))
        );
        assert_eq!(
            resolve_cli(Some("zql-native-agent"), &s(&["-b", "dm"])),
            Ok(CliAction::Run(AgentKind::Dm))
        );
        assert_eq!(
            resolve_cli(Some("zql-native-agent"), &s(&["--backend=h2"])),
            Ok(CliAction::Run(AgentKind::H2))
        );
        // Explicit flag overrides argv[0]
        assert_eq!(
            resolve_cli(Some("zql-agent-oracle"), &s(&["--backend=h2"])),
            Ok(CliAction::Run(AgentKind::H2))
        );
        assert_eq!(
            resolve_cli(Some("zql-native-agent"), &s(&["--help"])),
            Ok(CliAction::Help)
        );
        assert_eq!(
            resolve_cli(Some("zql-native-agent"), &s(&["-V"])),
            Ok(CliAction::Version)
        );
        assert!(resolve_cli(Some("zql-native-agent"), &s(&["--backend"])).is_err());
        assert!(resolve_cli(Some("zql-native-agent"), &s(&["--backend=mysql"])).is_err());
        assert!(resolve_cli(Some("zql-native-agent"), &s(&["oracle", "extra"])).is_err());
    }
}
