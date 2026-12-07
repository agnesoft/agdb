use crate::Comparison;
use crate::CountComparison;
use crate::DbElement;
use crate::DbError;
use crate::DbErrorType;
use crate::DbId;
use crate::DbKeyValue;
use crate::DbValue;
use crate::QueryResult;
use crate::SearchQueryAlgorithm;
use crate::StorageData;
use crate::collections::key_values::KeyValues;
use crate::collections::keys::ALIAS;
use crate::collections::keys::KeyCache;
use crate::collections::keys::KeyId;
use crate::db::db_search_handlers::DefaultHandler;
use crate::db::db_search_handlers::LimitHandler;
use crate::db::db_search_handlers::LimitOffsetHandler;
use crate::db::db_search_handlers::OffsetHandler;
use crate::db::db_search_handlers::PathHandler;
use crate::db::rebuild::Element;
use crate::db::rebuild::Source;
use crate::graph_search::GraphSearch;
use crate::graph_search::SearchControl;
use crate::query::Query;
use crate::query::query_condition::QueryCondition;
use crate::query::query_condition::QueryConditionData;
use crate::query::query_condition::QueryConditionLogic;
use crate::query::query_condition::QueryConditionModifier;
use crate::query::query_id::QueryId;
use crate::storage::StorageSlice;
use crate::storage::concurrent_root::SnapshotView;
use crate::storage::pages::Reader;
use crate::storage::pages::View;
use crate::storage::pages::Writer;
use crate::storage::root::Meta;
use std::borrow::Cow;

/// The pages a [`Transaction`] reads: the committed ones, those of the
/// write transaction it runs in, or a concurrent epoch-based snapshot.
pub(crate) enum ReadView<'a, S: StorageData> {
    Committed(Reader<'a, S>),
    Writing(&'a Writer<'a, S>),
    Concurrent(SnapshotView<'a>),
}

impl<S: StorageData> View for ReadView<'_, S> {
    fn len(&self) -> u64 {
        match self {
            Self::Committed(reader) => reader.len(),
            Self::Writing(writer) => writer.len(),
            Self::Concurrent(view) => view.len(),
        }
    }

    fn read(&self, pos: u64, len: u64) -> Result<StorageSlice<'_>, DbError> {
        match self {
            Self::Committed(reader) => reader.read(pos, len),
            Self::Writing(writer) => writer.read(pos, len),
            Self::Concurrent(view) => view.read(pos, len),
        }
    }
}

pub(crate) struct Resolved<'q> {
    logic: QueryConditionLogic,
    modifier: QueryConditionModifier,
    plain: bool,
    data: ResolvedData<'q>,
}

