"""The helpers the generated modules call: the Rust `Option` and list methods
Python has no expression for and the JSON encoding of the serde types."""

from __future__ import annotations

import enum
from collections.abc import Callable
from typing import NoReturn, TypeVar

_T = TypeVar("_T")
_R = TypeVar("_R")
_E = TypeVar("_E", bound=BaseException)


def panic(message: str) -> NoReturn:
    raise RuntimeError(message)


def expect(value: _T | None, message: str) -> _T:
    if value is None:
        raise RuntimeError(message)

    return value


def unwrap(value: _T | None) -> _T:
    return expect(value, "called `Option::unwrap()` on a `None` value")


def unwrap_or(value: _T | None, default: _T) -> _T:
    return default if value is None else value


def map_some(value: _T | None, f: Callable[[_T], _R]) -> _R | None:
    return None if value is None else f(value)


def find(values: list[_T], test: Callable[[_T], bool]) -> _T | None:
    return next((v for v in values if test(v)), None)


def pop(values: list[_T]) -> _T | None:
    return values.pop() if values else None


def last(values: list[_T]) -> _T | None:
    return values[-1] if values else None


def unwrap_err(call: Callable[[], object], error: type[_E]) -> _E:
    try:
        call()
    except error as e:
        return e

    raise RuntimeError("called `Result::unwrap_err()` on an `Ok` value")


def is_record(value: object) -> bool:
    """Whether the value is a caller's object: a dict or an instance with
    attributes."""
    return isinstance(value, dict) or (
        hasattr(value, "__dict__") and not isinstance(value, type)
    )


def entries(value: object) -> list[tuple[str, object]]:
    """The (key, value) entries of a caller's dict or object."""
    if isinstance(value, dict):
        return [(str(k), v) for k, v in value.items()]

    return [(k, v) for k, v in vars(value).items() if not k.startswith("_")]


def json_value(value: object) -> object:
    """The JSON value of a serde type, a list or a primitive."""
    to_json = getattr(value, "to_json", None)

    if callable(to_json):
        return to_json()

    if isinstance(value, enum.Enum):
        return value.value

    if isinstance(value, (list, tuple)):
        return [json_value(v) for v in value]

    return value


def _type_error(expected: str, json: object) -> TypeError:
    return TypeError(f"expected {expected}, got {type(json).__name__}")


def json_object(json: object) -> dict[str, object]:
    if not isinstance(json, dict):
        raise _type_error("an object", json)

    return json


def json_array(json: object) -> list[object]:
    """The JSON array or the tuple of the values a transport returns."""
    if isinstance(json, tuple):
        return list(json)

    if not isinstance(json, list):
        raise _type_error("an array", json)

    return json


def json_at(values: list[object], i: int) -> object:
    return values[i] if i < len(values) else None


def json_bool(json: object) -> bool:
    if not isinstance(json, bool):
        raise _type_error("a bool", json)

    return json


def json_int(json: object) -> int:
    if not isinstance(json, int) or isinstance(json, bool):
        raise _type_error("an int", json)

    return json


def json_float(json: object) -> float:
    if isinstance(json, int) and not isinstance(json, bool):
        return float(json)

    if not isinstance(json, float):
        raise _type_error("a float", json)

    return json


def json_str(json: object) -> str:
    if not isinstance(json, str):
        raise _type_error("a string", json)

    return json


def json_list(json: object, decode: Callable[[object], _T]) -> list[_T]:
    return [decode(v) for v in json_array(json)]


def json_pair(
    json: object, first: Callable[[object], _T], second: Callable[[object], _R]
) -> tuple[_T, _R]:
    values = json_array(json)
    return (first(json_at(values, 0)), second(json_at(values, 1)))


def json_option(json: object, decode: Callable[[object], _T]) -> _T | None:
    return None if json is None else decode(json)


def json_variant(json: object) -> tuple[str, object]:
    """The name and the payload of an externally tagged variant."""
    if isinstance(json, str):
        return (json, None)

    if isinstance(json, dict) and len(json) == 1:
        ((tag, value),) = json.items()

        if isinstance(tag, str):
            return (tag, value)

    raise _type_error("a variant", json)
