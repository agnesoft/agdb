use crate::test_db::TestDb;
use agdb::AgdbSerialize;
use agdb::Comparison;
use agdb::DbElement;
use agdb::DbError;
use agdb::DbId;
use agdb::DbMemory;
use agdb::DbSerialize;
use agdb::DbType;
use agdb::DbTypeMarker;
use agdb::DbValue;
use agdb::QueryBuilder;
use agdb::QueryId;
use agdb::QueryResult;

#[derive(Default, Debug, Clone, PartialEq, DbTypeMarker, DbValue, DbSerialize)]
enum Status {
    Active,
    #[default]
    Inactive,
}

#[derive(DbType, Debug)]
struct User {
    user_id: u64,
    password: String,
    status: Status,
}

#[derive(DbType, PartialEq, Debug)]
struct MyValue {
    db_id: Option<QueryId>,
    name: String,
    age: u64,
}

#[derive(DbType, PartialEq, Debug)]
struct MyValueWithBool {
    db_id: Option<QueryId>,
    name: String,
    is_active: bool,
    truths: Vec<bool>,
}

#[derive(Clone, PartialEq, Debug, DbValue, DbTypeMarker, DbSerialize)]
struct Attribute {
    name: String,
    value: String,
}

#[derive(DbType, Default, PartialEq, Debug)]
struct MyCustomVec {
    vec: Vec<Status>,
    attributes: Vec<Attribute>,
}

#[derive(DbType, PartialEq, Debug)]
struct WithOption {
    name: String,
    value: Option<u64>,
}

#[derive(DbSerialize, Debug, PartialEq)]
struct S1 {
    f1: u64,
}

#[derive(DbSerialize, Debug, PartialEq)]
struct S2(S1);

#[derive(DbSerialize, Debug, PartialEq)]
struct S3(S2, S2);

#[derive(DbSerialize, Debug, PartialEq)]
enum MyOtherEnum {
    A,
    B,
}

#[derive(DbSerialize, Debug, PartialEq)]
enum MyE {
    A,
    B(u64),
    C(u64, u64),
    D(S3),
    E(MyOtherEnum),
    F { f1: u64, f2: u64 },
}

mod db_type {
    use super::*;

    #[test]
    fn db_type_derive_should_support_user_types() {
        #[derive(Default, Debug, PartialEq, DbType)]
        struct MyData {
            bytes: Vec<u8>,
            u64: u64,
            u32: u32,
            i64: i64,
            i32: i32,
            f64: f64,
            f32: f32,
            string: String,
            vec_u64: Vec<u64>,
            vec_u32: Vec<u32>,
            vec_i64: Vec<i64>,
            vec_i32: Vec<i32>,
            vec_f64: Vec<f64>,
            vec_f32: Vec<f32>,
            vec_string: Vec<String>,
            custom_enum: Status,
        }

        let my_data = MyData {
            bytes: vec![1_u8],
            u64: 1_u64,
            u32: 2_u32,
            i64: -1_i64,
            i32: -2_i32,
            f64: 1.1_f64,
            f32: 2.2_f32,
            string: "hello".to_string(),
            vec_u64: vec![1_u64],
            vec_u32: vec![2_u32],
            vec_i64: vec![-1_i64],
            vec_i32: vec![-2_i32],
            vec_f64: vec![1.1_f64],
            vec_f32: vec![2.2_f32],
            vec_string: vec!["world".to_string()],
            custom_enum: Status::Active,
        };
        let keys: Vec<DbValue> = vec![
            "bytes".into(),
            "u64".into(),
            "u32".into(),
            "i64".into(),
            "i32".into(),
            "f64".into(),
            "f32".into(),
            "string".into(),
            "vec_u64".into(),
            "vec_u32".into(),
            "vec_i64".into(),
            "vec_i32".into(),
            "vec_f64".into(),
            "vec_f32".into(),
            "vec_string".into(),
            "custom_enum".into(),
        ];

        let element = DbElement {
            id: DbId(0),
            from: DbId::default(),
            to: DbId::default(),
            values: vec![
                ("bytes", vec![1_u8]).into(),
                ("u64", 1_u64).into(),
                ("u32", 2_u64).into(),
                ("i64", -1_i64).into(),
                ("i32", -2_i64).into(),
                ("f64", 1.1_f64).into(),
                ("f32", 2.2_f32).into(),
                ("string", "hello").into(),
                ("vec_u64", vec![1_u64]).into(),
                ("vec_u32", vec![2_u32]).into(),
                ("vec_i64", vec![-1_i64]).into(),
                ("vec_i32", vec![-2_i32]).into(),
                ("vec_f64", vec![1.1_f64]).into(),
                ("vec_f32", vec![2.2_f32]).into(),
                ("vec_string", vec!["world"]).into(),
                ("custom_enum", Status::Active).into(),
            ],
        };

        assert_eq!(MyData::db_keys(), keys);
        assert_eq!(&my_data.to_db_values(), &element.values);
        assert_eq!(MyData::from_db_element(element).unwrap(), my_data);
    }

    #[test]
    fn db_type_custom_values_should_insert_as_node_values() {
        #[derive(DbType)]
        struct MyValue {
            name: String,
            age: u64,
        }

        let db = TestDb::new();
        let my_value = MyValue {
            name: "my name".to_string(),
            age: 20,
        };
        db.exec_mut(QueryBuilder::insert().nodes().values(&my_value).query(), 1);
        db.exec_elements(
            QueryBuilder::select().ids(1).query(),
            &[DbElement {
                id: DbId(1),
                from: DbId::default(),
                to: DbId::default(),
                values: vec![("name", "my name").into(), ("age", 20_u64).into()],
            }],
        );
    }

