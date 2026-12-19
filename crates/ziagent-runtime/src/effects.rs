use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ziagent_core::effect::{Answered, EffectId, EffectKind};
use ziagent_core::error::ErrorReport;
use ziagent_core::serve::{Dispatch, DispatchContext, ErasedHandler, Reply, catch_panics};
use ziagent_core::tool::{PublishedContext, ToolResultContext};

pub(crate) type Ran = (Result<Answered, ErrorReport>, Option<ToolResultContext>);

#[derive(Clone, Debug)]
pub struct RuntimeInstance(pub String);

impl Default for RuntimeInstance {
    fn default() -> Self {
        Self(uuid::Uuid::new_v4().to_string())
    }
}

#[derive(Default)]
pub struct Effects {
    last: AtomicU64,
}

impl Effects {
    pub(crate) fn run<F>(
        &self,
        id: EffectId,
        origin: DispatchContext,
        handler: ErasedHandler,
        kind: EffectKind,
        consume: impl FnOnce(Reply) -> F + Send + 'static,
    ) -> impl Future<Output = Ran> + Send + 'static
    where
        F: Future<Output = Result<Answered, ErrorReport>> + Send + 'static,
    {
        self.run_with_scopes(id, origin, Vec::new(), handler, kind, consume)
    }

    pub(crate) fn run_with_scopes<F>(
        &self,
        id: EffectId,
        origin: DispatchContext,
        extra_scopes: Vec<Arc<dyn std::any::Any + Send + Sync>>,
        handler: ErasedHandler,
        kind: EffectKind,
        consume: impl FnOnce(Reply) -> F + Send + 'static,
    ) -> impl Future<Output = Ran> + Send + 'static
    where
        F: Future<Output = Result<Answered, ErrorReport>> + Send + 'static,
    {
        let published = PublishedContext::new();
        let mut dispatch = Dispatch::new(id, kind.streams())
            .with_scope(Arc::new(origin))
            .with_scope(published.clone());
        for scope in extra_scopes {
            dispatch = dispatch.with_scope(scope);
        }
        let work = catch_panics(async move { consume(handler.handle(kind, dispatch).await).await });
        async move {
            let outcome = work.await;
            let facts = published
                .take()
                .map(ziagent_core::tool::ToolContext::into_result_context);
            (
                outcome,
                facts.filter(|facts| *facts != ToolResultContext::default()),
            )
        }
    }

    pub fn next_id(&self) -> EffectId {
        EffectId::from_raw(self.last.fetch_add(1, Ordering::Relaxed) + 1)
    }
}

#[derive(Clone)]
pub struct Handler(pub ErasedHandler);
