//! The runtime module of the generated Python modules: the helpers they
//! import (see [`Python::helpers`](super::Python::helpers)), with the helpers,
//! imports and type variables these use.

use std::collections::BTreeSet;
use std::fmt::Write as _;

/// A function of the runtime.
struct Helper {
    name: &'static str,
    /// The helpers it calls.
    calls: &'static [&'static str],
    /// The `(module, name)` it imports, an empty name for `import module`.
    imports: &'static [(&'static str, &'static str)],
    /// The type variables of its signature.
    type_vars: &'static [&'static str],
    code: &'static str,
}

/// The type variables by name, in the order of their declarations.
const TYPE_VARS: &[(&str, &str)] = &[
    ("_T", "TypeVar(\"_T\")"),
    ("_R", "TypeVar(\"_R\")"),
    ("_E", "TypeVar(\"_E\", bound=BaseException)"),
];

const CALLABLE: (&str, &str) = ("collections.abc", "Callable");

/// The helpers in the order of the module.
const HELPERS: &[Helper] = &[
    Helper {
        name: "panic",
        calls: &[],
        imports: &[("typing", "NoReturn")],
        type_vars: &[],
        code: r#"def panic(message: str) -> NoReturn:
    raise RuntimeError(message)"#,
    },
    Helper {
        name: "expect",
        calls: &[],
        imports: &[],
        type_vars: &["_T"],
        code: r#"def expect(value: _T | None, message: str) -> _T:
    if value is None:
        raise RuntimeError(message)

    return value"#,
    },
    Helper {
        name: "unwrap",
        calls: &["expect"],
        imports: &[],
        type_vars: &["_T"],
        code: r#"def unwrap(value: _T | None) -> _T:
    return expect(value, "called `Option::unwrap()` on a `None` value")"#,
    },
    Helper {
        name: "unwrap_or",
        calls: &[],
        imports: &[],
        type_vars: &["_T"],
        code: r#"def unwrap_or(value: _T | None, default: _T) -> _T:
    return default if value is None else value"#,
    },
    Helper {
        name: "map_some",
        calls: &[],
        imports: &[CALLABLE],
        type_vars: &["_T", "_R"],
        code: r#"def map_some(value: _T | None, f: Callable[[_T], _R]) -> _R | None:
    return None if value is None else f(value)"#,
    },
    Helper {
        name: "find",
        calls: &[],
        imports: &[CALLABLE],
        type_vars: &["_T"],
        code: r#"def find(values: list[_T], test: Callable[[_T], bool]) -> _T | None:
    return next((v for v in values if test(v)), None)"#,
    },
    Helper {
        name: "pop",
        calls: &[],
        imports: &[],
        type_vars: &["_T"],
        code: r#"def pop(values: list[_T]) -> _T | None:
    return values.pop() if values else None"#,
    },
    Helper {
        name: "last",
        calls: &[],
        imports: &[],
        type_vars: &["_T"],
        code: r#"def last(values: list[_T]) -> _T | None:
    return values[-1] if values else None"#,
    },
    Helper {
        name: "unwrap_err",
        calls: &[],
        imports: &[CALLABLE],
        type_vars: &["_E"],
        code: r#"def unwrap_err(call: Callable[[], object], error: type[_E]) -> _E:
    try:
        call()
    except error as e:
        return e

    raise RuntimeError("called `Result::unwrap_err()` on an `Ok` value")"#,
    },
    Helper {
        name: "is_record",
        calls: &[],
        imports: &[],
        type_vars: &[],
        code: r#"def is_record(value: object) -> bool:
    """Whether the value is a caller's object: a dict or an instance with
    attributes."""
    return isinstance(value, dict) or (
        hasattr(value, "__dict__") and not isinstance(value, type)
    )"#,
    },
    Helper {
        name: "entries",
        calls: &[],
        imports: &[],
        type_vars: &[],
        code: r#"def entries(value: object) -> list[tuple[str, object]]:
    """The (key, value) entries of a caller's dict or object."""
    if isinstance(value, dict):
        return [(str(k), v) for k, v in value.items()]

    return [(k, v) for k, v in vars(value).items() if not k.startswith("_")]"#,
    },
    Helper {
        name: "json_value",
        calls: &[],
        imports: &[("enum", "")],
        type_vars: &[],
        code: r#"def json_value(value: object) -> object:
    """The JSON value of a serde type, a list or a primitive."""
    to_json = getattr(value, "to_json", None)

    if callable(to_json):
        return to_json()

    if isinstance(value, enum.Enum):
        return value.value

    if isinstance(value, (list, tuple)):
        return [json_value(v) for v in value]

    return value"#,
    },
    Helper {
        name: "_type_error",
        calls: &[],
        imports: &[],
        type_vars: &[],
        code: r#"def _type_error(expected: str, json: object) -> TypeError:
    return TypeError(f"expected {expected}, got {type(json).__name__}")"#,
    },
    Helper {
        name: "json_object",
        calls: &["_type_error"],
        imports: &[],
        type_vars: &[],
        code: r#"def json_object(json: object) -> dict[str, object]:
    if not isinstance(json, dict):
        raise _type_error("an object", json)

    return json"#,
    },
    Helper {
        name: "json_array",
        calls: &["_type_error"],
        imports: &[],
        type_vars: &[],
        code: r#"def json_array(json: object) -> list[object]:
    """The JSON array or the tuple of the values a transport returns."""
    if isinstance(json, tuple):
        return list(json)

    if not isinstance(json, list):
        raise _type_error("an array", json)

    return json"#,
    },
    Helper {
        name: "json_at",
        calls: &[],
        imports: &[],
        type_vars: &[],
        code: r#"def json_at(values: list[object], i: int) -> object:
    return values[i] if i < len(values) else None"#,
    },
    Helper {
        name: "json_bool",
        calls: &["_type_error"],
        imports: &[],
        type_vars: &[],
        code: r#"def json_bool(json: object) -> bool:
    if not isinstance(json, bool):
        raise _type_error("a bool", json)

    return json"#,
    },
    Helper {
        name: "json_int",
        calls: &["_type_error"],
        imports: &[],
        type_vars: &[],
        code: r#"def json_int(json: object) -> int:
    if not isinstance(json, int) or isinstance(json, bool):
        raise _type_error("an int", json)

    return json"#,
    },
    Helper {
        name: "json_float",
        calls: &["_type_error"],
        imports: &[],
        type_vars: &[],
        code: r#"def json_float(json: object) -> float:
    if isinstance(json, int) and not isinstance(json, bool):
        return float(json)

    if not isinstance(json, float):
        raise _type_error("a float", json)

    return json"#,
    },
    Helper {
        name: "json_str",
        calls: &["_type_error"],
        imports: &[],
        type_vars: &[],
        code: r#"def json_str(json: object) -> str:
    if not isinstance(json, str):
        raise _type_error("a string", json)

    return json"#,
    },
    Helper {
        name: "json_list",
        calls: &["json_array"],
        imports: &[CALLABLE],
        type_vars: &["_T"],
        code: r#"def json_list(json: object, decode: Callable[[object], _T]) -> list[_T]:
    return [decode(v) for v in json_array(json)]"#,
    },
    Helper {
        name: "json_pair",
        calls: &["json_array", "json_at"],
        imports: &[CALLABLE],
        type_vars: &["_T", "_R"],
        code: r#"def json_pair(
    json: object, first: Callable[[object], _T], second: Callable[[object], _R]
) -> tuple[_T, _R]:
    values = json_array(json)
    return (first(json_at(values, 0)), second(json_at(values, 1)))"#,
    },
    Helper {
        name: "json_option",
        calls: &[],
        imports: &[CALLABLE],
        type_vars: &["_T"],
        code: r#"def json_option(json: object, decode: Callable[[object], _T]) -> _T | None:
    return None if json is None else decode(json)"#,
    },
    Helper {
        name: "json_variant",
        calls: &["_type_error"],
        imports: &[],
        type_vars: &[],
        code: r#"def json_variant(json: object) -> tuple[str, object]:
    """The name and the payload of an externally tagged variant."""
    if isinstance(json, str):
        return (json, None)

    if isinstance(json, dict) and len(json) == 1:
        ((tag, value),) = json.items()

        if isinstance(tag, str):
            return (tag, value)

    raise _type_error("a variant", json)"#,
    },
];

