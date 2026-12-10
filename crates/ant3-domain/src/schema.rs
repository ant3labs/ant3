//! Bounded JSON Schema subset for Preset parameters.
use serde_json::Value;
use std::collections::BTreeSet;

const SCHEMA_PROPERTIES: usize = 64;
const SCHEMA_DEPTH: usize = 16;
const SCHEMA_NODES: usize = 512;

pub fn check_schema(schema: &Value) -> Result<(), String> {
    fn walk(s: &Value, depth: usize, nodes: &mut usize) -> Result<(), String> {
        *nodes += 1;
        let o = s.as_object().ok_or("schema_must_be_object")?;
        if depth > SCHEMA_DEPTH
            || *nodes > SCHEMA_NODES
            || o.keys().any(|k| {
                ![
                    "type",
                    "description",
                    "title",
                    "properties",
                    "required",
                    "additionalProperties",
                    "items",
                    "enum",
                    "minimum",
                    "maximum",
                    "minLength",
                    "maxLength",
                    "minItems",
                    "maxItems",
                ]
                .contains(&k.as_str())
            })
        {
            return Err("unsupported_or_oversized_schema".into());
        }
        let kind = s["type"].as_str().ok_or("schema_type_required")?;
        if ![
            "object", "array", "string", "integer", "number", "boolean", "null",
        ]
        .contains(&kind)
        {
            return Err("unsupported_schema_type".into());
        }
        if let Some(v) = o.get("enum")
            && (v.as_array().is_none_or(|a| a.is_empty() || a.len() > 100))
        {
            return Err("invalid_schema_enum".into());
        }
        for key in ["description", "title"] {
            if let Some(v) = o.get(key)
                && !v.is_string()
            {
                return Err("invalid_schema_annotation".into());
            }
        }
        for (min, max, types, integer) in [
            ("minimum", "maximum", &["integer", "number"][..], false),
            ("minLength", "maxLength", &["string"][..], true),
            ("minItems", "maxItems", &["array"][..], true),
        ] {
            for key in [min, max] {
                if let Some(v) = o.get(key)
                    && (!types.contains(&kind)
                        || if integer {
                            v.as_u64().is_none()
                        } else {
                            v.as_f64().is_none()
                        })
                {
                    return Err("invalid_schema_bound".into());
                }
            }
            if let (Some(min), Some(max)) = (s[min].as_f64(), s[max].as_f64())
                && min > max
            {
                return Err("invalid_schema_bound".into());
            }
        }
        match kind {
            "object" => {
                if !s["additionalProperties"].is_boolean() {
                    return Err("additional_properties_must_be_explicit".into());
                }
                let props = s["properties"]
                    .as_object()
                    .ok_or("schema_properties_required")?;
                if props.len() > SCHEMA_PROPERTIES {
                    return Err("too_many_schema_properties".into());
                }
                for nested in props.values() {
                    walk(nested, depth + 1, nodes)?;
                }
                if let Some(required) = o.get("required") {
                    let required = required.as_array().ok_or("invalid_required")?;
                    let mut seen = BTreeSet::new();
                    for key in required {
                        let key = key.as_str().ok_or("invalid_required")?;
                        if !props.contains_key(key) || !seen.insert(key) {
                            return Err("invalid_required".into());
                        }
                    }
                }
            }
            "array" => walk(&s["items"], depth + 1, nodes)?,
            _ => {}
        }
        for key in ["properties", "required", "additionalProperties"] {
            if o.contains_key(key) && kind != "object" {
                return Err("schema_keyword_type_mismatch".into());
            }
        }
        if o.contains_key("items") && kind != "array" {
            return Err("schema_keyword_type_mismatch".into());
        }
        Ok(())
    }
    walk(schema, 0, &mut 0)
}
/// Validate a value against an already checked schema.
pub fn validate_value(schema: &Value, value: &Value) -> Result<(), String> {
    let kind = schema["type"].as_str().ok_or("invalid_schema")?;
    let matches = match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        _ => false,
    };
    if !matches
        || schema
            .get("enum")
            .is_some_and(|e| !e.as_array().unwrap().contains(value))
    {
        return Err("schema_value_mismatch".into());
    }
    if let Some(object) = value.as_object() {
        let props = schema["properties"].as_object().ok_or("invalid_schema")?;
        if schema["additionalProperties"] == false && object.keys().any(|k| !props.contains_key(k))
        {
            return Err("unexpected_property".into());
        }
        if let Some(required) = schema["required"].as_array()
            && required
                .iter()
                .any(|k| !object.contains_key(k.as_str().unwrap()))
        {
            return Err("missing_property".into());
        }
        for (key, nested) in props {
            if let Some(v) = object.get(key) {
                validate_value(nested, v)?;
            }
        }
    }
    if let Some(array) = value.as_array() {
        bounds(schema, array.len() as f64, "minItems", "maxItems")?;
        for v in array {
            validate_value(&schema["items"], v)?;
        }
    }
    if let Some(text) = value.as_str() {
        bounds(
            schema,
            text.chars().count() as f64,
            "minLength",
            "maxLength",
        )?;
    }
    if let Some(number) = value.as_f64() {
        let integer = |v: &Value| {
            v.as_i64()
                .map(i128::from)
                .or_else(|| v.as_u64().map(i128::from))
        };
        for key in ["minimum", "maximum"] {
            if let Some(bound) = schema.get(key) {
                let violates = if let (Some(a), Some(b)) = (integer(value), integer(bound)) {
                    if key == "minimum" { a < b } else { a > b }
                } else if key == "minimum" {
                    number < bound.as_f64().unwrap()
                } else {
                    number > bound.as_f64().unwrap()
                };
                if violates {
                    return Err("schema_bound_exceeded".into());
                }
            }
        }
    }
    Ok(())
}
fn bounds(schema: &Value, value: f64, min: &str, max: &str) -> Result<(), String> {
    if schema[min].as_f64().is_some_and(|v| value < v)
        || schema[max].as_f64().is_some_and(|v| value > v)
    {
        Err("schema_bound_exceeded".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    #[test]
    fn schema_contract_rejects_unsupported_keywords_and_validates_nested_values() {
        use super::{check_schema, validate_value};
        assert!(check_schema(&json!({"type":"string","pattern":".*"})).is_err());
        assert!(check_schema(&json!({"type":"string","maxItems":2})).is_err());
        let schema = json!({"type":"object","properties":{"values":{"type":"array","maxItems":2,"items":{"type":"integer","minimum":0}}},"required":["values"],"additionalProperties":false});
        check_schema(&schema).unwrap();
        validate_value(&schema, &json!({"values":[0,1]})).unwrap();
        for bad in [
            json!({}),
            json!({"values":[-1]}),
            json!({"values":[0,1,2]}),
            json!({"values":[],"extra":1}),
        ] {
            assert!(validate_value(&schema, &bad).is_err());
        }
    }
}
