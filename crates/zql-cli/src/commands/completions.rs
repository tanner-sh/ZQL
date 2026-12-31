//! Pure-Rust shell completion generator driven directly by `clap::Command` metadata.
//!
//! Generates self-contained completion scripts for `bash`, `zsh`, `fish`, and `powershell`
//! without adding `clap_complete` or any external dependency.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use zql_core::i18n::Locale;

use crate::cli::{ShellArg, localized_command};
use crate::errors::CliResult;

pub fn handle_completions(shell: ShellArg, locale: Locale) -> CliResult<()> {
    let cmd = localized_command(locale);
    let script = generate_completions(shell, &cmd);
    let mut stdout = io::stdout().lock();
    if let Err(err) = stdout.write_all(script.as_bytes())
        && err.kind() != io::ErrorKind::BrokenPipe
    {
        return Err(crate::errors::CliError::execution(
            "STDOUT_WRITE_FAILED",
            err.to_string(),
        ));
    }
    Ok(())
}

/// Generate a complete, ready-to-source shell completion script from a `clap::Command` tree.
pub fn generate_completions(shell: ShellArg, root: &clap::Command) -> String {
    let mut tree = CommandTree::from_clap(root);
    tree.collect_all_nodes(root, &[], &[]);
    match shell {
        ShellArg::Bash => generate_bash(&tree),
        ShellArg::Zsh => generate_zsh(&tree),
        ShellArg::Fish => generate_fish(&tree),
        ShellArg::Powershell => generate_powershell(&tree),
    }
}

#[derive(Clone, Debug)]
struct ArgSpec {
    short: Option<char>,
    long: Option<String>,
    long_aliases: Vec<String>,
    takes_value: bool,
    is_file: bool,
    value_name: String,
    possible_values: Vec<String>,
    help: String,
}

#[derive(Clone, Debug)]
struct SubcmdSpec {
    name: String,
    about: String,
}

#[derive(Clone, Debug)]
struct NodeSpec {
    /// Subcommand path excluding binary name (empty for root `zql`).
    path: Vec<String>,
    subcommands: Vec<SubcmdSpec>,
    /// All applicable flags/options (command-local + inherited globals).
    options: Vec<ArgSpec>,
    /// Positional enum values (e.g. `bash`, `zsh`, `fish`, `powershell` for `zql completions`).
    positional_values: Vec<String>,
}

struct CommandTree {
    bin_name: String,
    nodes: Vec<NodeSpec>,
}

impl CommandTree {
    fn from_clap(root: &clap::Command) -> Self {
        Self {
            bin_name: root.get_name().to_string(),
            nodes: Vec::new(),
        }
    }

    fn collect_all_nodes(
        &mut self,
        cmd: &clap::Command,
        path: &[String],
        inherited_globals: &[ArgSpec],
    ) {
        let is_export_cmd = path.first().is_some_and(|s| s == "export");
        let mut local_globals: Vec<ArgSpec> = inherited_globals.to_vec();
        let mut options: Vec<ArgSpec> = Vec::new();
        let mut seen_keys: BTreeSet<String> = BTreeSet::new();

        // Always include inherited global options first (re-evaluating command-specific value hints)
        for g in inherited_globals {
            let mut cloned = g.clone();
            if is_export_cmd && cloned.long.as_deref() == Some("format") {
                cloned.possible_values = export_format_values();
            }
            let key = option_dedup_key(&cloned);
            if seen_keys.insert(key) {
                options.push(cloned);
            }
        }

        let mut positional_values = Vec::new();

        for arg in cmd.get_arguments() {
            if arg.is_hide_set() {
                continue;
            }
            if arg.is_positional() {
                for pv in arg.get_possible_values() {
                    if !pv.is_hide_set() {
                        positional_values.push(pv.get_name().to_string());
                    }
                }
                continue;
            }

            let spec = extract_arg_spec(arg, is_export_cmd);
            if spec.short.is_none() && spec.long.is_none() {
                continue;
            }
            let key = option_dedup_key(&spec);
            if seen_keys.insert(key) {
                if arg.is_global_set() {
                    local_globals.push(spec.clone());
                }
                options.push(spec);
            }
        }

        // Standard help/version flags provided by clap
        if seen_keys.insert("--help".to_string()) {
            options.push(ArgSpec {
                short: Some('h'),
                long: Some("help".to_string()),
                long_aliases: Vec::new(),
                takes_value: false,
                is_file: false,
                value_name: String::new(),
                possible_values: Vec::new(),
                help: "Print help".to_string(),
            });
        }
        if path.is_empty() && seen_keys.insert("--version".to_string()) {
            options.push(ArgSpec {
                short: Some('V'),
                long: Some("version".to_string()),
                long_aliases: Vec::new(),
                takes_value: false,
                is_file: false,
                value_name: String::new(),
                possible_values: Vec::new(),
                help: "Print version".to_string(),
            });
        }

        let mut subcommands = Vec::new();
        for sub in cmd.get_subcommands() {
            if sub.is_hide_set() || sub.get_name() == "help" {
                continue;
            }
            subcommands.push(SubcmdSpec {
                name: sub.get_name().to_string(),
                about: single_line_help(sub.get_about().map(ToString::to_string)),
            });
        }

        self.nodes.push(NodeSpec {
            path: path.to_vec(),
            subcommands,
            options,
            positional_values,
        });

        for sub in cmd.get_subcommands() {
            if sub.is_hide_set() || sub.get_name() == "help" {
                continue;
            }
            let mut child_path = path.to_vec();
            child_path.push(sub.get_name().to_string());
            self.collect_all_nodes(sub, &child_path, &local_globals);
        }
    }

