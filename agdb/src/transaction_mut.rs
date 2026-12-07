use crate::Amend;
use crate::DbElement;
use crate::DbError;
use crate::DbErrorType;
use crate::DbId;
use crate::DbKeyValue;
use crate::DbValue;
use crate::QueryResult;
use crate::StorageData;
use crate::SyncMode;
use crate::Transaction;
use crate::collections::key_values::KeyValues;
use crate::collections::keys::ALIAS;
use crate::query::Query;
use crate::query::QueryMut;
use crate::query::query_id::QueryId;
use crate::storage::root::RootMut;
use crate::transaction::ReadView;
use std::borrow::Cow;
use std::collections::HashMap;

const LINEAR_DEDUP_LIMIT: usize = 16;

/// The `TransactionMut` is a write transaction over the database. It
/// allows running queries via [`exec()`](#method.exec) and
/// [`exec_mut()`](#method.exec_mut). Once a mutable query fails the
/// transaction can no longer run queries nor be committed.
pub struct TransactionMut<'a, Store: StorageData> {
    root: RootMut<'a, Store>,
    failed: Option<DbError>,
}

impl<'a, Store: StorageData> TransactionMut<'a, Store> {
    /// Executes immutable queries:
    ///
    /// - Select elements
    /// - Select values
    /// - Select keys
    /// - Select key count
    /// - Select edge count
    /// - Select aliases
    /// - Select all aliases
    /// - Select indexes
    /// - Select node count
    /// - Search
    pub fn exec<T: Query>(&self, query: T) -> Result<QueryResult, DbError> {
        if let Some(error) = &self.failed {
            return Err(error.clone());
        }

        self.read().exec(query)
    }

    /// Executes mutable queries:
    ///
    /// - Insert nodes
    /// - Insert edges
    /// - Insert aliases
    /// - Insert values
    /// - Insert index
    /// - Remove elements
    /// - Remove aliases
    /// - Remove values
    /// - Remove index
    pub fn exec_mut<T: QueryMut>(&mut self, query: T) -> Result<QueryResult, DbError> {
        if let Some(error) = &self.failed {
            return Err(error.clone());
        }

        let result = query.process(self);

        if let Err(error) = &result {
            self.failed = Some(error.clone());
        }

        result
    }

    /// Returns the stamp of the database as set so far in the
    /// transaction, `0` if it was never set. See
    /// [`set_stamp()`](#method.set_stamp).
    pub fn stamp(&self) -> u64 {
        self.root.meta.stamp
    }

    /// Sets the stamp of the database, a number stored with the
    /// transaction and committed with it atomically: it persists only if
    /// the transaction commits. It is not visible to queries and is
    /// carried by backups, copies and storage optimization. Use it to
    /// record what the data reflects, e.g. the index of the last
    /// replicated log entry applied to the database, together with the
    /// change itself.
    ///
    /// ```
    /// use agdb::{DbError, DbMemory, QueryBuilder};
    ///
    /// let db = DbMemory::new("stamp").unwrap();
    /// db.transaction_mut(|t| {
    ///     t.exec_mut(QueryBuilder::insert().nodes().count(1).query())?;
    ///     t.set_stamp(42);
    ///     Ok::<(), DbError>(())
    /// })
    /// .unwrap();
    ///
    /// assert_eq!(db.transaction(|t| t.stamp()).unwrap(), 42);
    /// ```
    pub fn set_stamp(&mut self, stamp: u64) {
        self.root.meta.stamp = stamp;
    }

    pub(crate) fn new(root: RootMut<'a, Store>) -> Self {
        Self { root, failed: None }
    }

    pub(crate) fn written(&self) -> Option<(u64, SyncMode)> {
        self.failed.is_none().then(|| self.root.view.written())
    }

    /// Commits the transaction unless one of its queries failed: their
    /// writes may be partial so the transaction is dropped instead.
    pub(crate) fn commit(self) -> Result<(), DbError> {
        match self.failed {
            Some(error) => self.root.rollback().and(Err(error)),
            None => self.root.commit(),
        }
    }

    /// Discards the transaction, see [`RootMut::rollback`].
    pub(crate) fn rollback(self) -> Result<(), DbError> {
        self.root.rollback()
    }

