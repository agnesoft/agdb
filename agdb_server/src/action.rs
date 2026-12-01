pub(crate) mod change_password;
pub(crate) mod dashboard_home_set;
pub(crate) mod dashboard_public_set;
pub(crate) mod dashboard_remove;
pub(crate) mod dashboard_rename;
pub(crate) mod dashboard_save;
pub(crate) mod dashboard_user_add;
pub(crate) mod dashboard_user_remove;
pub(crate) mod db_add;
pub(crate) mod db_audit_trim;
pub(crate) mod db_backup;
pub(crate) mod db_clear;
pub(crate) mod db_convert;
pub(crate) mod db_copy;
pub(crate) mod db_delete;
pub(crate) mod db_exec;
pub(crate) mod db_optimize;
pub(crate) mod db_remove;
pub(crate) mod db_rename;
pub(crate) mod db_restore;
pub(crate) mod db_rollback;
pub(crate) mod db_user_add;
pub(crate) mod db_user_remove;
pub(crate) mod remove_all_tokens;
pub(crate) mod remove_user_session;
pub(crate) mod remove_user_token;
pub(crate) mod remove_user_tokens;
pub(crate) mod remove_user_tokens_except;
pub(crate) mod save_user_token;
pub(crate) mod user_add;
pub(crate) mod user_delete;

use crate::action::change_password::ChangePassword;
use crate::action::dashboard_home_set::DashboardHomeSet;
use crate::action::dashboard_public_set::DashboardPublicSet;
use crate::action::dashboard_remove::DashboardRemove;
use crate::action::dashboard_rename::DashboardRename;
use crate::action::dashboard_save::DashboardSave;
use crate::action::dashboard_user_add::DashboardUserAdd;
use crate::action::dashboard_user_remove::DashboardUserRemove;
use crate::action::db_add::DbAdd;
use crate::action::db_audit_trim::DbAuditTrim;
use crate::action::db_backup::DbBackup;
use crate::action::db_clear::DbClear;
use crate::action::db_convert::DbConvert;
use crate::action::db_copy::DbCopy;
use crate::action::db_delete::DbDelete;
use crate::action::db_exec::DbExec;
use crate::action::db_optimize::DbOptimize;
use crate::action::db_remove::DbRemove;
use crate::action::db_rename::DbRename;
use crate::action::db_restore::DbRestore;
use crate::action::db_rollback::DbRollback;
use crate::action::db_user_add::DbUserAdd;
use crate::action::db_user_remove::DbUserRemove;
use crate::action::remove_all_tokens::RemoveAllTokens;
use crate::action::remove_user_session::RemoveUserSession;
use crate::action::remove_user_token::RemoveUserToken;
use crate::action::remove_user_tokens::RemoveUserTokens;
use crate::action::remove_user_tokens_except::RemoveUserTokensExcept;
use crate::action::save_user_token::SaveUserToken;
use crate::action::user_add::UserAdd;
use crate::action::user_delete::UserDelete;
use crate::db_pool::DbName;
use crate::db_pool::DbPool;
use crate::server_db::ServerDb;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use agdb::DbSerialize;
use agdb::QueryResult;
use serde::Deserialize;
use serde::Serialize;

/// A part of the server state a committed log reads or writes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Resource {
    User(String),
    Db(DbName),
    Dashboard(String, String),
}

/// What a committed log touches. A log waits for the earlier logs that write
/// a resource it reads or writes, or that read a resource it writes. A barrier
/// waits for all earlier logs and all later logs wait for it.
#[derive(Debug, PartialEq)]
pub(crate) enum Access {
    Resources {
        read: Vec<Resource>,
        write: Vec<Resource>,
    },
    Barrier,
}

pub(crate) enum ResyncTarget<'a> {
    UserDb(&'a str, &'a str),
    ServerDb,
}

impl ResyncTarget<'_> {
    /// The access of a resync: its own db, or the whole server state for the server db.
    pub(crate) fn access(&self) -> Access {
        match self {
            Self::UserDb(owner, db) => Access::Resources {
                read: vec![],
                write: vec![Resource::Db(DbName::new(owner, db))],
            },
            Self::ServerDb => Access::Barrier,
        }
    }
}

/// How much of the effect of a log a per-db snapshot of a resync target holds.
#[derive(Debug, PartialEq)]
pub(crate) enum Share {
    None,
    All,
    Part,
}

#[derive(Clone, DbSerialize)]
pub(crate) enum ClusterAction {
    UserAdd(UserAdd),
    SaveUserToken(SaveUserToken),
    RemoveUserToken(RemoveUserToken),
    RemoveUserTokens(RemoveUserTokens),
    RemoveUserTokensExcept(RemoveUserTokensExcept),
    RemoveUserSession(RemoveUserSession),
    RemoveAllTokens(RemoveAllTokens),
    ChangePassword(ChangePassword),
    UserDelete(UserDelete),
    DbAdd(DbAdd),
    DbBackup(DbBackup),
    DbClear(DbClear),
    DbConvert(DbConvert),
    DbCopy(DbCopy),
    DbDelete(DbDelete),
    DbRemove(DbRemove),
    DbExec(DbExec),
    DbOptimize(DbOptimize),
    DbRollback(DbRollback),
    DbRestore(DbRestore),
    DbRename(DbRename),
    DbUserAdd(DbUserAdd),
    DbUserRemove(DbUserRemove),
    DashboardSave(DashboardSave),
    DashboardRename(DashboardRename),
    DashboardRemove(DashboardRemove),
    DbAuditTrim(DbAuditTrim),
    DashboardUserAdd(DashboardUserAdd),
    DashboardUserRemove(DashboardUserRemove),
    DashboardHomeSet(DashboardHomeSet),
    DashboardPublicSet(DashboardPublicSet),
    /// Appended by a new leader to commit the earlier-term logs, executes as nothing.
    Noop,
}

pub(crate) enum ClusterActionResult {
    None,
    QueryResults(Vec<QueryResult>),
}

impl ClusterActionResult {
    pub(crate) fn summary(&self) -> String {
        match self {
            Self::None => String::new(),
            Self::QueryResults(r) => format!("{} result(s)", r.len()),
        }
    }
}

/// Decodes a string appended to an action after its logs were already stored:
/// empty when the stored log ends before it.
pub(crate) fn optional_trailing_string(bytes: &[u8]) -> Result<String, agdb::DbError> {
    if bytes.is_empty() {
        Ok(String::new())
    } else {
        <String as agdb::AgdbSerialize>::deserialize(bytes)
    }
}

