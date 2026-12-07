use super::Held;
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
pub(crate) struct RemoveUserToken {
    pub(crate) token: String,
    /// The owner of the token, empty in the logs written before it was recorded.
    #[serde(default)]
    pub(crate) user: String,
}

impl Action for RemoveUserToken {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        _db_files: Held<P>,
    ) -> ServerResult<ClusterActionResult> {
        let user = if self.user.is_empty() {
            None
        } else {
            Some(db.user_id(&self.user).await?)
        };
        db.remove_token(user, &self.token).await?;

        Ok(ClusterActionResult::None)
    }
}

// WHY: `user` is serialized last and read only when present so the logs stored before it decode.
impl AgdbSerialize for RemoveUserToken {
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        AgdbSerialize::serialize_into(&self.token, bytes);
        AgdbSerialize::serialize_into(&self.user, bytes);
    }

    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        let (token, token_size) = <String as AgdbSerialize>::deserialize_from(bytes)?;
        let (user, user_size) = optional_trailing_string(&bytes[token_size..])?;
        Ok((Self { token, user }, token_size + user_size))
    }

    fn serialized_size(&self) -> u64 {
        AgdbSerialize::serialized_size(&self.token) + AgdbSerialize::serialized_size(&self.user)
    }
}
