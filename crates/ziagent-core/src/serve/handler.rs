use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::{
    effect::{Answered, EffectId, EffectKind, HandlerDescriptor, HandlerKey},
    error::{ErrorKind, ErrorReport},
    streaming::{Relayed, StreamEvents},
    tool::Touches,
};

pub type HandlerFuture<'a> = Pin<Box<dyn Future<Output = Reply> + Send + 'a>>;

pub trait Serve: Send + Sync {
    type Family: crate::effect::Served;

    fn descriptor(&self) -> HandlerDescriptor;

    fn key(&self) -> HandlerKey {
        self.descriptor().key
    }

    fn serve(
        &self,
        kind: EffectKind,
        dispatch: Dispatch,
    ) -> impl Future<Output = Reply> + Send + use<'_, Self>;

    fn footprint(&self, kind: &EffectKind) -> Option<Touches> {
        let _ = kind;
        None
    }

    fn connectivity_target(&self) -> Option<String> {
        None
    }
}

pub(crate) trait Handler: Send + Sync {
    fn descriptor(&self) -> HandlerDescriptor;
    fn handle(&self, kind: EffectKind, dispatch: Dispatch) -> HandlerFuture<'_>;
    fn footprint(&self, kind: &EffectKind) -> Option<Touches>;
    fn connectivity_target(&self) -> Option<String>;
}

#[diagnostic::do_not_recommend]
impl<T: Serve> Handler for T {
    fn descriptor(&self) -> HandlerDescriptor {
        Serve::descriptor(self)
    }

    fn handle(&self, kind: EffectKind, dispatch: Dispatch) -> HandlerFuture<'_> {
        Box::pin(self.serve(kind, dispatch))
    }

    fn footprint(&self, kind: &EffectKind) -> Option<Touches> {
        Serve::footprint(self, kind)
    }

    fn connectivity_target(&self) -> Option<String> {
        Serve::connectivity_target(self)
    }
}

impl<H: Serve + ?Sized> Serve for Arc<H> {
    type Family = H::Family;

    fn descriptor(&self) -> HandlerDescriptor {
        (**self).descriptor()
    }

    async fn serve(&self, kind: EffectKind, dispatch: Dispatch) -> Reply {
        (**self).serve(kind, dispatch).await
    }

    fn footprint(&self, kind: &EffectKind) -> Option<Touches> {
        (**self).footprint(kind)
    }

    fn connectivity_target(&self) -> Option<String> {
        (**self).connectivity_target()
    }
}

#[derive(Clone)]
pub struct ErasedHandler {
    inner: Arc<dyn Handler>,
    key: HandlerKey,
}

impl ErasedHandler {
    pub fn new(handler: impl Serve + 'static) -> Self {
        Self {
            key: handler.key(),
            inner: Arc::new(handler),
        }
    }

    pub fn descriptor(&self) -> HandlerDescriptor {
        self.inner.descriptor()
    }

    pub fn key(&self) -> &HandlerKey {
        &self.key
    }

    pub fn handle(&self, kind: EffectKind, dispatch: Dispatch) -> HandlerFuture<'_> {
        self.inner.handle(kind, dispatch)
    }

    pub fn footprint(&self, kind: &EffectKind) -> Option<Touches> {
        self.inner.footprint(kind)
    }
}

impl std::fmt::Debug for ErasedHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ErasedHandler")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

impl Serve for ErasedHandler {
    type Family = crate::effect::family::Dynamic;

    fn descriptor(&self) -> HandlerDescriptor {
        self.inner.descriptor()
    }

    async fn serve(&self, kind: EffectKind, dispatch: Dispatch) -> Reply {
        self.handle(kind, dispatch).await
    }

    fn footprint(&self, kind: &EffectKind) -> Option<Touches> {
        self.inner.footprint(kind)
    }

    fn connectivity_target(&self) -> Option<String> {
        self.inner.connectivity_target()
    }
}

pub fn stream_truncated() -> ErrorReport {
    ErrorReport::from(&crate::error::ProviderError::Truncated)
}

pub enum Reply {
    Outcome(Result<Answered, ErrorReport>),
    Stream(StreamEvents),
}

impl Reply {
    pub fn into_stream(self) -> StreamEvents {
        match self {
            Self::Stream(stream) => stream,
            Self::Outcome(outcome) => Box::pin(futures::stream::iter(match outcome {
                Ok(Answered::Completion(response)) => {
                    let items = crate::operation::events_of(&response);
                    std::iter::once(Ok(Relayed::Origin(response.origin.clone())))
                        .chain(items.into_iter().map(|item| Ok(Relayed::Item(item))))
                        .chain(std::iter::once(Ok(Relayed::Done(response))))
                        .collect()
                }
                Ok(other) => vec![Err(ErrorReport::new(
                    ErrorKind::Internal,
                    format!(
                        "a streaming dispatch was answered with a {} outcome",
                        other.family()
                    ),
                ))],
                Err(report) => vec![Err(report)],
            })),
        }
    }
}

pub struct Dispatch {
    id: EffectId,
    streaming: bool,
    scopes: Vec<Arc<dyn std::any::Any + Send + Sync>>,
}

impl Dispatch {
    pub fn new(id: EffectId, streaming: bool) -> Self {
        Self {
            id,
            streaming,
            scopes: Vec::new(),
        }
    }

    pub const fn id(&self) -> EffectId {
        self.id
    }

    pub const fn is_stream(&self) -> bool {
        self.streaming
    }

    pub fn with_scope(mut self, scope: Arc<dyn std::any::Any + Send + Sync>) -> Self {
        self.scopes.push(scope);
        self
    }

    pub fn scope<T: std::any::Any + Send + Sync>(&self) -> Option<Arc<T>> {
        self.scopes
            .iter()
            .find_map(|scope| Arc::downcast::<T>(scope.clone()).ok())
    }

    pub fn scopes(&self) -> Vec<Arc<dyn std::any::Any + Send + Sync>> {
        self.scopes.clone()
    }
}
