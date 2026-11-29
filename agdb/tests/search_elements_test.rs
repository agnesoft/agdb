mod test_db;

use agdb::DbKeyOrder;
use agdb::QueryBuilder;
use test_db::TestDb;

mod search_query {
    use super::*;

    mod query {
        use super::*;

        mod process {
            use super::*;

            #[test]
            fn process_elements_should_return_all_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_ids(QueryBuilder::search().elements().query(), &[1, 2, 3]);
            }

            #[test]
            fn process_elements_edges_should_return_nodes_and_edges() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(QueryBuilder::insert().edges().from(1).to(3).query(), 1);
                db.exec_ids(QueryBuilder::search().elements().query(), &[1, 2, 3, -1]);
            }

            #[test]
            fn process_elements_removed_node_should_skip_removed() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(QueryBuilder::insert().edges().from(1).to(3).query(), 1);
                db.exec_mut(QueryBuilder::remove().ids(2).query(), 1);
                db.exec_ids(QueryBuilder::search().elements().query(), &[1, 3, -1]);
            }

            #[test]
            fn process_elements_removed_node_inserted_edge_should_skip_removed() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(QueryBuilder::insert().edges().from(1).to(3).query(), 1);
                db.exec_mut(QueryBuilder::remove().ids(2).query(), 1);
                db.exec_mut(QueryBuilder::insert().edges().from(3).to(1).query(), 1);
                db.exec_ids(QueryBuilder::search().elements().query(), &[1, 3, -1, -2]);
            }

            #[test]
            fn process_elements_limit_should_limit_results() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(QueryBuilder::insert().edges().from(1).to(3).query(), 1);
                db.exec_ids(QueryBuilder::search().elements().limit(2).query(), &[1, 2]);
            }

            #[test]
            fn process_elements_offset_should_skip_results() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(QueryBuilder::insert().edges().from(1).to(3).query(), 1);
                db.exec_ids(
                    QueryBuilder::search().elements().offset(2).query(),
                    &[3, -1],
                );
            }

            #[test]
            fn process_elements_offset_limit_should_page_results() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(QueryBuilder::insert().edges().from(1).to(3).query(), 1);
                db.exec_ids(
                    QueryBuilder::search().elements().offset(1).limit(2).query(),
                    &[2, 3],
                );
            }

            #[test]
            fn process_elements_order_by_should_sort_results() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            [("age", 20).into()],
                            [("age", 15).into()],
                            [("age", 30).into()],
                        ])
                        .query(),
                    3,
                );
                db.exec_mut(QueryBuilder::insert().edges().from(1).to(3).query(), 1);
                db.exec_ids(
                    QueryBuilder::search()
                        .elements()
                        .order_by([DbKeyOrder::Asc("age".into())])
                        .query(),
                    &[2, 1, 3, -1],
                );
            }

            #[test]
            fn process_elements_condition_should_filter_results() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(QueryBuilder::insert().edges().from(1).to(3).query(), 1);
                db.exec_ids(
                    QueryBuilder::search()
                        .elements()
                        .where_()
                        .not_beyond()
                        .ids(2)
                        .and()
                        .edge()
                        .query(),
                    &[-1],
                );
            }
        }
    }
}
