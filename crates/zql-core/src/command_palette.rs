use serde::{Deserialize, Serialize};

pub const RECENT_COMMAND_LIMIT: usize = 5;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PaletteCommand {
    pub id: String,
    pub title: String,
    pub section: String,
    pub keywords: Option<String>,
    pub hint: Option<String>,
    pub disabled_reason: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScoredCommand {
    pub command: PaletteCommand,
    pub score: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandGroup {
    pub section: String,
    pub commands: Vec<ScoredCommand>,
}

/// Match quality score:
/// title prefix (100) > title contains (80) > keywords prefix (70) >
/// keywords contains (60) > title subsequence (40) > keywords subsequence (30).
pub fn score_command(command: &PaletteCommand, query: &str) -> Option<i32> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Some(0);
    }
    let title = command.title.to_lowercase();
    let keywords = command
        .keywords
        .as_deref()
        .unwrap_or("")
        .to_lowercase();
    if title.starts_with(&needle) {
        return Some(100);
    }
    if title.contains(&needle) {
        return Some(80);
    }
    if keywords.starts_with(&needle) {
        return Some(70);
    }
    if keywords.contains(&needle) {
        return Some(60);
    }
    if is_subsequence(&needle, &title) {
        return Some(40);
    }
    if is_subsequence(&needle, &keywords) {
        return Some(30);
    }
    None
}

/// Filter and rank commands: disabled always sorted last, recent commands get a small tie-break boost.
pub fn filter_commands(
    commands: &[PaletteCommand],
    query: &str,
    recent_ids: &[String],
) -> Vec<ScoredCommand> {
    let ranked = !query.trim().is_empty();
    let mut scored: Vec<(usize, ScoredCommand)> = Vec::new();

    for (order, cmd) in commands.iter().enumerate() {
        let Some(base) = score_command(cmd, query) else {
            continue;
        };
        let bonus = recent_ids
            .iter()
            .position(|id| id == &cmd.id)
            .map(|idx| (RECENT_COMMAND_LIMIT.saturating_sub(idx)) as i32)
            .unwrap_or(0);
        scored.push((
            order,
            ScoredCommand {
                command: cmd.clone(),
                score: base + bonus,
            },
        ));
    }

    scored.sort_by(|(lo, left), (ro, right)| {
        let ld = u8::from(left.command.disabled_reason.is_some());
        let rd = u8::from(right.command.disabled_reason.is_some());
        ld.cmp(&rd)
            .then_with(|| right.score.cmp(&left.score))
            .then_with(|| {
                if ranked {
                    left.command
                        .title
                        .chars()
                        .count()
                        .cmp(&right.command.title.chars().count())
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| lo.cmp(ro))
    });

    scored.into_iter().map(|(_, s)| s).collect()
}

pub fn group_commands(commands: &[ScoredCommand]) -> Vec<CommandGroup> {
    let mut groups: Vec<CommandGroup> = Vec::new();
    for item in commands {
        if let Some(existing) = groups.iter_mut().find(|g| g.section == item.command.section) {
            existing.commands.push(item.clone());
        } else {
            groups.push(CommandGroup {
                section: item.command.section.clone(),
                commands: vec![item.clone()],
            });
        }
    }
    groups
}

/// Move keyboard selection skipping disabled items; returns `None` if all disabled or empty.
pub fn move_command_selection(
    current: Option<usize>,
    delta: isize,
    commands: &[ScoredCommand],
) -> Option<usize> {
    let total = commands.len();
    if total == 0 {
        return None;
    }
    let mut idx: isize = match current {
        Some(c) => c as isize,
        None => {
            if delta > 0 {
                -1
            } else {
                0
            }
        }
    };
    let total_i = total as isize;
    for _ in 0..total {
        idx = (idx + delta).rem_euclid(total_i);
        if commands[idx as usize].command.disabled_reason.is_none() {
            return Some(idx as usize);
        }
    }
    None
}

pub fn remember_command(recent_ids: &[String], id: &str) -> Vec<String> {
    let mut next = Vec::with_capacity(RECENT_COMMAND_LIMIT);
    next.push(id.to_string());
    for existing in recent_ids {
        if existing != id && next.len() < RECENT_COMMAND_LIMIT {
            next.push(existing.clone());
        }
    }
    next
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut n_iter = needle.chars();
    let Some(mut target) = n_iter.next() else {
        return true;
    };
    for ch in haystack.chars() {
        if ch == target {
            match n_iter.next() {
                Some(next) => target = next,
                None => return true,
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(id: &str, title: &str, kw: &str, disabled: Option<&str>) -> PaletteCommand {
        PaletteCommand {
            id: id.into(),
            title: title.into(),
            section: "管理".into(),
            keywords: Some(kw.into()),
            hint: None,
            disabled_reason: disabled.map(Into::into),
        }
    }

    #[test]
    fn scoring_and_disabled_sinking() {
        let cmds = vec![
            cmd("bk", "备份与恢复", "backup restore", Some("请先选择连接")),
            cmd("diff", "结构对比", "schema diff", None),
            cmd("sql", "新建 SQL 标签", "sql tab", None),
        ];
        // Subsequence match "bk" matches "backup" but disabled item sinks below enabled matches
        let res = filter_commands(&cmds, "bk", &[]);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].command.id, "bk");
        assert_eq!(move_command_selection(None, 1, &res), None);

        // Recent boost promotes used command on empty query
        let recent = remember_command(&[], "sql");
        let empty_res = filter_commands(&cmds, "", &recent);
        assert_eq!(empty_res[0].command.id, "sql");
        assert_eq!(empty_res.last().unwrap().command.id, "bk");
    }
}
