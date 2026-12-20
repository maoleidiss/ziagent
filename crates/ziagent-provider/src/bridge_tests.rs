use super::*;
use crate::params::{ParamResolver, ReasoningCapability};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use ziagent_core::completion::{CachePoint, CacheRetention, Effort, Reasoning, ToolDefinition};
use ziagent_core::message::{AssistantMessage, ToolName, ToolResultContent};

fn wire_payload(kind: AdapterKind, model: &str, chat: ChatRequest, opts: Option<&ChatOptions>) -> Value {
    let endpoint = match kind {
        AdapterKind::Anthropic => "https://api.anthropic.com/v1/",
        AdapterKind::Gemini => "https://generativelanguage.googleapis.com/v1beta/",
        AdapterKind::OpenAI | AdapterKind::OpenAIResp => "http://127.0.0.1:18080/v1/",
    };
    crate::adapter::AdapterDispatcher::to_web_request_data(
        ServiceTarget { endpoint: Endpoint::from_static(endpoint), auth: AuthData::Key("k".into()), model: ModelIden::new(kind, model) },
        crate::adapter::ServiceType::ChatStream,
        chat,
        crate::chat::ChatOptionsSet::default().with_chat_options(opts),
    )
    .unwrap()
    .payload
}

#[test]
fn wire_prefix_unset_effort_and_cross_model_adaptation() {
    let tools: Vec<Arc<ToolDefinition>> = ["read", "edit"]
        .into_iter()
        .map(|n| Arc::new(ToolDefinition::new(ToolName::new(n).unwrap(), "desc", json!({"type":"object","properties":{"path":{"type":"string"}}}))))
        .collect();
    let make_req = |origin: &Origin, turn: usize| {
        let mut req = CompletionRequest::new("t");
        req.tools = tools.clone();
        req.options.cache = Some(CacheRetention::Long);
        req.options.cache_key = Some("sess-kv-1".into());
        let mut hist = vec![Arc::new(Message::system("stable system instructions")), Arc::new(Message::user("turn 1 prompt"))];
        if turn >= 2 {
            hist.push(Arc::new(Message::Assistant(AssistantMessage::new(vec![AssistantContent::text("turn 1 answer")]).with_origin(origin.clone()))));
            hist.push(Arc::new(Message::user("turn 2 prompt")));
        }
        let non_sys = hist.len() - 1;
        req.cache_points = vec![CachePoint::ToolsThrough(2), CachePoint::System, CachePoint::Messages(non_sys)];
        req.chat_history = hist;
        req
    };

    // Unset effort omits reasoning/thinking even when model ID carries -high suffix; 4 protocols preserve static prefix.
    let cap_opts = ChatOptions::default().with_capture_usage(true).with_capture_reasoning_content(true);
    for (kind, proto, model) in [
        (AdapterKind::OpenAI, "openai_chat", "proxy-high"),
        (AdapterKind::OpenAIResp, "openai_responses", "gpt-5.4-high"),
        (AdapterKind::Gemini, "gemini", "gemini-3.8-flash-high"),
    ] {
        let o = Origin::new(proto, "configured", model);
        let p1 = wire_payload(kind, model, to_request(&make_req(&o, 1), &o, true, true).unwrap(), Some(&cap_opts));
        let p2 = wire_payload(kind, model, to_request(&make_req(&o, 2), &o, true, true).unwrap(), Some(&cap_opts));
        match kind {
            AdapterKind::OpenAI => {
                assert!(p1.get("reasoning_effort").is_none());
                assert_eq!((&p1["tools"], &p1["messages"][0]), (&p2["tools"], &p2["messages"][0]));
            }
            AdapterKind::OpenAIResp => {
                assert!(p1.get("reasoning").is_none());
                assert_eq!((&p1["instructions"], &p1["tools"]), (&p2["instructions"], &p2["tools"]));
            }
            AdapterKind::Gemini => {
                assert!(p1.pointer("/generationConfig/thinkingConfig").is_none());
                assert_eq!((&p1["systemInstruction"], &p1["tools"], &p1["contents"][0]), (&p2["systemInstruction"], &p2["tools"], &p2["contents"][0]));
            }
            AdapterKind::Anthropic => unreachable!(),
        }
    }

    let cap = ReasoningCapability { levels: vec![Effort::Low, Effort::High], mode: Some("openai".into()), can_disable: true, ..Default::default() };
    assert_eq!(ParamResolver::resolve([None, Some("unset"), Some("high"), None], &cap).unwrap().value, None);
    assert_eq!(ParamResolver::resolve([Some("ultra"), None, None, None], &cap).unwrap().value, Some(Effort::Ultra.into()));
    assert_eq!(cap.wire(Protocol::OpenaiResponses, Some(Effort::Ultra.into())).unwrap()["reasoning"]["effort"], "high");
    assert_eq!(cap.wire(Protocol::OpenaiResponses, Some(Reasoning::Off)).unwrap()["reasoning"]["effort"], "none");

    // Cross-model private thought-signature stripping
    let old = Origin::new("gemini", "configured", "first");
    let choice = from_content(MessageContent::from_parts(vec![ContentPart::ToolCall(sdk::ToolCall {
        call_id: "id-1".into(),
        fn_name: "read".into(),
        fn_arguments: json!({"path": "x"}),
        thought_signatures: Some(vec!["private-signature".into()]),
    })])).unwrap();
    let call = choice.iter().find_map(AssistantContent::as_tool_call).unwrap().clone();
    let mut req = CompletionRequest::new("next");
    req.chat_history = vec![
        Arc::new(Message::user("start")),
        Arc::new(Message::Assistant(AssistantMessage::default().with_content(choice).with_origin(old.clone()))),
        Arc::new(Message::User { content: vec![UserContent::ToolResult(call.result(vec![ToolResultContent::text("ok")]))] }),
    ];
    assert!(serde_json::to_string(&to_request(&req, &old, true, true).unwrap()).unwrap().contains("private-signature"));
    let adapted = serde_json::to_string(&to_request(&req, &Origin::new("openai_responses", "configured", "second"), true, true).unwrap()).unwrap();
    assert!(!adapted.contains("private-signature") && adapted.contains("id-1"));
}

