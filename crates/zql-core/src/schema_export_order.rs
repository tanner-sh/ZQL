use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

const KIND_ORDER: &[&str] = &[
    "SEQUENCE",
    "TABLE",
    "FUNCTION",
    "VIEW",
    "MATERIALIZED_VIEW",
    "PROCEDURE",
    "TRIGGER",
];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExportOrderNode {
    pub key: String,
    pub kind: String,
    pub name: String,
}

/// `dependent` depends on `dependency` (`dependency` must be created first).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExportOrderEdge {
    pub dependent: String,
    pub dependency: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExportOrderResult {
    pub ordered: Vec<ExportOrderNode>,
    pub depends_on: HashMap<String, Vec<String>>,
    /// Strongly connected components with >= 2 objects (mutual FK cycles).
    pub cycles: Vec<Vec<String>>,
}

pub fn kind_rank(kind: &str) -> usize {
    let upper = kind.to_ascii_uppercase();
    KIND_ORDER
        .iter()
        .position(|k| *k == upper)
        .unwrap_or(KIND_ORDER.len())
}

#[derive(Eq, PartialEq)]
struct QueueKey {
    rank: usize,
    name_lower: String,
    pos: usize,
    key: String,
}

impl Ord for QueueKey {
    fn cmp(&self, other: &Self) -> Ordering {
        // Min-heap via reversed comparisons
        other
            .rank
            .cmp(&self.rank)
            .then_with(|| other.name_lower.cmp(&self.name_lower))
            .then_with(|| other.pos.cmp(&self.pos))
    }
}

impl PartialOrd for QueueKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Deterministic topological sort for schema DDL export + iterative Tarjan SCC cycle reporting.
pub fn order_schema_export(
    nodes: &[ExportOrderNode],
    edges: &[ExportOrderEdge],
) -> ExportOrderResult {
    let mut by_key: HashMap<String, ExportOrderNode> = HashMap::new();
    let mut position: HashMap<String, usize> = HashMap::new();
    let mut insertion_keys: Vec<String> = Vec::new();

    for node in nodes {
        if !by_key.contains_key(&node.key) {
            position.insert(node.key.clone(), insertion_keys.len());
            insertion_keys.push(node.key.clone());
            by_key.insert(node.key.clone(), node.clone());
        }
    }

    let mut dependencies: HashMap<String, Vec<String>> = HashMap::new();
    let mut dep_sets: HashMap<String, HashSet<String>> = HashMap::new();
    let mut dependents: HashMap<String, Vec<String>> = HashMap::new();
    let mut dependent_sets: HashMap<String, HashSet<String>> = HashMap::new();

    for key in &insertion_keys {
        dependencies.insert(key.clone(), Vec::new());
        dep_sets.insert(key.clone(), HashSet::new());
        dependents.insert(key.clone(), Vec::new());
        dependent_sets.insert(key.clone(), HashSet::new());
    }

    for edge in edges {
        if !by_key.contains_key(&edge.dependent) || !by_key.contains_key(&edge.dependency) {
            continue;
        }
        // Self-reference is legal in CREATE TABLE and is NOT a cycle.
        if edge.dependent == edge.dependency {
            continue;
        }
        if dep_sets
            .get_mut(&edge.dependent)
            .unwrap()
            .insert(edge.dependency.clone())
        {
            dependencies
                .get_mut(&edge.dependent)
                .unwrap()
                .push(edge.dependency.clone());
        }
        if dependent_sets
            .get_mut(&edge.dependency)
            .unwrap()
            .insert(edge.dependent.clone())
        {
            dependents
                .get_mut(&edge.dependency)
                .unwrap()
                .push(edge.dependent.clone());
        }
    }

    let mk_qkey = |k: &str| -> QueueKey {
        let n = &by_key[k];
        QueueKey {
            rank: kind_rank(&n.kind),
            name_lower: n.name.to_lowercase(),
            pos: position[k],
            key: k.to_string(),
        }
    };

    let mut remaining: HashMap<String, usize> = HashMap::new();
    let mut ready: BinaryHeap<QueueKey> = BinaryHeap::new();
    for k in &insertion_keys {
        let count = dependencies[k].len();
        remaining.insert(k.clone(), count);
        if count == 0 {
            ready.push(mk_qkey(k));
        }
    }

    let mut ordered: Vec<ExportOrderNode> = Vec::with_capacity(by_key.len());
    let mut emitted: HashSet<String> = HashSet::new();

    while emitted.len() < by_key.len() {
        let next = loop {
            match ready.pop() {
                Some(q) if !emitted.contains(&q.key) => break Some(q.key),
                Some(_) => continue,
                None => break None,
            }
        };
        let next_key = match next {
            Some(k) => k,
            None => {
                // Remaining nodes are in or depend on cycles; pick highest-priority unemitted node.
                insertion_keys
                    .iter()
                    .filter(|k| !emitted.contains(*k))
                    .map(|k| mk_qkey(k))
                    .max()
                    .expect("unemitted node must exist")
                    .key
            }
        };

        emitted.insert(next_key.clone());
        ordered.push(by_key[&next_key].clone());

        for dep in &dependents[&next_key] {
            if emitted.contains(dep) {
                continue;
            }
            let c = remaining.get_mut(dep).unwrap();
            *c = c.saturating_sub(1);
            if *c == 0 {
                ready.push(mk_qkey(dep));
            }
        }
    }

    let output_pos: HashMap<&str, usize> = ordered
        .iter()
        .enumerate()
        .map(|(i, n)| (n.key.as_str(), i))
        .collect();

    let mut depends_on: HashMap<String, Vec<String>> = HashMap::new();
    for n in &ordered {
        let mut deps = dependencies[&n.key].clone();
        deps.sort_by_key(|k| output_pos[k.as_str()]);
        depends_on.insert(n.key.clone(), deps);
    }

    let cycles = tarjan_cycles(&ordered, &dependencies, &by_key, &output_pos);
    ExportOrderResult {
        ordered,
        depends_on,
        cycles,
    }
}

