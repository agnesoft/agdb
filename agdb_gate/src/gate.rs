use crate::Action;
use crate::GateError;
use crate::GateStore;
use crate::TypedAction;
use crate::Workflow;
use crate::action::RegisteredAction;
use crate::action::Typed;
use crate::node::Node;
use crate::node::nodes;
use agdb::DbKeyValue;
use agdb::DbValue;
use agdb::QueryBuilder;
use agdb::QueryResult;
use agdb::QueryType;
use agplatform::Clock;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use std::time::UNIX_EPOCH;

/// The version of the records the gate writes, see [`Gate::migrate`].
pub const SCHEMA_VERSION: u64 = 1;

pub(crate) const ROOT: &str = "gate:root";
pub(crate) const SCHEMA_KEY: &str = "gate_schema";
pub(crate) const NEXT_ID_KEY: &str = "gate_next_id";
pub(crate) const SESSION_KEY: &str = "gate_session";
pub(crate) const PROPOSAL_KEY: &str = "gate_hash";
pub(crate) const RUN_KEY: &str = "gate_run";
pub(crate) const AUDIT_KEY: &str = "gate_audit";
pub(crate) const WRITE_KEY: &str = "write";
// WHY: the field names of the stored records that queries compare, so a
// renamed field shows up here.
pub(crate) const VERSION_KEY: &str = "version";
pub(crate) const STATE_KEY: &str = "state";
pub(crate) const WORKFLOW_KEY: &str = "workflow";

/// The default time a proposal can be approved in: 30 minutes.
pub const DEFAULT_TTL: Duration = Duration::from_secs(30 * 60);

/// The default lease of an apply: 5 minutes. A claim whose lease ran out
/// (e.g. the process applying it crashed) can be taken again by the same
/// actor.
pub const DEFAULT_LEASE: Duration = Duration::from_secs(5 * 60);

/// The engine: workflow sessions, the propose and apply gate of outward
/// writes, agent runs and the audit, stored through a [`GateStore`].
///
/// Every record is a node of the store's database, reached through the
/// namespaced alias `gate:root` and the indexes `gate_session`,
/// `gate_hash`, `gate_run` and `gate_audit`, so the gate
/// can share a database with other data. Times are milliseconds since the
/// Unix epoch, read from the `clock`.
pub struct Gate<C: Clock> {
    pub(crate) store: Arc<dyn GateStore>,
    pub(crate) clock: C,
    pub(crate) actions: HashMap<String, Arc<dyn RegisteredAction>>,
    pub(crate) workflows: HashMap<String, Workflow>,
    pub(crate) ttl: Duration,
    pub(crate) lease: Duration,
}

impl<C: Clock> Gate<C> {
    /// Creates the gate over the `store`, without actions and
    /// workflows. Call [`Gate::migrate`] before using it.
    pub fn new(store: Arc<dyn GateStore>, clock: C) -> Self {
        Self {
            store,
            clock,
            actions: HashMap::new(),
            workflows: HashMap::new(),
            ttl: DEFAULT_TTL,
            lease: DEFAULT_LEASE,
        }
    }

    /// Registers the `action` under its [`Action::name`].
    pub fn with_action(mut self, action: Arc<dyn Action>) -> Self {
        self.actions
            .insert(action.name().to_string(), Arc::new(action));
        self
    }

    /// Registers the typed `action` under its [`TypedAction::NAME`].
    pub fn with_typed_action<A: TypedAction>(mut self, action: A) -> Self {
        self.actions
            .insert(A::NAME.to_string(), Arc::new(Typed(action)));
        self
    }

    /// Registers the `workflow` under its name.
    pub fn with_workflow(mut self, workflow: Workflow) -> Self {
        self.workflows.insert(workflow.name.clone(), workflow);
        self
    }

    /// Sets how long a proposal can be approved, [`DEFAULT_TTL`] by default.
    pub fn with_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    /// Sets the lease of an apply, [`DEFAULT_LEASE`] by default.
    pub fn with_lease(mut self, lease: Duration) -> Self {
        self.lease = lease;
        self
    }

    /// Creates the gate's records in the store, or checks the existing
    /// ones are of [`SCHEMA_VERSION`]. Safe to call from several processes
    /// at once.
    ///
    /// # Errors
    ///
    /// Fails if the store fails or holds records of another version.
    pub async fn migrate(&self) -> Result<(), GateError> {
        if let Some(version) = self.schema_version().await? {
            return check_version(version);
        }

        let created = self
            .store
            .exec_mut(&[
                QueryBuilder::insert()
                    .nodes()
                    .aliases(ROOT)
                    .values_uniform([(SCHEMA_KEY, SCHEMA_VERSION).into()])
                    .query()
                    .into(),
                QueryBuilder::insert().index(SESSION_KEY).query().into(),
                QueryBuilder::insert().index(PROPOSAL_KEY).query().into(),
                QueryBuilder::insert().index(RUN_KEY).query().into(),
                QueryBuilder::insert().index(AUDIT_KEY).query().into(),
            ])
            .await;

        match created {
            Ok(_) => Ok(()),
            // WHY: another process may have migrated concurrently.
            Err(error) => match self.schema_version().await? {
                Some(version) => check_version(version),
                None => Err(error.into()),
            },
        }
    }

