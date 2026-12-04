//! The Python target: the [`Emitter`] for Python 3.11+. Enums follow
//! serde's external tagging: unit-only enums are `enum.Enum`, payload enums
//! are classes with static factory methods and a dataclass per variant.
//! `Option` is `T | None`, `int` and `float` are distinct and the data types
//! encode and decode their JSON by `to_json` and `from_json`.

mod emitter;
mod runtime;

pub use emitter::Emitter;
pub use emitter::Python;
pub use emitter::PythonConfig;
pub use emitter::dunder_all;
pub use emitter::sorted_imports;
pub use emitter::sorted_names;
pub use runtime::runtime;