enum ResolvedData<'q> {
    Distance(&'q CountComparison),
    Edge,
    EdgeCount(&'q CountComparison),
    EdgeCountFrom(&'q CountComparison),
    EdgeCountTo(&'q CountComparison),
    Ids(Vec<DbId>),
    KeyValue(Option<KeyId>, &'q Comparison),
    Keys(Option<Vec<KeyId>>),
    Node,
    Where(Vec<Resolved<'q>>),
}

/// The `Transaction` is a read-only view of the database as of when it
/// started. It allows running queries via [`exec()`](#method.exec).
pub struct Transaction<'a, Store: StorageData> {
    view: ReadView<'a, Store>,
    meta: Cow<'a, Meta>,
    /// Why the database cannot be read, returned by every query.
    error: Option<DbError>,
}

impl<'a, Store: StorageData> Transaction<'a, Store> {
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
        if let Some(error) = &self.error {
            return Err(error.clone());
        }

        query.process(self)
    }

    /// Returns the committed stamp of the database, `0` if it was never
    /// set, or the error if the database cannot be read. See
    /// [`TransactionMut::set_stamp()`](crate::TransactionMut::set_stamp).
    ///
    /// ```
    /// use agdb::DbMemory;
    ///
    /// let db = DbMemory::new("stamp").unwrap();
    ///
    /// assert_eq!(db.transaction(|t| t.stamp()).unwrap(), 0);
    /// ```
    pub fn stamp(&self) -> Result<u64, DbError> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }

        Ok(self.meta.stamp)
    }

    pub(crate) fn new(view: ReadView<'a, Store>, meta: Cow<'a, Meta>) -> Self {
        Self {
            view,
            meta,
            error: None,
        }
    }

    /// A transaction whose queries fail with the `error`.
    pub(crate) fn failed(view: ReadView<'a, Store>, error: DbError) -> Self {
        Self {
            view,
            meta: Cow::Owned(Meta::default()),
            error: Some(error),
        }
    }

    fn key_values(&self) -> KeyValues<'_> {
        KeyValues(&self.meta.graph)
    }

    pub(crate) fn alias(&self, id: DbId) -> Result<String, DbError> {
        match self.find_alias(id)? {
            Some(alias) => Ok(alias),
            None => Err(DbError::db(
                DbErrorType::NotFound,
                format!("Id '{}' not found", id.0),
            )),
        }
    }

    pub(crate) fn find_alias(&self, id: DbId) -> Result<Option<String>, DbError> {
        match self.key_values().value(&self.view, id, ALIAS)? {
            Some(alias) => Ok(Some(alias.string()?.clone())),
            None => Ok(None),
        }
    }

    pub(crate) fn aliases(&self) -> Result<Vec<(String, DbId)>, DbError> {
        let mut aliases = Vec::new();

        for (alias, ids) in self.meta.indexes.aliases().values(&self.view)? {
            aliases.push((alias.string()?.clone(), ids[0]));
        }

        Ok(aliases)
    }

    /// The node with the `alias`.
    pub(crate) fn alias_id(&self, alias: &str) -> Result<Option<DbId>, DbError> {
        self.meta.indexes.alias_id(&self.view, alias)
    }

    pub(crate) fn db_id(&self, query_id: &QueryId) -> Result<DbId, DbError> {
        match query_id {
            QueryId::Id(id) => {
                if self.exists(*id)? {
                    Ok(*id)
                } else {
                    Err(DbError::db(
                        DbErrorType::NotFound,
                        format!("Id '{}' not found", id.0),
                    ))
                }
            }
            QueryId::Alias(alias) => self.alias_id(alias)?.ok_or_else(|| {
                DbError::db(DbErrorType::NotFound, format!("Alias '{alias}' not found"))
            }),
        }
    }

    pub(crate) fn exists(&self, id: DbId) -> Result<bool, DbError> {
        Ok(if id.0 < 0 {
            self.meta.graph.edge(&self.view, id)?.is_some()
        } else {
            self.meta.graph.node(&self.view, id)?.is_some()
        })
    }

    pub(crate) fn all_edge_count(&self) -> u64 {
        self.meta.graph.edge_count()
    }

    pub(crate) fn edge_count(&self, id: DbId, from: bool, to: bool) -> Result<u64, DbError> {
        let id = self.db_id(&QueryId::Id(id))?;

        Ok(match self.meta.graph.node(&self.view, id)? {
            Some(node) => u64::from(from) * node.from_count + u64::from(to) * node.to_count,
            None => 0,
        })
    }

    /// The element `id` with the `values`: an edge from its origin to its
    /// destination, a node from its first edge from to its first edge to.
    pub(crate) fn element(&self, id: DbId, values: Vec<DbKeyValue>) -> Result<DbElement, DbError> {
        let (from, to) = if id.0 < 0 {
            self.meta
                .graph
                .edge(&self.view, id)?
                .map_or((DbId(0), DbId(0)), |edge| (edge.from, edge.to))
        } else {
            self.meta
                .graph
                .node(&self.view, id)?
                .map_or((DbId(0), DbId(0)), |node| (node.first_from, node.first_to))
        };

        Ok(DbElement {
            id,
            from,
            to,
            values,
        })
    }

    pub(crate) fn indexes(&self) -> Vec<DbKeyValue> {
        self.meta
            .indexes
            .list()
            .iter()
            .map(|index| DbKeyValue {
                key: index.key.clone(),
                value: index.count.into(),
            })
            .collect()
    }

    pub(crate) fn keys(&self, cache: &mut KeyCache, id: DbId) -> Result<Vec<DbValue>, DbError> {
        self.key_values()
            .keys(&self.view, &self.meta.keys, cache, id)
    }

    pub(crate) fn key_count(&self, id: DbId) -> Result<u64, DbError> {
        self.key_values().key_count(&self.view, id)
    }

    /// The ids of the `keys` the database has, with the keys.
    pub(crate) fn key_ids<'k>(
        &self,
        keys: &'k [DbValue],
    ) -> Result<Vec<(KeyId, &'k DbValue)>, DbError> {
        let mut ids = Vec::new();

        for key in keys {
            if let Some(id) = self.meta.keys.id(&self.view, key)? {
                ids.push((id, key));
            }
        }

        Ok(ids)
    }

    pub(crate) fn node_count(&self) -> u64 {
        self.meta.graph.node_count()
    }

    pub(crate) fn search_index(
        &self,
        key: &DbValue,
        value: &DbValue,
    ) -> Result<Vec<DbId>, DbError> {
        self.meta
            .indexes
            .search(&self.view, key, value)?
            .ok_or_else(|| DbError::db(DbErrorType::NotFound, format!("Index '{key}' not found")))
    }

    fn search(&self) -> GraphSearch<'_, ReadView<'a, Store>> {
        GraphSearch::new(&self.meta.graph, &self.view)
    }

    pub(crate) fn search_from(
        &self,
        from: DbId,
        algorithm: SearchQueryAlgorithm,
        limit: u64,
        offset: u64,
        conditions: &[QueryCondition],
    ) -> Result<Vec<DbId>, DbError> {
        let conditions = &self.resolve(conditions)?;
        let search = self.search();
        let depth_first = algorithm == SearchQueryAlgorithm::DepthFirst;
        let elements = !depth_first && algorithm != SearchQueryAlgorithm::BreadthFirst;

        match (limit, offset) {
            (0, 0) => {
                let handler = DefaultHandler::new(self, conditions);

                if elements {
                    search.elements(handler)
                } else if depth_first {
                    search.depth_first_search(from, handler)
                } else {
                    search.breadth_first_search(from, handler)
                }
            }
            (_, 0) => {
                let handler = LimitHandler::new(limit, self, conditions);

                if elements {
                    search.elements(handler)
                } else if depth_first {
                    search.depth_first_search(from, handler)
                } else {
                    search.breadth_first_search(from, handler)
                }
            }
            (0, _) => {
                let handler = OffsetHandler::new(offset, self, conditions);

                if elements {
                    search.elements(handler)
                } else if depth_first {
                    search.depth_first_search(from, handler)
                } else {
                    search.breadth_first_search(from, handler)
                }
            }
            (_, _) => {
                let handler = LimitOffsetHandler::new(limit, offset, self, conditions);

                if elements {
                    search.elements(handler)
                } else if depth_first {
                    search.depth_first_search(from, handler)
                } else {
                    search.breadth_first_search(from, handler)
                }
            }
        }
    }

    pub(crate) fn search_to(
        &self,
        to: DbId,
        algorithm: SearchQueryAlgorithm,
        limit: u64,
        offset: u64,
        conditions: &[QueryCondition],
    ) -> Result<Vec<DbId>, DbError> {
        let conditions = &self.resolve(conditions)?;
        let search = self.search();
        let breadth_first = algorithm == SearchQueryAlgorithm::BreadthFirst;

        match (limit, offset) {
            (0, 0) => {
                let handler = DefaultHandler::new(self, conditions);

                if breadth_first {
                    search.breadth_first_search_reverse(to, handler)
                } else {
                    search.depth_first_search_reverse(to, handler)
                }
            }
            (_, 0) => {
                let handler = LimitHandler::new(limit, self, conditions);

                if breadth_first {
                    search.breadth_first_search_reverse(to, handler)
                } else {
                    search.depth_first_search_reverse(to, handler)
                }
            }
            (0, _) => {
                let handler = OffsetHandler::new(offset, self, conditions);

                if breadth_first {
                    search.breadth_first_search_reverse(to, handler)
                } else {
                    search.depth_first_search_reverse(to, handler)
                }
            }
            (_, _) => {
                let handler = LimitOffsetHandler::new(limit, offset, self, conditions);

                if breadth_first {
                    search.breadth_first_search_reverse(to, handler)
                } else {
                    search.depth_first_search_reverse(to, handler)
                }
            }
        }
    }

    pub(crate) fn search_from_to(
        &self,
        from: DbId,
        to: DbId,
        conditions: &[QueryCondition],
    ) -> Result<Vec<DbId>, DbError> {
        let conditions = &self.resolve(conditions)?;
        self.search()
            .path(from, to, PathHandler::new(self, conditions))
    }

    pub(crate) fn search_to_from(
        &self,
        from: DbId,
        to: DbId,
        conditions: &[QueryCondition],
    ) -> Result<Vec<DbId>, DbError> {
        let conditions = &self.resolve(conditions)?;
        self.search()
            .path_reverse(from, to, PathHandler::new(self, conditions))
    }

    pub(crate) fn values(
        &self,
        cache: &mut KeyCache,
        id: DbId,
    ) -> Result<Vec<DbKeyValue>, DbError> {
        self.key_values()
            .values(&self.view, &self.meta.keys, cache, id)
    }

    /// The values of the `keys` the element has, in the order of the keys,
    /// as resolved by [`key_ids`](Self::key_ids).
    pub(crate) fn values_by_keys(
        &self,
        id: DbId,
        keys: &[(KeyId, &DbValue)],
    ) -> Result<Vec<DbKeyValue>, DbError> {
        let ids = keys.iter().map(|key| key.0).collect::<Vec<_>>();
        let values = self.key_values().values_by_keys(&self.view, id, &ids)?;

        Ok(keys
            .iter()
            .zip(values)
            .filter_map(|(key, value)| {
                value.map(|value| DbKeyValue {
                    key: key.1.clone(),
                    value,
                })
            })
            .collect())
    }

    /// The value of the `key` of the element.
    pub(crate) fn value(&self, id: DbId, key: &DbValue) -> Result<Option<DbValue>, DbError> {
        match self.meta.keys.id(&self.view, key)? {
            Some(key) => self.key_values().value(&self.view, id, key),
            None => Ok(None),
        }
    }

    pub(crate) fn resolve<'q>(
        &self,
        conditions: &'q [QueryCondition],
    ) -> Result<Vec<Resolved<'q>>, DbError> {
        conditions
            .iter()
            .map(|condition| {
                Ok(Resolved {
                    logic: condition.logic,
                    modifier: condition.modifier,
                    plain: condition.is_plain(),
                    data: self.resolve_data(&condition.data)?,
                })
            })
            .collect()
    }

    fn resolve_data<'q>(&self, data: &'q QueryConditionData) -> Result<ResolvedData<'q>, DbError> {
        Ok(match data {
            QueryConditionData::Distance(value) => ResolvedData::Distance(value),
            QueryConditionData::Edge => ResolvedData::Edge,
            QueryConditionData::EdgeCount(value) => ResolvedData::EdgeCount(value),
            QueryConditionData::EdgeCountFrom(value) => ResolvedData::EdgeCountFrom(value),
            QueryConditionData::EdgeCountTo(value) => ResolvedData::EdgeCountTo(value),
            QueryConditionData::Ids(values) => {
                let mut ids = Vec::with_capacity(values.len());

                for value in values {
                    match value {
                        QueryId::Id(id) => ids.push(*id),
                        QueryId::Alias(alias) => ids.extend(self.alias_id(alias)?),
                    }
                }

                ResolvedData::Ids(ids)
            }
            QueryConditionData::KeyValue(kvc) => {
                ResolvedData::KeyValue(self.meta.keys.id(&self.view, &kvc.key)?, &kvc.value)
            }
            QueryConditionData::Keys(values) => {
                let mut keys = Some(Vec::with_capacity(values.len()));

                for value in values {
                    keys = match (keys, self.meta.keys.id(&self.view, value)?) {
                        (Some(mut keys), Some(key)) => {
                            if !keys.contains(&key) {
                                keys.push(key);
                            }

                            Some(keys)
                        }
                        _ => None,
                    };
                }

                ResolvedData::Keys(keys)
            }
            QueryConditionData::Node => ResolvedData::Node,
            QueryConditionData::Where(conditions) => ResolvedData::Where(self.resolve(conditions)?),
        })
    }

    fn evaluate_condition(
        &self,
        id: DbId,
        distance: u64,
        condition: &ResolvedData,
    ) -> Result<SearchControl, DbError> {
        let node = |id: DbId| self.meta.graph.node(&self.view, id);

        Ok(match condition {
            ResolvedData::Distance(value) => value.compare_distance(distance),
            ResolvedData::Edge => SearchControl::Continue(id.0 < 0),
            ResolvedData::EdgeCount(value) => SearchControl::Continue(
                node(id)?.is_some_and(|node| value.compare(node.from_count + node.to_count)),
            ),
            ResolvedData::EdgeCountFrom(value) => SearchControl::Continue(
                node(id)?.is_some_and(|node| value.compare(node.from_count)),
            ),
            ResolvedData::EdgeCountTo(value) => {
                SearchControl::Continue(node(id)?.is_some_and(|node| value.compare(node.to_count)))
            }
            ResolvedData::Ids(ids) => SearchControl::Continue(ids.contains(&id)),
            ResolvedData::KeyValue(key, comparison) => SearchControl::Continue(match key {
                Some(key) => self
                    .key_values()
                    .value(&self.view, id, *key)?
                    .is_some_and(|value| comparison.compare(&value)),
                None => false,
            }),
            ResolvedData::Keys(keys) => SearchControl::Continue(match keys {
                Some(keys) => self.key_values().has_keys(&self.view, id, keys)?,
                None => false,
            }),
            ResolvedData::Node => SearchControl::Continue(0 < id.0),
            ResolvedData::Where(conditions) => {
                self.evaluate_conditions(id, distance, conditions)?
            }
        })
    }

    pub(crate) fn evaluate_conditions(
        &self,
        id: DbId,
        distance: u64,
        conditions: &[Resolved],
    ) -> Result<SearchControl, DbError> {
        let mut result = SearchControl::Continue(true);

        for condition in conditions {
            let decided = match condition.logic {
                QueryConditionLogic::And => !result.is_true(),
                QueryConditionLogic::Or => result.is_true(),
            };
            let mut control = if decided && condition.plain {
                SearchControl::Continue(false)
            } else {
                self.evaluate_condition(id, distance, &condition.data)?
            };

            match condition.modifier {
                QueryConditionModifier::Beyond => {
                    if control.is_true() || distance == 0 {
                        control = SearchControl::Continue(result.is_true());
                    } else {
                        control = SearchControl::Stop(result.is_true());
                    }
                }
                QueryConditionModifier::Not => control.flip(),
                QueryConditionModifier::NotBeyond => {
                    if control.is_true() {
                        control = SearchControl::Stop(result.is_true());
                    } else {
                        control = SearchControl::Continue(result.is_true());
                    }
                }
                _ => {}
            };

            result = match condition.logic {
                QueryConditionLogic::And => result.and(control),
                QueryConditionLogic::Or => result.or(control),
            };
        }

        Ok(result)
    }
}

