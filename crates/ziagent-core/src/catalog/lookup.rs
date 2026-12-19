use std::fmt;
use std::sync::Arc;

use super::ModelSpec;

#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Matched {
    Exact,
}

#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved<'a> {
    pub spec: &'a ModelSpec,
    pub matched: Matched,
    pub(super) shared: &'a Arc<ModelSpec>,
}

impl Resolved<'_> {
    pub fn shared(&self) -> Arc<ModelSpec> {
        Arc::clone(self.shared)
    }
}

#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotFound {
    pub reference: String,
}

impl fmt::Display for NotFound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the catalog lists no model `{}`", self.reference)
    }
}

impl std::error::Error for NotFound {}