#[test]
fn ultra_max_clamp_to_highest_declared_effort() {
    fn cfg(base_url: &str, model: &str, protocol: &str, levels: &[&str]) -> ModelConfig {
        serde_json::from_value(json!({
            "base_url": base_url,
            "model": model,
            "protocol": protocol,
            "reasoning": { "levels": levels },
        }))
        .unwrap()
    }
    fn eff(level: Effort) -> Option<Reasoning> {
        Some(Reasoning::Effort(level))
    }
    use super::effective_wire_reasoning as clamp;
    // 已声明最高档收敛（与端点是否官方无关），只降不升。
    assert_eq!(clamp(&cfg("https://gw.example.com/v1", "muse-ember-1.1-free", "openai_responses", &["low", "high", "max"]), eff(Effort::Ultra)), eff(Effort::Max));
    assert_eq!(clamp(&cfg("https://gw.example.com/v1", "m", "openai_chat", &["low", "high"]), eff(Effort::Ultra)), eff(Effort::High));
    assert_eq!(clamp(&cfg("https://gw.example.com/v1", "m", "openai_chat", &["low", "high"]), eff(Effort::Max)), eff(Effort::High));
    assert_eq!(clamp(&cfg("https://gw.example.com/v1", "m", "anthropic", &["max", "ultra"]), eff(Effort::Max)), eff(Effort::Max));
    assert_eq!(clamp(&cfg("https://gw.example.com/v1", "m", "anthropic", &["max", "ultra"]), eff(Effort::Ultra)), eff(Effort::Ultra));
    // 未声明 + 非官方：ultra/max 投影到协议安全最高档，绝不直传 ultra。
    assert_eq!(clamp(&cfg("https://gw.example.com/v1", "m", "openai_responses", &[]), eff(Effort::Ultra)), eff(Effort::Max));
    assert_eq!(clamp(&cfg("https://gw.example.com/v1", "m", "openai_responses", &[]), eff(Effort::Max)), eff(Effort::Max));
    assert_eq!(clamp(&cfg("https://gw.example.com/v1", "m", "gemini", &[]), eff(Effort::Ultra)), eff(Effort::High));
    // 未声明 + 官方 OpenAI：沿用既有启发式（gpt-5 系 XHigh，其余 High）。
    assert_eq!(clamp(&cfg("https://api.openai.com/v1", "gpt-5.4", "openai_responses", &[]), eff(Effort::Ultra)), eff(Effort::XHigh));
    assert_eq!(clamp(&cfg("https://api.openai.com/v1", "gpt-4o", "openai_chat", &[]), eff(Effort::Max)), eff(Effort::High));
    // 非顶档不触发收敛。
    assert_eq!(clamp(&cfg("https://gw.example.com/v1", "m", "openai_chat", &["low"]), eff(Effort::High)), eff(Effort::High));
}

