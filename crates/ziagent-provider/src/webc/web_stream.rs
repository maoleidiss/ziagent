use crate::error::{BoxError, Error as ProviderError};
use crate::webc::{StreamRequest as RequestBuilder, StreamResponse as Response};
use bytes::{Buf, Bytes};
use futures::{Future, Stream};
use std::pin::Pin;
use std::task::{Context, Poll, ready};

#[derive(Default)]
#[allow(clippy::type_complexity)]
pub struct WebStream {
    reqwest_builder: Option<RequestBuilder>,
    response_future: Option<Pin<Box<dyn Future<Output = Result<Response, BoxError>> + Send>>>,
    bytes_stream: Option<Pin<Box<dyn Stream<Item = Result<Bytes, BoxError>> + Send>>>,
    chunk: Bytes,
    frame: Vec<u8>,
    skip_lf: bool,
}

impl WebStream {
    pub fn new_with_sse(reqwest_builder: RequestBuilder) -> Self {
        Self {
            reqwest_builder: Some(reqwest_builder),
            ..Self::default()
        }
    }

    pub(crate) fn poll_open(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<(u16, String, u64, Option<String>), BoxError>>> {
        if self.bytes_stream.is_some() {
            return Poll::Ready(None);
        }
        loop {
            if let Some(ref mut fut) = self.response_future {
                return match Pin::new(fut).poll(cx) {
                    Poll::Ready(Ok(response)) => {
                        let Some(meta) = self.accept_or_queue_http_error(response) else {
                            continue;
                        };
                        Poll::Ready(Some(Ok(meta)))
                    }
                    Poll::Ready(Err(e)) => {
                        self.response_future = None;
                        Poll::Ready(Some(Err(e)))
                    }
                    Poll::Pending => Poll::Pending,
                };
            }
            if let Some(reqwest_builder) = self.reqwest_builder.take() {
                self.response_future = Some(Box::pin(async move { reqwest_builder.send().await }));
                continue;
            }
            return Poll::Ready(None);
        }
    }

    fn accept_or_queue_http_error(
        &mut self,
        response: Response,
    ) -> Option<(u16, String, u64, Option<String>)> {
        let status = response.status();
        self.response_future = None;
        if !status.is_success() {
            let error_future = async move {
                let headers = response.headers().clone();
                let body = response
                    .text()
                    .await
                    .unwrap_or_else(|e| format!("Failed to read error body: {e}"));
                Err::<Response, BoxError>(Box::new(ProviderError::HttpError {
                    status,
                    canonical_reason: status.canonical_reason().unwrap_or("Unknown").to_string(),
                    body,
                    headers: Box::new(headers),
                }))
            };
            self.response_future = Some(Box::pin(error_future));
            return None;
        }
        let meta = (
            status.as_u16(),
            response.version().to_owned(),
            response.ttfb_us(),
            response.content_encoding().map(str::to_owned),
        );
        self.bytes_stream = Some(response.bytes_stream());
        Some(meta)
    }

    // CR 本身已是换行，立即处理；若下一个字节是 LF（即使在下一块），只吞一次。
    // 换行是 ASCII，按字节扫描不必拼接 UTF-8 残片，完整帧交付时才校验一次。
    fn frame_ready(&mut self) -> bool {
        while !self.chunk.is_empty() {
            if std::mem::take(&mut self.skip_lf) && self.chunk[0] == b'\n' {
                self.chunk.advance(1);
                continue;
            }
            let Some(end) = self.chunk.iter().position(|&b| matches!(b, b'\r' | b'\n')) else {
                self.frame.extend_from_slice(&self.chunk);
                self.chunk.clear();
                break;
            };
            if end != 0 {
                self.frame.reserve(end + 1);
                self.frame.extend_from_slice(&self.chunk[..end]);
            }
            self.skip_lf = self.chunk[end] == b'\r';
            self.chunk.advance(end + 1);
            if self.frame.last() == Some(&b'\n') {
                self.frame.pop();
                return true;
            }
            if !self.frame.is_empty() {
                self.frame.push(b'\n');
            }
        }
        false
    }
}

impl Stream for WebStream {
    type Item = Result<String, BoxError>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.bytes_stream.is_none() {
            ready!(this.poll_open(cx)).transpose()?;
        }
        while !this.frame_ready() {
            let Some(stream) = this.bytes_stream.as_mut() else {
                return Poll::Ready(None);
            };
            match ready!(stream.as_mut().poll_next(cx)) {
                Some(Ok(bytes)) => this.chunk = bytes,
                Some(Err(err)) => {
                    this.bytes_stream = None;
                    return Poll::Ready(Some(Err(err)));
                }
                None => {
                    this.bytes_stream = None;
                    if this.frame.is_empty() {
                        return Poll::Ready(None);
                    }
                    break; // 兼容未以空行结尾的最后一帧。
                }
            }
        }
        let decoded = String::from_utf8(std::mem::take(&mut this.frame)).map_err(|err| {
            this.bytes_stream = None;
            this.chunk.clear();
            Box::new(err) as BoxError
        });
        Poll::Ready(Some(decoded))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{StreamExt, TryStreamExt, stream};

    fn chunks(parts: &[&[u8]]) -> WebStream {
        let parts: Vec<_> = parts
            .iter()
            .map(|p| Ok(Bytes::copy_from_slice(p)))
            .collect();
        WebStream {
            bytes_stream: Some(Box::pin(stream::iter(parts))),
            ..WebStream::default()
        }
    }

    #[tokio::test]
    async fn sse_frames_are_independent_of_chunk_boundaries() {
        let wire = "data: 你好🦀\r\n\r\nevent: tick\rdata: 2\r\rdata: 3\n\ndata: tail".as_bytes();
        let expected = [
            "data: 你好🦀",
            "event: tick\ndata: 2",
            "data: 3",
            "data: tail",
        ];
        for i in 0..=wire.len() {
            let frames = chunks(&[&wire[..i], &wire[i..]])
                .try_collect::<Vec<_>>()
                .await
                .unwrap();
            assert_eq!(frames, expected, "split at byte {i}");
        }
        let bytes = wire.chunks(1).collect::<Vec<_>>();
        assert_eq!(
            chunks(&bytes).try_collect::<Vec<_>>().await.unwrap(),
            expected
        );
    }

    #[tokio::test]
    async fn sse_reads_one_frame_at_a_time_and_stops_on_invalid_utf8() {
        let mut frames = chunks(&[b"data: ok\n\ndata: \xff\n\ndata: unreachable\n\n"]);
        assert_eq!(frames.next().await.unwrap().unwrap(), "data: ok");
        assert_eq!(
            frames.chunk.as_ref(),
            b"data: \xff\n\ndata: unreachable\n\n"
        );
        assert!(frames.next().await.unwrap().is_err());
        assert!(frames.next().await.is_none());
    }

    #[tokio::test]
    async fn sse_truncated_utf8_is_an_error_not_a_partial_frame() {
        let mut frames = chunks(&[b"data: ok\n\n", b"data: \xf0\x9f"]);
        assert_eq!(frames.next().await.unwrap().unwrap(), "data: ok");
        assert!(frames.next().await.unwrap().is_err());
        assert!(frames.next().await.is_none());
    }
}