/// The runtime module of the `used` helpers after the `header`, and the
/// names of the helpers it does not have.
pub fn runtime(header: &str, used: &[&str]) -> (String, Vec<String>) {
    let mut unknown = BTreeSet::new();
    let mut included = BTreeSet::new();
    let mut stack: Vec<&str> = used.to_vec();

    while let Some(name) = stack.pop() {
        match HELPERS.iter().find(|h| h.name == name) {
            Some(h) if included.insert(h.name) => stack.extend(h.calls),
            Some(_) => {}
            None => {
                unknown.insert(name.to_owned());
            }
        }
    }

    let helpers: Vec<&Helper> = HELPERS
        .iter()
        .filter(|h| included.contains(h.name))
        .collect();
    let type_vars: Vec<&(&str, &str)> = TYPE_VARS
        .iter()
        .filter(|(v, _)| helpers.iter().any(|h| h.type_vars.contains(v)))
        .collect();
    let mut imports: BTreeSet<(&str, &str)> = helpers
        .iter()
        .flat_map(|h| h.imports.iter().copied())
        .collect();

    if !type_vars.is_empty() {
        imports.insert(("typing", "TypeVar"));
    }

    let mut code = format!(
        "{header}\n\n\"\"\"The helpers the generated modules call: the Rust `Option` and list methods\nPython has no expression for and the JSON encoding of the serde types.\"\"\"\n\nfrom __future__ import annotations\n"
    );

    if !imports.is_empty() {
        code.push('\n');
    }

    for (module, _) in imports.iter().filter(|(_, name)| name.is_empty()) {
        let _ = writeln!(code, "import {module}");
    }

    let mut from: Vec<(&str, Vec<&str>)> = Vec::new();

    for (module, name) in imports.iter().filter(|(_, name)| !name.is_empty()) {
        match from.last_mut() {
            Some((m, names)) if m == module => names.push(name),
            _ => from.push((module, vec![name])),
        }
    }

    for (module, names) in from {
        let _ = writeln!(code, "from {module} import {}", names.join(", "));
    }

    if !type_vars.is_empty() {
        code.push('\n');
    }

    for (name, value) in type_vars {
        let _ = writeln!(code, "{name} = {value}");
    }

    for h in helpers {
        let _ = write!(code, "\n\n{}\n", h.code);
    }

    (code, unknown.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    mod runtime {
        use super::*;

        #[test]
        fn runtime_should_have_the_used_helpers_and_those_they_call_with_their_imports() {
            let (code, unknown) = runtime("# header", &["json_pair", "panic", "json_value"]);

            assert_eq!(
                code,
                "# header\n\n\"\"\"The helpers the generated modules call: the Rust `Option` and list methods\nPython has no expression for and the JSON encoding of the serde types.\"\"\"\n\nfrom __future__ import annotations\n\nimport enum\nfrom collections.abc import Callable\nfrom typing import NoReturn, TypeVar\n\n_T = TypeVar(\"_T\")\n_R = TypeVar(\"_R\")\n\n\ndef panic(message: str) -> NoReturn:\n    raise RuntimeError(message)\n\n\ndef json_value(value: object) -> object:\n    \"\"\"The JSON value of a serde type, a list or a primitive.\"\"\"\n    to_json = getattr(value, \"to_json\", None)\n\n    if callable(to_json):\n        return to_json()\n\n    if isinstance(value, enum.Enum):\n        return value.value\n\n    if isinstance(value, (list, tuple)):\n        return [json_value(v) for v in value]\n\n    return value\n\n\ndef _type_error(expected: str, json: object) -> TypeError:\n    return TypeError(f\"expected {expected}, got {type(json).__name__}\")\n\n\ndef json_array(json: object) -> list[object]:\n    \"\"\"The JSON array or the tuple of the values a transport returns.\"\"\"\n    if isinstance(json, tuple):\n        return list(json)\n\n    if not isinstance(json, list):\n        raise _type_error(\"an array\", json)\n\n    return json\n\n\ndef json_at(values: list[object], i: int) -> object:\n    return values[i] if i < len(values) else None\n\n\ndef json_pair(\n    json: object, first: Callable[[object], _T], second: Callable[[object], _R]\n) -> tuple[_T, _R]:\n    values = json_array(json)\n    return (first(json_at(values, 0)), second(json_at(values, 1)))\n"
            );
            assert_eq!(unknown, Vec::<String>::new());
        }

        #[test]
        fn runtime_should_report_the_unknown_helpers_without_imports_for_none() {
            let (code, unknown) = runtime("# header", &["b", "a", "b"]);

            assert_eq!(
                code,
                "# header\n\n\"\"\"The helpers the generated modules call: the Rust `Option` and list methods\nPython has no expression for and the JSON encoding of the serde types.\"\"\"\n\nfrom __future__ import annotations\n"
            );
            assert_eq!(unknown, ["a", "b"]);
        }

        #[test]
        fn runtime_should_declare_the_bounded_type_variable() {
            let names: Vec<&str> = HELPERS.iter().map(|h| h.name).collect();

            let (code, unknown) = runtime("# header", &names);

            assert_eq!(unknown, Vec::<String>::new());
            assert!(code.contains("_E = TypeVar(\"_E\", bound=BaseException)\n"));
        }
    }
}
