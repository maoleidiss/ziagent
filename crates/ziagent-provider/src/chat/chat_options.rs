use crate::Headers;
use crate::chat::CacheControl;
use crate::chat::chat_req_response_format::ChatResponseFormat;
use crate::chat::chat_req_tool_choice::ToolChoice;
use crate::chat::frame_sink::ChatFrameSink;
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::ops::Deref;
use std::sync::Arc;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChatOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f64>,
    #[serde(default)]
    pub stop_sequences: Vec<String>,
    #[serde(skip)]
    pub stream_header_timeout: Option<std::time::Duration>,
    #[serde(skip)]
    pub stream_read_timeout: Option<std::time::Duration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_usage: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_content: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_reasoning_content: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_tool_calls: Option<bool>,
    #[serde(skip)]
    pub raw_frame_sink: Option<Arc<dyn ChatFrameSink>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_format: Option<ChatResponseFormat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<ToolChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel_tool_calls: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verbosity: Option<Verbosity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<ServiceTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_headers: Option<Headers>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<CacheControl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_cache_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_body: Option<Value>,
}

macro_rules! chat_option_setters {
    ($( $fn_name:ident ( $field:ident : $ty:ty ) ),* $(,)?) => {
        $(
            pub fn $fn_name(mut self, value: $ty) -> Self {
                self.$field = Some(value);
                self
            }
        )*
    };
}

impl ChatOptions {
    chat_option_setters!(
        with_temperature(temperature: f64),
        with_max_tokens(max_tokens: u32),
        with_capture_usage(capture_usage: bool),
        with_capture_content(capture_content: bool),
        with_capture_reasoning_content(capture_reasoning_content: bool),
        with_capture_tool_calls(capture_tool_calls: bool),
        with_tool_choice(tool_choice: ToolChoice),
        with_parallel_tool_calls(parallel_tool_calls: bool),
        with_cache_control(cache_control: CacheControl),
        with_extra_body(extra_body: Value),
    );

    pub fn with_raw_frame_sink(mut self, sink: impl ChatFrameSink + 'static) -> Self {
        self.raw_frame_sink = Some(Arc::new(sink));
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ReasoningEffort {
    #[serde(alias = "None")]
    Zero,
    Low,
    Medium,
    High,
    XHigh,
    Max,
    Ultra,
    Budget(u32),
    Minimal,
}

impl ReasoningEffort {
    pub fn as_keyword(&self) -> Option<&'static str> {
        Some(match self {
            Self::Zero => "zero",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
            Self::Ultra => "ultra",
            Self::Minimal => "minimal",
            Self::Budget(_) => return None,
        })
    }

    pub fn from_keyword(name: &str) -> Option<Self> {
        Some(match name {
            "zero" | "none" => Self::Zero,
            "low" => Self::Low,
            "medium" => Self::Medium,
            "high" => Self::High,
            "xhigh" => Self::XHigh,
            "max" => Self::Max,
            "ultra" => Self::Ultra,
            "minimal" => Self::Minimal,
            _ => return None,
        })
    }
}

impl std::fmt::Display for ReasoningEffort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.as_keyword() {
            Some(kw) => f.write_str(kw),
            None => match self {
                Self::Budget(n) => write!(f, "{n}"),
                _ => unreachable!(),
            },
        }
    }
}

impl std::str::FromStr for ReasoningEffort {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::from_keyword(s)
            .or_else(|| s.parse::<u32>().ok().map(Self::Budget))
            .ok_or(Error::ReasoningParsingError {
                actual: s.to_string(),
            })
    }
}

macro_rules! keyword_enum {
    ($name:ident, $err:ident, [ $( $var:ident => $kw:literal ),+ $(,)? ]) => {
        #[derive(Debug, Clone, Serialize, Deserialize)]
        pub enum $name { $( $var ),+ }

        impl $name {
            pub fn as_keyword(&self) -> Option<&'static str> {
                Some(match self { $( Self::$var => $kw ),+ })
            }

            pub fn from_keyword(name: &str) -> Option<Self> {
                match name { $( $kw => Some(Self::$var), )+ _ => None }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_keyword().unwrap_or_default())
            }
        }

        impl std::str::FromStr for $name {
            type Err = Error;
            fn from_str(s: &str) -> Result<Self> {
                Self::from_keyword(s).ok_or(Error::$err { actual: s.to_string() })
            }
        }
    };
}

keyword_enum!(Verbosity, VerbosityParsing, [Low => "low", Medium => "medium", High => "high"]);
keyword_enum!(ServiceTier, ServiceTierParsing, [Flex => "flex", Auto => "auto", Default => "default"]);

#[derive(Default, Clone)]
pub(crate) struct ChatOptionsSet<'a, 'b> {
    chat: Option<&'b ChatOptions>,
    _marker: std::marker::PhantomData<&'a ()>,
}

impl<'a, 'b> ChatOptionsSet<'a, 'b> {
    pub fn with_chat_options(mut self, options: Option<&'b ChatOptions>) -> Self {
        self.chat = options;
        self
    }
}

macro_rules! opt_getters {
    (copy $( $name:ident : $ty:ty ),* $(,)?) => {
        $(
            pub fn $name(&self) -> Option<$ty> {
                self.chat.and_then(|c| c.$name)
            }
        )*
    };
    (ref $( $name:ident : $ty:ty ),* $(,)?) => {
        $(
            pub fn $name(&self) -> Option<&$ty> {
                self.chat.and_then(|c| c.$name.as_ref())
            }
        )*
    };
}

impl ChatOptionsSet<'_, '_> {
    opt_getters!(copy
        temperature: f64,
        max_tokens: u32,
        top_p: f64,
        capture_usage: bool,
        capture_content: bool,
        capture_reasoning_content: bool,
        capture_tool_calls: bool,
        parallel_tool_calls: bool,
        seed: u64,
    );

    opt_getters!(ref
        response_format: ChatResponseFormat,
        tool_choice: ToolChoice,
        reasoning_effort: ReasoningEffort,
        verbosity: Verbosity,
        service_tier: ServiceTier,
        extra_body: Value,
        cache_control: CacheControl,
    );

    pub fn stop_sequences(&self) -> &[String] {
        self.chat.map(|c| c.stop_sequences.deref()).unwrap_or(&[])
    }

    pub fn raw_frame_sink(&self) -> Option<Arc<dyn ChatFrameSink>> {
        self.chat.and_then(|c| c.raw_frame_sink.clone())
    }

    pub fn prompt_cache_key(&self) -> Option<&str> {
        self.chat.and_then(|c| c.prompt_cache_key.as_deref())
    }
}
