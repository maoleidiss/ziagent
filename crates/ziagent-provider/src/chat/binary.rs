use std::sync::Arc;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Binary {
    pub content_type: String,
    pub source: BinarySource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Binary {
    pub fn new(
        content_type: impl Into<String>,
        source: BinarySource,
        name: Option<String>,
    ) -> Self {
        Self { name, content_type: content_type.into(), source }
    }

    pub fn from_base64(
        content_type: impl Into<String>,
        content: impl Into<Arc<str>>,
        name: Option<String>,
    ) -> Self {
        Self::new(content_type, BinarySource::Base64(content.into()), name)
    }

    pub fn from_url(
        content_type: impl Into<String>,
        url: impl Into<String>,
        name: Option<String>,
    ) -> Self {
        Self::new(content_type, BinarySource::Url(url.into()), name)
    }

    fn has_mime_prefix(&self, prefix: &str) -> bool {
        self.content_type
            .trim()
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    }

    pub fn is_image(&self) -> bool { self.has_mime_prefix("image/") }
    pub fn is_audio(&self) -> bool { self.has_mime_prefix("audio/") }
    pub fn is_video(&self) -> bool { self.has_mime_prefix("video/") }
    pub fn is_pdf(&self) -> bool { self.content_type.trim().eq_ignore_ascii_case("application/pdf") }

    pub fn into_url(self) -> String {
        match self.source {
            BinarySource::Url(url) => url,
            BinarySource::Base64(b64) => format!("data:{};base64,{b64}", self.content_type),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BinarySource {
    Url(String),
    Base64(Arc<str>),
}
