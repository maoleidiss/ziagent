use crate::webc::{StreamRequest as RequestBuilder, StreamResponse as Response};
use bytes::Bytes;
use futures::{Future, Stream};
use std::collections::VecDeque;
use std::pin::Pin;
use std::task::{Context, Poll};

use crate::error::{BoxError, Error as ProviderError};
use crate::webc::FrameTap;

#[allow(clippy::type_complexity)]
pub struct WebStream {
    reqwest_builder: Option<RequestBuilder>,
    response_future: Option<Pin<Box<dyn Future<Output = Result<Response, BoxError>> + Send>>>,
    bytes_stream: Option<Pin<Box<dyn Stream<Item = Result<Bytes, BoxError>> + Send>>>,
    partial_message: Option<String>,
    remaining_messages: Option<VecDeque<String>>,
    utf8_carry: Vec<u8>,
    frame_tap: Option<FrameTap>,
}

impl WebStream {
    fn emit(&mut self, message: String) -> Poll<Option<Result<String, BoxError>>> {
        if let Some(frame_tap) = self.frame_tap.as_mut() {
            frame_tap.on_frame(None, &message);
        }
        Poll::Ready(Some(Ok(message)))
    }

    pub fn new_with_sse(reqwest_builder: RequestBuilder) -> Self {
        Self {
            reqwest_builder: Some(reqwest_builder),
            response_future: None,
            bytes_stream: None,
            partial_message: None,
            remaining_messages: None,
            utf8_carry: Vec::new(),
            frame_tap: None,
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
        self.bytes_stream = Some(Box::pin(response.bytes_stream()));
        Some(meta)
    }
}

impl Stream for WebStream {
    type Item = Result<String, BoxError>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();

        let remaining_message = this
            .remaining_messages
            .as_mut()
            .and_then(|msgs| msgs.pop_front());
        if let Some(msg) = remaining_message {
            return this.emit(msg);
        }

        loop {
            if let Some(ref mut fut) = this.response_future {
                match Pin::new(fut).poll(cx) {
                    Poll::Ready(Ok(response)) => {
                        if this.accept_or_queue_http_error(response).is_none() {
                            continue;
                        }
                    }
                    Poll::Ready(Err(e)) => {
                        this.response_future = None;
                        return Poll::Ready(Some(Err(e)));
                    }
                    Poll::Pending => return Poll::Pending,
                }
            }

            if let Some(ref mut stream) = this.bytes_stream {
                match stream.as_mut().poll_next(cx) {
                    Poll::Ready(Some(Ok(bytes))) => {
                        let mut raw = std::mem::take(&mut this.utf8_carry);
                        raw.extend_from_slice(&bytes);

                        let valid_up_to = match std::str::from_utf8(&raw) {
                            Ok(_) => raw.len(),
                            Err(e) => {
                                if e.error_len().is_some() {
                                    this.bytes_stream = None;
                                    let error =
                                        match decode_with_partial(this.partial_message.take(), raw)
                                        {
                                            Err(error) => Box::new(error) as BoxError,
                                            Ok(_) => Box::new(e) as BoxError,
                                        };
                                    return Poll::Ready(Some(Err(error)));
                                }
                                e.valid_up_to()
                            }
                        };

                        let (valid, carry) = raw.split_at(valid_up_to);
                        this.utf8_carry = carry.to_vec();

                        let buff_string = std::str::from_utf8(valid)
                            .map_err(|e| Box::new(e) as BoxError)?
                            .to_owned();

                        let buff_response =
                            process_buff_string_sse(buff_string, &mut this.partial_message);

                        let BuffResponse {
                            mut first_message,
                            next_messages,
                            candidate_message,
                        } = buff_response?;

                        if let Some(next_messages) = next_messages {
                            this.remaining_messages
                                .get_or_insert(VecDeque::new())
                                .extend(next_messages);
                        }

                        if let Some(candidate_message) = candidate_message {
                            if this.partial_message.is_some() {
                                tracing::warn!("ZiAgent SSE 存在未结束的片段");
                            }
                            this.partial_message = Some(candidate_message);
                        }

                        if let Some(first_message) = first_message.take() {
                            return this.emit(first_message);
                        } else {
                            continue;
                        }
                    }
                    Poll::Ready(Some(Err(e))) => return Poll::Ready(Some(Err(e))),
                    Poll::Ready(None) => {
                        this.bytes_stream = None;
                        let carry = std::mem::take(&mut this.utf8_carry);
                        let partial = if carry.is_empty() {
                            this.partial_message.take()
                        } else {
                            match decode_with_partial(this.partial_message.take(), carry) {
                                Ok(partial) => Some(partial),
                                Err(error) => return Poll::Ready(Some(Err(Box::new(error)))),
                            }
                        };
                        if let Some(partial) = partial
                            && !partial.is_empty()
                        {
                            return this.emit(partial);
                        }
                    }
                    Poll::Pending => return Poll::Pending,
                }
            }

            if let Some(reqwest_builder) = this.reqwest_builder.take() {
                let fut = async move { reqwest_builder.send().await };
                this.response_future = Some(Box::pin(fut));
                continue;
            }

            return Poll::Ready(None);
        }
    }
}

