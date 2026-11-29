use crate::RemoveAliasesQuery;

/// Final builder that lets you create
/// an actual query object.
pub struct RemoveAliases(pub RemoveAliasesQuery);

impl RemoveAliases {
    /// Returns the built `RemoveAliasesQuery` object.
    pub fn query(self) -> RemoveAliasesQuery {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod remove_aliases {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_return_the_inner_query() {
                let inner = RemoveAliasesQuery(vec!["a".into()]);

                assert_eq!(RemoveAliases(inner.clone()).query(), inner);
            }
        }
    }
}