    #[test]
    fn db_type_custom_values_should_insert_as_uniform_node_values() {
        #[derive(DbType)]
        struct MyValue {
            name: String,
            age: u64,
        }

        let db = TestDb::new();
        let my_value = MyValue {
            name: "my name".to_string(),
            age: 20,
        };
        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .count(2)
                .values_uniform(&my_value)
                .query(),
            2,
        );
        db.exec_elements(
            QueryBuilder::select().ids([1, 2]).query(),
            &[
                DbElement {
                    id: DbId(1),
                    from: DbId::default(),
                    to: DbId::default(),
                    values: vec![("name", "my name").into(), ("age", 20_u64).into()],
                },
                DbElement {
                    id: DbId(2),
                    from: DbId::default(),
                    to: DbId::default(),
                    values: vec![("name", "my name").into(), ("age", 20_u64).into()],
                },
            ],
        );
    }

    #[test]
    fn db_type_custom_value_keys_should_select_by_keys() {
        #[derive(Debug, Clone, PartialEq, DbType)]
        struct MyValue {
            name: String,
            age: u64,
        }

        let db = TestDb::new();
        let my_value = MyValue {
            name: "my name".to_string(),
            age: 20,
        };
        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .count(2)
                .values_uniform(&my_value)
                .query(),
            2,
        );

        let db_value: MyValue = db
            .exec_result(
                QueryBuilder::select()
                    .values(MyValue::db_keys())
                    .ids(1)
                    .query(),
            )
            .try_into()
            .unwrap();

        assert_eq!(&my_value, &db_value);

        let db_values: Vec<MyValue> = db
            .exec_result(
                QueryBuilder::select()
                    .values(MyValue::db_keys())
                    .ids([1, 2])
                    .query(),
            )
            .try_into()
            .unwrap();

        assert_eq!(db_values, vec![my_value.clone(), my_value]);
    }

    #[test]
    fn db_type_custom_value_with_id_should_select_with_id() {
        #[derive(Debug, Clone, PartialEq, DbType)]
        struct MyValue {
            db_id: Option<DbId>,
            name: String,
            age: u64,
        }

        let db = TestDb::new();
        let my_value = MyValue {
            db_id: None,
            name: "my name".to_string(),
            age: 20,
        };

        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .count(2)
                .values_uniform(&my_value)
                .query(),
            2,
        );

        let db_values: Vec<MyValue> = db
            .exec_result(
                QueryBuilder::select()
                    .values(MyValue::db_keys())
                    .ids([1, 2])
                    .query(),
            )
            .try_into()
            .unwrap();

        assert_eq!(
            db_values,
            vec![
                MyValue {
                    db_id: Some(DbId(1)),
                    name: "my name".to_string(),
                    age: 20
                },
                MyValue {
                    db_id: Some(DbId(2)),
                    name: "my name".to_string(),
                    age: 20
                }
            ]
        );
    }

    #[test]
    fn db_type_single_element_should_insert() {
        #[derive(Debug, Clone, PartialEq, DbType)]
        struct MyValue {
            db_id: Option<DbId>,
            name: String,
            age: u64,
        }

        let db = TestDb::new();
        let my_value = MyValue {
            db_id: None,
            name: "my name".to_string(),
            age: 20,
        };

        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .count(1)
                .values_uniform(&my_value)
                .query(),
            1,
        );

        let mut db_value: MyValue = db
            .exec_result(
                QueryBuilder::select()
                    .values(MyValue::db_keys())
                    .ids(1)
                    .query(),
            )
            .try_into()
            .unwrap();

        db_value.age = 30;

        db.exec_mut(QueryBuilder::insert().element(&db_value).query(), 2);

        let other: MyValue = db
            .exec_result(
                QueryBuilder::select()
                    .values(MyValue::db_keys())
                    .ids(1)
                    .query(),
            )
            .try_into()
            .unwrap();

        assert_eq!(other, db_value);
    }

    #[test]
    fn db_type_multiple_elements_should_insert() {
        #[derive(Debug, Clone, PartialEq, DbType)]
        struct MyValue {
            db_id: Option<DbId>,
            name: String,
            age: u64,
        }

        let db = TestDb::new();
        let my_value = MyValue {
            db_id: None,
            name: "my name".to_string(),
            age: 20,
        };

        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .count(2)
                .values_uniform(&my_value)
                .query(),
            2,
        );

        let mut db_values: Vec<MyValue> = db
            .exec_result(
                QueryBuilder::select()
                    .values(MyValue::db_keys())
                    .ids([1, 2])
                    .query(),
            )
            .try_into()
            .unwrap();

        db_values[0].age = 30;
        db_values[1].age = 40;

        db.exec_mut(QueryBuilder::insert().elements(&db_values).query(), 4);

        let other: Vec<MyValue> = db
            .exec_result(
                QueryBuilder::select()
                    .values(MyValue::db_keys())
                    .ids([1, 2])
                    .query(),
            )
            .try_into()
            .unwrap();

        assert_eq!(other, db_values);
    }

    #[test]
    fn db_type_derived_macro_should_not_panic() {
        let db = TestDb::new();

        #[derive(Debug, DbType)]
        struct User {
            value: u64,
        }

        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .values([User { value: 0 }.to_db_values()])
                .query(),
            1,
        );

        let user: std::result::Result<User, DbError> = db
            .exec_result(QueryBuilder::search().from(1).query())
            .try_into();

        assert!(user.is_err());
        assert_eq!(user.unwrap_err().description, "Key 'value' not found");
    }

    #[test]
    fn db_type_element_should_convert_to_custom_type() {
        let element = DbElement {
            id: DbId(1),
            from: DbId::default(),
            to: DbId::default(),
            values: vec![
                ("user_id", 100_u64).into(),
                ("password", "pswd").into(),
                ("status", Status::Active).into(),
            ],
        };

        let user: User = (&element).try_into().unwrap();

        assert_eq!(user.user_id, 100);
        assert_eq!(user.status, Status::Active);
        assert_eq!(user.password, "pswd");
    }

    #[test]
    fn db_type_element_with_existing_alias_should_update_values() {
        let db = TestDb::new();
        let my_value = MyValue {
            db_id: Some("my_alias".into()),
            name: "my name".to_string(),
            age: 20,
        };
        db.exec_mut(
            QueryBuilder::insert().nodes().aliases("my_alias").query(),
            1,
        );
        db.exec_mut(QueryBuilder::insert().element(&my_value).query(), 2);
        db.exec_elements(
            QueryBuilder::select().ids(1).query(),
            &[DbElement {
                id: DbId(1),
                from: DbId::default(),
                to: DbId::default(),
                values: vec![("name", "my name").into(), ("age", 20_u64).into()],
            }],
        );
    }

    #[test]
    fn db_type_element_with_new_alias_should_insert() {
        let db = TestDb::new();
        let my_value = MyValue {
            db_id: Some("my_alias".into()),
            name: "my name".to_string(),
            age: 20,
        };
        db.exec_mut(QueryBuilder::insert().element(&my_value).query(), 2);
        db.exec_elements(
            QueryBuilder::select().ids("my_alias").query(),
            &[DbElement {
                id: DbId(1),
                from: DbId::default(),
                to: DbId::default(),
                values: vec![("name", "my name").into(), ("age", 20_u64).into()],
            }],
        );
    }

    #[test]
    fn db_type_element_without_id_should_insert_new_element() {
        let db = TestDb::new();
        let my_value = MyValue {
            db_id: None,
            name: "my name".to_string(),
            age: 20,
        };
        assert_eq!(
            db.exec_mut_result(QueryBuilder::insert().element(&my_value).query()),
            QueryResult {
                result: 2,
                elements: vec![DbElement {
                    id: DbId(1),
                    from: DbId::default(),
                    to: DbId::default(),
                    values: vec![],
                }]
            }
        );
        db.exec_elements(
            QueryBuilder::select().ids(1).query(),
            &[DbElement {
                id: DbId(1),
                from: DbId::default(),
                to: DbId::default(),
                values: vec![("name", "my name").into(), ("age", 20_u64).into()],
            }],
        );
    }

    #[test]
    fn db_type_element_with_missing_id_should_return_error() {
        let db = TestDb::new();
        let my_value = MyValue {
            db_id: Some(1.into()),
            name: "my name".to_string(),
            age: 20,
        };
        db.exec_mut_error(
            QueryBuilder::insert().element(&my_value).query(),
            "Id '1' not found",
        );
    }

    #[test]
    fn db_type_element_with_bool_should_insert() {
        let db = TestDb::new();
        let mut my_value = MyValueWithBool {
            db_id: None,
            name: "my name".to_string(),
            is_active: true,
            truths: vec![true, false],
        };
        db.exec_mut(QueryBuilder::insert().element(&my_value).query(), 3);
        let my_value_from_db: MyValueWithBool = db
            .exec_result(QueryBuilder::select().ids(1).query())
            .try_into()
            .unwrap();
        my_value.db_id = Some(QueryId::Id(DbId(1)));
        assert_eq!(my_value, my_value_from_db);
    }

    #[test]
    fn db_type_element_should_convert_values_to_bool() {
        let db = TestDb::new();
        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .values([[
                    ("name", "my name").into(),
                    ("is_active", 50).into(),
                    ("truths", vec![1, 0]).into(),
                ]])
                .query(),
            1,
        );
        let my_value_from_db: MyValueWithBool = db
            .exec_result(QueryBuilder::select().ids(1).query())
            .try_into()
            .unwrap();
        let expected = MyValueWithBool {
            db_id: Some(QueryId::Id(DbId(1))),
            name: "my name".to_string(),
            is_active: true,
            truths: vec![true, false],
        };
        assert_eq!(expected, my_value_from_db);
    }

    #[test]
    fn db_type_vectorized_custom_types_should_insert() {
        let db = TestDb::new();
        let my_type = MyCustomVec {
            vec: vec![Status::Active, Status::Inactive],
            attributes: vec![
                Attribute {
                    name: "name".to_string(),
                    value: "value".to_string(),
                },
                Attribute {
                    name: "name2".to_string(),
                    value: "value2".to_string(),
                },
            ],
        };
        db.exec_mut(QueryBuilder::insert().element(&my_type).query(), 2);
        let my_type_from_db: MyCustomVec = db
            .exec_result(QueryBuilder::select().ids(1).query())
            .try_into()
            .unwrap();
        assert_eq!(my_type, my_type_from_db);
    }

    #[test]
    fn db_type_user_type_should_select() {
        let db = TestDb::new();
        let mut my_value = MyValue {
            db_id: None,
            name: "my name".to_string(),
            age: 20,
        };
        let result = db.exec_mut_result(QueryBuilder::insert().element(&my_value).query());
        let my_value_from_db: MyValue = db
            .exec_result(QueryBuilder::select().elements::<MyValue>().ids(1).query())
            .try_into()
            .unwrap();
        my_value.db_id = Some(result.elements[0].id.into());
        assert_eq!(my_value, my_value_from_db);
    }

    #[test]
    fn db_type_option_some_should_roundtrip() {
        let db = TestDb::new();
        let my_value = WithOption {
            name: "my name".to_string(),
            value: Some(20),
        };
        db.exec_mut(QueryBuilder::insert().element(&my_value).query(), 2);
        let my_value_from_db: WithOption = db
            .exec_result(QueryBuilder::select().ids(1).query())
            .try_into()
            .unwrap();
        assert_eq!(my_value, my_value_from_db);
    }

    #[test]
    fn db_type_option_some_wrong_type_should_return_error() {
        let db = TestDb::new();
        let my_value = WithOption {
            name: "my name".to_string(),
            value: Some(20),
        };
        db.exec_mut(QueryBuilder::insert().element(&my_value).query(), 2);
        db.exec_mut(
            QueryBuilder::insert()
                .values([[("value", "string").into()]])
                .ids(1)
                .query(),
            1,
        );
        let err: Result<WithOption, DbError> = db
            .exec_result(QueryBuilder::select().ids(1).query())
            .try_into();
        let err_text = err
            .unwrap_err()
            .description
            .split(". (")
            .next()
            .unwrap()
            .to_owned();

        assert_eq!(
            err_text,
            "Failed to convert value of 'value': [Db:TypeError] Cannot convert 'string' to 'u64'"
        );
    }

    #[test]
    fn db_type_option_none_should_roundtrip() {
        let db = TestDb::new();
        let my_value = WithOption {
            name: "my name".to_string(),
            value: None,
        };
        db.exec_mut(QueryBuilder::insert().element(&my_value).query(), 1);
        let my_value_from_db: WithOption = db
            .exec_result(QueryBuilder::select().ids(1).query())
            .try_into()
            .unwrap();
        assert_eq!(my_value, my_value_from_db);
    }

    #[test]
    fn db_type_option_bad_value_should_return_error() {
        let db = TestDb::new();
        let my_value = WithOption {
            name: "my name".to_string(),
            value: Some(20),
        };
        db.exec_mut(QueryBuilder::insert().element(&my_value).query(), 2);
        db.exec_mut(
            QueryBuilder::insert()
                .values([[("name", 100).into()]])
                .ids(1)
                .query(),
            1,
        );
        let err: Result<WithOption, DbError> = db
            .exec_result(QueryBuilder::select().ids(1).query())
            .try_into();
        let err_text = err
            .unwrap_err()
            .description
            .split(". (")
            .next()
            .unwrap()
            .to_owned();

        assert_eq!(
            err_text,
            "Failed to convert value of 'name': [Db:TypeError] Cannot convert 'i64' to 'string'"
        );
    }

    #[test]
    fn db_type_option_missing_value_should_become_none() {
        let db = TestDb::new();
        let my_value = WithOption {
            name: "my name".to_string(),
            value: Some(20),
        };
        db.exec_mut(QueryBuilder::insert().element(&my_value).query(), 2);
        db.exec_mut(QueryBuilder::remove().values("name").ids(1).query(), 1);
        let err: Result<WithOption, DbError> = db
            .exec_result(QueryBuilder::select().ids(1).query())
            .try_into();

        assert_eq!(err.unwrap_err().description, "Key 'name' not found");
    }

    #[test]
    fn db_type_element_bad_conversion_should_return_error() {
        let element = DbElement {
            id: DbId(1),
            from: DbId::default(),
            to: DbId::default(),
            values: vec![
                ("user_id", 100_u64).into(),
                ("password", 1_i64).into(),
                ("status", Status::Active).into(),
            ],
        };

        let err: Result<User, DbError> = (&element).try_into();
        let err_text = err
            .unwrap_err()
            .description
            .split(". (")
            .next()
            .unwrap()
            .to_owned();

        assert_eq!(
            err_text,
            "Failed to convert value of 'password': [Db:TypeError] Cannot convert 'i64' to 'string'"
        );
    }

    #[test]
    fn db_type_flatten_nested_struct_should_flatten_keys() {
        #[derive(DbType, PartialEq, Debug)]
        struct Flattened {
            db_id: Option<DbId>,
            category: String,
            #[agdb(flatten)]
            custom: MyCustomVec,
        }

        let mut flattened = Flattened {
            db_id: None,
            category: "test".into(),
            custom: MyCustomVec {
                vec: vec![],
                attributes: vec![],
            },
        };

        let db = TestDb::new();
        db.exec_mut(QueryBuilder::insert().element(&flattened).query(), 3);

        let keys = db
            .exec_result(QueryBuilder::select().keys().ids(1).query())
            .elements[0]
            .values
            .iter()
            .map(|kv| kv.key.to_string())
            .collect::<Vec<String>>();

        assert_eq!(
            keys,
            vec![
                "category".to_string(),
                "vec".to_string(),
                "attributes".to_string()
            ]
        );

        let retrieved: Flattened = db
            .exec_result(
                QueryBuilder::select()
                    .elements::<Flattened>()
                    .ids(1)
                    .query(),
            )
            .try_into()
            .unwrap();

        flattened.db_id = Some(DbId(1));
        assert_eq!(flattened, retrieved);
    }

    #[test]
    fn db_type_from_db_element_duplicate_keys_should_take_the_first_value() {
        #[derive(DbType, PartialEq, Debug)]
        struct Named {
            name: String,
            age: Option<u64>,
        }

        let element = DbElement {
            id: DbId(1),
            from: DbId::default(),
            to: DbId::default(),
            values: vec![
                ("name", "first").into(),
                (1, 2).into(),
                ("age", 1_u64).into(),
                ("name", "second").into(),
                ("age", 2_u64).into(),
            ],
        };

        assert_eq!(
            Named::from_db_element(element).unwrap(),
            Named {
                name: "first".into(),
                age: Some(1),
            }
        );
    }

    #[test]
    fn db_type_flatten_multiple_nested_structs_should_fill_each() {
        #[derive(DbType, PartialEq, Debug)]
        struct Address {
            street: String,
        }

        #[derive(DbType, PartialEq, Debug)]
        struct Contact {
            db_id: DbId,
            phone: String,
        }

        #[derive(DbType, PartialEq, Debug)]
        struct Person {
            db_id: Option<DbId>,
            name: String,
            #[agdb(flatten)]
            address: Address,
            #[agdb(flatten)]
            contact: Option<Contact>,
            #[agdb(flatten)]
            missing: Option<MyValue>,
        }

        let element = DbElement {
            id: DbId(3),
            from: DbId::default(),
            to: DbId::default(),
            values: vec![
                ("phone", "123").into(),
                ("name", "joe").into(),
                ("street", "main").into(),
            ],
        };

        assert_eq!(
            Person::from_db_element(element).unwrap(),
            Person {
                db_id: Some(DbId(3)),
                name: "joe".into(),
                address: Address {
                    street: "main".into()
                },
                contact: Some(Contact {
                    db_id: DbId(3),
                    phone: "123".into()
                }),
                missing: None,
            }
        );
    }

    #[test]
    fn db_type_flatten_should_see_keys_of_the_outer_struct() {
        #[derive(DbType, PartialEq, Debug)]
        struct Inner {
            name: String,
            extra: u64,
        }

        #[derive(DbType, PartialEq, Debug)]
        struct Outer {
            name: String,
            #[agdb(flatten)]
            inner: Inner,
        }

        let element = DbElement {
            id: DbId(1),
            from: DbId::default(),
            to: DbId::default(),
            values: vec![("name", "joe").into(), ("extra", 7_u64).into()],
        };

        assert_eq!(
            Outer::from_db_element(element).unwrap(),
            Outer {
                name: "joe".into(),
                inner: Inner {
                    name: "joe".into(),
                    extra: 7,
                },
            }
        );
    }

    #[test]
    fn db_type_try_from_element_should_convert_by_value_and_by_reference() {
        #[derive(DbType, PartialEq, Debug)]
        struct Named {
            name: String,
        }

        let element = DbElement {
            id: DbId(1),
            from: DbId::default(),
            to: DbId::default(),
            values: vec![("name", "joe").into()],
        };

        let by_reference = Named::try_from(&element).unwrap();
        let by_value = Named::try_from(element).unwrap();

        assert_eq!(by_reference, by_value);
        assert_eq!(by_value.name, "joe");
    }

    #[test]
    fn db_type_skip_field_should_omit_field() {
        #[derive(DbType, PartialEq, Debug)]
        struct Skipped {
            db_id: Option<DbId>,
            category: String,
            #[agdb(skip)]
            custom: MyCustomVec,
        }

        let db = TestDb::new();
        let mut skipped = Skipped {
            db_id: None,
            category: "category".to_string(),
            custom: MyCustomVec::default(),
        };
        db.exec_mut(QueryBuilder::insert().element(&skipped).query(), 1);
        let keys = db
            .exec_result(QueryBuilder::select().keys().ids(1).query())
            .elements[0]
            .values
            .iter()
            .map(|kv| kv.key.to_string())
            .collect::<Vec<String>>();

        assert_eq!(keys, vec!["category".to_string()]);

        let retrieved: Skipped = db
            .exec_result(QueryBuilder::select().elements::<Skipped>().ids(1).query())
            .try_into()
            .unwrap();

        skipped.db_id = Some(DbId(1));
        assert_eq!(skipped, retrieved);
    }

    #[test]
    fn db_type_rename_field_should_use_new_key() {
        #[derive(DbType, PartialEq, Debug)]
        struct Renamed {
            db_id: Option<DbId>,
            #[agdb(rename = "category_name")]
            category: String,
        }

        let db = TestDb::new();
        let mut renamed = Renamed {
            db_id: None,
            category: "category".to_string(),
        };
        db.exec_mut(QueryBuilder::insert().element(&renamed).query(), 1);
        let keys = db
            .exec_result(QueryBuilder::select().keys().ids(1).query())
            .elements[0]
            .values
            .iter()
            .map(|kv| kv.key.to_string())
            .collect::<Vec<String>>();

        assert_eq!(keys, vec!["category_name".to_string()]);

        let retrieved: Renamed = db
            .exec_result(QueryBuilder::select().elements::<Renamed>().ids(1).query())
            .try_into()
            .unwrap();

        renamed.db_id = Some(DbId(1));
        assert_eq!(renamed, retrieved);
    }

    #[test]
    fn db_type_rename_field_to_db_id_should_map_to_db_id() {
        #[derive(DbType, PartialEq, Debug)]
        struct Renamed {
            #[agdb(rename = "db_id")]
            id: String,
        }

        let renamed = Renamed { id: "id".into() };

        assert_eq!(renamed.to_db_values(), vec![("db_id", "id").into()]);
    }

    #[test]
    fn db_type_option_of_non_clone_type_should_roundtrip() {
        #[derive(PartialEq, Debug)]
        struct Name(String);

        impl From<&Name> for DbValue {
            fn from(name: &Name) -> Self {
                name.0.as_str().into()
            }
        }

        impl TryFrom<DbValue> for Name {
            type Error = DbError;

            fn try_from(value: DbValue) -> Result<Self, Self::Error> {
                Ok(Name(value.to_string()))
            }
        }

        #[derive(DbType, PartialEq, Debug)]
        struct S {
            name: Option<Name>,
        }

        let s = S {
            name: Some(Name("name".into())),
        };

        assert_eq!(s.to_db_values(), vec![("name", "name").into()]);
    }

    #[test]
    fn db_type_skip_generic_should_omit_field() {
        #[derive(DbType)]
        struct S {
            db_id: Option<DbId>,
            name: String,
            #[agdb(skip)]
            _generic: std::sync::Arc<u64>,
        }

        let _ = S {
            db_id: None,
            name: "test".to_string(),
            _generic: std::sync::Arc::new(42),
        };
    }

    #[test]
    fn db_type_db_id_without_option_should_map_to_db_id() {
        #[derive(DbType, PartialEq)]
        struct S {
            db_id: DbId,
            name: String,
        }

        let db = TestDb::new();
        db.exec_mut(
            QueryBuilder::insert()
                .element(&S {
                    db_id: DbId::default(),
                    name: "name".to_string(),
                })
                .query(),
            1,
        );
        let s: S = db
            .exec_result(QueryBuilder::select().elements::<S>().ids(1).query())
            .try_into()
            .unwrap();
        assert_eq!(s.db_id, DbId(1));
        assert_eq!(s.name, "name");
    }

    #[test]
    fn db_type_db_element_derive_should_support_element_id() {
        #[derive(DbElement)]
        struct Type1 {
            db_id: DbId,
            name: String,
        }

        #[derive(DbElement)]
        struct Type2 {
            db_id: DbId,
            name: String,
        }

        let db = TestDb::new();
        let root_id = db
            .exec_mut_result(QueryBuilder::insert().nodes().aliases("root").query())
            .elements[0]
            .id;
        let ty1 = db
            .exec_mut_result(
                QueryBuilder::insert()
                    .element(&Type1 {
                        db_id: DbId::default(),
                        name: "type1".to_string(),
                    })
                    .query(),
            )
            .elements[0]
            .id;
        let ty2 = db
            .exec_mut_result(
                QueryBuilder::insert()
                    .element(&Type2 {
                        db_id: DbId::default(),
                        name: "type2".to_string(),
                    })
                    .query(),
            )
            .elements[0]
            .id;
        db.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from(root_id)
                .to([ty1, ty2])
                .query(),
            2,
        );

        let ty1_result: Vec<Type1> = db
            .exec_result(
                QueryBuilder::select()
                    .elements::<Type1>()
                    .search()
                    .from("root")
                    .query(),
            )
            .try_into()
            .unwrap();

        assert_eq!(ty1_result.len(), 1);
        assert_eq!(ty1_result[0].name, "type1");
    }

    #[test]
    fn db_type_element_by_value_should_insert() {
        #[derive(DbElement)]
        struct Type1 {
            name: String,
        }

        let db = TestDb::new();

        db.exec_mut(
            QueryBuilder::insert()
                .element(Type1 {
                    name: "test".to_string(),
                })
                .query(),
            2,
        );
    }

    #[test]
    fn db_type_implicit_and_explicit_condition_should_filter_by_element_id() {
        #[derive(Debug, DbElement)]
        struct S {
            title: String,
        }

        let db = DbMemory::new("").unwrap();
        db.exec_mut(QueryBuilder::insert().nodes().aliases("root").query())
            .unwrap();
        db.exec_mut(
            QueryBuilder::insert()
                .element(S {
                    title: "test".to_string(),
                })
                .query(),
        )
        .unwrap();
        db.exec_mut(QueryBuilder::insert().edges().from("root").to(2).query())
            .unwrap();

        let _result: S = db
            .exec(
                QueryBuilder::select()
                    .elements::<S>()
                    .search()
                    .from("root")
                    .where_()
                    .node()
                    .or()
                    .edge()
                    .query(),
            )
            .unwrap()
            .try_into()
            .unwrap();
    }

    #[test]
    fn db_type_flatten_should_respect_parent_element_id() {
        let db = DbMemory::new("").unwrap();

        #[derive(Clone, Debug, PartialEq, DbElement)]
        struct Name {
            #[agdb(rename = "first_name")]
            first: String,
            #[agdb(rename = "last_name")]
            last: String,
        }

        #[derive(Clone, Debug, PartialEq)]
        struct Name2 {
            first: String,
            last: String,
        }

        #[derive(Clone, Debug, PartialEq, DbValue, DbSerialize)]
        struct Name3 {
            first: String,
            last: String,
        }

        #[derive(Clone, Debug, PartialEq, DbElement)]
        struct Person {
            name2: Name2,
            name3: Name3,
            #[agdb(flatten)]
            name: Name,
            age: u64,
        }

        impl From<Name2> for DbValue {
            fn from(name2: Name2) -> Self {
                format!("{} {}", name2.first, name2.last).into()
            }
        }

        impl TryFrom<DbValue> for Name2 {
            type Error = DbError;

            fn try_from(value: DbValue) -> Result<Self, Self::Error> {
                let value_str = value.string()?;
                let parts: Vec<&str> = value_str.split_whitespace().collect();
                if parts.len() != 2 {
                    return Err(DbError::serialization(
                        agdb::DbErrorType::NotEnoughData,
                        "Invalid format for Name2. Expected 'first last'.",
                    ));
                }
                Ok(Name2 {
                    first: parts[0].to_string(),
                    last: parts[1].to_string(),
                })
            }
        }

        let expected = Person {
            name: Name {
                first: "John".to_owned(),
                last: "Doe".to_owned(),
            },
            name2: Name2 {
                first: "John".to_owned(),
                last: "Doe".to_owned(),
            },
            name3: Name3 {
                first: "John".to_owned(),
                last: "Doe".to_owned(),
            },
            age: 30,
        };

        db.exec_mut(QueryBuilder::insert().nodes().aliases("root").query())
            .unwrap();

        let person_id = db
            .exec_mut(QueryBuilder::insert().element(&expected).query())
            .unwrap()
            .elements[0]
            .id;

        db.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from("root")
                .to(person_id)
                .query(),
        )
        .unwrap();

        let raw = db
            .exec(QueryBuilder::select().ids(person_id).query())
            .unwrap();
        let db_element_ids = raw.elements[0]
            .values
            .iter()
            .filter_map(|kv| {
                if let Ok(key) = kv.key.string()
                    && key == "db_element_id"
                {
                    return kv.value.string().ok().map(ToOwned::to_owned);
                }
                None
            })
            .collect::<Vec<String>>();
        assert_eq!(db_element_ids, vec!["Person".to_string()]);

        let by_last_name: Person = db
            .exec(
                QueryBuilder::select()
                    .element::<Person>()
                    .search()
                    .from("root")
                    .where_()
                    .key("last_name")
                    .value(Comparison::StartsWith("Doe".into()))
                    .query(),
            )
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(by_last_name, expected);

        let by_name2_contains: Person = db
            .exec(
                QueryBuilder::select()
                    .element::<Person>()
                    .search()
                    .from("root")
                    .where_()
                    .key("name2")
                    .value(Comparison::Contains("Doe".into()))
                    .query(),
            )
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(by_name2_contains, expected);

        let by_name3_contains: Person = db
            .exec(
                QueryBuilder::select()
                    .element::<Person>()
                    .search()
                    .from("root")
                    .where_()
                    .key("name3")
                    .value(&expected.name3)
                    .query(),
            )
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(by_name3_contains, expected);
    }

    #[test]
    fn db_type_vec_custom_type_search_contains_should_match() {
        let db = TestDb::new();
        db.exec_mut(QueryBuilder::insert().nodes().aliases(["root"]).query(), 1);

        let attrs1 = vec![
            Attribute {
                name: "color".to_string(),
                value: "red".to_string(),
            },
            Attribute {
                name: "size".to_string(),
                value: "large".to_string(),
            },
        ];
        let attrs2 = vec![Attribute {
            name: "shape".to_string(),
            value: "circle".to_string(),
        }];

        let nodes = db.exec_mut_result(QueryBuilder::insert().nodes().count(2).query());
        db.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from("root")
                .to(&nodes)
                .query(),
            2,
        );
        db.exec_mut(
            QueryBuilder::insert()
                .values([
                    [("attributes", attrs1.clone()).into()],
                    [("attributes", attrs2.clone()).into()],
                ])
                .ids(&nodes)
                .query(),
            2,
        );

        let result = db.exec_result(QueryBuilder::select().ids(nodes.elements[0].id).query());
        let attrs_back: Vec<Attribute> = result.elements[0]
            .values
            .iter()
            .find(|kv| kv.key == DbValue::String("attributes".to_string()))
            .unwrap()
            .value
            .clone()
            .try_into()
            .unwrap();
        assert_eq!(attrs_back, attrs1);

        let target: DbValue = Attribute {
            name: "size".to_string(),
            value: "large".to_string(),
        }
        .into();
        let found = db.exec_result(
            QueryBuilder::search()
                .from("root")
                .where_()
                .key("attributes")
                .value(Comparison::Contains(target))
                .query(),
        );
        assert!(found.elements.iter().any(|e| e.id == nodes.elements[0].id));
        assert!(!found.elements.iter().any(|e| e.id == nodes.elements[1].id));
    }

    #[test]
    fn db_type_vec_custom_type_search_starts_with_should_match() {
        let db = TestDb::new();
        db.exec_mut(QueryBuilder::insert().nodes().aliases(["root"]).query(), 1);

        let statuses = vec![Status::Active, Status::Inactive, Status::Active];
        let nodes = db.exec_mut_result(QueryBuilder::insert().nodes().count(1).query());
        db.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from("root")
                .to(&nodes)
                .query(),
            1,
        );
        db.exec_mut(
            QueryBuilder::insert()
                .values([[("statuses", statuses.clone()).into()]])
                .ids(&nodes)
                .query(),
            1,
        );

        let first: DbValue = Status::Active.into();
        let found = db.exec_result(
            QueryBuilder::search()
                .from("root")
                .where_()
                .key("statuses")
                .value(Comparison::StartsWith(first))
                .query(),
        );
        assert!(found.elements.iter().any(|e| e.id == nodes.elements[0].id));

        let wrong: DbValue = Status::Inactive.into();
        let found = db.exec_result(
            QueryBuilder::search()
                .from("root")
                .where_()
                .key("statuses")
                .value(Comparison::StartsWith(wrong))
                .query(),
        );
        assert!(!found.elements.iter().any(|e| e.id == nodes.elements[0].id));
    }

    #[test]
    fn db_type_vec_custom_type_search_ends_with_should_match() {
        let db = TestDb::new();
        db.exec_mut(QueryBuilder::insert().nodes().aliases(["root"]).query(), 1);

        let statuses = vec![Status::Inactive, Status::Active];
        let nodes = db.exec_mut_result(QueryBuilder::insert().nodes().count(1).query());
        db.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from("root")
                .to(&nodes)
                .query(),
            1,
        );
        db.exec_mut(
            QueryBuilder::insert()
                .values([[("statuses", statuses.clone()).into()]])
                .ids(&nodes)
                .query(),
            1,
        );

        let last: DbValue = Status::Active.into();
        let found = db.exec_result(
            QueryBuilder::search()
                .from("root")
                .where_()
                .key("statuses")
                .value(Comparison::EndsWith(last))
                .query(),
        );
        assert!(found.elements.iter().any(|e| e.id == nodes.elements[0].id));

        let wrong: DbValue = Status::Inactive.into();
        let found = db.exec_result(
            QueryBuilder::search()
                .from("root")
                .where_()
                .key("statuses")
                .value(Comparison::EndsWith(wrong))
                .query(),
        );
        assert!(!found.elements.iter().any(|e| e.id == nodes.elements[0].id));
    }

    #[test]
    fn db_type_vec_custom_type_amend_add_should_add_value() {
        let db = TestDb::new();

        let initial = vec![Attribute {
            name: "color".to_string(),
            value: "red".to_string(),
        }];
        let extra = vec![Attribute {
            name: "size".to_string(),
            value: "large".to_string(),
        }];

        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .values([[("attributes", initial.clone()).into()]])
                .query(),
            1,
        );

        db.exec_mut(
            QueryBuilder::insert()
                .amend([[("attributes", extra.clone()).into()]])
                .ids(1)
                .query(),
            1,
        );

        let result = db.exec_result(QueryBuilder::select().ids(1).query());
        let attrs_back: Vec<Attribute> = result.elements[0]
            .values
            .iter()
            .find(|kv| kv.key == DbValue::String("attributes".to_string()))
            .unwrap()
            .value
            .clone()
            .try_into()
            .unwrap();
        assert_eq!(attrs_back.len(), 2);
        assert_eq!(attrs_back[0], initial[0]);
        assert_eq!(attrs_back[1], extra[0]);
    }

    #[test]
    fn db_type_vec_custom_type_amend_remove_should_remove_value() {
        let db = TestDb::new();

        let initial = vec![
            Attribute {
                name: "color".to_string(),
                value: "red".to_string(),
            },
            Attribute {
                name: "size".to_string(),
                value: "large".to_string(),
            },
            Attribute {
                name: "weight".to_string(),
                value: "heavy".to_string(),
            },
        ];
        let to_remove = vec![Attribute {
            name: "size".to_string(),
            value: "large".to_string(),
        }];

        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .values([[("attributes", initial.clone()).into()]])
                .query(),
            1,
        );

        db.exec_mut(
            QueryBuilder::remove()
                .amend([[("attributes", to_remove.clone()).into()]])
                .ids(1)
                .query(),
            1,
        );

        let result = db.exec_result(QueryBuilder::select().ids(1).query());
        let attrs_back: Vec<Attribute> = result.elements[0]
            .values
            .iter()
            .find(|kv| kv.key == DbValue::String("attributes".to_string()))
            .unwrap()
            .value
            .clone()
            .try_into()
            .unwrap();
        assert_eq!(attrs_back.len(), 2);
        assert_eq!(attrs_back[0], initial[0]);
        assert_eq!(attrs_back[1], initial[2]);
    }

    #[test]
    fn db_type_vec_custom_type_amend_or_should_fall_back_to_add() {
        let db = TestDb::new();

        let initial = vec![Status::Active];
        let extra = vec![Status::Inactive];

        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .values([[("statuses", initial.clone()).into()]])
                .query(),
            1,
        );

        db.exec_mut(
            QueryBuilder::insert()
                .amend_or([[("statuses", extra.clone()).into()]])
                .ids(1)
                .query(),
            1,
        );

        let result = db.exec_result(QueryBuilder::select().ids(1).query());
        let statuses_back: Vec<Status> = result.elements[0]
            .values
            .iter()
            .find(|kv| kv.key == DbValue::String("statuses".to_string()))
            .unwrap()
            .value
            .clone()
            .try_into()
            .unwrap();
        assert_eq!(statuses_back, vec![Status::Active, Status::Inactive]);
    }

    #[test]
    fn db_type_vectorized_custom_types_should_insert_with_search() {
        let db = TestDb::new();
        db.exec_mut(QueryBuilder::insert().nodes().aliases(["root"]).query(), 1);

        let my_type = MyCustomVec {
            vec: vec![Status::Active, Status::Inactive],
            attributes: vec![
                Attribute {
                    name: "name".to_string(),
                    value: "value".to_string(),
                },
                Attribute {
                    name: "name2".to_string(),
                    value: "value2".to_string(),
                },
            ],
        };
        db.exec_mut(QueryBuilder::insert().element(&my_type).query(), 2);
        db.exec_mut(QueryBuilder::insert().edges().from("root").to(2).query(), 1);

        let target: DbValue = Attribute {
            name: "name".to_string(),
            value: "value".to_string(),
        }
        .into();
        let found = db.exec_result(
            QueryBuilder::search()
                .from("root")
                .where_()
                .key("attributes")
                .value(Comparison::Contains(target))
                .query(),
        );
        assert!(found.elements.iter().any(|e| e.id.0 == 2));

        let target: DbValue = Status::Inactive.into();
        let found = db.exec_result(
            QueryBuilder::search()
                .from("root")
                .where_()
                .key("vec")
                .value(Comparison::Contains(target))
                .query(),
        );
        assert!(found.elements.iter().any(|e| e.id.0 == 2));
    }
}

