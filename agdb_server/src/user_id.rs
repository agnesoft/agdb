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
    type Rejection = StatusCode;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ServerState<P>,
    ) -> Result<Self, Self::Rejection> {
        let bearer: TypedHeader<Authorization<Bearer>> =
            parts.extract().await.map_err(unauthorized)?;
        let token = utilities::unquote(bearer.token());
        let id = state
            .server_db
            .user_id_from_token(token)
            .await
            .map_err(unauthorized)?;
        fill_slot(parts, id);
        Ok(Self(token.to_string()))
    }
}

impl<P: ServerPlatform> FromRequestParts<ServerState<P>> for UserName {
    type Rejection = ServerError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ServerState<P>,
    ) -> Result<Self, Self::Rejection> {
        if let Ok(bearer) = parts.extract::<TypedHeader<Authorization<Bearer>>>().await {
            let server_db = &state.server_db;
            let id = server_db
                .user_id_from_token(utilities::unquote(bearer.token()))
                .await?;
            fill_slot(parts, id);
            return Ok(UserName(server_db.user_name(id).await?));
        }

        Ok(Self("".to_string()))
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
    type Rejection = StatusCode;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ServerState<P>,
    ) -> Result<Self, Self::Rejection> {
        let bearer: TypedHeader<Authorization<Bearer>> =
            parts.extract().await.map_err(unauthorized)?;
        let id = state
            .server_db
            .user_id_from_token(utilities::unquote(bearer.token()))
            .await
            .map_err(unauthorized)?;
        fill_slot(parts, id);
        Ok(Self(id))
    }
}

impl<P: ServerPlatform> FromRequestParts<ServerState<P>> for AdminId {
    type Rejection = StatusCode;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ServerState<P>,
    ) -> Result<Self, Self::Rejection> {
        let bearer: TypedHeader<Authorization<Bearer>> =
            parts.extract().await.map_err(unauthorized)?;

        let admin = state
            .server_db
            .admin_id(utilities::unquote(bearer.token()))
            .await
            .map_err(unauthorized)?
            .ok_or_else(|| unauthorized(()))?;
        fill_slot(parts, admin);

        Ok(Self())
    }
}

impl<S: Sync + Send> FromRequestParts<S> for ClusterId
where
    S: Send + Sync,
    Config: FromRef<S>,
{
    type Rejection = StatusCode;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let expected_token = &Config::from_ref(state).cluster_token;
        let bearer: TypedHeader<Authorization<Bearer>> =
            parts.extract().await.map_err(unauthorized)?;

        (expected_token == utilities::unquote(bearer.token()))
            .then_some(Self())
            .ok_or(StatusCode::UNAUTHORIZED)
    }
}

fn unauthorized<E>(_: E) -> StatusCode {
    StatusCode::UNAUTHORIZED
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
            async fn from_request_parts_invalid_token_should_leave_the_slot_empty() {
                let (state, _) = state_with_token().await;
                let (mut parts, slot) = parts_with_slot("bad");

                UserId::from_request_parts(&mut parts, &state)
                    .await
                    .err()
                    .unwrap();

                assert_eq!(slot.get(), None);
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
            async fn from_request_parts_without_a_valid_token_should_leave_the_slot_empty() {
                // GIVEN
                let (state, _) = state_with_token().await;
                let (unknown, unknown_slot) = parts_with_slot("unknown");
                let (mut missing, missing_slot) = parts_with_slot("token");
                missing.headers.remove(axum::http::header::AUTHORIZATION);

                // WHEN
                for (mut parts, slot) in [(unknown, unknown_slot), (missing, missing_slot)] {
                    let result = UserToken::from_request_parts(&mut parts, &state).await;

                    // THEN
                    assert_eq!(result.err(), Some(StatusCode::UNAUTHORIZED));
                    assert_eq!(slot.get(), None);
                }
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
                assert_eq!(rejected.err(), Some(StatusCode::UNAUTHORIZED));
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
            async fn from_request_parts_unknown_token_should_leave_the_slot_empty() {
                // GIVEN
                let (state, _) = state_with_token().await;
                let (mut parts, slot) = parts_with_slot("unknown");

                // WHEN
                let error = UserName::from_request_parts(&mut parts, &state)
                    .await
                    .err()
                    .unwrap();

                // THEN
                assert_eq!(error.status, StatusCode::NOT_FOUND);
                assert_eq!(slot.get(), None);
            }

            #[tokio::test]
            async fn from_request_parts_without_a_bearer_should_return_an_empty_name() {
                let (state, _) = state_with_token().await;
                let (mut parts, ()) = Request::new(()).into_parts();
                let slot = UserSlot::new();
                parts.extensions.insert(slot.clone());
                let name = UserName::from_request_parts(&mut parts, &state)
                    .await
                    .unwrap();
                assert!(name.0.is_empty());
                assert_eq!(slot.get(), None);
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
            async fn from_request_parts_non_admin_should_leave_the_slot_empty() {
                let (state, _) = state_with_token().await;
                let (mut parts, slot) = parts_with_slot("token");

                AdminId::from_request_parts(&mut parts, &state)
                    .await
                    .err()
                    .unwrap();

                assert_eq!(slot.get(), None);
            }
        }
    }
}
