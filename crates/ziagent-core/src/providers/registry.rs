use std::borrow::Cow;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::RwLock;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::catalog::NotFound;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Format {
    OpenAi,
    Anthropic,
    Gemini,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::OpenAi, Format::Anthropic, Format::Gemini];

    pub fn as_str(self) -> &'static str {
        match self {
            Format::OpenAi => "openai",
            Format::Anthropic => "anthropic",
            Format::Gemini => "gemini",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|format| format.as_str() == name)
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Format {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Format {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Self::named(&name).ok_or_else(|| {
            de::Error::custom(format!("`{name}` is not a protocol family (openai, anthropic, gemini)"))
        })
    }
}

static DECLARED: RwLock<Vec<&'static str>> = RwLock::new(Vec::new());

fn intern(vendor: &str) -> &'static str {
    if let Some(existing) = DECLARED
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .copied()
        .find(|name| *name == vendor)
    {
        return existing;
    }
    let mut names = DECLARED
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(existing) = names.iter().copied().find(|name| *name == vendor) {
        return existing;
    }
    let leaked: &'static str = Box::leak(vendor.to_owned().into_boxed_str());
    names.push(leaked);
    leaked
}

#[derive(Debug, Clone, Copy)]
pub struct ProviderId {
    vendor: &'static str,
    format: Option<Format>,
}

impl PartialEq for ProviderId {
    fn eq(&self, other: &Self) -> bool {
        self.vendor == other.vendor && self.format == other.format
    }
}

impl Eq for ProviderId {}

impl Hash for ProviderId {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.vendor.hash(state);
        self.format.hash(state);
    }
}

impl ProviderId {
    pub fn declare(vendor: &str) -> Result<Self, SelectionError> {
        if vendor.is_empty() || vendor.contains('/') || vendor.contains(char::is_whitespace) {
            return Err(SelectionError::Malformed {
                selection: vendor.to_owned(),
            });
        }
        Ok(Self {
            vendor: intern(vendor),
            format: None,
        })
    }

    pub fn vendor(&self) -> &'static str {
        self.vendor
    }

    pub fn format(&self) -> Option<Format> {
        self.format
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.format {
            Some(format) => write!(f, "{}/{format}", self.vendor),
            None => f.write_str(self.vendor),
        }
    }
}

impl Serialize for ProviderId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ProviderId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let selection = String::deserialize(deserializer)?;
        let (vendor, format) = match selection.split_once('/') {
            Some((v, fmt)) => {
                let family = Format::named(fmt)
                    .ok_or_else(|| de::Error::custom(format!("unknown protocol family `{fmt}`")))?;
                (v, Some(family))
            }
            None => (selection.as_str(), None),
        };
        if vendor.is_empty() || vendor.contains(char::is_whitespace) {
            return Err(de::Error::custom(format!("malformed provider id `{selection}`")));
        }
        Ok(Self {
            vendor: intern(vendor),
            format,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SelectionError {
    #[error("`{selection}` is not a valid provider name")]
    Malformed { selection: String },
}

#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error(transparent)]
    NotFound(#[from] NotFound),
    #[error("尚未为模型供应商 {vendor} 注册适配器")]
    Unconfigured { vendor: String },
    #[error("{vendor} 缺少凭据")]
    MissingKey {
        vendor: String,
        tried: Vec<Cow<'static, str>>,
    },
    #[error("{0}")]
    Provider(String),
}
