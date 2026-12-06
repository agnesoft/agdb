//! Long-term memory of an AI agent stored as a graph in an [`agdb`] database.
//!
//! The memory holds the conversations with their messages, the entities
//! (people, projects, technologies...) the messages mention and the facts
//! linking the entities:
//!
//! ```text
//! "conversations" -> conversation -> message -> entity -[relation]-> entity
//! "entities" -> entity
//! ```
//!
//! Recalling context for the next prompt is a traversal from the entities
//! mentioned in the new message along the facts. Every text is only ever
//! stored as a value, it is never parsed as a query so it cannot inject
//! anything into it.
//!
//! ```
//! use agdb_memory::AgentMemoryInMemory;
//! use agdb_memory::Fact;
//! use agdb_memory::Memo;
//! use agdb_memory::Message;
//!
//! let mut memory = AgentMemoryInMemory::new("agent").unwrap();
//! memory
//!     .remember(
//!         "chat1",
//!         &Memo {
//!             messages: vec![Message::new("user", "agdb is written in Rust.")
//!                 .mentions(["agdb", "Rust"])],
//!             entities: vec![],
//!             facts: vec![Fact::new("agdb", "is written in", "Rust")],
//!         },
//!     )
//!     .unwrap();
//!
//! let facts = memory.recall(["agdb"], 2).unwrap();
//! assert_eq!(facts[0].to_string(), "agdb is written in Rust");
//! ```

#[cfg(feature = "mcp")]
pub mod mcp;

use agdb::DbElement;
use agdb::DbError;
use agdb::DbErrorCategory;
use agdb::DbErrorType;
use agdb::DbId;
use agdb::DbImpl;
use agdb::DbType;
use agdb::FileStorageMemoryMapped;
use agdb::MemoryStorage;
use agdb::QueryBuilder;
use agdb::QueryResult;
use agdb::SearchQuery;
use agdb::StorageData;
use agdb::Transaction;
use agdb::TransactionMut;
use std::collections::HashMap;
use std::collections::HashSet;
use std::fmt::Display;

const CONVERSATIONS: &str = "conversations";
const ENTITIES: &str = "entities";
const CONVERSATION_PREFIX: &str = "conversation:";
const NAME: &str = "name";
const KIND: &str = "kind";
const ROLE: &str = "role";
const RELATION: &str = "relation";

/// Agent memory persisted in a memory mapped file (the default). Only one
/// process may open the file at a time: unlike the MCP server (the `mcp`
/// feature) the library takes no lock of its own.
pub type AgentMemoryFile = AgentMemory<FileStorageMemoryMapped>;

/// Agent memory held only in memory, e.g. for tests or a single session.
pub type AgentMemoryInMemory = AgentMemory<MemoryStorage>;

/// A message of a conversation, e.g. what the user wrote or what the model
/// answered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct Message {
    /// Who wrote the message, e.g. `user` or `assistant`.
    pub role: String,
    /// The text of the message.
    pub text: String,
    /// Names of the entities the message mentions. Not returned by
    /// [`AgentMemory::sources()`] as the mentioned entity is known there.
    #[cfg_attr(feature = "serde", serde(default))]
    pub mentions: Vec<String>,
}

impl Message {
    /// A message with no mentions.
    pub fn new(role: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            text: text.into(),
            mentions: vec![],
        }
    }

    /// Adds the names of the entities the message mentions.
    pub fn mentions<I: IntoIterator<Item = S>, S: Into<String>>(mut self, names: I) -> Self {
        self.mentions.extend(names.into_iter().map(Into::into));
        self
    }
}

/// A thing the agent knows about: a person, a project, a technology...
/// Its name identifies it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct Entity {
    /// What the entity is, e.g. `person` or `language`. Empty if unknown.
    #[cfg_attr(feature = "serde", serde(default))]
    pub kind: String,
    /// The unique name of the entity.
    pub name: String,
}

