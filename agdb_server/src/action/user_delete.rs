use super::DbPool;
use super::ServerDb;
use crate::action::Action;
use crate::action::ClusterActionResult;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use agdb::DbSerialize;
use serde::Deserialize;
use serde::Serialize;

#[derive(Clone, Serialize, Deserialize, DbSerialize)]
pub(crate) struct UserDelete {
    pub(crate) user: String,
}

impl Action for UserDelete {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        db_pool: DbPool<P>,
    ) -> ServerResult<ClusterActionResult> {
        // WHY: the files go first, a crash before the records then runs it again instead of skipping it by the stamp.
        let dbs = db.owned_dbs(&self.user).await?;
        db_pool.remove_user_dbs(&self.user, &dbs).await?;
        db.remove_user(&self.user).await?;
        Ok(ClusterActionResult::None)
    }
}
