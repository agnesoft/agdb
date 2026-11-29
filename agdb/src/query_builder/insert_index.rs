use crate::DbValue;
use crate::InsertIndexQuery;

/// Final step in the insert index query builder.
pub struct InsertIndex(pub DbValue);

impl InsertIndex {
    /// Returns the built `InsertIndexQuery`.
    pub fn query(self) -> InsertIndexQuery {
        InsertIndexQuery(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryBuilder;
    use crate::query_builder::test_helpers::*;

    mod insert_index {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_wrap_the_key() {
                assert_eq!(
                    InsertIndex("k".into()).query(),
                    InsertIndexQuery("k".into())
                );
            }

            #[test]
            fn query_should_index_existing_values_on_every_storage() {
                let query = QueryBuilder::insert().index("k").query();

                let (outcome, after) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 2);
                assert_eq!(after[2].clone().unwrap().result, 1);
            }
        }
    }
}