impl Entity {
    /// An entity of the `kind` (may be empty) identified by the `name`.
    pub fn new(kind: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            name: name.into(),
        }
    }
}

/// A relation between two entities, e.g. `agdb` `is written in` `Rust`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct Fact {
    /// Name of the entity the fact is about.
    pub from: String,
    /// The relation, e.g. `is written in`.
    pub relation: String,
    /// Name of the related entity.
    pub to: String,
}

impl Fact {
    /// The fact that `from` `relation` `to`, e.g. `agdb` `is written in`
    /// `Rust`.
    pub fn new(
        from: impl Into<String>,
        relation: impl Into<String>,
        to: impl Into<String>,
    ) -> Self {
        Self {
            from: from.into(),
            relation: relation.into(),
            to: to.into(),
        }
    }
}

impl Display for Fact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {} {}", self.from, self.relation, self.to)
    }
}

/// What to remember from (a part of) a conversation. The entities named in
/// the facts or the mentions do not have to be listed in `entities`, they
/// are created with an empty kind. List them to set their kind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct Memo {
    /// The messages to store in the conversation.
    #[cfg_attr(feature = "serde", serde(default))]
    pub messages: Vec<Message>,
    /// The entities to store or whose kind to update.
    #[cfg_attr(feature = "serde", serde(default))]
    pub entities: Vec<Entity>,
    /// The facts to store, the known ones are skipped.
    #[cfg_attr(feature = "serde", serde(default))]
    pub facts: Vec<Fact>,
}

/// What [`AgentMemory::remember()`] stored, the known entities and facts
/// are reused instead.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Remembered {
    /// The messages stored, i.e. all of them.
    pub messages: usize,
    /// The new entities, including those only named in facts or mentions.
    pub entities: usize,
    /// The new facts.
    pub facts: usize,
}

#[derive(DbType)]
struct StoredMessage {
    db_id: Option<DbId>,
    role: String,
    text: String,
}

#[derive(DbType)]
struct StoredEntity {
    db_id: Option<DbId>,
    kind: String,
    name: String,
}

/// The memory of an agent in an `agdb` database. Each agent (or each of
/// its users) would get its own file.
pub struct AgentMemory<S: StorageData> {
    db: DbImpl<S>,
}

impl<S: StorageData> AgentMemory<S> {
    /// Opens the memory in the `filename` file creating it if it does not
    /// exist.
    pub fn new(filename: &str) -> Result<Self, DbError> {
        Self::with_db(DbImpl::new(filename)?)
    }

    /// Uses an existing database, adding the `conversations` and
    /// `entities` root aliases and the `name` index of the memory that it
    /// does not have yet. The database should be dedicated to the memory:
    /// every node with a `name` value is taken for an entity.
    pub fn with_db(db: DbImpl<S>) -> Result<Self, DbError> {
        db.transaction_mut(|t| -> Result<(), DbError> {
            for alias in [CONVERSATIONS, ENTITIES] {
                if t.exec(QueryBuilder::select().ids(alias).query()).is_err() {
                    t.exec_mut(QueryBuilder::insert().nodes().aliases(alias).query())?;
                }
            }

            let indexes = t.exec(QueryBuilder::select().indexes().query())?;
            let indexed = indexes
                .elements
                .iter()
                .flat_map(|e| &e.values)
                .any(|kv| kv.key.string().is_ok_and(|key| key == NAME));
            if !indexed {
                t.exec_mut(QueryBuilder::insert().index(NAME).query())?;
            }

            Ok(())
        })?;

        Ok(Self { db })
    }

    /// The underlying database, e.g. for custom queries (including writes,
    /// as `agdb` databases are written through a shared reference) or a
    /// backup. The `&mut self` of the mutating methods of the memory states
    /// the intent only, it does not prevent writes through this database.
    pub fn db(&self) -> &DbImpl<S> {
        &self.db
    }