#[test]
fn effort_rejection_detection_and_wire_never_sends_undeclared_ultra() {
    use ziagent_core::error::{ErrorKind, ErrorReport};
    let muse_body = "模型请求失败：HTTP error.\nStatus: 400 Bad Request\nBody: {\"error\":{\"code\":\"inference_failed\",\"message\":\"reasoning.effort: 未知变体 ultra\"}}";
    let muse_err = ErrorReport::new(ErrorKind::Request, muse_body).with_http_status(400);
    assert!(super::is_effort_rejection(&muse_err, Some(Effort::Ultra.into())));
    let maas_body = "模型请求失败：HTTP error.\nStatus: 400 Bad Request\nBody: {\"error\":{\"code\":\"server_error\",\"message\":\"Upstream request failed: [400001] The request is invalid: rejected by an internal MaaS component\"}}";
    let maas_err = ErrorReport::new(ErrorKind::Request, maas_body).with_http_status(400);
    assert!(super::is_effort_rejection(&maas_err, Some(Effort::Max.into())));
    assert!(!super::is_effort_rejection(&maas_err, None));
    let overflow = ErrorReport::new(ErrorKind::Request, "context length exceeded reasoning.effort").with_http_status(400);
    assert!(!super::is_effort_rejection(&overflow, Some(Effort::Max.into())));
    assert_eq!(super::next_lower_reasoning(Some(Effort::Ultra.into())), Some(Effort::Max.into()));
    assert_eq!(super::next_lower_reasoning(Some(Effort::Minimal.into())), None);
    // wire 层兜底：未声明 ultra 时绝不产出 "ultra"/"ULTRA"，显式声明时才直传。
    let undeclared = ReasoningCapability::default();
    assert_eq!(undeclared.wire(Protocol::OpenaiResponses, Some(Effort::Ultra.into())).unwrap()["reasoning"]["effort"], "max");
    assert_eq!(undeclared.wire(Protocol::Gemini, Some(Effort::Ultra.into())).unwrap()["generationConfig"]["thinkingConfig"]["thinkingLevel"], "HIGH");
    let declared = ReasoningCapability { levels: vec![Effort::Max, Effort::Ultra], ..Default::default() };
    assert_eq!(declared.wire(Protocol::OpenaiResponses, Some(Effort::Ultra.into())).unwrap()["reasoning"]["effort"], "ultra");
    let capped = ReasoningCapability { levels: vec![Effort::Low, Effort::High], ..Default::default() };
    assert_eq!(capped.wire(Protocol::OpenaiChat, Some(Effort::Ultra.into())).unwrap()["reasoning_effort"], "high");
}

#[test]
fn prompt_cache_retention_only_sent_to_native_responses() {
    fn wire_at(endpoint: &'static str, kind: AdapterKind, model: &str, cache_control: sdk::CacheControl) -> Value {
        let opts = ChatOptions::default().with_cache_control(cache_control);
        crate::adapter::AdapterDispatcher::to_web_request_data(
            ServiceTarget { endpoint: Endpoint::from_static(endpoint), auth: AuthData::Key("k".into()), model: ModelIden::new(kind, model) },
            crate::adapter::ServiceType::ChatStream,
            ChatRequest::new(vec![ChatMessage::user(MessageContent::from_parts(vec![ContentPart::Text("hi".into())]))]),
            crate::chat::ChatOptionsSet::default().with_chat_options(Some(&opts)),
        )
        .unwrap()
        .payload
    }
    // portable 网关（图示 deepseek-v4.1-flash 的 go provider）：Short/Long 都不能发 retention，否则上游 400
    for cache_control in [sdk::CacheControl::Ephemeral, sdk::CacheControl::Ephemeral24h] {
        let payload = wire_at("https://opencode.ai/inference/go/openai/v1", AdapterKind::OpenAIResp, "deepseek-v4.1-flash", cache_control.clone());
        assert!(payload.get("prompt_cache_retention").is_none(), "{payload}");
        let payload = wire_at("https://opencode.ai/inference/go/openai/v1", AdapterKind::OpenAI, "deepseek-v4.1-flash", cache_control);
        assert!(payload.get("prompt_cache_retention").is_none(), "{payload}");
    }
    // 原生 Responses 官方端点保留 retention；Chat 协议永不发送（非原生 Responses 目标）
    let payload = wire_at("https://api.openai.com/v1/", AdapterKind::OpenAIResp, "gpt-5.4", sdk::CacheControl::Ephemeral);
    assert_eq!(payload["prompt_cache_retention"], json!("in_memory"));
    let payload = wire_at("https://api.openai.com/v1/", AdapterKind::OpenAIResp, "gpt-5.4", sdk::CacheControl::Ephemeral24h);
    assert_eq!(payload["prompt_cache_retention"], json!("24h"));
    let payload = wire_at("https://api.openai.com/v1/", AdapterKind::OpenAI, "gpt-5.4", sdk::CacheControl::Ephemeral24h);
    assert!(payload.get("prompt_cache_retention").is_none(), "{payload}");
}