    /// The database as written by the transaction so far.
    pub(crate) fn read(&self) -> Transaction<'_, Store> {
        Transaction::new(
            ReadView::Writing(&self.root.view),
            Cow::Borrowed(self.root.meta),
        )
    }

    pub(crate) fn db_id(&self, query_id: &QueryId) -> Result<DbId, DbError> {
        self.read().db_id(query_id)
    }

    pub(crate) fn element(&self, id: DbId, values: Vec<DbKeyValue>) -> Result<DbElement, DbError> {
        self.read().element(id, values)
    }

    /// Sets the `alias` of the node `id` replacing its current alias
    /// and taking the alias from the node that had it.
    pub(crate) fn insert_alias(&mut self, id: DbId, alias: &String) -> Result<(), DbError> {
        if alias.is_empty() {
            return Err(DbError::query(
                DbErrorType::NotAllowed,
                "Empty alias is not allowed",
            ));
        }

        if id.0 < 0 {
            return Err(DbError::query(
                DbErrorType::NotAllowed,
                format!("Edges cannot have aliases: '{alias}' on '{}'", id.0),
            ));
        }

        let value = DbValue::from(alias.as_str());
        let root = &mut self.root;
        let key_values = KeyValues(&root.meta.graph);
        let old = key_values.value(&root.view, id, ALIAS)?;

        if old.as_ref() == Some(&value) {
            return Ok(());
        }

        if let Some(old) = old {
            root.meta
                .indexes
                .remove(&mut root.view, &mut root.meta.alloc, ALIAS, &old, id)?;
        }

        if let Some(owner) = root.meta.indexes.alias_id(&root.view, alias)? {
            root.meta
                .indexes
                .remove(&mut root.view, &mut root.meta.alloc, ALIAS, &value, owner)?;
            key_values.remove(
                &mut root.view,
                &mut root.meta.alloc,
                &mut root.meta.keys,
                owner,
                ALIAS,
            )?;
        }

        key_values.set(
            &mut root.view,
            &mut root.meta.alloc,
            &mut root.meta.keys,
            id,
            ALIAS,
            &value,
        )?;
        root.meta
            .indexes
            .insert(&mut root.view, &mut root.meta.alloc, ALIAS, &value, id)
    }

    pub(crate) fn insert_edge(&mut self, from: DbId, to: DbId) -> Result<DbId, DbError> {
        let root = &mut self.root;
        root.meta
            .graph
            .insert_edge(&mut root.view, &mut root.meta.alloc, from, to)
    }

    /// Creates the index of the `key` and indexes the values of the key
    /// of all elements.
    pub(crate) fn insert_index(&mut self, key: &DbValue) -> Result<u64, DbError> {
        let root = &mut self.root;

        if root.meta.indexes.index(key).is_some() {
            return Err(DbError::db(
                DbErrorType::NotAllowed,
                format!("Index '{key}' already exists"),
            ));
        }

        root.meta.indexes.insert_index(
            &mut root.view,
            &mut root.meta.alloc,
            &mut root.meta.keys,
            key,
        )?;
        let last = root.meta.indexes.list().len() - 1;
        let key_id = root.meta.indexes.list()[last].key_id;
        let key_values = KeyValues(&root.meta.graph);

        const BATCH: usize = 4096;
        let mut slot = 1_u64;
        let mut in_edges = false;

        loop {
            let batch: Vec<DbId> = {
                let mut iter = root.meta.graph.elements_from(&root.view, slot, in_edges);
                let ids: Vec<DbId> = iter.by_ref().take(BATCH).collect::<Result<Vec<_>, _>>()?;
                in_edges = iter.edges;
                slot = iter.slot;
                ids
            };

            if batch.is_empty() {
                break;
            }

            for id in batch {
                if let Some(value) = key_values.value(&root.view, id, key_id)? {
                    root.meta.indexes.insert(
                        &mut root.view,
                        &mut root.meta.alloc,
                        key_id,
                        &value,
                        id,
                    )?;
                }
            }
        }

        Ok(root.meta.indexes.list()[last].count)
    }

    pub(crate) fn insert_node(&mut self) -> Result<DbId, DbError> {
        let root = &mut self.root;
        root.meta
            .graph
            .insert_node(&mut root.view, &mut root.meta.alloc)
    }

    pub(crate) fn insert_key_values(
        &mut self,
        id: DbId,
        key_values: &[DbKeyValue],
    ) -> Result<(), DbError> {
        self.reserve_key_value_capacity(id, key_values.len() as u64)?;
        let mut last: Option<HashMap<&DbValue, usize>> = (key_values.len() > LINEAR_DEDUP_LIMIT)
            .then(|| {
                key_values
                    .iter()
                    .enumerate()
                    .map(|(index, key_value)| (&key_value.key, index))
                    .collect()
            });

        for (index, key_value) in key_values.iter().enumerate() {
            let value = match &mut last {
                Some(last) => last.remove(&key_value.key).map(|last| &key_values[last]),
                None => (!key_values[..index]
                    .iter()
                    .any(|earlier| earlier.key == key_value.key))
                .then(|| {
                    key_values[index..]
                        .iter()
                        .rfind(|later| later.key == key_value.key)
                        .unwrap_or(key_value)
                }),
            };

            if let Some(value) = value {
                self.insert_key_value(id, value)?;
            }
        }

        Ok(())
    }

    fn insert_key_value(&mut self, id: DbId, key_value: &DbKeyValue) -> Result<(), DbError> {
        let root = &mut self.root;
        let key = KeyValues(&root.meta.graph).push(
            &mut root.view,
            &mut root.meta.alloc,
            &mut root.meta.keys,
            id,
            key_value,
        )?;
        root.meta.indexes.insert(
            &mut root.view,
            &mut root.meta.alloc,
            key,
            &key_value.value,
            id,
        )
    }

    pub(crate) fn insert_or_replace_key_value(
        &mut self,
        id: DbId,
        key_value: &DbKeyValue,
    ) -> Result<(), DbError> {
        let root = &mut self.root;
        let (key, old) = KeyValues(&root.meta.graph).insert(
            &mut root.view,
            &mut root.meta.alloc,
            &mut root.meta.keys,
            id,
            key_value,
        )?;

        if let Some(old) = old {
            root.meta
                .indexes
                .remove(&mut root.view, &mut root.meta.alloc, key, &old, id)?;
        }

        root.meta.indexes.insert(
            &mut root.view,
            &mut root.meta.alloc,
            key,
            &key_value.value,
            id,
        )
    }

    pub(crate) fn amend_key_value(
        &mut self,
        id: DbId,
        key_value: &DbKeyValue,
        amend: &Amend,
    ) -> Result<bool, DbError> {
        let existing = self.read().value(id, &key_value.key)?;

        match existing {
            Some(existing_value) => {
                let merged_value = match amend {
                    Amend::Add => existing_value.amend_add(&key_value.value)?,
                    Amend::Remove => existing_value.amend_remove(&key_value.value)?,
                    Amend::AddBitwise(op) => {
                        existing_value.amend_bitwise(&key_value.value, op, true)?
                    }
                    Amend::RemoveBitwise(op) => {
                        existing_value.amend_bitwise(&key_value.value, op, false)?
                    }
                    Amend::None => unreachable!(),
                };

                let merged_kv = DbKeyValue {
                    key: key_value.key.clone(),
                    value: merged_value,
                };
                self.insert_or_replace_key_value(id, &merged_kv)?;
                Ok(true)
            }
            None => match amend {
                Amend::Add | Amend::AddBitwise(_) => {
                    self.insert_or_replace_key_value(id, key_value)?;
                    Ok(true)
                }
                Amend::Remove | Amend::RemoveBitwise(_) => Ok(false),
                Amend::None => unreachable!(),
            },
        }
    }

    pub(crate) fn remove(&mut self, query_id: &QueryId) -> Result<bool, DbError> {
        let id = match query_id {
            QueryId::Id(id) => Some(*id),
            QueryId::Alias(alias) => self.read().alias_id(alias)?,
        };

        match id {
            Some(id) => self.remove_id(id),
            None => Ok(false),
        }
    }

    /// Removes the element `id` with its values and, if it is a node,
    /// with its edges.
    pub(crate) fn remove_id(&mut self, id: DbId) -> Result<bool, DbError> {
        if !self.read().exists(id)? {
            return Ok(false);
        }

        if 0 < id.0 {
            for edge in self.node_edges(id)? {
                self.remove_all_values(edge)?;
            }

            self.remove_all_values(id)?;
            let root = &mut self.root;
            root.meta.graph.remove_node(&mut root.view, id)?;
        } else {
            self.remove_all_values(id)?;
            let root = &mut self.root;
            root.meta.graph.remove_edge(&mut root.view, id)?;
        }

        Ok(true)
    }

    pub(crate) fn remove_alias(&mut self, alias: &str) -> Result<bool, DbError> {
        let value = DbValue::from(alias);
        let root = &mut self.root;
        let Some(id) = root.meta.indexes.alias_id(&root.view, alias)? else {
            return Ok(false);
        };

        root.meta
            .indexes
            .remove(&mut root.view, &mut root.meta.alloc, ALIAS, &value, id)?;
        KeyValues(&root.meta.graph).remove(
            &mut root.view,
            &mut root.meta.alloc,
            &mut root.meta.keys,
            id,
            ALIAS,
        )?;

        Ok(true)
    }

    pub(crate) fn remove_index(&mut self, key: &DbValue) -> Result<u64, DbError> {
        let root = &mut self.root;
        root.meta.indexes.remove_index(
            &mut root.view,
            &mut root.meta.alloc,
            &mut root.meta.keys,
            key,
        )
    }

    pub(crate) fn reserve_key_value_capacity(
        &mut self,
        id: DbId,
        additional: u64,
    ) -> Result<(), DbError> {
        let root = &mut self.root;
        KeyValues(&root.meta.graph).reserve(&mut root.view, &mut root.meta.alloc, id, additional)
    }

    /// Removes the values of the `keys` from the element `id` and returns
    /// how many it had.
    pub(crate) fn remove_keys(&mut self, id: DbId, keys: &[DbValue]) -> Result<u64, DbError> {
        let mut count = 0;

        let key_ids = self.read().key_ids(keys)?;

        for (key, _) in key_ids {
            let root = &mut self.root;
            let key_values = KeyValues(&root.meta.graph);

            while let Some(value) = key_values.remove(
                &mut root.view,
                &mut root.meta.alloc,
                &mut root.meta.keys,
                id,
                key,
            )? {
                root.meta
                    .indexes
                    .remove(&mut root.view, &mut root.meta.alloc, key, &value, id)?;
                count += 1;
            }
        }

        Ok(count)
    }

    /// The edges from the node `id`, then those to it that are not also
    /// from it.
    fn node_edges(&self, id: DbId) -> Result<Vec<DbId>, DbError> {
        let graph = &self.root.meta.graph;
        let view = &self.root.view;
        let (mut from, mut to) = graph
            .node(view, id)?
            .map_or((DbId(0), DbId(0)), |node| (node.first_from, node.first_to));
        let mut edges = Vec::new();

        while let Some(edge) = graph.edge(view, from)? {
            edges.push(from);
            from = edge.next_from;
        }

        while let Some(edge) = graph.edge(view, to)? {
            if edge.from != id {
                edges.push(to);
            }

            to = edge.next_to;
        }

        Ok(edges)
    }

    /// Removes the values of the element `id`, its alias included, and
    /// their index entries.
    fn remove_all_values(&mut self, id: DbId) -> Result<(), DbError> {
        let root = &mut self.root;
        let indexes = &root.meta.indexes;
        let removed = KeyValues(&root.meta.graph).remove_all(
            &mut root.view,
            &mut root.meta.alloc,
            &mut root.meta.keys,
            id,
            &|key| indexes.is_indexed(key),
        )?;

        for (key, value) in removed {
            root.meta
                .indexes
                .remove(&mut root.view, &mut root.meta.alloc, key, &value, id)?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BitwiseOp;
    use crate::DbImpl;
    use crate::QueryBuilder;
    use crate::StorageConfig;
    use crate::storage::DEFAULT_OVERLAY_LIMIT;
    use crate::storage::any_storage::AnyStorageImpl;
    use crate::storage::file_storage::FileStorageImpl;
    use crate::storage::file_storage_memory_mapped::FileStorageMemoryMappedImpl;
    use crate::storage::memory_storage::MemoryStorageImpl;
    use agplatform::Platform;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;
    use agplatform::test_platform::test_platform;
    use std::io::ErrorKind;
    use std::sync::Arc;

    const NAME: &str = "/db";
    const WAL: &str = "/.db";

    type Any = AnyStorageImpl<TestPlatform>;
    type TestDb = DbImpl<Any>;
    type Backend = fn(&Arc<TestPlatform>) -> Any;

    fn memory(platform: &Arc<TestPlatform>) -> Any {
        AnyStorageImpl::Memory(MemoryStorageImpl::with_platform(platform.clone(), NAME).unwrap())
    }

    fn file(platform: &Arc<TestPlatform>) -> Any {
        AnyStorageImpl::File(FileStorageImpl::with_platform(platform.clone(), NAME).unwrap())
    }

    fn mapped(platform: &Arc<TestPlatform>) -> Any {
        AnyStorageImpl::MemoryMapped(
            FileStorageMemoryMappedImpl::with_platform(platform.clone(), NAME).unwrap(),
        )
    }

    const BACKENDS: [Backend; 3] = [memory, file, mapped];

    fn config(overlay_limit: u64) -> StorageConfig {
        StorageConfig {
            sync_mode: SyncMode::None,
            overlay_limit,
            memory_limit: None,
        }
    }

    /// The nodes "a" (1) with ("k", 1), ("s", "x"), ("l", [1, 2]) and "b"
    /// (2), the edge -3 from "a" to "b" and the "k" index.
    fn graph(platform: &Arc<TestPlatform>, backend: Backend) -> TestDb {
        let db = DbImpl::with_data(backend(platform)).unwrap();
        db.exec_mut(QueryBuilder::insert().index("k").query())
            .unwrap();
        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .aliases(["a", "b"])
                .values(vec![
                    vec![
                        ("k", 1_i64).into(),
                        ("s", "x").into(),
                        ("l", vec![1_i64, 2]).into(),
                    ],
                    vec![],
                ])
                .query(),
        )
        .unwrap();
        db.exec_mut(QueryBuilder::insert().edges().from("a").to("b").query())
            .unwrap();
        db
    }

    /// Everything the database holds: the elements with their values and
    /// aliases, and the indexes.
    fn dump(db: &TestDb) -> (Vec<DbElement>, Vec<DbElement>, QueryResult) {
        let ids = db
            .exec(QueryBuilder::search().elements().query())
            .unwrap()
            .ids();

        (
            db.exec(QueryBuilder::select().ids(ids.clone()).query())
                .unwrap()
                .elements,
            db.exec(QueryBuilder::select().aliases().query())
                .unwrap()
                .elements,
            db.exec(QueryBuilder::select().indexes().query()).unwrap(),
        )
    }

    fn amend(
        db: &TestDb,
        key: &str,
        value: impl Into<DbValue>,
        amend: &Amend,
    ) -> Result<bool, DbError> {
        let key_value = DbKeyValue::from((key, value.into()));
        db.transaction_mut(|t| t.amend_key_value(DbId(1), &key_value, amend))
    }

    fn value_of(db: &TestDb, key: &str) -> Option<DbValue> {
        db.transaction(|t| t.value(DbId(1), &key.into())).unwrap()
    }

    /// Fails each read the `action` does, one at a time, and checks that
    /// the failure is returned until the `action` runs out of reads.
    fn assert_read_failures(action: impl Fn(&TestDb) -> Result<bool, DbError>) {
        let mut failures = 0;

        for nth in 0.. {
            let platform = Arc::new(test_platform());
            let db = graph(&platform, file);
            let mut results = vec![None; nth];
            results.push(Some(ErrorKind::Other));
            platform.fs().set_io_errors(FsOp::Read, NAME, results);

            let result = action(&db);

            platform.fs().clear_faults();

            if result.is_ok() {
                break;
            }

            failures += 1;
        }

        assert!(failures > 0, "the action should read");
    }

    /// The node 2 with the alias 5 that is not a string.
    fn corrupted(platform: &Arc<TestPlatform>, backend: Backend) -> TestDb {
        let db = graph(platform, backend);
        let alias = DbValue::from(5_i64);

        db.transaction_mut(|t| {
            let root = &mut t.root;
            KeyValues(&root.meta.graph)
                .set(
                    &mut root.view,
                    &mut root.meta.alloc,
                    &mut root.meta.keys,
                    DbId(2),
                    ALIAS,
                    &alias,
                )
                .unwrap();
            root.meta
                .indexes
                .insert(&mut root.view, &mut root.meta.alloc, ALIAS, &alias, DbId(2))
                .unwrap();
            Ok::<(), DbError>(())
        })
        .unwrap();

        db
    }

    mod transaction_mut {
        use super::*;

        mod read {
            use super::*;

            #[test]
            fn read_alias_not_a_string_should_fail_every_alias_lookup() {
                for backend in BACKENDS {
                    let db = corrupted(&Arc::new(test_platform()), backend);

                    assert!(db.transaction(|t| t.find_alias(DbId(2))).is_err());
                    assert!(db.transaction(|t| t.alias(DbId(2))).is_err());
                    assert!(db.transaction(|t| t.aliases()).is_err());
                    assert_eq!(db.transaction(|t| t.alias(DbId(1))).unwrap(), "a");
                }
            }
        }

        mod amend_key_value {
            use super::*;

            #[test]
            fn amend_key_value_add_should_merge_into_the_existing_value() {
                for backend in BACKENDS {
                    let db = graph(&Arc::new(test_platform()), backend);

                    assert!(amend(&db, "k", 4_i64, &Amend::Add).unwrap());
                    assert!(amend(&db, "s", "yz", &Amend::Add).unwrap());

                    assert_eq!(value_of(&db, "k"), Some(5_i64.into()));
                    assert_eq!(value_of(&db, "s"), Some("xyz".into()));
                }
            }

            #[test]
            fn amend_key_value_remove_should_take_from_the_existing_value() {
                for backend in BACKENDS {
                    let db = graph(&Arc::new(test_platform()), backend);

                    assert!(amend(&db, "l", 2_i64, &Amend::Remove).unwrap());

                    assert_eq!(value_of(&db, "l"), Some(vec![1_i64].into()));
                }
            }

            #[test]
            fn amend_key_value_bitwise_should_combine_with_the_existing_value() {
                for backend in BACKENDS {
                    let db = graph(&Arc::new(test_platform()), backend);

                    assert!(amend(&db, "k", 3_i64, &Amend::AddBitwise(BitwiseOp::Or)).unwrap());
                    assert_eq!(value_of(&db, "k"), Some(3_i64.into()));

                    assert!(amend(&db, "k", 1_i64, &Amend::RemoveBitwise(BitwiseOp::Xor)).unwrap());
                    assert_eq!(value_of(&db, "k"), Some(2_i64.into()));
                }
            }

            #[test]
            fn amend_key_value_missing_key_should_insert_only_when_adding() {
                for backend in BACKENDS {
                    let db = graph(&Arc::new(test_platform()), backend);

                    assert!(!amend(&db, "new", 1_i64, &Amend::Remove).unwrap());
                    assert!(
                        !amend(&db, "new", 1_i64, &Amend::RemoveBitwise(BitwiseOp::And)).unwrap()
                    );
                    assert_eq!(value_of(&db, "new"), None);

                    assert!(amend(&db, "new", 1_i64, &Amend::Add).unwrap());
                    assert!(amend(&db, "other", 2_i64, &Amend::AddBitwise(BitwiseOp::Or)).unwrap());

                    assert_eq!(value_of(&db, "new"), Some(1_i64.into()));
                    assert_eq!(value_of(&db, "other"), Some(2_i64.into()));
                }
            }

            #[test]
            fn amend_key_value_mismatched_value_should_fail_and_keep_the_value() {
                for backend in BACKENDS {
                    let db = graph(&Arc::new(test_platform()), backend);

                    for (key, value, op) in [
                        ("s", DbValue::from(1_i64), Amend::Add),
                        ("k", "x".into(), Amend::Add),
                        ("s", 1_i64.into(), Amend::Remove),
                        ("k", "x".into(), Amend::Remove),
                        ("s", 1_i64.into(), Amend::AddBitwise(BitwiseOp::And)),
                        ("s", 1_i64.into(), Amend::RemoveBitwise(BitwiseOp::And)),
                    ] {
                        assert!(amend(&db, key, value, &op).is_err(), "{key} {op:?}");
                    }

                    assert_eq!(value_of(&db, "k"), Some(1_i64.into()));
                    assert_eq!(value_of(&db, "s"), Some("x".into()));
                }
            }

            #[test]
            #[should_panic]
            fn amend_key_value_none_existing_key_should_panic() {
                let db = graph(&Arc::new(test_platform()), file);

                let _ = amend(&db, "k", 1_i64, &Amend::None);
            }

            #[test]
            #[should_panic]
            fn amend_key_value_none_missing_key_should_panic() {
                let db = graph(&Arc::new(test_platform()), file);

                let _ = amend(&db, "new", 1_i64, &Amend::None);
            }

            #[test]
            fn amend_key_value_read_failure_should_return_error() {
                for op in [
                    Amend::Add,
                    Amend::Remove,
                    Amend::AddBitwise(BitwiseOp::Or),
                    Amend::RemoveBitwise(BitwiseOp::And),
                ] {
                    assert_read_failures(|db| amend(db, "k", 1_i64, &op));
                }

                assert_read_failures(|db| amend(db, "new", 1_i64, &Amend::Add));
            }

            #[test]
            fn amend_key_value_write_failure_should_return_error() {
                for (key, op) in [
                    ("k", Amend::Add),
                    ("new", Amend::Add),
                    ("k", Amend::AddBitwise(BitwiseOp::Or)),
                ] {
                    let platform = Arc::new(test_platform());
                    let db = graph(&platform, file);
                    db.set_storage_config(config(0));
                    let key_value = DbKeyValue::from((key, 1_i64));

                    let result = db.transaction_mut(|t| {
                        platform
                            .fs()
                            .set_io_error(FsOp::Write, NAME, ErrorKind::Other);
                        t.amend_key_value(DbId(1), &key_value, &op)
                    });

                    platform.fs().clear_faults();
                    assert!(result.is_err(), "{key} {op:?}");
                }
            }
        }

        mod insert_alias {
            use super::*;

            #[test]
            fn insert_alias_empty_should_fail() {
                let db = graph(&Arc::new(test_platform()), file);

                let err = db
                    .transaction_mut(|t| t.insert_alias(DbId(1), &String::new()))
                    .unwrap_err();

                assert_eq!(err.ty, DbErrorType::NotAllowed);
            }

            #[test]
            fn insert_alias_of_an_edge_should_fail() {
                let db = graph(&Arc::new(test_platform()), file);

                let err = db
                    .transaction_mut(|t| t.insert_alias(DbId(-3), &"e".to_string()))
                    .unwrap_err();

                assert_eq!(err.ty, DbErrorType::NotAllowed);
            }

            #[test]
            fn insert_alias_should_replace_the_alias_and_take_it_from_its_node() {
                for backend in BACKENDS {
                    let db = graph(&Arc::new(test_platform()), backend);

                    db.transaction_mut(|t| t.insert_alias(DbId(1), &"b".to_string()))
                        .unwrap();

                    let aliases = db.transaction(|t| t.aliases()).unwrap();
                    assert_eq!(aliases, vec![("b".to_string(), DbId(1))]);
                    assert_eq!(db.transaction(|t| t.find_alias(DbId(2))).unwrap(), None);
                }
            }
        }

        mod insert_key_values {
            use super::*;

            #[test]
            fn insert_key_values_many_with_duplicates_should_keep_the_last_values() {
                for backend in BACKENDS {
                    let db = DbImpl::with_data(backend(&Arc::new(test_platform()))).unwrap();
                    let mut values: Vec<DbKeyValue> =
                        (0..20_i64).map(|i| (format!("k{i}"), i).into()).collect();
                    values.push(("k0", 100_i64).into());
                    values.push(("k5", 105_i64).into());
                    db.exec_mut(QueryBuilder::insert().index("k0").query())
                        .unwrap();

                    db.exec_mut(QueryBuilder::insert().nodes().values([values]).query())
                        .unwrap();

                    let stored = db
                        .exec(QueryBuilder::select().ids(1).query())
                        .unwrap()
                        .elements
                        .remove(0)
                        .values;
                    let expected: Vec<DbKeyValue> = (0..20_i64)
                        .map(|i| match i {
                            0 | 5 => (format!("k{i}"), i + 100).into(),
                            _ => (format!("k{i}"), i).into(),
                        })
                        .collect();
                    assert_eq!(stored, expected);
                    let found = db
                        .exec(QueryBuilder::search().index("k0").value(0).query())
                        .unwrap();
                    assert_eq!(found.result, 0);
                }
            }
        }

        mod remove {
            use super::*;

            #[test]
            fn remove_missing_alias_should_return_false() {
                let db = graph(&Arc::new(test_platform()), file);

                let removed = db
                    .transaction_mut(|t| t.remove(&QueryId::Alias("missing".to_string())))
                    .unwrap();

                assert!(!removed);
            }

            #[test]
            fn remove_alias_read_failure_should_return_error() {
                assert_read_failures(|db| {
                    db.transaction_mut(|t| t.remove(&QueryId::Alias("a".to_string())))
                });
            }
        }

        mod set_stamp {
            use super::*;

            #[test]
            fn set_stamp_should_commit_with_the_transaction() {
                for backend in BACKENDS {
                    // GIVEN
                    let db = graph(&Arc::new(test_platform()), backend);

                    // WHEN
                    db.transaction_mut(|t| -> Result<(), DbError> {
                        t.set_stamp(7);
                        t.exec_mut(QueryBuilder::insert().nodes().aliases("s").query())
                            .map(|_| ())
                    })
                    .unwrap();

                    // THEN
                    assert_eq!(db.transaction(|t| t.stamp()).unwrap(), 7);
                    assert!(db.transaction(|t| t.db_id(&QueryId::from("s"))).is_ok());
                }
            }

            #[test]
            fn set_stamp_rolled_back_transaction_should_keep_the_stamp() {
                for backend in BACKENDS {
                    // GIVEN
                    let db = graph(&Arc::new(test_platform()), backend);
                    db.transaction_mut(|t| {
                        t.set_stamp(3);
                        Ok::<(), DbError>(())
                    })
                    .unwrap();

                    // WHEN
                    let result = db.transaction_mut(|t| -> Result<(), DbError> {
                        t.set_stamp(4);
                        Err(DbError::db(DbErrorType::NotAllowed, "rollback"))
                    });

                    // THEN
                    assert!(result.is_err());
                    assert_eq!(db.transaction(|t| t.stamp()).unwrap(), 3);
                }
            }

            #[test]
            fn set_stamp_failed_query_should_keep_the_stamp() {
                // GIVEN
                let db = graph(&Arc::new(test_platform()), file);

                // WHEN
                let result = db.transaction_mut(|t| -> Result<(), DbError> {
                    t.set_stamp(5);
                    let _ = t.exec_mut(QueryBuilder::insert().aliases("").ids("a").query());
                    Ok(())
                });

                // THEN
                assert!(result.is_err());
                assert_eq!(db.transaction(|t| t.stamp()).unwrap(), 0);
            }

            #[test]
            fn set_stamp_alone_should_survive_reopening() {
                // GIVEN
                let platform = Arc::new(test_platform());
                let db = graph(&platform, file);

                // WHEN
                db.transaction_mut(|t| {
                    t.set_stamp(11);
                    Ok::<(), DbError>(())
                })
                .unwrap();

                // THEN
                drop(db);
                let reopened = DbImpl::with_data(file(&platform)).unwrap();
                assert_eq!(reopened.transaction(|t| t.stamp()).unwrap(), 11);
            }
        }

        mod stamp {
            use super::*;

            #[test]
            fn stamp_should_read_the_stamp_set_in_the_transaction() {
                for backend in BACKENDS {
                    // GIVEN
                    let db = graph(&Arc::new(test_platform()), backend);

                    // WHEN
                    let stamps = db
                        .transaction_mut(|t| {
                            let before = t.stamp();
                            t.set_stamp(8);
                            Ok::<_, DbError>((before, t.stamp()))
                        })
                        .unwrap();

                    // THEN
                    assert_eq!(stamps, (0, 8));
                }
            }
        }

        mod exec_mut {
            use super::*;

            type Query = fn(&mut TransactionMut<Any>) -> Result<QueryResult, DbError>;

            const QUERIES: [Query; 11] = [
                |t| t.exec_mut(QueryBuilder::insert().nodes().count(2).query()),
                |t| t.exec_mut(QueryBuilder::insert().nodes().aliases("c").query()),
                |t| t.exec_mut(QueryBuilder::insert().edges().from("b").to("a").query()),
                |t| {
                    t.exec_mut(
                        QueryBuilder::insert()
                            .values(vec![vec![("k", 9_i64).into()]])
                            .ids("b")
                            .query(),
                    )
                },
                |t| t.exec_mut(QueryBuilder::insert().aliases("z").ids("b").query()),
                |t| t.exec_mut(QueryBuilder::insert().index("s").query()),
                |t| t.exec_mut(QueryBuilder::remove().ids("a").query()),
                |t| t.exec_mut(QueryBuilder::remove().ids(-3).query()),
                |t| t.exec_mut(QueryBuilder::remove().values(["k", "s"]).ids("a").query()),
                |t| t.exec_mut(QueryBuilder::remove().aliases("a").query()),
                |t| t.exec_mut(QueryBuilder::remove().index("k").query()),
            ];

            #[test]
            fn exec_mut_rolled_back_query_should_leave_the_database_unchanged() {
                for backend in BACKENDS {
                    for overlay_limit in [DEFAULT_OVERLAY_LIMIT, 0] {
                        for query in QUERIES {
                            let db = graph(&Arc::new(test_platform()), backend);
                            db.set_storage_config(config(overlay_limit));
                            let before = dump(&db);

                            let result = db.transaction_mut(|t| -> Result<(), DbError> {
                                query(t).unwrap();
                                Err(DbError::db(DbErrorType::NotAllowed, "rollback"))
                            });

                            assert_eq!(result.unwrap_err().description, "rollback");
                            assert_eq!(dump(&db), before);
                        }
                    }
                }
            }

            #[test]
            fn exec_mut_failed_query_should_refuse_the_transaction() {
                let db = graph(&Arc::new(test_platform()), file);

                let result = db.transaction_mut(|t| -> Result<(), DbError> {
                    let found = t.exec(QueryBuilder::search().from("a").query()).unwrap();
                    assert_eq!(found.ids().len(), 3);
                    let failed = t.exec_mut(QueryBuilder::insert().aliases("").ids("a").query());
                    assert!(failed.is_err());
                    assert!(t.exec(QueryBuilder::search().from("a").query()).is_err());
                    Ok(())
                });

                assert!(result.is_err());
                assert_eq!(db.transaction(|t| t.alias(DbId(1))).unwrap(), "a");
            }

            #[test]
            fn exec_mut_failed_query_with_a_failed_rollback_should_report_it() {
                // GIVEN
                let platform = Arc::new(test_platform());
                let db = graph(&platform, file);
                db.set_storage_config(config(0));

                // WHEN
                let result = db.transaction_mut(|t| -> Result<(), DbError> {
                    t.exec_mut(QueryBuilder::insert().nodes().count(2).query())
                        .unwrap();
                    let failed = t.exec_mut(QueryBuilder::insert().aliases("").ids("a").query());
                    assert!(failed.is_err());
                    platform
                        .fs()
                        .set_io_error(FsOp::Read, WAL, ErrorKind::Other);
                    Ok(())
                });

                // THEN
                platform.fs().clear_faults();
                let error = result.unwrap_err();
                assert_eq!(error.ty, DbErrorType::Poisoned, "{error}");
                assert_eq!(db.transaction(|t| t.alias(DbId(1))).unwrap(), "a");
            }
        }
    }
}
