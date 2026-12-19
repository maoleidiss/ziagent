#![cfg_attr(docsrs, feature(doc_cfg))]
#![cfg_attr(
    test,
    allow(
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic,
        clippy::unwrap_used,
        clippy::unreachable
    )
)]

extern crate self as ziagent;

pub mod catalog;
pub mod completion;
pub mod conversation;
pub mod effect;
pub mod error;
pub mod execution;

#[doc(hidden)]
pub mod json_utils;

pub mod naming;
pub mod operation;
pub mod paths;
pub(crate) mod provider_response;
pub mod providers;
pub mod serve;
pub mod streaming;

#[cfg(any(test, feature = "test-utils"))]
#[cfg_attr(docsrs, doc(cfg(feature = "test-utils")))]
pub mod test_utils;

pub mod tool;

pub use completion::message;
pub use error::{ErrorKind, ErrorReport, ProviderError};
pub use provider_response::ProviderResponseError;

pub use schemars;
pub use serde;
pub use serde_json;

pub mod telemetry;

#[cfg(test)]
mod conversation_tests;

pub fn millis(at: std::time::SystemTime) -> u64 {
    at.duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or_default()
}

pub fn now_ms() -> u64 {
    millis(std::time::SystemTime::now())
}

pub(crate) fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

const _: fn() = || {
    fn assert_send_sync_static<T: Send + Sync + 'static>() {}
    assert_send_sync_static::<streaming::StreamEvent>();
    assert_send_sync_static::<completion::ModelRef>();
    assert_send_sync_static::<tool::DynamicTool>();
};
