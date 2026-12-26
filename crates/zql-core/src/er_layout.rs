use crate::models::{DiagramKeyColumn, DiagramRelation, DiagramTable, SchemaDiagram};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const NODE_WIDTH: f32 = 200.0;
pub const NODE_HEADER_HEIGHT: f32 = 30.0;
pub const NODE_ROW_HEIGHT: f32 = 20.0;
pub const NODE_FOOTER_HEIGHT: f32 = 18.0;
pub const LAYER_GAP: f32 = 96.0;
pub const NODE_GAP: f32 = 24.0;
pub const CANVAS_PADDING: f32 = 24.0;
pub const MAX_VISIBLE_KEY_COLUMNS: usize = 8;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ErColumnPair {
    pub from_column: String,
    pub to_column: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ErNode {
    pub name: String,
    pub schema_name: String,
    pub columns: Vec<DiagramKeyColumn>,
    pub hidden_column_count: usize,
    pub column_count: usize,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub layer: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ErEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub columns: Vec<ErColumnPair>,
    pub points: Vec<Point>,
    pub self_reference: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ErModel {
    pub nodes: Vec<ErNode>,
    pub edges: Vec<ErEdge>,
    pub width: f32,
    pub height: f32,
    pub connected_tables: usize,
}

#[derive(Clone, Debug)]
pub struct MergedRelation {
    pub id: String,
    pub from: String,
    pub to: String,
    pub columns: Vec<ErColumnPair>,
}

fn norm(s: &str) -> String {
    s.trim().to_lowercase()
}

fn node_height(visible_cols: usize, has_hidden: bool) -> f32 {
    NODE_HEADER_HEIGHT
        + (visible_cols as f32) * NODE_ROW_HEIGHT
        + if has_hidden { NODE_FOOTER_HEIGHT } else { 0.0 }
}

/// Merge composite foreign keys sharing one constraint into a single edge.
pub fn merge_relations(relations: &[DiagramRelation]) -> Vec<MergedRelation> {
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, MergedRelation> = HashMap::new();
    for rel in relations {
        let id = format!(
            "{}:{}->{}",
            rel.constraint_name.as_deref().unwrap_or("fk"),
            norm(&rel.from_table),
            norm(&rel.to_table)
        );
        let pair = ErColumnPair {
            from_column: rel.from_column.clone(),
            to_column: rel.to_column.clone(),
        };
        if let Some(existing) = map.get_mut(&id) {
            existing.columns.push(pair);
        } else {
            order.push(id.clone());
            map.insert(
                id.clone(),
                MergedRelation {
                    id,
                    from: rel.from_table.clone(),
                    to: rel.to_table.clone(),
                    columns: vec![pair],
                },
            );
        }
    }
    order.into_iter().filter_map(|id| map.remove(&id)).collect()
}

/// Cycle-safe longest-path layering: referenced dictionary tables on left (layer 0), referencing tables right.
pub fn assign_layers(tables: &[DiagramTable], edges: &[MergedRelation]) -> HashMap<String, usize> {
    let mut targets: HashMap<String, Vec<String>> = HashMap::new();
    for t in tables {
        targets.entry(norm(&t.name)).or_default();
    }
    for e in edges {
        let f = norm(&e.from);
        let t = norm(&e.to);
        if f != t {
            targets.entry(f).or_default().push(t);
        }
    }

    let mut layers: HashMap<String, usize> = HashMap::new();
    let mut visiting: HashSet<String> = HashSet::new();

    fn depth(
        name: &str,
        targets: &HashMap<String, Vec<String>>,
        layers: &mut HashMap<String, usize>,
        visiting: &mut HashSet<String>,
    ) -> usize {
        if let Some(&cached) = layers.get(name) {
            return cached;
        }
        if visiting.contains(name) {
            return 0;
        }
        visiting.insert(name.to_string());
        let mut best = 0usize;
        if let Some(outs) = targets.get(name) {
            for target in outs {
                best = best.max(depth(target, targets, layers, visiting) + 1);
            }
        }
        visiting.remove(name);
        layers.insert(name.to_string(), best);
        best
    }

    for t in tables {
        let k = norm(&t.name);
        depth(&k, &targets, &mut layers, &mut visiting);
    }
    layers
}

/// Single-pass barycenter ordering within each layer to minimize edge crossings deterministically.
pub fn order_within_layers(
    layers: &HashMap<String, usize>,
    tables: &[DiagramTable],
    edges: &[MergedRelation],
) -> HashMap<String, usize> {
    let mut by_layer: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for t in tables {
        let k = norm(&t.name);
        let layer = *layers.get(&k).unwrap_or(&0);
        by_layer.entry(layer).or_default().push(k);
    }

    let mut order: HashMap<String, usize> = HashMap::new();
    let first_layer = by_layer.keys().next().copied();
    for (layer, names) in by_layer {
        if Some(layer) == first_layer {
            for (idx, name) in names.into_iter().enumerate() {
                order.insert(name, idx);
            }
            continue;
        }
        let mut scored: Vec<(String, usize, f64)> = names
            .into_iter()
            .enumerate()
            .map(|(idx, name)| {
                let mut sum = 0.0;
                let mut cnt = 0usize;
                for e in edges {
                    if norm(&e.from) == name
                        && let Some(&pos) = order.get(&norm(&e.to))
                    {
                        sum += pos as f64;
                        cnt += 1;
                    }
                }
                let bary = if cnt > 0 {
                    sum / (cnt as f64)
                } else {
                    f64::INFINITY
                };
                (name, idx, bary)
            })
            .collect();
        scored.sort_by(|a, b| a.2.total_cmp(&b.2).then_with(|| a.1.cmp(&b.1)));
        for (pos, (name, _, _)) in scored.into_iter().enumerate() {
            order.insert(name, pos);
        }
    }
    order
}

/// Build deterministic GPUI-ready ER diagram geometry.
pub fn build_er_model(diagram: &SchemaDiagram) -> ErModel {
    let merged = merge_relations(&diagram.relations);
    let layers = assign_layers(&diagram.tables, &merged);
    let order = order_within_layers(&layers, &diagram.tables, &merged);

    let mut nodes: Vec<ErNode> = diagram
        .tables
        .iter()
        .map(|table| {
            let k = norm(&table.name);
            let visible: Vec<DiagramKeyColumn> = table
                .key_columns
                .iter()
                .take(MAX_VISIBLE_KEY_COLUMNS)
                .cloned()
                .collect();
            let hidden_keys = table.key_columns.len().saturating_sub(visible.len());
            let other_cols = table.column_count.saturating_sub(table.key_columns.len());
            let hidden_column_count = hidden_keys + other_cols;
            let height = node_height(visible.len(), hidden_column_count > 0);
            ErNode {
                name: table.name.clone(),
                schema_name: table.schema_name.clone(),
                columns: visible,
                hidden_column_count,
                column_count: table.column_count,
                x: 0.0,
                y: 0.0,
                width: NODE_WIDTH,
                height,
                layer: *layers.get(&k).unwrap_or(&0),
            }
        })
        .collect();

    let mut sorted_indices: Vec<usize> = (0..nodes.len()).collect();
    sorted_indices.sort_by(|&a, &b| {
        nodes[a].layer.cmp(&nodes[b].layer).then_with(|| {
            order
                .get(&norm(&nodes[a].name))
                .unwrap_or(&0)
                .cmp(order.get(&norm(&nodes[b].name)).unwrap_or(&0))
        })
    });

    let mut col_tops: HashMap<usize, f32> = HashMap::new();
    for idx in sorted_indices {
        let layer = nodes[idx].layer;
        let top = *col_tops.get(&layer).unwrap_or(&CANVAS_PADDING);
        nodes[idx].x = CANVAS_PADDING + (layer as f32) * (NODE_WIDTH + LAYER_GAP);
        nodes[idx].y = top;
        col_tops.insert(layer, top + nodes[idx].height + NODE_GAP);
    }

    let by_name: HashMap<String, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (norm(&n.name), i))
        .collect();

    let mut connected: HashSet<String> = HashSet::new();
    let edges: Vec<ErEdge> = merged
        .into_iter()
        .map(|rel| {
            let fi = by_name.get(&norm(&rel.from)).copied();
            let ti = by_name.get(&norm(&rel.to)).copied();
            let (Some(fi), Some(ti)) = (fi, ti) else {
                return ErEdge {
                    id: rel.id,
                    from: rel.from,
                    to: rel.to,
                    columns: rel.columns,
                    points: Vec::new(),
                    self_reference: false,
                };
            };
            connected.insert(norm(&rel.from));
            connected.insert(norm(&rel.to));
            let from = &nodes[fi];
            let to = &nodes[ti];
            if fi == ti {
                let y = from.y + from.height / 2.0;
                let right = from.x + from.width;
                return ErEdge {
                    id: rel.id,
                    from: rel.from,
                    to: rel.to,
                    columns: rel.columns,
                    self_reference: true,
                    points: vec![
                        Point {
                            x: right,
                            y: y - 8.0,
                        },
                        Point {
                            x: right + NODE_GAP,
                            y: y - 8.0,
                        },
                        Point {
                            x: right + NODE_GAP,
                            y: y + 8.0,
                        },
                        Point {
                            x: right,
                            y: y + 8.0,
                        },
                    ],
                };
            }
            let from_right = from.x <= to.x;
            let start = Point {
                x: if from_right {
                    from.x + from.width
                } else {
                    from.x
                },
                y: from.y + from.height / 2.0,
            };
            let end = Point {
                x: if from_right { to.x } else { to.x + to.width },
                y: to.y + to.height / 2.0,
            };
            let channel_x = if from_right {
                to.x - LAYER_GAP / 2.0
            } else {
                to.x + to.width + LAYER_GAP / 2.0
            };
            ErEdge {
                id: rel.id,
                from: rel.from,
                to: rel.to,
                columns: rel.columns,
                self_reference: false,
                points: vec![
                    start,
                    Point {
                        x: channel_x,
                        y: start.y,
                    },
                    Point {
                        x: channel_x,
                        y: end.y,
                    },
                    end,
                ],
            }
        })
        .collect();

    let max_x = nodes.iter().map(|n| n.x + n.width).fold(0.0_f32, f32::max);
    let max_y = nodes.iter().map(|n| n.y + n.height).fold(0.0_f32, f32::max);

    ErModel {
        nodes,
        edges,
        width: max_x + CANVAS_PADDING * 2.0,
        height: max_y + CANVAS_PADDING * 2.0,
        connected_tables: connected.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tbl(name: &str) -> DiagramTable {
        DiagramTable {
            name: name.into(),
            schema_name: "public".into(),
            key_columns: vec![DiagramKeyColumn {
                name: "id".into(),
                type_name: Some("BIGINT".into()),
                primary_key: true,
                foreign_key: false,
            }],
            column_count: 5,
        }
    }

    #[test]
    fn layers_parent_left_child_right_and_handles_self_ref() {
        let diagram = SchemaDiagram {
            schema_name: Some("public".into()),
            tables: vec![tbl("orders"), tbl("users"), tbl("categories")],
            relations: vec![
                DiagramRelation {
                    constraint_name: Some("fk_orders_user".into()),
                    from_table: "orders".into(),
                    from_column: "user_id".into(),
                    to_table: "users".into(),
                    to_column: "id".into(),
                },
                DiagramRelation {
                    constraint_name: Some("fk_cat_parent".into()),
                    from_table: "categories".into(),
                    from_column: "parent_id".into(),
                    to_table: "categories".into(),
                    to_column: "id".into(),
                },
            ],
        };
        let model = build_er_model(&diagram);
        let users = model.nodes.iter().find(|n| n.name == "users").unwrap();
        let orders = model.nodes.iter().find(|n| n.name == "orders").unwrap();
        assert_eq!(users.layer, 0);
        assert_eq!(orders.layer, 1);
        assert!(users.x < orders.x);
        assert!(
            model
                .edges
                .iter()
                .any(|e| e.self_reference && e.from == "categories")
        );
    }
}