#[tokio::test]
async fn gemini_sse_tolerates_metadata_keepalives_and_retries_missing_or_glitch_finish_reason() {
    async fn serve_sse(body: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let resp = format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });
        format!("http://{addr}")
    }
    let make_handler = |base_url: String| {
        let mut cfg = ModelConfig::empty_unconfigured(None);
        cfg.base_url = base_url;
        cfg.model = "gemini-4-hydrogen-xhigh".into();
        cfg.protocol = Protocol::Gemini;
        cfg.env_api_key = Some("k".into());
        ProviderHandler::new(cfg, tokio::runtime::Handle::current()).unwrap()
    };
    let make_req = || {
        let mut r = CompletionRequest::new("hi");
        r.chat_history = vec![Arc::new(Message::user("hi"))];
        r
    };

    let ok_sse = concat!(
        "data: {\"response\":{\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"thinking\",\"thought\":true}]}}]}}\n\n",
        "data: {}\n\n",
        "data: {\"finishReason\":null,\"usageMetadata\":null}\n\n",
        "data: {\"usageMetadata\":{\"promptTokenCount\":20,\"candidatesTokenCount\":5,\"thoughtsTokenCount\":3,\"totalTokenCount\":28}}\n\n",
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"answer\"}]},\"finishReason\":\"STOP\"}]}\n\n",
    );
    let h_ok = make_handler(serve_sse(ok_sse).await);
    let (tx, rx) = async_channel::unbounded();
    h_ok.stream(&make_req(), &tx, &json!({"id":"ok"})).await.unwrap();
    drop(tx);
    let mut done_resp = None;
    while let Ok(item) = rx.recv().await {
        if let Ok(Relayed::Done(resp)) = item { done_resp = Some(resp); }
    }
    let done_resp = done_resp.expect("expected Done");
    assert_eq!((done_resp.text().as_str(), done_resp.usage.total_tokens), ("answer", Some(28)));

    for sse in [
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"think\",\"thought\":true}]}}],\"usageMetadata\":{\"promptTokenCount\":10,\"thoughtsTokenCount\":4,\"totalTokenCount\":14}}\n\n",
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"think\",\"thought\":true}]},\"finishReason\":\"MALFORMED_FUNCTION_CALL\"}]}\n\n",
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"think\",\"thought\":true}]},\"finishReason\":\"STOP\"}]}\n\n",
    ] {
        let h_err = make_handler(serve_sse(sse).await);
        let (tx, _rx) = async_channel::unbounded();
        let err = h_err.stream(&make_req(), &tx, &json!({"id":"err"})).await.unwrap_err();
        assert!(err.is_retryable(), "expected retryable error for {sse}, got: {err}");
    }
}

#[test]
fn opaque_blocks_never_trigger_unsupported_content_error() {
    use ziagent_core::completion::message::Opaque;

    let origin = Origin::new("openai_responses", "configured", "gpt-5.4");
    let non_replay = AssistantContent::Opaque(Opaque {
        item: json!({"type": "compaction", "encrypted_content": "abc"}),
        replay: false,
    });
    let unhydrated_null = AssistantContent::Opaque(Opaque {
        item: Value::Null,
        replay: true,
    });
    let unknown_payload = AssistantContent::Opaque(Opaque {
        item: json!({"unexpected_custom_block": 123}),
        replay: true,
    });
    let valid_sdk = AssistantContent::Opaque(Opaque {
        item: serde_json::to_value(ContentPart::Text("opaque-ok".into())).unwrap(),
        replay: true,
    });

    let mut req = CompletionRequest::new("follow-up");
    req.chat_history = vec![
        Arc::new(Message::user("hello")),
        Arc::new(Message::Assistant(
            AssistantMessage::new(vec![
                non_replay,
                unhydrated_null,
                unknown_payload,
                valid_sdk,
                AssistantContent::text("tail"),
            ])
            .with_origin(origin.clone()),
        )),
        Arc::new(Message::user("retry")),
    ];

    let chat = to_request(&req, &origin, true, true).expect("opaque blocks should not fail conversion");
    assert_eq!(chat.messages.len(), 3);
    let cross_model = to_request(
        &req,
        &Origin::new("anthropic", "configured", "claude-sonnet"),
        true,
        true,
    )
    .expect("cross-model conversion should skip opaque blocks safely");
    assert_eq!(cross_model.messages.len(), 3);
}

/// 流被中间层掉断时：已完整结算的工具调用与非空文本保留收尾，未完成的工具片段丢弃不执行。
#[tokio::test]
async fn interrupted_stream_salvages_completed_work_and_drops_partial_tool_fragment() {
    async fn serve_truncated(body: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 8192];
                let _ = sock.read(&mut buf).await;
                // 声明更大的 Content-Length 后在正文中途关连接，制造“中途掉断”的真实形态。
                let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: 100000\r\nconnection: close\r\n\r\n";
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(body.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });
        format!("http://{addr}")
    }
    let make_handler = |base_url: String| {
        let mut cfg = ModelConfig::empty_unconfigured(None);
        cfg.base_url = base_url;
        cfg.model = "deepseek-v4.1-flash".into();
        cfg.protocol = Protocol::OpenaiResponses;
        cfg.env_api_key = Some("k".into());
        ProviderHandler::new(cfg, tokio::runtime::Handle::current()).unwrap()
    };
    let make_req = || {
        let mut r = CompletionRequest::new("hi");
        r.chat_history = vec![Arc::new(Message::user("hi"))];
        r
    };
    // 完整调用的 done 被网关重复转发，第二个调用只发了半截；只应结算一次。
    let sse = concat!(
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"bash\"}}\n\n",
        "event: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":0,\"delta\":\"{\\\"cmd\\\":\\\"echo ok\\\"}\"}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"bash\",\"arguments\":\"{\\\"cmd\\\":\\\"echo ok\\\"}\"}}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"bash\",\"arguments\":\"{\\\"cmd\\\":\\\"echo ok\\\"}\"}}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"type\":\"function_call\",\"call_id\":\"call_2\",\"name\":\"read\"}}\n\n",
        "event: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":1,\"delta\":\"{\\\"path\\\":\\\"half\"}\n\n",
    );
    let h = make_handler(serve_truncated(sse).await);
    let (tx, rx) = async_channel::unbounded();
    let res = h.stream(&make_req(), &tx, &json!({"id":"trunc"})).await;
    drop(tx);
    let mut done = None;
    while let Ok(item) = rx.recv().await {
        if let Ok(Relayed::Done(resp)) = item {
            done = Some(resp);
        }
    }
    assert!(res.is_ok(), "expected salvaged stream, got error: {res:?}");
    let done = done.expect("expected salvaged Done response");
    let calls: Vec<_> = done.choice.iter().filter_map(AssistantContent::as_tool_call).collect();
    assert_eq!(calls.len(), 1, "only completed call must survive");
    assert_eq!(calls[0].id.wire().as_ref(), "call_1");
    assert_eq!(calls[0].function.name.as_str(), "bash");
    assert_eq!(
        done.integrity,
        CompletionIntegrity::InterruptedWithCalls,
        "无终态抢救且含已完成工具调用时 Done 必须标 InterruptedWithCalls"
    );
}