    fn all_value_taking_flags(&self) -> BTreeSet<String> {
        let mut flags = BTreeSet::new();
        for node in &self.nodes {
            for opt in &node.options {
                if opt.takes_value {
                    if let Some(long) = &opt.long {
                        flags.insert(format!("--{long}"));
                    }
                    for alias in &opt.long_aliases {
                        flags.insert(format!("--{alias}"));
                    }
                    if let Some(short) = opt.short {
                        flags.insert(format!("-{short}"));
                    }
                }
            }
        }
        flags
    }

    fn all_file_flags(&self) -> BTreeSet<String> {
        let mut flags = BTreeSet::new();
        for node in &self.nodes {
            for opt in &node.options {
                if opt.takes_value && opt.is_file {
                    if let Some(long) = &opt.long {
                        flags.insert(format!("--{long}"));
                    }
                    for alias in &opt.long_aliases {
                        flags.insert(format!("--{alias}"));
                    }
                    if let Some(short) = opt.short {
                        flags.insert(format!("-{short}"));
                    }
                }
            }
        }
        flags
    }
}

fn option_dedup_key(spec: &ArgSpec) -> String {
    if let Some(long) = &spec.long {
        format!("--{long}")
    } else if let Some(short) = spec.short {
        format!("-{short}")
    } else {
        String::new()
    }
}

fn output_format_values() -> Vec<String> {
    ["table", "json", "ndjson", "csv", "markdown"]
        .into_iter()
        .map(ToOwned::to_owned)
        .collect()
}

fn export_format_values() -> Vec<String> {
    ["csv", "json", "sql", "xml", "markdown", "xlsx"]
        .into_iter()
        .map(ToOwned::to_owned)
        .collect()
}

fn lang_values() -> Vec<String> {
    ["zh-CN", "zh-TW", "en", "system"]
        .into_iter()
        .map(ToOwned::to_owned)
        .collect()
}

fn dialect_values() -> Vec<String> {
    [
        "postgresql",
        "mysql",
        "mariadb",
        "sqlite",
        "sqlserver",
        "oracle",
        "dm",
        "oceanbase-mysql",
        "oceanbase-oracle",
        "clickhouse",
        "h2",
    ]
    .into_iter()
    .map(ToOwned::to_owned)
    .collect()
}

