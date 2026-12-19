use crate::tool::schema::INTENT_SUMMARY_FIELD;
use serde::de::DeserializeOwned;
use serde_json::{Map, Number, Value};

/// 从参数中读取模型自带的单次调用说明（intent_summary）：去空白后非空才算有效。
/// 这是唯一入口：顶层校验、预派发守卫与呈现层都经此读取，不另起字段。
pub fn intent_summary_of(args: &Map<String, Value>) -> Option<String> {
    args.get(INTENT_SUMMARY_FIELD)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// 解码前剥离 intent_summary：它是呈现元数据，不是工具真实参数，
/// 带 deny_unknown_fields 的参数结构不得因此被拒。原始 call.arguments 不改动，
/// 呈现层仍可从原始参数读到该值。
fn without_intent_summary(args: &Value) -> Value {
    match args {
        Value::Object(fields) if fields.contains_key(INTENT_SUMMARY_FIELD) => {
            let mut fields = fields.clone();
            fields.remove(INTENT_SUMMARY_FIELD);
            Value::Object(fields)
        }
        _ => args.clone(),
    }
}

const ARG_ALIASES: &[(&str, &str)] = &[
    ("file_path", "path"),
    ("filepath", "path"),
    ("filename", "path"),
    ("file", "path"),
    ("directory", "path"),
    ("dir", "path"),
    ("folder", "path"),
    ("old_str", "old_text"),
    ("old_string", "old_text"),
    ("oldText", "old_text"),
    ("new_str", "new_text"),
    ("new_string", "new_text"),
    ("newText", "new_text"),
    ("replaceAll", "replace_all"),
    ("cmd", "command"),
    ("regexp", "pattern"),
    ("regex", "pattern"),
    ("query", "pattern"),
    ("include", "glob"),
    ("file_pattern", "glob"),
    ("ignore_case", "case_insensitive"),
    ("caseInsensitive", "case_insensitive"),
    ("workdir", "cwd"),
    ("working_dir", "cwd"),
    ("working_directory", "cwd"),
    ("timeout", "timeout_secs"),
    ("text", "content"),
];

/// 前置入参别名归一化：仅当目标 Schema 明确定义了规范字段且调用未提供该规范字段时，
/// 才将高频模型漂移别名（如 `file_path` → `path`、`old_str` → `old_text`）就地重命名，
/// 既降低无效 `InvalidArgs` 重试，又不削弱对未知非法键的严格拒绝。
pub fn normalize_tool_args_in_place(parameters: &Value, args: &mut Map<String, Value>) -> bool {
    normalize_object(parameters, args)
}

fn normalize_object(schema: &Value, obj: &mut Map<String, Value>) -> bool {
    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return false;
    };
    let mut changed = false;
    // 兼容模型把 `edit` 单条替换平铺在顶层（old_text/old_str + new_text/new_str）而非包进 `edits: [...]`
    if props.contains_key("edits")
        && !props.contains_key("old_text")
        && !obj.contains_key("edits")
        && !obj.contains_key("patch")
    {
        let old_key = ["old_text", "old_str", "old_string", "oldText"]
            .into_iter()
            .find(|k| obj.contains_key(*k));
        let new_key = ["new_text", "new_str", "new_string", "newText"]
            .into_iter()
            .find(|k| obj.contains_key(*k));
        if let (Some(ok), Some(nk)) = (old_key, new_key) {
            let old_val = obj.remove(ok).unwrap();
            let new_val = obj.remove(nk).unwrap();
            let mut item = Map::new();
            item.insert("old_text".into(), old_val);
            item.insert("new_text".into(), new_val);
            for ra_key in ["replace_all", "replaceAll"] {
                if let Some(ra_val) = obj.remove(ra_key) {
                    item.insert("replace_all".into(), ra_val);
                    break;
                }
            }
            obj.insert("edits".into(), Value::Array(vec![Value::Object(item)]));
            changed = true;
        }
    }
    let renames: Vec<(String, &'static str)> = obj
        .keys()
        .filter(|k| !props.contains_key(k.as_str()))
        .filter_map(|k| {
            ARG_ALIASES
                .iter()
                .find(|(alias, canonical)| {
                    *alias == k.as_str()
                        && props.contains_key(*canonical)
                        && !obj.contains_key(*canonical)
                })
                .map(|(_, canonical)| (k.clone(), *canonical))
        })
        .collect();
    for (from, to) in renames {
        if !obj.contains_key(to)
            && let Some(val) = obj.remove(&from)
        {
            obj.insert(to.to_owned(), val);
            changed = true;
        }
    }
    for (key, value) in obj.iter_mut() {
        let Some(prop_schema) = props.get(key) else {
            continue;
        };
        match value {
            Value::Object(nested) => {
                changed |= normalize_object(prop_schema, nested);
            }
            Value::Array(items) => {
                if let Some(item_schema) = prop_schema.get("items") {
                    for item in items {
                        if let Value::Object(nested) = item {
                            changed |= normalize_object(item_schema, nested);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    changed
}

pub fn decode_args<A: DeserializeOwned>(args: &Value) -> Result<A, serde_json::Error> {
    let stripped = without_intent_summary(args);
    A::deserialize(&stripped).or_else(|error| as_integers(&stripped).unwrap_or(Err(error)))
}

pub(crate) fn decode_text<A: DeserializeOwned>(args: &str) -> Result<A, serde_json::Error> {
    match serde_json::from_str::<Value>(args) {
        Ok(value) => decode_args(&without_intent_summary(&value)),
        Err(_) => serde_json::from_str(args),
    }
}

fn as_integers<A: DeserializeOwned>(args: &Value) -> Option<Result<A, serde_json::Error>> {
    let mut whole = args.clone();
    integers(&mut whole).then(|| A::deserialize(&whole))
}

fn integers(value: &mut Value) -> bool {
    match value {
        Value::Number(number) if number.is_f64() => match whole(number) {
            Some(Whole::Unsigned(unsigned)) => {
                *number = unsigned.into();
                true
            }
            Some(Whole::Signed(signed)) => {
                *number = signed.into();
                true
            }
            None => false,
        },
        Value::Array(items) => {
            let mut any = false;
            for item in items {
                any |= integers(item);
            }
            any
        }
        Value::Object(fields) => {
            let mut any = false;
            for field in fields.values_mut() {
                any |= integers(field);
            }
            any
        }
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Whole {
    Signed(i64),
    Unsigned(u64),
}

pub(crate) fn whole(number: &Number) -> Option<Whole> {
    if let Some(unsigned) = number.as_u64() {
        return Some(Whole::Unsigned(unsigned));
    }
    if let Some(signed) = number.as_i64() {
        return Some(Whole::Signed(signed));
    }
    let float = number.as_f64().filter(|float| float.fract() == 0.0)?;

    if (0.0..18_446_744_073_709_551_616.0).contains(&float) {
        Some(Whole::Unsigned(float as u64))
    } else if (-9_223_372_036_854_775_808.0..0.0).contains(&float) {
        Some(Whole::Signed(float as i64))
    } else {
        None
    }
}
