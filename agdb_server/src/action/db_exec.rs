use super::Held;
use super::ServerDb;
use crate::action::Action;
use crate::action::ClusterActionResult;
use crate::db_files::DbName;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use agdb::DbSerialize;
use agdb_api::Queries;
use serde::Deserialize;
use serde::Serialize;

#[derive(Clone, Serialize, Deserialize, DbSerialize)]
pub(crate) struct DbExec {
    pub(crate) user: String,
    pub(crate) owner: String,
    pub(crate) db: String,
    pub(crate) queries: Queries,
}

impl Action for DbExec {
    async fn exec<P: ServerPlatform>(
        self,
        _db: ServerDb<P>,
        db_files: Held<P>,
    ) -> ServerResult<ClusterActionResult> {
        Ok(ClusterActionResult::QueryResults(
            db_files
                .exec_mut(
                    &DbName::new(&self.owner, &self.db),
                    &self.user,
                    self.queries,
                )
                .await?,
        ))
    }
}
