mod bridge;
pub mod catalog;
mod config;
pub mod image_gen;
pub mod models_dev;
pub mod params;

mod support;

pub(crate) mod adapter;
pub(crate) mod chat;
pub(crate) mod client;
pub(crate) mod common;
pub(crate) mod error;
pub(crate) mod media_compat;
pub(crate) mod resolver;
pub(crate) mod webc;

pub(crate) use client::*;
pub(crate) use common::*;
pub(crate) use error::{Error, Result};

/// 安装进程级唯一 `rustls` `ring` 加密后端（幂等），确保 `reqwest` 与 `tokio-tungstenite`
/// 在 Windows / macOS / Linux 下均零 OpenSSL 依赖可靠完成 TLS 握手。
pub fn ensure_tls_provider() {
    static TLS_INIT: std::sync::Once = std::sync::Once::new();
    TLS_INIT.call_once(|| {
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::ring::default_provider().install_default();
        }
    });
}

/// 公开投影只展开由协议标为摘要的文字，原生签名仍仅用于请求重放。
pub fn reasoning_summary(message: &ziagent_core::message::AssistantMessage) -> Option<String> {
    use ziagent_core::message::AssistantContent;
    let api = message.origin.as_ref()?.api.as_str();
    if !matches!(
        api,
        "gemini" | "openai_responses" | "anthropic" | "openai_chat"
    ) {
        return None;
    }
    let text = message
        .content
        .iter()
        .filter_map(|part| match part {
            AssistantContent::Reasoning(value)
                if !value.redacted && !value.text.trim().is_empty() =>
            {
                Some(value.text.as_str())
            }
            _ => None,
        })
        .fold(String::new(), |mut acc, s| {
            if acc.chars().count() < 6000 {
                let rem = 6000 - acc.chars().count();
                if s.len() <= rem {
                    acc.push_str(s);
                } else {
                    match s.char_indices().nth(rem) {
                        Some((end, _)) => acc.push_str(&s[..end]),
                        None => acc.push_str(s),
                    }
                }
                if acc.chars().count() < 6000 {
                    acc.push('\n');
                }
            }
            acc
        });
    (!text.is_empty()).then_some(text)
}

/// 根据当前配置对非本地远端端点执行低开销 TLS/TCP 预热连接，消除首轮建连冷延迟。
pub async fn preconnect_endpoint(config: &ModelConfig) {
    bridge::preconnect_model_config(config).await;
}

/// 清空进程级共享 HTTP 客户端池（映射表），连同池中 `reqwest::Client` 持有的
/// TLS 会话缓存一并释放，供内存修剪路径调用。
///
/// 安全性：本函数只清映射表；已借出的 `Client` clone 由在途请求经 Arc 自然存活，
/// 不中断任何在途请求。其 TLS 会话缓存随最后一个 clone 释放时回收；
/// 此后新请求会重新构建 Client（新建连接池与 TLS 会话缓存）。
pub fn clear_http_client_pool() {
    bridge::clear_http_client_pool();
}

pub use catalog::{DetectProtocolsOutcome, ProbeEndpointOutcome, ProtocolProbeDetail};
pub use config::{
    CacheCapability, ConfigError, DEFAULT_COMPACTION_KEEP_PERCENT, DEFAULT_COMPACTION_SUMMARY_PERCENT,
    DEFAULT_CONTEXT_WINDOW, ModelConfig, ModelEntry,
    PricingConfig, Protocol, ProviderConfig, default_config_path, provider_secrets_path,
    validate_http_url,
};

use ziagent_core::catalog::{Catalog, Connector, ModelSpec as CoreModelSpec, Transport};
use ziagent_core::providers::registry::ProviderId;
use ziagent_core::serve::ErasedHandler;

pub fn connector(
    config: ModelConfig,
    handle: tokio::runtime::Handle,
) -> std::result::Result<(Connector, String), ConfigError> {
    if config.is_unconfigured() {
        return Ok((Connector::new(Catalog::default()), String::new()));
    }
    config.validate()?;
    let provider = ProviderId::declare("configured").expect("静态 Provider ID");
    let mut catalog = Catalog::default();
    let models = config.resolved_models()?;
    for (name, model) in &models {
        catalog.insert(catalog::spec(provider, name, model));
    }
    let reference = format!(
        "configured/{}",
        config
            .model
            .strip_prefix("configured/")
            .unwrap_or(&config.model)
    );
    let mut connector = Connector::new(catalog);
    connector.provide(
        provider,
        move |spec: &CoreModelSpec, _: &Catalog, _: &Transport| {
            let config = models.get(&spec.id).ok_or_else(|| {
                ziagent_core::providers::registry::ConnectError::Provider("模型目录项不存在".into())
            })?;
            bridge::ProviderHandler::new(config.clone(), handle.clone())
                .map(ErasedHandler::new)
                .map_err(|e| {
                    ziagent_core::providers::registry::ConnectError::Provider(e.to_string())
                })
        },
    );
    Ok((connector, reference))
}