    /// Stores the messages, entities and facts of the `conversation` in one
    /// transaction. Remembering the same conversation again appends to it.
    /// The entities are looked up by their (case sensitive) name so a known
    /// entity is reused (and its kind updated if given) and a known fact is
    /// not stored twice. The conversation, names, kinds and relations are
    /// trimmed of surrounding whitespace. Fails without storing anything if
    /// the conversation, an entity name or a relation is empty.
    pub fn remember(&mut self, conversation: &str, memo: &Memo) -> Result<Remembered, DbError> {
        validate(memo)?;
        if conversation.trim().is_empty() {
            return Err(invalid("a conversation must not be empty"));
        }
        let alias = conversation_alias(conversation);

        self.db.transaction_mut(|t| -> Result<Remembered, DbError> {
            let mut remembered = Remembered {
                messages: memo.messages.len(),
                ..Default::default()
            };

            let conversation = match t.exec(QueryBuilder::select().ids(&alias).query()) {
                Ok(result) => result.elements[0].id,
                Err(_) => {
                    let id = t
                        .exec_mut(QueryBuilder::insert().nodes().aliases(&alias).query())?
                        .elements[0]
                        .id;
                    t.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(CONVERSATIONS)
                            .to(id)
                            .query(),
                    )?;
                    id
                }
            };

            for entity in &memo.entities {
                upsert_entity(t, &mut remembered, &entity.name, &entity.kind)?;
            }

            for message in &memo.messages {
                let id = t
                    .exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([&StoredMessage {
                                db_id: None,
                                role: message.role.clone(),
                                text: message.text.clone(),
                            }])
                            .query(),
                    )?
                    .elements[0]
                    .id;
                t.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from(conversation)
                        .to(id)
                        .query(),
                )?;

                let mut mentioned = HashSet::new();
                for name in &message.mentions {
                    let entity = upsert_entity(t, &mut remembered, name, "")?;
                    if mentioned.insert(entity) {
                        t.exec_mut(QueryBuilder::insert().edges().from(id).to(entity).query())?;
                    }
                }
            }

