use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{SavedAgent, Session};

pub const MODEL: &str = "ziagent::model";

pub const TITLE: &str = "ziagent::title";

pub const CURRENT: &str = "ziagent::current_agent";

impl SavedAgent {
    pub fn value<T: DeserializeOwned>(&self, key: &str) -> Option<Result<T, serde_json::Error>> {
        value(&self.saved, key)
    }

    pub fn model(&self) -> Option<String> {
        self.value(MODEL)?.ok()
    }

    pub fn title(&self) -> Option<String> {
        self.value(TITLE)?.ok()
    }
}

fn value<T: DeserializeOwned>(
    state: &BTreeMap<String, Value>,
    key: &str,
) -> Option<Result<T, serde_json::Error>> {
    state.get(key).map(T::deserialize)
}

impl Session {
    pub fn value<T: DeserializeOwned>(&self, key: &str) -> Option<Result<T, serde_json::Error>> {
        value(&self.saved, key)
    }

    pub fn main_agent(&self) -> Option<&SavedAgent> {
        let top = (self.agents.iter()).filter(|agent| agent.parent.is_none() && !agent.retired);
        let current = self.value::<String>(CURRENT).and_then(Result::ok);
        let named = top
            .clone()
            .find(|agent| Some(&agent.id) == current.as_ref());
        named.or_else(|| top.min_by_key(|agent| &agent.id))
    }
}
