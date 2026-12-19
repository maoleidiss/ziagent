use crate::json_utils::remove_preserving_order;
use schemars::generate::SchemaSettings;
use schemars::transform::RecursiveTransform;
use schemars::{JsonSchema, Schema};
use serde_json::Value;

pub fn args_schema<A: JsonSchema>() -> Value {
    let mut settings = SchemaSettings::draft2020_12().with_transform(RecursiveTransform(plain));
    settings.inline_subschemas = true;
    settings.meta_schema = None;
    let mut schema = settings.into_generator().into_root_schema_for::<A>();
    if let Some(root) = schema.as_object_mut() {
        remove_preserving_order(root, "description");
        debug_assert!(
            root.get("type").and_then(Value::as_str) == Some("object")
                && !root.contains_key("oneOf")
                && !root.contains_key("anyOf"),
            "工具参数必须定义为扁平 struct（顶层 type=object，禁止根级 oneOf/anyOf）：{root:?}"
        );
    }
    schema.to_value()
}

/// 每个工具调用必须由模型自带的一句短说明字段名；呈现层（activity describe_tool）
/// 读取它作为该行唯一文案，执行解码时统一剥离（见 decode 模块）。
pub const INTENT_SUMMARY_FIELD: &str = "intent_summary";

/// intent_summary 的 schema 说明只留一行提醒；完整规则单点放在系统提示词
/// （prompts.rs 的 system_prompt 与 worker_system_prompt），避免每工具重复长说明。
pub const INTENT_SUMMARY_DESCRIPTION: &str = "REQUIRED: short purpose clause, user's language, no trailing period, no paths/code.";

/// 把必填 intent_summary 注入工具参数 schema：已存在同名字段时只补 required，
/// 不覆盖既有定义（避免第二套说明字段）。所有注册路径在 insert_registered 收口调用，
/// 直构造 ToolDefinition 的路径（如 code_nav）显式调用同一函数。
pub fn inject_intent_summary_schema(parameters: &mut Value) {
    let Some(root) = parameters.as_object_mut() else {
        return;
    };
    let props = root
        .entry("properties")
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    let Some(props) = props.as_object_mut() else {
        return;
    };
    if !props.contains_key(INTENT_SUMMARY_FIELD) {
        let mut rebuilt = serde_json::Map::new();
        rebuilt.insert(
            INTENT_SUMMARY_FIELD.to_owned(),
            serde_json::json!({
                "type": "string",
                "minLength": 1,
                "description": INTENT_SUMMARY_DESCRIPTION,
            }),
        );
        for (key, value) in std::mem::take(props) {
            rebuilt.insert(key, value);
        }
        *props = rebuilt;
    }
    let required = root
        .entry("required")
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(required) = required.as_array_mut()
        && !required
            .iter()
            .any(|v| v.as_str() == Some(INTENT_SUMMARY_FIELD))
    {
        required.insert(0, Value::String(INTENT_SUMMARY_FIELD.to_owned()));
    }
}

fn plain(schema: &mut Schema) {
    let Some(schema) = schema.as_object_mut() else {
        return;
    };
    if let Some(Value::String(text)) = schema.get_mut("description") {
        let paragraphs: Vec<String> = text.split("\n\n").map(|p| p.replace('\n', " ")).collect();
        *text = paragraphs.join("\n\n");
    }
    if let Some(default_val) = schema.get("default").cloned() {
        let formatted = match &default_val {
            Value::Bool(b) => Some(b.to_string()),
            Value::Number(n) => Some(n.to_string()),
            Value::String(s) if !s.is_empty() && s.len() <= 32 => Some(format!("`{s}`")),
            _ => None,
        };
        if let Some(def) = formatted {
            match schema.get_mut("description") {
                Some(Value::String(text)) => {
                    if !text.to_ascii_lowercase().contains("default") {
                        text.push_str(&format!(" (default: {def})"));
                    }
                }
                None => {
                    schema.insert("description".to_owned(), Value::String(format!("Default: {def}.")));
                }
                _ => {}
            }
        }
    }
    for key in ["title", "default", "format"] {
        remove_preserving_order(schema, key);
    }
    if schema.contains_key("properties") && !schema.contains_key("additionalProperties") {
        schema.insert("additionalProperties".to_owned(), Value::Bool(false));
    }
    let required = schema.get("required").cloned().unwrap_or_default();
    if let Some(Value::Object(properties)) = schema.get_mut("properties") {
        let required = required.as_array().map(Vec::as_slice).unwrap_or_default();
        properties
            .iter_mut()
            .filter(|(name, _)| !required.iter().any(|r| r.as_str() == Some(name.as_str())))
            .for_each(|(_, property)| omit_null(property));
    }
}

fn omit_null(schema: &mut Value) {
    let Some(schema) = schema.as_object_mut() else {
        return;
    };
    if let Some(Value::Array(alternatives)) = schema.get_mut("anyOf") {
        let null = serde_json::json!({"type": "null"});
        let before = alternatives.len();
        alternatives.retain(|alternative| *alternative != null);
        if let [Value::Object(only)] = alternatives.as_slice()
            && before > 1
        {
            let only = only.clone();
            remove_preserving_order(schema, "anyOf");
            for (key, value) in only {
                schema.entry(key).or_insert(value);
            }
        }
    }
    if let Some(Value::Array(types)) = schema.get_mut("type")
        && types.iter().any(|kind| kind == "null")
    {
        types.retain(|kind| kind != "null");
        if let [kind] = types.as_slice() {
            let kind = kind.clone();
            schema.insert("type".to_owned(), kind);
        }
        if let Some(Value::Array(values)) = schema.get_mut("enum") {
            values.retain(|value| !value.is_null());
        }
    }
}
