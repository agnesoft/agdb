use crate::runner::Test;
use crate::runner::tests;
use crate::test_server::ADMIN;
use crate::test_server::TestServer;
use crate::test_server::exists;
use crate::test_server::next_db_name;
use crate::test_server::next_user_name;
use crate::test_server::test_error::TestError;
use agdb_api::DbKind;
use std::path::Path;

async fn rename() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    let db2 = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.admin_db_add(owner, db, DbKind::Mapped).await?;
    let status = server.api.admin_db_rename(owner, db, owner, db2).await?;
    assert_eq!(status, 201);
    assert!(!exists(Path::new(&server.data_dir).join(owner).join(db)));
    assert!(exists(Path::new(&server.data_dir).join(owner).join(db2)));
    Ok(())
}

async fn rename_with_backup() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    let db2 = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.admin_db_add(owner, db, DbKind::Mapped).await?;
    server.api.admin_db_backup(owner, db).await?;
    let status = server.api.admin_db_rename(owner, db, owner, db2).await?;
    assert_eq!(status, 201);
    assert!(!exists(Path::new(&server.data_dir).join(owner).join(db)));
    assert!(!exists(
        Path::new(&server.data_dir)
            .join(owner)
            .join("backups")
            .join(format!("{db}.bak"))
    ));
    assert!(exists(Path::new(&server.data_dir).join(owner).join(db2)));
    assert!(exists(
        Path::new(&server.data_dir)
            .join(owner)
            .join("backups")
            .join(format!("{db2}.bak"))
    ));
    Ok(())
}

async fn transfer() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let owner2 = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.admin_user_add(owner2, owner2).await?;
    server.api.admin_db_add(owner, db, DbKind::Mapped).await?;
    let status = server.api.admin_db_rename(owner, db, owner2, db).await?;
    assert_eq!(status, 201);
    assert!(!exists(Path::new(&server.data_dir).join(owner).join(db)));
    assert!(exists(Path::new(&server.data_dir).join(owner2).join(db)));
    Ok(())
}

pub(super) const TESTS: &[Test] = tests![rename, rename_with_backup, transfer,];
