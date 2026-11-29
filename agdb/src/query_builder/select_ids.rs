use crate::SelectValuesQuery;

/// Final builder that lets you create
/// an actual query object.
pub struct SelectIds(pub SelectValuesQuery);

impl SelectIds {
    /// Returns the built `SelectValuesQuery` object.
    pub fn query(self) -> SelectValuesQuery {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryIds;

    mod select_ids {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                let inner = SelectValuesQuery {
                    keys: vec![],
                    ids: QueryIds::Ids(vec![1.into()]),
                };

                assert_eq!(SelectIds(inner.clone()).query(), inner);
            }
        }
    }
}