struct BuffResponse {
    first_message: Option<String>,
    next_messages: Option<Vec<String>>,
    candidate_message: Option<String>,
}

/// 线性 O(N) SSE 帧规范化与切分（避免跨大包重复全缓冲 `.replace()` 与 `format!` 导致的 O(N²) 退化）。
fn process_buff_string_sse(
    buff_string: String,
    partial_message: &mut Option<String>,
) -> Result<BuffResponse, crate::webc::Error> {
    let mut buf = partial_message.take().unwrap_or_default();
    let old_len = buf.len();
    let mut slice = buff_string.as_str();

    // 处理上次以裸 `\r` 结尾且本次紧接 `\n` 的跨分片 CRLF 边界
    if buf.ends_with('\r') {
        buf.pop();
        buf.push('\n');
        if let Some(rest) = slice.strip_prefix('\n') {
            slice = rest;
        }
    }

    if !slice.contains('\r') {
        buf.push_str(slice);
    } else {
        buf.reserve(slice.len());
        let bytes = slice.as_bytes();
        let mut i = 0;
        let mut copy_from = 0;
        while i < bytes.len() {
            if bytes[i] == b'\r' {
                if copy_from < i {
                    buf.push_str(&slice[copy_from..i]);
                }
                if i + 1 < bytes.len() {
                    buf.push('\n');
                    i += if bytes[i + 1] == b'\n' { 2 } else { 1 };
                    copy_from = i;
                } else {
                    // 保留块尾裸 `\r` 待下一分片判定是否为 CRLF
                    buf.push('\r');
                    copy_from = bytes.len();
                    break;
                }
            } else {
                i += 1;
            }
        }
        if copy_from < bytes.len() {
            buf.push_str(&slice[copy_from..]);
        }
    }

    let mut messages: Vec<String> = Vec::new();
    let mut seg_start = 0usize;
    // `\n` 是 ASCII 单字节字符，回退 1 字节仍保证处于合法 UTF-8 边界
    let mut search_from = if old_len > 0 && buf.as_bytes().get(old_len - 1) == Some(&b'\n') {
        old_len - 1
    } else {
        old_len.min(buf.len())
    };
    while let Some(rel) = buf[search_from..].find("\n\n") {
        let sep = search_from + rel;
        if sep > seg_start {
            messages.push(buf[seg_start..sep].to_owned());
        }
        seg_start = sep + 2;
        search_from = seg_start;
    }

    let candidate_message = if seg_start == 0 {
        Some(buf)
    } else if seg_start < buf.len() {
        Some(buf[seg_start..].to_owned())
    } else {
        Some(String::new())
    };

    let mut first_message = None;
    let mut next_messages = None;
    if !messages.is_empty() {
        let mut iter = messages.into_iter();
        first_message = iter.next();
        let rest: Vec<String> = iter.collect();
        if !rest.is_empty() {
            next_messages = Some(rest);
        }
    }

    Ok(BuffResponse {
        first_message,
        next_messages,
        candidate_message,
    })
}

fn decode_with_partial(
    partial_message: Option<String>,
    raw: Vec<u8>,
) -> Result<String, std::string::FromUtf8Error> {
    let mut bytes = partial_message.map(String::into_bytes).unwrap_or_default();
    bytes.extend_from_slice(&raw);
    String::from_utf8(bytes)
}