pub(crate) trait Action: Sized {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        db_pool: DbPool<P>,
    ) -> ServerResult<ClusterActionResult>;
}

impl ClusterAction {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::UserAdd(_) => "UserAdd",
            Self::SaveUserToken(_) => "SaveUserToken",
            Self::RemoveUserToken(_) => "RemoveUserToken",
            Self::RemoveUserTokens(_) => "RemoveUserTokens",
            Self::RemoveUserTokensExcept(_) => "RemoveUserTokensExcept",
            Self::RemoveUserSession(_) => "RemoveUserSession",
            Self::RemoveAllTokens(_) => "RemoveAllTokens",
            Self::ChangePassword(_) => "ChangePassword",
            Self::UserDelete(_) => "UserDelete",
            Self::DbAdd(_) => "DbAdd",
            Self::DbBackup(_) => "DbBackup",
            Self::DbClear(_) => "DbClear",
            Self::DbConvert(_) => "DbConvert",
            Self::DbCopy(_) => "DbCopy",
            Self::DbDelete(_) => "DbDelete",
            Self::DbRemove(_) => "DbRemove",
            Self::DbExec(_) => "DbExec",
            Self::DbOptimize(_) => "DbOptimize",
            Self::DbRollback(_) => "DbRollback",
            Self::DbRestore(_) => "DbRestore",
            Self::DbRename(_) => "DbRename",
            Self::DbUserAdd(_) => "DbUserAdd",
            Self::DbUserRemove(_) => "DbUserRemove",
            Self::DashboardSave(_) => "DashboardSave",
            Self::DashboardRename(_) => "DashboardRename",
            Self::DashboardRemove(_) => "DashboardRemove",
            Self::DashboardUserAdd(_) => "DashboardUserAdd",
            Self::DashboardUserRemove(_) => "DashboardUserRemove",
            Self::DashboardHomeSet(_) => "DashboardHomeSet",
            Self::DashboardPublicSet(_) => "DashboardPublicSet",
            Self::DbAuditTrim(_) => "DbAuditTrim",
            Self::Noop => "Noop",
        }
    }

    // WHY: a log the snapshot holds is skipped, one it does not runs, one it holds only in part cannot be either.
    pub(crate) fn snapshot_share(&self, target: &ResyncTarget) -> Share {
        let server_db = matches!(target, ResyncTarget::ServerDb);
        let files = |owner: &str, db: &str| matches!(target, ResyncTarget::UserDb(o, d) if *o == owner && *d == db);
        let only = |held: bool| if held { Share::All } else { Share::None };
        let both = |held: bool| if held { Share::Part } else { Share::None };

        match self {
            Self::DbExec(a) => only(files(&a.owner, &a.db)),
            Self::DbAuditTrim(a) => only(files(&a.owner, &a.db)),
            Self::DbOptimize(a) => only(files(&a.owner, &a.db)),
            Self::UserAdd(_)
            | Self::SaveUserToken(_)
            | Self::RemoveUserToken(_)
            | Self::RemoveUserTokens(_)
            | Self::RemoveUserTokensExcept(_)
            | Self::RemoveUserSession(_)
            | Self::RemoveAllTokens(_)
            | Self::ChangePassword(_)
            | Self::DbUserAdd(_)
            | Self::DbUserRemove(_)
            | Self::DashboardSave(_)
            | Self::DashboardRename(_)
            | Self::DashboardRemove(_)
            | Self::DashboardUserAdd(_)
            | Self::DashboardUserRemove(_)
            | Self::DashboardHomeSet(_)
            | Self::DashboardPublicSet(_) => only(server_db),
            Self::DbAdd(a) => both(server_db || files(&a.owner, &a.db)),
            Self::DbBackup(a) => both(server_db || files(&a.owner, &a.db)),
            Self::DbClear(a) => both(server_db || files(&a.owner, &a.db)),
            Self::DbConvert(a) => both(server_db || files(&a.owner, &a.db)),
            Self::DbDelete(a) => both(server_db || files(&a.owner, &a.db)),
            Self::DbRemove(a) => both(server_db || files(&a.owner, &a.db)),
            Self::DbRollback(a) => both(server_db || files(&a.owner, &a.db)),
            Self::DbRestore(a) => both(server_db || files(&a.owner, &a.db)),
            Self::DbCopy(a) => {
                both(server_db || files(&a.owner, &a.db) || files(&a.new_owner, &a.new_db))
            }
            Self::DbRename(a) => {
                both(server_db || files(&a.owner, &a.db) || files(&a.new_owner, &a.new_db))
            }
            Self::UserDelete(_) => Share::Part,
            Self::Noop => Share::None,
        }
    }

    pub(crate) fn resync_targets(&self) -> Vec<ResyncTarget<'_>> {
        match self {
            Self::DbAdd(a) => vec![ResyncTarget::UserDb(&a.owner, &a.db)],
            Self::DbBackup(a) => vec![ResyncTarget::UserDb(&a.owner, &a.db)],
            Self::DbClear(a) => vec![ResyncTarget::UserDb(&a.owner, &a.db)],
            Self::DbConvert(a) => vec![ResyncTarget::UserDb(&a.owner, &a.db)],
            Self::DbCopy(a) => vec![
                ResyncTarget::UserDb(&a.owner, &a.db),
                ResyncTarget::UserDb(&a.new_owner, &a.new_db),
            ],
            Self::DbDelete(a) => vec![ResyncTarget::UserDb(&a.owner, &a.db)],
            Self::DbRemove(a) => vec![ResyncTarget::UserDb(&a.owner, &a.db)],
            Self::DbExec(a) => vec![ResyncTarget::UserDb(&a.owner, &a.db)],
            Self::DbOptimize(a) => vec![ResyncTarget::UserDb(&a.owner, &a.db)],
            Self::DbRollback(a) => vec![ResyncTarget::UserDb(&a.owner, &a.db)],
            Self::DbRestore(a) => vec![ResyncTarget::UserDb(&a.owner, &a.db)],
            Self::DbRename(a) => vec![
                ResyncTarget::UserDb(&a.owner, &a.db),
                ResyncTarget::UserDb(&a.new_owner, &a.new_db),
            ],
            Self::DbUserAdd(a) => vec![ResyncTarget::UserDb(&a.owner, &a.db)],
            Self::DbUserRemove(a) => vec![ResyncTarget::UserDb(&a.owner, &a.db)],
            Self::DbAuditTrim(a) => vec![ResyncTarget::UserDb(&a.owner, &a.db)],
            Self::UserAdd(_)
            | Self::SaveUserToken(_)
            | Self::RemoveUserToken(_)
            | Self::RemoveUserTokens(_)
            | Self::RemoveUserTokensExcept(_)
            | Self::RemoveUserSession(_)
            | Self::RemoveAllTokens(_)
            | Self::ChangePassword(_)
            | Self::UserDelete(_)
            | Self::DashboardSave(_)
            | Self::DashboardRename(_)
            | Self::DashboardRemove(_)
            | Self::DashboardUserAdd(_)
            | Self::DashboardUserRemove(_)
            | Self::DashboardHomeSet(_)
            | Self::DashboardPublicSet(_) => vec![ResyncTarget::ServerDb],
            Self::Noop => vec![],
        }
    }

    pub(crate) fn access(&self) -> Access {
        let user = |name: &str| Resource::User(name.to_string());
        let db = |owner: &str, db: &str| Resource::Db(DbName::new(owner, db));
        let dashboard =
            |owner: &str, name: &str| Resource::Dashboard(owner.to_string(), name.to_string());
        let access = |read: Vec<Resource>, write: Vec<Resource>| Access::Resources { read, write };
        // WHY: the logouts stored before the user was recorded do not name it.
        let logout = |name: &str| {
            if name.is_empty() {
                Access::Barrier
            } else {
                access(vec![], vec![user(name)])
            }
        };

        // WHY: logs that share no written resource run in any order, so every state a log reads or
        // writes must belong to a listed resource, otherwise the nodes could end up different. A user
        // is read only where it might not exist yet: a log on an existing database or dashboard runs
        // after the log that created it and the user cannot be deleted in between (barrier).
        match self {
            Self::UserAdd(a) => access(vec![], vec![user(&a.user)]),
            Self::SaveUserToken(a) => access(vec![], vec![user(&a.user)]),
            Self::RemoveUserToken(a) => logout(&a.user),
            Self::RemoveUserTokens(a) => access(vec![], vec![user(&a.user)]),
            Self::RemoveUserTokensExcept(a) => access(vec![], vec![user(&a.user)]),
            Self::RemoveUserSession(a) => logout(&a.user),
            Self::ChangePassword(a) => access(vec![], vec![user(&a.user)]),
            Self::DbAdd(a) => access(vec![user(&a.owner)], vec![db(&a.owner, &a.db)]),
            Self::DbAuditTrim(a) => access(vec![], vec![db(&a.owner, &a.db)]),
            Self::DbBackup(a) => access(vec![], vec![db(&a.owner, &a.db)]),
            Self::DbClear(a) => access(vec![], vec![db(&a.owner, &a.db)]),
            Self::DbConvert(a) => access(vec![], vec![db(&a.owner, &a.db)]),
            Self::DbCopy(a) => access(
                vec![db(&a.owner, &a.db), user(&a.new_owner)],
                vec![db(&a.new_owner, &a.new_db)],
            ),
            Self::DbDelete(a) => access(vec![], vec![db(&a.owner, &a.db)]),
            Self::DbRemove(a) => access(vec![], vec![db(&a.owner, &a.db)]),
            Self::DbExec(a) => access(vec![], vec![db(&a.owner, &a.db)]),
            Self::DbOptimize(a) => access(vec![], vec![db(&a.owner, &a.db)]),
            Self::DbRollback(a) => access(vec![], vec![db(&a.owner, &a.db)]),
            Self::DbRestore(a) => access(vec![], vec![db(&a.owner, &a.db)]),
            Self::DbRename(a) => access(
                vec![user(&a.new_owner)],
                vec![db(&a.owner, &a.db), db(&a.new_owner, &a.new_db)],
            ),
            Self::DbUserAdd(a) => access(vec![user(&a.user)], vec![db(&a.owner, &a.db)]),
            Self::DbUserRemove(a) => access(vec![user(&a.user)], vec![db(&a.owner, &a.db)]),
            Self::DashboardSave(a) => access(
                if a.create {
                    vec![user(&a.owner)]
                } else {
                    vec![]
                },
                vec![dashboard(&a.owner, &a.name)],
            ),
            Self::DashboardRename(a) => access(
                vec![],
                vec![
                    dashboard(&a.owner, &a.name),
                    dashboard(&a.owner, &a.new_name),
                ],
            ),
            // WHY: removing a dashboard also removes the home edges of its users, removals of an
            // edge commute and the only log adding one (DashboardHomeSet) reads the dashboard.
            Self::DashboardRemove(a) => access(vec![], vec![dashboard(&a.owner, &a.name)]),
            Self::DashboardUserAdd(a) => {
                access(vec![user(&a.user)], vec![dashboard(&a.owner, &a.name)])
            }
            Self::DashboardUserRemove(a) => {
                access(vec![user(&a.user)], vec![dashboard(&a.owner, &a.name)])
            }
            Self::DashboardHomeSet(a) => access(
                a.dashboard
                    .iter()
                    .map(|(owner, name)| dashboard(owner, name))
                    .collect(),
                vec![user(&a.user)],
            ),
            Self::DashboardPublicSet(a) => access(vec![], vec![dashboard(&a.owner, &a.name)]),
            Self::RemoveAllTokens(_) | Self::UserDelete(_) => Access::Barrier,
            Self::Noop => access(vec![], vec![]),
        }
    }

    pub(crate) async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        db_pool: DbPool<P>,
    ) -> ServerResult<ClusterActionResult> {
        match self {
            ClusterAction::UserAdd(action) => action.exec(db, db_pool).await,
            ClusterAction::SaveUserToken(action) => action.exec(db, db_pool).await,
            ClusterAction::RemoveUserTokens(action) => action.exec(db, db_pool).await,
            ClusterAction::RemoveUserTokensExcept(action) => action.exec(db, db_pool).await,
            ClusterAction::RemoveUserSession(action) => action.exec(db, db_pool).await,
            ClusterAction::RemoveAllTokens(action) => action.exec(db, db_pool).await,
            ClusterAction::RemoveUserToken(action) => action.exec(db, db_pool).await,
            ClusterAction::ChangePassword(action) => action.exec(db, db_pool).await,
            ClusterAction::UserDelete(action) => action.exec(db, db_pool).await,
            ClusterAction::DbAdd(action) => action.exec(db, db_pool).await,
            ClusterAction::DbBackup(action) => action.exec(db, db_pool).await,
            ClusterAction::DbClear(action) => action.exec(db, db_pool).await,
            ClusterAction::DbConvert(action) => action.exec(db, db_pool).await,
            ClusterAction::DbCopy(action) => action.exec(db, db_pool).await,
            ClusterAction::DbDelete(action) => action.exec(db, db_pool).await,
            ClusterAction::DbRemove(action) => action.exec(db, db_pool).await,
            ClusterAction::DbExec(action) => action.exec(db, db_pool).await,
            ClusterAction::DbOptimize(action) => action.exec(db, db_pool).await,
            ClusterAction::DbRollback(action) => action.exec(db, db_pool).await,
            ClusterAction::DbRestore(action) => action.exec(db, db_pool).await,
            ClusterAction::DbRename(action) => action.exec(db, db_pool).await,
            ClusterAction::DbUserAdd(action) => action.exec(db, db_pool).await,
            ClusterAction::DbUserRemove(action) => action.exec(db, db_pool).await,
            ClusterAction::DashboardSave(action) => action.exec(db, db_pool).await,
            ClusterAction::DashboardRename(action) => action.exec(db, db_pool).await,
            ClusterAction::DashboardRemove(action) => action.exec(db, db_pool).await,
            ClusterAction::DashboardUserAdd(action) => action.exec(db, db_pool).await,
            ClusterAction::DashboardUserRemove(action) => action.exec(db, db_pool).await,
            ClusterAction::DashboardHomeSet(action) => action.exec(db, db_pool).await,
            ClusterAction::DashboardPublicSet(action) => action.exec(db, db_pool).await,
            ClusterAction::DbAuditTrim(action) => action.exec(db, db_pool).await,
            ClusterAction::Noop => Ok(ClusterActionResult::None),
        }
    }
}

