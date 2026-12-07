use crate::DbElement;
use crate::DbError;
use crate::DbId;
use crate::DbKeyValue;
use crate::DbValue;
use crate::QueryId;

const DB_ID: &str = "db_id";

/// Trait that allows use of user defined values
/// directly by facilitating translation from/to
/// database primitive types. The names of fields
/// becomes keys of type `String`. Values must be
/// of types that are convertible to/from database
/// primitive types.
///
/// The special name `db_id` can be used to allow
/// direct insertion and select of a user value tied
/// with a particular database element. The field `db_id`
/// should be of a type `Option<T>` where [`T: Into<QueryId>`](QueryId).
/// Typically either `Option<QueryId>` or `Option<DbId>`.
/// The former allows usage of aliases for insertions. Note
/// that when retrieving elements from the database the
/// alias is never returned, only the numerical id.
///
/// The field `db_id` is skipped in the derive macro
/// and used only for the `db_id()` method implementation.
///
/// The trait is derivable using `agdb::DbType`
/// derive macro. When implementing it by hand you
/// can apply additional logic, use different keys
/// and/or their type, skip fields or change their
/// types etc.
///
/// Examples:
///
/// ```
/// use agdb::{DbId, DbType};
///
/// #[derive(DbType)]
/// struct MyValueNoId { key: String, another_key: i32 } // "key": "value", "another_key": 10_i64
///
/// #[derive(DbType)]
/// struct MyValue { db_id: Option<DbId>, key: String } // "key": "value"
/// ```
pub trait DbType: Sized {
    type ValueType;

    /// Returns the database id if present.
    fn db_id(&self) -> Option<QueryId>;

    /// Returns the list of database keys of
    /// this type.
    fn db_keys() -> Vec<DbValue>;

    /// Constructs the user value from the `element`
    /// extracting the values from element `values`
    /// and the `db_id` if that field is present.
    fn from_db_element(element: DbElement) -> Result<Self::ValueType, DbError>;

    /// Converts the fields (skipping `db_id` if present)
    /// to the database key-values.
    fn to_db_values(&self) -> Vec<DbKeyValue>;

    /// Returns an optional element id. Typically this
    /// would be a name of the type for which this
    /// trait is being implemented. By default returns `None`.
    fn db_element_id() -> Option<DbValue> {
        None
    }
}

impl<T: DbType> DbType for &T {
    type ValueType = T::ValueType;

    fn db_id(&self) -> Option<QueryId> {
        (*self).db_id()
    }

    fn db_keys() -> Vec<DbValue> {
        T::db_keys()
    }

    fn from_db_element(element: DbElement) -> Result<Self::ValueType, DbError> {
        T::from_db_element(element)
    }

    fn to_db_values(&self) -> Vec<DbKeyValue> {
        (*self).to_db_values()
    }

    fn db_element_id() -> Option<DbValue> {
        T::db_element_id()
    }
}

/// The fields of a value as (key, value) with `None` for an `Option` field
/// without a value and the key `db_id` for the id: what the `DbType` derive
/// makes of the fields of a struct and the clients in other languages of
/// their objects.
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
pub struct DbFields(pub Vec<(DbValue, Option<DbValue>)>);

impl DbFields {
    /// The fields with a value.
    pub fn into_db_values(self) -> Vec<DbKeyValue> {
        self.0
            .into_iter()
            .filter_map(|(key, value)| value.map(|value| DbKeyValue { key, value }))
            .collect()
    }

    fn is_db_id(key: &DbValue) -> bool {
        if let DbValue::String(name) = key {
            return name == DB_ID;
        }

        false
    }

    fn query_id(value: &DbValue) -> Option<QueryId> {
        match value {
            DbValue::I64(id) => Some(QueryId::Id(DbId(*id))),
            DbValue::String(alias) => Some(QueryId::Alias(alias.clone())),
            _ => None,
        }
    }
}

impl DbType for DbFields {
    type ValueType = DbFields;

    fn db_id(&self) -> Option<QueryId> {
        let mut id: Option<QueryId> = None;
        self.0.iter().for_each(|field| {
            if let Some(value) = &field.1
                && Self::is_db_id(&field.0)
            {
                id = Self::query_id(value);
            }
        });
        id
    }

    fn db_keys() -> Vec<DbValue> {
        Vec::new()
    }

    fn from_db_element(element: DbElement) -> Result<Self::ValueType, DbError> {
        let mut fields = Vec::with_capacity(element.values.len() + 1);
        fields.push((DB_ID.into(), Some(element.id.0.into())));
        fields.extend(
            element
                .values
                .into_iter()
                .map(|kv| (kv.key, Some(kv.value))),
        );
        Ok(DbFields(fields))
    }

