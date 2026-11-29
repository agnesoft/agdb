use crate::DbId;

/// Database id used in queries that lets
/// you refer to a database element as numerical
/// id or a string alias.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
pub enum QueryId {
    /// Numerical id as [`DbId`]
    Id(DbId),

    /// String alias
    Alias(String),
}

impl From<&str> for QueryId {
    fn from(value: &str) -> Self {
        Self::from(value.to_string())
    }
}

impl From<String> for QueryId {
    fn from(value: String) -> Self {
        Self::Alias(value)
    }
}

impl From<&String> for QueryId {
    fn from(value: &String) -> Self {
        Self::Alias(value.clone())
    }
}

impl From<i64> for QueryId {
    fn from(value: i64) -> Self {
        Self::Id(DbId(value))
    }
}

impl From<DbId> for QueryId {
    fn from(value: DbId) -> Self {
        Self::Id(value)
    }
}

impl Default for QueryId {
    fn default() -> Self {
        Self::Id(DbId::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod query_id {
        use super::*;

        #[test]
        #[allow(clippy::redundant_clone)]
        fn query_id_clone_should_equal_original() {
            let id = QueryId::Id(DbId(1));
            let alias = QueryId::Alias("a".to_string());

            assert_eq!(id.clone(), id);
            assert_eq!(alias.clone(), alias);
        }

        #[test]
        fn query_id_should_compare_by_variant_and_content() {
            assert_ne!(QueryId::Id(DbId(1)), QueryId::Id(DbId(2)));
            assert_ne!(
                QueryId::Alias("a".to_string()),
                QueryId::Alias("b".to_string())
            );
            assert_ne!(QueryId::Id(DbId(1)), QueryId::Alias("1".to_string()));
        }

        #[test]
        fn query_id_should_debug_print_the_variant() {
            assert_eq!(format!("{:?}", QueryId::Id(DbId(1))), "Id(DbId(1))");
            assert_eq!(
                format!("{:?}", QueryId::Alias("a".to_string())),
                "Alias(\"a\")"
            );
        }

        mod from {
            use super::*;

            #[allow(clippy::module_inception)]
            mod from {
                use super::*;

                #[test]
                fn from_strings_should_be_alias() {
                    let expected = QueryId::Alias("a".to_string());

                    assert_eq!(QueryId::from("a"), expected);
                    assert_eq!(QueryId::from("a".to_string()), expected);
                    assert_eq!(QueryId::from(&"a".to_string()), expected);
                }

                #[test]
                fn from_empty_string_should_be_empty_alias() {
                    assert_eq!(QueryId::from(""), QueryId::Alias(String::new()));
                }

                #[test]
                fn from_integers_should_be_id() {
                    assert_eq!(QueryId::from(0), QueryId::Id(DbId(0)));
                    assert_eq!(QueryId::from(i64::MAX), QueryId::Id(DbId(i64::MAX)));
                    assert_eq!(QueryId::from(i64::MIN), QueryId::Id(DbId(i64::MIN)));
                    assert_eq!(QueryId::from(DbId(-3)), QueryId::Id(DbId(-3)));
                }
            }
        }

        mod default {
            use super::*;

            #[test]
            fn default_should_be_zero_id() {
                assert_eq!(QueryId::default(), QueryId::Id(DbId(0)));
            }
        }
    }
}
