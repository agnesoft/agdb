//! A [Model Context Protocol](https://modelcontextprotocol.io) server over
//! stdio exposing the [`AgentMemory`](crate::AgentMemory) as tools, so that
//! an agent (e.g. Claude Code) can use it as its long-term memory.
//!
//! Each tool call opens the database file under an exclusive lock of the
//! `<db>.lock` file and closes it afterwards, so several agents (e.g. more
//! sessions of Claude Code) can share one memory file safely.

use crate::AgentMemoryFile;
use crate::Entity;
use crate::Fact;
use crate::Memo;
use crate::Message;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;
use std::fs::File;
use std::fs::OpenOptions;
use std::io::BufRead;
use std::io::Write;

// The newest first, it is used when the client asks for another one.
const SUPPORTED_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const DEFAULT_HOPS: u64 = 2;
const MAX_HOPS: u64 = 5;
const MAX_LINES: usize = 200;

const INSTRUCTIONS: &str = "Long-term memory as a graph of entities (people, projects, \
technologies...) and facts linking them, remembered across sessions. Before answering, call \
`recall` with the entities the user's message is about. When you learn a durable fact (a \
decision, a preference, how things relate), call `remember` with the entities and facts, not \
the whole conversation.";

/// The MCP server using the memory in the `db` file.
pub struct Server {
    db: String,
}

