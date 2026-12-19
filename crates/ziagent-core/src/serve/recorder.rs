use std::future::Future;

use crate::{
    effect::EffectId,
    error::{ErrorKind, ErrorReport},
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DispatchContext {
    pub execution: Option<crate::effect::ExecutionRef>,
    pub parent: Option<EffectId>,
    pub scope: Option<std::sync::Arc<str>>,
    pub purpose: Option<std::borrow::Cow<'static, str>>,
}

pub fn catch_panics<T>(
    work: impl Future<Output = Result<T, ErrorReport>>,
) -> impl Future<Output = Result<T, ErrorReport>> {
    use futures::FutureExt;
    async move {
        std::panic::AssertUnwindSafe(work)
            .catch_unwind()
            .await
            .unwrap_or_else(|panic| {
                let message = panic
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("no message");
                Err(ErrorReport::new(
                    ErrorKind::Internal,
                    format!("panicked: {message}"),
                ))
            })
    }
}
