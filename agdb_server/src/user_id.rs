use crate::config::Config;
use crate::server_error::ServerError;
use crate::server_state::ServerPlatform;
use crate::server_state::ServerState;
use crate::utilities;
use agdb::DbId;
use axum::RequestPartsExt;
use axum::extract::FromRef;
use axum::extract::FromRequestParts;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum_extra::TypedHeader;
use axum_extra::headers::Authorization;
use axum_extra::headers::authorization::Bearer;
use std::sync::Arc;
use std::sync::atomic::AtomicI64;
use std::sync::atomic::Ordering;

#[derive(Clone, Default)]
pub(crate) struct UserSlot(Arc<AtomicI64>);

impl UserSlot {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn fill(&self, id: DbId) {
        self.0.store(id.0, Ordering::Relaxed);
    }

    pub(crate) fn get(&self) -> Option<DbId> {
        match self.0.load(Ordering::Relaxed) {
            0 => None,
            id => Some(DbId(id)),
        }
    }
}

fn fill_slot(parts: &Parts, id: DbId) {
    if let Some(slot) = parts.extensions.get::<UserSlot>() {
        slot.fill(id);
    }
}

pub(crate) struct UserId(pub(crate) DbId);

#[derive(Default)]
pub(crate) struct UserToken(pub(crate) String);

pub(crate) struct AdminId();

pub(crate) struct ClusterId();

#[derive(Default)]
pub(crate) struct UserName(pub(crate) String);

#[derive(Default)]
pub(crate) struct UserAgent(pub(crate) String);

impl<P: ServerPlatform> FromRequestParts<ServerState<P>> for UserToken {
    type Rejection = ServerError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ServerState<P>,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer(parts).await?;
        let id = state
            .server_db
            .user_id_from_token(&token)
            .await
            .map_err(rejected)?;
        fill_slot(parts, id);
        Ok(Self(token))
    }
}

impl<P: ServerPlatform> FromRequestParts<ServerState<P>> for UserName {
    type Rejection = ServerError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ServerState<P>,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer(parts).await?;
        let server_db = &state.server_db;
        let id = server_db
            .user_id_from_token(&token)
            .await
            .map_err(rejected)?;
        fill_slot(parts, id);
        Ok(UserName(server_db.user_name(id).await?))
    }
}

impl<S: Sync + Send> FromRequestParts<S> for UserAgent
where
    S: Send + Sync,
{
    type Rejection = ServerError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let value = parts
            .headers
            .get(axum::http::header::USER_AGENT)
            .and_then(|header| header.to_str().ok())
            .unwrap_or("");

        Ok(Self(value.to_string()))
    }
}

impl<P: ServerPlatform> FromRequestParts<ServerState<P>> for UserId {
    type Rejection = ServerError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ServerState<P>,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer(parts).await?;
        let id = state
            .server_db
            .user_id_from_token(&token)
            .await
            .map_err(rejected)?;
        fill_slot(parts, id);
        Ok(Self(id))
    }
}

impl<P: ServerPlatform> FromRequestParts<ServerState<P>> for AdminId {
    type Rejection = ServerError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ServerState<P>,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer(parts).await?;
        let admin = state
            .server_db
            .admin_id(&token)
            .await
            .map_err(rejected)?
            .ok_or_else(unauthorized)?;
        fill_slot(parts, admin);

        Ok(Self())
    }
}

impl<S: Sync + Send> FromRequestParts<S> for ClusterId
where
    S: Send + Sync,
    Config: FromRef<S>,
{
    type Rejection = ServerError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        if bearer(parts).await? != Config::from_ref(state).cluster_token {
            return Err(unauthorized());
        }

        Ok(Self())
    }
}

async fn bearer(parts: &mut Parts) -> Result<String, ServerError> {
    let bearer: TypedHeader<Authorization<Bearer>> =
        parts.extract().await.map_err(|_| unauthorized())?;
    Ok(utilities::unquote(bearer.token()).to_string())
}

pub(crate) fn rejected(error: ServerError) -> ServerError {
    if error.is_deterministic() {
        unauthorized()
    } else {
        error
    }
}