    /// The fields with a value other than the id.
    fn to_db_values(&self) -> Vec<DbKeyValue> {
        let mut values = Vec::new();
        self.0.iter().for_each(|field| {
            if let Some(value) = &field.1
                && !Self::is_db_id(&field.0)
            {
                values.push(DbKeyValue {
                    key: field.0.clone(),
                    value: value.clone(),
                });
            }
        });
        values
    }

    fn db_element_id() -> Option<DbValue> {
        None
    }
}

/// Marker trait for user values to get around
/// conflicting trait implementations between database
/// and blanket `std` implementations. Implement it
/// or use the derive macro `agdb::DbTypeMarker`
/// for custom types that are to be used with the database.
///
/// # Examples
///
/// ```rust
/// #[derive(Default, Clone, Copy, Debug)]
/// enum MyEnum {
///   #[default]
///   A,
///   B,
/// }
///
/// impl agdb::DbTypeMarker for MyEnum {}
/// ```
pub trait DbTypeMarker {}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields() -> DbFields {
        DbFields(vec![
            ("key".into(), Some("value".into())),
            ("none".into(), None),
            (DB_ID.into(), Some("alias".into())),
            (1.into(), Some(2.into())),
        ])
    }

    fn element(id: i64, values: Vec<DbKeyValue>) -> DbElement {
        DbElement {
            id: DbId(id),
            from: DbId(0),
            to: DbId(0),
            values,
        }
    }

    #[derive(Debug, PartialEq)]
    struct User {
        id: Option<QueryId>,
        name: String,
    }

    impl DbType for User {
        type ValueType = User;

        fn db_id(&self) -> Option<QueryId> {
            self.id.clone()
        }

        fn db_keys() -> Vec<DbValue> {
            vec!["name".into()]
        }

        fn from_db_element(element: DbElement) -> Result<Self::ValueType, DbError> {
            Ok(User {
                id: Some(QueryId::Id(element.id)),
                name: element.values[0].value.string()?.clone(),
            })
        }

        fn to_db_values(&self) -> Vec<DbKeyValue> {
            vec![("name", self.name.as_str()).into()]
        }
    }

    struct Named;

    impl DbType for Named {
        type ValueType = Named;

        fn db_id(&self) -> Option<QueryId> {
            None
        }

        fn db_keys() -> Vec<DbValue> {
            Vec::new()
        }

        fn from_db_element(_element: DbElement) -> Result<Self::ValueType, DbError> {
            Ok(Named)
        }

        fn to_db_values(&self) -> Vec<DbKeyValue> {
            Vec::new()
        }

        fn db_element_id() -> Option<DbValue> {
            Some("Named".into())
        }
    }

    mod db_type {
        use super::*;

        mod db_element_id {
            use super::*;

            #[test]
            fn db_element_id_default_should_be_none() {
                assert_eq!(User::db_element_id(), None);
            }

            #[test]
            fn db_element_id_override_should_return_type_name() {
                assert_eq!(Named::db_element_id(), Some("Named".into()));
            }

            #[test]
            fn db_element_id_of_reference_should_delegate_to_type() {
                assert_eq!(<&User>::db_element_id(), None);
                assert_eq!(<&Named>::db_element_id(), Some("Named".into()));
            }
        }

        mod db_id {
            use super::*;

            #[test]
            fn db_id_of_reference_should_delegate_to_value() {
                let user = User {
                    id: Some(QueryId::Alias("a".into())),
                    name: "n".into(),
                };

                assert_eq!(
                    <&User as DbType>::db_id(&&user),
                    Some(QueryId::Alias("a".into()))
                );
                assert_eq!(
                    <&&User as DbType>::db_id(&&&user),
                    Some(QueryId::Alias("a".into()))
                );
            }

            #[test]
            fn db_id_of_reference_without_id_should_be_none() {
                assert_eq!(<&Named as DbType>::db_id(&&Named), None);
            }
        }

        mod db_keys {
            use super::*;

            #[test]
            fn db_keys_of_reference_should_delegate_to_type() {
                assert_eq!(<&User>::db_keys(), vec![DbValue::from("name")]);
                assert_eq!(<&&User>::db_keys(), User::db_keys());
                assert!(<&Named>::db_keys().is_empty());
            }
        }

        mod from_db_element {
            use super::*;

            #[test]
            fn from_db_element_of_reference_should_delegate_to_type() {
                let element = element(4, vec![("name", "x").into()]);

                let user = <&User>::from_db_element(element).unwrap();

                assert_eq!(
                    user,
                    User {
                        id: Some(QueryId::Id(DbId(4))),
                        name: "x".into()
                    }
                );
            }

            #[test]
            fn from_db_element_of_reference_should_delegate_for_unit_type() {
                let element = element(4, vec![]);

                assert!(<&Named>::from_db_element(element).is_ok());
            }

            #[test]
            fn from_db_element_of_reference_should_propagate_error() {
                let element = element(4, vec![("name", 1).into()]);

                assert!(<&User>::from_db_element(element).is_err());
            }
        }

        mod to_db_values {
            use super::*;

            #[test]
            fn to_db_values_of_reference_should_delegate_to_value() {
                let user = User {
                    id: None,
                    name: "n".into(),
                };

                assert_eq!(
                    <&User as DbType>::to_db_values(&&user),
                    vec![("name", "n").into()]
                );
                assert_eq!(
                    <&&User as DbType>::to_db_values(&&&user),
                    user.to_db_values()
                );
            }

            #[test]
            fn to_db_values_of_reference_without_fields_should_be_empty() {
                assert!(<&Named as DbType>::to_db_values(&&Named).is_empty());
            }
        }
    }

    mod db_fields {
        use super::*;

        #[test]
        fn db_fields_debug_should_show_pairs() {
            assert_eq!(
                format!(
                    "{:?}",
                    DbFields(vec![("k".into(), Some(1.into())), (2.into(), None)])
                ),
                "DbFields([(String(\"k\"), Some(I64(1))), (I64(2), None)])"
            );
        }

        #[test]
        fn db_fields_clone_should_equal_original() {
            assert_eq!(fields().clone(), fields());
        }

        #[test]
        fn db_fields_eq_should_compare_order_keys_and_values() {
            let base = DbFields(vec![("a".into(), Some(1.into())), ("b".into(), None)]);

            assert_eq!(base, base.clone());
            assert_ne!(
                base,
                DbFields(vec![("b".into(), None), ("a".into(), Some(1.into()))])
            );
            assert_ne!(
                base,
                DbFields(vec![("a".into(), Some(2.into())), ("b".into(), None)])
            );
            assert_ne!(
                base,
                DbFields(vec![
                    ("a".into(), Some(1.into())),
                    ("b".into(), Some(1.into()))
                ])
            );
            assert_ne!(base, DbFields(vec![]));
        }

        mod into_db_values {
            use super::*;

            #[test]
            fn into_db_values_should_keep_fields_with_value_including_id() {
                assert_eq!(
                    fields().into_db_values(),
                    vec![
                        ("key", "value").into(),
                        (DB_ID, "alias").into(),
                        (1, 2).into()
                    ]
                );
            }

            #[test]
            fn into_db_values_empty_should_be_empty() {
                assert!(DbFields(vec![]).into_db_values().is_empty());
            }

            #[test]
            fn into_db_values_without_values_should_be_empty() {
                let fields = DbFields(vec![("a".into(), None), ("b".into(), None)]);

                assert!(fields.into_db_values().is_empty());
            }

            #[test]
            fn into_db_values_should_keep_none_values_and_duplicate_keys() {
                let fields = DbFields(vec![
                    ("a".into(), Some(DbValue::None)),
                    ("a".into(), Some(1.into())),
                ]);

                assert_eq!(
                    fields.into_db_values(),
                    vec![("a", DbValue::None).into(), ("a", 1).into()]
                );
            }
        }

        mod is_db_id {
            use super::*;

            #[test]
            fn is_db_id_should_match_only_string_key_db_id() {
                assert!(DbFields::is_db_id(&DB_ID.into()));
                assert!(!DbFields::is_db_id(&"DB_ID".into()));
                assert!(!DbFields::is_db_id(&"db_id ".into()));
                assert!(!DbFields::is_db_id(&"".into()));
                assert!(!DbFields::is_db_id(&DbValue::Bytes(
                    DB_ID.as_bytes().to_vec()
                )));
                assert!(!DbFields::is_db_id(&DbValue::None));
                assert!(!DbFields::is_db_id(&1.into()));
            }
        }

        mod query_id {
            use super::*;

            #[test]
            fn query_id_should_convert_only_i64_and_string() {
                assert_eq!(
                    DbFields::query_id(&(-1).into()),
                    Some(QueryId::Id(DbId(-1)))
                );
                assert_eq!(
                    DbFields::query_id(&i64::MAX.into()),
                    Some(QueryId::Id(DbId(i64::MAX)))
                );
                assert_eq!(
                    DbFields::query_id(&"a".into()),
                    Some(QueryId::Alias("a".into()))
                );
                assert_eq!(
                    DbFields::query_id(&"".into()),
                    Some(QueryId::Alias(String::new()))
                );
                assert_eq!(DbFields::query_id(&1_u64.into()), None);
                assert_eq!(DbFields::query_id(&1.5_f64.into()), None);
                assert_eq!(DbFields::query_id(&vec![1_i64].into()), None);
                assert_eq!(DbFields::query_id(&DbValue::Bytes(vec![1])), None);
                assert_eq!(DbFields::query_id(&DbValue::None), None);
            }
        }

        mod db_type {
            use super::*;

            mod db_id {
                use super::*;

                #[test]
                fn db_id_should_return_alias_or_id_of_db_id_field() {
                    let id = |value: DbValue| DbFields(vec![(DB_ID.into(), Some(value))]).db_id();

                    assert_eq!(fields().db_id(), Some(QueryId::Alias("alias".into())));
                    assert_eq!(id(DbValue::I64(1)), Some(QueryId::Id(DbId(1))));
                    assert_eq!(id(DbValue::I64(-1)), Some(QueryId::Id(DbId(-1))));
                    assert_eq!(id(DbValue::U64(2)), None);
                    assert_eq!(id(DbValue::F64(1.0.into())), None);
                    assert_eq!(id(DbValue::None), None);
                }

                #[test]
                fn db_id_without_value_or_field_should_be_none() {
                    assert_eq!(DbFields(vec![(DB_ID.into(), None)]).db_id(), None);
                    assert_eq!(DbFields(vec![]).db_id(), None);
                    assert_eq!(
                        DbFields(vec![("other".into(), Some(1.into()))]).db_id(),
                        None
                    );
                    assert_eq!(DbFields(vec![(1.into(), Some(1.into()))]).db_id(), None);
                }

                #[test]
                fn db_id_with_repeated_field_should_use_last_one_with_value() {
                    let fields = DbFields(vec![
                        (DB_ID.into(), Some(1.into())),
                        (DB_ID.into(), Some("alias".into())),
                        (DB_ID.into(), None),
                    ]);

                    assert_eq!(fields.db_id(), Some(QueryId::Alias("alias".into())));
                }

                #[test]
                fn db_id_with_invalid_last_value_should_clear_previous_id() {
                    let fields = DbFields(vec![
                        (DB_ID.into(), Some(1.into())),
                        (DB_ID.into(), Some(2_u64.into())),
                    ]);

                    assert_eq!(fields.db_id(), None);
                }
            }

            mod db_keys {
                use super::*;

                #[test]
                fn db_keys_should_be_empty() {
                    assert_eq!(DbFields::db_keys(), Vec::<DbValue>::new());
                }
            }

            mod db_element_id {
                use super::*;

                #[test]
                fn db_element_id_should_be_none() {
                    assert_eq!(DbFields::db_element_id(), None);
                }
            }

            mod from_db_element {
                use super::*;

                #[test]
                fn from_db_element_should_put_id_first_then_values() {
                    let element = element(3, vec![("key", "value").into(), ("key", 2).into()]);

                    let fields = DbFields::from_db_element(element.clone()).unwrap();

                    assert_eq!(
                        fields,
                        DbFields(vec![
                            (DB_ID.into(), Some(3.into())),
                            ("key".into(), Some("value".into())),
                            ("key".into(), Some(2.into())),
                        ])
                    );
                    assert_eq!(fields.db_id(), Some(QueryId::Id(DbId(3))));
                    assert_eq!(fields.to_db_values(), element.values);
                }

                #[test]
                fn from_db_element_edge_and_empty_should_keep_negative_id() {
                    let fields = DbFields::from_db_element(element(-5, vec![])).unwrap();

                    assert_eq!(fields.db_id(), Some(QueryId::Id(DbId(-5))));
                    assert!(fields.to_db_values().is_empty());
                    assert_eq!(fields.into_db_values(), vec![(DB_ID, -5).into()]);
                }

                #[test]
                fn from_db_element_should_keep_labels_and_every_value_kind() {
                    let values: Vec<DbKeyValue> = vec![
                        "label".into(),
                        ("b", vec![1_u8]).into(),
                        ("v", vec!["x"]).into(),
                        ("f", 1.5).into(),
                    ];

                    let fields = DbFields::from_db_element(element(1, values.clone())).unwrap();

                    assert_eq!(fields.to_db_values(), values);
                }
            }

            mod to_db_values {
                use super::*;

                #[test]
                fn to_db_values_should_skip_db_id_and_none_values() {
                    assert_eq!(
                        fields().to_db_values(),
                        vec![("key", "value").into(), (1, 2).into()]
                    );
                }

                #[test]
                fn to_db_values_should_skip_every_db_id_field() {
                    let fields = DbFields(vec![
                        (DB_ID.into(), Some(1.into())),
                        ("a".into(), Some(1.into())),
                        (DB_ID.into(), Some("x".into())),
                    ]);

                    assert_eq!(fields.to_db_values(), vec![("a", 1).into()]);
                }

                #[test]
                fn to_db_values_should_not_skip_non_string_db_id_key() {
                    let fields = DbFields(vec![(DbValue::Bytes(DB_ID.into()), Some(1.into()))]);

                    assert_eq!(fields.to_db_values().len(), 1);
                }

                #[test]
                fn to_db_values_empty_should_be_empty() {
                    assert!(DbFields(vec![]).to_db_values().is_empty());
                }
            }
        }
    }
}
