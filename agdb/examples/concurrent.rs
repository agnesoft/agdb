//! Example: write to the database from many threads at once with concurrent
//! transactions, merge counters with amends and handle a conflict.

use agdb::DbError;
use agdb::DbErrorType;
use agdb::DbMemory;
use agdb::QueryBuilder;

const THREADS: u64 = 4;
const POSTS: u64 = 100;

fn main() -> Result<(), DbError> {
    // The database is shared by reference, no lock around it is needed.
    let db = DbMemory::new("agdb_example")?;

    db.exec_mut(
        QueryBuilder::insert()
            .nodes()
            .aliases(["posts", "stats"])
            .values([vec![], vec![("count", 0_u64).into()]])
            .query(),
    )?;

    // Each thread writes with `transaction()`. Unlike `transaction_mut()` it
    // does not wait for the other writers: it reads a snapshot of the database
    // plus its own writes and applies them to the current state when it commits.
    std::thread::scope(|s| {
        for thread in 0..THREADS {
            let db = &db;
            s.spawn(move || {
                for i in 0..POSTS {
                    db.transaction(|t| -> Result<(), DbError> {
                        let post = t.exec_mut(
                            QueryBuilder::insert()
                                .nodes()
                                .values([[("title", format!("post {thread}/{i}")).into()]])
                                .query(),
                        )?;

                        t.exec_mut(
                            QueryBuilder::insert()
                                .edges()
                                .from("posts")
                                .to(post)
                                .query(),
                        )?;

                        // An amend adds to the current value when the transaction
                        // commits, so increments from all threads are counted. A plain
                        // insert of the value would be "last writer wins" instead.
                        t.exec_mut(
                            QueryBuilder::insert()
                                .amend_uniform([("count", 1_u64).into()])
                                .ids("stats")
                                .query(),
                        )?;

                        Ok(())
                    })
                    .expect("inserting new elements never conflicts");
                }
            });
        }
    });

    let count = db
        .exec(QueryBuilder::select().values("count").ids("stats").query())?
        .elements[0]
        .values[0]
        .value
        .to_u64()?;
    let edges = db
        .exec(
            QueryBuilder::select()
                .edge_count_from()
                .ids("posts")
                .query(),
        )?
        .elements[0]
        .values[0]
        .value
        .to_u64()?;

    println!("posts: {edges}, count: {count}");
    assert_eq!(count, THREADS * POSTS);
    assert_eq!(edges, THREADS * POSTS);

    // A transaction fails with `DbErrorType::Conflict` if an element it writes
    // was removed by another transaction since it started. Nothing of it is
    // applied, and it can be retried or reported.
    let result = db.transaction(|t| -> Result<(), DbError> {
        let post = t
            .exec(
                QueryBuilder::search()
                    .from("posts")
                    .where_()
                    .distance(agdb::CountComparison::Equal(2))
                    .query(),
            )?
            .elements[0]
            .id;

        // Another writer removes the post meanwhile.
        db.exec_mut(QueryBuilder::remove().ids(post).query())?;

        t.exec_mut(
            QueryBuilder::insert()
                .values_uniform([("title", "edited").into()])
                .ids(post)
                .query(),
        )?;

        Ok(())
    });

    match result {
        Err(e) if e.ty == DbErrorType::Conflict => println!("conflict: {}", e.description),
        other => panic!("expected a conflict, got {other:?}"),
    }

    Ok(())
}