/// 流被截断时纯文本抢救：Done 标记 InterruptedPartial（无工具调用不得标 WithCalls）。
#[tokio::test]
async fn interrupted_plain_text_salvage_marks_partial_integrity() {
    async fn serve_truncated(body: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 8192];
                let _ = sock.read(&mut buf).await;
                let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: 100000\r\nconnection: close\r\n\r\n";
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(body.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });
        format!("http://{addr}")
    }
    let mut cfg = ModelConfig::empty_unconfigured(None);
    cfg.base_url = serve_truncated(concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\"}}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"content\":[]}}\n\n",
        "event: response.content_part.added\ndata: {\"type\":\"response.content_part.added\",\"output_index\":0,\"content_index\":0,\"item_id\":\"msg_1\",\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
        "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"delta\":\"partial answer\"}\n\n",
    ))
    .await;
    cfg.model = "deepseek-v4.1-flash".into();
    cfg.protocol = Protocol::OpenaiResponses;
    cfg.env_api_key = Some("k".into());
    let h = ProviderHandler::new(cfg, tokio::runtime::Handle::current()).unwrap();
    let mut req = CompletionRequest::new("hi");
    req.chat_history = vec![Arc::new(Message::user("hi"))];
    let (tx, rx) = async_channel::unbounded();
    let res = h.stream(&req, &tx, &json!({"id":"trunc-text"})).await;
    drop(tx);
    let mut done = None;
    while let Ok(item) = rx.recv().await {
        if let Ok(Relayed::Done(resp)) = item {
            done = Some(resp);
        }
    }
    assert!(res.is_ok(), "expected salvaged plain-text stream, got: {res:?}");
    let done = done.expect("expected salvaged Done response");
    assert_eq!(done.text(), "partial answer");
    assert_eq!(
        done.integrity,
        CompletionIntegrity::InterruptedPartial,
        "无终态纯文本抢救时 Done 必须标 InterruptedPartial"
    );
}

/// 流已产出数据后断掉：不保成果，给带 stream_interrupted 标记的可重试错误供秒级换连接重连。
#[tokio::test]
async fn interrupted_after_data_reports_stream_interrupted_for_fast_retry() {
    async fn serve_truncated(body: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 8192];
                let _ = sock.read(&mut buf).await;
                let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: 100000\r\nconnection: close\r\n\r\n";
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(body.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });
        format!("http://{addr}")
    }
    let mut cfg = ModelConfig::empty_unconfigured(None);
    cfg.base_url = serve_truncated(concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\"}}\n\n",
        "event: response.reasoning_text.delta\ndata: {\"type\":\"response.reasoning_text.delta\",\"output_index\":0,\"delta\":\"thinking\"}\n\n",
    ))
    .await;
    cfg.model = "deepseek-v4.1-flash".into();
    cfg.protocol = Protocol::OpenaiResponses;
    cfg.env_api_key = Some("k".into());
    let h = ProviderHandler::new(cfg.clone(), tokio::runtime::Handle::current()).unwrap();
    let mut req = CompletionRequest::new("hi");
    req.chat_history = vec![Arc::new(Message::user("hi"))];
    let (tx, _rx) = async_channel::unbounded();
    let err = h.stream(&req, &tx, &json!({"id":"trunc2"})).await.unwrap_err();
    assert!(err.is_retryable());
    assert_eq!(err.code.as_deref(), Some(ErrorReport::STREAM_INTERRUPTED_CODE));

    cfg.base_url = serve_truncated(concat!(
        "event: response.reasoning_text.delta\ndata: {\"type\":\"response.reasoning_text.delta\",\"output_index\":0,\"delta\":\"thinking\"}\n\n",
        "event: error\ndata: {\"type\":\"error\",\"code\":\"rate_limit_exceeded\",\"message\":\"Try again in 9s\"}\n\n",
    )).await;
    let h = ProviderHandler::new(cfg, tokio::runtime::Handle::current()).unwrap();
    let err = h.stream(&req, &tx, &json!({})).await.unwrap_err();
    assert!(err.is_retryable());
    assert_eq!(err.code.as_deref(), Some("rate_limit_exceeded"));
    assert_eq!(err.retry_after(std::time::SystemTime::now()), Some(Duration::from_secs(9)));
}