fn extract_arg_spec(arg: &clap::Arg, is_export_cmd: bool) -> ArgSpec {
    let long = arg.get_long().map(ToOwned::to_owned);
    let long_aliases: Vec<String> = arg
        .get_all_aliases()
        .map(|aliases| aliases.into_iter().map(ToOwned::to_owned).collect())
        .unwrap_or_default();
    let short = arg.get_short();
    let takes_value = arg.get_action().takes_values();
    let value_name = arg
        .get_value_names()
        .and_then(|names| names.first())
        .map(ToString::to_string)
        .unwrap_or_else(|| "VALUE".to_string());

    let mut possible_values: Vec<String> = arg
        .get_possible_values()
        .into_iter()
        .filter(|pv| !pv.is_hide_set())
        .map(|pv| pv.get_name().to_string())
        .collect();

    if possible_values.is_empty() && takes_value {
        match long.as_deref() {
            Some("format") => {
                possible_values = if is_export_cmd {
                    export_format_values()
                } else {
                    output_format_values()
                };
            }
            Some("export-format") => possible_values = export_format_values(),
            Some("lang") => possible_values = lang_values(),
            Some("dialect") => possible_values = dialect_values(),
            _ => {}
        }
    }

    let is_file = takes_value
        && (value_name.eq_ignore_ascii_case("FILE")
            || matches!(
                long.as_deref(),
                Some("file" | "out" | "output" | "ca" | "cert" | "key")
            ));

    let help = single_line_help(arg.get_help().map(ToString::to_string));

    ArgSpec {
        short,
        long,
        long_aliases,
        takes_value,
        is_file,
        value_name,
        possible_values,
        help,
    }
}

