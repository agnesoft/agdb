use crate::Gate;
use crate::GateError;
use crate::StepState;
use crate::canonical::hash;
use crate::gate::AUDIT_KEY;
use crate::node::Node;
use agdb::DbKeyValue;
use agdb::DbType;
use agdb::QueryBuilder;
use agplatform::Clock;
use serde::Serialize;
use serde_json::Value;

/// The record of one step outcome of an apply. It holds hashes of the
/// request and the output instead of their bodies (only the output's `url`
/// is kept), so it can be kept if you purge the session content.
/// Consumers can mirror it into their own audit log.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AuditEntry {
    /// The hash of the proposal.
    pub proposal: String,
    /// The step's name.
    pub step: String,
    /// The proposal's operation.
    pub op: String,
    /// The proposal's target.
    pub target: String,
    /// Who applied it.
    pub actor: String,
    /// The hash of the filled request that was sent.
    pub request_hash: String,
    /// The hash of the output, empty without one.
    pub output_hash: String,
    /// The step's state after the outcome.
    pub status: StepState,
    /// The `url` field of the output, empty without one.
    pub url: String,
    /// When it happened.
    pub at: u64,
}

/// An [`AuditEntry`] as stored, with its position among the proposal's
/// entries.
#[derive(DbType)]
struct StoredAuditEntry {
    // WHY: the key of the audit index, `AUDIT_KEY`.
    #[agdb(rename = "gate_audit")]
    proposal: String,
    index: u64,
    step: String,
    op: String,
    target: String,
    actor: String,
    request_hash: String,
    output_hash: String,
    status: String,
    url: String,
    at: u64,
}

impl AuditEntry {
    pub(crate) fn new(
        proposal: &crate::Proposal,
        step: &str,
        actor: &str,
        request: &Value,
        status: StepState,
        output: &Value,
        at: u64,
    ) -> Self {
        Self {
            proposal: proposal.hash.clone(),
            step: step.to_string(),
            op: proposal.op.clone(),
            target: proposal.target.clone(),
            actor: actor.to_string(),
            request_hash: hash(request),
            output_hash: if output.is_null() {
                String::new()
            } else {
                hash(output)
            },
            status,
            url: output
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            at,
        }
    }

    pub(crate) fn values(&self, index: u64) -> Vec<DbKeyValue> {
        StoredAuditEntry {
            proposal: self.proposal.clone(),
            index,
            step: self.step.clone(),
            op: self.op.clone(),
            target: self.target.clone(),
            actor: self.actor.clone(),
            request_hash: self.request_hash.clone(),
            output_hash: self.output_hash.clone(),
            status: self.status.as_str().to_string(),
            url: self.url.clone(),
            at: self.at,
        }
        .to_db_values()
    }

    fn from_node(node: &Node) -> Result<(u64, Self), GateError> {
        let stored: StoredAuditEntry = node.record()?;
        Ok((
            stored.index,
            Self {
                proposal: stored.proposal,
                step: stored.step,
                op: stored.op,
                target: stored.target,
                actor: stored.actor,
                request_hash: stored.request_hash,
                output_hash: stored.output_hash,
                status: StepState::parse(&stored.status)?,
                url: stored.url,
                at: stored.at,
            },
        ))
    }
}

impl<C: Clock> Gate<C> {
    /// The audit entries of the proposal `hash`, oldest first.
    ///
    /// # Errors
    ///
    /// Fails if the store fails or a record cannot be read.
    pub async fn audit(&self, hash: &str) -> Result<Vec<AuditEntry>, GateError> {
        let mut entries = self
            .select(
                QueryBuilder::select()
                    .search()
                    .index(AUDIT_KEY)
                    .value(hash)
                    .query()
                    .into(),
            )
            .await?
            .iter()
            .map(AuditEntry::from_node)
            .collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|(index, entry)| (*index, entry.at));
        Ok(entries.into_iter().map(|(_, entry)| entry).collect())
    }
}