            for fact in &memo.facts {
                let relation = fact.relation.trim();
                let from = upsert_entity(t, &mut remembered, &fact.from, "")?;
                let to = upsert_entity(t, &mut remembered, &fact.to, "")?;
                let known = t
                    .exec(
                        QueryBuilder::search()
                            .from(from)
                            .where_()
                            .distance(1)
                            .and()
                            .key(RELATION)
                            .value(relation)
                            .query(),
                    )?
                    .elements
                    .iter()
                    .any(|edge| edge.to == to);

                if !known {
                    t.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(from)
                            .to(to)
                            .values_uniform([(RELATION, relation).into()])
                            .query(),
                    )?;
                    remembered.facts += 1;
                }
            }

            Ok(remembered)
        })
    }

    /// The facts around the named entities: those about them or pointing
    /// to them (in either direction) and, with more `hops`, the facts of the
    /// entities reached that way (1 = only the facts of the named entities).
    /// The closer facts come first, unknown names are ignored.
    pub fn recall(
        &self,
        names: impl IntoIterator<Item = impl AsRef<str>>,
        hops: u64,
    ) -> Result<Vec<Fact>, DbError> {
        self.db.transaction(|t| -> Result<Vec<Fact>, DbError> {
            let mut seen = HashSet::new();
            let mut visited = HashSet::new();
            let mut frontier = vec![];
            let mut facts = vec![];
            let mut known_names = HashMap::new();

            for name in names {
                if let Some(start) = find_entity(t.exec(entity_by_name(name.as_ref()))?)
                    && visited.insert(start)
                {
                    frontier.push(start);
                }
            }

            let mut hop = 0;

            while hop < hops && !frontier.is_empty() {
                let mut next = vec![];

                for entity in frontier {
                    for edge in fact_edges(t, entity)? {
                        if !seen.insert(edge.id) {
                            continue;
                        }

                        let other = if edge.from == entity {
                            edge.to
                        } else {
                            edge.from
                        };
                        if visited.insert(other) {
                            next.push(other);
                        }

                        facts.push(Fact {
                            from: entity_name(t, &mut known_names, edge.from)?,
                            relation: edge.values[0].value.string()?.clone(),
                            to: entity_name(t, &mut known_names, edge.to)?,
                        });
                    }
                }

                frontier = next;
                hop += 1;
            }

            Ok(facts)
        })
    }

    /// The messages mentioning the entity, i.e. where the agent knows it
    /// from. Empty if the entity is unknown.
    pub fn sources(&self, name: &str) -> Result<Vec<Message>, DbError> {
        self.db.transaction(|t| -> Result<Vec<Message>, DbError> {
            let Some(entity) = find_entity(t.exec(entity_by_name(name))?) else {
                return Ok(vec![]);
            };

            // The messages are the direct neighbours along the incoming
            // edges. The `role` key tells them apart from the "entities"
            // root and the entities with facts about this one.
            let messages: Vec<StoredMessage> = t
                .exec(
                    QueryBuilder::select()
                        .elements::<StoredMessage>()
                        .search()
                        .to(entity)
                        .where_()
                        .neighbor()
                        .and()
                        .keys(ROLE)
                        .query(),
                )?
                .try_into()?;

            Ok(messages
                .into_iter()
                .map(|m| Message::new(m.role, m.text))
                .collect())
        })
    }

    /// All known entities ordered by name (byte-wise, so `Rust` comes
    /// before `agdb`).
    pub fn entities(&self) -> Result<Vec<Entity>, DbError> {
        let stored: Vec<StoredEntity> = self
            .db
            .exec(
                QueryBuilder::select()
                    .elements::<StoredEntity>()
                    .search()
                    .from(ENTITIES)
                    .where_()
                    .neighbor()
                    .query(),
            )?
            .try_into()?;
        let mut entities: Vec<Entity> = stored
            .into_iter()
            .map(|e| Entity::new(e.kind, e.name))
            .collect();
        entities.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entities)
    }

    /// The ids of the remembered conversations ordered by id.
    pub fn conversations(&self) -> Result<Vec<String>, DbError> {
        let aliases = self.db.exec(QueryBuilder::select().aliases().query())?;
        let mut conversations: Vec<String> = aliases
            .elements
            .iter()
            .filter_map(|e| e.values.first())
            .filter_map(|kv| kv.value.string().ok())
            .filter_map(|alias| alias.strip_prefix(CONVERSATION_PREFIX))
            .map(str::to_string)
            .collect();
        conversations.sort();
        Ok(conversations)
    }

    /// Removes the conversation and its messages but keeps the entities and
    /// facts learned from it. Returns `false` if there was no such
    /// conversation.
    pub fn forget_conversation(&mut self, conversation: &str) -> Result<bool, DbError> {
        let alias = conversation_alias(conversation);

        self.db.transaction_mut(|t| -> Result<bool, DbError> {
            if t.exec(QueryBuilder::select().ids(&alias).query()).is_err() {
                return Ok(false);
            }

            // The conversation and its messages (distance 0 and 2) without
            // continuing to the entities the messages mention.
            let nodes = t.exec(
                QueryBuilder::search()
                    .from(&alias)
                    .where_()
                    .node()
                    .and()
                    .distance_less_than(3)
                    .query(),
            )?;
            t.exec_mut(QueryBuilder::remove().ids(nodes).query())?;
            Ok(true)
        })
    }

    /// Removes the entity with its facts and its mentions in the messages.
    /// Returns `false` if there was no such entity.
    pub fn forget_entity(&mut self, name: &str) -> Result<bool, DbError> {
        self.db.transaction_mut(|t| -> Result<bool, DbError> {
            let Some(entity) = find_entity(t.exec(entity_by_name(name))?) else {
                return Ok(false);
            };
            t.exec_mut(QueryBuilder::remove().ids(entity).query())?;
            Ok(true)
        })
    }
}

