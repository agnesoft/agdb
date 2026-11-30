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
pub(crate) struct ChangePassword {
    pub(crate) user: String,
    pub(crate) new_password: Vec<u8>,
    pub(crate) new_salt: Vec<u8>,
}

impl Action for ChangePassword {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        _db_pool: DbPool<P>,
    ) -> ServerResult<ClusterActionResult> {
        let mut user = db.user(&self.user).await?;
        user.password = self.new_password;
        user.salt = self.new_salt;
        db.save_user(user).await?;

        Ok(ClusterActionResult::None)
    }
}