impl From<UserAdd> for ClusterAction {
    fn from(value: UserAdd) -> Self {
        ClusterAction::UserAdd(value)
    }
}

impl From<SaveUserToken> for ClusterAction {
    fn from(value: SaveUserToken) -> Self {
        ClusterAction::SaveUserToken(value)
    }
}

impl From<RemoveUserTokens> for ClusterAction {
    fn from(value: RemoveUserTokens) -> Self {
        ClusterAction::RemoveUserTokens(value)
    }
}

impl From<RemoveUserToken> for ClusterAction {
    fn from(value: RemoveUserToken) -> Self {
        ClusterAction::RemoveUserToken(value)
    }
}

impl From<RemoveUserTokensExcept> for ClusterAction {
    fn from(value: RemoveUserTokensExcept) -> Self {
        ClusterAction::RemoveUserTokensExcept(value)
    }
}

impl From<RemoveUserSession> for ClusterAction {
    fn from(value: RemoveUserSession) -> Self {
        ClusterAction::RemoveUserSession(value)
    }
}

impl From<RemoveAllTokens> for ClusterAction {
    fn from(value: RemoveAllTokens) -> Self {
        ClusterAction::RemoveAllTokens(value)
    }
}

impl From<ChangePassword> for ClusterAction {
    fn from(value: ChangePassword) -> Self {
        ClusterAction::ChangePassword(value)
    }
}

