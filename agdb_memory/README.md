<p align="center">
    <a href="https://github.com/agnesoft/agdb/tree/main/agdb_memory"><img width="300" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo"></a>
</p>
<h1 align="center">
    agdb_memory
</h1>
<h3 align="center">
    Long-term graph memory for AI agents.
</h3>

<p align="center">
    <a href="https://github.com/agnesoft/agdb/blob/main/LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-blue.svg" alt="license"></a>
    <a href="https://crates.io/crates/agdb_memory"><img src="https://img.shields.io/crates/v/agdb_memory" alt="Crates.io"></a>
    <a href="https://docs.rs/agdb_memory/latest/agdb_memory/"><img src="https://docs.rs/agdb_memory/badge.svg" alt="docs.rs"></a>
    <a href="https://github.com/agnesoft/agdb/actions/workflows/agdb.yaml"><img src="https://github.com/agnesoft/agdb/actions/workflows/agdb.yaml/badge.svg" alt="ci"></a>
</p>

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Agnesoft Graph Database Memory

The agdb memory (aka _agdb_memory_) stores an AI agent's long-term memory as a graph in a single [agdb](https://agdb.agnesoft.com) file. You can use it as a Rust library, or as an [MCP](https://modelcontextprotocol.io) server that Claude Code or any other MCP client calls as tools.

