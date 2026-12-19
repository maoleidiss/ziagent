#![forbid(unsafe_code)]

pub mod adapters;
mod handler;
mod recorder;

pub use handler::{Dispatch, ErasedHandler, HandlerFuture, Reply, Serve, stream_truncated};
pub use recorder::{DispatchContext, catch_panics};
