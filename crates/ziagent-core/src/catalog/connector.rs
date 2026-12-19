use std::collections::HashMap;
use std::sync::Arc;

use super::{Catalog, ModelSpec};
use crate::providers::registry::{ConnectError, ProviderId};
use crate::serve::ErasedHandler;

pub trait Provide: Send + Sync + 'static {
    fn handler(
        &self,
        spec: &ModelSpec,
        catalog: &Catalog,
        transport: &Transport,
    ) -> Result<ErasedHandler, ConnectError>;
}

impl<F> Provide for F
where
    F: Fn(&ModelSpec, &Catalog, &Transport) -> Result<ErasedHandler, ConnectError>
        + Send
        + Sync
        + 'static,
{
    fn handler(
        &self,
        spec: &ModelSpec,
        catalog: &Catalog,
        transport: &Transport,
    ) -> Result<ErasedHandler, ConnectError> {
        self(spec, catalog, transport)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Transport;

#[derive(Clone, Default)]
pub struct Connector {
    catalog: Catalog,
    providers: HashMap<&'static str, Arc<dyn Provide>>,
    transport: Transport,
}

impl Connector {
    pub fn new(catalog: Catalog) -> Self {
        Self {
            catalog,
            providers: HashMap::new(),
            transport: Transport,
        }
    }

    pub fn provide(&mut self, vendor: ProviderId, provider: impl Provide) {
        self.providers.insert(vendor.vendor(), Arc::new(provider));
    }

    pub fn provider(&self, vendor: ProviderId) -> Option<Arc<dyn Provide>> {
        self.providers.get(vendor.vendor()).cloned()
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub fn connect(
        &self,
        reference: &str,
    ) -> Result<(Arc<ModelSpec>, ErasedHandler), ConnectError> {
        let spec = self.catalog.resolve(reference)?.shared();
        let handler = match self.providers.get(spec.provider.vendor()) {
            Some(provider) => provider.handler(&spec, &self.catalog, &self.transport)?,
            None => {
                return Err(ConnectError::Unconfigured {
                    vendor: spec.provider.vendor().into(),
                });
            }
        };
        Ok((spec, handler))
    }
}
