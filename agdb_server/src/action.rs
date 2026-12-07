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
use crate::db_files::AuditCopy;
use crate::db_files::DbFiles;
use crate::db_files::DbName;
use crate::db_files::Held;
use crate::db_files::locks::ALL;
use crate::db_files::locks::LockSet;
use crate::db_files::locks::Part;
use crate::db_files::write_all;
use crate::server_db::ServerDb;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use agdb::DbSerialize;
use agdb::QueryResult;
use agdb_api::DbResource;
use serde::Deserialize;
use serde::Serialize;

/// A part of the server state a committed log reads or writes.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, DbSerialize)]
pub(crate) enum Resource {
    User(String),
    /// The files of a database: the database, its backup and their audits.
    Db(DbName),
    /// The server records of a database: its node and the roles on it.
    DbMeta(DbName),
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
pub(crate) fn optional_trailing_string(bytes: &[u8]) -> Result<(String, usize), agdb::DbError> {
    if bytes.is_empty() {
        Ok((String::new(), 0))
    } else {
        <String as agdb::AgdbSerialize>::deserialize_from(bytes)
    }
}

pub(crate) trait Action: Sized {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        db_files: Held<P>,
    ) -> ServerResult<ClusterActionResult>;
}

impl std::fmt::Debug for ClusterAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl ClusterAction {
    pub(crate) async fn space_needed<P: ServerPlatform>(
        &self,
        db_files: &DbFiles<P>,
    ) -> Option<u64> {
        let (owner, db, audit) = match self {
            Self::Noop
            | Self::SaveUserToken(_)
            | Self::RemoveUserToken(_)
            | Self::RemoveUserTokens(_)
            | Self::RemoveUserTokensExcept(_)
            | Self::RemoveUserSession(_)
            | Self::RemoveAllTokens(_)
            | Self::UserDelete(_)
            | Self::DbDelete(_)
            | Self::DbRemove(_)
            | Self::DbClear(_)
            | Self::DbAuditTrim(_)
            | Self::DbUserRemove(_)
            | Self::DashboardRemove(_)
            | Self::DashboardUserRemove(_) => return None,
            Self::DbBackup(DbBackup { owner, db }) => (owner, db, Some(AuditCopy::Backup)),
            Self::DbCopy(DbCopy {
                owner,
                db,
                new_owner,
                new_db,
                ..
            }) => (
                owner,
                db,
                Some(AuditCopy::To(DbName::new(new_owner, new_db))),
            ),
            Self::DbRestore(DbRestore { owner, db })
            | Self::DbRollback(DbRollback { owner, db }) => (owner, db, Some(AuditCopy::Restore)),
            Self::DbConvert(DbConvert { owner, db, .. })
            | Self::DbOptimize(DbOptimize { owner, db }) => (owner, db, None),
            _ => return Some(0),
        };
        let audit = match audit {
            Some(copy) => db_files.audit_copy_size(owner, db, copy).await,
            None => Ok(0),
        };

        Some(db_files.db_size(owner, db).await.unwrap_or(0) + audit.unwrap_or(0))
    }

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

