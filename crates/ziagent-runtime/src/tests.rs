#![allow(clippy::result_large_err)]
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use schemars::JsonSchema;
use serde::Deserialize;
use ziagent_core::catalog::{Catalog, Connector, ModelSpec, Transport};
use ziagent_core::completion::{CompletionResponse, FinishReason, Message, Usage};
use ziagent_core::effect::{EffectKind, FamilyDescriptor, HandlerDescriptor, family};
use ziagent_core::message::{Api, AssistantContent, Origin as MsgOrigin, ToolCall, ToolFunction, ToolName, UserContent};
use ziagent_core::providers::registry::ProviderId;
use ziagent_core::serve::{Dispatch, ErasedHandler, Reply, Serve};
use ziagent_core::streaming::{Item, Part, PartKind, Relayed, StreamEvent};
use ziagent_core::tool::{Tool, ToolContext, ToolExecutionError, ToolOutput, YieldSignal, args_schema};
use ziagent_memory::MemoryStore;

use crate::prelude::*;
use crate::session_log::open_session;

fn serve_connector<S: Serve<Family = family::Completion> + Clone + 'static>(model_name: &str, handler: S) -> (Connector, String) {
    let provider = ProviderId::declare("test").unwrap();
    let spec = ModelSpec::new(provider, model_name).with_tools(true);
    let reference = spec.reference();
    let mut catalog = Catalog::default();
    catalog.insert(spec);
    let mut connector = Connector::new(catalog);
    connector.provide(provider, move |_: &ModelSpec, _: &Catalog, _: &Transport| Ok(ErasedHandler::new(handler.clone())));
    (connector, reference)
}

fn completion_descriptor(model_id: &str) -> HandlerDescriptor {
    HandlerDescriptor {
        key: ziagent_core::effect::model_key(model_id),
        family: FamilyDescriptor::Completion { model: model_id.into(), capabilities: Default::default() },
        layers: Vec::new(),
    }
}

async fn drain_agent(rt: &mut Runtime, agent: Entity) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while rt.is_agent_busy(agent) {
        assert!(Instant::now() < deadline, "agent did not settle in time");
        tokio::time::timeout(Duration::from_secs(1), rt.wait_and_step()).await.expect("wait_and_step timeout").unwrap();
    }
}

fn make_tool_call(id: &str, name: &str, args: serde_json::Value) -> ToolCall {
    // \u6d4b\u8bd5\u5939\u5177\u81ea\u52a8\u8865\u9ed8\u8ba4\u8bf4\u660e\uff0c\u907f\u514d\u901a\u7528\u5fc5\u586b\u6821\u9a8c\u8ba9\u5b58\u91cf\u7528\u4f8b\u6279\u91cf\u5931\u8d25\u3002
    let mut args = args;
    if let Some(obj) = args.as_object_mut() {
        obj.entry("intent_summary".to_owned())
            .or_insert_with(|| serde_json::json!("\u{6d4b}\u{8bd5}\u{8c03}\u{7528}\u{8bf4}\u{660e}"));
    }
    ToolCall::from_wire(id, ToolFunction::new(ToolName::new(name).unwrap(), args))
}

#[derive(Deserialize, JsonSchema)]
struct EchoArgs {
    msg: String,
    #[serde(default)]
    delay_ms: u64,
}

#[derive(Clone)]
struct EchoTool(Arc<AtomicUsize>);

impl Tool for EchoTool {
    const NAME: &'static str = "echo";
    type Args = EchoArgs;
    type Output = ToolOutput;
    type Error = ToolExecutionError;
    fn description(&self) -> String { "echo".into() }
    fn parameters(&self) -> serde_json::Value { args_schema::<EchoArgs>() }
    async fn call(&self, _ctx: &mut ToolContext, args: Self::Args) -> Result<Self::Output, Self::Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        if args.delay_ms > 0 { tokio::time::sleep(Duration::from_millis(args.delay_ms)).await; }
        Ok(ToolOutput::text(format!("echo:{}", args.msg)))
    }
}