mod serialize {
    use super::*;

    #[test]
    fn serialize_derived_struct_should_roundtrip() {
        #[derive(DbSerialize, Debug, PartialEq)]
        struct S {
            f1: u64,
            f2: u64,
        }

        let s = S { f1: 1, f2: 2 };
        let serialized = s.serialize();
        let deserialized = S::deserialize(&serialized).unwrap();

        assert_eq!(s, deserialized);
    }

    #[test]
    fn serialize_derived_tuple_should_roundtrip() {
        #[derive(DbSerialize, Debug, PartialEq)]
        struct S(u64, u64);

        let s = S(1, 2);
        let serialized = s.serialize();
        let deserialized = S::deserialize(&serialized).unwrap();

        assert_eq!(s, deserialized);
    }

    #[test]
    fn serialize_derived_generic_should_roundtrip() {
        #[derive(DbSerialize, Debug, PartialEq)]
        struct Wrapper<T> {
            id: u64,
            value: T,
        }

        #[derive(DbSerialize, Debug, PartialEq)]
        enum Message<T> {
            Empty,
            Values(Vec<T>),
            Named { label: Option<String>, value: T },
        }

        for message in [
            Message::Empty,
            Message::Values(vec![(1_u64, "a".to_string())]),
            Message::Named {
                label: None,
                value: (2_u64, "b".to_string()),
            },
        ] {
            let wrapper = Wrapper {
                id: 1,
                value: message,
            };
            let serialized = wrapper.serialize();

            assert_eq!(serialized.len() as u64, wrapper.serialized_size());
            assert_eq!(Wrapper::deserialize(&serialized).unwrap(), wrapper);
        }
    }