#[test]
fn chat_explicit_cache_keeps_assistant_array_shape_and_tool_breakpoint() {
    fn cc(mut m: ChatMessage) -> ChatMessage {
        m.options.get_or_insert_with(Default::default).cache_control = Some(sdk::CacheControl::Ephemeral);
        m
    }
    let with_text = sdk::ToolCall { call_id: "c1".into(), fn_name: "read".into(), fn_arguments: json!({"path": "x"}), thought_signatures: None };
    let pure_call = sdk::ToolCall { call_id: "c2".into(), fn_name: "read".into(), fn_arguments: json!({"path": "y"}), thought_signatures: None };
    let chat = ChatRequest::new(vec![
        cc(ChatMessage::system("sys")),
        ChatMessage::user(MessageContent::from_parts(vec![ContentPart::Text("q1".into())])),
        ChatMessage::assistant(MessageContent::from_parts(vec![ContentPart::Text("look".into()), ContentPart::ToolCall(with_text)])),
        cc(sdk::ToolResponse::new("c1", "result").with_fn_name("read").into()),
        cc(ChatMessage::assistant(MessageContent::from_parts(vec![ContentPart::ToolCall(pure_call)]))),
    ]);
    let opts = ChatOptions::default().with_cache_control(sdk::CacheControl::Ephemeral);
    let payload = wire_payload(AdapterKind::OpenAI, "gpt-6.3-astra", chat, Some(&opts));
    assert_eq!(payload["prompt_cache_options"]["mode"], "explicit", "{payload}");
    let msgs = payload["messages"].as_array().unwrap();
    assert!(msgs[0]["content"][0].get("prompt_cache_breakpoint").is_some(), "{}", msgs[0]);
    // 锚点不在本条时仍须保持规范数组形态，不能翻回字符串击穿前缀字节。
    assert!(msgs[2]["content"].is_array(), "{}", msgs[2]);
    assert!(msgs[2]["content"][0].get("prompt_cache_breakpoint").is_none(), "{}", msgs[2]);
    assert!(msgs[3]["content"][0].get("prompt_cache_breakpoint").is_some(), "{}", msgs[3]);
    // 纯工具调用助手消息没有可写内容块，适配层不伪造断点（桥接层负责回退锚点）。
    assert!(msgs[4].get("content").is_none(), "{}", msgs[4]);
}

#[test]
fn bridge_rolls_history_anchor_back_to_breakpoint_capable_message() {
    use ziagent_core::message::{CallId, ToolCall as CoreToolCall, ToolFunction};
    let origin = Origin::new("openai_chat", "cpa", "gpt-6.3-astra");
    let name = ToolName::new("read").unwrap();
    let call = CoreToolCall::from_wire("c1".to_string(), ToolFunction::new(name.clone(), json!({"path": "x"})));
    let mut req = CompletionRequest::new("t");
    req.options.cache = Some(CacheRetention::Short);
    req.options.cache_key = Some("sess-kv-2".into());
    req.chat_history = vec![
        Arc::new(Message::system("stable sys")),
        Arc::new(Message::user("question one")),
        Arc::new(Message::Assistant(AssistantMessage::new(vec![AssistantContent::ToolCall(call)]).with_origin(origin.clone()))),
        Arc::new(Message::tool_result(CallId::from_wire("c1"), name, "tool output")),
        Arc::new(Message::user("next question")),
    ];
    // 第二条非系统消息是纯工具调用助手消息，锚点必须回退到第一条用户消息。
    req.cache_points = vec![CachePoint::System, CachePoint::Messages(2)];
    let chat = to_request(&req, &origin, true, true).unwrap();
    let has_cc = |i: usize| chat.messages[i].options.as_ref().and_then(|o| o.cache_control.as_ref()).is_some();
    assert!(has_cc(0), "system anchor kept");
    assert!(has_cc(1), "anchor rolled back to user text");
    assert!(!has_cc(2), "pure tool-call assistant carries no anchor");
    let payload = wire_payload(AdapterKind::OpenAI, "gpt-6.3-astra", chat, None);
    let msgs = payload["messages"].as_array().unwrap();
    assert!(msgs[1]["content"][0].get("prompt_cache_breakpoint").is_some(), "{}", msgs[1]);
}

