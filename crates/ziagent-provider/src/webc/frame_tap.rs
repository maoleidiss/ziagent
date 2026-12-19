use crate::chat::{ChatFrameSink, FrameCtx, HttpOpenMeta, RawFrameRef, StreamEnd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

#[derive(Debug, Clone)]
pub(crate) struct FrameTap {
    sink: Arc<dyn ChatFrameSink>,
    ctx: FrameCtx,
    next_index: u32,
    start: Instant,
    terminated: Arc<AtomicBool>,
}

impl FrameTap {
    pub(crate) fn new(sink: Arc<dyn ChatFrameSink>, ctx: FrameCtx) -> Self {
        Self {
            sink,
            ctx,
            next_index: 0,
            start: Instant::now(),
            terminated: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(crate) fn on_open(&self, meta: &HttpOpenMeta<'_>) {
        self.sink.on_open(&self.ctx, *meta);
    }

    pub(crate) fn on_frame(&mut self, event: Option<&str>, data: &str) {
        let index = self.next_index;
        self.next_index += 1;

        let frame = RawFrameRef {
            index,
            event,
            data,
            elapsed_us: self.start.elapsed().as_micros() as u64,
        };

        self.sink.on_frame(&self.ctx, frame);
    }

    fn claim_terminal(&self) -> bool {
        self.terminated
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub(crate) fn on_stream_end(&self, end: &StreamEnd) {
        if self.claim_terminal() {
            self.sink.on_end(&self.ctx, end);
        }
    }

    pub(crate) fn on_error(&self, err: &crate::Error) {
        if self.claim_terminal() {
            self.sink.on_error(&self.ctx, err);
        }
    }
}
