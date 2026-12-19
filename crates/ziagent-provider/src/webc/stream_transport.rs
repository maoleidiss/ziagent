use crate::error::BoxError;
use bytes::Bytes;
use futures::{StreamExt, stream::BoxStream};
use std::{fmt, time::Duration};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamTimeout {
    Headers,
    Read,
}
impl fmt::Display for StreamTimeout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Headers => "model response headers timed out",
            Self::Read => "model response body read timed out",
        })
    }
}
impl std::error::Error for StreamTimeout {}

pub(crate) struct StreamRequest {
    request: reqwest::RequestBuilder,
    header_timeout: Option<Duration>,
    read_timeout: Option<Duration>,
}
impl StreamRequest {
    pub(crate) fn new(
        request: reqwest::RequestBuilder,
        header_timeout: Option<Duration>,
        read_timeout: Option<Duration>,
    ) -> Self {
        Self {
            request,
            header_timeout,
            read_timeout,
        }
    }
    pub(crate) async fn send(self) -> Result<StreamResponse, BoxError> {
        let started = std::time::Instant::now();
        let response = match self.header_timeout {
            Some(timeout) => tokio::time::timeout(timeout, self.request.send())
                .await
                .map_err(|_| Box::new(StreamTimeout::Headers) as BoxError)?,
            None => self.request.send().await,
        }
        .map_err(|error| Box::new(error) as BoxError)?;
        let ttfb_us = started.elapsed().as_micros() as u64;
        let version = format!("{:?}", response.version());
        let content_encoding = response
            .headers()
            .get(reqwest::header::CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        Ok(StreamResponse {
            response,
            read_timeout: self.read_timeout,
            ttfb_us,
            version,
            content_encoding,
        })
    }
}

pub(crate) struct StreamResponse {
    response: reqwest::Response,
    read_timeout: Option<Duration>,
    ttfb_us: u64,
    version: String,
    content_encoding: Option<String>,
}
impl StreamResponse {
    pub(crate) fn headers(&self) -> &reqwest::header::HeaderMap {
        self.response.headers()
    }
    pub(crate) fn status(&self) -> reqwest::StatusCode {
        self.response.status()
    }
    pub(crate) fn ttfb_us(&self) -> u64 {
        self.ttfb_us
    }
    pub(crate) fn version(&self) -> &str {
        &self.version
    }
    pub(crate) fn content_encoding(&self) -> Option<&str> {
        self.content_encoding.as_deref()
    }
    pub(crate) fn bytes_stream(self) -> BoxStream<'static, Result<Bytes, BoxError>> {
        let timeout = self.read_timeout;
        let stream = self.response.bytes_stream().boxed();
        futures::stream::unfold(Some(stream), move |state| async move {
            let mut stream = state?;
            let next = match timeout {
                Some(timeout) => match tokio::time::timeout(timeout, stream.next()).await {
                    Ok(next) => next,
                    Err(_) => return Some((Err(Box::new(StreamTimeout::Read) as BoxError), None)),
                },
                None => stream.next().await,
            };
            match next {
                Some(Ok(bytes)) => Some((Ok(bytes), Some(stream))),
                Some(Err(e)) => Some((Err(Box::new(e) as BoxError), None)),
                None => None,
            }
        })
        .boxed()
    }
    pub(crate) async fn text(self) -> Result<String, BoxError> {
        if self.read_timeout.is_none() {
            return self
                .response
                .text()
                .await
                .map_err(|error| Box::new(error) as BoxError);
        }
        let mut stream = self.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            bytes.extend_from_slice(&chunk?);
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}
