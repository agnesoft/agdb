use super::DbPool;
use super::ServerDb;
use crate::action::Action;
use crate::action::ClusterActionResult;
use crate::error_code::ErrorCode;
use crate::server_db::ServerUser;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use agdb::DbSerialize;
use serde::Deserialize;
use serde::Serialize;

#[derive(Clone, Serialize, Deserialize, DbSerialize)]
pub(crate) struct UserAdd {
    pub(crate) user: String,
    pub(crate) password: Vec<u8>,
    pub(crate) salt: Vec<u8>,
}

impl Action for UserAdd {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        _db_pool: DbPool<P>,
    ) -> ServerResult<ClusterActionResult> {
        // WHY: a restart runs a log again when it crashed before the executed flag.
        if let Some(id) = db.find_user_id(&self.user).await? {
            let user = db.user_by_id(id).await?;

            return if user.password == self.password && user.salt == self.salt {
                Ok(ClusterActionResult::None)
            } else {
                Err(ErrorCode::UserExists.into())
            };
        }

        db.insert_user(ServerUser {
            db_id: None,
            username: self.user,
            password: self.password,
            salt: self.salt,
        })
        .await?;
        Ok(ClusterActionResult::None)
    }
}
