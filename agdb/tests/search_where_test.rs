mod test_db;

use agdb::Comparison;
use agdb::CountComparison;
use agdb::DbId;
use agdb::DbKeyOrder;
use agdb::DbType;
use agdb::DbValue;
use agdb::FileStorageMemoryMapped;
use agdb::KeyValueComparison;
use agdb::QueryBuilder;
use agdb::QueryConditionData;
use test_db::TestDb;

#[track_caller]
fn create_db() -> TestDb<FileStorageMemoryMapped> {
    let db = TestDb::new();
    //1, 2, 3
    db.exec_mut(
        QueryBuilder::insert()
            .nodes()
            .aliases(["root", "users", "docs"])
            .query(),
        3,
    );
    //-1, -2
    db.exec_mut(
        QueryBuilder::insert()
            .edges()
            .from("root")
            .to(["users", "docs"])
            .query(),
        2,
    );
    //4, 5, 6
    let docs = db.exec_mut_result(
        QueryBuilder::insert()
            .nodes()
            .values([
                [
                    ("name", "notes").into(),
                    ("content", vec!["abc", "def", "ghi"]).into(),
                ],
                [
                    ("name", "book").into(),
                    (
                        "content",
                        "Lorem ipsum dolor sit amet, consectetur adipiscing elit",
                    )
                        .into(),
                ],
                [
                    ("name", "shopping list").into(),
                    ("content", vec!["apples", "oranges"]).into(),
                ],
            ])
            .query(),
    );
    //-3, -4, -5
    db.exec_mut(
        QueryBuilder::insert()
            .edges()
            .from("docs")
            .to(&docs)
            .query(),
        3,
    );
    //7, 8, 9, 10, 11
    let users = db.exec_mut_result(
        QueryBuilder::insert()
            .nodes()
            .values([
                [
                    ("id", 1).into(),
                    ("username", "user_1").into(),
                    ("active", 1).into(),
                    ("registered", 10).into(),
                ],
                [
                    ("id", 2).into(),
                    ("username", "user_2").into(),
                    ("active", 0).into(),
                    ("registered", 20).into(),
                ],
                [
                    ("id", 3).into(),
                    ("username", "user_3").into(),
                    ("active", 1).into(),
                    ("registered", 30).into(),
                ],
                [
                    ("id", 4).into(),
                    ("username", "user_4").into(),
                    ("active", 1).into(),
                    ("registered", 40).into(),
                ],
                [
                    ("id", 5).into(),
                    ("username", "user_5").into(),
                    ("active", 0).into(),
                    ("registered", 50).into(),
                ],
            ])
            .query(),
    );
    //-6, -7, -8, -9, -10
    db.exec_mut(
        QueryBuilder::insert()
            .edges()
            .from("users")
            .to(&users)
            .query(),
        5,
    );
    //-11, -12, -13
    db.exec_mut(
        QueryBuilder::insert()
            .edges()
            .from([
                users.elements[0].id,
                users.elements[2].id,
                users.elements[3].id,
            ])
            .to([
                docs.elements[1].id,
                docs.elements[0].id,
                docs.elements[2].id,
            ])
            .values([
                [("type", "writes").into()],
                [("type", "owns").into()],
                [("type", "owns").into()],
            ])
            .query(),
        3,
    );

    db
}

mod search_query {
    use super::*;

    mod query {
        use super::*;

        mod process {
            use super::*;

            #[test]
            fn process_from_where_keys_should_return_matching_elements() {
                let db = create_db();
                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .where_()
                        .keys(["username", "id"])
                        .query(),
                    &[11, 10, 9, 8, 7],
                );
            }