// The parts of the memo are inlined (not flattened) so that a misspelled
// argument is an error instead of silently ignored, like in all the arguments
// and the memory types.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RememberArgs {
    conversation: String,
    #[serde(default)]
    messages: Vec<Message>,
    #[serde(default)]
    entities: Vec<Entity>,
    #[serde(default)]
    facts: Vec<Fact>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecallArgs {
    names: Vec<String>,
    hops: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NameArgs {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    contains: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConversationArgs {
    conversation: String,
}

impl Server {
    /// The server using the memory in the `db` file, created on the first
    /// tool call if it does not exist.
    pub fn new(db: impl Into<String>) -> Self {
        Self { db: db.into() }
    }

    /// Serves the requests read line by line from `input` writing the
    /// responses to `output` until the input ends.
    /// A line that is not valid UTF-8 is answered with a parse error.
    pub fn run(&self, mut input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
        let mut line = vec![];

        while input.read_until(b'\n', &mut line)? != 0 {
            let response = match std::str::from_utf8(&line) {
                Ok(text) if text.trim().is_empty() => None,
                Ok(text) => self.handle(text),
                Err(e) => Some(error(Value::Null, -32700, &format!("Parse error: {e}"))),
            };
            line.clear();

            if let Some(response) = response {
                writeln!(output, "{response}")?;
                output.flush()?;
            }
        }

        Ok(())
    }

    /// Handles one JSON-RPC message returning the response, `None` for a
    /// notification.
    pub fn handle(&self, line: &str) -> Option<String> {
        let message: Value = match serde_json::from_str(line) {
            Ok(message) => message,
            Err(e) => return Some(error(Value::Null, -32700, &format!("Parse error: {e}"))),
        };

        let Some(object) = message.as_object() else {
            return Some(error(Value::Null, -32600, "Invalid Request: not an object"));
        };
        let method = object.get("method").and_then(Value::as_str);
        let is_response = object.contains_key("result") || object.contains_key("error");

        let (id, method) = match (object.get("id").cloned(), method) {
            (Some(id), Some(method)) => (id, method),
            // A notification or a response of the client, neither is answered.
            (None, Some(_)) => return None,
            (Some(_), None) if is_response => return None,
            (id, None) => {
                return Some(error(
                    id.unwrap_or(Value::Null),
                    -32600,
                    "Invalid Request: no method",
                ));
            }
        };
        let params = message.get("params").cloned().unwrap_or(Value::Null);

        Some(match method {
            "initialize" => result(id, initialize(&params)),
            "ping" => result(id, json!({})),
            "tools/list" => result(id, json!({ "tools": tools() })),
            "tools/call" => match self.call(&params) {
                Ok(text) => result(id, tool_result(text, false)),
                Err(CallError::UnknownTool(e)) => error(id, -32602, &e),
                Err(CallError::Tool(e)) => result(id, tool_result(e, true)),
            },
            _ => error(id, -32601, &format!("Method not found: {method}")),
        })
    }

    fn call(&self, params: &Value) -> Result<String, CallError> {
        let name = params.get("name").and_then(Value::as_str).unwrap_or("");
        let args = params.get("arguments").cloned().unwrap_or(json!({}));

        match name {
            "remember" => self.remember(parse(args)?),
            "recall" => self.recall(parse(args)?),
            "sources" => self.sources(parse(args)?),
            "list_entities" => self.list_entities(parse(args)?),
            "list_conversations" => self.list_conversations(),
            "forget_conversation" => self.forget_conversation(parse(args)?),
            "forget_entity" => self.forget_entity(parse(args)?),
            _ => Err(CallError::UnknownTool(format!("Unknown tool: {name}"))),
        }
    }

    fn remember(&self, args: RememberArgs) -> Result<String, CallError> {
        self.with_memory(|memory| {
            let memo = Memo {
                messages: args.messages,
                entities: args.entities,
                facts: args.facts,
            };
            let stored = memory.remember(&args.conversation, &memo)?;
            Ok(format!(
                "Remembered in conversation '{}': {} message(s), {} new entity(ies), {} new fact(s).",
                args.conversation.trim(),
                stored.messages,
                stored.entities,
                stored.facts
            ))
        })
    }

    fn recall(&self, args: RecallArgs) -> Result<String, CallError> {
        if args.names.is_empty() {
            return Err(CallError::Tool(
                "Give the names of the entities to recall.".to_string(),
            ));
        }
        let hops = args.hops.unwrap_or(DEFAULT_HOPS);
        if !(1..=MAX_HOPS).contains(&hops) {
            return Err(CallError::Tool(format!(
                "The hops must be between 1 and {MAX_HOPS}."
            )));
        }
        self.with_memory(|memory| {
            let facts = memory.recall(&args.names, hops)?;
            if facts.is_empty() {
                let names: Vec<&str> = args.names.iter().map(|name| name.trim()).collect();
                return Ok(format!("Nothing known about: {}.", names.join(", ")));
            }
            Ok(limited(
                facts.iter().map(ToString::to_string),
                "facts, recall fewer names or hops",
            ))
        })
    }

    fn sources(&self, args: NameArgs) -> Result<String, CallError> {
        self.with_memory(|memory| {
            let messages = memory.sources(&args.name)?;
            if messages.is_empty() {
                return Ok(format!("No messages mention '{}'.", args.name.trim()));
            }
            Ok(limited(
                messages
                    .iter()
                    .map(|m| format!("{}: {}", m.role, m.text.replace('\n', "\\n"))),
                "messages",
            ))
        })
    }

    fn list_entities(&self, args: ListArgs) -> Result<String, CallError> {
        let contains = args.contains.unwrap_or_default().trim().to_lowercase();
        self.with_memory(|memory| {
            let entities: Vec<Entity> = memory
                .entities()?
                .into_iter()
                .filter(|e| e.name.to_lowercase().contains(&contains))
                .collect();
            if entities.is_empty() {
                return Ok(if contains.is_empty() {
                    "No entities are known yet.".to_string()
                } else {
                    format!("No entity names contain '{contains}'.")
                });
            }
            Ok(limited(
                entities.iter().map(|e| {
                    if e.kind.is_empty() {
                        e.name.clone()
                    } else {
                        format!("{} ({})", e.name, e.kind)
                    }
                }),
                "entities, narrow them with `contains`",
            ))
        })
    }

    fn list_conversations(&self) -> Result<String, CallError> {
        self.with_memory(|memory| {
            let conversations = memory.conversations()?;
            if conversations.is_empty() {
                return Ok("No conversations are remembered.".to_string());
            }
            Ok(limited(conversations.into_iter(), "conversations"))
        })
    }

    fn forget_conversation(&self, args: ConversationArgs) -> Result<String, CallError> {
        self.with_memory(|memory| {
            Ok(if memory.forget_conversation(&args.conversation)? {
                format!("Forgot conversation '{}'.", args.conversation.trim())
            } else {
                format!("There is no conversation '{}'.", args.conversation.trim())
            })
        })
    }

    fn forget_entity(&self, args: NameArgs) -> Result<String, CallError> {
        self.with_memory(|memory| {
            Ok(if memory.forget_entity(&args.name)? {
                format!("Forgot '{}' with its facts.", args.name.trim())
            } else {
                format!("There is no entity '{}'.", args.name.trim())
            })
        })
    }

    fn with_memory(
        &self,
        f: impl FnOnce(&mut AgentMemoryFile) -> Result<String, agdb::DbError>,
    ) -> Result<String, CallError> {
        let lock = self
            .lock()
            .map_err(|e| CallError::Tool(format!("Cannot lock the memory '{}': {e}", self.db)))?;
        let result = AgentMemoryFile::new(&self.db)
            .and_then(|mut memory| f(&mut memory))
            .map_err(|e| CallError::Tool(format!("Memory error: {e}")));
        drop(lock);
        result
    }

    fn lock(&self) -> std::io::Result<File> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(format!("{}.lock", self.db))?;
        file.lock()?;
        Ok(file)
    }
}

enum CallError {
    UnknownTool(String),
    // Also the invalid arguments so that the model sees what to correct.
    Tool(String),
}

fn parse<T: for<'de> Deserialize<'de>>(args: Value) -> Result<T, CallError> {
    serde_json::from_value(args).map_err(|e| CallError::Tool(format!("Invalid arguments: {e}")))
}

// At most MAX_LINES lines so that a large memory does not flood the context
// of the agent, with a last line saying how many more there are.
fn limited(items: impl Iterator<Item = String>, more: &str) -> String {
    let mut lines: Vec<String> = items.collect();
    let rest = lines.len().saturating_sub(MAX_LINES);
    lines.truncate(MAX_LINES);
    if rest > 0 {
        lines.push(format!("... and {rest} more {more}."));
    }
    lines.join("\n")
}

fn initialize(params: &Value) -> Value {
    let version = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .filter(|requested| SUPPORTED_VERSIONS.contains(requested))
        .unwrap_or(SUPPORTED_VERSIONS[0]);

    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": "agdb_memory", "version": env!("CARGO_PKG_VERSION") },
        "instructions": INSTRUCTIONS,
    })
}

