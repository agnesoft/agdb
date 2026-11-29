use crate::test_db::TestFile;
use agdb::DbError;
use agdb::{Db, DbId, DbType, QueryBuilder};

mod db_impl {
    use super::*;

    #[test]
    fn db_impl_quickstart_should_insert_and_select_users() -> Result<(), DbError> {
        let _test_file = TestFile::from("db_file.agdb");
        let db = Db::new("db_file.agdb")?;

        db.exec_mut(QueryBuilder::insert().nodes().aliases("users").query())?;

        #[derive(Debug, DbType)]
        struct User {
            db_id: Option<DbId>,
            name: String,
        }
        let users = vec![
            User {
                db_id: None,
                name: "Alice".into(),
            },
            User {
                db_id: None,
                name: "Bob".into(),
            },
            User {
                db_id: None,
                name: "John".into(),
            },
        ];

        let users_ids = db.exec_mut(QueryBuilder::insert().nodes().values(&users).query())?;

        db.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from("users")
                .to(&users_ids)
                .query(),
        )?;

        let users: Vec<User> = db
            .exec(
                QueryBuilder::select()
                    .elements::<User>()
                    .ids(&users_ids)
                    .query(),
            )?
            .try_into()?;

        println!("{users:?}");
        assert_eq!(
            users
                .iter()
                .map(|u| (u.db_id, u.name.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (Some(DbId(2)), "Alice"),
                (Some(DbId(3)), "Bob"),
                (Some(DbId(4)), "John")
            ]
        );

        let user: User = db
            .exec(
                QueryBuilder::select()
                    .elements::<User>()
                    .search()
                    .from("users")
                    .where_()
                    .key("name")
                    .value("Bob")
                    .query(),
            )?
            .try_into()?;

        println!("{user:?}");
        assert_eq!(user.db_id, Some(DbId(3)));
        assert_eq!(user.name, "Bob");

        Ok(())
    }
}
