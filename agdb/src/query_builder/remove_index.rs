use crate::DbValue;
use crate::RemoveIndexQuery;

/// Final step in the remove index query builder.
pub struct RemoveIndex(pub DbValue);

impl RemoveIndex {
    /// Returns the built `RemoveIndexQuery`.
    pub fn query(self) -> RemoveIndexQuery {
        RemoveIndexQuery(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod remove_index {
        use super::*;

        mod query {
            use super::*;

            #[test]
            fn query_should_wrap_the_key() {
                assert_eq!(
                    RemoveIndex("k".into()).query(),
                    RemoveIndexQuery("k".into())
                );
            }
        }
    }
}
