use derive_more::{Display, From};
use serde::de::{self, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

use crate::chat::WebSearchConfig;

#[derive(Debug, Clone, PartialEq, Eq, Display, From)]
pub enum ToolName {
    #[display("WebSearch")]
    WebSearch,

    #[from(String, &String, &str)]
    #[display("{_0}")]
    Custom(String),
}

impl ToolName {
    pub fn as_str(&self) -> &str {
        match self {
            Self::WebSearch => "WebSearch",
            Self::Custom(name) => name.as_str(),
        }
    }
}

impl AsRef<str> for ToolName {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl From<ToolName> for String {
    fn from(name: ToolName) -> Self {
        match name {
            ToolName::Custom(n) => n,
            other => other.as_str().to_string(),
        }
    }
}

impl From<&ToolName> for String {
    fn from(name: &ToolName) -> Self {
        name.as_str().to_string()
    }
}

impl Serialize for ToolName {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::Custom(name) => serializer.serialize_str(name),
            Self::WebSearch => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("WebSearch", &())?;
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for ToolName {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ToolNameVisitor;

        impl<'de> Visitor<'de> for ToolNameVisitor {
            type Value = ToolName;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a string (custom tool) or {\"WebSearch\": null} (built-in)")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<ToolName, E> {
                Ok(ToolName::Custom(value.to_string()))
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<ToolName, A::Error> {
                let key: String = map
                    .next_key()?
                    .ok_or_else(|| de::Error::custom("empty object"))?;
                match key.as_str() {
                    "WebSearch" => {
                        let _: serde::de::IgnoredAny = map.next_value()?;
                        Ok(ToolName::WebSearch)
                    }
                    other => Err(de::Error::unknown_variant(other, &["WebSearch"])),
                }
            }
        }

        deserializer.deserialize_any(ToolNameVisitor)
    }
}

#[derive(Debug, Clone, From, PartialEq, Eq)]
pub enum ToolConfig {
    #[from]
    WebSearch(WebSearchConfig),

    #[from]
    Custom(serde_json::Value),
}

impl Serialize for ToolConfig {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::Custom(conf) => conf.serialize(serializer),
            Self::WebSearch(conf) => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("WebSearch", conf)?;
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for ToolConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;

        if let serde_json::Value::Object(ref map) = value
            && map.len() == 1
            && let Some(inner) = map.get("WebSearch")
        {
            let config: WebSearchConfig =
                serde_json::from_value(inner.clone()).map_err(de::Error::custom)?;
            return Ok(ToolConfig::WebSearch(config));
        }

        Ok(ToolConfig::Custom(value))
    }
}
