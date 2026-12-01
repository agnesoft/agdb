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
pub(crate) struct SaveUserToken {
    pub(crate) user: String,
    pub(crate) new_token: String,
    pub(crate) agent: String,
    pub(crate) session: String,
}

impl Action for SaveUserToken {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        _db_pool: DbPool<P>,
    ) -> ServerResult<ClusterActionResult> {
        // WHY: a restart runs a log again when it crashed before the executed flag.
        if db.find_token_id(&self.new_token).await?.is_some() {
            return Ok(ClusterActionResult::None);
        }

        let user_id = db.user_id(&self.user).await?;
        db.save_token(user_id, &self.new_token, self.agent, self.session)
            .await?;

        Ok(ClusterActionResult::None)
    }
}
