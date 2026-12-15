use ring::digest::SHA256;
use ring::digest::digest;
use serde_json::Value;

/// Serializes the `value` as canonical JSON: object keys sorted, no
/// whitespace. The same value always gives the same text, whatever the
/// order its objects were built in.
pub(crate) fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write(value, &mut out);
    out
}

/// The SHA-256 of the canonical JSON of the `value`, in lower case hex.
pub(crate) fn hash(value: &Value) -> String {
    digest(&SHA256, canonical_json(value).as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn write(value: &Value, out: &mut String) {
    match value {
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                write(&map[key], out);
            }
            out.push('}');
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    mod canonical_json {
        use super::*;

        #[test]
        fn canonical_json_should_sort_keys_at_every_level() {
            let value = json!({"b": [1, {"z": null, "a": true}], "a": "x\"y"});

            assert_eq!(
                canonical_json(&value),
                r#"{"a":"x\"y","b":[1,{"a":true,"z":null}]}"#
            );
        }
    }

    mod hash {
        use super::*;

        #[test]
        fn hash_should_not_depend_on_key_order() {
            let mut first = serde_json::Map::new();
            first.insert("a".into(), json!(1));
            first.insert("b".into(), json!(2));
            let mut second = serde_json::Map::new();
            second.insert("b".into(), json!(2));
            second.insert("a".into(), json!(1));

            assert_eq!(hash(&Value::Object(first)), hash(&Value::Object(second)));
        }

        #[test]
        fn hash_should_be_the_sha256_of_the_canonical_json() {
            assert_eq!(
                hash(&json!("abc")),
                "6cc43f858fbb763301637b5af970e2a46b46f461f27e5a0f41e009c59b827b25"
            );
        }
    }
}
