use crate::SelectIndexesQuery;

/// Select indexes builder.
pub struct SelectIndexes {}

impl SelectIndexes {
    /// Returns the built `SelectIndexesQuery`.
    pub fn query(&self) -> SelectIndexesQuery {
        SelectIndexesQuery {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query_builder::test_helpers::*;

    mod select_indexes {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_build_select_indexes_query() {
                assert_eq!(SelectIndexes {}.query(), SelectIndexesQuery {});
            }

            #[test]
            fn query_should_select_no_indexes_on_every_storage() {
                let outcome = exec_on_every_storage(&SelectIndexes {}.query()).unwrap();

                assert_eq!(outcome.result, 0);
            }
        }
    }
}