#[test]
fn cache_key_compat_requires_explicit_parameter_rejection() {
    let rejected = |status: u16, msg: &str| {
        let mut err = ErrorReport::new(ErrorKind::ProviderResponse, msg.to_owned());
        err.http_status = Some(status);
        is_cache_key_rejection(&err)
    };
    assert!(rejected(422, "extra_forbidden: body.prompt_cache_key"));
    assert!(rejected(422, r#"{"detail":[{"loc":["body","prompt_cache_key"],"type":"extra_forbidden"}]}"#));
    assert!(rejected(400, r#"{"error":{"code":"unknown_parameter","param":"prompt_cache_key"}}"#));
    assert!(!rejected(422, r#"{"detail":[{"loc":["body","prompt_cache_key"],"type":"string_too_long"},{"loc":["body","other"],"type":"extra_forbidden"}]}"#));
    assert!(!rejected(400, r#"{"error":{"message":"unknown parameter: stream_options"},"input":{"prompt_cache_key":"a"}}"#));
    assert!(!rejected(400, "unsupported parameter: prompt_cache_key_suffix"));
    assert!(!rejected(400, "context length exceeded; unknown parameter: prompt_cache_key"));
    assert!(!rejected(400, "prompt_cache_key must be shorter than 64 characters"));
    assert!(!rejected(400, "unsupported parameter: prompt_cache_retention"));
    assert!(!rejected(429, "unsupported parameter: prompt_cache_key"));
}

#[tokio::test]
async fn disabled_cache_omits_openai_cache_fields() {
    for (protocol, kind) in [
        (Protocol::OpenaiChat, AdapterKind::OpenAI),
        (Protocol::OpenaiResponses, AdapterKind::OpenAIResp),
    ] {
        let mut cfg = ModelConfig::empty_unconfigured(None);
        cfg.base_url = "http://127.0.0.1".into();
        cfg.model = "gpt-6.3-astra".into();
        cfg.protocol = protocol;
        cfg.env_api_key = Some("k".into());
        cfg.cache.supported = false;
        cfg.cache.prompt_cache_options = true;
        let handler = ProviderHandler::new(cfg, tokio::runtime::Handle::current()).unwrap();
        let mut req = CompletionRequest::new("hi");
        req.options = req.options.cache_key("sess-kv");
        let opts = handler.options_with_agent(&req, None).unwrap();
        let chat = ChatRequest::new(vec![ChatMessage::user("hi")]);
        let payload = wire_payload(kind, "gpt-6.3-astra", chat, Some(&opts));
        assert!(payload.get("prompt_cache_key").is_none());
        assert!(payload.get("prompt_cache_options").is_none());
    }
}

async fn read_post(sock: &mut tokio::net::TcpStream) -> (String, Value) {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut reader = BufReader::new(sock);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert_ne!(reader.read_line(&mut headers).await.unwrap(), 0);
    }
    let headers = headers.to_ascii_lowercase();
    let size = headers.lines().find_map(|l| l.strip_prefix("content-length: ")).unwrap();
    let mut body = vec![0; size.parse().unwrap()];
    reader.read_exact(&mut body).await.unwrap();
    (headers, serde_json::from_slice(&body).unwrap())
}

#[tokio::test]
async fn rejected_eager_tools_are_removed_on_immediate_retry_and_next_turn() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut cfg = ModelConfig::empty_unconfigured(None);
    cfg.base_url = format!("http://{}", listener.local_addr().unwrap());
    cfg.model = "claude-sonnet-4".into();
    cfg.protocol = Protocol::Anthropic;
    cfg.env_api_key = Some("k".into());
    let handler = ProviderHandler::new(cfg, tokio::runtime::Handle::current()).unwrap();
    let server = tokio::spawn(async move {
        for i in 0..3 {
            let (mut sock, _) = listener.accept().await.unwrap();
            let (_, payload) = read_post(&mut sock).await;
            let tool = &payload["tools"][0];
            assert_eq!(tool["name"], "write");
            assert_eq!(tool.get("eager_input_streaming").is_some(), i == 0);
            sock.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\nUnknown field: eager_input_streaming").await.unwrap();
            sock.shutdown().await.unwrap();
        }
    });
    let mut req = CompletionRequest::new("hi");
    req.chat_history = vec![Arc::new(Message::user("hi"))];
    req.tools = vec![Arc::new(ToolDefinition::new(ToolName::new("write").unwrap(), "write a file", json!({"type":"object","properties":{}})))];
    let (tx, _rx) = async_channel::unbounded();
    for _ in 0..2 {
        let err = handler.stream(&req, &tx, &json!({})).await.unwrap_err();
        assert_eq!(err.http_status, Some(400));
    }
    tokio::time::timeout(Duration::from_secs(5), server).await.unwrap().unwrap();
}

#[tokio::test]
async fn unsupported_prompt_cache_key_retries_once_without_losing_effort_or_session() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut cfg = ModelConfig::empty_unconfigured(None);
    cfg.base_url = format!("http://{}", listener.local_addr().unwrap());
    cfg.model = "gpt-6.3-astra".into();
    cfg.protocol = Protocol::OpenaiChat;
    cfg.env_api_key = Some("k".into());
    cfg.reasoning.mode = Some("openai".into());
    cfg.reasoning.levels = vec![Effort::High];
    let handler = ProviderHandler::new(cfg, tokio::runtime::Handle::current()).unwrap();
    let server = tokio::spawn(async move {
        for i in 0..3 {
            let (mut sock, _) = listener.accept().await.unwrap();
            let (headers, payload) = read_post(&mut sock).await;
            assert!(headers.contains("x-session-id: sess-kv"));
            assert_eq!(payload["reasoning_effort"], "high");
            assert!(payload.get("prompt_cache_options").is_none());
            let response = if i == 0 {
                assert_eq!(payload["prompt_cache_key"], "sess-kv");
                "HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\nUnknown parameter: prompt_cache_key"
            } else {
                assert!(payload.get("prompt_cache_key").is_none());
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"
            };
            sock.write_all(response.as_bytes()).await.unwrap();
            sock.shutdown().await.unwrap();
        }
    });
    let mut req = CompletionRequest::new("hi");
    req.chat_history = vec![Arc::new(Message::user("hi"))];
    req.options = req.options.cache_key("sess-kv").reasoning(Effort::High);
    let (tx, _rx) = async_channel::unbounded();
    for _ in 0..2 {
        handler.stream(&req, &tx, &json!({})).await.unwrap();
    }
    server.await.unwrap();
}

#[test]
fn final_calls_deduplicate_only_identical_replays_and_reject_conflicting_ids() {
    let call = |id: &str, value: u32| sdk::ToolCall {
        call_id: id.into(),
        fn_name: "write".into(),
        fn_arguments: json!({"value": value}),
        thought_signatures: None,
    };
    let choice = from_content(MessageContent::from_tool_calls(vec![
        call("a", 1), call("b", 1), call("a", 1),
    ])).unwrap();
    let ids: Vec<_> = choice.iter().filter_map(AssistantContent::as_tool_call)
        .map(|call| call.id.wire().to_string()).collect();
    assert_eq!(ids, ["a", "b"]);
    let err = from_content(MessageContent::from_tool_calls(vec![call("a", 1), call("a", 2)]))
        .unwrap_err();
    assert!(!err.is_retryable());
}

#[tokio::test]
async fn gateway_timeout_preserves_retry_headers_without_claiming_offline() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut cfg = ModelConfig::empty_unconfigured(None);
    cfg.base_url = format!("http://{}", listener.local_addr().unwrap());
    cfg.model = "gpt-6.3-astra".into();
    cfg.protocol = Protocol::OpenaiChat;
    cfg.env_api_key = Some("k".into());
    let handler = ProviderHandler::new(cfg, tokio::runtime::Handle::current()).unwrap();
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        read_post(&mut sock).await;
        sock.write_all(b"HTTP/1.1 504 Gateway Timeout\r\nRetry-After: 7\r\nConnection: close\r\n\r\nupstream connection reset").await.unwrap();
        sock.shutdown().await.unwrap();
    });
    let mut req = CompletionRequest::new("hi");
    req.chat_history = vec![Arc::new(Message::user("hi"))];
    let (tx, _rx) = async_channel::unbounded();
    let err = handler.stream(&req, &tx, &json!({})).await.unwrap_err();
    assert_eq!(err.http_status, Some(504));
    assert!(err.is_retryable() && !err.is_network_offline());
    assert_eq!(err.retry_after(std::time::SystemTime::now()), Some(Duration::from_secs(7)));
    server.await.unwrap();
}

#[tokio::test]
async fn prefix_drift_starts_a_fresh_cache_collapse_lineage() {
    let mut cfg = ModelConfig::empty_unconfigured(None);
    cfg.base_url = "http://127.0.0.1:1".into();
    cfg.model = "gpt-6.3-astra".into();
    cfg.protocol = Protocol::OpenaiChat;
    cfg.env_api_key = Some("test-key".into());
    let handler = ProviderHandler::new(cfg, tokio::runtime::Handle::current()).unwrap();
    handler.prefix_hashes.lock().unwrap().insert(
        "session".into(),
        ("old-prefix".into(), false, 2),
    );

    assert!(!handler.track_prefix_drift("session", "new-prefix", &json!({})));
    assert_eq!(handler.prefix_hashes.lock().unwrap()["session"].2, 0);
    assert_eq!(handler.record_prefix_usage("session", "old-prefix", 100_000, 5_504), None);
    assert!(!handler.track_prefix_drift("session", "new-prefix", &json!({})));
    assert_eq!(handler.record_prefix_usage("session", "new-prefix", 100_000, 5_504), Some(1));
    assert!(handler.track_prefix_drift("session", "new-prefix", &json!({})));
}

#[test]
fn cache_collapse_streak_counts_only_large_low_hit_calls() {
    assert_eq!(cache_collapse_streak(0, 100_000, 5_504), 1);
    assert_eq!(cache_collapse_streak(1, 126_346, 5_504), 2);
    assert_eq!(cache_collapse_streak(2, 94_235, 5_504), 3);
    assert_eq!(cache_collapse_streak(2, 100_000, 90_000), 0);
    assert_eq!(cache_collapse_streak(2, 10_000, 0), 0);
    assert_eq!(cache_collapse_streak(0, 20_000, 2_500), 0);
}