// The fact edges of the entity in both directions. Only the facts have the
// `relation` key, not the edges from the messages and the "entities" root
// (nor any other edges of a shared database).
fn fact_edges<S: StorageData>(t: &Transaction<S>, entity: DbId) -> Result<Vec<DbElement>, DbError> {
    let outgoing = t.exec(
        QueryBuilder::select()
            .values(RELATION)
            .search()
            .from(entity)
            .where_()
            .edge()
            .and()
            .distance_less_than(2)
            .and()
            .keys(RELATION)
            .query(),
    )?;
    let incoming = t.exec(
        QueryBuilder::select()
            .values(RELATION)
            .search()
            .to(entity)
            .where_()
            .edge()
            .and()
            .distance_less_than(2)
            .and()
            .keys(RELATION)
            .query(),
    )?;

    Ok(outgoing
        .elements
        .into_iter()
        .chain(incoming.elements)
        .collect())
}

fn validate(memo: &Memo) -> Result<(), DbError> {
    let names = memo
        .entities
        .iter()
        .map(|e| e.name.as_str())
        .chain(
            memo.messages
                .iter()
                .flat_map(|m| m.mentions.iter().map(String::as_str)),
        )
        .chain(
            memo.facts
                .iter()
                .flat_map(|f| [f.from.as_str(), f.to.as_str()]),
        );

    for name in names {
        if name.trim().is_empty() {
            return Err(invalid("an entity name must not be empty"));
        }
    }

    if memo.facts.iter().any(|f| f.relation.trim().is_empty()) {
        return Err(invalid("a fact relation must not be empty"));
    }

    Ok(())
}

fn invalid(description: &str) -> DbError {
    DbError::new(DbErrorCategory::Query, DbErrorType::NotAllowed, description)
}

// The name of the entity, each one read from the database once per call.
fn entity_name<S: StorageData>(
    t: &Transaction<S>,
    names: &mut HashMap<DbId, String>,
    id: DbId,
) -> Result<String, DbError> {
    if let Some(name) = names.get(&id) {
        return Ok(name.clone());
    }

    let result = t.exec(QueryBuilder::select().values(NAME).ids(id).query())?;
    let name = result.elements[0].values[0].value.string()?.clone();
    names.insert(id, name.clone());
    Ok(name)
}

fn conversation_alias(conversation: &str) -> String {
    format!("{CONVERSATION_PREFIX}{}", conversation.trim())
}

fn entity_by_name(name: &str) -> SearchQuery {
    QueryBuilder::search()
        .index(NAME)
        .value(name.trim())
        .query()
}

fn find_entity(result: QueryResult) -> Option<DbId> {
    result.ids().first().copied()
}

// Returns the existing entity of the name (updating its kind if a new one is
// given) or inserts a new one.
fn upsert_entity<S: StorageData>(
    t: &mut TransactionMut<S>,
    remembered: &mut Remembered,
    name: &str,
    kind: &str,
) -> Result<DbId, DbError> {
    let name = name.trim();
    let kind = kind.trim();

    if let Some(id) = find_entity(t.exec(entity_by_name(name))?) {
        if !kind.is_empty() {
            t.exec_mut(
                QueryBuilder::insert()
                    .values_uniform([(KIND, kind).into()])
                    .ids(id)
                    .query(),
            )?;
        }
        return Ok(id);
    }

    let id = t
        .exec_mut(
            QueryBuilder::insert()
                .nodes()
                .values([&StoredEntity {
                    db_id: None,
                    kind: kind.to_string(),
                    name: name.to_string(),
                }])
                .query(),
        )?
        .elements[0]
        .id;
    t.exec_mut(QueryBuilder::insert().edges().from(ENTITIES).to(id).query())?;
    remembered.entities += 1;
    Ok(id)
}
