mod connector;
mod lookup;
mod spec;

use std::sync::Arc;

use crate::providers::registry::ProviderId;

pub use connector::{Connector, Provide, Transport};
pub use lookup::{Matched, NotFound, Resolved};
pub use spec::{
    CacheSupport, Modalities, ModelSpec, Pricing, ReasoningChoice, ReasoningSupport,
    UnknownReasoning,
};

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    entries: Arc<Vec<Arc<ModelSpec>>>,
}

impl Catalog {
    pub fn get(&self, provider: ProviderId, model: &str) -> Option<Resolved<'_>> {
        self.get_vendor(provider.vendor(), model)
    }

    pub fn resolve(&self, reference: &str) -> Result<Resolved<'_>, NotFound> {
        parse_reference(reference)
            .and_then(|(vendor, model)| self.get_vendor(vendor, model))
            .ok_or_else(|| NotFound {
                reference: reference.to_owned(),
            })
    }

    pub fn iter(&self) -> impl Iterator<Item = &ModelSpec> {
        self.entries.iter().map(|spec| &**spec)
    }

    pub fn insert(&mut self, spec: ModelSpec) {
        let position = self.position(spec.provider.vendor(), &spec.id);
        let entry = Arc::new(spec);
        let entries = Arc::make_mut(&mut self.entries);
        match position {
            Ok(index) => {
                if let Some(slot) = entries.get_mut(index) {
                    *slot = entry;
                }
            }
            Err(index) => entries.insert(index, entry),
        }
    }

    fn get_vendor(&self, vendor: &str, model: &str) -> Option<Resolved<'_>> {
        let shared = self.entry(vendor, model)?;
        Some(Resolved {
            spec: shared,
            matched: Matched::Exact,
            shared,
        })
    }

    fn entry(&self, vendor: &str, model: &str) -> Option<&Arc<ModelSpec>> {
        self.position(vendor, model)
            .ok()
            .and_then(|index| self.entries.get(index))
    }

    fn position(&self, vendor: &str, model: &str) -> Result<usize, usize> {
        self.entries
            .binary_search_by(|spec| (spec.provider.vendor(), spec.id.as_str()).cmp(&(vendor, model)))
    }
}

fn parse_reference(text: &str) -> Option<(&str, &str)> {
    let (vendor, rest) = text.split_once('/')?;
    if vendor.is_empty() || rest.is_empty() {
        return None;
    }
    if let Some((format, model)) = rest.split_once(':')
        && crate::providers::registry::Format::named(format).is_some()
    {
        return (!model.is_empty()).then_some((vendor, model));
    }
    Some((vendor, rest))
}
