use agdb::DbError;
use agdb::DbImpl;
use agdb::Query;
use agdb::QueryMut;
use agdb::QueryResult;
use agdb::StorageData;
use agdb::Transaction;
use agdb::TransactionMut;

pub(super) trait ReadQuery {
    fn query(&self, query: impl Query) -> Result<QueryResult, DbError>;
}

pub(super) trait WriteQuery {
    fn query_mut(&mut self, query: impl QueryMut) -> Result<QueryResult, DbError>;
}

impl<S: StorageData> ReadQuery for DbImpl<S> {
    fn query(&self, query: impl Query) -> Result<QueryResult, DbError> {
        run(|| self.exec(query))
    }
}

impl<S: StorageData> ReadQuery for Transaction<'_, S> {
    fn query(&self, query: impl Query) -> Result<QueryResult, DbError> {
        run(|| self.exec(query))
    }
}

impl<S: StorageData> ReadQuery for TransactionMut<'_, S> {
    fn query(&self, query: impl Query) -> Result<QueryResult, DbError> {
        run(|| self.exec(query))
    }
}

impl<S: StorageData> WriteQuery for TransactionMut<'_, S> {
    fn query_mut(&mut self, query: impl QueryMut) -> Result<QueryResult, DbError> {
        run(|| self.exec_mut(query))
    }
}

#[inline]
fn run(query: impl FnOnce() -> Result<QueryResult, DbError>) -> Result<QueryResult, DbError> {
    #[cfg(test)]
    if let Some(error) = fault::next_error() {
        return Err(error);
    }

    query()
}

#[cfg(test)]
pub(super) mod fault {
    use agdb::DbError;
    use std::cell::Cell;

    tokio::task_local! {
        static QUERIES_BEFORE_FAILURE: Cell<Option<usize>>;
    }

    pub(in crate::server_db) const MESSAGE: &str = "injected catalog query failure";

    pub(in crate::server_db) async fn fail_after<T>(
        queries: usize,
        operation: impl Future<Output = T>,
    ) -> (T, bool) {
        QUERIES_BEFORE_FAILURE
            .scope(Cell::new(Some(queries)), async {
                let result = operation.await;
                let failed = QUERIES_BEFORE_FAILURE.with(|remaining| remaining.get().is_none());
                (result, failed)
            })
            .await
    }

    pub(super) fn next_error() -> Option<DbError> {
        let failed = QUERIES_BEFORE_FAILURE
            .try_with(|remaining| {
                let queries = remaining.get()?;
                let next = queries.checked_sub(1);
                remaining.set(next);
                next.is_none().then_some(())
            })
            .ok()
            .flatten();
        failed.map(|()| std::io::Error::other(MESSAGE).into())
    }
}

#[cfg(test)]
mod tests {
    mod run {
        use super::super::*;

        #[tokio::test]
        async fn run_should_fail_only_the_selected_call_in_its_task() {
            let query = || Ok(QueryResult::default());
            let ((), injected) = fault::fail_after(1, async {
                assert!(run(query).is_ok());
                assert!(
                    tokio::spawn(async move { run(query) })
                        .await
                        .unwrap()
                        .is_ok()
                );
                assert_eq!(run(query).unwrap_err().description, fault::MESSAGE);
                assert!(run(query).is_ok());
            })
            .await;
            assert!(injected);
            assert!(run(query).is_ok());
        }
    }
}
