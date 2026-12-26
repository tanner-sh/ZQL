use crate::i18n::{CoreMsg, Locale, current_locale, messages};
use crate::models::{DatabaseSession, DatabaseSessionPage, SessionBlock};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub const SESSION_POLL_INTERVAL_MS: u64 = 5_000;
pub const LONG_RUNNING_SECONDS: i64 = 60;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BlockingNode {
    pub session_id: String,
    pub session: Option<DatabaseSession>,
    pub wait_object: Option<String>,
    pub wait_seconds: Option<i64>,
    pub blocked_sql: Option<String>,
    pub children: Vec<BlockingNode>,
    /// Total downstream blocked sessions (direct + indirect).
    pub blocked_count: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct BlockingAnalysis {
    pub trees: Vec<BlockingNode>,
    /// Session IDs participating in mutual-wait cycles (deadlocks).
    pub cycle_session_ids: Vec<String>,
    /// Total distinct blocked sessions.
    pub blocked_sessions: usize,
}

pub fn format_session_duration(seconds: Option<i64>) -> String {
    format_session_duration_for(seconds, current_locale())
}

pub fn format_session_duration_for(seconds: Option<i64>, locale: Locale) -> String {
    match seconds {
        None => "—".into(),
        Some(s) if s < 0 => "—".into(),
        Some(s) => messages::format_duration_seconds(s, locale),
    }
}

pub fn is_idle(session: &DatabaseSession) -> bool {
    let marker = format!(
        "{} {}",
        session.state.as_deref().unwrap_or(""),
        session.command.as_deref().unwrap_or("")
    )
    .to_ascii_lowercase();
    let sql_empty = session
        .sql
        .as_deref()
        .map(|s| s.trim().is_empty())
        .unwrap_or(true);
    sql_empty || marker.contains("sleep") || marker.contains("idle")
}

pub fn is_long_running(session: &DatabaseSession) -> bool {
    !is_idle(session) && session.duration_seconds.unwrap_or(0) >= LONG_RUNNING_SECONDS
}

pub fn session_duration_label(session: &DatabaseSession) -> String {
    session_duration_label_for(session, current_locale())
}

pub fn session_duration_label_for(session: &DatabaseSession, locale: Locale) -> String {
    let duration = format_session_duration_for(session.duration_seconds, locale);
    if duration == "—" {
        duration
    } else if is_idle(session) {
        messages::format_idle_duration(&duration, locale)
    } else {
        duration
    }
}

/// Active sessions first (longest running first), idle sessions after.
pub fn order_sessions(sessions: &[DatabaseSession]) -> Vec<DatabaseSession> {
    let mut indexed: Vec<(usize, &DatabaseSession)> = sessions.iter().enumerate().collect();
    indexed.sort_by(|(li, l), (ri, r)| {
        let l_idle = u8::from(is_idle(l));
        let r_idle = u8::from(is_idle(r));
        l_idle
            .cmp(&r_idle)
            .then_with(|| {
                r.duration_seconds
                    .unwrap_or(-1)
                    .cmp(&l.duration_seconds.unwrap_or(-1))
            })
            .then_with(|| li.cmp(ri))
    });
    indexed.into_iter().map(|(_, s)| s.clone()).collect()
}

pub fn session_summary(page: &DatabaseSessionPage) -> String {
    session_summary_for(page, current_locale())
}

pub fn session_summary_for(page: &DatabaseSessionPage, locale: Locale) -> String {
    if !page.supported {
        return page
            .message
            .clone()
            .unwrap_or_else(|| CoreMsg::ActiveSessionsUnsupported.get(locale).into());
    }
    if let Some(msg) = &page.message
        && !msg.is_empty()
    {
        return msg.clone();
    }
    let active = page.sessions.iter().filter(|s| !is_idle(s)).count();
    let idle = page.sessions.len().saturating_sub(active);
    if idle == 0 {
        messages::format_session_summary_all_active(page.sessions.len(), locale)
    } else {
        messages::format_session_summary_mixed(page.sessions.len(), active, idle, locale)
    }
}

/// Build wait-chain trees with downstream blocked counts and three-color DFS deadlock cycle detection.
pub fn analyze_blocking(sessions: &[DatabaseSession], blocks: &[SessionBlock]) -> BlockingAnalysis {
    if blocks.is_empty() {
        return BlockingAnalysis::default();
    }

    let mut sessions_by_id: HashMap<&str, &DatabaseSession> = HashMap::new();
    for s in sessions {
        if let Some(id) = s.session_id.as_deref() {
            sessions_by_id.insert(id, s);
        }
    }

    let mut children: BTreeMap<String, Vec<&SessionBlock>> = BTreeMap::new();
    let mut blocked_ids: BTreeSet<String> = BTreeSet::new();
    let mut blocker_ids: Vec<String> = Vec::new();
    let mut blocker_seen: HashSet<String> = HashSet::new();

    for block in blocks {
        children
            .entry(block.blocking_session_id.clone())
            .or_default()
            .push(block);
        blocked_ids.insert(block.blocked_session_id.clone());
        if blocker_seen.insert(block.blocking_session_id.clone()) {
            blocker_ids.push(block.blocking_session_id.clone());
        }
    }

    let cycle_session_ids = find_cycle_members(&children);
    let roots: Vec<String> = blocker_ids
        .into_iter()
        .filter(|id| !blocked_ids.contains(id))
        .collect();

    let mut visited: HashSet<String> = HashSet::new();
    let mut trees: Vec<BlockingNode> = Vec::new();
    for root in &roots {
        let tree = build_node(root, None, &children, &sessions_by_id, &HashSet::new());
        collect_tree_session_ids(&tree, &mut visited);
        trees.push(tree);
    }

    // Emit a representative wait-tree for every disconnected deadlock cycle not already reached
    // from natural roots (handles both "normal tree + cycle" and "multiple independent cycles").
    for cid in &cycle_session_ids {
        if !visited.contains(cid) {
            let tree = build_node(cid, None, &children, &sessions_by_id, &HashSet::new());
            collect_tree_session_ids(&tree, &mut visited);
            trees.push(tree);
        }
    }

    BlockingAnalysis {
        trees,
        cycle_session_ids,
        blocked_sessions: blocked_ids.len(),
    }
}

fn collect_tree_session_ids(node: &BlockingNode, visited: &mut HashSet<String>) {
    visited.insert(node.session_id.clone());
    for child in &node.children {
        collect_tree_session_ids(child, visited);
    }
}

fn build_node(
    session_id: &str,
    edge: Option<&SessionBlock>,
    children: &BTreeMap<String, Vec<&SessionBlock>>,
    sessions_by_id: &HashMap<&str, &DatabaseSession>,
    path: &HashSet<String>,
) -> BlockingNode {
    let mut node = BlockingNode {
        session_id: session_id.to_string(),
        session: sessions_by_id.get(session_id).map(|s| (*s).clone()),
        wait_object: edge.and_then(|e| e.wait_object.clone()),
        wait_seconds: edge.and_then(|e| e.wait_seconds),
        blocked_sql: edge.and_then(|e| e.blocked_sql.clone()),
        children: Vec::new(),
        blocked_count: 0,
    };
    if path.contains(session_id) {
        return node;
    }
    let mut next_path = path.clone();
    next_path.insert(session_id.to_string());
    if let Some(edges) = children.get(session_id) {
        for child in edges {
            let built = build_node(
                &child.blocked_session_id,
                Some(child),
                children,
                sessions_by_id,
                &next_path,
            );
            node.blocked_count += 1 + built.blocked_count;
            node.children.push(built);
        }
    }
    node
}

fn find_cycle_members(children: &BTreeMap<String, Vec<&SessionBlock>>) -> Vec<String> {
    let mut done: HashSet<String> = HashSet::new();
    let mut on_stack: Vec<String> = Vec::new();
    let mut on_stack_set: HashSet<String> = HashSet::new();
    let mut members: Vec<String> = Vec::new();
    let mut member_set: HashSet<String> = HashSet::new();

    fn visit(
        id: &str,
        children: &BTreeMap<String, Vec<&SessionBlock>>,
        done: &mut HashSet<String>,
        on_stack: &mut Vec<String>,
        on_stack_set: &mut HashSet<String>,
        members: &mut Vec<String>,
        member_set: &mut HashSet<String>,
    ) {
        if done.contains(id) {
            return;
        }
        if on_stack_set.contains(id) {
            if let Some(pos) = on_stack.iter().rposition(|x| x == id) {
                for m in &on_stack[pos..] {
                    if member_set.insert(m.clone()) {
                        members.push(m.clone());
                    }
                }
            }
            return;
        }
        on_stack.push(id.to_string());
        on_stack_set.insert(id.to_string());
        if let Some(edges) = children.get(id) {
            for edge in edges {
                visit(
                    &edge.blocked_session_id,
                    children,
                    done,
                    on_stack,
                    on_stack_set,
                    members,
                    member_set,
                );
            }
        }
        on_stack.pop();
        on_stack_set.remove(id);
        done.insert(id.to_string());
    }

    for id in children.keys() {
        visit(
            id,
            children,
            &mut done,
            &mut on_stack,
            &mut on_stack_set,
            &mut members,
            &mut member_set,
        );
    }
    members
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_session(id: &str, sql: Option<&str>, state: Option<&str>, dur: i64) -> DatabaseSession {
        DatabaseSession {
            session_id: Some(id.into()),
            user: Some("app".into()),
            host: Some("127.0.0.1".into()),
            database: Some("demo".into()),
            state: state.map(Into::into),
            command: None,
            duration_seconds: Some(dur),
            sql: sql.map(Into::into),
        }
    }

    #[test]
    fn blocking_chain_computes_downstream_counts() {
        let sessions = vec![
            mk_session("1", Some("UPDATE orders SET x=1"), Some("active"), 120),
            mk_session("2", Some("UPDATE orders SET x=2"), Some("waiting"), 60),
            mk_session("3", Some("DELETE FROM orders"), Some("waiting"), 30),
        ];
        let blocks = vec![
            SessionBlock {
                blocked_session_id: "2".into(),
                blocking_session_id: "1".into(),
                wait_object: Some("orders".into()),
                wait_seconds: Some(60),
                blocked_sql: None,
            },
            SessionBlock {
                blocked_session_id: "3".into(),
                blocking_session_id: "2".into(),
                wait_object: Some("orders".into()),
                wait_seconds: Some(30),
                blocked_sql: None,
            },
        ];
        let analysis = analyze_blocking(&sessions, &blocks);
        assert!(analysis.cycle_session_ids.is_empty());
        assert_eq!(analysis.blocked_sessions, 2);
        assert_eq!(analysis.trees.len(), 1);
        assert_eq!(analysis.trees[0].session_id, "1");
        assert_eq!(analysis.trees[0].blocked_count, 2);
        assert_eq!(analysis.trees[0].children[0].blocked_count, 1);
    }

    #[test]
    fn blocking_chain_detects_deadlock_cycle_without_infinite_recursion() {
        let blocks = vec![
            SessionBlock {
                blocked_session_id: "10".into(),
                blocking_session_id: "20".into(),
                wait_object: None,
                wait_seconds: None,
                blocked_sql: None,
            },
            SessionBlock {
                blocked_session_id: "20".into(),
                blocking_session_id: "10".into(),
                wait_object: None,
                wait_seconds: None,
                blocked_sql: None,
            },
        ];
        let analysis = analyze_blocking(&[], &blocks);
        assert_eq!(analysis.cycle_session_ids.len(), 2);
        assert!(analysis.cycle_session_ids.contains(&"10".to_string()));
        assert!(analysis.cycle_session_ids.contains(&"20".to_string()));
        assert_eq!(analysis.trees.len(), 1);
    }

    #[test]
    fn idle_sessions_are_not_flagged_long_running() {
        let idle = mk_session("1", Some("SELECT 1"), Some("Sleep"), 999);
        assert!(is_idle(&idle));
        assert!(!is_long_running(&idle));
        let busy = mk_session("2", Some("SELECT 1"), Some("active"), 70);
        assert!(!is_idle(&busy));
        assert!(is_long_running(&busy));
    }

    #[test]
    fn p2_9_emits_trees_for_cycles_alongside_normal_chains_and_multiple_deadlocks() {
        // Normal wait chain 1 -> 2 PLUS two independent deadlock cycles (10 <-> 20 and 30 <-> 40)
        let blocks = vec![
            SessionBlock {
                blocked_session_id: "2".into(),
                blocking_session_id: "1".into(),
                wait_object: Some("t1".into()),
                wait_seconds: Some(10),
                blocked_sql: None,
            },
            SessionBlock {
                blocked_session_id: "10".into(),
                blocking_session_id: "20".into(),
                wait_object: Some("t2".into()),
                wait_seconds: Some(20),
                blocked_sql: None,
            },
            SessionBlock {
                blocked_session_id: "20".into(),
                blocking_session_id: "10".into(),
                wait_object: Some("t2".into()),
                wait_seconds: Some(20),
                blocked_sql: None,
            },
            SessionBlock {
                blocked_session_id: "30".into(),
                blocking_session_id: "40".into(),
                wait_object: Some("t3".into()),
                wait_seconds: Some(30),
                blocked_sql: None,
            },
            SessionBlock {
                blocked_session_id: "40".into(),
                blocking_session_id: "30".into(),
                wait_object: Some("t3".into()),
                wait_seconds: Some(30),
                blocked_sql: None,
            },
        ];
        let analysis = analyze_blocking(&[], &blocks);
        assert_eq!(analysis.cycle_session_ids.len(), 4);
        assert_eq!(analysis.blocked_sessions, 5);
        assert_eq!(analysis.trees.len(), 3, "trees: {:#?}", analysis.trees);
        let root_ids: Vec<&str> = analysis
            .trees
            .iter()
            .map(|t| t.session_id.as_str())
            .collect();
        assert_eq!(root_ids[0], "1");
        assert!(root_ids.contains(&"10") || root_ids.contains(&"20"));
        assert!(root_ids.contains(&"30") || root_ids.contains(&"40"));

        // When a natural root leads into a cycle (99 -> 10 <-> 20), do NOT duplicate the cycle tree
        let connected = vec![
            SessionBlock {
                blocked_session_id: "10".into(),
                blocking_session_id: "99".into(),
                wait_object: None,
                wait_seconds: None,
                blocked_sql: None,
            },
            SessionBlock {
                blocked_session_id: "20".into(),
                blocking_session_id: "10".into(),
                wait_object: None,
                wait_seconds: None,
                blocked_sql: None,
            },
            SessionBlock {
                blocked_session_id: "10".into(),
                blocking_session_id: "20".into(),
                wait_object: None,
                wait_seconds: None,
                blocked_sql: None,
            },
        ];
        let conn_analysis = analyze_blocking(&[], &connected);
        assert_eq!(conn_analysis.trees.len(), 1);
        assert_eq!(conn_analysis.trees[0].session_id, "99");
        assert_eq!(conn_analysis.cycle_session_ids.len(), 2);
    }
}
