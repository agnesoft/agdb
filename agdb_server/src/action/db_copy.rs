use crate::server_state::ServerPlatform;
use crate::utilities::now_secs;
use agplatform::Platform;

use super::DbPool;
use super::ServerDb;
use crate::action::Action;
use crate::action::ClusterActionResult;
use crate::error_code::ErrorCode;
use crate::server_db::Database;
use crate::server_error::ServerResult;
use agdb::DbSerialize;
use agdb_api::DbKind;
use serde::Deserialize;
use serde::Serialize;

#[derive(Clone, Serialize, Deserialize, DbSerialize)]
pub(crate) struct DbCopy {
    pub(crate) owner: String,
    pub(crate) db: String,
    pub(crate) new_owner: String,
    pub(crate) new_db: String,
    pub(crate) db_type: DbKind,
}

impl Action for DbCopy {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        db_pool: DbPool<P>,
    ) -> ServerResult<ClusterActionResult> {
        let new_owner_id = db.user_id(&self.new_owner).await?;

        // WHY: a restart runs a log again when it crashed before the executed flag, copying again would undo later writes.
        if db
            .find_user_db_id(new_owner_id, &self.new_owner, &self.new_db)
            .await?
            .is_some()
        {
            return if db
                .user_db(new_owner_id, &self.new_owner, &self.new_db)
                .await?
                .db_type
                == self.db_type
            {
                Ok(ClusterActionResult::None)
            } else {
                Err(ErrorCode::DbExists.into())
            };
        }
        db_pool
            .copy_db(&self.owner, &self.db, &self.new_owner, &self.new_db)
            .await?;
        db.insert_db(
            new_owner_id,
            Database {
                db_id: None,
                db: self.new_db,
                owner: self.new_owner,
                db_type: self.db_type,
                backup: 0,
                created: now_secs(db_pool.platform.clock()),
            },
        )
        .await?;
        Ok(ClusterActionResult::None)
    }
}
