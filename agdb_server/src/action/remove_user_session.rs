use super::DbPool;
use super::ServerDb;
use crate::action::Action;
use crate::action::ClusterActionResult;
use crate::action::optional_trailing_string;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use agdb::AgdbSerialize;
use agdb::DbError;
use serde::Deserialize;
use serde::Serialize;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct RemoveUserSession {
    pub(crate) session: String,
    /// The owner of the session, empty in the logs written before it was recorded.
    #[serde(default)]
    pub(crate) user: String,
}

impl Action for RemoveUserSession {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        _db_pool: DbPool<P>,
    ) -> ServerResult<ClusterActionResult> {
        let user = if self.user.is_empty() {
            None
        } else {
            Some(db.user_id(&self.user).await?)
        };
        db.remove_session(user, self.session).await?;

        Ok(ClusterActionResult::None)
    }
}

// WHY: `user` is serialized last and read only when present so the logs stored before it decode.
impl AgdbSerialize for RemoveUserSession {
    fn serialize(&self) -> Vec<u8> {
        let mut bytes = AgdbSerialize::serialize(&self.session);
        bytes.extend(AgdbSerialize::serialize(&self.user));
        bytes
    }

    fn deserialize(bytes: &[u8]) -> Result<Self, DbError> {
        let session = <String as AgdbSerialize>::deserialize(bytes)?;
        let user =
            optional_trailing_string(&bytes[AgdbSerialize::serialized_size(&session) as usize..])?;
        Ok(Self { session, user })
    }

    fn serialized_size(&self) -> u64 {
        AgdbSerialize::serialized_size(&self.session) + AgdbSerialize::serialized_size(&self.user)
    }
}
