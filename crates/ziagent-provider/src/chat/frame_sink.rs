use crate::ModelIden;
use crate::chat::StreamEnd;

#[derive(Debug, Clone, Copy)]
pub struct RawFrameRef<'a> {
    pub index: u32,
    #[allow(dead_code)]
    pub event: Option<&'a str>,
    #[allow(dead_code)]
    pub data: &'a str,
    pub elapsed_us: u64,
}

#[derive(Debug, Clone)]
pub struct FrameCtx {
    _model_iden: ModelIden,
}

impl FrameCtx {
    pub(crate) fn new(model_iden: ModelIden) -> Self {
        Self { _model_iden: model_iden }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct HttpOpenMeta<'a> {
    pub status: u16,
    pub version: &'a str,
    pub ttfb_us: u64,
    pub content_encoding: Option<&'a str>,
}

pub trait ChatFrameSink: Send + Sync {
    fn on_open(&self, _ctx: &FrameCtx, _meta: HttpOpenMeta<'_>) {}

    fn on_frame(&self, ctx: &FrameCtx, frame: RawFrameRef<'_>);

    fn on_end(&self, _ctx: &FrameCtx, _end: &StreamEnd) {}

    fn on_error(&self, _ctx: &FrameCtx, _err: &crate::Error) {}
}

impl std::fmt::Debug for dyn ChatFrameSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ChatFrameSink")
    }
}