impl From<UserDelete> for ClusterAction {
    fn from(value: UserDelete) -> Self {
        ClusterAction::UserDelete(value)
    }
}

impl From<DbAdd> for ClusterAction {
    fn from(value: DbAdd) -> Self {
        ClusterAction::DbAdd(value)
    }
}

impl From<DbBackup> for ClusterAction {
    fn from(value: DbBackup) -> Self {
        ClusterAction::DbBackup(value)
    }
}

impl From<DbClear> for ClusterAction {
    fn from(value: DbClear) -> Self {
        ClusterAction::DbClear(value)
    }
}

impl From<DbConvert> for ClusterAction {
    fn from(value: DbConvert) -> Self {
        ClusterAction::DbConvert(value)
    }
}

impl From<DbCopy> for ClusterAction {
    fn from(value: DbCopy) -> Self {
        ClusterAction::DbCopy(value)
    }
}

impl From<DbDelete> for ClusterAction {
    fn from(value: DbDelete) -> Self {
        ClusterAction::DbDelete(value)
    }
}

impl From<DbRemove> for ClusterAction {
    fn from(value: DbRemove) -> Self {
        ClusterAction::DbRemove(value)
    }
}

impl From<DbExec> for ClusterAction {
    fn from(value: DbExec) -> Self {
        ClusterAction::DbExec(value)
    }
}

impl From<DbOptimize> for ClusterAction {
    fn from(value: DbOptimize) -> Self {
        ClusterAction::DbOptimize(value)
    }
}

impl From<DbRollback> for ClusterAction {
    fn from(value: DbRollback) -> Self {
        ClusterAction::DbRollback(value)
    }
}

impl From<DbRestore> for ClusterAction {
    fn from(value: DbRestore) -> Self {
        ClusterAction::DbRestore(value)
    }
}

impl From<DbRename> for ClusterAction {
    fn from(value: DbRename) -> Self {
        ClusterAction::DbRename(value)
    }
}

impl From<DbUserAdd> for ClusterAction {
    fn from(value: DbUserAdd) -> Self {
        ClusterAction::DbUserAdd(value)
    }
}

impl From<DbUserRemove> for ClusterAction {
    fn from(value: DbUserRemove) -> Self {
        ClusterAction::DbUserRemove(value)
    }
}

impl From<DashboardSave> for ClusterAction {
    fn from(value: DashboardSave) -> Self {
        ClusterAction::DashboardSave(value)
    }
}

impl From<DashboardRename> for ClusterAction {
    fn from(value: DashboardRename) -> Self {
        ClusterAction::DashboardRename(value)
    }
}

impl From<DashboardRemove> for ClusterAction {
    fn from(value: DashboardRemove) -> Self {
        ClusterAction::DashboardRemove(value)
    }
}

impl From<DashboardUserAdd> for ClusterAction {
    fn from(value: DashboardUserAdd) -> Self {
        ClusterAction::DashboardUserAdd(value)
    }
}

impl From<DashboardUserRemove> for ClusterAction {
    fn from(value: DashboardUserRemove) -> Self {
        ClusterAction::DashboardUserRemove(value)
    }
}

impl From<DashboardHomeSet> for ClusterAction {
    fn from(value: DashboardHomeSet) -> Self {
        ClusterAction::DashboardHomeSet(value)
    }
}

impl From<DashboardPublicSet> for ClusterAction {
    fn from(value: DashboardPublicSet) -> Self {
        ClusterAction::DashboardPublicSet(value)
    }
}

impl From<DbAuditTrim> for ClusterAction {
    fn from(value: DbAuditTrim) -> Self {
        ClusterAction::DbAuditTrim(value)
    }
}

impl Serialize for ClusterAction {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_bytes(&agdb::AgdbSerialize::serialize(self))
    }
}

