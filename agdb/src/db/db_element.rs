use crate::DbId;
use crate::DbKeyValue;

/// Database element used in [`QueryResult`]
/// that represents a node or an edge.
#[derive(Debug, PartialEq, Eq, Clone, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
pub struct DbElement {
    /// Element id.
    pub id: DbId,

    /// If edge: origin node id. If node: first outgoing edge id. Id == 0 if no outgoing edge.
    pub from: DbId,

    /// If edge: destination node id. If node: first incoming edge id. Id == 0 if no incoming edge.
    pub to: DbId,

    /// List of key-value pairs associated with the element.
    pub values: Vec<DbKeyValue>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    fn element(id: i64, from: i64, to: i64, values: Vec<DbKeyValue>) -> DbElement {
        DbElement {
            id: DbId(id),
            from: DbId(from),
            to: DbId(to),
            values,
        }
    }

    mod db_element {
        use super::*;

        #[test]
        fn db_element_debug_should_show_all_fields() {
            let text = format!("{:?}", element(1, 2, 3, vec![DbKeyValue::from(("k", 1))]));

            assert!(
                text.starts_with("DbElement { id: DbId(1), from: DbId(2), to: DbId(3), values: [")
            );
            assert!(text.contains("key: String(\"k\")"));
        }

        #[test]
        fn db_element_eq_should_compare_every_field() {
            let base = element(1, 2, 3, vec![]);

            assert_eq!(base, element(1, 2, 3, vec![]));
            assert_ne!(base, element(9, 2, 3, vec![]));
            assert_ne!(base, element(1, 9, 3, vec![]));
            assert_ne!(base, element(1, 2, 9, vec![]));
            assert_ne!(base, element(1, 2, 3, vec![DbKeyValue::from("k")]));
        }

        #[test]
        #[allow(clippy::redundant_clone)]
        fn db_element_clone_should_copy_values() {
            let original = element(-1, 1, 2, vec![DbKeyValue::from(("k", "v"))]);

            assert_eq!(original.clone(), original);
        }

        #[test]
        fn db_element_ord_should_compare_fields_in_declaration_order() {
            assert_eq!(
                element(0, 0, 0, vec![]).cmp(&element(0, 0, 0, vec![])),
                Ordering::Equal
            );
            assert!(element(0, 0, 0, vec![]) < element(1, 0, 0, vec![]));
            assert!(element(9, 0, 0, vec![]) > element(1, 9, 9, vec![]));
            assert!(element(1, 0, 9, vec![]) < element(1, 1, 0, vec![]));
            assert!(element(1, 1, 0, vec![]) < element(1, 1, 1, vec![]));
            assert!(element(1, 1, 1, vec![]) < element(1, 1, 1, vec![DbKeyValue::from("k")]));
        }

        #[test]
        fn db_element_partial_ord_should_sort_by_id_first() {
            let mut elements = [
                element(3, 0, 0, vec![]),
                element(-1, 0, 0, vec![]),
                element(2, 0, 0, vec![]),
            ];

            elements.sort();

            let ids: Vec<i64> = elements.iter().map(|e| e.id.0).collect();
            assert_eq!(ids, vec![-1, 2, 3]);
            assert_eq!(
                element(1, 0, 0, vec![]).partial_cmp(&element(2, 0, 0, vec![])),
                Some(Ordering::Less)
            );
        }

        #[test]
        fn db_element_serialize_should_round_trip_and_fail_on_truncated_bytes() {
            use crate::AgdbSerialize;

            let original = element(-3, 1, 2, vec![("a", 1).into(), DbKeyValue::from("label")]);
            let bytes = AgdbSerialize::serialize(&original);

            assert_eq!(
                bytes.len() as u64,
                AgdbSerialize::serialized_size(&original)
            );
            assert_eq!(
                <DbElement as AgdbSerialize>::deserialize(&bytes).unwrap(),
                original
            );

            for len in 0..bytes.len() {
                assert!(
                    <DbElement as AgdbSerialize>::deserialize(&bytes[..len]).is_err(),
                    "len {len}"
                );
            }
        }
    }
}
