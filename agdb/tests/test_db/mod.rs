#[path = "../../src/test_utilities/test_file.rs"]
pub mod test_file;

use agdb::DbElement;
use agdb::DbError;
use agdb::DbImpl;
use agdb::FileStorageMemoryMapped;
use agdb::Query;
use agdb::QueryMut;
use agdb::QueryResult;
use agdb::StorageData;
use agdb::TransactionMut;

pub use test_file::TestFile;

/// Runs the body once per storage backend (`DbMemory`, `Db` and `DbFile`)
/// with `$db` bound to a fresh `TestDb` of that backend.
#[allow(unused_macros)]
macro_rules! each_db {
    (|$db:ident| $body:block) => {{
        eprintln!("backend: DbMemory");
        {
            let $db = test_db::TestDb::<agdb::MemoryStorage>::on_backend();
            $body
        }
        eprintln!("backend: Db");
        {
            let $db = test_db::TestDb::<agdb::FileStorageMemoryMapped>::on_backend();
            $body
        }
        eprintln!("backend: DbFile");
        {
            let $db = test_db::TestDb::<agdb::FileStorage>::on_backend();
            $body
        }
    }};
}

/// Same as `each_db!` but only for the backends that persist (`Db` and `DbFile`)
/// so the body may call `TestDb::reopen()`.
#[allow(unused_macros)]
macro_rules! each_persistent_db {
    (|$db:ident| $body:block) => {{
        eprintln!("backend: Db");
        {
            let $db = test_db::TestDb::<agdb::FileStorageMemoryMapped>::on_backend();
            $body
        }
        eprintln!("backend: DbFile");
        {
            let $db = test_db::TestDb::<agdb::FileStorage>::on_backend();
            $body
        }
    }};
}

pub struct TestDb<S: StorageData = FileStorageMemoryMapped> {
    // WHY: declared first so the database is closed before its files are removed (Windows).
    pub db: DbImpl<S>,
    test_file: TestFile,
}

#[allow(dead_code)]
impl TestDb {
    #[track_caller]
    pub fn new() -> Self {
        Self::on_backend()
    }
}

#[allow(dead_code)]
impl<S: StorageData> TestDb<S> {
    #[track_caller]
    pub fn on_backend() -> Self {
        let test_file = TestFile::new();
        let db = DbImpl::<S>::new(test_file.file_name()).unwrap();

        Self { db, test_file }
    }

    pub fn file_name(&self) -> &String {
        self.test_file.file_name()
    }

    #[track_caller]
    pub fn reopen(self) -> Self {
        let Self { db, test_file } = self;
        drop(db);
        let db = DbImpl::<S>::new(test_file.file_name()).unwrap();

        Self { db, test_file }
    }

    #[track_caller]
    pub fn all_aliases(&self) -> Vec<(i64, String)> {
        let mut aliases: Vec<(i64, String)> = self
            .db
            .exec(agdb::QueryBuilder::select().aliases().query())
            .unwrap()
            .elements
            .into_iter()
            .map(|e| (e.id.0, e.values[0].value.string().unwrap().clone()))
            .collect();
        aliases.sort();
        aliases
    }

    #[track_caller]
    pub fn count_elements(&self) -> u64 {
        self.db
            .exec(agdb::QueryBuilder::search().elements().query())
            .unwrap()
            .result
    }

    #[track_caller]
    pub fn exec_mut_db_error<T: QueryMut>(&self, query: T) -> DbError {
        self.db.exec_mut(query).unwrap_err()
    }

    #[track_caller]
    pub fn exec_db_error<T: Query>(&self, query: T) -> DbError {
        self.db.exec(query).unwrap_err()
    }

    #[track_caller]
    pub fn exec<T: Query>(&self, query: T, result: u64) {
        assert_eq!(self.db.exec(query).unwrap().result, result);
    }

    #[track_caller]
    pub fn exec_ids<T: Query>(&self, query: T, ids: &[i64]) {
        assert_eq!(
            self.db
                .exec(query)
                .unwrap()
                .elements
                .into_iter()
                .map(|e| e.id.0)
                .collect::<Vec<i64>>(),
            ids
        );
    }

    #[track_caller]
    pub fn exec_elements<T: Query>(&self, query: T, elements: &[DbElement]) {
        let res = self.db.exec(query).unwrap();
        assert_eq!(res.result, elements.len() as u64);
        assert_eq!(res.elements, elements);
    }

    #[track_caller]
    pub fn exec_count_elements<T: Query>(&self, query: T, count: u64, elements: &[DbElement]) {
        let res = self.db.exec(query).unwrap();
        assert_eq!(res.result, count);
        assert_eq!(res.elements, elements);
    }

    #[track_caller]
    pub fn exec_result<T: Query>(&self, query: T) -> QueryResult {
        self.db.exec(query).unwrap()
    }

    #[track_caller]
    pub fn exec_error<T: Query>(&self, query: T, error: &str) {
        assert_eq!(self.db.exec(query).unwrap_err().description, error);
    }

    #[track_caller]
    pub fn exec_mut<T: QueryMut>(&self, query: T, result: u64) {
        assert_eq!(self.db.exec_mut(query).unwrap().result, result);
    }

    #[track_caller]
    pub fn exec_mut_result<T: QueryMut>(&self, query: T) -> QueryResult {
        self.db.exec_mut(query).unwrap()
    }

    #[track_caller]
    pub fn exec_mut_ids<T: QueryMut>(&self, query: T, ids: &[i64]) {
        assert_eq!(
            self.db
                .exec_mut(query)
                .unwrap()
                .elements
                .into_iter()
                .map(|e| e.id.0)
                .collect::<Vec<i64>>(),
            ids
        );
    }

    #[track_caller]
    pub fn exec_mut_error<T: QueryMut>(&self, query: T, error: &str) {
        assert_eq!(self.db.exec_mut(query).unwrap_err().description, error);
    }

    #[track_caller]
    pub fn transaction_mut<T, E: From<DbError> + std::fmt::Debug>(
        &self,
        f: impl FnOnce(&mut TransactionMut<S>) -> Result<T, E>,
    ) {
        self.db.transaction_mut(f).unwrap();
    }

    #[track_caller]
    pub fn transaction_mut_error<
        T: std::fmt::Debug,
        E: From<DbError> + std::fmt::Debug + PartialEq,
    >(
        &self,
        f: impl FnOnce(&mut TransactionMut<S>) -> Result<T, E>,
        error: E,
    ) {
        assert_eq!(self.db.transaction_mut(f).unwrap_err(), error);
    }
}