fn tarjan_cycles(
    ordered: &[ExportOrderNode],
    dependencies: &HashMap<String, Vec<String>>,
    by_key: &HashMap<String, ExportOrderNode>,
    output_pos: &HashMap<&str, usize>,
) -> Vec<Vec<String>> {
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut low: HashMap<String, usize> = HashMap::new();
    let mut stack: Vec<String> = Vec::new();
    let mut on_stack: HashSet<String> = HashSet::new();
    let mut components: Vec<Vec<String>> = Vec::new();
    let mut counter: usize = 0;

    for node in ordered {
        if index.contains_key(&node.key) {
            continue;
        }
        // Iterative Tarjan SCC
        let mut work: Vec<(String, usize)> = Vec::new();
        index.insert(node.key.clone(), counter);
        low.insert(node.key.clone(), counter);
        counter += 1;
        stack.push(node.key.clone());
        on_stack.insert(node.key.clone());
        work.push((node.key.clone(), 0));

        while let Some((current, next_idx)) = work.last_mut() {
            let cur_key = current.clone();
            let neighbors = &dependencies[&cur_key];
            if *next_idx < neighbors.len() {
                let next = neighbors[*next_idx].clone();
                *next_idx += 1;
                if !index.contains_key(&next) {
                    index.insert(next.clone(), counter);
                    low.insert(next.clone(), counter);
                    counter += 1;
                    stack.push(next.clone());
                    on_stack.insert(next.clone());
                    work.push((next, 0));
                } else if on_stack.contains(&next) {
                    let next_i = index[&next];
                    let cur_low = low.get_mut(&cur_key).unwrap();
                    *cur_low = (*cur_low).min(next_i);
                }
                continue;
            }
            work.pop();
            if let Some((parent, _)) = work.last() {
                let cur_low = low[&cur_key];
                let p_low = low.get_mut(parent).unwrap();
                *p_low = (*p_low).min(cur_low);
            }
            if low[&cur_key] == index[&cur_key] {
                let mut comp = Vec::new();
                while let Some(member) = stack.pop() {
                    on_stack.remove(&member);
                    let done = member == cur_key;
                    comp.push(member);
                    if done {
                        break;
                    }
                }
                if comp.len() > 1 {
                    components.push(comp);
                }
            }
        }
    }

    let mut result: Vec<Vec<String>> = components
        .into_iter()
        .map(|mut comp| {
            comp.sort_by_key(|k| output_pos[k.as_str()]);
            comp.into_iter().map(|k| by_key[&k].name.clone()).collect()
        })
        .collect();
    result.sort_by(|a, b| a[0].to_lowercase().cmp(&b[0].to_lowercase()));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(k: &str, kind: &str, name: &str) -> ExportOrderNode {
        ExportOrderNode {
            key: k.into(),
            kind: kind.into(),
            name: name.into(),
        }
    }

    #[test]
    fn orders_by_fk_and_kind_rank() {
        let nodes = vec![
            node("v1", "VIEW", "v_orders"),
            node("t_orders", "TABLE", "orders"),
            node("t_users", "TABLE", "users"),
            node("seq_id", "SEQUENCE", "seq_orders"),
        ];
        let edges = vec![
            ExportOrderEdge {
                dependent: "t_orders".into(),
                dependency: "t_users".into(),
            },
            ExportOrderEdge {
                dependent: "v1".into(),
                dependency: "t_orders".into(),
            },
        ];
        let res = order_schema_export(&nodes, &edges);
        let names: Vec<&str> = res.ordered.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, vec!["seq_orders", "users", "orders", "v_orders"]);
        assert!(res.cycles.is_empty());
    }

    #[test]
    fn detects_mutual_fk_cycles_and_ignores_self_reference() {
        let nodes = vec![
            node("a", "TABLE", "alpha"),
            node("b", "TABLE", "beta"),
            node("c", "TABLE", "tree_node"),
        ];
        let edges = vec![
            ExportOrderEdge {
                dependent: "a".into(),
                dependency: "b".into(),
            },
            ExportOrderEdge {
                dependent: "b".into(),
                dependency: "a".into(),
            },
            ExportOrderEdge {
                dependent: "c".into(),
                dependency: "c".into(),
            },
        ];
        let res = order_schema_export(&nodes, &edges);
        assert_eq!(res.ordered.len(), 3);
        assert_eq!(
            res.cycles,
            vec![vec!["alpha".to_string(), "beta".to_string()]]
        );
    }
}
