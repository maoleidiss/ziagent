use crate::error::BoxError;
use crate::webc::StreamRequest as RequestBuilder;
use crate::webc::{FrameTap, WebStream};
use futures::Stream;
use std::pin::Pin;
use std::task::{Context, Poll};

pub struct EventSourceStream {
    inner: WebStream,
    opened: bool,
    frame_tap: Option<FrameTap>,
}

#[derive(Debug)]
pub enum Event {
    Open,
    Message(Message),
}

#[derive(Debug)]
pub struct Message {
    pub event: String,
    pub data: String,
}

impl EventSourceStream {
    pub fn new(reqwest_builder: RequestBuilder) -> Self {
        Self {
            inner: WebStream::new_with_sse(reqwest_builder),
            opened: false,
            frame_tap: None,
        }
    }

    pub fn with_frame_tap(mut self, frame_tap: Option<FrameTap>) -> Self {
        self.frame_tap = frame_tap;
        self
    }

    pub fn frame_tap(&self) -> Option<FrameTap> {
        self.frame_tap.clone()
    }
}

impl Stream for EventSourceStream {
    type Item = Result<Event, BoxError>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();

        if !this.opened {
            match this.inner.poll_open(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(Ok((status, version, ttfb_us, content_encoding)))) => {
                    this.opened = true;
                    if let Some(frame_tap) = this.frame_tap.as_ref() {
                        frame_tap.on_open(&crate::chat::HttpOpenMeta {
                            status,
                            version: &version,
                            ttfb_us,
                            content_encoding: content_encoding.as_deref(),
                        });
                    }
                    return Poll::Ready(Some(Ok(Event::Open)));
                }
                Poll::Ready(Some(Err(e))) => {
                    this.opened = true;
                    return Poll::Ready(Some(Err(e)));
                }
                Poll::Ready(None) => {
                    this.opened = true;
                }
            }
        }

        loop {
            let nx = Pin::new(&mut this.inner).poll_next(cx);

            match nx {
                Poll::Ready(Some(Ok(raw_event))) => {
                    let mut event: Option<String> = None;
                    let mut data = String::new();
                    for line in raw_event.lines() {
                        let line = line.trim();
                        if line.is_empty() || line.starts_with(':') {
                            continue;
                        }

                        if let Some(e) = line.strip_prefix("event:") {
                            event = Some(e.trim().to_string());
                        } else if let Some(d) = line.strip_prefix("data:") {
                            if !data.is_empty() {
                                data.push('\n');
                            }
                            data.push_str(d.trim());
                        }
                    }

                    if let Some(frame_tap) = this.frame_tap.as_mut() {
                        frame_tap.on_frame(event.as_deref(), &data);
                    }

                    if data.is_empty() {
                        continue;
                    }

                    let event = event.unwrap_or_else(|| "message".to_string());

                    return Poll::Ready(Some(Ok(Event::Message(Message { event, data }))));
                }
                Poll::Ready(Some(Err(e))) => {
                    return Poll::Ready(Some(Err(e)));
                }
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}