impl<'de> Deserialize<'de> for ClusterAction {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let bytes = Vec::<u8>::deserialize(deserializer)?;
        agdb::AgdbSerialize::deserialize(&bytes).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agdb_api::DbUserRole;

    mod cluster_action {
        use super::*;

        mod resync_targets {
            use super::*;

            #[test]
            fn resync_targets_user_db_action_should_return_the_user_db() {
                let action = ClusterAction::DbAdd(DbAdd {
                    owner: "alice".into(),
                    db: "mydb".into(),
                    db_type: agdb_api::DbKind::Memory,
                });
                let targets = action.resync_targets();
                assert_eq!(targets.len(), 1);
                assert!(matches!(targets[0], ResyncTarget::UserDb("alice", "mydb")));
            }

            #[test]
            fn resync_targets_server_db_action_should_return_the_server_db() {
                let action = ClusterAction::UserAdd(UserAdd {
                    user: "bob".into(),
                    password: vec![1, 2, 3],
                    salt: vec![4, 5, 6],
                });
                let targets = action.resync_targets();
                assert_eq!(targets.len(), 1);
                assert!(matches!(targets[0], ResyncTarget::ServerDb));
            }

            #[test]
            fn resync_targets_rename_should_return_both_names() {
                let action = ClusterAction::DbRename(DbRename {
                    owner: "alice".into(),
                    db: "old_name".into(),
                    new_owner: "bob".into(),
                    new_db: "new_name".into(),
                });
                let targets = action.resync_targets();
                assert_eq!(targets.len(), 2);
                assert!(matches!(
                    targets[0],
                    ResyncTarget::UserDb("alice", "old_name")
                ));
                assert!(matches!(
                    targets[1],
                    ResyncTarget::UserDb("bob", "new_name")
                ));
            }

            #[test]
            fn resync_targets_copy_should_return_both_names() {
                let action = ClusterAction::DbCopy(DbCopy {
                    owner: "alice".into(),
                    db: "source".into(),
                    new_owner: "bob".into(),
                    new_db: "destination".into(),
                    db_type: agdb_api::DbKind::Memory,
                });
                let targets = action.resync_targets();
                assert_eq!(targets.len(), 2);
                assert!(matches!(
                    targets[0],
                    ResyncTarget::UserDb("alice", "source")
                ));
                assert!(matches!(
                    targets[1],
                    ResyncTarget::UserDb("bob", "destination")
                ));
            }

            #[test]
            fn resync_targets_server_db_variants_should_return_the_server_db() {
                let cases: Vec<ClusterAction> = vec![
                    ClusterAction::ChangePassword(ChangePassword {
                        user: "u".into(),
                        new_password: vec![],
                        new_salt: vec![],
                    }),
                    ClusterAction::RemoveUserToken(RemoveUserToken {
                        token: "tok".into(),
                        user: "u".into(),
                    }),
                    ClusterAction::RemoveUserSession(RemoveUserSession {
                        session: "ses".into(),
                        user: "u".into(),
                    }),
                    ClusterAction::RemoveAllTokens(RemoveAllTokens {}),
                    ClusterAction::UserDelete(UserDelete { user: "u".into() }),
                    ClusterAction::DashboardSave(DashboardSave {
                        owner: "u".into(),
                        name: "d".into(),
                        config: "{}".into(),
                        create: false,
                        updated: 0,
                    }),
                    ClusterAction::DashboardRename(DashboardRename {
                        owner: "u".into(),
                        name: "d".into(),
                        new_name: "e".into(),
                        updated: 0,
                    }),
                    ClusterAction::DashboardRemove(DashboardRemove {
                        owner: "u".into(),
                        name: "d".into(),
                    }),
                    ClusterAction::DashboardUserAdd(DashboardUserAdd {
                        owner: "u".into(),
                        name: "d".into(),
                        user: "v".into(),
                        role: DbUserRole::Read,
                    }),
                    ClusterAction::DashboardUserRemove(DashboardUserRemove {
                        owner: "u".into(),
                        name: "d".into(),
                        user: "v".into(),
                    }),
                    ClusterAction::DashboardHomeSet(DashboardHomeSet {
                        user: "v".into(),
                        dashboard: Some(("u".into(), "d".into())),
                    }),
                    ClusterAction::DashboardPublicSet(DashboardPublicSet {
                        owner: "u".into(),
                        name: "d".into(),
                        public: true,
                    }),
                ];
                for (i, action) in cases.into_iter().enumerate() {
                    let targets = action.resync_targets();
                    assert_eq!(targets.len(), 1, "case {i}: expected exactly one target");
                    assert!(
                        matches!(targets[0], ResyncTarget::ServerDb),
                        "case {i}: expected ServerDb"
                    );
                }
            }
        }

        fn resources(read: &[Resource], write: &[Resource]) -> Access {
            Access::Resources {
                read: read.to_vec(),
                write: write.to_vec(),
            }
        }

        mod exec {
            use super::*;
            use crate::error_code::ErrorCode;
            use agdb::QueryBuilder;
            use axum::http::StatusCode;

