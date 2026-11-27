//! Change rows from the local `change_log` table, and batch helpers.

use std::collections::HashMap;

/// The operation of one change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Upsert,
    Delete,
}

/// One row of `change_log`.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub seq: i64,
    pub entity: String,
    pub row_id: String,
    pub op: Op,
    /// The full row as JSON for an upsert. An empty object for a delete.
    pub payload: serde_json::Value,
    pub at: String,
}

/// Returns true when `entity` is safe to use in a table name.
/// The rule is `^[a-z0-9_]+$`, with a maximum of 50 characters.
pub fn is_valid_entity(entity: &str) -> bool {
    !entity.is_empty()
        && entity.len() <= 50
        && entity
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Returns the remote table name for an entity.
pub fn table_name(entity: &str) -> Option<String> {
    if is_valid_entity(entity) {
        Some(format!("rasidu_{entity}"))
    } else {
        None
    }
}

/// Keeps only the last change for each (entity, row_id) pair.
/// The result is in ascending `seq` order.
pub fn coalesce(changes: &[Change]) -> Vec<Change> {
    let mut last: HashMap<(&str, &str), usize> = HashMap::new();
    for (i, c) in changes.iter().enumerate() {
        let key = (c.entity.as_str(), c.row_id.as_str());
        match last.get(&key) {
            Some(&j) if changes[j].seq > c.seq => {}
            _ => {
                last.insert(key, i);
            }
        }
    }
    let mut out: Vec<Change> = last.into_values().map(|i| changes[i].clone()).collect();
    out.sort_by_key(|c| c.seq);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ch(seq: i64, e: &str, id: &str, op: Op) -> Change {
        Change {
            seq,
            entity: e.into(),
            row_id: id.into(),
            op,
            payload: json!({"seq": seq}),
            at: "t".into(),
        }
    }

    #[test]
    fn coalesce_keeps_last_change_per_row() {
        let input = vec![
            ch(1, "product", "a", Op::Upsert),
            ch(2, "product", "b", Op::Upsert),
            ch(3, "product", "a", Op::Upsert),
            ch(4, "customer", "a", Op::Upsert),
            ch(5, "product", "b", Op::Delete),
        ];
        let out = coalesce(&input);
        let seqs: Vec<i64> = out.iter().map(|c| c.seq).collect();
        assert_eq!(seqs, vec![3, 4, 5]);
        assert_eq!(out[2].op, Op::Delete);
    }

    #[test]
    fn coalesce_empty_and_single() {
        assert!(coalesce(&[]).is_empty());
        assert_eq!(coalesce(&[ch(9, "x", "1", Op::Upsert)]).len(), 1);
    }

    #[test]
    fn coalesce_delete_then_upsert_keeps_upsert() {
        let out = coalesce(&[ch(1, "x", "1", Op::Delete), ch(2, "x", "1", Op::Upsert)]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].op, Op::Upsert);
    }

    #[test]
    fn entity_validation() {
        assert!(is_valid_entity("sale_line"));
        assert!(is_valid_entity("t2"));
        assert!(!is_valid_entity(""));
        assert!(!is_valid_entity("Sale"));
        assert!(!is_valid_entity("a-b"));
        assert!(!is_valid_entity("a;drop table x"));
        assert!(!is_valid_entity("a b"));
        assert!(!is_valid_entity("\"x\""));
        assert!(!is_valid_entity(&"a".repeat(51)));
        assert_eq!(table_name("sale").as_deref(), Some("rasidu_sale"));
        assert_eq!(table_name("x`y"), None);
    }
}
