use super::adapter_impl::{GeminiAdapter, GeminiPartData};
use super::streamer::GeminiStreamHandler;
use crate::ModelIden;
use crate::adapter::AdapterKind;
use crate::adapter::adapters::support::{SseHandler, StreamerCapturedData, StreamerOptions};
use crate::adapter::inter_stream::InterStreamEvent;
use crate::chat::{ChatMessage, ChatOptions, ChatOptionsSet, ChatRequest, ContentPart, MessageContent, ToolCall, ToolResponse};
use crate::webc::Message as SseMessage;
use serde_json::json;
use std::collections::VecDeque;

#[test]
fn gemini_sse_keepalives_thought_signatures_and_usage_folding() {
    let m3 = ModelIden::new(AdapterKind::Gemini, "gemini-3-pro");
    let call = |path: &str| ToolCall {
        call_id: format!("call#read_file#{path}"),
        fn_name: "read_file".to_string(),
        fn_arguments: json!({"path": path}),
        thought_signatures: None,
    };
    let per_call = GeminiAdapter::into_gemini_request_parts(
        &m3,
        ChatRequest::new(vec![
            ChatMessage::user("Read both."),
            ChatMessage::assistant(MessageContent::from_parts(vec![
                ContentPart::Text("Reading both.".into()),
                ContentPart::ThoughtSignature("sig-a".into()),
                ContentPart::ToolCall(call("/a")),
                ContentPart::ThoughtSignature("sig-b".into()),
                ContentPart::ToolCall(call("/b")),
            ])),
        ]),
    )
    .unwrap();
    let mp = &per_call.contents[1]["parts"];
    assert_eq!((&mp[0], &mp[1]["thoughtSignature"], &mp[2]["thoughtSignature"]), (&json!({"text": "Reading both."}), &json!("sig-a"), &json!("sig-b")));

    let body = json!({"candidates": [{"content": {"parts": [
        {"functionCall": {"name": "read_file", "args": {"path": "/a"}, "id": "call_a"}, "thoughtSignature": "sig-a"},
        {"functionCall": {"name": "list_dir", "args": {"path": "/b"}}}
    ], "role": "model"}, "finishReason": "STOP"}]});
    let parsed = GeminiAdapter::body_to_gemini_chat_response(&m3, body).unwrap();
    assert!(matches!(&parsed.content[0].data, GeminiPartData::ToolCall(c) if c.thought_signatures.as_deref() == Some(&["sig-a".to_string()][..])));
    let mut parts = Vec::new();
    for p in parsed.content {
        if let Some(s) = p.thought_signature { parts.push(ContentPart::ThoughtSignature(s)); }
        if let GeminiPartData::ToolCall(tc) = p.data { parts.push(ContentPart::ToolCall(tc)); }
    }
    let mc = MessageContent::from_parts(parts);
    let mut msgs = vec![ChatMessage::user("Read both."), ChatMessage::assistant(mc.clone())];
    msgs.extend(mc.tool_calls().iter().map(|c| ChatMessage::from(ToolResponse::new(c.call_id.clone(), "{}"))));
    let rt = GeminiAdapter::into_gemini_request_parts(&m3, ChatRequest::new(msgs)).unwrap();
    assert_eq!((&rt.contents[1]["parts"][0]["functionCall"]["id"], &rt.contents[2]["parts"][0]["functionResponse"]["id"]), (&json!("call_a"), &json!("call_a")));

    // Streamer tolerates metadata/keepalive frames without wiping prior usage, and never fakes End on EOF.
    let flash = ModelIden::new(AdapterKind::Gemini, "gemini-2.5-flash");
    let opts = StreamerOptions::new(flash, ChatOptionsSet::default().with_chat_options(Some(&ChatOptions::default().with_capture_usage(true).with_capture_content(true))));
    let mut handler = GeminiStreamHandler::default();
    let (mut cap, mut out) = (StreamerCapturedData::default(), VecDeque::new());
    handler.on_message(SseMessage { event: "message".into(), data: r#"{"candidates":[{"content":{"parts":[{"text":"hi"}]}}],"usageMetadata":{"promptTokenCount":10,"candidatesTokenCount":2,"totalTokenCount":12}}"#.into() }, &opts, &mut cap, &mut out).unwrap();
    handler.on_message(SseMessage { event: "message".into(), data: r#"{"finishReason":null,"usageMetadata":null}"#.into() }, &opts, &mut cap, &mut out).unwrap();
    assert!(matches!(out.pop_front(), Some(InterStreamEvent::Chunk(t)) if t == "hi"));
    assert!(matches!(out.pop_front(), Some(InterStreamEvent::Heartbeat)));
    handler.on_eof(&opts, &mut cap, &mut out);
    assert!(out.is_empty());
    handler.on_message(SseMessage { event: "message".into(), data: r#"{"candidates":[{"finishReason":"STOP"}]}"#.into() }, &opts, &mut cap, &mut out).unwrap();
    assert!(matches!(out.pop_back(), Some(InterStreamEvent::End(end)) if end.captured_usage.as_ref().and_then(|u| u.total_tokens) == Some(12)));

    let folded = GeminiAdapter::into_usage(json!({"promptTokenCount": 68, "cachedContentTokenCount": 40, "candidatesTokenCount": 50, "thoughtsTokenCount": 112, "toolUsePromptTokenCount": 5858, "totalTokenCount": 6088}));
    assert_eq!((folded.prompt_tokens, folded.completion_tokens, folded.total_tokens), (Some(68 + 5858), Some(50 + 112), Some(6088)));
}