            #[test]
            fn process_from_where_distance_should_return_matching_elements() {
                let db = create_db();
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .distance(CountComparison::LessThan(3))
                        .query(),
                    &[1, -2, -1, 3, 2],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .distance(CountComparison::LessThanOrEqual(2))
                        .query(),
                    &[1, -2, -1, 3, 2],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .neighbor()
                        .query(),
                    &[3, 2],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .distance(CountComparison::GreaterThan(1))
                        .and()
                        .distance(CountComparison::LessThan(3))
                        .query(),
                    &[3, 2],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .distance(CountComparison::GreaterThanOrEqual(2))
                        .and()
                        .distance(CountComparison::LessThan(3))
                        .query(),
                    &[3, 2],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .distance(CountComparison::NotEqual(1))
                        .and()
                        .distance(CountComparison::LessThan(3))
                        .query(),
                    &[1, 3, 2],
                );
            }

            #[test]
            fn process_from_where_edge_count_test_should_return_matching_elements() {
                let db = create_db();
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .edge_count(CountComparison::GreaterThan(2))
                        .query(),
                    &[3, 2],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .edge_count_from(CountComparison::GreaterThan(1))
                        .query(),
                    &[1, 3, 2],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .edge_count_to(CountComparison::GreaterThan(1))
                        .query(),
                    &[6, 5, 4],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .edge_count(CountComparison::GreaterThanOrEqual(2))
                        .query(),
                    &[1, 3, 2, 6, 5, 4, 10, 9, 7],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .edge_count(CountComparison::LessThanOrEqual(2))
                        .query(),
                    &[1, 6, 5, 4, 11, 10, 9, 8, 7],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .edge_count(CountComparison::LessThan(2))
                        .query(),
                    &[11, 8],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .edge_count(2)
                        .query(),
                    &[1, 6, 5, 4, 10, 9, 7],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .edge_count(CountComparison::NotEqual(2))
                        .query(),
                    &[3, 2, 11, 8],
                );
            }

            #[test]
            fn process_from_where_node_edge_should_return_matching_elements() {
                let db = create_db();
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .node()
                        .and()
                        .not()
                        .ids([1, 2, 3])
                        .and()
                        .not_beyond()
                        .ids("users")
                        .query(),
                    &[6, 5, 4],
                );
                db.exec_ids(
                    QueryBuilder::search().from("docs").where_().edge().query(),
                    &[-5, -4, -3],
                );
            }

            #[test]
            fn process_from_where_ids_should_return_matching_elements() {
                let db = create_db();
                db.exec_ids(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .ids(["docs", "users"])
                        .and()
                        .not_beyond()
                        .ids(["docs", "users"])
                        .query(),
                    &[3, 2],
                );
            }

            #[test]
            fn process_from_where_key_value_should_return_matching_elements() {
                let db = create_db();
                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .order_by([DbKeyOrder::Asc("id".into())])
                        .where_()
                        .key("active")
                        .value(1)
                        .query(),
                    &[7, 9, 10],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .order_by([DbKeyOrder::Asc("id".into())])
                        .where_()
                        .key("active")
                        .value(Comparison::NotEqual(1.into()))
                        .query(),
                    &[8, 11],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .order_by([DbKeyOrder::Asc("id".into())])
                        .where_()
                        .key("active")
                        .value(Comparison::LessThan(1.into()))
                        .query(),
                    &[8, 11],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .order_by([DbKeyOrder::Asc("id".into())])
                        .where_()
                        .key("active")
                        .value(Comparison::LessThanOrEqual(1.into()))
                        .query(),
                    &[7, 8, 9, 10, 11],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .order_by([DbKeyOrder::Desc("id".into())])
                        .where_()
                        .key("active")
                        .value(Comparison::GreaterThan(0.into()))
                        .query(),
                    &[10, 9, 7],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .order_by([DbKeyOrder::Desc("id".into())])
                        .where_()
                        .key("active")
                        .value(Comparison::GreaterThanOrEqual(0.into()))
                        .query(),
                    &[11, 10, 9, 8, 7],
                );
            }

            #[test]
            fn process_from_where_where_should_return_matching_elements() {
                let db = create_db();
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .where_()
                        .key("active")
                        .value(1)
                        .or()
                        .key("active")
                        .value(0)
                        .end_where()
                        .or()
                        .where_()
                        .edge()
                        .and()
                        .key("type")
                        .value("writes")
                        .query(),
                    &[11, 10, 9, 8, 7, -11],
                );
            }

            #[test]
            fn process_from_limit_offset_where_should_return_matching_elements() {
                let db = create_db();
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .limit(2)
                        .where_()
                        .node()
                        .and()
                        .not()
                        .ids([1, 2, 3])
                        .and()
                        .not_beyond()
                        .ids("users")
                        .query(),
                    &[6, 5],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .offset(1)
                        .where_()
                        .node()
                        .and()
                        .not()
                        .ids([1, 2, 3])
                        .and()
                        .not_beyond()
                        .ids("users")
                        .query(),
                    &[5, 4],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .offset(1)
                        .limit(1)
                        .where_()
                        .node()
                        .and()
                        .not()
                        .ids([1, 2, 3])
                        .and()
                        .not_beyond()
                        .ids("users")
                        .query(),
                    &[5],
                );
            }

            #[test]
            fn process_from_to_where_should_return_matching_elements() {
                let db = create_db();

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .to(5)
                        .where_()
                        .not_beyond()
                        .ids("docs")
                        .and()
                        .keys("id")
                        .query(),
                    &[7.into()],
                )
            }

            #[test]
            fn process_from_to_where_filter_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["start", "end"])
                        .query(),
                    2,
                );
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from(["start", "start"])
                        .to(["end", "end"])
                        .values([vec![], vec![("key", 1).into()]])
                        .query(),
                    2,
                );

                db.exec_ids(
                    QueryBuilder::search().from("start").to("end").query(),
                    &[1, -1, 2],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("start")
                        .to("end")
                        .where_()
                        .keys("key")
                        .query(),
                    &[-2],
                );
            }

            #[test]
            fn process_from_where_key_value_contains_should_return_matching_elements() {
                let db = create_db();
                db.exec_ids(
                    QueryBuilder::search()
                        .from("docs")
                        .where_()
                        .key("content")
                        .value(Comparison::Contains("apples".into()))
                        .query(),
                    &[6],
                );
            }

            #[test]
            fn process_path_with_distance_should_return_matching_elements() {
                let db = create_db();
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .to("users")
                        .where_()
                        .distance(CountComparison::LessThanOrEqual(2))
                        .query(),
                    &[1, -1, 2],
                );
            }

            #[test]
            fn process_where_distance_default_should_compare_equal() {
                let query = QueryBuilder::search()
                    .from("root")
                    .where_()
                    .neighbor()
                    .query();

                assert_eq!(
                    query.conditions[0].data,
                    QueryConditionData::Distance(2.into())
                );
            }

            #[test]
            fn process_where_edge_count_default_should_compare_equal() {
                let query = QueryBuilder::search()
                    .from("root")
                    .where_()
                    .edge_count(1)
                    .and()
                    .edge_count_from(2)
                    .and()
                    .edge_count_to(3)
                    .query();

                assert_eq!(
                    query.conditions[0].data,
                    QueryConditionData::EdgeCount(1.into())
                );

                assert_eq!(
                    query.conditions[1].data,
                    QueryConditionData::EdgeCountFrom(2.into())
                );

                assert_eq!(
                    query.conditions[2].data,
                    QueryConditionData::EdgeCountTo(3.into())
                );
            }

            #[test]
            fn process_where_key_value_default_should_compare_equal() {
                let query = QueryBuilder::search()
                    .from("root")
                    .where_()
                    .key("active")
                    .value(1)
                    .query();

                assert_eq!(
                    query.conditions[0].data,
                    QueryConditionData::KeyValue(KeyValueComparison {
                        key: "active".into(),
                        value: Comparison::Equal(1.into())
                    })
                );
            }

            #[test]
            fn process_where_starts_with_should_return_matching_elements() {
                let db = create_db();
                db.exec_ids(
                    QueryBuilder::search()
                        .from("docs")
                        .where_()
                        .key("content")
                        .value(Comparison::StartsWith("Lorem".into()))
                        .query(),
                    &[5],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("docs")
                        .where_()
                        .key("content")
                        .value(Comparison::StartsWith("ipsum".into()))
                        .query(),
                    &[],
                );
            }

            #[test]
            fn process_where_ends_with_should_return_matching_elements() {
                let db = create_db();
                db.exec_ids(
                    QueryBuilder::search()
                        .from("docs")
                        .where_()
                        .key("content")
                        .value(Comparison::EndsWith(vec!["adipiscing ", "elit"].into()))
                        .query(),
                    &[5],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("docs")
                        .where_()
                        .key("content")
                        .value(Comparison::EndsWith("adipiscing".into()))
                        .query(),
                    &[],
                );
            }

            #[test]
            fn process_neighbor_should_return_matching_elements() {
                let neighbor_query = QueryBuilder::search()
                    .from("root")
                    .where_()
                    .neighbor()
                    .query();
                let distance_same = QueryBuilder::search()
                    .from("root")
                    .where_()
                    .neighbor()
                    .query();

                assert_eq!(neighbor_query, distance_same);
            }

            #[test]
            fn process_where_element_should_return_nodes_and_edges() {
                #[derive(DbType)]
                struct S {
                    id: i32,
                    name: String,
                }

                let element_search = QueryBuilder::search()
                    .from("root")
                    .where_()
                    .element::<S>()
                    .query();
                let key_search = QueryBuilder::search()
                    .from("root")
                    .where_()
                    .keys(["id", "name"])
                    .query();

                assert_eq!(element_search, key_search);
            }

            #[test]
            fn process_beyond_simplified_should_stop_at_condition() {
                let db = create_db();
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .beyond()
                        .edge()
                        .query(),
                    &[1, -2, -1, 3, 2],
                );
            }

            #[test]
            fn process_beyond_simplified_select_condition_should_stop_at_condition() {
                let db = create_db();
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .neighbor()
                        .and()
                        .beyond()
                        .edge()
                        .query(),
                    &[3, 2],
                );
            }

            #[test]
            fn process_not_beyond_at_distance_0_should_return_origin() {
                let db = create_db();
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .not_beyond()
                        .ids("root")
                        .query(),
                    &[1],
                );
            }

            #[test]
            fn process_not_beyond_or_should_combine_conditions() {
                let db = create_db();
                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .ids("docs")
                        .or()
                        .not_beyond()
                        .ids("root")
                        .query(),
                    &[3],
                );
            }

            #[test]
            fn process_where_vec_db_value_contains_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().aliases(["root"]).query(), 1);

                let nodes = db.exec_mut_result(QueryBuilder::insert().nodes().count(3).query());

                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from("root")
                        .to(&nodes)
                        .query(),
                    3,
                );

                db.exec_mut(
                    QueryBuilder::insert()
                        .values([
                            [(
                                "items",
                                DbValue::VecDbValue(vec![
                                    DbValue::I64(1),
                                    DbValue::String("hello".to_string()),
                                    DbValue::I64(3),
                                ]),
                            )
                                .into()],
                            [(
                                "items",
                                DbValue::VecDbValue(vec![
                                    DbValue::String("world".to_string()),
                                    DbValue::I64(2),
                                ]),
                            )
                                .into()],
                            [(
                                "items",
                                DbValue::VecDbValue(vec![
                                    DbValue::I64(1),
                                    DbValue::I64(2),
                                    DbValue::I64(3),
                                ]),
                            )
                                .into()],
                        ])
                        .ids(&nodes)
                        .query(),
                    3,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .key("items")
                        .value(Comparison::Contains(DbValue::I64(1)))
                        .query(),
                    &[4, 2],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .key("items")
                        .value(Comparison::Contains(DbValue::I64(99)))
                        .query(),
                    &[],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .key("items")
                        .value(Comparison::Contains(DbValue::VecDbValue(vec![
                            DbValue::I64(1),
                            DbValue::I64(3),
                        ])))
                        .query(),
                    &[4, 2],
                );
            }

            #[test]
            fn process_where_vec_db_value_starts_with_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().aliases(["root"]).query(), 1);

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
                            [(
                                "items",
                                DbValue::VecDbValue(vec![
                                    DbValue::I64(10),
                                    DbValue::String("abc".to_string()),
                                    DbValue::I64(20),
                                ]),
                            )
                                .into()],
                            [(
                                "items",
                                DbValue::VecDbValue(vec![
                                    DbValue::String("xyz".to_string()),
                                    DbValue::I64(10),
                                ]),
                            )
                                .into()],
                        ])
                        .ids(&nodes)
                        .query(),
                    2,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .key("items")
                        .value(Comparison::StartsWith(DbValue::I64(10)))
                        .query(),
                    &[2],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .key("items")
                        .value(Comparison::StartsWith(DbValue::VecDbValue(vec![
                            DbValue::I64(10),
                            DbValue::String("abc".to_string()),
                        ])))
                        .query(),
                    &[2],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .key("items")
                        .value(Comparison::StartsWith(DbValue::I64(20)))
                        .query(),
                    &[],
                );
            }

            #[test]
            fn process_where_vec_db_value_ends_with_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().aliases(["root"]).query(), 1);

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
                            [(
                                "items",
                                DbValue::VecDbValue(vec![
                                    DbValue::I64(10),
                                    DbValue::String("abc".to_string()),
                                    DbValue::I64(20),
                                ]),
                            )
                                .into()],
                            [(
                                "items",
                                DbValue::VecDbValue(vec![
                                    DbValue::String("xyz".to_string()),
                                    DbValue::I64(10),
                                ]),
                            )
                                .into()],
                        ])
                        .ids(&nodes)
                        .query(),
                    2,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .key("items")
                        .value(Comparison::EndsWith(DbValue::I64(20)))
                        .query(),
                    &[2],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .key("items")
                        .value(Comparison::EndsWith(DbValue::VecDbValue(vec![
                            DbValue::String("abc".to_string()),
                            DbValue::I64(20),
                        ])))
                        .query(),
                    &[2],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .key("items")
                        .value(Comparison::EndsWith(DbValue::I64(10)))
                        .query(),
                    &[3],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .key("items")
                        .value(Comparison::EndsWith(DbValue::String("nothere".to_string())))
                        .query(),
                    &[],
                );
            }

            #[test]
            fn process_where_key_value_shortcuts_should_return_matching_elements() {
                let db = create_db();

                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .order_by([DbKeyOrder::Desc("id".into())])
                        .where_()
                        .key("active")
                        .greater_than(0)
                        .query(),
                    &[10, 9, 7],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .order_by([DbKeyOrder::Desc("id".into())])
                        .where_()
                        .key("active")
                        .greater_than_or_equal(0)
                        .query(),
                    &[11, 10, 9, 8, 7],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .order_by([DbKeyOrder::Asc("id".into())])
                        .where_()
                        .key("active")
                        .less_than(1)
                        .query(),
                    &[8, 11],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .order_by([DbKeyOrder::Asc("id".into())])
                        .where_()
                        .key("active")
                        .less_than_or_equal(1)
                        .query(),
                    &[7, 8, 9, 10, 11],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .order_by([DbKeyOrder::Asc("id".into())])
                        .where_()
                        .key("active")
                        .not_equal(1)
                        .query(),
                    &[8, 11],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("docs")
                        .where_()
                        .key("content")
                        .contains("apples")
                        .query(),
                    &[6],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("docs")
                        .where_()
                        .key("content")
                        .starts_with("Lorem")
                        .query(),
                    &[5],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("docs")
                        .where_()
                        .key("content")
                        .ends_with(vec!["adipiscing ", "elit"])
                        .query(),
                    &[5],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("docs")
                        .where_()
                        .key("content")
                        .any(vec!["nothere", "apples"])
                        .query(),
                    &[6],
                );
            }

            #[test]
            fn process_where_distance_shortcuts_should_return_matching_elements() {
                let db = create_db();

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .distance_less_than(3)
                        .query(),
                    &[1, -2, -1, 3, 2],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .distance_less_than_or_equal(2)
                        .query(),
                    &[1, -2, -1, 3, 2],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .distance_greater_than(1)
                        .and()
                        .distance_less_than(3)
                        .query(),
                    &[3, 2],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .distance_greater_than_or_equal(2)
                        .and()
                        .distance_less_than(3)
                        .query(),
                    &[3, 2],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .distance_not_equal(1)
                        .and()
                        .distance_less_than(3)
                        .query(),
                    &[1, 3, 2],
                );
            }

            #[test]
            fn process_where_edge_count_shortcuts_should_return_matching_elements() {
                let db = create_db();

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .edge_count_greater_than(2)
                        .query(),
                    &[3, 2],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .edge_count_greater_than_or_equal(2)
                        .query(),
                    &[1, 3, 2, 6, 5, 4, 10, 9, 7],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .edge_count_less_than(2)
                        .query(),
                    &[11, 8],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .edge_count_less_than_or_equal(2)
                        .query(),
                    &[1, 6, 5, 4, 11, 10, 9, 8, 7],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .edge_count_not_equal(2)
                        .query(),
                    &[3, 2, 11, 8],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .edge_count_from_greater_than(1)
                        .query(),
                    &[1, 3, 2],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .edge_count_to_greater_than(1)
                        .query(),
                    &[6, 5, 4],
                );
            }

            #[cfg(feature = "regex")]
            #[test]
            fn process_where_regex_should_return_matching_elements() {
                let db = create_db();

                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .order_by([DbKeyOrder::Asc("username".into())])
                        .where_()
                        .key("username")
                        .regex("^user_[1-3]$")
                        .query(),
                    &[7, 8, 9],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .order_by([DbKeyOrder::Asc("username".into())])
                        .where_()
                        .key("username")
                        .regex("_[4-5]$")
                        .query(),
                    &[10, 11],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("docs")
                        .order_by([DbKeyOrder::Asc("name".into())])
                        .where_()
                        .key("name")
                        .regex("(?i)^BOOK$")
                        .query(),
                    &[5],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .where_()
                        .key("username")
                        .regex("^admin")
                        .query(),
                    &[],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("docs")
                        .order_by([DbKeyOrder::Asc("name".into())])
                        .where_()
                        .key("name")
                        .regex("^(notes|book)$")
                        .query(),
                    &[5, 4],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .where_()
                        .key("username")
                        .value(Comparison::Regex("user_1".into()))
                        .query(),
                    &[7],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("docs")
                        .order_by([DbKeyOrder::Asc("name".into())])
                        .where_()
                        .key("content")
                        .regex("^a")
                        .query(),
                    &[4, 6],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("docs")
                        .where_()
                        .key("content")
                        .regex("^or")
                        .query(),
                    &[6],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .where_()
                        .key("username")
                        .regex("(unclosed")
                        .query(),
                    &[],
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .where_()
                        .key("id")
                        .regex("1")
                        .query(),
                    &[],
                );
            }

            #[test]
            fn process_path_where_distance_should_match_search_from() {
                let db = create_db();
                let path = [1, -2, 3, -4, 5];

                for distance in 1..path.len() {
                    db.exec_ids(
                        QueryBuilder::search()
                            .from("root")
                            .to(5)
                            .where_()
                            .distance(CountComparison::GreaterThanOrEqual(distance as u64))
                            .query(),
                        &path[distance..],
                    );
                    db.exec_ids(
                        QueryBuilder::search()
                            .to(5)
                            .from("root")
                            .where_()
                            .distance(CountComparison::GreaterThanOrEqual(distance as u64))
                            .query(),
                        &path[..path.len() - distance],
                    );
                }
            }

            #[test]
            fn process_where_and_should_return_intersection() {
                let db = create_db();

                let mut ids = db
                    .exec_result(
                        QueryBuilder::search()
                            .from("users")
                            .where_()
                            .key("active")
                            .value(1)
                            .and()
                            .key("registered")
                            .value(Comparison::GreaterThan(20.into()))
                            .query(),
                    )
                    .ids();
                ids.sort();

                assert_eq!(ids, vec![DbId(9), DbId(10)]);
            }

            #[test]
            fn process_where_or_should_return_union() {
                let db = create_db();

                let mut ids = db
                    .exec_result(
                        QueryBuilder::search()
                            .from("users")
                            .where_()
                            .key("registered")
                            .value(10)
                            .or()
                            .key("registered")
                            .value(50)
                            .query(),
                    )
                    .ids();
                ids.sort();

                assert_eq!(ids, vec![DbId(7), DbId(11)]);
            }

            #[test]
            fn process_where_not_should_exclude_matching_elements_and_missing_keys() {
                let db = create_db();

                let mut ids = db
                    .exec_result(
                        QueryBuilder::search()
                            .from("users")
                            .where_()
                            .node()
                            .and()
                            .not()
                            .key("active")
                            .value(1)
                            .query(),
                    )
                    .ids();
                ids.sort();

                assert_eq!(
                    ids,
                    vec![DbId(2), DbId(4), DbId(5), DbId(6), DbId(8), DbId(11)]
                );
            }

            #[test]
            fn process_where_nested_or_inside_and_should_apply_group_first() {
                let db = create_db();

                let mut ids = db
                    .exec_result(
                        QueryBuilder::search()
                            .from("users")
                            .where_()
                            .node()
                            .and()
                            .where_()
                            .key("registered")
                            .value(10)
                            .or()
                            .key("registered")
                            .value(30)
                            .end_where()
                            .and()
                            .key("active")
                            .value(1)
                            .query(),
                    )
                    .ids();
                ids.sort();

                assert_eq!(ids, vec![DbId(7), DbId(9)]);
            }

            #[test]
            fn process_where_key_value_missing_key_should_not_match() {
                let db = create_db();

                db.exec_ids(
                    QueryBuilder::search()
                        .from("root")
                        .where_()
                        .key("missing")
                        .value(Comparison::NotEqual(1.into()))
                        .query(),
                    &[],
                );
            }

            #[test]
            fn process_where_key_value_comparisons_should_convert_the_stored_value_to_the_operand_type()
             {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("n", 1).into()],
                            vec![("n", 2_u64).into()],
                            vec![("n", -3).into()],
                            vec![("n", 4.0).into()],
                            vec![("n", u64::MAX).into()],
                            vec![("n", "5").into()],
                            vec![("n", vec![6_u64, 7]).into()],
                        ])
                        .query(),
                    7,
                );
                let find = |comparison: Comparison| {
                    let mut ids = db
                        .exec_result(
                            QueryBuilder::search()
                                .elements()
                                .where_()
                                .key("n")
                                .value(comparison)
                                .query(),
                        )
                        .ids();
                    ids.sort();
                    ids
                };

                assert_eq!(find(Comparison::Equal(2.into())), [DbId(2)]);
                assert_eq!(find(Comparison::Equal(1_u64.into())), [DbId(1)]);
                assert_eq!(find(Comparison::Equal(4.into())), [DbId(4)]);
                assert_eq!(find(Comparison::Equal(4.0.into())), [DbId(4)]);
                assert_eq!(find(Comparison::Equal(1.0.into())), [DbId(1)]);
                assert_eq!(find(Comparison::GreaterThan(1.into())), [DbId(2), DbId(4)]);
                assert_eq!(find(Comparison::LessThan(2_u64.into())), [DbId(1)]);
                assert_eq!(find(Comparison::LessThan(0.5.into())), [DbId(3)]);
                assert_eq!(
                    find(Comparison::NotEqual(1.into())),
                    [DbId(2), DbId(3), DbId(4), DbId(5), DbId(6), DbId(7)]
                );
                assert_eq!(find(Comparison::Equal(vec![6_i64, 7].into())), [DbId(7)]);
                assert_eq!(find(Comparison::Contains(7.into())), [DbId(7)]);
                assert_eq!(find(Comparison::StartsWith(6.0.into())), [DbId(7)]);
                assert_eq!(find(Comparison::Any(vec![0, 7].into())), [DbId(7)]);
            }

            #[test]
            fn process_where_keys_should_not_convert_the_key_type() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([vec![(1, "a").into()], vec![(1_u64, "b").into()]])
                        .query(),
                    2,
                );

                db.exec_ids(
                    QueryBuilder::search().elements().where_().keys([1]).query(),
                    &[1],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .elements()
                        .where_()
                        .key(1_u64)
                        .value(Comparison::Equal("b".into()))
                        .query(),
                    &[2],
                );
            }

            #[test]
            fn process_where_key_value_equal_different_integer_type_should_convert_the_stored_value()
             {
                let db = create_db();

                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .where_()
                        .key("registered")
                        .value(Comparison::Equal(10_i64.into()))
                        .query(),
                    &[7],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .where_()
                        .key("registered")
                        .value(Comparison::Equal(10_u64.into()))
                        .query(),
                    &[7],
                );
            }

            #[test]
            fn process_where_keys_should_match_elements_having_all_keys() {
                let db = create_db();

                let mut ids = db
                    .exec_result(
                        QueryBuilder::search()
                            .from("users")
                            .where_()
                            .keys(["id", "active"])
                            .query(),
                    )
                    .ids();
                ids.sort();

                assert_eq!(ids, vec![DbId(7), DbId(8), DbId(9), DbId(10), DbId(11)]);

                db.exec_ids(
                    QueryBuilder::search()
                        .from("users")
                        .where_()
                        .keys(["id", "missing"])
                        .query(),
                    &[],
                );
            }

            #[test]
            fn process_where_distance_and_node_should_return_nodes_at_distance() {
                let db = create_db();

                let mut ids = db
                    .exec_result(
                        QueryBuilder::search()
                            .from("root")
                            .where_()
                            .distance(CountComparison::Equal(2))
                            .and()
                            .node()
                            .query(),
                    )
                    .ids();
                ids.sort();

                assert_eq!(ids, vec![DbId(2), DbId(3)]);
            }

            #[test]
            fn process_where_edge_should_return_only_edges() {
                let db = create_db();

                let ids = db
                    .exec_result(QueryBuilder::search().from("root").where_().edge().query())
                    .ids();

                assert!(!ids.is_empty());
                assert!(ids.iter().all(|id| id.0 < 0));
            }

            #[test]
            fn process_where_ids_should_ignore_unreachable_ids() {
                let db = create_db();

                db.exec_ids(
                    QueryBuilder::search()
                        .from("docs")
                        .where_()
                        .ids([DbId(7), DbId(5)])
                        .query(),
                    &[5],
                );
            }

            #[test]
            fn process_where_limit_zero_with_conditions_should_return_all_matches() {
                let db = create_db();

                let ids = db
                    .exec_result(
                        QueryBuilder::search()
                            .from("users")
                            .limit(0)
                            .where_()
                            .node()
                            .query(),
                    )
                    .ids();

                assert_eq!(ids.len(), 9);
            }
        }
    }
}
