use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use crate::completion::{
    CacheRetention, CompletionRequest, Cost, Effort, GenerationOptions, Reasoning,
    UnsupportedOption, Usage,
};
use crate::providers::registry::{Format, ProviderId};

#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelSpec {
    pub id: String,
    pub provider: ProviderId,
    pub display_name: String,
    #[serde(default)]
    pub context_window: Option<u32>,
    #[serde(default)]
    pub max_input_tokens: Option<u32>,
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    #[serde(default)]
    pub input: Modalities,
    #[serde(default)]
    pub reasoning: ReasoningSupport,
    #[serde(default)]
    pub caching: CacheSupport,
    #[serde(default)]
    pub tools: bool,
    #[serde(default)]
    pub pricing: Option<Pricing>,
}

#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Modalities {
    pub text: bool,
    pub image: bool,
    pub audio: bool,
    pub video: bool,
    pub pdf: bool,
}

#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningSupport {
    #[default]
    None,
    Unknown {
        default: Option<Effort>,
    },
    Listed {
        levels: Vec<Effort>,
        budget: Option<RangeInclusive<u32>>,
        can_disable: bool,
        default: Option<Effort>,
    },
}

#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheSupport {
    pub retention: Vec<CacheRetention>,
}

/// Per-million-token price *rates* for one model. Computed amounts live in
/// `crate::completion::Cost` (see `Pricing::cost`); the two are complementary,
/// not duplicates — rates are catalog data, amounts are usage-derived.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pricing {
    pub input: f64,
    pub output: f64,
    pub cache_read: Option<f64>,
    pub cache_write: Option<f64>,
}

impl Pricing {
    pub fn new(input: f64, output: f64) -> Self {
        Self {
            input,
            output,
            cache_read: None,
            cache_write: None,
        }
    }

    pub fn with_cache_read(mut self, price: f64) -> Self {
        self.cache_read = Some(price);
        self
    }

    pub fn with_cache_write(mut self, price: f64) -> Self {
        self.cache_write = Some(price);
        self
    }

    pub fn cost(&self, usage: &Usage) -> Option<Cost> {
        let input = usage.input_tokens?;
        let output = usage.output_tokens?;
        let read = usage.cached_input_tokens.unwrap_or(0);
        let written = usage.cache_creation_input_tokens.unwrap_or(0);
        let uncached = input.saturating_sub(read).saturating_sub(written);
        let price = |tokens: u64, per_million: f64| tokens as f64 * per_million / 1_000_000.0;
        let cache = |tokens: u64, rate: Option<f64>| match (tokens, rate) {
            (0, _) => Some(0.0),
            (tokens, rate) => rate.map(|r| price(tokens, r)),
        };
        Some(Cost::priced(
            price(uncached, self.input),
            price(output, self.output),
            cache(read, self.cache_read),
            cache(written, self.cache_write),
        ))
    }
}

impl CacheSupport {
    pub fn new(retention: impl IntoIterator<Item = CacheRetention>) -> Self {
        Self {
            retention: retention.into_iter().collect(),
        }
    }

    pub fn refusal(&self, cache: &CacheRetention) -> Option<String> {
        (!self.retention.is_empty() && !self.retention.contains(cache)).then(|| {
            let word = match cache {
                CacheRetention::None => "none",
                CacheRetention::Short => "short",
                CacheRetention::Long => "long",
            };
            format!("the model does not honour `{word}` cache retention")
        })
    }
}

