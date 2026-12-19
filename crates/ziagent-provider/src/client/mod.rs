mod headers;

pub use headers::*;

use crate::adapter::{AdapterDispatcher, ServiceType, WebRequestData};
use crate::chat::{ChatOptions, ChatOptionsSet, ChatRequest, ChatStreamResponse};
use crate::resolver::{AuthData, Endpoint};
use crate::webc::WebClient;
use crate::{Error, ModelIden, Result};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct ServiceTarget {
    pub endpoint: Endpoint,
    pub auth: AuthData,
    pub model: ModelIden,
}

#[derive(Debug, Clone)]
pub struct Client {
    inner: Arc<WebClient>,
}

impl Client {
    pub fn from_reqwest(reqwest_client: reqwest::Client) -> Self {
        Self {
            inner: Arc::new(WebClient::from_reqwest_client(reqwest_client)),
        }
    }

    pub(crate) fn web_client(&self) -> &WebClient {
        &self.inner
    }

    pub async fn exec_chat_stream(
        &self,
        target: ServiceTarget,
        chat_req: ChatRequest,
        options: Option<&ChatOptions>,
    ) -> Result<ChatStreamResponse> {
        let options_set = ChatOptionsSet::default().with_chat_options(options);
        let model = target.model.clone();

        let WebRequestData {
            url,
            mut headers,
            payload,
        } = AdapterDispatcher::to_web_request_data(
            target,
            ServiceType::ChatStream,
            chat_req,
            options_set.clone(),
        )?;

        if let Some(extra_headers) = options.and_then(|o| o.extra_headers.as_ref()) {
            headers.merge_with(extra_headers);
        }
        // SSE 流禁用代理 gzip/分块缓冲，确保首个 token 立即逐帧透传而不等待压缩块凑满。
        headers.insert_default("Accept-Encoding", "identity");
        headers.insert_default("Cache-Control", "no-cache");

        // 诊断开关：ZIAGENT_PAYLOAD_DUMP 指向目录时落盘本次请求的 URL、请求头
        // （Authorization 脱敏）与请求体，用于把线上失败请求拿到隔离环境里逐字段复现。
        if let Some(dir) = ziagent_core::telemetry::diagnostic::env_value("ZIAGENT_PAYLOAD_DUMP") {
            let mut hdrs = serde_json::Map::new();
            for (k, v) in headers.iter() {
                let val = if k.to_string().eq_ignore_ascii_case("authorization") {
                    "***".to_string()
                } else {
                    v.to_string()
                };
                hdrs.insert(k.to_string(), serde_json::Value::String(val));
            }
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let doc = serde_json::json!({"url": &url, "headers": hdrs, "payload": &payload});
            let _ = std::fs::create_dir_all(&dir);
            let _ =
                std::fs::write(std::path::Path::new(&dir).join(format!("payload-{stamp}.json")), doc.to_string());
        }

        let reqwest_builder = self
            .web_client()
            .new_req_builder(&url, &headers, &payload)
            .map_err(|webc_error| Error::WebModelCall {
                model_iden: model.clone(),
                webc_error,
            })?;

        // 默认流超时兜底：响应头 120s、块间空闲 300s（推理模型首字慢、块间可能长时间无数据，
        // 两档都留足余量）；调用方显式设置时尊重其值。无超时会让真挂死的流无限卡在“正在思考”。
        let header_timeout = options
            .and_then(|o| o.stream_header_timeout)
            .or(Some(std::time::Duration::from_secs(120)));
        let read_timeout = options
            .and_then(|o| o.stream_read_timeout)
            .or(Some(std::time::Duration::from_secs(300)));
        let reqwest_builder =
            crate::webc::StreamRequest::new(reqwest_builder, header_timeout, read_timeout);
        AdapterDispatcher::to_chat_stream(model, reqwest_builder, options_set)
    }
}