#[tokio::test]
async fn steer_soft_yield_and_mixed_tool_batch_settle_atomically() {
    struct SlowYieldTool(Arc<AtomicUsize>);
    impl Tool for SlowYieldTool {
        const NAME: &'static str = "slow_wait";
        type Args = EchoArgs;
        type Output = ToolOutput;
        type Error = ToolExecutionError;
        fn description(&self) -> String { "slow tool".into() }
        fn parameters(&self) -> serde_json::Value { args_schema::<EchoArgs>() }
        async fn call(&self, ctx: &mut ToolContext, args: Self::Args) -> Result<Self::Output, Self::Error> {
            let sig = ctx.scope::<YieldSignal>().expect("yield signal injected");
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while !sig.is_requested() && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(sig.is_requested(), "tool must observe YieldSignal on Steer");
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(ToolOutput::text(format!("yielded:{}", args.msg)))
        }
    }

    #[derive(Clone)]
    struct HangingThenBatch {
        calls: Arc<AtomicUsize>,
        seen_results: Arc<std::sync::Mutex<Vec<usize>>>,
    }
    impl Serve for HangingThenBatch {
        type Family = family::Completion;
        fn descriptor(&self) -> HandlerDescriptor { completion_descriptor("test/steer-batch") }
        async fn serve(&self, kind: EffectKind, _dispatch: Dispatch) -> Reply {
            if let EffectKind::Completion { request, .. } = &kind {
                let tr_count = request.chat_history.iter().filter_map(|m| match m.as_ref() {
                    Message::User { content } => Some(content.iter().filter(|p| matches!(p, UserContent::ToolResult(_))).count()),
                    _ => None,
                }).sum();
                self.seen_results.lock().unwrap().push(tr_count);
            }
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            let origin = MsgOrigin::new(Api::from_static("gemini"), "test", "steer-batch");
            if n == 0 {
                let s = futures::stream::iter(vec![
                    Ok(Relayed::Origin(origin)),
                    Ok(Relayed::Item(Item::Event(StreamEvent::Start { part: Part::new(0), kind: PartKind::Text, name: None }))),
                    Ok(Relayed::Item(Item::Event(StreamEvent::Text { part: Part::new(0), text: "半截正文".into() }))),
                ]).chain(futures::stream::pending());
                return Reply::Stream(Box::pin(s));
            }
            let (content, finish) = if n == 1 {
                (vec![
                    AssistantContent::ToolCall(make_tool_call("c_slow", "slow_wait", serde_json::json!({"msg": "job1"}))),
                    AssistantContent::ToolCall(make_tool_call("c_echo", "echo", serde_json::json!({"msg": "fast", "delay_ms": 15}))),
                ], FinishReason::ToolCalls)
            } else {
                (vec![AssistantContent::text("已接管插话并全部结算")], FinishReason::Stop)
            };
            let resp = CompletionResponse::new(content, Usage::default(), origin, serde_json::Value::Null).with_finish_reason(finish);
            Reply::Stream(Box::pin(futures::stream::iter(vec![Ok(Relayed::Done(Arc::new(resp)))])))
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let yielded = Arc::new(AtomicUsize::new(0));
    let seen_results = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (connector, model_ref) = serve_connector("steer-batch", HangingThenBatch { calls: calls.clone(), seen_results: seen_results.clone() });
    let mut rt = Runtime::new();
    rt.set_models(connector);
    rt.tools.register_tool(SlowYieldTool(yielded.clone()), ToolOptions::default());
    rt.tools.register_tool(EchoTool(Arc::new(AtomicUsize::new(0))), ToolOptions::default());
    open_session(&mut rt.store, Arc::new(MemoryStore::default())).unwrap();
    rt.finish_startup().unwrap();
    let agent = rt.spawn_agent(Origin::Root, AgentSpec { model: Some(model_ref), ..Default::default() }).unwrap();

    rt.deliver(agent, Incoming::new("第一问", DeliveryMode::Steer)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        rt.step().unwrap();
        if let Some(p) = rt.partial_for(agent) && p.text.contains("半截正文") { break; }
        assert!(Instant::now() < deadline, "did not receive partial stream");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    rt.deliver(agent, Incoming::new("插话1", DeliveryMode::Steer)).unwrap();
    loop {
        rt.step().unwrap();
        if rt.turns.get(&agent).is_some_and(|t| !t.tool_slots.is_empty()) { break; }
        assert!(Instant::now() < deadline, "did not reach tool batch");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    rt.deliver(agent, Incoming::new("插话2", DeliveryMode::Steer)).unwrap();
    drain_agent(&mut rt, agent).await;

    assert_eq!((yielded.load(Ordering::SeqCst), calls.load(Ordering::SeqCst)), (1, 3));
    assert_eq!(seen_results.lock().unwrap().last().copied(), Some(2));
    let conv = rt.store.get::<Conversation>(agent).unwrap();
    conv.validate().expect("conversation pairing must stay valid");
    let serialized = serde_json::to_string(conv.messages()).unwrap();
    assert!(!serialized.contains(ziagent_core::conversation::STOPPED));
    assert!(serialized.contains("半截正文") && serialized.contains("已接管插话并全部结算"));
}

#[test]
fn frozen_names_share_live_definitions_and_skip_removed_tools() {
    let mut store = EntityStore::new();
    let agent = store.spawn();
    store.insert(agent, FrozenOfferedTools(["echo".to_owned()].into()));
    let mut registry = ToolRegistry::new();
    registry.register_dynamic(
        ziagent_core::tool::DynamicTool::new(
            ToolName::new("echo").unwrap(),
            "changed",
            serde_json::json!({"type":"string"}),
            |_| Box::pin(async { Ok(ToolOutput::text("ok")) }),
        ),
        ToolOptions::default(),
    );
    let (defs, resident) = registry.offered(&store, agent);
    assert_eq!(resident, 1);
    assert!(std::sync::Arc::ptr_eq(&defs[0], &registry.offered(&store, agent).0[0]));
    assert!(registry.remove("echo"));
    assert!(registry.offered(&store, agent).0.is_empty());
}

#[tokio::test]
async fn failed_and_restarted_turns_use_kept_halt_while_user_stop_keeps_stopped_marker() {
    #[derive(Clone)]
    struct FailFirstThenAnswer {
        calls: Arc<AtomicUsize>,
        seen_requests: Arc<std::sync::Mutex<Vec<Vec<Arc<Message>>>>>,
    }
    impl Serve for FailFirstThenAnswer {
        type Family = family::Completion;
        fn descriptor(&self) -> HandlerDescriptor { completion_descriptor("test/fail-resume") }
        async fn serve(&self, kind: EffectKind, _dispatch: Dispatch) -> Reply {
            if let EffectKind::Completion { request, .. } = kind {
                self.seen_requests.lock().unwrap().push(request.chat_history.clone());
            }
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                return Reply::Outcome(Err(ziagent_core::error::ErrorReport::new(ziagent_core::error::ErrorKind::Response, "bad_response_400").with_http_status(400)));
            }
            let resp = CompletionResponse::new(vec![AssistantContent::text("任务已接续完成")], Usage::default(), MsgOrigin::new(Api::from_static("gemini"), "test", "fail-resume"), serde_json::Value::Null).with_finish_reason(FinishReason::Stop);
            Reply::Stream(Box::pin(futures::stream::iter(vec![Ok(Relayed::Done(Arc::new(resp)))])))
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let seen_requests = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (conn, model_ref) = serve_connector("fail-resume", FailFirstThenAnswer { calls: calls.clone(), seen_requests: seen_requests.clone() });
    let mut rt = Runtime::new();
    rt.set_models(conn.clone());
    open_session(&mut rt.store, Arc::new(MemoryStore::default())).unwrap();
    rt.finish_startup().unwrap();
    let agent = rt.spawn_agent(Origin::Root, AgentSpec { model: Some(model_ref.clone()), ..Default::default() }).unwrap();

    rt.deliver(agent, Incoming::new("完成原任务", DeliveryMode::Queue)).unwrap();
    drain_agent(&mut rt, agent).await;
    assert_eq!(rt.store.get::<Conversation>(agent).unwrap().0.halted(), Some(ziagent_core::conversation::Halt::Kept));

    rt.deliver(agent, Incoming::new(".", DeliveryMode::Queue)).unwrap();
    drain_agent(&mut rt, agent).await;
    let conv_json = serde_json::to_string(rt.store.get::<Conversation>(agent).unwrap().messages()).unwrap();
    assert!(!conv_json.contains(ziagent_core::conversation::STOPPED));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(!serde_json::to_string(&seen_requests.lock().unwrap()[1]).unwrap().contains(ziagent_core::conversation::STOPPED));

    // Legacy Halt::Stopped + TurnEnd::Failed downgrades to Halt::Kept on finish_startup
    let legacy_mem = Arc::new(MemoryStore::default());
    {
        let mut rt_old = Runtime::new();
        rt_old.set_models(conn.clone());
        open_session(&mut rt_old.store, legacy_mem.clone()).unwrap();
        rt_old.finish_startup().unwrap();
        let old_agent = rt_old.spawn_agent(Origin::Root, AgentSpec { model: Some(model_ref), ..Default::default() }).unwrap();
        if let Some(conv) = rt_old.store.get_mut_untracked::<Conversation>(old_agent) {
            conv.0.push(Message::user("旧会话报错任务"));
            conv.0.open_turn();
            conv.0.halt(ziagent_core::conversation::Halt::Stopped);
            conv.0.end_turn(ziagent_core::conversation::TurnEnd::Failed { why: "legacy error".into() });
        }
        rt_old.shutdown().unwrap();
    }
    let mut rt_reopen = Runtime::new();
    rt_reopen.set_models(conn);
    open_session(&mut rt_reopen.store, legacy_mem).unwrap();
    rt_reopen.finish_startup().unwrap();
    let reopened_agent = rt_reopen.live_agents()[0];
    assert_eq!(rt_reopen.store.get::<Conversation>(reopened_agent).unwrap().0.halted(), Some(ziagent_core::conversation::Halt::Kept));
}

#[test]
fn spill_if_large_truncates_multibyte_output_without_panicking() {
    let mut rt = Runtime::new();
    open_session(&mut rt.store, Arc::new(MemoryStore::default())).unwrap();
    // 多字节中文与框线字符在不同原子边界下都不得 panic（历史 bug：搜索窗口起点落在字符中间）。
    for filler in ["│", "中文日志行", "赖"] {
        let text = filler.repeat(16 * 1024);
        let result = ziagent_core::tool::ToolResult::success(ziagent_core::tool::ToolOutput::text(text));
        let mut facts = ziagent_core::tool::ToolResultContext::default();
        let out = crate::execution::spill_if_large_with_threshold(&rt.store, "bash", result, &mut facts, 32 * 1024, false);
        let body = out.output().as_content().iter().filter_map(|c| match c {
            ziagent_core::message::ToolResultContent::Text(t) => Some(t.text.clone()),
            _ => None,
        }).collect::<Vec<_>>().join("\n");
        assert!(body.contains("输出过长"), "spilled preview expected for {filler:?}");
        assert!(!facts.is_empty(), "artifact fact expected for {filler:?}");
    }
}
