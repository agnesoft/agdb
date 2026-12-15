//! Placeholders `{steps.<name>.<field>}` in the strings of a request,
//! filled in from the outputs of earlier steps when the bundle is applied.

use serde_json::Map;
use serde_json::Value;
use std::collections::HashMap;

const PREFIX: &str = "{steps.";

/// The placeholder `{steps.<step>.<field>}` that is filled in with the
/// field `field` of the output of the earlier step `step`, e.g. for a field
/// of a typed input.
pub fn placeholder(step: &str, field: &str) -> String {
    format!("{PREFIX}{step}.{field}}}")
}

/// The `text` with every `{steps.` turned into `{ steps.`, so text from
/// elsewhere (e.g. drafted by an agent) is never read as a placeholder and
/// cannot switch off a step's precondition.
pub fn literal(text: &str) -> String {
    text.replace(PREFIX, "{ steps.")
}

struct Placeholder<'a> {
    start: usize,
    end: usize,
    step: &'a str,
    field: &'a str,
}

/// The names of the steps the placeholders of the `value` refer to, in
/// order of appearance.
pub(crate) fn referenced_steps(value: &Value) -> Vec<String> {
    let mut steps = Vec::new();
    collect(value, &mut steps);
    steps
}

/// Replaces the placeholders of the `value` by the fields of the
/// `outputs` of earlier steps. A string that is a single placeholder takes
/// the field's value as it is (e.g. a number), otherwise the field is
/// written into the string.
pub(crate) fn fill(value: &Value, outputs: &HashMap<String, Value>) -> Result<Value, String> {
    match value {
        Value::String(text) => fill_string(text, outputs),
        Value::Array(items) => items
            .iter()
            .map(|item| fill(item, outputs))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        Value::Object(map) => {
            let mut filled = Map::new();
            for (key, item) in map {
                filled.insert(key.clone(), fill(item, outputs)?);
            }
            Ok(Value::Object(filled))
        }
        scalar => Ok(scalar.clone()),
    }
}

fn collect(value: &Value, steps: &mut Vec<String>) {
    match value {
        Value::String(text) => {
            steps.extend(parse(text).iter().map(|p| p.step.to_string()));
        }
        Value::Array(items) => items.iter().for_each(|item| collect(item, steps)),
        Value::Object(map) => map.values().for_each(|item| collect(item, steps)),
        _ => {}
    }
}

fn fill_string(text: &str, outputs: &HashMap<String, Value>) -> Result<Value, String> {
    let placeholders = parse(text);

    if let [single] = placeholders.as_slice()
        && single.start == 0
        && single.end == text.len()
    {
        return lookup(single, outputs).cloned();
    }

    let mut filled = String::new();
    let mut last = 0;

    for placeholder in &placeholders {
        filled.push_str(&text[last..placeholder.start]);
        match lookup(placeholder, outputs)? {
            Value::String(value) => filled.push_str(value),
            value => filled.push_str(&value.to_string()),
        }
        last = placeholder.end;
    }

    filled.push_str(&text[last..]);
    Ok(Value::String(filled))
}

fn lookup<'a>(
    placeholder: &Placeholder<'_>,
    outputs: &'a HashMap<String, Value>,
) -> Result<&'a Value, String> {
    outputs
        .get(placeholder.step)
        .and_then(|output| output.get(placeholder.field))
        .ok_or_else(|| {
            format!(
                "{PREFIX}{}.{}}} has no value",
                placeholder.step, placeholder.field
            )
        })
}

fn parse(text: &str) -> Vec<Placeholder<'_>> {
    let mut placeholders = Vec::new();
    let mut from = 0;

    while let Some(offset) = text[from..].find(PREFIX) {
        let start = from + offset;
        let inner_start = start + PREFIX.len();
        let Some(close) = text[inner_start..].find('}') else {
            break;
        };
        let end = inner_start + close + 1;

        if let Some((step, field)) = text[inner_start..end - 1].split_once('.')
            && !step.is_empty()
            && !field.is_empty()
        {
            placeholders.push(Placeholder {
                start,
                end,
                step,
                field,
            });
        }

        from = end;
    }

    placeholders
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn outputs() -> HashMap<String, Value> {
        HashMap::from([("create".to_string(), json!({"key": "T-1", "number": 7}))])
    }

    mod referenced_steps {
        use super::*;

        #[test]
        fn referenced_steps_should_find_placeholders_in_nested_strings() {
            let value = json!({
                "a": ["{steps.one.key}", 1, null],
                "b": {"c": "x {steps.two.id} y {steps.three.url}"}
            });

            assert_eq!(referenced_steps(&value), ["one", "two", "three"]);
        }

        #[test]
        fn referenced_steps_malformed_should_be_ignored() {
            for text in [
                "{steps.}",
                "{steps.one}",
                "{steps..key}",
                "{steps.one.}",
                "{steps.one.key",
                "{other.one.key}",
            ] {
                assert!(referenced_steps(&json!(text)).is_empty(), "{text}");
            }
        }
    }

    mod fill {
        use super::*;

        #[test]
        fn fill_whole_string_placeholder_should_keep_the_value_type() {
            assert_eq!(
                fill(&json!({"n": "{steps.create.number}"}), &outputs()),
                Ok(json!({"n": 7}))
            );
        }

        #[test]
        fn fill_should_write_fields_into_strings() {
            assert_eq!(
                fill(
                    &json!(["Key {steps.create.key}, n={steps.create.number}.", true]),
                    &outputs()
                ),
                Ok(json!(["Key T-1, n=7.", true]))
            );
        }

        #[test]
        fn fill_missing_field_should_fail() {
            for value in [
                json!("{steps.create.url}"),
                json!("see {steps.missing.key}"),
                json!([{"a": "{steps.create.url}"}]),
            ] {
                assert_eq!(
                    fill(&value, &outputs()).map_err(|e| e.contains("has no value")),
                    Err(true),
                    "{value}"
                );
            }
        }
    }
}