    pub(crate) fn now(&self) -> u64 {
        self.clock
            .now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX)
    }

    pub(crate) fn later(&self, duration: Duration) -> u64 {
        let millis = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        self.now().saturating_add(millis)
    }

    pub(crate) fn action(&self, name: &str) -> Result<&dyn RegisteredAction, GateError> {
        self.actions
            .get(name)
            .map(Arc::as_ref)
            .ok_or_else(|| GateError::NotFound(format!("action '{name}'")))
    }

    pub(crate) fn workflow(&self, name: &str) -> Result<&Workflow, GateError> {
        self.workflows
            .get(name)
            .ok_or_else(|| GateError::NotFound(format!("workflow '{name}'")))
    }

    /// Adds a new write id to the `values`, so that a concurrent write of
    /// the same values is not mistaken for this write's lost response.
    pub(crate) async fn unique(
        &self,
        mut values: Vec<DbKeyValue>,
    ) -> Result<Vec<DbKeyValue>, GateError> {
        values.push((WRITE_KEY, self.next_id().await?).into());
        Ok(values)
    }

    /// Allocates a new id, in its own batch.
    pub(crate) async fn next_id(&self) -> Result<u64, GateError> {
        let results = self
            .store
            .exec_mut(&[
                QueryBuilder::insert()
                    .amend_uniform([(NEXT_ID_KEY, 1_u64).into()])
                    .ids(ROOT)
                    .query()
                    .into(),
                QueryBuilder::select()
                    .values([NEXT_ID_KEY])
                    .ids(ROOT)
                    .query()
                    .into(),
            ])
            .await?;

        first(results.into_iter().skip(1).collect())?.u64(NEXT_ID_KEY)
    }

    /// The node whose `index` key has the `value`, if any.
    pub(crate) async fn find(
        &self,
        index: &str,
        value: DbValue,
    ) -> Result<Option<Node>, GateError> {
        let results = self
            .store
            .exec(&[QueryBuilder::select()
                .search()
                .index(index)
                .value(value)
                .query()
                .into()])
            .await?;
        Ok(nodes(results).into_iter().next())
    }

    /// The nodes matching the read-only `query`.
    pub(crate) async fn select(&self, query: QueryType) -> Result<Vec<Node>, GateError> {
        Ok(nodes(self.store.exec(&[query]).await?))
    }

    /// Compare-and-set: writes the `values` to the node whose `index` key
    /// has the `id` while its `key` still has the `expected` value, and
    /// runs the `extra` queries in the same batch. Returns `false` if the
    /// value changed, so nothing was written.
    pub(crate) async fn swap(
        &self,
        index: &str,
        id: DbValue,
        key: &str,
        expected: DbValue,
        values: Vec<DbKeyValue>,
        extra: Vec<QueryType>,
    ) -> Result<bool, GateError> {
        let written = values.clone();
        let mut batch: Vec<QueryType> = vec![
            QueryBuilder::insert()
                .values(vec![values])
                .search()
                .index(index)
                .value(id.clone())
                .where_()
                .key(key)
                .value(expected.clone())
                .query()
                .into(),
        ];
        batch.extend(extra);

        match self.store.exec_mut(&batch).await {
            Ok(_) => Ok(true),
            // WHY: the values of a single row do not match the zero ids of a
            // search whose condition no longer holds, so the batch failed
            // and was rolled back; reading the node tells that apart from a
            // failing store, and from a batch that committed but whose
            // result was lost (the node then holds the written values). If
            // another write followed a lost result, it reports a conflict:
            // refusing is the safe side.
            Err(error) => match self.find(index, id).await? {
                Some(node) if holds(&node, &written) => Ok(true),
                Some(node) if node.value(key) != Some(&expected) => Ok(false),
                _ => Err(error.into()),
            },
        }
    }

    async fn schema_version(&self) -> Result<Option<u64>, GateError> {
        // WHY: the records are created in one batch with the indexes, and
        // listing the indexes does not scan a database shared with other
        // data, unlike searching for the root.
        let indexes = self
            .select(QueryBuilder::select().indexes().query().into())
            .await?;

        if indexes
            .first()
            .and_then(|node| node.value(PROPOSAL_KEY))
            .is_none()
        {
            return Ok(None);
        }

        let root = first(
            self.store
                .exec(&[QueryBuilder::select()
                    .values([SCHEMA_KEY])
                    .ids(ROOT)
                    .query()
                    .into()])
                .await?,
        )?;
        root.u64(SCHEMA_KEY).map(Some)
    }
}

fn holds(node: &Node, values: &[DbKeyValue]) -> bool {
    values
        .iter()
        .all(|kv| node.value(&kv.key.to_string()) == Some(&kv.value))
}

pub(crate) fn first(results: Vec<QueryResult>) -> Result<Node, GateError> {
    nodes(results)
        .into_iter()
        .next()
        .ok_or_else(|| GateError::Corrupt("missing result".to_string()))
}

fn check_version(version: u64) -> Result<(), GateError> {
    if version == SCHEMA_VERSION {
        Ok(())
    } else {
        Err(GateError::Invalid(format!(
            "schema version {version} is not supported, expected {SCHEMA_VERSION}"
        )))
    }
}