    #[test]
    fn serialize_derived_enum_unit_should_roundtrip() {
        let s = MyE::A;
        let serialized = s.serialize();
        let deserialized = MyE::deserialize(&serialized).unwrap();

        assert_eq!(s, deserialized);
    }

    #[test]
    fn serialize_derived_enum_tuple_should_roundtrip() {
        let s = MyE::B(1);
        let serialized = s.serialize();
        let deserialized = MyE::deserialize(&serialized).unwrap();

        assert_eq!(s, deserialized);
    }

    #[test]
    fn serialize_derived_enum_tuple_multiple_should_roundtrip() {
        let s = MyE::C(1, 2);
        let serialized = s.serialize();
        let deserialized = MyE::deserialize(&serialized).unwrap();

        assert_eq!(s, deserialized);
    }

    #[test]
    fn serialize_derived_enum_nested_struct_should_roundtrip() {
        let s = MyE::D(S3(S2(S1 { f1: 1 }), S2(S1 { f1: 2 })));
        let serialized = s.serialize();
        let deserialized = MyE::deserialize(&serialized).unwrap();

        assert_eq!(s, deserialized);
    }

    #[test]
    fn serialize_derived_enum_nested_enum_should_roundtrip() {
        let s = MyE::E(MyOtherEnum::A);
        let serialized = s.serialize();
        let deserialized = MyE::deserialize(&serialized).unwrap();

        assert_eq!(s, deserialized);
    }