            async fn fingerprint(
                state: &crate::server_state::ServerState<agplatform::test_platform::TestPlatform>,
            ) -> String {
                let server = state
                    .server_db
                    .db
                    .exec(QueryBuilder::select().search().elements().query())
                    .map(|r| format!("{:?}", r.elements))
                    .unwrap_or_else(|e| format!("{e:?}"));
                let mut dbs = String::new();

                for db in state.server_db.dbs().await.unwrap() {
                    let content = state
                        .db_pool
                        .exec(
                            &db.owner,
                            &db.db,
                            agdb_api::Queries(vec![
                                QueryBuilder::select().search().elements().query().into(),
                            ]),
                        )
                        .await
                        .map(|r| format!("{:?}", r[0].elements))
                        .unwrap_or_else(|e| format!("{e:?}"));
                    dbs.push_str(&format!("{}/{}: {content}\n", db.owner, db.db));
                }

                let server = server
                    .split("DbKeyValue")
                    .map(|part| {
                        let secret = part.contains("String(\"password\")")
                            || part.contains("String(\"salt\")");
                        if secret && part.contains(", ") && part.contains("Bytes([") {
                            " masked"
                        } else {
                            part
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("DbKeyValue");
                format!("{server}\n{dbs}")
            }

            async fn prepared()
            -> crate::server_state::ServerState<agplatform::test_platform::TestPlatform>
            {
                let state = crate::server_state::test_state().await;
                let (o, n) = ("alice".to_string(), "mydb".to_string());
                let setup: Vec<ClusterAction> = vec![
                    UserAdd {
                        user: o.clone(),
                        password: vec![1],
                        salt: vec![2],
                    }
                    .into(),
                    UserAdd {
                        user: "bob".into(),
                        password: vec![1],
                        salt: vec![2],
                    }
                    .into(),
                    UserAdd {
                        user: "carol".into(),
                        password: vec![1],
                        salt: vec![2],
                    }
                    .into(),
                    DbAdd {
                        owner: o.clone(),
                        db: n.clone(),
                        db_type: agdb_api::DbKind::Memory,
                    }
                    .into(),
                    DbExec {
                        user: o.clone(),
                        owner: o.clone(),
                        db: n.clone(),
                        queries: agdb_api::Queries(vec![
                            QueryBuilder::insert().nodes().count(1).query().into(),
                        ]),
                    }
                    .into(),
                    DbUserAdd {
                        owner: o.clone(),
                        db: n.clone(),
                        user: "bob".into(),
                        db_role: DbUserRole::Read,
                    }
                    .into(),
                    DashboardSave {
                        owner: o.clone(),
                        name: "dash".into(),
                        config: "{}".into(),
                        create: true,
                        updated: 0,
                    }
                    .into(),
                    DashboardUserAdd {
                        owner: o.clone(),
                        name: "dash".into(),
                        user: "bob".into(),
                        role: DbUserRole::Read,
                    }
                    .into(),
                    SaveUserToken {
                        user: o.clone(),
                        new_token: "t".into(),
                        agent: String::new(),
                        session: "s".into(),
                    }
                    .into(),
                    DbBackup {
                        owner: o.clone(),
                        db: n.clone(),
                    }
                    .into(),
                ];

                for action in setup {
                    let name = action.name();
                    action
                        .exec(state.server_db.clone(), state.db_pool.clone())
                        .await
                        .unwrap_or_else(|e| panic!("setup {name}: {e:?}"));
                }

                state
            }

            #[tokio::test]
            async fn exec_every_action_run_twice_should_leave_the_state_of_one_run() {
                // GIVEN
                let (o, n) = ("alice".to_string(), "mydb".to_string());
                // WHY: a crash between the effect and the executed flag runs the log again on restart. DbExec is not in the list, a restart finds it started and resyncs its db instead.
                let cases: Vec<ClusterAction> = vec![
                    UserAdd {
                        user: "dave".into(),
                        password: vec![1],
                        salt: vec![2],
                    }
                    .into(),
                    SaveUserToken {
                        user: o.clone(),
                        new_token: "t2".into(),
                        agent: String::new(),
                        session: "s2".into(),
                    }
                    .into(),
                    RemoveUserToken {
                        token: "t".into(),
                        user: o.clone(),
                    }
                    .into(),
                    RemoveUserTokens { user: o.clone() }.into(),
                    RemoveUserTokensExcept {
                        user: o.clone(),
                        token: "t".into(),
                    }
                    .into(),
                    RemoveUserSession {
                        session: "s".into(),
                        user: o.clone(),
                    }
                    .into(),
                    ChangePassword {
                        user: o.clone(),
                        new_password: vec![3],
                        new_salt: vec![4],
                    }
                    .into(),
                    DbAdd {
                        owner: o.clone(),
                        db: "other".into(),
                        db_type: agdb_api::DbKind::Memory,
                    }
                    .into(),
                    DbAuditTrim {
                        owner: o.clone(),
                        db: n.clone(),
                        first_day: 0,
                    }
                    .into(),
                    DbBackup {
                        owner: o.clone(),
                        db: n.clone(),
                    }
                    .into(),
                    DbClear {
                        owner: o.clone(),
                        db: n.clone(),
                        resource: agdb_api::DbResource::All,
                    }
                    .into(),
                    DbConvert {
                        owner: o.clone(),
                        db: n.clone(),
                        db_type: agdb_api::DbKind::Mapped,
                    }
                    .into(),
                    DbCopy {
                        owner: o.clone(),
                        db: n.clone(),
                        new_owner: "bob".into(),
                        new_db: "copy".into(),
                        db_type: agdb_api::DbKind::Memory,
                    }
                    .into(),
                    DbDelete {
                        owner: o.clone(),
                        db: n.clone(),
                    }
                    .into(),
                    DbRemove {
                        owner: o.clone(),
                        db: n.clone(),
                    }
                    .into(),
                    DbOptimize {
                        owner: o.clone(),
                        db: n.clone(),
                    }
                    .into(),
                    DbRollback {
                        owner: o.clone(),
                        db: n.clone(),
                    }
                    .into(),
                    DbRestore {
                        owner: o.clone(),
                        db: n.clone(),
                    }
                    .into(),
                    DbRename {
                        owner: o.clone(),
                        db: n.clone(),
                        new_owner: "bob".into(),
                        new_db: "other".into(),
                    }
                    .into(),
                    DbUserAdd {
                        owner: o.clone(),
                        db: n.clone(),
                        user: "carol".into(),
                        db_role: DbUserRole::Read,
                    }
                    .into(),
                    DbUserRemove {
                        owner: o.clone(),
                        db: n.clone(),
                        user: "bob".into(),
                    }
                    .into(),
                    DashboardSave {
                        owner: o.clone(),
                        name: "dash2".into(),
                        config: "{}".into(),
                        create: true,
                        updated: 0,
                    }
                    .into(),
                    DashboardSave {
                        owner: o.clone(),
                        name: "dash".into(),
                        config: "{\"a\":1}".into(),
                        create: false,
                        updated: 5,
                    }
                    .into(),
                    DashboardRename {
                        owner: o.clone(),
                        name: "dash".into(),
                        new_name: "new".into(),
                        updated: 0,
                    }
                    .into(),
                    DashboardRemove {
                        owner: o.clone(),
                        name: "dash".into(),
                    }
                    .into(),
                    DashboardUserAdd {
                        owner: o.clone(),
                        name: "dash".into(),
                        user: "carol".into(),
                        role: DbUserRole::Read,
                    }
                    .into(),
                    DashboardUserRemove {
                        owner: o.clone(),
                        name: "dash".into(),
                        user: "bob".into(),
                    }
                    .into(),
                    DashboardHomeSet {
                        user: "bob".into(),
                        dashboard: Some((o.clone(), "dash".into())),
                    }
                    .into(),
                    DashboardHomeSet {
                        user: "bob".into(),
                        dashboard: None,
                    }
                    .into(),
                    DashboardPublicSet {
                        owner: o.clone(),
                        name: "dash".into(),
                        public: true,
                    }
                    .into(),
                    RemoveAllTokens {}.into(),
                    UserDelete { user: "bob".into() }.into(),
                ];

                for action in cases {
                    let name = action.name();
                    let once = prepared().await;
                    let twice = prepared().await;

                    // WHEN
                    let first = action
                        .clone()
                        .exec(once.server_db.clone(), once.db_pool.clone())
                        .await;
                    let _ = action
                        .clone()
                        .exec(twice.server_db.clone(), twice.db_pool.clone())
                        .await;
                    let _ = action
                        .exec(twice.server_db.clone(), twice.db_pool.clone())
                        .await;

                    // THEN
                    assert!(first.as_ref().err().is_none(), "{name}: {:?}", first.err());
                    assert_eq!(
                        fingerprint(&once).await,
                        fingerprint(&twice).await,
                        "{name}"
                    );
                }
            }

            #[tokio::test]
            async fn exec_user_add_of_a_user_with_another_password_should_fail_with_user_exists() {
                // GIVEN
                let state = prepared().await;
                let action: ClusterAction = UserAdd {
                    user: "bob".into(),
                    password: vec![9],
                    salt: vec![2],
                }
                .into();

                // WHEN
                let error = action
                    .exec(state.server_db.clone(), state.db_pool.clone())
                    .await
                    .err()
                    .unwrap();

                // THEN
                assert_eq!(error.status, StatusCode::from(ErrorCode::UserExists));
            }

            #[tokio::test]
            async fn exec_db_add_of_a_db_of_another_type_should_fail_with_db_exists() {
                // GIVEN
                let state = prepared().await;
                let action: ClusterAction = DbAdd {
                    owner: "alice".into(),
                    db: "mydb".into(),
                    db_type: agdb_api::DbKind::Mapped,
                }
                .into();

                // WHEN
                let error = action
                    .exec(state.server_db.clone(), state.db_pool.clone())
                    .await
                    .err()
                    .unwrap();

                // THEN
                assert_eq!(error.status, StatusCode::from(ErrorCode::DbExists));
            }
        }

        mod access {
            use super::*;

            #[test]
            fn access_every_action_should_declare_its_resources() {
                // GIVEN
                let user = |name: &str| Resource::User(name.into());
                let db = |owner: &str, db: &str| Resource::Db(DbName::new(owner, db));
                let dash = |owner: &str, name: &str| Resource::Dashboard(owner.into(), name.into());
                let (o, n) = ("alice".to_string(), "mydb".to_string());
                let cases: Vec<(ClusterAction, Access)> = vec![
                    (
                        UserAdd {
                            user: o.clone(),
                            password: vec![],
                            salt: vec![],
                        }
                        .into(),
                        resources(&[], &[user("alice")]),
                    ),
                    (
                        SaveUserToken {
                            user: o.clone(),
                            new_token: "t".into(),
                            agent: String::new(),
                            session: "s".into(),
                        }
                        .into(),
                        resources(&[], &[user("alice")]),
                    ),
                    (
                        RemoveUserToken {
                            token: "t".into(),
                            user: o.clone(),
                        }
                        .into(),
                        resources(&[], &[user("alice")]),
                    ),
                    (
                        RemoveUserTokens { user: o.clone() }.into(),
                        resources(&[], &[user("alice")]),
                    ),
                    (
                        RemoveUserTokensExcept {
                            user: o.clone(),
                            token: "t".into(),
                        }
                        .into(),
                        resources(&[], &[user("alice")]),
                    ),
                    (
                        RemoveUserSession {
                            session: "s".into(),
                            user: o.clone(),
                        }
                        .into(),
                        resources(&[], &[user("alice")]),
                    ),
                    (
                        ChangePassword {
                            user: o.clone(),
                            new_password: vec![],
                            new_salt: vec![],
                        }
                        .into(),
                        resources(&[], &[user("alice")]),
                    ),
                    (
                        DbAdd {
                            owner: o.clone(),
                            db: n.clone(),
                            db_type: agdb_api::DbKind::Memory,
                        }
                        .into(),
                        resources(&[user("alice")], &[db("alice", "mydb")]),
                    ),
                    (
                        DbAuditTrim {
                            owner: o.clone(),
                            db: n.clone(),
                            first_day: 0,
                        }
                        .into(),
                        resources(&[], &[db("alice", "mydb")]),
                    ),
                    (
                        DbBackup {
                            owner: o.clone(),
                            db: n.clone(),
                        }
                        .into(),
                        resources(&[], &[db("alice", "mydb")]),
                    ),
                    (
                        DbClear {
                            owner: o.clone(),
                            db: n.clone(),
                            resource: agdb_api::DbResource::All,
                        }
                        .into(),
                        resources(&[], &[db("alice", "mydb")]),
                    ),
                    (
                        DbConvert {
                            owner: o.clone(),
                            db: n.clone(),
                            db_type: agdb_api::DbKind::Memory,
                        }
                        .into(),
                        resources(&[], &[db("alice", "mydb")]),
                    ),
                    (
                        DbCopy {
                            owner: o.clone(),
                            db: n.clone(),
                            new_owner: "bob".into(),
                            new_db: "copy".into(),
                            db_type: agdb_api::DbKind::Memory,
                        }
                        .into(),
                        resources(&[db("alice", "mydb"), user("bob")], &[db("bob", "copy")]),
                    ),
                    (
                        DbDelete {
                            owner: o.clone(),
                            db: n.clone(),
                        }
                        .into(),
                        resources(&[], &[db("alice", "mydb")]),
                    ),
                    (
                        DbRemove {
                            owner: o.clone(),
                            db: n.clone(),
                        }
                        .into(),
                        resources(&[], &[db("alice", "mydb")]),
                    ),
                    (
                        DbExec {
                            user: "bob".into(),
                            owner: o.clone(),
                            db: n.clone(),
                            queries: agdb_api::Queries(vec![]),
                        }
                        .into(),
                        resources(&[], &[db("alice", "mydb")]),
                    ),
                    (
                        DbOptimize {
                            owner: o.clone(),
                            db: n.clone(),
                        }
                        .into(),
                        resources(&[], &[db("alice", "mydb")]),
                    ),
                    (
                        DbRollback {
                            owner: o.clone(),
                            db: n.clone(),
                        }
                        .into(),
                        resources(&[], &[db("alice", "mydb")]),
                    ),
                    (
                        DbRestore {
                            owner: o.clone(),
                            db: n.clone(),
                        }
                        .into(),
                        resources(&[], &[db("alice", "mydb")]),
                    ),
                    (
                        DbRename {
                            owner: o.clone(),
                            db: n.clone(),
                            new_owner: "bob".into(),
                            new_db: "other".into(),
                        }
                        .into(),
                        resources(&[user("bob")], &[db("alice", "mydb"), db("bob", "other")]),
                    ),
                    (
                        DbUserAdd {
                            owner: o.clone(),
                            db: n.clone(),
                            user: "bob".into(),
                            db_role: DbUserRole::Read,
                        }
                        .into(),
                        resources(&[user("bob")], &[db("alice", "mydb")]),
                    ),
                    (
                        DbUserRemove {
                            owner: o.clone(),
                            db: n.clone(),
                            user: "bob".into(),
                        }
                        .into(),
                        resources(&[user("bob")], &[db("alice", "mydb")]),
                    ),
                    (
                        DashboardSave {
                            owner: o.clone(),
                            name: "dash".into(),
                            config: "{}".into(),
                            create: true,
                            updated: 0,
                        }
                        .into(),
                        resources(&[user("alice")], &[dash("alice", "dash")]),
                    ),
                    (
                        DashboardSave {
                            owner: o.clone(),
                            name: "dash".into(),
                            config: "{}".into(),
                            create: false,
                            updated: 0,
                        }
                        .into(),
                        resources(&[], &[dash("alice", "dash")]),
                    ),
                    (
                        DashboardRename {
                            owner: o.clone(),
                            name: "dash".into(),
                            new_name: "new".into(),
                            updated: 0,
                        }
                        .into(),
                        resources(&[], &[dash("alice", "dash"), dash("alice", "new")]),
                    ),
                    (
                        DashboardRemove {
                            owner: o.clone(),
                            name: "dash".into(),
                        }
                        .into(),
                        resources(&[], &[dash("alice", "dash")]),
                    ),
                    (
                        DashboardUserAdd {
                            owner: o.clone(),
                            name: "dash".into(),
                            user: "bob".into(),
                            role: DbUserRole::Read,
                        }
                        .into(),
                        resources(&[user("bob")], &[dash("alice", "dash")]),
                    ),
                    (
                        DashboardUserRemove {
                            owner: o.clone(),
                            name: "dash".into(),
                            user: "bob".into(),
                        }
                        .into(),
                        resources(&[user("bob")], &[dash("alice", "dash")]),
                    ),
                    (
                        DashboardHomeSet {
                            user: "bob".into(),
                            dashboard: Some((o.clone(), "dash".into())),
                        }
                        .into(),
                        resources(&[dash("alice", "dash")], &[user("bob")]),
                    ),
                    (
                        DashboardHomeSet {
                            user: "bob".into(),
                            dashboard: None,
                        }
                        .into(),
                        resources(&[], &[user("bob")]),
                    ),
                    (
                        DashboardPublicSet {
                            owner: o.clone(),
                            name: "dash".into(),
                            public: false,
                        }
                        .into(),
                        resources(&[], &[dash("alice", "dash")]),
                    ),
                    (RemoveAllTokens {}.into(), Access::Barrier),
                    (UserDelete { user: o.clone() }.into(), Access::Barrier),
                    (
                        RemoveUserToken {
                            token: "t".into(),
                            user: String::new(),
                        }
                        .into(),
                        Access::Barrier,
                    ),
                    (
                        RemoveUserSession {
                            session: "s".into(),
                            user: String::new(),
                        }
                        .into(),
                        Access::Barrier,
                    ),
                ];

                for (action, expected) in cases {
                    // WHEN
                    let access = action.access();

                    // THEN
                    assert_eq!(access, expected, "{}", action.name());
                }
            }
        }

        #[test]
        fn noop_is_the_last_variant_and_touches_nothing() {
            // GIVEN
            let noop = ClusterAction::Noop;

            // WHEN
            let bytes = agdb::AgdbSerialize::serialize(&noop);
            let decoded = <ClusterAction as agdb::AgdbSerialize>::deserialize(&bytes).unwrap();

            // THEN
            assert_eq!(bytes, vec![31]);
            assert!(matches!(decoded, ClusterAction::Noop));
            assert_eq!(decoded.name(), "Noop");
            assert!(decoded.resync_targets().is_empty());
            assert_eq!(decoded.access(), resources(&[], &[]));
        }

        mod serialize {
            use super::*;

            // WHY: a logout stored before the user was recorded is its variant index and its only string.
            fn stored_logout(variant: u8, value: &str) -> Vec<u8> {
                let mut bytes = vec![variant];
                bytes.extend(agdb::AgdbSerialize::serialize(&value.to_string()));
                bytes
            }

            #[test]
            fn serialize_stored_logouts_without_user_should_decode_as_barriers() {
                // GIVEN
                let token = stored_logout(2, "tok");
                let session = stored_logout(5, "ses");

                // WHEN
                let token = <ClusterAction as agdb::AgdbSerialize>::deserialize(&token).unwrap();
                let session =
                    <ClusterAction as agdb::AgdbSerialize>::deserialize(&session).unwrap();

                // THEN
                assert!(
                    matches!(&token, ClusterAction::RemoveUserToken(a) if a.token == "tok" && a.user.is_empty())
                );
                assert!(
                    matches!(&session, ClusterAction::RemoveUserSession(a) if a.session == "ses" && a.user.is_empty())
                );
                assert_eq!(token.access(), Access::Barrier);
                assert_eq!(session.access(), Access::Barrier);
            }

            #[test]
            fn serialize_logouts_in_a_batch_should_roundtrip() {
                // GIVEN
                let actions: Vec<ClusterAction> = vec![
                    RemoveUserToken {
                        token: "a".into(),
                        user: "alice".into(),
                    }
                    .into(),
                    RemoveUserSession {
                        session: "b".into(),
                        user: "alice".into(),
                    }
                    .into(),
                    RemoveUserToken {
                        token: "c".into(),
                        user: String::new(),
                    }
                    .into(),
                    RemoveUserTokens { user: "bob".into() }.into(),
                ];
                let bytes = agdb::AgdbSerialize::serialize(&actions);

                // WHEN
                let decoded =
                    <Vec<ClusterAction> as agdb::AgdbSerialize>::deserialize(&bytes).unwrap();

                // THEN
                assert_eq!(
                    decoded.iter().map(|a| a.name()).collect::<Vec<_>>(),
                    actions.iter().map(|a| a.name()).collect::<Vec<_>>()
                );
                assert_eq!(agdb::AgdbSerialize::serialize(&decoded), bytes);
                assert_eq!(
                    bytes.len() as u64,
                    agdb::AgdbSerialize::serialized_size(&actions)
                );
            }
        }
    }
}
