//! Example: an agent remembering what it learned in a conversation and
//! recalling it as context for the next prompt.

use agdb::DbError;
use agdb_memory::AgentMemoryInMemory;
use agdb_memory::Entity;
use agdb_memory::Fact;
use agdb_memory::Memo;
use agdb_memory::Message;

fn main() -> Result<(), DbError> {
    // A real agent would use a file: `AgentMemoryFile::new("agent.agdb")`.
    let mut memory = AgentMemoryInMemory::new("agent")?;

    // What the agent learned (in a real agent the model would extract the
    // entities and facts from the messages).
    memory.remember(
        "chat1",
        &Memo {
            messages: vec![
                Message::new("user", "agdb_server is built on agdb.")
                    .mentions(["agdb_server", "agdb"]),
                Message::new("assistant", "Noted, and agdb is written in Rust.")
                    .mentions(["agdb", "Rust"]),
            ],
            entities: vec![
                Entity::new("server", "agdb_server"),
                Entity::new("database", "agdb"),
                Entity::new("language", "Rust"),
            ],
            facts: vec![
                Fact::new("agdb_server", "is built on", "agdb"),
                Fact::new("agdb", "is written in", "Rust"),
            ],
        },
    )?;

    // A new message mentions "agdb_server": recall the facts within two
    // hops as context for the prompt.
    for fact in memory.recall(["agdb_server"], 2)? {
        println!("{fact}");
    }

    // Where does the agent know "agdb" from?
    for message in memory.sources("agdb")? {
        println!("{}: {}", message.role, message.text);
    }

    // Forgetting the conversation keeps what was learned from it.
    memory.forget_conversation("chat1")?;
    println!("Entities: {:?}", memory.entities()?);

    Ok(())
}