fn unauthorized() -> ServerError {
    ServerError::new(StatusCode::UNAUTHORIZED, "unauthorized")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server_db::ServerUser;
    use agplatform::test_platform::TestPlatform;
    use axum::http::Request;

    async fn state_with_token() -> (ServerState<TestPlatform>, DbId) {
        let state = crate::server_state::test_state().await;
        let id = state
            .server_db
            .insert_user(ServerUser {
                db_id: None,
                username: "alice".to_string(),
                password: vec![],
                salt: vec![],
            })
            .await
            .unwrap();
        state
            .server_db
            .save_token(id, "token", "agent".to_string(), String::new())
            .await
            .unwrap();
        (state, id)
    }

    async fn rejection<T>(state: &ServerState<TestPlatform>, token: Option<&str>) -> ServerError
    where
        T: FromRequestParts<ServerState<TestPlatform>, Rejection = ServerError>,
    {
        let (mut parts, slot) = parts_with_slot(token.unwrap_or_default());
        if token.is_none() {
            parts.headers.remove(axum::http::header::AUTHORIZATION);
        }
        let rejection = T::from_request_parts(&mut parts, state)
            .await
            .err()
            .unwrap();
        assert_eq!(slot.get(), None);
        rejection
    }

    async fn unauthorized_without_a_valid_token<T>()
    where
        T: FromRequestParts<ServerState<TestPlatform>, Rejection = ServerError>,
    {
        // GIVEN
        let (state, id) = state_with_token().await;
        state
            .server_db
            .save_token(id, "expired", "agent".to_string(), String::new())
            .await
            .unwrap();
        state.platform.clock.advance(std::time::Duration::from_secs(
            state.config.token_expiry_seconds + 1,
        ));
        state
            .server_db
            .save_token(id, "token", "agent".to_string(), String::new())
            .await
            .unwrap();

        for token in [None, Some("unknown"), Some("expired")] {
            // WHEN
            let rejection = rejection::<T>(&state, token).await;

            // THEN
            assert_eq!(rejection.status, StatusCode::UNAUTHORIZED, "{token:?}");
        }
    }

    async fn catalog_failure_reported<T>()
    where
        T: FromRequestParts<ServerState<TestPlatform>, Rejection = ServerError>,
    {
        // GIVEN
        let (state, _) = state_with_token().await;

        // WHEN
        let (rejection, failed) =
            crate::server_db::fail_query_after(0, rejection::<T>(&state, Some("token"))).await;

        // THEN
        assert!(failed);
        assert_eq!(
            rejection.status,
            StatusCode::from(crate::error_code::ErrorCode::StorageError)
        );
    }

    fn parts_with_slot(token: &str) -> (Parts, UserSlot) {
        let slot = UserSlot::new();
        let (mut parts, ()) = Request::builder()
            .header("authorization", format!("Bearer {token}"))
            .body(())
            .unwrap()
            .into_parts();
        parts.extensions.insert(slot.clone());
        (parts, slot)
    }

    mod user_slot {
        use super::*;

        mod fill {
            use super::*;

            #[test]
            fn fill_should_be_visible_through_clones() {
                let slot = UserSlot::new();
                let clone = slot.clone();

                clone.fill(DbId(7));

                assert_eq!(slot.get(), Some(DbId(7)));
            }
        }

        mod get {
            use super::*;

            #[test]
            fn get_unfilled_should_be_none() {
                assert_eq!(UserSlot::new().get(), None);
            }
        }
    }

    mod user_id {
        use super::*;

        mod from_request_parts {
            use super::*;

            #[tokio::test]
            async fn from_request_parts_should_fill_the_user_slot() {
                let (state, id) = state_with_token().await;
                let (mut parts, slot) = parts_with_slot("token");

                let user = UserId::from_request_parts(&mut parts, &state)
                    .await
                    .unwrap();

                assert_eq!(user.0, id);
                assert_eq!(slot.get(), Some(id));
            }

            #[tokio::test]
            async fn from_request_parts_without_a_valid_token_should_be_unauthorized() {
                unauthorized_without_a_valid_token::<UserId>().await;
            }

            #[tokio::test]
            async fn from_request_parts_with_a_failing_catalog_should_report_the_storage_error() {
                catalog_failure_reported::<UserId>().await;
            }
        }
    }

    mod user_token {
        use super::*;

        mod from_request_parts {
            use super::*;

            #[tokio::test]
            async fn from_request_parts_should_fill_the_user_slot() {
                let (state, id) = state_with_token().await;
                let (mut parts, slot) = parts_with_slot("token");

                UserToken::from_request_parts(&mut parts, &state)
                    .await
                    .unwrap();

                assert_eq!(slot.get(), Some(id));
            }

            #[tokio::test]
            async fn from_request_parts_without_a_valid_token_should_be_unauthorized() {
                unauthorized_without_a_valid_token::<UserToken>().await;
            }

            #[tokio::test]
            async fn from_request_parts_with_a_failing_catalog_should_report_the_storage_error() {
                catalog_failure_reported::<UserToken>().await;
            }
        }
    }

    mod cluster_id {
        use super::*;

        mod from_request_parts {
            use super::*;

            #[tokio::test]
            async fn from_request_parts_with_a_different_cluster_token_should_be_unauthorized() {
                // GIVEN
                let (state, _) = state_with_token().await;
                let (mut valid, _) = parts_with_slot(&state.config.cluster_token);
                let (mut invalid, _) = parts_with_slot("not-the-cluster-token");

                // WHEN
                let accepted = ClusterId::from_request_parts(&mut valid, &state).await;
                let rejected = ClusterId::from_request_parts(&mut invalid, &state).await;

                // THEN
                assert!(accepted.is_ok());
                assert_eq!(rejected.err().unwrap().status, StatusCode::UNAUTHORIZED);
            }

            #[tokio::test]
            async fn from_request_parts_without_a_token_should_be_unauthorized() {
                // GIVEN
                let (state, _) = state_with_token().await;

                // WHEN
                let rejection = rejection::<ClusterId>(&state, None).await;

                // THEN
                assert_eq!(rejection.status, StatusCode::UNAUTHORIZED);
            }
        }
    }

    mod user_name {
        use super::*;

        mod from_request_parts {
            use super::*;

            #[tokio::test]
            async fn from_request_parts_should_fill_the_user_slot() {
                let (state, id) = state_with_token().await;
                let (mut parts, slot) = parts_with_slot("token");

                let name = UserName::from_request_parts(&mut parts, &state)
                    .await
                    .unwrap();

                assert_eq!(name.0, "alice");
                assert_eq!(slot.get(), Some(id));
            }

            #[tokio::test]
            async fn from_request_parts_without_a_valid_token_should_be_unauthorized() {
                unauthorized_without_a_valid_token::<UserName>().await;
            }

            #[tokio::test]
            async fn from_request_parts_with_a_failing_catalog_should_report_the_storage_error() {
                catalog_failure_reported::<UserName>().await;
            }

            #[tokio::test]
            async fn from_request_parts_with_a_missing_username_should_report_the_catalog_error() {
                // GIVEN
                let (state, id) = state_with_token().await;
                state
                    .server_db
                    .db
                    .exec_mut(
                        agdb::QueryBuilder::remove()
                            .values("username")
                            .ids(id)
                            .query(),
                    )
                    .unwrap();
                let (mut parts, slot) = parts_with_slot("token");

                // WHEN
                let error = UserName::from_request_parts(&mut parts, &state)
                    .await
                    .err()
                    .unwrap();

                // THEN
                assert!(error.description.contains("username"));
                assert_eq!(slot.get(), Some(id));
            }
        }
    }

    mod admin_id {
        use super::*;

        mod from_request_parts {
            use super::*;

            #[tokio::test]
            async fn from_request_parts_should_fill_the_user_slot_with_the_admin() {
                let (state, _) = state_with_token().await;
                let admin = state.server_db.user("admin").await.unwrap().db_id.unwrap();
                state
                    .server_db
                    .save_token(admin, "admin-token", "agent".to_string(), String::new())
                    .await
                    .unwrap();
                let (mut parts, slot) = parts_with_slot("admin-token");

                AdminId::from_request_parts(&mut parts, &state)
                    .await
                    .unwrap();

                assert_eq!(slot.get(), Some(admin));
            }

            #[tokio::test]
            async fn from_request_parts_non_admin_should_be_unauthorized() {
                let (state, _) = state_with_token().await;

                let rejection = rejection::<AdminId>(&state, Some("token")).await;

                assert_eq!(rejection.status, StatusCode::UNAUTHORIZED);
            }

            #[tokio::test]
            async fn from_request_parts_without_a_valid_token_should_be_unauthorized() {
                unauthorized_without_a_valid_token::<AdminId>().await;
            }

            #[tokio::test]
            async fn from_request_parts_with_a_failing_catalog_should_report_the_storage_error() {
                catalog_failure_reported::<AdminId>().await;
            }
        }
    }
}