fn tool_result(text: String, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

fn result(id: Value, result: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()
}

fn error(id: Value, code: i64, message: &str) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }).to_string()
}

fn tools() -> Value {
    let entity = json!({
        "type": "object",
        "properties": {
            "name": { "type": "string", "description": "Unique, case sensitive, non-empty name, e.g. 'agdb'. Reuse the exact names from list_entities." },
            "kind": { "type": "string", "description": "What it is, e.g. 'person', 'project', 'language'." }
        },
        "required": ["name"]
    });
    let fact = json!({
        "type": "object",
        "properties": {
            "from": { "type": "string", "description": "Entity name the fact is about." },
            "relation": { "type": "string", "description": "Short verb phrase, e.g. 'is written in'." },
            "to": { "type": "string", "description": "Related entity name." }
        },
        "required": ["from", "relation", "to"]
    });
    let message = json!({
        "type": "object",
        "properties": {
            "role": { "type": "string", "description": "'user' or 'assistant'." },
            "text": { "type": "string" },
            "mentions": { "type": "array", "items": { "type": "string" }, "description": "Entity names the message mentions." }
        },
        "required": ["role", "text"]
    });

    json!([
        {
            "name": "remember",
            "description": "Store durable knowledge: entities and facts (from relation to) between them, optionally with the key messages they came from. Known entities and facts are reused, not duplicated. Entities named only in facts or mentions are created automatically.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "conversation": { "type": "string", "description": "Id of the conversation or topic, e.g. a session id or 'project-x'. Remembering it again appends." },
                    "entities": { "type": "array", "items": entity },
                    "facts": { "type": "array", "items": fact },
                    "messages": { "type": "array", "items": message }
                },
                "required": ["conversation"]
            }
        },
        {
            "name": "recall",
            "description": "Recall the facts about the named entities in either direction ('X relation Y' where the entity is X or Y), and of the entities reached that way up to `hops` steps (default 2). Names are case sensitive, use list_entities to find the exact ones. Call before answering with the entities the user's message is about.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "names": { "type": "array", "items": { "type": "string" }, "minItems": 1, "description": "Entity names to start from." },
                    "hops": { "type": "integer", "minimum": 1, "maximum": MAX_HOPS, "description": "How many relations to follow, default 2." }
                },
                "required": ["names"]
            }
        },
        {
            "name": "sources",
            "description": "The remembered messages mentioning the entity, i.e. where the knowledge about it came from, one `role: text` per line (newlines in the text escaped as \\n).",
            "inputSchema": {
                "type": "object",
                "properties": { "name": { "type": "string" } },
                "required": ["name"]
            }
        },
        {
            "name": "list_entities",
            "description": "List the known entities with their kinds, by name. Useful to find the exact names to recall.",
            "inputSchema": {
                "type": "object",
                "properties": { "contains": { "type": "string", "description": "Only the entities whose name contains this text, ignoring case." } }
            }
        },
        {
            "name": "list_conversations",
            "description": "List the ids of the remembered conversations.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "forget_conversation",
            "description": "Remove a conversation and its messages, keeping the entities and facts learned from it.",
            "inputSchema": {
                "type": "object",
                "properties": { "conversation": { "type": "string" } },
                "required": ["conversation"]
            }
        },
        {
            "name": "forget_entity",
            "description": "Remove an entity with all its facts and mentions, e.g. when the user asks to forget it or it is wrong.",
            "inputSchema": {
                "type": "object",
                "properties": { "name": { "type": "string" } },
                "required": ["name"]
            }
        }
    ])
}
