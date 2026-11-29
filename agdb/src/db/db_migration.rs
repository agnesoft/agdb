/// The conversion of a database of an older version done when it was
/// opened, see [`DbImpl::migration()`](crate::DbImpl::migration). The
/// nodes and the edges are numbered from 1 each in the order of their ids,
/// so the ids of the older version are not kept. Use aliases to find
/// elements again.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DbMigration {
    /// The version of the database before the conversion, `0` for the
    /// databases created by agdb 0.10.0 and older.
    pub from: u64,

    /// The version of the database after the conversion.
    pub to: u64,

    /// The inconsistencies of the data the conversion found and fixed.
    pub fixed: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    mod db_migration {
        use super::*;

        #[test]
        fn db_migration_default_should_be_empty() {
            let migration = DbMigration::default();

            assert_eq!(migration.from, 0);
            assert_eq!(migration.to, 0);
            assert!(migration.fixed.is_empty());
        }

        #[test]
        #[allow(clippy::redundant_clone)]
        fn db_migration_clone_should_equal_original() {
            let migration = DbMigration {
                from: 1,
                to: 2,
                fixed: vec!["a".to_string()],
            };

            assert_eq!(migration.clone(), migration);
        }

        #[test]
        fn db_migration_eq_should_compare_every_field() {
            let base = DbMigration {
                from: 1,
                to: 2,
                fixed: vec![],
            };

            assert_ne!(
                base,
                DbMigration {
                    from: 0,
                    ..base.clone()
                }
            );
            assert_ne!(
                base,
                DbMigration {
                    to: 0,
                    ..base.clone()
                }
            );
            assert_ne!(
                base,
                DbMigration {
                    fixed: vec!["x".to_string()],
                    ..base.clone()
                }
            );
        }

        #[test]
        fn db_migration_debug_should_show_fields() {
            assert_eq!(
                format!("{:?}", DbMigration::default()),
                "DbMigration { from: 0, to: 0, fixed: [] }"
            );
        }
    }
}
