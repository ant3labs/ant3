//! Preflight only unambiguous JSON Schema fields. Tools retain domain validation.
use crate::{Call, Error, Result, ToolSpec};
use serde_json::{Value, json};

pub(super) fn prepare(call: &mut Call, admitted: &[ToolSpec]) -> Result<()> {
    if let Some(spec) = admitted.iter().find(|s| s.name == call.name) {
        check(&mut call.arguments, &spec.parameters, "$", 0)?;
    }
    Ok(())
}

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn invalid(path: &str, expected: &str, actual: &str) -> Error {
    Error::new("invalid_arguments").explain(
        format!("{path} expects {expected}, got {actual}. Correct this field before retrying."),
        json!({"field":path, "expected":expected, "actual":actual}),
    )
}

fn check(value: &mut Value, schema: &Value, path: &str, depth: usize) -> Result<()> {
    // Leave unions, references and conditional contracts to the owning tool.
    if depth >= 32
        || ["$ref", "anyOf", "oneOf", "allOf", "if", "not"]
            .iter()
            .any(|k| schema.get(k).is_some())
    {
        return Ok(());
    }
    let Some(expected) = schema["type"].as_str() else {
        return Ok(());
    };
    if let Some(text) = value.as_str() {
        match expected {
            "integer" if text.len() <= 20 => {
                if let Ok(number) = serde_json::from_str::<serde_json::Number>(text)
                    && (number.is_i64() || number.is_u64())
                {
                    *value = Value::Number(number);
                }
            }
            "boolean" if matches!(text, "true" | "false") => *value = Value::Bool(text == "true"),
            _ => {}
        }
    }
    let actual = kind(value);
    if actual != expected && !(actual == "integer" && expected == "number") {
        return Err(invalid(path, expected, actual));
    }
    if let Some(options) = schema["enum"].as_array()
        && !options.contains(value)
    {
        let mut error = invalid(path, "one of the declared enum values", actual);
        error.details["allowed"] = json!(options.iter().take(16).collect::<Vec<_>>());
        return Err(error);
    }
    match value {
        Value::Object(fields) => {
            for key in schema["required"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if !fields.contains_key(key) {
                    return Err(invalid(
                        &format!("{path}.{key}"),
                        "a required value",
                        "missing",
                    ));
                }
            }
            for (key, child) in fields {
                if let Some(rule) = schema["properties"].get(key) {
                    check(child, rule, &format!("{path}.{key}"), depth + 1)?;
                }
            }
        }
        Value::Array(items) if schema["items"].is_object() => {
            for (i, item) in items.iter_mut().enumerate() {
                check(item, &schema["items"], &format!("{path}[{i}]"), depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}
