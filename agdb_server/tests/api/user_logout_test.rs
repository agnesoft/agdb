use crate::runner::Test;
use crate::runner::tests;
use crate::test_server::ADMIN;
use crate::test_server::TestServer;
use crate::test_server::api_with_agent;
use crate::test_server::next_user_name;
use crate::test_server::test_error::TestError;

async fn logout() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    let status = server.api.user_logout().await?;
    assert_eq!(status, 201);
    assert_eq!(server.api.token, None);
    Ok(())
}

async fn no_token() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let status = server.api.user_logout().await.unwrap_err().status;
    assert_eq!(status, Some(401));

    Ok(())
}

async fn logout_only_current_user_token() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let user = &next_user_name();

    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(user, user).await?;

    let mut client1 = crate::test_server::api_for_test(server.api.address());
    let mut client2 = crate::test_server::api_for_test(server.api.address());

    client1.user_login(user, user).await?;
    client2.user_login(user, user).await?;

    client1.user_status().await?;
    client2.user_status().await?;

    let status = client1.user_logout().await?;
    assert_eq!(status, 201);
    assert_eq!(client1.token, None);

    assert_eq!(client1.user_status().await.unwrap_err().status, Some(401));
    let status = client2.user_status().await?.1;
    assert_eq!(status.username, *user);
    assert!(status.login);
    assert!(!status.admin);

    Ok(())
}

async fn logout_selected_session() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let user = &next_user_name();

    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(user, user).await?;

    let mut client1 = api_with_agent(server.api.address(), "session-owner");
    let mut client2 = api_with_agent(server.api.address(), "session-revoked");

    client1.user_login(user, user).await?;
    client2.user_login(user, user).await?;

    let status = client1.user_status().await?.1;
    let session_id = status
        .sessions
        .iter()
        .find(|s| s.agent == "session-revoked")
        .map(|s| s.session.clone())
        .expect("expected session for revoked client");

    let code = client1.user_logout_session(&session_id).await?;
    assert_eq!(code, 201);

    let status = client1.user_status().await?.1;
    assert_eq!(status.username, *user);
    assert!(status.login);
    assert!(!status.admin);

    assert_eq!(client2.user_status().await.unwrap_err().status, Some(401));

    Ok(())
}

async fn logout_session_of_another_user() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let user = &next_user_name();
    let other = &next_user_name();

    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(user, user).await?;
    server.api.admin_user_add(other, other).await?;

    let mut client = api_with_agent(server.api.address(), "session-attacker");
    let mut victim = api_with_agent(server.api.address(), "session-victim");
    client.user_login(user, user).await?;
    victim.user_login(other, other).await?;
    let session_id = victim.user_status().await?.1.sessions[0].session.clone();

    let status = client
        .user_logout_session(&session_id)
        .await
        .unwrap_err()
        .status;

    assert_eq!(status, Some(404));
    assert!(victim.user_status().await?.1.login);

    Ok(())
}

pub(super) const TESTS: &[Test] = tests![
    logout,
    no_token,
    logout_only_current_user_token,
    logout_session_of_another_user,
    logout_selected_session,
];