/// The committed database read by an optimization: it has nothing to fix.
impl<S: StorageData> Source for Transaction<'_, S> {
    fn slots(&self) -> u64 {
        self.meta.graph.slots()
    }

    fn graph(&self, start: u64, count: u64) -> Result<Vec<Element>, DbError> {
        let graph = &self.meta.graph;
        let mut elements = Vec::new();

        for slot in start..start + count {
            let id = slot as i64;
            let mut node = graph.node(&self.view, DbId(id))?;
            let mut edge = graph.edge(&self.view, DbId(-id))?;

            if let Some(node) = &mut node {
                node.data = 0;
            }

            if let Some(edge) = &mut edge {
                edge.data = 0;
            }

            elements.push((node, edge));
        }

        Ok(elements)
    }

    fn indexes(&self) -> Result<Vec<DbValue>, DbError> {
        Ok(self
            .meta
            .indexes
            .list()
            .iter()
            .map(|index| index.key.clone())
            .collect())
    }

    fn aliases(&self, _fixed: &mut Vec<String>) -> Result<Vec<(DbId, String)>, DbError> {
        Ok(Transaction::aliases(self)?
            .into_iter()
            .map(|(alias, id)| (id, alias))
            .collect())
    }

    fn value_slots(&self) -> Result<u64, DbError> {
        Ok(self.meta.graph.slots())
    }

    fn values(
        &self,
        start: u64,
        count: u64,
        _fixed: &mut Vec<String>,
    ) -> Result<Vec<(DbId, DbKeyValue)>, DbError> {
        let mut values = Vec::new();
        let mut cache = KeyCache::default();

        for (slot, (node, edge)) in (start..).zip(Source::graph(self, start, count)?) {
            let id = slot as i64;

            for (exists, id) in [(node.is_some(), DbId(id)), (edge.is_some(), DbId(-id))] {
                if exists {
                    for key_value in Transaction::values(self, &mut cache, id)? {
                        values.push((id, key_value));
                    }
                }
            }
        }

        Ok(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Comparison;
    use crate::CountComparison;
    use crate::DbImpl;
    use crate::QueryBuilder;
    use crate::query::query_condition::KeyValueComparison;
    use crate::storage::any_storage::AnyStorageImpl;
    use crate::storage::file_storage::FileStorageImpl;
    use crate::storage::file_storage_memory_mapped::FileStorageMemoryMappedImpl;
    use crate::storage::memory_storage::MemoryStorageImpl;
    use crate::storage::root::Layout;
    use crate::storage::root::Root;
    use agplatform::Platform;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;
    use agplatform::test_platform::test_platform;
    use std::io::ErrorKind;
    use std::sync::Arc;

    const NAME: &str = "/db";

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

    /// The nodes a (1), b (2), c (3) and d (4) with ("k", 4), ("k", 3),
    /// ("k", 2) and ("k", 1) and the edges a to b (-1), a to c (-2), b to d
    /// (-3) and c to d (-4).
    fn diamond(backend: Backend) -> TestDb {
        diamond_on(&Arc::new(test_platform()), backend)
    }

    fn diamond_on(platform: &Arc<TestPlatform>, backend: Backend) -> TestDb {
        let db = DbImpl::with_data(backend(platform)).unwrap();
        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .aliases(["a", "b", "c", "d"])
                .values(vec![
                    vec![("k", 4_i64).into()],
                    vec![("k", 3_i64).into()],
                    vec![("k", 2_i64).into()],
                    vec![("k", 1_i64).into()],
                ])
                .query(),
        )
        .unwrap();
        db.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from(["a", "a", "b", "c"])
                .to(["b", "c", "d", "d"])
                .query(),
        )
        .unwrap();
        db
    }

    /// The `diamond` with the node e (5) after d by the edge -5, so that
    /// the two paths to d continue as one.
    fn converging(backend: Backend) -> TestDb {
        let db = diamond(backend);
        db.exec_mut(QueryBuilder::insert().nodes().aliases("e").query())
            .unwrap();
        db.exec_mut(QueryBuilder::insert().edges().from("d").to("e").query())
            .unwrap();
        db
    }

    /// Fails each read the `action` does on the file database, one at a
    /// time, and checks that the failure is returned until the `action`
    /// runs out of reads and returns what it returns without failures.
    fn assert_read_failures(action: impl Fn(&TestDb) -> Result<Vec<DbId>, DbError>) {
        let expected = action(&diamond_on(&Arc::new(test_platform()), file)).unwrap();
        let mut failures = 0;

        for nth in 0.. {
            let platform = Arc::new(test_platform());
            let db = diamond_on(&platform, file);
            let mut results = vec![None; nth];
            results.push(Some(ErrorKind::Other));
            platform.fs().set_io_errors(FsOp::Read, NAME, results);

            let result = action(&db);

            platform.fs().clear_faults();

            if let Ok(result) = result {
                assert_eq!(result, expected, "read {nth} failed silently");
                break;
            }

            failures += 1;
        }

        assert!(failures > 0, "the action should read");
    }

    fn key_above(value: i64) -> QueryCondition {
        QueryCondition {
            logic: QueryConditionLogic::And,
            modifier: QueryConditionModifier::None,
            data: QueryConditionData::KeyValue(KeyValueComparison {
                key: "k".into(),
                value: Comparison::GreaterThan(value.into()),
            }),
        }
    }

    fn not_beyond_key_above(value: i64) -> QueryCondition {
        QueryCondition {
            modifier: QueryConditionModifier::NotBeyond,
            ..key_above(value)
        }
    }

    fn alias_ids(alias: &str) -> QueryCondition {
        QueryCondition {
            logic: QueryConditionLogic::And,
            modifier: QueryConditionModifier::None,
            data: QueryConditionData::Ids(vec![alias.into()]),
        }
    }

    fn not_beyond_edge() -> QueryCondition {
        QueryCondition {
            logic: QueryConditionLogic::And,
            modifier: QueryConditionModifier::NotBeyond,
            data: QueryConditionData::Edge,
        }
    }

    mod read_view {
        use super::*;

        mod view {
            use super::*;

            mod len {
                use super::*;

                #[test]
                fn len_committed_should_be_the_length_of_the_storage() {
                    let root =
                        Root::open(memory(&Arc::new(test_platform())), Layout::default()).unwrap();
                    let (reader, meta) = root.read().unwrap();

                    let transaction = Transaction::new(ReadView::Committed(reader), meta);

                    assert_eq!(transaction.view.len(), root.storage().len());
                }

                #[test]
                fn len_should_be_the_length_of_the_pages_on_every_backend() {
                    for backend in BACKENDS {
                        let db = diamond(backend);

                        let read = db.transaction(|t| Ok::<_, DbError>(t.view.len())).unwrap();
                        let written = db
                            .transaction_mut(|t| Ok::<_, DbError>(t.read().view.len()))
                            .unwrap();

                        assert!(0 < read);
                        assert_eq!(read, written);
                    }
                }
            }
        }
    }

    mod transaction {
        use super::*;

        mod stamp {
            use super::*;

            #[test]
            fn stamp_of_a_new_database_should_be_zero() {
                for backend in BACKENDS {
                    // GIVEN
                    let db = diamond(backend);

                    // WHEN
                    let stamp = db.transaction(|t| t.stamp());

                    // THEN
                    assert_eq!(stamp.unwrap(), 0);
                }
            }

            #[test]
            fn stamp_of_a_failed_transaction_should_fail() {
                // GIVEN
                let root =
                    Root::open(memory(&Arc::new(test_platform())), Layout::default()).unwrap();
                let (reader, _) = root.read().unwrap();
                let transaction = Transaction::failed(
                    ReadView::Committed(reader),
                    DbError::storage(DbErrorType::Poisoned, "poisoned"),
                );

                // WHEN
                let stamp = transaction.stamp();

                // THEN
                assert_eq!(stamp.unwrap_err().description, "poisoned");
            }
        }

        mod alias {
            use super::*;

            #[test]
            fn alias_missing_should_fail() {
                let db = diamond(file);

                let err = db.transaction(|t| t.alias(DbId(-1))).unwrap_err();

                assert_eq!(err.ty, DbErrorType::NotFound);
            }
        }

        mod edge_count {
            use super::*;

            #[test]
            fn edge_count_of_an_edge_should_be_zero() {
                for backend in BACKENDS {
                    let db = diamond(backend);

                    let counts = db
                        .transaction(|t| {
                            Ok::<_, DbError>((
                                t.edge_count(DbId(1), true, true).unwrap(),
                                t.edge_count(DbId(4), false, true).unwrap(),
                                t.edge_count(DbId(-1), true, true).unwrap(),
                            ))
                        })
                        .unwrap();

                    assert_eq!(counts, (2, 2, 0));
                }
            }
        }

        mod search_from {
            use super::*;

            #[test]
            fn search_from_read_failure_should_return_error() {
                for algorithm in [
                    SearchQueryAlgorithm::BreadthFirst,
                    SearchQueryAlgorithm::DepthFirst,
                    SearchQueryAlgorithm::Index,
                ] {
                    for (limit, offset) in [(0, 0), (3, 0), (0, 2), (2, 1)] {
                        for conditions in [
                            vec![key_above(1)],
                            vec![not_beyond_key_above(1)],
                            vec![not_beyond_key_above(2)],
                            vec![not_beyond_key_above(3)],
                            vec![not_beyond_edge()],
                        ] {
                            assert_read_failures(|db| {
                                db.transaction(|t| {
                                    t.search_from(DbId(1), algorithm, limit, offset, &conditions)
                                })
                            });
                        }
                    }
                }
            }

            #[test]
            fn search_from_limit_and_offset_should_slice_the_unlimited_result() {
                for backend in BACKENDS {
                    let db = diamond(backend);

                    for algorithm in [
                        SearchQueryAlgorithm::BreadthFirst,
                        SearchQueryAlgorithm::DepthFirst,
                        SearchQueryAlgorithm::Index,
                    ] {
                        let (all, sliced) = db
                            .transaction(|t| {
                                let all = t.search_from(DbId(1), algorithm, 0, 0, &[]).unwrap();
                                let mut sliced = vec![];

                                for (limit, offset) in [(0, 0), (3, 0), (0, 2), (2, 1)] {
                                    sliced.push(
                                        t.search_from(DbId(1), algorithm, limit, offset, &[])
                                            .unwrap(),
                                    );
                                }

                                Ok::<_, DbError>((all, sliced))
                            })
                            .unwrap();

                        assert_eq!(all.len(), 8, "{algorithm:?}");
                        assert_eq!(sliced[0], all);
                        assert_eq!(sliced[1], all[..3]);
                        assert_eq!(sliced[2], all[2..]);
                        assert_eq!(sliced[3], all[1..3]);
                    }
                }
            }
        }

        mod search_to {
            use super::*;

            #[test]
            fn search_to_read_failure_should_return_error() {
                for algorithm in [
                    SearchQueryAlgorithm::BreadthFirst,
                    SearchQueryAlgorithm::DepthFirst,
                ] {
                    for (limit, offset) in [(0, 0), (3, 0), (0, 2), (2, 1)] {
                        for conditions in [
                            vec![key_above(1)],
                            vec![not_beyond_key_above(1)],
                            vec![not_beyond_key_above(2)],
                            vec![not_beyond_key_above(3)],
                            vec![not_beyond_edge()],
                            vec![alias_ids("a")],
                        ] {
                            assert_read_failures(|db| {
                                db.transaction(|t| {
                                    t.search_to(DbId(4), algorithm, limit, offset, &conditions)
                                })
                            });
                        }
                    }
                }
            }
        }

        mod search_from_to {
            use super::*;

            #[test]
            fn search_from_to_converging_paths_should_visit_each_node_once() {
                for backend in BACKENDS {
                    let db = converging(backend);

                    let path = db
                        .transaction(|t| t.search_from_to(DbId(1), DbId(5), &[]))
                        .unwrap();

                    assert_eq!(path.len(), 7);
                    assert_eq!((path[0], path[6]), (DbId(1), DbId(5)));
                }
            }

            #[test]
            fn search_from_to_read_failure_should_return_error() {
                for conditions in [
                    vec![],
                    vec![key_above(1)],
                    vec![not_beyond_key_above(2)],
                    vec![alias_ids("d")],
                ] {
                    assert_read_failures(|db| {
                        db.transaction(|t| t.search_from_to(DbId(1), DbId(4), &conditions))
                    });
                }
            }
        }

        mod search_to_from {
            use super::*;

            #[test]
            fn search_to_from_converging_paths_should_run_from_origin_to_destination() {
                for backend in BACKENDS {
                    let db = converging(backend);

                    let path = db
                        .transaction(|t| t.search_to_from(DbId(1), DbId(5), &[]))
                        .unwrap();

                    assert_eq!(path.len(), 7);
                    assert_eq!((path[0], path[6]), (DbId(1), DbId(5)));
                }
            }

            #[test]
            fn search_to_from_read_failure_should_return_error() {
                for conditions in [
                    vec![],
                    vec![key_above(1)],
                    vec![not_beyond_key_above(2)],
                    vec![alias_ids("d")],
                ] {
                    assert_read_failures(|db| {
                        db.transaction(|t| t.search_to_from(DbId(1), DbId(4), &conditions))
                    });
                }
            }
        }

        mod evaluate_condition {
            use super::*;

            fn control(
                db: &TestDb,
                id: i64,
                distance: u64,
                data: QueryConditionData,
            ) -> SearchControl {
                let conditions = [QueryCondition {
                    logic: QueryConditionLogic::And,
                    modifier: QueryConditionModifier::None,
                    data,
                }];
                db.transaction(|t| {
                    t.evaluate_conditions(DbId(id), distance, &t.resolve(&conditions).unwrap())
                })
                .unwrap()
            }

            fn holds(db: &TestDb, id: i64, distance: u64, data: QueryConditionData) -> bool {
                control(db, id, distance, data).is_true()
            }

            fn condition(logic: QueryConditionLogic, data: QueryConditionData) -> QueryCondition {
                QueryCondition {
                    logic,
                    modifier: QueryConditionModifier::None,
                    data,
                }
            }

            #[test]
            fn evaluate_condition_with_unknown_or_repeated_keys_should_need_every_key() {
                let db = diamond(file);
                let keys = |keys: &[&str]| {
                    QueryConditionData::Keys(keys.iter().map(|key| (*key).into()).collect())
                };
                let unknown = QueryConditionData::KeyValue(KeyValueComparison {
                    key: "unknown".into(),
                    value: Comparison::Equal(1.into()),
                });

                assert!(holds(&db, 1, 0, keys(&["k", "k"])));
                assert!(!holds(&db, 1, 0, keys(&["k", "unknown"])));
                assert!(!holds(&db, 1, 0, keys(&["unknown", "k"])));
                assert!(!holds(&db, 1, 0, unknown));
            }

            #[test]
            fn evaluate_condition_should_match_the_element_kind_and_values() {
                for backend in BACKENDS {
                    let db = diamond(backend);

                    for id in [1, 2, 3, 4, -1, -2, -3, -4] {
                        let node = 0 < id;
                        let out =
                            u64::from(id == 1 || id == 2 || id == 3) * if id == 1 { 2 } else { 1 };
                        let into = u64::from(id != 1) * if id == 4 { 2 } else { 1 };
                        let key = 5 - id.max(0);
                        let ids = [DbId(id), DbId(3)];

                        assert_eq!(holds(&db, id, 0, QueryConditionData::Node), node);
                        assert_eq!(holds(&db, id, 0, QueryConditionData::Edge), !node);
                        assert_eq!(
                            holds(
                                &db,
                                id,
                                0,
                                QueryConditionData::EdgeCount(CountComparison::Equal(out + into))
                            ),
                            node
                        );
                        assert_eq!(
                            holds(
                                &db,
                                id,
                                0,
                                QueryConditionData::EdgeCountFrom(CountComparison::Equal(out))
                            ),
                            node
                        );
                        assert_eq!(
                            holds(
                                &db,
                                id,
                                0,
                                QueryConditionData::EdgeCountTo(CountComparison::Equal(into))
                            ),
                            node
                        );
                        assert!(holds(
                            &db,
                            id,
                            0,
                            QueryConditionData::Ids(ids.iter().map(|id| (*id).into()).collect())
                        ));
                        assert_eq!(
                            holds(&db, id, 0, QueryConditionData::Ids(vec!["c".into()])),
                            id == 3
                        );
                        assert_eq!(
                            holds(
                                &db,
                                id,
                                0,
                                QueryConditionData::KeyValue(KeyValueComparison {
                                    key: "k".into(),
                                    value: Comparison::Equal(key.into()),
                                })
                            ),
                            node
                        );
                        assert_eq!(
                            holds(&db, id, 0, QueryConditionData::Keys(vec!["k".into()])),
                            node
                        );
                        assert!(!holds(
                            &db,
                            id,
                            0,
                            QueryConditionData::Ids(vec!["missing".into()])
                        ));
                    }
                }
            }

            #[test]
            fn evaluate_condition_nested_where_should_apply_the_group() {
                let db = diamond(file);
                let group = QueryConditionData::Where(vec![
                    condition(QueryConditionLogic::And, QueryConditionData::Node),
                    condition(
                        QueryConditionLogic::And,
                        QueryConditionData::KeyValue(KeyValueComparison {
                            key: "k".into(),
                            value: Comparison::GreaterThan(2_i64.into()),
                        }),
                    ),
                ]);

                let matching = [1, 2, 3, 4, -1]
                    .into_iter()
                    .filter(|id| holds(&db, *id, 0, group.clone()))
                    .collect::<Vec<_>>();

                assert_eq!(matching, vec![1, 2]);
            }

            #[test]
            fn evaluate_condition_distance_should_compare_the_distance() {
                let db = diamond(file);

                let controls = (0..4)
                    .map(|distance| {
                        control(
                            &db,
                            1,
                            distance,
                            QueryConditionData::Distance(CountComparison::LessThanOrEqual(1)),
                        )
                    })
                    .collect::<Vec<_>>();

                assert_eq!(
                    controls,
                    vec![
                        SearchControl::Continue(true),
                        SearchControl::Continue(true),
                        SearchControl::Stop(false),
                        SearchControl::Stop(false)
                    ]
                );
            }
        }

        mod evaluate_conditions {
            use super::*;

            #[test]
            fn evaluate_conditions_should_combine_the_logic_and_modifiers() {
                let db = diamond(file);
                let node = QueryConditionData::Node;
                let leaf = QueryConditionData::EdgeCountFrom(CountComparison::Equal(0));
                let eval = |id: i64, distance: u64, conditions: Vec<QueryCondition>| {
                    db.transaction(|t| {
                        t.evaluate_conditions(DbId(id), distance, &t.resolve(&conditions).unwrap())
                    })
                    .unwrap()
                };
                let with = |logic, modifier, data: &QueryConditionData| QueryCondition {
                    logic,
                    modifier,
                    data: data.clone(),
                };

                let node_and_not_leaf = vec![
                    with(
                        QueryConditionLogic::And,
                        QueryConditionModifier::None,
                        &node,
                    ),
                    with(QueryConditionLogic::And, QueryConditionModifier::Not, &leaf),
                ];
                let edge_or_leaf = vec![
                    with(QueryConditionLogic::And, QueryConditionModifier::Not, &node),
                    with(QueryConditionLogic::Or, QueryConditionModifier::None, &leaf),
                ];
                let not_beyond = vec![with(
                    QueryConditionLogic::And,
                    QueryConditionModifier::NotBeyond,
                    &leaf,
                )];
                let beyond = vec![with(
                    QueryConditionLogic::And,
                    QueryConditionModifier::Beyond,
                    &leaf,
                )];

                assert!(eval(1, 0, node_and_not_leaf.clone()).is_true());
                assert!(!eval(4, 0, node_and_not_leaf).is_true());
                assert!(eval(-1, 0, edge_or_leaf.clone()).is_true());
                assert!(eval(4, 0, edge_or_leaf.clone()).is_true());
                assert!(!eval(1, 0, edge_or_leaf).is_true());
                assert_eq!(eval(4, 1, not_beyond.clone()), SearchControl::Stop(true));
                assert_eq!(eval(1, 1, not_beyond), SearchControl::Continue(true));
                assert_eq!(eval(1, 1, beyond.clone()), SearchControl::Stop(true));
                assert_eq!(eval(1, 0, beyond.clone()), SearchControl::Continue(true));
                assert_eq!(eval(4, 1, beyond), SearchControl::Continue(true));
                assert!(eval(1, 0, vec![]).is_true());
            }

            #[test]
            fn evaluate_conditions_should_combine_logic_left_to_right_without_precedence() {
                // GIVEN node 1 that is a node and not a leaf
                let db = diamond(file);
                let node = QueryConditionData::Node;
                let edge = QueryConditionData::Edge;
                let with = |logic, data: &QueryConditionData| QueryCondition {
                    logic,
                    modifier: QueryConditionModifier::None,
                    data: data.clone(),
                };

                // WHEN `node OR edge AND edge` is evaluated
                let or_and = vec![
                    with(QueryConditionLogic::And, &node),
                    with(QueryConditionLogic::Or, &edge),
                    with(QueryConditionLogic::And, &edge),
                ];
                // AND `node AND edge OR node` is evaluated
                let and_or = vec![
                    with(QueryConditionLogic::And, &node),
                    with(QueryConditionLogic::And, &edge),
                    with(QueryConditionLogic::Or, &node),
                ];
                let eval = |conditions: &[QueryCondition]| {
                    db.transaction(|t| {
                        t.evaluate_conditions(DbId(1), 0, &t.resolve(conditions).unwrap())
                    })
                    .unwrap()
                    .is_true()
                };

                // THEN `(node OR edge) AND edge` is false, `AND` does not bind tighter
                assert!(!eval(&or_and));
                // AND `(node AND edge) OR node` is true
                assert!(eval(&and_or));
            }
        }
    }
}
