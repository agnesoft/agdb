use crate::runner::Test;
use crate::runner::tests;
use crate::test_server::ADMIN;
use crate::test_server::TestServer;
use crate::test_server::TestServerImpl;
use crate::test_server::api_for_test;
use crate::test_server::next_user_name;
use crate::test_server::test_error::TestError;

async fn optimize() -> Result<(), TestError> {
    let server = TestServerImpl::new().await?;
    let mut api = api_for_test(&server.address);
    api.user_login(ADMIN, ADMIN).await?;

    let (status, optimized) = api.admin_optimize().await?;
    assert_eq!(status, 200);
    assert_ne!(optimized.server_db.before, 0);
    assert!(optimized.server_db.after <= optimized.server_db.before);
    assert_ne!(optimized.cluster_log.before, 0);
    assert!(optimized.cluster_log.after <= optimized.cluster_log.before);

    Ok(())
}

async fn non_admin() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let user = &next_user_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(user, user).await?;
    server.api.user_login(user, user).await?;
    let status = server.api.admin_optimize().await.unwrap_err().status;
    assert_eq!(status, 401);
    Ok(())
}

async fn no_token() -> Result<(), TestError> {
    let server = TestServer::new().await?;
    let status = server.api.admin_optimize().await.unwrap_err().status;
    assert_eq!(status, 401);
    Ok(())
}

pub(super) const TESTS: &[Test] = tests![optimize, non_admin, no_token,];
