use crate::GateError;
use agdb::DbElement;
use agdb::DbType;
use agdb::DbValue;
use agdb::QueryResult;
use serde::de::DeserializeOwned;
use std::collections::HashMap;

/// The values of a node read from the store, by key.
pub(crate) struct Node {
    element: DbElement,
    values: HashMap<String, DbValue>,
}

impl Node {
    /// The node as the stored record `T`.
    pub(crate) fn record<T: DbType<ValueType = T>>(&self) -> Result<T, GateError> {
        T::from_db_element(self.element.clone())
            .map_err(|error| GateError::Corrupt(format!("invalid record: {error}")))
    }

    pub(crate) fn value(&self, key: &str) -> Option<&DbValue> {
        self.values.get(key)
    }

    pub(crate) fn u64(&self, key: &str) -> Result<u64, GateError> {
        match self.values.get(key) {
            Some(DbValue::U64(value)) => Ok(*value),
            _ => Err(corrupt(key)),
        }
    }
}

/// The value stored as JSON text under `key`, e.g. the steps of a proposal.
pub(crate) fn json<T: DeserializeOwned>(key: &str, text: &str) -> Result<T, GateError> {
    serde_json::from_str(text).map_err(|_| corrupt(key))
}

/// The nodes of the first result of `results`.
pub(crate) fn nodes(results: Vec<QueryResult>) -> Vec<Node> {
    results
        .into_iter()
        .next()
        .map(|result| {
            result
                .elements
                .into_iter()
                .map(|element| Node {
                    values: element
                        .values
                        .iter()
                        .map(|kv| (key_name(kv.key.clone()), kv.value.clone()))
                        .collect(),
                    element,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn key_name(key: DbValue) -> String {
    match key {
        DbValue::String(name) => name,
        other => other.to_string(),
    }
}

fn corrupt(key: &str) -> GateError {
    GateError::Corrupt(format!("missing or invalid value '{key}'"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use agdb::DbElement;
    use agdb::DbId;
    use agdb::DbKeyValue;

    fn node(values: Vec<DbKeyValue>) -> Node {
        nodes(vec![QueryResult {
            result: 1,
            elements: vec![DbElement {
                id: DbId(1),
                from: DbId(0),
                to: DbId(0),
                values,
            }],
        }])
        .remove(0)
    }

    mod node {
        use super::*;

        mod value {
            use super::*;

            #[test]
            fn value_should_return_the_stored_value() {
                let node = node(vec![("a", 1_u64).into()]);

                assert_eq!(node.value("a"), Some(&DbValue::U64(1)));
                assert_eq!(node.value("b"), None);
            }
        }

        mod u64 {
            use super::*;

            #[test]
            fn u64_should_return_numbers_only() {
                let node = node(vec![("a", "x").into(), ("b", 1_u64).into()]);

                assert_eq!(node.u64("b"), Ok(1));
                assert!(matches!(node.u64("a"), Err(GateError::Corrupt(_))));
            }
        }

        mod record {
            use super::*;

            #[derive(Debug, PartialEq, DbType)]
            struct Stored {
                a: u64,
            }

            #[test]
            fn record_should_read_the_stored_record() {
                let stored = node(vec![("a", 1_u64).into()]).record::<Stored>();
                let wrong = node(vec![("a", "x").into()]).record::<Stored>();

                assert_eq!(stored, Ok(Stored { a: 1 }));
                assert!(matches!(wrong, Err(GateError::Corrupt(_))));
            }
        }
    }

    mod json {
        use super::*;

        #[test]
        fn json_should_parse_the_stored_text() {
            assert_eq!(json::<Vec<u64>>("a", "[1,2]"), Ok(vec![1, 2]));
            assert!(matches!(
                json::<Vec<u64>>("a", "{"),
                Err(GateError::Corrupt(_))
            ));
        }
    }

    mod nodes {
        use super::*;

        #[test]
        fn nodes_should_read_the_first_result_only() {
            assert!(nodes(vec![]).is_empty());

            let node = node(vec![DbKeyValue {
                key: DbValue::U64(5),
                value: DbValue::U64(6),
            }]);

            assert_eq!(node.u64("5"), Ok(6));
        }
    }
}