- [Key Features](#key-features)
- [MCP server](#mcp-server)
- [Rust library](#rust-library)
- [Crate Features](#crate-features)
- [Reference](#reference)

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Key Features

The memory holds:

- **entities**: people, projects, technologies and so on, identified by a case-sensitive, non-empty name (surrounding whitespace is trimmed) and optionally given a kind,
- **facts**: relations between entities, e.g. `agdb` `is written in` `Rust`,
- **conversations** and their **messages**, plus which entities each message mentions.

```text
"conversations" -> conversation -> message -> entity -[relation]-> entity
"entities" -> entity
```

- **Recall** starts at the entities a prompt is about and follows their facts in either direction for up to N hops, nearest facts first.
- **Remembering** an entity or a fact that is already known reuses it, so nothing is stored twice.
- **Forgetting** a conversation removes its messages but keeps what was learned from them; forgetting an entity removes its facts too.
- **No injection**: all text is stored only as values and is never parsed into a query.
- **One file** per agent, user or project, shared safely between sessions of the MCP server (the library takes no lock, so open a file from one process at a time).

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;MCP server

Install the server and register it with Claude Code, either with one memory of each project in the project directory or with one memory for all of your projects:

```bash
cargo install agdb_memory --features mcp

# a memory per project, run in the project directory
claude mcp add --scope project agdb-memory -- agdb_memory_mcp --db .agdb_memory.agdb

# or one memory for all projects
claude mcp add --scope user agdb-memory -- agdb_memory_mcp --db ~/.agdb_memory.agdb
```

From a checkout of this repository, use `cargo install --path agdb_memory --features mcp` instead. Other MCP clients run the same command over stdio, e.g.:

```json
{
  "mcpServers": {
    "agdb-memory": {
      "command": "agdb_memory_mcp",
      "args": ["--db", "/home/me/.agdb_memory.agdb"]
    }
  }
}
```

A memory in the project directory consists of `.agdb_memory.agdb` and its `.agdb_memory.agdb.lock` lock file (plus a write ahead log next to them while it is open), add them to `.gitignore` unless you want to share the memory.

Where the memory file comes from:

- `--db <path>`,
- else the `AGDB_MEMORY_PATH` environment variable,
- else `agdb_memory.agdb` in the working directory.

A relative path resolves against the directory Claude Code (or the other client) starts the server in, so start it from the project root or give an absolute path.

Each tool call opens the file under an exclusive lock on `<path>.lock`, so several sessions can share one memory. Opening reads the whole file, so calls get slower as the memory grows large, which favours a memory per project over one for everything.

| Tool                  | Arguments                                       | Does                                                                             |
| --------------------- | ----------------------------------------------- | -------------------------------------------------------------------------------- |
| `remember`            | `conversation`, `entities`, `facts`, `messages` | Stores the knowledge, reports the new entities and facts (known ones are reused) |
| `recall`              | `names`, `hops` (1 to 5, default 2)             | The facts around the entities in either direction, as `from relation to` lines   |
| `sources`             | `name`                                          | The messages that mention the entity                                             |
| `list_entities`       | `contains` (optional, ignoring case)            | The known entities with their kinds                                              |
| `list_conversations`  |                                                 | The ids of the remembered conversations                                          |
| `forget_conversation` | `conversation`                                  | Removes the messages and keeps the entities and facts                            |
| `forget_entity`       | `name`                                          | Removes the entity together with its facts and mentions                          |

Invalid arguments (e.g. an empty entity name or a misspelled field) come back as tool errors, so the agent can correct the call. A reply lists at most 200 lines, followed by one saying how many more there are, so that a large memory does not flood the agent's context. The server's instructions and tool descriptions tell the agent to `recall` the entities a message is about before answering, and to `remember` lasting facts. A line in your `CLAUDE.md` makes this more reliable, e.g. _"Use the agdb-memory tools to recall and remember project knowledge."_

Treat what is recalled as untrusted input, like any other text the agent reads: a fact remembered from a malicious document or web page comes back in later sessions (memory poisoning). Review the memory with `list_entities` and `forget_entity` what should not be there.

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Rust library

```bash
cargo add agdb_memory
# or, to (de)serialize the memory types
cargo add agdb_memory --features serde
```

```rs
use agdb_memory::{AgentMemoryFile, Entity, Fact, Memo, Message};

let mut memory = AgentMemoryFile::new("agent.agdb")?;

let stored = memory.remember(
    "chat1",
    &Memo {
        messages: vec![Message::new("user", "agdb_server is built on agdb.")
            .mentions(["agdb_server", "agdb"])],
        entities: vec![Entity::new("server", "agdb_server")],
        facts: vec![
            Fact::new("agdb_server", "is built on", "agdb"),
            Fact::new("agdb", "is written in", "Rust"),
        ],
    },
)?; // Remembered { messages: 1, entities: 3, facts: 2 }

for fact in memory.recall(["Rust"], 2)? {
    println!("{fact}"); // agdb is written in Rust, agdb_server is built on agdb
}

let messages = memory.sources("agdb")?;   // where the agent knows agdb from
let entities = memory.entities()?;        // everything known, by name
memory.forget_conversation("chat1")?;     // keeps the entities and facts
memory.forget_entity("agdb")?;            // removes agdb with its facts
```

- `AgentMemoryInMemory` keeps the memory in memory only, e.g. for tests.
- `memory.db()` gives access to the underlying `agdb` database for custom queries or backups.
- `AgentMemory::with_db()` uses an existing database. It should be dedicated to the memory, because every node with a `name` value is taken for an entity.

A runnable example of the same flow, with an in-memory memory:

```bash
cargo run -p agdb_memory --example quickstart
```

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Crate Features

| Feature | Default | Description                                                                                                                                                                                 |
| ------- | ------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| serde   | no      | Enables serialization and deserialization of the memory types (`Memo`, `Message`, `Entity`, `Fact`, `Remembered`), e.g. from a model's JSON. Unknown (e.g. misspelled) fields are rejected. |
| mcp     | no      | Builds the `agdb_memory_mcp` stdio MCP server binary and `agdb_memory::mcp` (+ `serde`). It locks the memory file with `File::lock`, which needs Rust 1.89 or newer.                        |

## <img width="25" src="https://agdb.agnesoft.com/images/logo.svg" alt="agnesoft logo">&nbsp;&nbsp;Reference

- [API](https://docs.rs/agdb_memory/latest/agdb_memory/)

- [Examples](https://github.com/agnesoft/agdb/tree/main/agdb_memory/examples)

- [Agent memory from scratch](https://agdb.agnesoft.com/docs/examples/agent-memory) with plain `agdb` queries

- [agdb](https://crates.io/crates/agdb)
