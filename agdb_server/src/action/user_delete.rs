use super::Held;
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
        db_files: Held<P>,
    ) -> ServerResult<ClusterActionResult> {
        let dbs = db.owned_dbs(&self.user).await?;
        db_files
            .delete_user_dbs(&self.user, &dbs, async || db.remove_user(&self.user).await)
            .await?;
        Ok(ClusterActionResult::None)
    }
}
