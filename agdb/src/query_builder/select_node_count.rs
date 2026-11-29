use crate::query::select_node_count::SelectNodeCountQuery;

/// Select node count builder.
pub struct SelectNodeCount {}

impl SelectNodeCount {
    /// Returns the `SelectNodeCountQuery` object.
    pub fn query(self) -> SelectNodeCountQuery {
        SelectNodeCountQuery {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query_builder::test_helpers::*;

    mod select_node_count {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_count_nodes_on_every_storage() {
                let query = SelectNodeCount {}.query();

                assert_eq!(query, SelectNodeCountQuery {});
                assert_eq!(exec_on_every_storage(&query).unwrap().result, 3);
            }
        }
    }
}
