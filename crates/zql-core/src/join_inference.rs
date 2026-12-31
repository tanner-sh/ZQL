use crate::i18n::{CoreMsg, messages};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct JoinColumn {
    pub name: String,
    pub col_type: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct JoinTable {
    /// Alias if present, otherwise table name.
    pub qualifier: String,
    /// Unqualified table name.
    pub name: String,
    pub columns: Vec<JoinColumn>,
    pub primary_keys: Vec<String>,
}

/// A physical foreign-key column pair between two tables.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForeignKeyPair {
    pub left_table: String,
    pub left_column: String,
    pub right_table: String,
    pub right_column: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum JoinReason {
    ForeignKey,
    SameNameKey,
    IdSuffix,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct JoinSide {
    pub qualifier: String,
    pub column: String,
    pub table: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct JoinSuggestion {
    pub existing: JoinSide,
    pub joined: JoinSide,
    pub reason: JoinReason,
    pub score: f64,
    pub explanation: String,
}

const GENERIC_KEYS: &[&str] = &["id", "rowid", "uuid", "guid", "code", "name"];

/// 3-tier JOIN inference: Physical foreign key (100) > Same-name PK (90/70) >
/// `xxx_id` suffix (80/60), with proximity boost.
pub fn infer_join_conditions(
    joined: &JoinTable,
    existing: &[JoinTable],
    foreign_keys: &[ForeignKeyPair],
) -> Vec<JoinSuggestion> {
    let mut candidates = Vec::new();
    let denom = (existing.len() + 1) as f64;

    for (idx, other) in existing.iter().enumerate() {
        let proximity = ((idx + 1) as f64) / denom;
        let mut between = from_foreign_keys(joined, other, foreign_keys);
        between.extend(infer_between(other, joined, true));
        between.extend(infer_between(joined, other, false));
        for mut cand in between {
            cand.score += proximity;
            candidates.push(cand);
        }
    }

    candidates.sort_by(|a, b| b.score.total_cmp(&a.score));

    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .filter(|cand| {
            let cond_key = format!(
                "{}.{}={}.{}",
                cand.existing.qualifier,
                cand.existing.column.to_lowercase(),
                cand.joined.qualifier,
                cand.joined.column.to_lowercase()
            );
            seen.insert(cond_key)
        })
        .collect()
}

pub fn join_condition_text(suggestion: &JoinSuggestion, quote: impl Fn(&str) -> String) -> String {
    format!(
        "{}.{} = {}.{}",
        suggestion.existing.qualifier,
        quote(&suggestion.existing.column),
        suggestion.joined.qualifier,
        quote(&suggestion.joined.column)
    )
}

fn from_foreign_keys(
    joined: &JoinTable,
    other: &JoinTable,
    foreign_keys: &[ForeignKeyPair],
) -> Vec<JoinSuggestion> {
    let mut results = Vec::new();
    let explanation: String = CoreMsg::JoinForeignKeyRelation.text().into();

    for fk in foreign_keys {
        for (et, ec, jt, jc) in [
            (
                fk.left_table.as_str(),
                fk.left_column.as_str(),
                fk.right_table.as_str(),
                fk.right_column.as_str(),
            ),
            (
                fk.right_table.as_str(),
                fk.right_column.as_str(),
                fk.left_table.as_str(),
                fk.left_column.as_str(),
            ),
        ] {
            if et.to_lowercase() != other.name.to_lowercase()
                || jt.to_lowercase() != joined.name.to_lowercase()
            {
                continue;
            }
            let Some(em) = find_col(other, ec) else {
                continue;
            };
            let Some(jm) = find_col(joined, jc) else {
                continue;
            };
            results.push(JoinSuggestion {
                existing: JoinSide {
                    qualifier: other.qualifier.clone(),
                    column: em.name.clone(),
                    table: other.name.clone(),
                },
                joined: JoinSide {
                    qualifier: joined.qualifier.clone(),
                    column: jm.name.clone(),
                    table: joined.name.clone(),
                },
                reason: JoinReason::ForeignKey,
                score: 100.0,
                explanation: explanation.clone(),
            });
        }
    }

    results
}

fn infer_between(
    owner: &JoinTable,
    referrer: &JoinTable,
    existing_owns: bool,
) -> Vec<JoinSuggestion> {
    let mut results = Vec::new();
    let mut place =
        |owner_col: &str, ref_col: &str, reason: JoinReason, score: f64, explanation: String| {
            let owner_side = JoinSide {
                qualifier: owner.qualifier.clone(),
                column: owner_col.to_string(),
                table: owner.name.clone(),
            };
            let ref_side = JoinSide {
                qualifier: referrer.qualifier.clone(),
                column: ref_col.to_string(),
                table: referrer.name.clone(),
            };
            let (existing, joined) = if existing_owns {
                (owner_side, ref_side)
            } else {
                (ref_side, owner_side)
            };
            results.push(JoinSuggestion {
                existing,
                joined,
                reason,
                score,
                explanation,
            });
        };

    let owner_key = if owner.primary_keys.len() == 1 {
        Some(owner.primary_keys[0].as_str())
    } else {
        None
    };
    let ref_keys: HashSet<String> = referrer
        .primary_keys
        .iter()
        .map(|k| k.to_lowercase())
        .collect();

    // Rule 1: Same-name non-generic single-column PK
    if let Some(ok) = owner_key {
        let ok_lower = ok.to_lowercase();
        if !GENERIC_KEYS.contains(&ok_lower.as_str())
            && let Some(ref_col) = find_col(referrer, ok)
        {
            let owner_col = find_col(owner, ok);
            let both_keys = ref_keys.len() == 1 && ref_keys.contains(&ok_lower);
            if compatible_types(
                owner_col.and_then(|c| c.col_type.as_deref()),
                ref_col.col_type.as_deref(),
            ) {
                place(
                    owner_col.map(|c| c.name.as_str()).unwrap_or(ok),
                    &ref_col.name,
                    JoinReason::SameNameKey,
                    if both_keys { 70.0 } else { 90.0 },
                    messages::format_join_same_name_pk(&referrer.name, &ref_col.name, &owner.name),
                );
            }
        }
    }

    // Rule 2: `xxx_id` / `xxxId` -> `xxx` table PK
    let owner_id = owner_key.or_else(|| {
        if owner.primary_keys.is_empty() {
            find_col(owner, "id").map(|c| c.name.as_str())
        } else {
            None
        }
    });
    if let Some(oid) = owner_id {
        let owner_col = find_col(owner, oid);
        for col in &referrer.columns {
            if ref_keys.len() == 1 && ref_keys.contains(&col.name.to_lowercase()) {
                continue;
            }
            let Some(stem) = id_suffix_stem(&col.name) else {
                continue;
            };
            if !table_name_matches_stem(&owner.name, &stem) {
                continue;
            }
            if oid.to_lowercase() == col.name.to_lowercase() {
                continue;
            }
            if !compatible_types(
                owner_col.and_then(|c| c.col_type.as_deref()),
                col.col_type.as_deref(),
            ) {
                continue;
            }
            place(
                owner_col.map(|c| c.name.as_str()).unwrap_or(oid),
                &col.name,
                JoinReason::IdSuffix,
                if owner_key.is_some() { 80.0 } else { 60.0 },
                messages::format_join_id_suffix(&referrer.name, &col.name, &owner.name, &stem),
            );
        }
    }

    results
}

/// `customer_id` / `customerId` / `CUSTOMER_ID` -> `Some("customer")`.
pub fn id_suffix_stem(column_name: &str) -> Option<String> {
    let lower = column_name.to_ascii_lowercase();
    if let Some(prefix) = lower.strip_suffix("_id")
        && !prefix.is_empty()
    {
        return Some(prefix.to_string());
    }
    if column_name.ends_with("Id") && column_name.len() > 2 {
        let prefix = &column_name[..column_name.len() - 2];
        let mut chars = prefix.chars();
        if chars.next().is_some_and(|c| c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_alphanumeric())
        {
            let mut snake = String::new();
            let mut prev_lower_or_digit = false;
            for ch in prefix.chars() {
                if ch.is_ascii_uppercase() && prev_lower_or_digit {
                    snake.push('_');
                }
                snake.push(ch.to_ascii_lowercase());
                prev_lower_or_digit = ch.is_ascii_lowercase() || ch.is_ascii_digit();
            }
            return Some(snake);
        }
    }
    None
}

pub fn table_name_matches_stem(table_name: &str, stem: &str) -> bool {
    let name = table_name.to_lowercase();
    let mut forms = vec![stem.to_string(), format!("{stem}s"), format!("{stem}es")];
    if let Some(base) = stem.strip_suffix('y') {
        forms.push(format!("{base}ies"));
    }
    forms
        .iter()
        .any(|f| name == *f || name.ends_with(&format!("_{f}")))
}

#[derive(PartialEq, Eq)]
enum TypeFamily {
    Number,
    Text,
    Unknown,
}

fn type_family(ty: Option<&str>) -> TypeFamily {
    let Some(v) = ty else {
        return TypeFamily::Unknown;
    };
    let lower = v.to_ascii_lowercase();
    if [
        "int", "number", "numeric", "decimal", "serial", "float", "double", "real", "money",
    ]
    .iter()
    .any(|k| lower.contains(k))
    {
        TypeFamily::Number
    } else if ["char", "text", "string", "clob", "uuid", "guid"]
        .iter()
        .any(|k| lower.contains(k))
    {
        TypeFamily::Text
    } else {
        TypeFamily::Unknown
    }
}

fn compatible_types(left: Option<&str>, right: Option<&str>) -> bool {
    let a = type_family(left);
    let b = type_family(right);
    a == TypeFamily::Unknown || b == TypeFamily::Unknown || a == b
}

fn find_col<'a>(table: &'a JoinTable, name: &str) -> Option<&'a JoinColumn> {
    let target = name.to_lowercase();
    table
        .columns
        .iter()
        .find(|c| c.name.to_lowercase() == target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jcol(name: &str, ty: &str) -> JoinColumn {
        JoinColumn {
            name: name.into(),
            col_type: Some(ty.into()),
        }
    }

    #[test]
    fn three_tier_priority_and_type_compatibility() {
        let users = JoinTable {
            qualifier: "u".into(),
            name: "t_users".into(),
            columns: vec![jcol("id", "BIGINT"), jcol("pk_org", "VARCHAR(20)")],
            primary_keys: vec!["id".into()],
        };
        let orders = JoinTable {
            qualifier: "o".into(),
            name: "orders".into(),
            columns: vec![
                jcol("id", "BIGINT"),
                jcol("user_id", "BIGINT"),
                jcol("pk_org", "VARCHAR(20)"),
            ],
            primary_keys: vec!["id".into()],
        };

        // Without foreign keys: id-suffix infers u.id = o.user_id, does NOT infer generic u.id = o.id
        let inferred = infer_join_conditions(&orders, std::slice::from_ref(&users), &[]);
        assert_eq!(inferred.len(), 1);
        assert_eq!(inferred[0].reason, JoinReason::IdSuffix);
        assert_eq!(
            join_condition_text(&inferred[0], |s| s.to_string()),
            "u.id = o.user_id"
        );

        // Physical foreign key beats naming heuristics
        let fks = vec![ForeignKeyPair {
            left_table: "orders".into(),
            left_column: "pk_org".into(),
            right_table: "t_users".into(),
            right_column: "pk_org".into(),
        }];
        let ranked = infer_join_conditions(&orders, std::slice::from_ref(&users), &fks);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].reason, JoinReason::ForeignKey);
        assert_eq!(
            join_condition_text(&ranked[0], |s| s.to_string()),
            "u.pk_org = o.pk_org"
        );
        assert_eq!(ranked[1].reason, JoinReason::IdSuffix);

        // Type mismatch prevents false naming inference
        let bad_orders = JoinTable {
            columns: vec![jcol("id", "BIGINT"), jcol("user_id", "VARCHAR(32)")],
            ..orders
        };
        let mismatch = infer_join_conditions(&bad_orders, &[users], &[]);
        assert!(mismatch.is_empty());
    }

    #[test]
    fn same_name_pk_and_camelcase_stem() {
        assert_eq!(
            id_suffix_stem("customerOrderId").as_deref(),
            Some("customer_order")
        );
        assert_eq!(id_suffix_stem("USERID"), None);
        assert!(table_name_matches_stem("sys_categories", "category"));

        let org = JoinTable {
            qualifier: "o".into(),
            name: "bd_org".into(),
            columns: vec![jcol("pk_org", "CHAR(20)"), jcol("name", "VARCHAR(50)")],
            primary_keys: vec!["pk_org".into()],
        };
        let dept = JoinTable {
            qualifier: "d".into(),
            name: "bd_dept".into(),
            columns: vec![jcol("pk_dept", "CHAR(20)"), jcol("pk_org", "CHAR(20)")],
            primary_keys: vec!["pk_dept".into()],
        };
        let res = infer_join_conditions(&dept, &[org], &[]);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].reason, JoinReason::SameNameKey);
        assert_eq!(res[0].existing.column, "pk_org");
        assert_eq!(res[0].joined.column, "pk_org");
    }
}