impl ModelSpec {
    pub fn new(provider: ProviderId, id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            display_name: id.clone(),
            id,
            provider,
            context_window: None,
            max_input_tokens: None,
            max_output_tokens: None,
            input: Modalities {
                text: true,
                ..Modalities::default()
            },
            reasoning: ReasoningSupport::default(),
            caching: CacheSupport::default(),
            tools: false,
            pricing: None,
        }
    }

    pub fn format(&self) -> Option<Format> {
        self.provider.format()
    }

    pub fn reference(&self) -> String {
        format!("{}/{}", self.provider.vendor(), self.id)
    }

    pub fn default_options(&self, reasoning: Option<Reasoning>) -> GenerationOptions {
        let options = GenerationOptions {
            reasoning,
            ..GenerationOptions::default()
        };
        if self.caching.retention.contains(&CacheRetention::Short) {
            options.cache(CacheRetention::Short)
        } else {
            options
        }
    }

    pub fn with_display_name(mut self, name: impl Into<String>) -> Self {
        self.display_name = name.into();
        self
    }

    pub fn with_context_window(mut self, tokens: u32) -> Self {
        self.context_window = Some(tokens);
        self
    }

    pub fn with_max_output_tokens(mut self, tokens: u32) -> Self {
        self.max_output_tokens = Some(tokens);
        self
    }

    pub fn with_tools(mut self, tools: bool) -> Self {
        self.tools = tools;
        self
    }

    pub fn input_limit(&self) -> Option<u32> {
        match (self.max_input_tokens, self.context_window) {
            (Some(input), Some(window)) => Some(input.min(window)),
            (input, window) => input.or(window),
        }
    }

    pub fn output_limit(&self) -> Option<u32> {
        let window = self.context_window.unwrap_or(u32::MAX);
        self.max_output_tokens.map(|output| output.min(window))
    }

    pub fn validate(&self, options: &GenerationOptions) -> Result<(), UnsupportedOption> {
        if let Some(reason) = options
            .cache
            .as_ref()
            .and_then(|cache| self.caching.refusal(cache))
        {
            return Err(UnsupportedOption::new(
                "cache",
                self.provider.vendor(),
                &self.id,
                reason,
            ));
        }
        if let Some(key) = options.cache_key.as_deref()
            && key.trim().is_empty()
        {
            return Err(UnsupportedOption::new(
                "cache_key",
                self.provider.vendor(),
                &self.id,
                "cache_key must not be blank",
            ));
        }
        Ok(())
    }

    pub fn fit(&self, request: &mut CompletionRequest) -> Vec<UnsupportedOption> {
        if let Some(reason) = request
            .options
            .cache
            .as_ref()
            .and_then(|cache| self.caching.refusal(cache))
        {
            request.options.cache = None;
            return vec![UnsupportedOption::new(
                "cache",
                self.provider.vendor(),
                &self.id,
                reason,
            )];
        }
        Vec::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReasoningChoice {
    pub name: &'static str,
    pub reasoning: Option<Reasoning>,
}

impl ReasoningChoice {
    pub fn label(&self) -> String {
        match self.reasoning {
            Some(Reasoning::Budget { tokens }) => format!("{} ({tokens} tokens)", self.name),
            _ => self.name.to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the reasoning settings are {}{}, not `{name}`", choices.join(", "), tokens(budget))]
pub struct UnknownReasoning {
    pub name: String,
    pub choices: Vec<&'static str>,
    pub budget: Option<RangeInclusive<u32>>,
}

fn tokens(budget: &Option<RangeInclusive<u32>>) -> String {
    budget.as_ref().map_or_else(String::new, |range| {
        format!(", or {} to {} tokens", range.start(), range.end())
    })
}

impl ReasoningSupport {
    pub fn choices(&self) -> Vec<ReasoningChoice> {
        let mut choices = vec![ReasoningChoice {
            name: "default",
            reasoning: None,
        }];
        let Self::Listed {
            levels,
            can_disable,
            ..
        } = self
        else {
            return choices;
        };
        if *can_disable {
            choices.push(ReasoningChoice {
                name: "off",
                reasoning: Some(Reasoning::Off),
            });
        }
        choices.extend(levels.iter().map(|level| ReasoningChoice {
            name: level.as_str(),
            reasoning: Some(Reasoning::Effort(*level)),
        }));
        choices
    }

    pub fn named(&self, name: &str) -> Result<ReasoningChoice, UnknownReasoning> {
        let choices = self.choices();
        choices
            .iter()
            .find(|choice| choice.name == name)
            .copied()
            .ok_or_else(|| self.unknown(name, &choices))
    }

    pub fn parse(&self, text: &str) -> Result<Option<Reasoning>, UnknownReasoning> {
        let text = text.trim();
        let choices = self.choices();
        if let Some(choice) = choices.iter().find(|choice| choice.name == text) {
            return Ok(choice.reasoning);
        }
        read_reasoning(text).ok_or_else(|| self.unknown(text, &choices))
    }

    pub fn reads(text: &str) -> bool {
        read_reasoning(text.trim()).is_some()
    }

    fn unknown(&self, text: &str, choices: &[ReasoningChoice]) -> UnknownReasoning {
        UnknownReasoning {
            name: text.to_owned(),
            choices: choices.iter().map(|choice| choice.name).collect(),
            budget: self.budget().cloned(),
        }
    }

    pub fn supported(&self) -> bool {
        !matches!(self, Self::None)
    }

    pub fn levels(&self) -> Option<&[Effort]> {
        match self {
            Self::None => Some(&[]),
            Self::Unknown { .. } => None,
            Self::Listed { levels, .. } => Some(levels),
        }
    }

    pub fn budget(&self) -> Option<&RangeInclusive<u32>> {
        match self {
            Self::Listed { budget, .. } => budget.as_ref(),
            _ => None,
        }
    }

    pub fn can_disable(&self) -> Option<bool> {
        match self {
            Self::None => Some(false),
            Self::Unknown { .. } => None,
            Self::Listed { can_disable, .. } => Some(*can_disable),
        }
    }

    pub fn default_effort(&self) -> Option<Effort> {
        match self {
            Self::None => None,
            Self::Unknown { default } | Self::Listed { default, .. } => *default,
        }
    }
}

fn read_reasoning(text: &str) -> Option<Option<Reasoning>> {
    let lower = text.trim().to_ascii_lowercase();
    let reasoning = match lower.as_str() {
        "default" | "inherit" | "unset" => return Some(None),
        "off" | "none" | "zero" => Reasoning::Off,
        "super-high" | "super_high" | "very-high" => Reasoning::Effort(Effort::XHigh),
        _ => match lower.strip_suffix(" tokens") {
            Some(tokens) => Reasoning::Budget {
                tokens: tokens.trim().parse().ok().filter(|&n: &u32| n > 0)?,
            },
            None => match lower.strip_prefix("budget:") {
                Some(tokens) => Reasoning::Budget {
                    tokens: tokens.trim().parse().ok().filter(|&n: &u32| n > 0)?,
                },
                None => Reasoning::Effort(Effort::named(&lower)?),
            },
        },
    };
    Some(Some(reasoning))
}
