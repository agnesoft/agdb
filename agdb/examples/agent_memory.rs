//! Example: long-term memory of an AI agent as a graph — conversations,
//! messages, the entities they mention and the facts linking the entities,
//! recalled as context for the next prompt.

use agdb::DbError;
use agdb::DbId;
use agdb::DbMemory;
use agdb::DbType;
use agdb::QueryBuilder;
use agdb::QueryResult;

// A message of a conversation, e.g. what the user wrote or what the
// model answered. The text is only ever a value, it is never parsed as a
// query so it cannot inject anything into it.
#[derive(Debug, DbType)]
struct Message {
    db_id: Option<DbId>,
    role: String,
    text: String,
}

// A thing the agent knows about: a person, a project, a technology...
#[derive(Debug, DbType)]
struct Entity {
    db_id: Option<DbId>,
    kind: String,
    name: String,
}

fn main() -> Result<(), DbError> {
    // An agent (or each of its users) would get its own file instead,
    // e.g. `agdb::Db::new("agent_memory.agdb")`.
    let mut db = DbMemory::new("agent_memory")?;

    // Root nodes and an index for looking the entities up by name, e.g.
    // when the name appears in a new message.
    db.transaction_mut(|t| -> Result<(), DbError> {
        t.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .aliases(["conversations", "entities"])
                .query(),
        )?;
        t.exec_mut(QueryBuilder::insert().index("name").query())?;
        Ok(())
    })?;

    remember(&mut db)?;

    // A new user message comes in mentioning "agdb_server". Before calling the
    // model the agent recalls what it knows starting at that entity: the
    // facts reachable along the outgoing edges within two hops.
    for fact in recall(&db, "agdb_server")? {
        println!("{fact}");
    }

    // Where does the agent know an entity from? The messages mentioning it
    // are its direct neighbours along the incoming edges (distance 2, where
    // `neighbor()` also stops the search). The `role` key tells them apart
    // from the "entities" root and the entities with facts about it.
    if let Some(database) = entity(&db, "agdb")? {
        let sources: Vec<Message> = db
            .exec(
                QueryBuilder::select()
                    .elements::<Message>()
                    .search()
                    .to(database)
                    .where_()
                    .neighbor()
                    .and()
                    .keys("role")
                    .query(),
            )?
            .try_into()?;
        println!("{sources:?}");
    }

    // Forgetting a conversation removes its messages (and so their edges)
    // but keeps the entities and facts that were learned from it.
    forget_conversation(&mut db, "conversation1")?;
    let node_count = db.exec(QueryBuilder::select().node_count().query())?.result;
    println!("Nodes after forgetting: {node_count}");

    Ok(())
}

// Stores one conversation with the entities and facts extracted from it
// (in a real agent the model would do the extraction).
fn remember(db: &mut DbMemory) -> Result<(), DbError> {
    db.transaction_mut(|t| -> Result<(), DbError> {
        let conversation = t.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .aliases("conversation1")
                .query(),
        )?;
        t.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from("conversations")
                .to(&conversation)
                .query(),
        )?;

        let messages = t.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .values([
                    &Message {
                        db_id: None,
                        role: "user".to_string(),
                        text: "agdb_server is built on agdb.".to_string(),
                    },
                    &Message {
                        db_id: None,
                        role: "assistant".to_string(),
                        text: "Noted, and agdb is written in Rust.".to_string(),
                    },
                ])
                .query(),
        )?;
        t.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from(&conversation)
                .to(&messages)
                .query(),
        )?;

        let entities = t.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .values([
                    &Entity {
                        db_id: None,
                        kind: "server".to_string(),
                        name: "agdb_server".to_string(),
                    },
                    &Entity {
                        db_id: None,
                        kind: "database".to_string(),
                        name: "agdb".to_string(),
                    },
                    &Entity {
                        db_id: None,
                        kind: "language".to_string(),
                        name: "Rust".to_string(),
                    },
                ])
                .query(),
        )?;
        t.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from("entities")
                .to(&entities)
                .query(),
        )?;

        let [message1, message2] = ids::<2>(&messages);
        let [server, database, rust] = ids::<3>(&entities);

        // Which message mentions which entity.
        t.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from([message1, message1, message2, message2])
                .to([server, database, database, rust])
                .query(),
        )?;

        // The facts are edges between the entities.
        t.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from([server, database])
                .to([database, rust])
                .values([
                    [("relation", "is built on").into()],
                    [("relation", "is written in").into()],
                ])
                .query(),
        )?;

        Ok(())
    })
}

// The facts within two hops of the entity as text for the prompt.
fn recall(db: &DbMemory, name: &str) -> Result<Vec<String>, DbError> {
    db.transaction(|t| -> Result<Vec<String>, DbError> {
        let start = t
            .exec(QueryBuilder::search().index("name").value(name).query())?
            .ids();
        let Some(start) = start.first() else {
            return Ok(vec![]);
        };

        // Following the outgoing edges only the facts are traversed (the
        // messages point to the entities, not the other way round). The
        // distance condition also stops the search: the edge at distance 1
        // is the first hop, the one at distance 3 the second.
        let facts = t.exec(
            QueryBuilder::select()
                .values("relation")
                .search()
                .from(*start)
                .where_()
                .edge()
                .and()
                .distance_less_than(4)
                .query(),
        )?;

        let mut lines = vec![];

        for fact in facts.elements {
            let names = t.exec(
                QueryBuilder::select()
                    .values("name")
                    .ids([fact.from, fact.to])
                    .query(),
            )?;
            lines.push(format!(
                "{} {} {}",
                names.elements[0].values[0].value,
                fact.values[0].value,
                names.elements[1].values[0].value
            ));
        }

        Ok(lines)
    })
}

fn entity(db: &DbMemory, name: &str) -> Result<Option<DbId>, DbError> {
    Ok(db
        .exec(QueryBuilder::search().index("name").value(name).query())?
        .ids()
        .first()
        .copied())
}

fn forget_conversation(db: &mut DbMemory, alias: &str) -> Result<(), DbError> {
    db.transaction_mut(|t| -> Result<(), DbError> {
        // The conversation and its messages (distance 0 and 2) without
        // continuing to the entities the messages mention.
        let conversation = t.exec(
            QueryBuilder::search()
                .from(alias)
                .where_()
                .node()
                .and()
                .distance_less_than(3)
                .query(),
        )?;
        t.exec_mut(QueryBuilder::remove().ids(conversation).query())?;
        Ok(())
    })
}

fn ids<const N: usize>(result: &QueryResult) -> [DbId; N] {
    result
        .ids()
        .try_into()
        .expect("unexpected number of inserted elements")
}
