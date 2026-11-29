use crate::RemoveQuery;

/// Final builder that lets you create
/// an actual query object.
pub struct RemoveIds(pub RemoveQuery);

impl RemoveIds {
    /// Returns the built `RemoveQuery` object.
    pub fn query(self) -> RemoveQuery {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryIds;

    mod remove_ids {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                let inner = RemoveQuery(QueryIds::Ids(vec![1.into()]));

                assert_eq!(RemoveIds(inner.clone()).query(), inner);
            }
        }
    }
}
