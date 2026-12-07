use crate::runner::Test;
use crate::runner::tests;
use crate::test_server::ADMIN;
use crate::test_server::TestServer;
use crate::test_server::next_db_name;
use crate::test_server::next_user_name;
use crate::test_server::test_error::TestError;
use agdb_api::DbKind;

async fn add() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    let status = server.api.db_add(owner, db, DbKind::File).await?;
    assert_eq!(status, 201);
    assert!(
        server
            .api
            .db_list()
            .await?
            .1
            .iter()
            .any(|d| d.owner == *owner && d.db == *db)
    );
    Ok(())
}

async fn add_same_name_with_previous_backup_after_delete() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    let status = server.api.db_add(owner, db, DbKind::Mapped).await?;
    assert_eq!(status, 201);
    server.api.db_backup(owner, db).await?;
    server.api.db_delete(owner, db).await?;
    let status = server.api.db_add(owner, db, DbKind::Mapped).await?;
    assert_eq!(status, 201);
    let list = server.api.db_list().await?.1;
    assert_eq!(list[0].backup, 0);
    Ok(())
}

async fn add_same_name_with_backup_after_remove() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    let status = server.api.db_add(owner, db, DbKind::Mapped).await?;
    assert_eq!(status, 201);
    server.api.db_backup(owner, db).await?;
    server.api.db_remove(owner, db).await?;
    let status = server.api.db_add(owner, db, DbKind::Mapped).await?;
    assert_eq!(status, 201);
    let list = server.api.db_list().await?.1;
    assert_ne!(list[0].backup, 0);
    Ok(())
}

async fn add_same_name_different_user() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let owner2 = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.admin_user_add(owner2, owner2).await?;
    server.api.user_login(owner, owner).await?;
    let status = server.api.db_add(owner, db, DbKind::File).await?;
    assert_eq!(status, 201);
    assert!(
        server
            .api
            .db_list()
            .await?
            .1
            .iter()
            .any(|d| d.owner == *owner && d.db == *db)
    );
    server.api.user_login(owner2, owner2).await?;
    let status = server.api.db_add(owner2, db, DbKind::File).await?;
    assert_eq!(status, 201);
    assert!(
        server
            .api
            .db_list()
            .await?
            .1
            .iter()
            .any(|d| d.owner == *owner2 && d.db == *db)
    );
    Ok(())
}

async fn names_with_url_characters() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &format!("{} #%&+", next_user_name());
    let db = &format!("{} #%25&+", next_db_name());
    let renamed = &format!("{} &x=%+", next_db_name());
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    let status = server.api.db_add(owner, db, DbKind::Memory).await?;
    assert_eq!(status, 201);
    let status = server.api.db_rename(owner, db, renamed).await?;
    assert_eq!(status, 201);
    assert!(
        server
            .api
            .db_list()
            .await?
            .1
            .iter()
            .any(|d| d.owner == *owner && d.db == *renamed)
    );
    Ok(())
}

async fn db_already_exists() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    let status = server.api.db_add(owner, db, DbKind::File).await?;
    assert_eq!(status, 201);
    let status = server
        .api
        .db_add(owner, db, DbKind::File)
        .await
        .unwrap_err()
        .status;
    assert_eq!(status, Some(465));
    Ok(())
}

async fn db_user_mismatch() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    let status = server
        .api
        .db_add("some_user", "db", DbKind::Mapped)
        .await
        .unwrap_err()
        .status;
    assert_eq!(status, Some(403));
    Ok(())
}

async fn add_db_other_user() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let owner2 = &next_user_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.admin_user_add(owner2, owner2).await?;
    server.api.user_login(owner, owner).await?;
    let status = server
        .api
        .db_add(owner2, "db", DbKind::Mapped)
        .await
        .unwrap_err()
        .status;
    assert_eq!(status, Some(403));
    Ok(())
}

async fn db_type_invalid() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    let status = server
        .api
        .db_add(owner, "a\0a", DbKind::Mapped)
        .await
        .unwrap_err()
        .status;
    assert_eq!(status, Some(467));
    Ok(())
}

async fn name_outside_its_own_file() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    let status = server
        .api
        .db_add(owner, "../../agdb_server.agdb", DbKind::Mapped)
        .await
        .unwrap_err()
        .status;
    assert_eq!(status, Some(467));
    let status = server
        .api
        .db_add(owner, "/tmp/x", DbKind::Mapped)
        .await
        .unwrap_err()
        .status;
    assert_eq!(status, Some(467));
    let status = server
        .api
        .db_add(owner, "backups", DbKind::Mapped)
        .await
        .unwrap_err()
        .status;
    assert_eq!(status, Some(467));
    assert!(server.api.db_list().await?.1.is_empty());
    Ok(())
}

async fn no_token() -> Result<(), TestError> {
    let server = TestServer::new().await?;
    let status = server
        .api
        .db_add("owner", "db", DbKind::Mapped)
        .await
        .unwrap_err()
        .status;
    assert_eq!(status, Some(401));
    Ok(())
}

pub(super) const TESTS: &[Test] = tests![
    add,
    add_same_name_with_previous_backup_after_delete,
    add_same_name_with_backup_after_remove,
    add_same_name_different_user,
    names_with_url_characters,
    db_already_exists,
    db_user_mismatch,
    add_db_other_user,
    db_type_invalid,
    name_outside_its_own_file,
    no_token,
];