fn single_line_help(raw: Option<String>) -> String {
    raw.unwrap_or_default()
        .replace("\r\n", " ")
        .replace(['\n', '\r', '\t'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// ---------------------------------------------------------------------------
// Bash completion generator
// ---------------------------------------------------------------------------

fn generate_bash(tree: &CommandTree) -> String {
    let bin = &tree.bin_name;
    let value_flags = tree.all_value_taking_flags();
    let value_flags_pattern = value_flags.iter().cloned().collect::<Vec<_>>().join("|");
    let file_flags = tree.all_file_flags();
    let file_flags_pattern = file_flags.iter().cloned().collect::<Vec<_>>().join("|");

    // Collect option value completions grouped by (cmd_path, flag) or global flag
    let mut global_val_map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for node in &tree.nodes {
        for opt in &node.options {
            if opt.takes_value && !opt.possible_values.is_empty() {
                if let Some(long) = &opt.long {
                    let key = format!("--{long}");
                    global_val_map
                        .entry(key)
                        .or_insert_with(|| opt.possible_values.clone());
                }
                if let Some(short) = opt.short {
                    let key = format!("-{short}");
                    global_val_map
                        .entry(key)
                        .or_insert_with(|| opt.possible_values.clone());
                }
            }
        }
    }

    let mut out = String::new();
    out.push_str(&format!("# Bash completion for {bin}\n"));
    out.push_str(&format!("# Usage: eval \"$({bin} completions bash)\"\n\n"));
    out.push_str(&format!("_{bin}_completions() {{\n"));
    out.push_str("    local cur prev words cword\n");
    out.push_str("    cur=\"${COMP_WORDS[COMP_CWORD]}\"\n");
    out.push_str("    prev=\"\"\n");
    out.push_str("    if [[ $COMP_CWORD -gt 0 ]]; then\n");
    out.push_str("        prev=\"${COMP_WORDS[COMP_CWORD-1]}\"\n");
    out.push_str("    fi\n\n");

    // Compute active subcommand path while skipping flags and their value arguments
    out.push_str("    local cmd_path=\"\"\n");
    out.push_str("    local i=1\n");
    out.push_str("    while [[ $i -lt $COMP_CWORD ]]; do\n");
    out.push_str("        local word=\"${COMP_WORDS[$i]}\"\n");
    out.push_str("        case \"$word\" in\n");
    out.push_str("            --)\n");
    out.push_str("                break\n");
    out.push_str("                ;;\n");
    if !value_flags_pattern.is_empty() {
        out.push_str(&format!("            {value_flags_pattern})\n"));
        out.push_str("                ((i+=2))\n");
        out.push_str("                continue\n");
        out.push_str("                ;;\n");
    }
    out.push_str("            -*)\n");
    out.push_str("                ((i++))\n");
    out.push_str("                continue\n");
    out.push_str("                ;;\n");
    out.push_str("            *)\n");
    out.push_str("                if [[ -z \"$cmd_path\" ]]; then\n");
    out.push_str("                    cmd_path=\"$word\"\n");
    out.push_str("                else\n");
    out.push_str("                    cmd_path=\"${cmd_path}__${word}\"\n");
    out.push_str("                fi\n");
    out.push_str("                ;;\n");
    out.push_str("        esac\n");
    out.push_str("        ((i++))\n");
    out.push_str("    done\n\n");

    // Handle value completion for the previous option
    out.push_str("    case \"$prev\" in\n");
    out.push_str("        --format)\n");
    out.push_str("            if [[ \"$cmd_path\" == \"export\" ]]; then\n");
    out.push_str("                COMPREPLY=( $(compgen -W \"csv json sql xml markdown xlsx\" -- \"$cur\") )\n");
    out.push_str("            else\n");
    out.push_str("                COMPREPLY=( $(compgen -W \"table json ndjson csv markdown\" -- \"$cur\") )\n");
    out.push_str("            fi\n");
    out.push_str("            return 0\n");
    out.push_str("            ;;\n");
    for (flag, vals) in &global_val_map {
        if flag == "--format" {
            continue;
        }
        let joined = vals.join(" ");
        out.push_str(&format!("        {flag})\n"));
        out.push_str(&format!(
            "            COMPREPLY=( $(compgen -W \"{joined}\" -- \"$cur\") )\n"
        ));
        out.push_str("            return 0\n");
        out.push_str("            ;;\n");
    }
    if !file_flags_pattern.is_empty() {
        out.push_str(&format!("        {file_flags_pattern})\n"));
        out.push_str("            COMPREPLY=( $(compgen -f -- \"$cur\") )\n");
        out.push_str("            return 0\n");
        out.push_str("            ;;\n");
    }
    out.push_str("    esac\n\n");

    // Command-path specific subcommands, positional enums, and options
    out.push_str("    local opts=\"\"\n");
    out.push_str("    local subcmds=\"\"\n");
    out.push_str("    case \"$cmd_path\" in\n");
    for node in &tree.nodes {
        let key = node.path.join("__");
        let opts = collect_option_tokens(&node.options).join(" ");
        let mut words: Vec<String> = node.subcommands.iter().map(|s| s.name.clone()).collect();
        words.extend(node.positional_values.iter().cloned());
        let subcmds = words.join(" ");
        out.push_str(&format!("        \"{key}\")\n"));
        out.push_str(&format!("            opts=\"{opts}\"\n"));
        out.push_str(&format!("            subcmds=\"{subcmds}\"\n"));
        out.push_str("            ;;\n");
    }
    out.push_str("    esac\n\n");

    out.push_str("    if [[ \"$cur\" == -* ]]; then\n");
    out.push_str("        COMPREPLY=( $(compgen -W \"$opts\" -- \"$cur\") )\n");
    out.push_str("    elif [[ -n \"$subcmds\" ]]; then\n");
    out.push_str("        COMPREPLY=( $(compgen -W \"$subcmds $opts\" -- \"$cur\") )\n");
    out.push_str("    else\n");
    out.push_str("        COMPREPLY=( $(compgen -W \"$opts\" -- \"$cur\") )\n");
    out.push_str("    fi\n");
    out.push_str("}\n\n");
    out.push_str(&format!(
        "complete -F _{bin}_completions -o bashdefault -o default {bin}\n"
    ));
    out
}

fn collect_option_tokens(options: &[ArgSpec]) -> Vec<String> {
    let mut tokens = Vec::new();
    for opt in options {
        if let Some(long) = &opt.long {
            tokens.push(format!("--{long}"));
        }
        if let Some(short) = opt.short {
            tokens.push(format!("-{short}"));
        }
    }
    tokens
}

// ---------------------------------------------------------------------------
// Zsh completion generator
// ---------------------------------------------------------------------------

fn generate_zsh(tree: &CommandTree) -> String {
    let bin = &tree.bin_name;
    let mut out = String::new();
    out.push_str(&format!("#compdef {bin}\n"));
    out.push_str(&format!("# Zsh completion for {bin}\n"));
    out.push_str(&format!("# Usage: eval \"$({bin} completions zsh)\"\n\n"));

    for node in &tree.nodes {
        let fn_name = zsh_func_name(bin, &node.path);
        out.push_str(&format!("{fn_name}() {{\n"));
        if !node.subcommands.is_empty() {
            out.push_str("    local context state state_descr line\n");
            out.push_str("    typeset -A opt_args\n");
        }
        out.push_str("    _arguments -C \\\n");
        for opt in &node.options {
            for spec in format_zsh_opt_specs(opt) {
                out.push_str(&format!("        {spec} \\\n"));
            }
        }
        if !node.subcommands.is_empty() {
            out.push_str("        '1: :->subcmd' \\\n");
            out.push_str("        '*::arg:->args'\n\n");
            out.push_str("    case \"$state\" in\n");
            out.push_str("        subcmd)\n");
            out.push_str("            local -a commands\n");
            out.push_str("            commands=(\n");
            for sub in &node.subcommands {
                let desc = escape_zsh_describe(&sub.about);
                out.push_str(&format!("                '{}:{desc}'\n", sub.name));
            }
            out.push_str("            )\n");
            out.push_str("            _describe -t commands 'command' commands\n");
            out.push_str("            ;;\n");
            out.push_str("        args)\n");
            out.push_str("            case \"$line[1]\" in\n");
            for sub in &node.subcommands {
                let mut child_path = node.path.clone();
                child_path.push(sub.name.clone());
                let child_fn = zsh_func_name(bin, &child_path);
                out.push_str(&format!("                {})\n", sub.name));
                out.push_str(&format!("                    {child_fn}\n"));
                out.push_str("                    ;;\n");
            }
            out.push_str("            esac\n");
            out.push_str("            ;;\n");
            out.push_str("    esac\n");
        } else if !node.positional_values.is_empty() {
            let vals = node.positional_values.join(" ");
            out.push_str(&format!("        '1: :({vals})'\n"));
        } else {
            out.push_str("        '*: :_files'\n");
        }
        out.push_str("}\n\n");
    }

    out.push_str(&format!("if [ \"$funcstack[1]\" = \"_{bin}\" ]; then\n"));
    out.push_str(&format!("    _{bin} \"$@\"\n"));
    out.push_str("elif (( $+functions[compdef] )); then\n");
    out.push_str(&format!("    compdef _{bin} {bin}\n"));
    out.push_str("fi\n");
    out
}

fn zsh_func_name(bin: &str, path: &[String]) -> String {
    if path.is_empty() {
        format!("_{bin}")
    } else {
        let suffix = path
            .iter()
            .map(|p| p.replace('-', "_"))
            .collect::<Vec<_>>()
            .join("_");
        format!("_{bin}_{suffix}")
    }
}

fn format_zsh_opt_specs(opt: &ArgSpec) -> Vec<String> {
    let desc = escape_zsh_arg_help(&opt.help);
    let val_suffix = if opt.takes_value {
        let label = escape_zsh_arg_help(&opt.value_name);
        if !opt.possible_values.is_empty() {
            let vals = opt.possible_values.join(" ");
            format!(":{label}:({vals})")
        } else if opt.is_file {
            format!(":{label}:_files")
        } else {
            format!(":{label}: ")
        }
    } else {
        String::new()
    };

    let mut specs = Vec::new();
    match (opt.short, opt.long.as_deref()) {
        (Some(s), Some(l)) => {
            let eq = if opt.takes_value { "=" } else { "" };
            specs.push(format!("'(-{s} --{l})-{s}[{desc}]{val_suffix}'"));
            specs.push(format!("'(-{s} --{l})--{l}{eq}[{desc}]{val_suffix}'"));
        }
        (None, Some(l)) => {
            let eq = if opt.takes_value { "=" } else { "" };
            specs.push(format!("'--{l}{eq}[{desc}]{val_suffix}'"));
        }
        (Some(s), None) => {
            specs.push(format!("'-{s}[{desc}]{val_suffix}'"));
        }
        (None, None) => {}
    }
    specs
}

fn escape_zsh_arg_help(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('\'', "'\\''")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace(':', "\\:")
}

fn escape_zsh_describe(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('\'', "'\\''")
}

// ---------------------------------------------------------------------------
// Fish completion generator
// ---------------------------------------------------------------------------

fn generate_fish(tree: &CommandTree) -> String {
    let bin = &tree.bin_name;
    let value_flags: Vec<String> = tree.all_value_taking_flags().into_iter().collect();

    let mut out = String::new();
    out.push_str(&format!("# Fish completion for {bin}\n"));
    out.push_str(&format!("# Usage: {bin} completions fish | source\n\n"));

    // Helper function computing the active subcommand path while skipping option flags & values
    out.push_str(&format!("function __fish_{bin}_cmd_is\n"));
    out.push_str("    set -l expected $argv\n");
    out.push_str("    set -l tokens (commandline -opc)\n");
    out.push_str("    set -e tokens[1]\n");
    out.push_str("    set -l path\n");
    out.push_str("    set -l skip_next 0\n");
    out.push_str("    for tok in $tokens\n");
    out.push_str("        if test $skip_next -eq 1\n");
    out.push_str("            set skip_next 0\n");
    out.push_str("            continue\n");
    out.push_str("        end\n");
    out.push_str("        if test \"$tok\" = \"--\"\n");
    out.push_str("            break\n");
    out.push_str("        end\n");
    if !value_flags.is_empty() {
        let quoted = value_flags
            .iter()
            .map(|f| format!("'{f}'"))
            .collect::<Vec<_>>()
            .join(" ");
        out.push_str(&format!("        if contains -- \"$tok\" {quoted}\n"));
        out.push_str("            set skip_next 1\n");
        out.push_str("            continue\n");
        out.push_str("        end\n");
    }
    out.push_str("        if string match -q -- '-*' \"$tok\"\n");
    out.push_str("            continue\n");
    out.push_str("        end\n");
    out.push_str("        set -a path \"$tok\"\n");
    out.push_str("    end\n");
    out.push_str("    set -l expected_len (count $expected)\n");
    out.push_str("    test (count $path) -eq $expected_len; or return 1\n");
    out.push_str("    if test $expected_len -eq 0\n");
    out.push_str("        return 0\n");
    out.push_str("    end\n");
    out.push_str("    for idx in (seq 1 $expected_len)\n");
    out.push_str("        if test \"$path[$idx]\" != \"$expected[$idx]\"\n");
    out.push_str("            return 1\n");
    out.push_str("        end\n");
    out.push_str("    end\n");
    out.push_str("    return 0\n");
    out.push_str("end\n\n");

    for node in &tree.nodes {
        let cond = if node.path.is_empty() {
            format!("__fish_{bin}_cmd_is")
        } else {
            format!("__fish_{bin}_cmd_is {}", node.path.join(" "))
        };

        for sub in &node.subcommands {
            let desc = escape_fish(&sub.about);
            out.push_str(&format!(
                "complete -c {bin} -n '{cond}' -f -a '{}' -d '{desc}'\n",
                sub.name
            ));
        }

        for val in &node.positional_values {
            out.push_str(&format!(
                "complete -c {bin} -n '{cond}' -f -a '{val}'\n"
            ));
        }

        for opt in &node.options {
            let mut line = format!("complete -c {bin} -n '{cond}'");
            if let Some(s) = opt.short {
                line.push_str(&format!(" -s {s}"));
            }
            if let Some(l) = &opt.long {
                line.push_str(&format!(" -l {l}"));
            }
            if opt.takes_value {
                line.push_str(" -r");
                if !opt.possible_values.is_empty() {
                    line.push_str(&format!(" -f -a '{}'", opt.possible_values.join(" ")));
                } else if opt.is_file {
                    line.push_str(" -F");
                }
            }
            if !opt.help.is_empty() {
                line.push_str(&format!(" -d '{}'", escape_fish(&opt.help)));
            }
            line.push('\n');
            out.push_str(&line);
        }
    }

    out
}

fn escape_fish(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('\'', "\\'")
}

// ---------------------------------------------------------------------------
// PowerShell completion generator
// ---------------------------------------------------------------------------

fn generate_powershell(tree: &CommandTree) -> String {
    let bin = &tree.bin_name;
    let value_flags: Vec<String> = tree
        .all_value_taking_flags()
        .into_iter()
        .map(|f| format!("'{f}'"))
        .collect();

    let mut global_val_map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for node in &tree.nodes {
        for opt in &node.options {
            if opt.takes_value && !opt.possible_values.is_empty() {
                if let Some(long) = &opt.long {
                    global_val_map
                        .entry(format!("--{long}"))
                        .or_insert_with(|| opt.possible_values.clone());
                }
                if let Some(short) = opt.short {
                    global_val_map
                        .entry(format!("-{short}"))
                        .or_insert_with(|| opt.possible_values.clone());
                }
            }
        }
    }

    let mut out = String::new();
    out.push_str(&format!("# PowerShell completion for {bin}\n"));
    out.push_str(&format!(
        "# Usage: {bin} completions powershell | Out-String | Invoke-Expression\n\n"
    ));
    out.push_str(&format!(
        "Register-ArgumentCompleter -Native -CommandName '{bin}' -ScriptBlock {{\n"
    ));
    out.push_str("    param($wordToComplete, $commandAst, $cursorPosition)\n\n");
    out.push_str(&format!(
        "    $valueFlags = @({})\n",
        value_flags.join(", ")
    ));
    out.push_str("    $elements = $commandAst.CommandElements\n");
    out.push_str("    $cmdParts = @()\n");
    out.push_str("    $skipNext = $false\n");
    out.push_str("    $prev = ''\n");
    out.push_str("    for ($i = 1; $i -lt $elements.Count; $i++) {\n");
    out.push_str("        $el = $elements[$i]\n");
    out.push_str("        if ($el.Extent.StartOffset -ge $cursorPosition) { break }\n");
    out.push_str("        $text = $el.Extent.Text\n");
    out.push_str("        if ($text -eq $wordToComplete -and $el.Extent.EndOffset -ge $cursorPosition) { break }\n");
    out.push_str("        $prev = $text\n");
    out.push_str("        if ($skipNext) { $skipNext = $false; continue }\n");
    out.push_str("        if ($text -eq '--') { break }\n");
    out.push_str("        if ($valueFlags -contains $text) { $skipNext = $true; continue }\n");
    out.push_str("        if ($text.StartsWith('-')) { continue }\n");
    out.push_str("        $cmdParts += $text\n");
    out.push_str("    }\n");
    out.push_str(&format!(
        "    $commandPath = (@('{bin}') + $cmdParts) -join ';'\n\n"
    ));

    // Option value completions based on previous flag
    out.push_str("    $valCandidates = switch ($prev) {\n");
    out.push_str("        '--format' {\n");
    out.push_str(&format!(
        "            if ($commandPath -eq '{bin};export') {{ @('csv', 'json', 'sql', 'xml', 'markdown', 'xlsx') }}\n"
    ));
    out.push_str("            else { @('table', 'json', 'ndjson', 'csv', 'markdown') }\n");
    out.push_str("        }\n");
    for (flag, vals) in &global_val_map {
        if flag == "--format" {
            continue;
        }
        let items = vals
            .iter()
            .map(|v| format!("'{v}'"))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!("        '{flag}' {{ @({items}) }}\n"));
    }
    out.push_str("        default { $null }\n");
    out.push_str("    }\n");
    out.push_str("    if ($null -ne $valCandidates) {\n");
    out.push_str("        $valCandidates | Where-Object { $_ -like \"$wordToComplete*\" } | ForEach-Object {\n");
    out.push_str("            [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)\n");
    out.push_str("        }\n");
    out.push_str("        return\n");
    out.push_str("    }\n\n");

    out.push_str("    $completions = switch ($commandPath) {\n");
    for node in &tree.nodes {
        let key = if node.path.is_empty() {
            bin.clone()
        } else {
            format!("{bin};{}", node.path.join(";"))
        };
        out.push_str(&format!("        '{key}' {{\n"));
        for sub in &node.subcommands {
            let tip = escape_ps(if sub.about.is_empty() {
                &sub.name
            } else {
                &sub.about
            });
            out.push_str(&format!(
                "            [System.Management.Automation.CompletionResult]::new('{}', '{}', 'ParameterValue', '{tip}')\n",
                sub.name, sub.name
            ));
        }
        for val in &node.positional_values {
            out.push_str(&format!(
                "            [System.Management.Automation.CompletionResult]::new('{val}', '{val}', 'ParameterValue', '{val}')\n"
            ));
        }
        for opt in &node.options {
            let tip = escape_ps(if opt.help.is_empty() {
                opt.long.as_deref().unwrap_or("")
            } else {
                &opt.help
            });
            if let Some(long) = &opt.long {
                let flag = format!("--{long}");
                out.push_str(&format!(
                    "            [System.Management.Automation.CompletionResult]::new('{flag}', '{flag}', 'ParameterName', '{tip}')\n"
                ));
            }
            if let Some(short) = opt.short {
                let flag = format!("-{short}");
                out.push_str(&format!(
                    "            [System.Management.Automation.CompletionResult]::new('{flag}', '{flag}', 'ParameterName', '{tip}')\n"
                ));
            }
        }
        out.push_str("            break\n");
        out.push_str("        }\n");
    }
    out.push_str("    }\n\n");
    out.push_str("    $completions | Where-Object { $_.CompletionText -like \"$wordToComplete*\" }\n");
    out.push_str("}\n");
    out
}

fn escape_ps(raw: &str) -> String {
    raw.replace('\'', "''")
}
