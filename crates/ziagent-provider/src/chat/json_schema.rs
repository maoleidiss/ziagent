use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonSchemaDialect {
    OpenAiStrict,
    OpenAiStrictTool,
    AnthropicStructured,
}

pub fn sanitize_json_schema(schema: &Value, dialect: JsonSchemaDialect) -> Value {
    let policy = match dialect {
        JsonSchemaDialect::OpenAiStrict => SchemaPolicy {
            require_all_properties: true,
            inline_ref_annotations: true,
            inline_root_ref: false,
        },
        JsonSchemaDialect::OpenAiStrictTool => SchemaPolicy {
            require_all_properties: true,
            inline_ref_annotations: true,
            inline_root_ref: true,
        },
        JsonSchemaDialect::AnthropicStructured => SchemaPolicy {
            require_all_properties: false,
            inline_ref_annotations: false,
            inline_root_ref: false,
        },
    };
    if policy.inline_root_ref
        && let Some(inlined) = inline_root_ref(schema)
    {
        normalize_schema(&inlined, &inlined, policy)
    } else {
        normalize_schema(schema, schema, policy)
    }
}

#[derive(Clone, Copy)]
struct SchemaPolicy {
    require_all_properties: bool,
    inline_ref_annotations: bool,
    inline_root_ref: bool,
}

const SCHEMA_MAP_KEYWORDS: &[&str] = &[
    "properties",
    "patternProperties",
    "$defs",
    "definitions",
    "dependentSchemas",
];

const SCHEMA_VALUE_KEYWORDS: &[&str] = &[
    "additionalProperties",
    "unevaluatedProperties",
    "propertyNames",
    "contains",
    "items",
    "additionalItems",
    "unevaluatedItems",
    "not",
    "if",
    "then",
    "else",
    "contentSchema",
];

const SCHEMA_ARRAY_KEYWORDS: &[&str] = &["allOf", "anyOf", "oneOf", "prefixItems"];

const REF_INLINE_ANNOTATION_KEYWORDS: &[&str] = &["title", "description", "default", "nullable"];
const ROOT_REF_SIBLING_KEYWORDS: &[&str] = &[
    "$schema",
    "$defs",
    "definitions",
    "title",
    "description",
    "default",
];

fn inline_root_ref(schema: &Value) -> Option<Value> {
    let map = schema.as_object()?;
    let reference = map.get("$ref")?.as_str()?;
    if !map
        .keys()
        .all(|key| key == "$ref" || ROOT_REF_SIBLING_KEYWORDS.contains(&key.as_str()))
    {
        return None;
    }
    let resolved = resolve_reference(reference, schema)?.as_object()?;
    let mut inlined = resolved.clone();
    for (key, value) in map {
        if key != "$ref" {
            inlined.insert(key.clone(), value.clone());
        }
    }
    Some(Value::Object(inlined))
}

fn normalize_schema(schema: &Value, root: &Value, policy: SchemaPolicy) -> Value {
    match schema {
        Value::Object(map) => normalize_schema_object(map, root, policy),
        other => other.clone(),
    }
}

