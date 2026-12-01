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
pub(crate) struct DbAdd {
    pub(crate) owner: String,
    pub(crate) db: String,
    pub(crate) db_type: DbKind,
}

impl Action for DbAdd {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        db_pool: DbPool<P>,
    ) -> ServerResult<ClusterActionResult> {
        let owner = db.user_id(&self.owner).await?;

        // WHY: a restart runs a log again when it crashed before the executed flag, adding again would reset the db.
        if db
            .find_user_db_id(owner, &self.owner, &self.db)
            .await?
            .is_some()
        {
            return if db.user_db(owner, &self.owner, &self.db).await?.db_type == self.db_type {
                Ok(ClusterActionResult::None)
            } else {
                Err(ErrorCode::DbExists.into())
            };
        }

        let backup = db_pool.add_db(&self.owner, &self.db, self.db_type).await?;

        db.insert_db(
            owner,
            Database {
                db_id: None,
                db: self.db,
                owner: self.owner,
                db_type: self.db_type,
                backup,
                created: now_secs(db_pool.platform.clock()),
            },
        )
        .await?;

        Ok(ClusterActionResult::None)
    }
}