    #[test]
    fn serialize_derived_enum_struct_should_roundtrip() {
        let s = MyE::F { f1: 1, f2: 2 };
        let serialized = s.serialize();
        let deserialized = MyE::deserialize(&serialized).unwrap();

        assert_eq!(s, deserialized);
    }

    #[test]
    fn serialize_derived_empty_struct_should_roundtrip() {
        #[derive(DbSerialize, PartialEq, Debug)]

        struct S {}

        let s = S {};
        let serialized = s.serialize();
        let deserialized = S::deserialize(&serialized).unwrap();
        assert_eq!(s, deserialized);
    }

    #[test]
    fn serialize_derived_vec_t_should_roundtrip() {
        #[derive(DbSerialize)]
        struct MyVec<T: AgdbSerialize> {
            values: Vec<T>,
        }
        let _ = MyVec {
            values: vec![1_u64, 2_u64],
        };
    }

    #[test]
    fn serialize_derived_query_types_should_roundtrip() {
        for amend in [
            agdb::Amend::None,
            agdb::Amend::Add,
            agdb::Amend::Remove,
            agdb::Amend::AddBitwise(agdb::BitwiseOp::Or),
        ] {
            assert_eq!(agdb::Amend::deserialize(&amend.serialize()).unwrap(), amend);
        }

        for comparison in [
            Comparison::Equal(1_i64.into()),
            Comparison::Contains(2_u64.into()),
            Comparison::Any(vec![3_i64, 4].into()),
        ] {
            assert_eq!(
                Comparison::deserialize(&comparison.serialize()).unwrap(),
                comparison
            );
        }

        let result = QueryResult {
            result: 1,
            elements: vec![DbElement {
                id: DbId(1),
                from: DbId(0),
                to: DbId(0),
                values: vec![("k", 1_i64).into()],
            }],
        };
        assert_eq!(
            QueryResult::deserialize(&result.serialize()).unwrap(),
            result
        );
    }

    #[test]
    fn serialize_search_and_insert_values_queries_should_roundtrip() {
        let search = QueryBuilder::search()
            .from("root")
            .where_()
            .key("k")
            .value(Comparison::Equal(1.into()))
            .query();
        let insert = QueryBuilder::insert()
            .values([[("k", 1).into()]])
            .ids("root")
            .query();

        assert_eq!(
            agdb::SearchQuery::deserialize(&search.serialize()).unwrap(),
            search
        );
        assert_eq!(
            agdb::InsertValuesQuery::deserialize(&insert.serialize()).unwrap(),
            insert
        );
    }
}

mod db_value {
    use super::*;

    #[test]
    fn db_value_derived_vec_t_should_roundtrip() {
        #[derive(DbValue, DbSerialize)]
        struct MyVec<T: AgdbSerialize> {
            values: Vec<T>,
        }
    }
}