fn normalize_schema_object(map: &Map<String, Value>, root: &Value, policy: SchemaPolicy) -> Value {
    if policy.inline_ref_annotations
        && map.len() > 1
        && let Some(reference) = map.get("$ref").and_then(Value::as_str)
        && map
            .keys()
            .all(|key| key == "$ref" || REF_INLINE_ANNOTATION_KEYWORDS.contains(&key.as_str()))
        && let Some(resolved) = resolve_reference(reference, root).and_then(Value::as_object)
    {
        let mut inlined = resolved.clone();
        for (key, value) in map {
            if key != "$ref" {
                inlined.insert(key.clone(), value.clone());
            }
        }
        return normalize_schema(&Value::Object(inlined), root, policy);
    }

    let convert_discriminated_union = map.get("oneOf").is_some_and(|one_of| {
        !map.contains_key("anyOf") && one_of_has_disjoint_const_tag(one_of, root)
    });
    let mut out = Map::new();
    for (key, value) in map {
        if convert_discriminated_union && key == "oneOf" {
            out.insert(
                "anyOf".to_string(),
                normalize_schema_array(value, root, policy),
            );
            continue;
        }
        if SCHEMA_MAP_KEYWORDS.contains(&key.as_str())
            && let Value::Object(schema_map) = value
        {
            let normalized = schema_map
                .iter()
                .map(|(name, sub_schema)| {
                    (name.clone(), normalize_schema(sub_schema, root, policy))
                })
                .collect();
            out.insert(key.clone(), Value::Object(normalized));
            continue;
        }
        if SCHEMA_VALUE_KEYWORDS.contains(&key.as_str()) {
            out.insert(key.clone(), normalize_schema(value, root, policy));
            continue;
        }
        if SCHEMA_ARRAY_KEYWORDS.contains(&key.as_str()) {
            out.insert(key.clone(), normalize_schema_array(value, root, policy));
            continue;
        }
        out.insert(key.clone(), value.clone());
    }

    let is_object =
        out.get("type").and_then(Value::as_str) == Some("object") || out.contains_key("properties");
    if is_object {
        out.entry("additionalProperties".to_string())
            .or_insert(Value::Bool(false));
        if policy.require_all_properties
            && let Some(Value::Object(properties)) = out.get("properties")
        {
            let mut required: Vec<Value> = properties.keys().cloned().map(Value::String).collect();
            match out.get("required") {
                Some(Value::Array(existing)) if existing.iter().all(Value::is_string) => {
                    for name in existing {
                        if !required.contains(name) {
                            required.push(name.clone());
                        }
                    }
                    out.insert("required".to_string(), Value::Array(required));
                }
                None => {
                    out.insert("required".to_string(), Value::Array(required));
                }
                Some(_) => {}
            }
        }
    }

    Value::Object(out)
}

fn normalize_schema_array(value: &Value, root: &Value, policy: SchemaPolicy) -> Value {
    match value {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| normalize_schema(item, root, policy))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn one_of_has_disjoint_const_tag(one_of: &Value, root: &Value) -> bool {
    let Some(branches) = one_of.as_array().filter(|branches| branches.len() >= 2) else {
        return false;
    };
    let Some(first) = branches
        .first()
        .map(|branch| resolve_local_ref(branch, root))
        .and_then(Value::as_object)
    else {
        return false;
    };
    let Some(first_properties) = first.get("properties").and_then(Value::as_object) else {
        return false;
    };

    first_properties.keys().any(|property_name| {
        let mut seen = Vec::with_capacity(branches.len());
        for branch in branches {
            let Some(branch) = resolve_local_ref(branch, root).as_object() else {
                return false;
            };
            let is_required = branch
                .get("required")
                .and_then(Value::as_array)
                .is_some_and(|required| {
                    required
                        .iter()
                        .any(|name| name.as_str() == Some(property_name))
                });
            if !is_required {
                return false;
            }
            let Some(constant) = branch
                .get("properties")
                .and_then(Value::as_object)
                .and_then(|properties| properties.get(property_name))
                .and_then(Value::as_object)
                .and_then(|schema| schema.get("const"))
            else {
                return false;
            };
            if seen.contains(constant) {
                return false;
            }
            seen.push(constant.clone());
        }
        true
    })
}

fn resolve_local_ref<'a>(schema: &'a Value, root: &'a Value) -> &'a Value {
    let Some(reference) = schema
        .as_object()
        .filter(|map| map.len() == 1)
        .and_then(|map| map.get("$ref"))
        .and_then(Value::as_str)
    else {
        return schema;
    };
    resolve_reference(reference, root).unwrap_or(schema)
}

fn resolve_reference<'a>(reference: &str, root: &'a Value) -> Option<&'a Value> {
    let mut current = root.pointer(reference.strip_prefix('#')?)?;
    for _ in 0..32 {
        let Some(next_reference) = current
            .as_object()
            .filter(|map| map.len() == 1)
            .and_then(|map| map.get("$ref"))
            .and_then(Value::as_str)
        else {
            return Some(current);
        };
        let next = root.pointer(next_reference.strip_prefix('#')?)?;
        if std::ptr::eq(current, next) {
            return None;
        }
        current = next;
    }
    None
}
