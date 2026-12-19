//! 只在读取旧版本的结构化标识时规范化名称，不改写用户正文、路径或工具参数。
use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer};
use serde_json::Value;

pub const LEGACY_TEST_API_KEY: &str = "ZAGENT_TEST_API_KEY";

pub fn canonical_key(value: &str) -> Cow<'_, str> {
    match value.strip_prefix("zagent") {
        Some("") => Cow::Borrowed("ziagent"),
        Some(tail) if tail.starts_with(['.', '_', ':', '-']) => {
            Cow::Owned(format!("ziagent{tail}"))
        }
        _ => Cow::Borrowed(value),
    }
}

pub fn deserialize_key<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(canonical_key(&value).into_owned())
}

pub fn deserialize_slots<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, Value>, D::Error> {
    let slots = BTreeMap::<String, Value>::deserialize(deserializer)?;
    // 排序后的新标识在旧标识之后，混合记录中显式的新值优先。
    Ok(slots
        .into_iter()
        .map(|(key, value)| (canonical_key(&key).into_owned(), value))
        .collect())
}