    pub(crate) fn access(&self) -> Access {
        let user = |name: &str| Resource::User(name.to_string());
        let db = |owner: &str, db: &str| Resource::Db(DbName::new(owner, db));
        let meta = |owner: &str, db: &str| Resource::DbMeta(DbName::new(owner, db));
        let both = |owner: &str, name: &str| vec![db(owner, name), meta(owner, name)];
        let dashboard =
            |owner: &str, name: &str| Resource::Dashboard(owner.to_string(), name.to_string());
        let access = |read: Vec<Resource>, write: Vec<Resource>| Access::Resources { read, write };
        let logout = |name: &str| {
            if name.is_empty() {
                Access::Barrier
            } else {
                access(vec![], vec![user(name)])
            }
        };

        match self {
            Self::UserAdd(a) => access(vec![], vec![user(&a.user)]),
            Self::SaveUserToken(a) => access(vec![], vec![user(&a.user)]),
            Self::RemoveUserToken(a) => logout(&a.user),
            Self::RemoveUserTokens(a) => access(vec![], vec![user(&a.user)]),
            Self::RemoveUserTokensExcept(a) => access(vec![], vec![user(&a.user)]),
            Self::RemoveUserSession(a) => logout(&a.user),
            Self::ChangePassword(a) => access(vec![], vec![user(&a.user)]),
            Self::DbAdd(a) => access(vec![user(&a.owner)], both(&a.owner, &a.db)),
            Self::DbAuditTrim(a) => access(vec![], vec![db(&a.owner, &a.db)]),
            Self::DbBackup(a) => access(vec![], both(&a.owner, &a.db)),
            Self::DbClear(a) => access(vec![], both(&a.owner, &a.db)),
            Self::DbConvert(a) => access(vec![], both(&a.owner, &a.db)),
            Self::DbCopy(a) => access(
                [both(&a.owner, &a.db), vec![user(&a.new_owner)]].concat(),
                both(&a.new_owner, &a.new_db),
            ),
            Self::DbDelete(a) => access(vec![], both(&a.owner, &a.db)),
            Self::DbRemove(a) => access(vec![], both(&a.owner, &a.db)),
            Self::DbExec(a) => access(vec![], vec![db(&a.owner, &a.db)]),
            Self::DbOptimize(a) => access(vec![], vec![db(&a.owner, &a.db)]),
            Self::DbRollback(a) => access(vec![], both(&a.owner, &a.db)),
            Self::DbRestore(a) => access(vec![meta(&a.owner, &a.db)], vec![db(&a.owner, &a.db)]),
            Self::DbRename(a) => access(
                vec![user(&a.new_owner)],
                [both(&a.owner, &a.db), both(&a.new_owner, &a.new_db)].concat(),
            ),
            Self::DbUserAdd(a) => access(vec![user(&a.user)], vec![meta(&a.owner, &a.db)]),
            Self::DbUserRemove(a) => access(vec![user(&a.user)], vec![meta(&a.owner, &a.db)]),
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

    pub(crate) async fn locks<P: ServerPlatform>(&self, db_files: &DbFiles<P>) -> LockSet {
        let name = |owner: &str, db: &str| DbName::new(owner, db);
        let set = LockSet::new();
        match self {
            Self::DbAdd(a) => set.write(&name(&a.owner, &a.db), &ALL),
            Self::DbBackup(a) => {
                let x = name(&a.owner, &a.db);
                set.read(&x, &[Part::Db, Part::Audit])
                    .write(&x, &[Part::Backup, Part::BackupAudit])
            }
            Self::DbClear(a) => {
                let x = name(&a.owner, &a.db);
                match a.resource {
                    DbResource::All => set.write(&x, &ALL),
                    DbResource::Db => set.write(&x, &[Part::Db]),
                    DbResource::Audit => set.read(&x, &[Part::Db]).write(&x, &[Part::Audit]),
                    DbResource::Backup => set
                        .read(&x, &[Part::Db])
                        .write(&x, &[Part::Backup, Part::BackupAudit]),
                }
            }
            Self::DbConvert(a) => {
                let x = name(&a.owner, &a.db);
                set.write(&x, &[Part::Db]).read(&x, &[Part::Backup])
            }
            Self::DbCopy(a) => set
                .read(&name(&a.owner, &a.db), &[Part::Db, Part::Audit])
                .write(&name(&a.new_owner, &a.new_db), &ALL),
            Self::DbDelete(a) => set.write(&name(&a.owner, &a.db), &ALL),
            Self::DbRemove(a) => set.write(&name(&a.owner, &a.db), &[Part::Db]),
            Self::DbExec(a) => {
                let x = name(&a.owner, &a.db);
                set.read(&x, &[Part::Db]).write(&x, &[Part::Audit])
            }
            Self::DbOptimize(a) => set.read(&name(&a.owner, &a.db), &[Part::Db]),
            Self::DbRollback(a) => set.write(&name(&a.owner, &a.db), &ALL),
            Self::DbRestore(a) => {
                let x = name(&a.owner, &a.db);
                set.write(&x, &[Part::Db, Part::Audit])
                    .read(&x, &[Part::Backup, Part::BackupAudit])
            }
            Self::DbRename(a) => set
                .write(&name(&a.owner, &a.db), &ALL)
                .write(&name(&a.new_owner, &a.new_db), &ALL),
            Self::DbAuditTrim(a) => {
                let x = name(&a.owner, &a.db);
                set.read(&x, &[Part::Db])
                    .write(&x, &[Part::Audit, Part::BackupAudit])
            }
            Self::UserDelete(a) => {
                let mut owned = db_files.names().await;
                owned.retain(|name| name.owner == a.user);
                write_all(&owned)
            }
            _ => set,
        }
    }

    #[cfg(test)]
    pub(crate) async fn exec_locked<P: ServerPlatform>(
        self,
        index: u64,
        db: ServerDb<P>,
        db_files: DbFiles<P>,
    ) -> ServerResult<ClusterActionResult> {
        let _changes = db_files.changes.read().await;
        let held = db_files.acquire(self.locks(&db_files).await).await;
        self.exec(index, db, &held).await
    }

    pub(crate) async fn exec<P: ServerPlatform>(
        self,
        index: u64,
        db: ServerDb<P>,
        held: &Held<P>,
    ) -> ServerResult<ClusterActionResult> {
        let (db, db_files) = (db.at(index), held.at(index));
        match self {
            ClusterAction::UserAdd(action) => action.exec(db, db_files).await,
            ClusterAction::SaveUserToken(action) => action.exec(db, db_files).await,
            ClusterAction::RemoveUserTokens(action) => action.exec(db, db_files).await,
            ClusterAction::RemoveUserTokensExcept(action) => action.exec(db, db_files).await,
            ClusterAction::RemoveUserSession(action) => action.exec(db, db_files).await,
            ClusterAction::RemoveAllTokens(action) => action.exec(db, db_files).await,
            ClusterAction::RemoveUserToken(action) => action.exec(db, db_files).await,
            ClusterAction::ChangePassword(action) => action.exec(db, db_files).await,
            ClusterAction::UserDelete(action) => action.exec(db, db_files).await,
            ClusterAction::DbAdd(action) => action.exec(db, db_files).await,
            ClusterAction::DbBackup(action) => action.exec(db, db_files).await,
            ClusterAction::DbClear(action) => action.exec(db, db_files).await,
            ClusterAction::DbConvert(action) => action.exec(db, db_files).await,
            ClusterAction::DbCopy(action) => action.exec(db, db_files).await,
            ClusterAction::DbDelete(action) => action.exec(db, db_files).await,
            ClusterAction::DbRemove(action) => action.exec(db, db_files).await,
            ClusterAction::DbExec(action) => action.exec(db, db_files).await,
            ClusterAction::DbOptimize(action) => action.exec(db, db_files).await,
            ClusterAction::DbRollback(action) => action.exec(db, db_files).await,
            ClusterAction::DbRestore(action) => action.exec(db, db_files).await,
            ClusterAction::DbRename(action) => action.exec(db, db_files).await,
            ClusterAction::DbUserAdd(action) => action.exec(db, db_files).await,
            ClusterAction::DbUserRemove(action) => action.exec(db, db_files).await,
            ClusterAction::DashboardSave(action) => action.exec(db, db_files).await,
            ClusterAction::DashboardRename(action) => action.exec(db, db_files).await,
            ClusterAction::DashboardRemove(action) => action.exec(db, db_files).await,
            ClusterAction::DashboardUserAdd(action) => action.exec(db, db_files).await,
            ClusterAction::DashboardUserRemove(action) => action.exec(db, db_files).await,
            ClusterAction::DashboardHomeSet(action) => action.exec(db, db_files).await,
            ClusterAction::DashboardPublicSet(action) => action.exec(db, db_files).await,
            ClusterAction::DbAuditTrim(action) => action.exec(db, db_files).await,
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
pub(crate) mod tests {
    use super::*;
    use agdb::AgdbSerialize;
    use agdb::QueryBuilder;
    use agdb_api::DbUserRole;

    mod resource {
        use super::*;

        #[test]
        fn resource_wire_format_should_roundtrip_and_reject_truncation() {
            for resource in [
                Resource::User("alice".into()),
                Resource::Db(DbName::new("alice", "data")),
                Resource::DbMeta(DbName::new("alice", "data")),
                Resource::Dashboard("alice".into(), "ops".into()),
            ] {
                let bytes = resource.serialize();
                assert_eq!(Resource::deserialize(&bytes).unwrap(), resource);
                for end in 0..bytes.len() {
                    assert!(Resource::deserialize(&bytes[..end]).is_err());
                }
            }
            assert!(Resource::deserialize(&[255]).is_err());
        }
    }

    pub(crate) mod cluster_action {
        use super::*;

        #[test]
        fn cluster_action_noop_should_have_a_stable_discriminant_and_touch_nothing() {
            // GIVEN
            let noop = ClusterAction::Noop;

            // WHEN
            let bytes = agdb::AgdbSerialize::serialize(&noop);
            let decoded = <ClusterAction as agdb::AgdbSerialize>::deserialize(&bytes).unwrap();

            // THEN
            assert_eq!(bytes, vec![31]);
            assert!(matches!(decoded, ClusterAction::Noop));
            assert_eq!(decoded.name(), "Noop");
            assert_eq!(decoded.access(), resources(&[], &[]));
        }

        mod space_needed {
            use super::*;
            use crate::db_files::testing::seeded;
            use agdb_api::DbKind;
            use agplatform::Fs;
            use agplatform::test_platform::test_fs::FsOp;

            #[tokio::test]
            async fn space_needed_should_count_the_db_and_the_audit_it_copies() {
                // GIVEN
                let state = seeded(DbKind::Mapped).await;
                let fs = &state.platform.fs;
                fs.create_dir_all("/data/alice/backups/db.audit").unwrap();
                fs.write("/data/alice/backups/db.audit/2026-11-30.log", [b'b'; 10])
                    .unwrap();
                let size = state.db_files.db_size("alice", "db").await.unwrap();
                let (owner, db) = ("alice".to_string(), "db".to_string());
                let actions = [
                    ClusterAction::DbRestore(DbRestore {
                        owner: owner.clone(),
                        db: db.clone(),
                    }),
                    ClusterAction::DbRollback(DbRollback {
                        owner: owner.clone(),
                        db: db.clone(),
                    }),
                    ClusterAction::DbConvert(DbConvert {
                        owner: owner.clone(),
                        db: db.clone(),
                        db_type: DbKind::File,
                    }),
                    ClusterAction::DbOptimize(DbOptimize {
                        owner: owner.clone(),
                        db: db.clone(),
                    }),
                ];

                // WHEN
                let mut needed = vec![];
                for action in &actions {
                    needed.push(action.space_needed(&state.db_files).await);
                }
                fs.set_io_error(
                    FsOp::ReadDir,
                    "/data/alice/backups/db.audit",
                    std::io::ErrorKind::PermissionDenied,
                );
                let unreadable = actions[0].space_needed(&state.db_files).await;

                // THEN
                assert_eq!(
                    needed,
                    [Some(size + 10), Some(size + 10), Some(size), Some(size)]
                );
                assert_eq!(unreadable, Some(size));
            }
        }

        mod std_fmt_debug {
            use super::*;

            #[test]
            fn fmt_should_be_the_name_without_the_secrets() {
                // GIVEN
                let action: ClusterAction = SaveUserToken {
                    user: "alice".into(),
                    new_token: "secret".into(),
                    agent: String::new(),
                    session: "session".into(),
                }
                .into();

                // WHEN
                let debug = format!("{action:?}");

                // THEN
                assert_eq!(debug, "SaveUserToken");
            }
        }

        fn resources(read: &[Resource], write: &[Resource]) -> Access {
            Access::Resources {
                read: read.to_vec(),
                write: write.to_vec(),
            }
        }

        fn actions_for_encoding() -> impl Iterator<Item = ClusterAction> {
            exec::cases().into_iter().chain([DbExec {
                owner: "alice".into(),
                db: "data".into(),
                user: "alice".into(),
                queries: agdb_api::Queries(vec![
                    QueryBuilder::insert().nodes().count(1).query().into(),
                    QueryBuilder::select().node_count().query().into(),
                ]),
            }
            .into()])
        }

        pub(crate) mod exec {
            use super::*;
            use crate::error_code::ErrorCode;
            use crate::stamp::Stamped;
            use crate::stamp::stamped;
            use agdb::QueryBuilder;
            use agplatform::Fs;
            use agplatform::test_platform::test_fs::FsOp;
            use axum::http::StatusCode;

            const INDEX: u64 = 100;

            async fn fingerprint(
                state: &crate::server_state::ServerState<agplatform::test_platform::TestPlatform>,
            ) -> String {
                let server = state
                    .server_db
                    .db
                    .exec(QueryBuilder::select().search().elements().query())
                    .expect("server database must be readable");
                let server = format!("{:?}", server.elements);
                let mut dbs = String::new();

                for db in state.server_db.dbs().await.unwrap() {
                    let content = state
                        .db_files
                        .exec(
                            &db.owner,
                            &db.db,
                            agdb_api::Queries(vec![
                                QueryBuilder::select().search().elements().query().into(),
                            ]),
                        )
                        .await
                        .expect("user database must be readable");
                    let content = format!("{:?}", content[0].elements);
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

            pub(crate) fn setup_actions() -> Vec<ClusterAction> {
                let (o, n) = ("alice".to_string(), "mydb".to_string());
                vec![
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
                        files: None,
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
                ]
            }

            pub(crate) async fn prepared()
            -> crate::server_state::ServerState<agplatform::test_platform::TestPlatform>
            {
                let state = crate::server_state::test_state().await;
                for (index, action) in (1..).zip(setup_actions()) {
                    let name = action.name();
                    action
                        .exec_locked(index, state.server_db.clone(), state.db_files.clone())
                        .await
                        .expect(name);
                }

                state
            }

            pub(crate) fn cases() -> Vec<ClusterAction> {
                let (o, n) = ("alice".to_string(), "mydb".to_string());
                vec![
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
                        files: None,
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
                    ClusterAction::Noop,
                ]
            }

            #[tokio::test]
            async fn exec_every_action_run_twice_should_leave_the_state_of_one_run() {
                // GIVEN
                let cases = cases();

                for action in cases {
                    let name = action.name();
                    let once = prepared().await;
                    let twice = prepared().await;

                    // WHEN
                    let first = action
                        .clone()
                        .exec_locked(INDEX, once.server_db.clone(), once.db_files.clone())
                        .await;
                    let _ = action
                        .clone()
                        .exec_locked(INDEX, twice.server_db.clone(), twice.db_files.clone())
                        .await;
                    let _ = action
                        .exec_locked(INDEX, twice.server_db.clone(), twice.db_files.clone())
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
            async fn exec_every_action_should_stamp_what_it_writes_with_the_index() {
                for action in cases() {
                    // GIVEN
                    let name = action.name();
                    let state = prepared().await;
                    let expected = match action.access() {
                        Access::Resources { write, .. } if write.is_empty() => Stamped::None,
                        _ => Stamped::All,
                    };

                    // WHEN
                    action
                        .clone()
                        .exec_locked(INDEX, state.server_db.clone(), state.db_files.clone())
                        .await
                        .expect(name);

                    // THEN
                    let stamped = stamped(&state.server_db, &state.db_files, INDEX, &action)
                        .await
                        .unwrap();
                    assert_eq!(stamped, expected, "{name}");
                }
            }

            #[tokio::test]
            async fn exec_metadata_write_failure_should_keep_the_state_and_allow_retry() {
                let actions = cases().into_iter().filter(|action| {
                    matches!(
                        action,
                        ClusterAction::ChangePassword(_)
                            | ClusterAction::DashboardHomeSet(_)
                            | ClusterAction::DashboardPublicSet(_)
                            | ClusterAction::DashboardRemove(_)
                            | ClusterAction::DashboardRename(_)
                            | ClusterAction::DashboardSave(_)
                            | ClusterAction::DashboardUserAdd(_)
                            | ClusterAction::DashboardUserRemove(_)
                            | ClusterAction::RemoveAllTokens(_)
                            | ClusterAction::RemoveUserSession(_)
                            | ClusterAction::RemoveUserToken(_)
                            | ClusterAction::RemoveUserTokens(_)
                            | ClusterAction::RemoveUserTokensExcept(_)
                            | ClusterAction::SaveUserToken(_)
                            | ClusterAction::UserAdd(_)
                    )
                });

                for action in actions {
                    // GIVEN
                    let state = prepared().await;
                    let before = fingerprint(&state).await;
                    let name = action.name();
                    state.platform.fs.set_io_errors(
                        FsOp::Write,
                        "/data",
                        [Some(std::io::ErrorKind::StorageFull), None],
                    );

                    // WHEN
                    let result = action
                        .clone()
                        .exec_locked(INDEX, state.server_db.clone(), state.db_files.clone())
                        .await;

                    // THEN
                    assert!(
                        matches!(result, Err(ref e) if !e.is_deterministic()),
                        "{name}: expected a storage fault"
                    );
                    assert_eq!(fingerprint(&state).await, before, "{name}");
                    assert_eq!(
                        stamped(&state.server_db, &state.db_files, INDEX, &action)
                            .await
                            .unwrap(),
                        Stamped::None,
                        "{name}"
                    );

                    // AND
                    assert!(
                        action
                            .exec_locked(INDEX, state.server_db.clone(), state.db_files.clone())
                            .await
                            .is_ok(),
                        "{name}: retry failed"
                    );
                }
            }

            fn unstamped(fingerprint: &str) -> String {
                fingerprint
                    .split("String(\"stamp\"), value: U64(")
                    .enumerate()
                    .map(|(i, part)| {
                        if i == 0 {
                            part
                        } else {
                            part.trim_start_matches(|c: char| c.is_ascii_digit())
                        }
                    })
                    .collect()
            }

            fn as_kind(action: ClusterAction, kind: agdb_api::DbKind) -> ClusterAction {
                match action {
                    ClusterAction::DbAdd(mut add) => {
                        add.db_type = kind;
                        add.into()
                    }
                    ClusterAction::DbCopy(mut copy) => {
                        copy.db_type = kind;
                        copy.into()
                    }
                    ClusterAction::DbConvert(mut convert) => {
                        convert.db_type = match kind {
                            agdb_api::DbKind::Memory => agdb_api::DbKind::Mapped,
                            agdb_api::DbKind::Mapped => agdb_api::DbKind::File,
                            agdb_api::DbKind::File => agdb_api::DbKind::Memory,
                        };
                        convert.into()
                    }
                    action => action,
                }
            }

            async fn prepared_as(
                kind: agdb_api::DbKind,
            ) -> crate::server_state::ServerState<agplatform::test_platform::TestPlatform>
            {
                let state = crate::server_state::test_state().await;
                for (index, action) in (1..).zip(setup_actions()) {
                    as_kind(action, kind)
                        .exec_locked(index, state.server_db.clone(), state.db_files.clone())
                        .await
                        .unwrap();
                }
                state
            }

            async fn exec_with_failed_file_operations(kind: agdb_api::DbKind) {
                let clears = [
                    agdb_api::DbResource::Db,
                    agdb_api::DbResource::Audit,
                    agdb_api::DbResource::Backup,
                ]
                .map(|resource| {
                    ClusterAction::from(DbClear {
                        owner: "alice".into(),
                        db: "mydb".into(),
                        resource,
                    })
                });
                let actions = cases()
                    .into_iter()
                    .chain(clears)
                    .filter(|action| {
                        matches!(
                            action,
                            ClusterAction::DbAdd(_)
                                | ClusterAction::DbAuditTrim(_)
                                | ClusterAction::DbBackup(_)
                                | ClusterAction::DbClear(_)
                                | ClusterAction::DbConvert(_)
                                | ClusterAction::DbCopy(_)
                                | ClusterAction::DbDelete(_)
                                | ClusterAction::DbExec(_)
                                | ClusterAction::DbOptimize(_)
                                | ClusterAction::DbRename(_)
                                | ClusterAction::DbRestore(_)
                                | ClusterAction::DbRollback(_)
                                | ClusterAction::UserDelete(_)
                        )
                    })
                    .map(|action| as_kind(action, kind));

                for action in actions {
                    // GIVEN
                    let name = action.name();
                    let clean = prepared_as(kind).await;
                    let before = fingerprint(&clean).await;
                    action
                        .clone()
                        .exec_locked(INDEX, clean.server_db.clone(), clean.db_files.clone())
                        .await
                        .expect(name);
                    let expected = fingerprint(&clean).await;

                    for prefix in [
                        "/data/alice",
                        "/data/bob",
                        "/data/.staging",
                        "/data/agdb_server.journal",
                    ] {
                        for op in crate::db_files::testing::FS_OPS {
                            for failing in 0..1000 {
                                let state = prepared_as(kind).await;
                                state.platform.fs.set_io_errors(
                                    op,
                                    prefix,
                                    (0..failing)
                                        .map(|_| None)
                                        .chain([Some(std::io::ErrorKind::Other)]),
                                );

                                // WHEN
                                let result = action
                                    .clone()
                                    .exec_locked(
                                        INDEX,
                                        state.server_db.clone(),
                                        state.db_files.clone(),
                                    )
                                    .await
                                    .map(|_| ());

                                // THEN
                                state.platform.fs.clear_faults();
                                let at = format!(
                                    "{kind:?} {name} {prefix} {op:?} {failing}: {result:?}"
                                );
                                state.db_files.retry_pending().await.expect(&at);
                                let after = fingerprint(&state).await;
                                assert!(
                                    unstamped(&after) == unstamped(&before)
                                        || unstamped(&after) == unstamped(&expected),
                                    "{at}"
                                );
                                assert!(
                                    crate::db_files::testing::pending_records(&state.db_files)
                                        .is_empty(),
                                    "{at}"
                                );
                                if result.is_ok() {
                                    assert_eq!(after, expected, "{at}");
                                    break;
                                }
                                assert!(!result.unwrap_err().is_deterministic(), "{at}");
                            }
                        }
                    }
                }
            }

            #[tokio::test]
            async fn exec_on_a_memory_db_with_failed_file_operations_should_keep_or_finish_and_allow_retry()
             {
                exec_with_failed_file_operations(agdb_api::DbKind::Memory).await;
            }

            #[tokio::test]
            async fn exec_on_a_mapped_db_with_failed_file_operations_should_keep_or_finish_and_allow_retry()
             {
                exec_with_failed_file_operations(agdb_api::DbKind::Mapped).await;
            }

            #[tokio::test]
            async fn exec_on_a_file_db_with_failed_file_operations_should_keep_or_finish_and_allow_retry()
             {
                exec_with_failed_file_operations(agdb_api::DbKind::File).await;
            }

            #[tokio::test]
            async fn exec_with_a_failed_catalog_query_should_surface_a_storage_fault() {
                for action in cases() {
                    // GIVEN
                    let name = action.name();
                    let mut query = 0;
                    loop {
                        let state = prepared().await;

                        // WHEN
                        let (result, failed) = crate::server_db::fail_query_after(
                            query,
                            action.clone().exec_locked(
                                INDEX,
                                state.server_db.clone(),
                                state.db_files.clone(),
                            ),
                        )
                        .await;

                        // THEN
                        if !failed {
                            result.expect(name);
                            break;
                        }
                        let error = result.err().expect(name);
                        assert!(
                            error.description.contains("injected catalog query failure"),
                            "{name} query {query}: {error:?}"
                        );
                        assert!(!error.is_deterministic());
                        query += 1;
                    }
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

                let action_copy = action.clone();

                // WHEN
                let error = reject_after_catalog_faults(&state, &action).await;

                // THEN
                assert_eq!(error.status, StatusCode::from(ErrorCode::UserExists));
                assert_eq!(
                    stamped(&state.server_db, &state.db_files, INDEX, &action_copy)
                        .await
                        .unwrap(),
                    Stamped::None
                );
            }

            #[tokio::test]
            async fn exec_db_add_of_a_db_of_another_type_should_fail_with_db_exists() {
                // GIVEN
                let state = prepared().await;
                let action: ClusterAction = DbAdd {
                    owner: "alice".into(),
                    db: "mydb".into(),
                    db_type: agdb_api::DbKind::Mapped,
                    files: None,
                }
                .into();

                let action_copy = action.clone();

                // WHEN
                let error = reject_after_catalog_faults(&state, &action).await;

                // THEN
                assert_eq!(error.status, StatusCode::from(ErrorCode::DbExists));
                assert_eq!(
                    stamped(&state.server_db, &state.db_files, INDEX, &action_copy)
                        .await
                        .unwrap(),
                    Stamped::None
                );
            }

            #[tokio::test]
            async fn exec_db_add_with_a_failed_catalog_query_should_close_the_db_and_remove_its_files()
             {
                let name = DbName::new("alice", "other");
                let mut query = 0;
                loop {
                    // GIVEN
                    let state = prepared().await;
                    let action: ClusterAction = DbAdd {
                        owner: "alice".into(),
                        db: "other".into(),
                        db_type: agdb_api::DbKind::Mapped,
                        files: None,
                    }
                    .into();

                    // WHEN
                    let (result, failed) = crate::server_db::fail_query_after(
                        query,
                        action.exec_locked(INDEX, state.server_db.clone(), state.db_files.clone()),
                    )
                    .await;

                    // THEN
                    if !failed {
                        result.unwrap();
                        assert!(state.db_files.db_stamp(&name).await.unwrap().is_some());
                        break;
                    }
                    assert!(result.is_err());
                    assert_eq!(
                        state.db_files.db_stamp(&name).await.unwrap(),
                        None,
                        "{query}"
                    );
                    assert!(
                        !state.platform.fs.exists("/data/alice/other").unwrap(),
                        "{query}"
                    );
                    query += 1;
                }
                assert!(query > 2);
            }

            #[tokio::test]
            async fn exec_db_add_over_files_unlike_the_leaders_should_fault() {
                // GIVEN
                let state = prepared().await;
                let fs = &state.platform.fs;
                fs.create_dir_all("/data/alice").unwrap();
                fs.write("/data/alice/db", "local").unwrap();
                let action: ClusterAction = DbAdd {
                    owner: "alice".into(),
                    db: "db".into(),
                    db_type: agdb_api::DbKind::Mapped,
                    files: None,
                }
                .into();

                // WHEN
                let error = action
                    .exec_locked(INDEX, state.server_db.clone(), state.db_files.clone())
                    .await
                    .err()
                    .unwrap();

                // THEN
                assert!(!error.is_deterministic());
                assert_eq!(
                    error.description,
                    "storage error: the files of alice/db differ from the leader's"
                );
                assert!(state.db_files.db_size("alice", "db").await.is_err());
                assert_eq!(fs.read("/data/alice/db").unwrap(), b"local");
            }

            #[tokio::test]
            async fn exec_db_add_with_an_invalid_name_should_fail_as_invalid() {
                // GIVEN
                let state = prepared().await;
                let action: ClusterAction = DbAdd {
                    owner: "alice".into(),
                    db: "../other".into(),
                    db_type: agdb_api::DbKind::Mapped,
                    files: None,
                }
                .into();

                // WHEN
                let error = action
                    .exec_locked(INDEX, state.server_db.clone(), state.db_files.clone())
                    .await
                    .err()
                    .unwrap();

                // THEN
                assert_eq!(error.status, StatusCode::from(ErrorCode::DbInvalid));
                assert!(crate::db_files::testing::pending_records(&state.db_files).is_empty());
            }

            #[tokio::test]
            async fn exec_db_add_over_the_files_of_a_removed_db_with_a_failed_catalog_query_should_keep_them()
             {
                let name = DbName::new("alice", "other");
                let add = |index| async move {
                    let state = prepared().await;
                    let add: ClusterAction = DbAdd {
                        owner: "alice".into(),
                        db: "other".into(),
                        db_type: agdb_api::DbKind::Mapped,
                        files: None,
                    }
                    .into();
                    add.exec_locked(index, state.server_db.clone(), state.db_files.clone())
                        .await
                        .unwrap();
                    let remove: ClusterAction = DbRemove {
                        owner: "alice".into(),
                        db: "other".into(),
                    }
                    .into();
                    remove
                        .exec_locked(index + 1, state.server_db.clone(), state.db_files.clone())
                        .await
                        .unwrap();
                    state
                };
                let mut query = 0;
                loop {
                    // GIVEN
                    let state = add(INDEX - 2).await;
                    let action: ClusterAction = DbAdd::new(
                        "alice".into(),
                        "other".into(),
                        agdb_api::DbKind::Mapped,
                        &state.db_files,
                    )
                    .await
                    .unwrap()
                    .into();

                    // WHEN
                    let (result, failed) = crate::server_db::fail_query_after(
                        query,
                        action.exec_locked(INDEX, state.server_db.clone(), state.db_files.clone()),
                    )
                    .await;

                    // THEN
                    assert!(
                        state.platform.fs.exists("/data/alice/other").unwrap(),
                        "{query}"
                    );
                    if !failed {
                        result.unwrap();
                        break;
                    }
                    assert!(result.is_err());
                    assert_eq!(
                        state.db_files.db_stamp(&name).await.unwrap(),
                        None,
                        "{query}"
                    );
                    assert!(
                        crate::db_files::testing::pending_records(&state.db_files).is_empty(),
                        "{query}"
                    );
                    query += 1;
                }
                assert!(query > 2);
            }

            #[tokio::test]
            async fn exec_db_copy_to_an_existing_database_of_another_type_should_fail_with_db_exists()
             {
                // GIVEN
                let state = prepared().await;
                let action: ClusterAction = DbCopy {
                    owner: "alice".into(),
                    db: "mydb".into(),
                    new_owner: "alice".into(),
                    new_db: "mydb".into(),
                    db_type: agdb_api::DbKind::Mapped,
                }
                .into();
                let name = DbName::new("alice", "mydb");
                let stamp = state.server_db.db_meta_stamp(&name).await.unwrap();

                // WHEN
                let error = reject_after_catalog_faults(&state, &action).await;

                // THEN
                assert_eq!(error.status, StatusCode::from(ErrorCode::DbExists));
                assert_eq!(state.server_db.db_meta_stamp(&name).await.unwrap(), stamp);
            }

            async fn reject_after_catalog_faults(
                state: &crate::server_state::ServerState<agplatform::test_platform::TestPlatform>,
                action: &ClusterAction,
            ) -> crate::server_error::ServerError {
                let name = action.name();
                let mut query = 0;
                loop {
                    let (result, failed) = crate::server_db::fail_query_after(
                        query,
                        action.clone().exec_locked(
                            INDEX,
                            state.server_db.clone(),
                            state.db_files.clone(),
                        ),
                    )
                    .await;
                    let error = result.err().expect(name);
                    if !failed {
                        assert!(query > 0);
                        return error;
                    }
                    assert!(!error.is_deterministic(), "{error:?}");
                    assert!(error.description.contains("injected catalog query failure"));
                    query += 1;
                }
            }

            #[tokio::test]
            async fn exec_with_failed_database_file_operations_should_report_the_storage_fault() {
                // GIVEN
                let (owner, db) = ("alice".to_string(), "mydb".to_string());
                let cases: [(ClusterAction, FsOp, &str); 3] = [
                    (
                        DbBackup {
                            owner: owner.clone(),
                            db: db.clone(),
                        }
                        .into(),
                        FsOp::Open,
                        "/data/.staging",
                    ),
                    (
                        DbClear {
                            owner: owner.clone(),
                            db: db.clone(),
                            resource: agdb_api::DbResource::Audit,
                        }
                        .into(),
                        FsOp::Remove,
                        "/data/alice/audit/mydb",
                    ),
                    (
                        DbConvert {
                            owner: owner.clone(),
                            db: db.clone(),
                            db_type: agdb_api::DbKind::File,
                        }
                        .into(),
                        FsOp::Open,
                        "/data/alice/mydb",
                    ),
                ];

                for (action, operation, path) in cases {
                    let state = prepared().await;
                    state.platform.fs.set_io_error(
                        operation,
                        path,
                        std::io::ErrorKind::PermissionDenied,
                    );
                    let name = action.name();

                    // WHEN
                    let error = action
                        .exec_locked(INDEX, state.server_db.clone(), state.db_files.clone())
                        .await
                        .err()
                        .expect(name);

                    // THEN
                    assert!(!error.is_deterministic(), "{name}: {error:?}");
                    assert_eq!(error.status, StatusCode::from(ErrorCode::StorageError));
                }
            }

            #[tokio::test]
            async fn exec_database_file_conflicts_should_preserve_catalog_entries() {
                // GIVEN
                let state = prepared().await;
                let owner = "alice";
                let db = "mydb";
                let target = "blocked";
                let path = crate::db_files::db_file(owner, target, &state.config);
                state.platform.fs.write(&path, b"existing file").unwrap();
                let actions = [
                    ClusterAction::from(DbCopy {
                        owner: owner.into(),
                        db: db.into(),
                        new_owner: owner.into(),
                        new_db: target.into(),
                        db_type: agdb_api::DbKind::Memory,
                    }),
                    ClusterAction::from(DbRename {
                        owner: owner.into(),
                        db: db.into(),
                        new_owner: owner.into(),
                        new_db: target.into(),
                    }),
                ];

                for action in actions {
                    // WHEN
                    let error = action
                        .exec_locked(INDEX, state.server_db.clone(), state.db_files.clone())
                        .await
                        .err()
                        .unwrap();

                    // THEN
                    assert_eq!(error.status, StatusCode::from(ErrorCode::DbExists));
                }
                let user = state.server_db.user_id(owner).await.unwrap();
                assert!(state.server_db.user_db(user, owner, db).await.is_ok());
                assert!(state.server_db.user_db(user, owner, target).await.is_err());
                assert_eq!(state.platform.fs.read(path).unwrap(), b"existing file");
            }

            #[tokio::test]
            async fn exec_restore_or_rollback_without_a_backup_should_keep_the_current_database() {
                // GIVEN
                let state = prepared().await;
                let owner = "alice";
                let db = "mydb";
                let backup = crate::db_files::db_backup_file(owner, db, &state.config);
                state.platform.fs.remove_file(backup).unwrap();
                let actions = [
                    ClusterAction::from(DbRestore {
                        owner: owner.into(),
                        db: db.into(),
                    }),
                    ClusterAction::from(DbRollback {
                        owner: owner.into(),
                        db: db.into(),
                    }),
                ];

                for action in actions {
                    // WHEN
                    let error = action
                        .exec_locked(INDEX, state.server_db.clone(), state.db_files.clone())
                        .await
                        .err()
                        .unwrap();

                    // THEN
                    assert_eq!(error.status, StatusCode::NOT_FOUND);
                    assert_eq!(error.description, "backup not found");
                }
                let queries =
                    agdb_api::Queries(vec![QueryBuilder::select().node_count().query().into()]);
                assert_eq!(
                    state.db_files.exec(owner, db, queries).await.unwrap()[0].result,
                    1
                );
            }

            #[tokio::test]
            async fn exec_db_remove_of_a_database_missing_from_the_pool_should_report_not_found() {
                // GIVEN
                let state = prepared().await;
                let mydb = DbName::new("alice", "mydb");
                state
                    .db_files
                    .acquire(crate::db_files::write_all(std::slice::from_ref(&mydb)))
                    .await
                    .remove_db(&mydb)
                    .await
                    .unwrap();

                // WHEN
                let error = ClusterAction::from(DbRemove {
                    owner: "alice".into(),
                    db: "mydb".into(),
                })
                .exec_locked(INDEX, state.server_db.clone(), state.db_files.clone())
                .await
                .err()
                .unwrap();

                // THEN
                assert_eq!(error.status, StatusCode::NOT_FOUND);
                assert!(error.description.contains("cannot remove 'alice/mydb'"));
            }

            #[tokio::test]
            async fn exec_legacy_logouts_without_a_user_should_remove_the_tokens_and_stamp_the_barrier()
             {
                // GIVEN
                let state = prepared().await;
                let db = &state.server_db;
                let user = db.user_id("alice").await.unwrap();
                db.save_token(user, "extra", "agent".into(), "extra-session".into())
                    .await
                    .unwrap();
                let user_stamp = db.user_stamp("alice").await.unwrap();
                let actions: [ClusterAction; 2] = [
                    RemoveUserToken {
                        token: "t".into(),
                        user: String::new(),
                    }
                    .into(),
                    RemoveUserSession {
                        session: "extra-session".into(),
                        user: String::new(),
                    }
                    .into(),
                ];

                for (index, action) in (INDEX..).zip(actions) {
                    // WHEN
                    action
                        .exec_locked(index, db.clone(), state.db_files.clone())
                        .await
                        .unwrap();

                    // THEN
                    assert_eq!(db.barrier_stamp().await.unwrap(), index);
                    assert_eq!(db.user_stamp("alice").await.unwrap(), user_stamp);
                }

                assert!(db.user_sessions(user).await.unwrap().is_empty());
            }
        }

        mod access {
            use super::*;

            #[test]
            fn access_every_action_should_declare_its_resources() {
                // GIVEN
                let user = |name: &str| Resource::User(name.into());
                let db = |owner: &str, db: &str| Resource::Db(DbName::new(owner, db));
                let meta = |owner: &str, db: &str| Resource::DbMeta(DbName::new(owner, db));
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
                            files: None,
                        }
                        .into(),
                        resources(
                            &[user("alice")],
                            &[db("alice", "mydb"), meta("alice", "mydb")],
                        ),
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
                        resources(&[], &[db("alice", "mydb"), meta("alice", "mydb")]),
                    ),
                    (
                        DbClear {
                            owner: o.clone(),
                            db: n.clone(),
                            resource: agdb_api::DbResource::All,
                        }
                        .into(),
                        resources(&[], &[db("alice", "mydb"), meta("alice", "mydb")]),
                    ),
                    (
                        DbConvert {
                            owner: o.clone(),
                            db: n.clone(),
                            db_type: agdb_api::DbKind::Memory,
                        }
                        .into(),
                        resources(&[], &[db("alice", "mydb"), meta("alice", "mydb")]),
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
                        resources(
                            &[db("alice", "mydb"), meta("alice", "mydb"), user("bob")],
                            &[db("bob", "copy"), meta("bob", "copy")],
                        ),
                    ),
                    (
                        DbDelete {
                            owner: o.clone(),
                            db: n.clone(),
                        }
                        .into(),
                        resources(&[], &[db("alice", "mydb"), meta("alice", "mydb")]),
                    ),
                    (
                        DbRemove {
                            owner: o.clone(),
                            db: n.clone(),
                        }
                        .into(),
                        resources(&[], &[db("alice", "mydb"), meta("alice", "mydb")]),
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
                        resources(&[], &[db("alice", "mydb"), meta("alice", "mydb")]),
                    ),
                    (
                        DbRestore {
                            owner: o.clone(),
                            db: n.clone(),
                        }
                        .into(),
                        resources(&[meta("alice", "mydb")], &[db("alice", "mydb")]),
                    ),
                    (
                        DbRename {
                            owner: o.clone(),
                            db: n.clone(),
                            new_owner: "bob".into(),
                            new_db: "other".into(),
                        }
                        .into(),
                        resources(
                            &[user("bob")],
                            &[
                                db("alice", "mydb"),
                                meta("alice", "mydb"),
                                db("bob", "other"),
                                meta("bob", "other"),
                            ],
                        ),
                    ),
                    (
                        DbUserAdd {
                            owner: o.clone(),
                            db: n.clone(),
                            user: "bob".into(),
                            db_role: DbUserRole::Read,
                        }
                        .into(),
                        resources(&[user("bob")], &[meta("alice", "mydb")]),
                    ),
                    (
                        DbUserRemove {
                            owner: o.clone(),
                            db: n.clone(),
                            user: "bob".into(),
                        }
                        .into(),
                        resources(&[user("bob")], &[meta("alice", "mydb")]),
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

        mod serialize {
            use super::*;

            fn stored_logout(variant: u8, value: &str) -> Vec<u8> {
                let mut bytes = vec![variant];
                bytes.extend(agdb::AgdbSerialize::serialize(&value.to_string()));
                bytes
            }

            #[test]
            fn serialize_json_should_use_the_binary_action_as_a_byte_array() {
                for action in actions_for_encoding() {
                    let json = serde_json::to_vec(&action).unwrap();
                    let bytes: Vec<u8> = serde_json::from_slice(&json).unwrap();

                    assert_eq!(
                        bytes,
                        agdb::AgdbSerialize::serialize(&action),
                        "{}",
                        action.name()
                    );
                }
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

        mod deserialize {
            use super::*;

            #[test]
            fn deserialize_json_should_restore_each_action() {
                for action in actions_for_encoding() {
                    let serialized = serde_json::to_vec(&action).unwrap();

                    let decoded: ClusterAction = serde_json::from_slice(&serialized).unwrap();

                    assert_eq!(decoded.name(), action.name());
                    assert_eq!(serde_json::to_vec(&decoded).unwrap(), serialized);
                }
            }

            #[test]
            fn deserialize_json_with_an_invalid_byte_array_should_fail() {
                for json in [&b"{}"[..], b"[]", b"[255]"] {
                    assert!(serde_json::from_slice::<ClusterAction>(json).is_err());
                }
            }

            #[test]
            fn deserialize_with_a_truncated_payload_should_reject_nonlegacy_prefixes() {
                // GIVEN
                for action in actions_for_encoding() {
                    let bytes = AgdbSerialize::serialize(&action);
                    let legacy_size = match &action {
                        ClusterAction::RemoveUserToken(action) => {
                            Some(1 + action.token.serialized_size() as usize)
                        }
                        ClusterAction::RemoveUserSession(action) => {
                            Some(1 + action.session.serialized_size() as usize)
                        }
                        _ => None,
                    };

                    for end in 0..bytes.len() {
                        // WHEN
                        let decoded = <ClusterAction as AgdbSerialize>::deserialize(&bytes[..end]);

                        // THEN
                        if legacy_size == Some(end) {
                            assert_eq!(decoded.unwrap().name(), action.name());
                        } else {
                            assert!(decoded.is_err(), "{} at byte {end}", action.name());
                        }
                    }
                }
            }
        }
    }
}
