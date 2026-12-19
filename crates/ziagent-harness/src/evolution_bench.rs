//! 第 2 层：固定模型配置的 20 题离线基准评测消融（HarnessOpt-Bench）。
use crate::HarnessError;
use crate::capabilities::Capabilities;
use crate::live::{LiveSession, SessionView};
use crate::{HarnessBuilder, HarnessConfig};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use ziagent_core::{
    catalog::{Catalog, Connector, ModelSpec, Transport},
    completion::{
        AssistantContent, CompletionResponse, FinishReason, ProviderCapabilities, Usage,
    },
    effect::{Answered, EffectKind, FamilyDescriptor, HandlerDescriptor, family, model_key},
    message::{Origin, ToolCall, ToolFunction, ToolName},
    providers::registry::ProviderId,
    serve::{Dispatch, ErasedHandler, Reply, Serve},
};

pub fn eval_bench() -> Result<Value, HarnessError> {
    let scoped_rt = if tokio::runtime::Handle::try_current().is_ok() {
        None
    } else {
        Some(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .max_blocking_threads(8)
                .thread_name("ziagent-eval")
                .enable_all()
                .build()
                .map_err(|e| HarnessError::Agent(format!("初始化评测 Tokio 运行时失败：{e}")))?,
        )
    };
    let _rt_guard = scoped_rt.as_ref().map(tokio::runtime::Runtime::enter);
    let started = Instant::now();
    let dir = tempfile::Builder::new().prefix("ziagent-eval-").tempdir()?;
    let mut passed = 0usize;
    let total = 20usize;
    let mut cases = Vec::with_capacity(total);
    let mut total_tool_calls = 0usize;
    let mut total_tool_ms = 0.0f64;
    let mut timed_tools = 0usize;

    for idx in 0..total {
        let case_dir = dir.path().join(format!("case-{idx}"));
        std::fs::create_dir_all(&case_dir)?;
        let kind_idx = idx % 5;
        let (name, actions): (&str, Vec<(&'static str, Value)>) = match kind_idx {
            0 => (
                "write-read-edit",
                vec![
                    ("write", json!({"path":"f.txt","content":"alpha\n"})),
                    ("read", json!({"path":"f.txt"})),
                    (
                        "edit",
                        json!({"path":"f.txt","edits":[{"old_text":"alpha","new_text":"beta"}]}),
                    ),
                ],
            ),
            1 => (
                "write-search",
                vec![
                    (
                        "write",
                        json!({"path":"s.rs","content":"fn target_fn() {}\n"}),
                    ),
                    ("search", json!({"pattern":"target_fn"})),
                ],
            ),
            2 => {
                let term = if cfg!(windows) {
                    json!({"program":"cmd.exe","args":["/D","/C","echo eval_ok"],"timeout_secs":4})
                } else {
                    json!({"program":"/bin/sh","args":["-c","printf eval_ok"],"timeout_secs":4})
                };
                ("direct-bash", vec![("bash", term)])
            }
            3 => (
                "tool-search-describe",
                vec![("tool_search", json!({"action":"describe","name":"read"}))],
            ),
            _ => (
                "ptc-chain-edg",
                vec![(
                    "ptc",
                    json!({
                        "code": "const res = await chain([\n  { id: 'w', tool: 'write', args: { path: 'chained.txt', content: 'ccs_ok\\n' } },\n  { id: 'r', tool: 'read', args: { path: 'chained.txt' } }\n]);\nreturn { ok: res.ok, saved: res.saved_model_calls };"
                    }),
                )],
            ),
        };
        let case_start = Instant::now();
        let mut session = fixture_session(&case_dir, "eval", actions, String::new())?;
        let view = execute_model(&mut session, Duration::from_secs(6))?;
        let outcome_ok = view.outcome.as_deref() == Some("已完成");
        let calls = view.run.as_ref().map_or(0, |r| r.tool_calls);
        let failed_calls = view
            .items
            .iter()
            .filter(|it| matches!(it, crate::live::DisplayItem::Tool { is_error: true, .. }))
            .count();
        let artifact_ok = match kind_idx {
            0 => std::fs::read_to_string(case_dir.join("f.txt")).is_ok_and(|s| s == "beta\n"),
            1 => std::fs::read_to_string(case_dir.join("s.rs"))
                .is_ok_and(|s| s.contains("target_fn"))
                && calls >= 2,
            2 => calls >= 1 && failed_calls == 0,
            3 => calls >= 1 && failed_calls == 0,
            _ => std::fs::read_to_string(case_dir.join("chained.txt"))
                .is_ok_and(|s| s == "ccs_ok\n")
                && calls >= 1
                && failed_calls == 0,
        };
        let ok = outcome_ok && artifact_ok && failed_calls == 0;
        if ok {
            passed += 1;
        }
        total_tool_calls += calls as usize;
        if let Ok(page) = session.events(None, 100) {
            for ev in page.events {
                if ev.kind == "operation.settled"
                    && ev.payload["family"] == "tool_call"
                    && let Some(t) = ev.payload.get("timing")
                {
                    let sum = t["dispatch_ms"].as_f64().unwrap_or(0.0)
                        + t["execution_ms"].as_f64().unwrap_or(0.0)
                        + t["settle_ms"].as_f64().unwrap_or(0.0);
                    total_tool_ms += sum;
                    timed_tools += 1;
                }
            }
        }
        cases.push(json!({
            "case": idx,
            "name": name,
            "passed": ok,
            "elapsed_ms": case_start.elapsed().as_millis() as u64,
        }));
        session.shutdown()?;
    }

    Ok(json!({
        "schema_version": 1,
        "base_prompt_version": crate::prompts::BASE_PROMPT_VERSION,
        "system_prompt_bytes": crate::prompts::system_prompt(dir.path()).len(),
        "passed": passed,
        "total": total,
        "tool_calls": total_tool_calls,
        "pass_rate": (passed as f64 / total as f64 * 1000.0).round() / 10.0,
        "avg_tool_total_ms": if timed_tools > 0 { (total_tool_ms / timed_tools as f64 * 1000.0).round() / 1000.0 } else { 0.0 },
        "elapsed_ms": started.elapsed().as_millis() as u64,
        "cases": cases,
    }))
}

const EVAL_MODEL: &str = "ziagent-eval/root";

struct EvalFixtureModel {
    label: String,
    actions: Arc<Vec<AssistantContent>>,
    cursor: Arc<AtomicUsize>,
}

impl Serve for EvalFixtureModel {
    type Family = family::Completion;

    fn descriptor(&self) -> HandlerDescriptor {
        HandlerDescriptor {
            key: model_key(&self.label),
            family: FamilyDescriptor::Completion {
                model: self.label.clone().into(),
                capabilities: ProviderCapabilities::default(),
            },
            layers: vec![],
        }
    }

    async fn serve(&self, _: EffectKind, _: Dispatch) -> Reply {
        let content = self
            .actions
            .get(self.cursor.fetch_add(1, Ordering::Relaxed))
            .cloned()
            .unwrap_or_else(|| AssistantContent::text("评测轮次结束"));
        let reason = if matches!(content, AssistantContent::ToolCall(_)) {
            FinishReason::ToolCalls
        } else {
            FinishReason::Stop
        };
        let response = CompletionResponse::new(
            vec![content],
            Usage::default(),
            Origin::new("ziagent.eval", "ziagent-eval", self.label.as_str()),
            Value::Null,
        )
        .with_finish_reason(reason);
        Reply::Outcome(Ok(Answered::Completion(Arc::new(response))))
    }
}

pub(crate) fn fixture_session(
    workspace: &Path,
    name: &str,
    actions: Vec<(&'static str, Value)>,
    _child: String,
) -> Result<LiveSession, HarnessError> {
    let vendor = ProviderId::declare("ziagent-eval").expect("static fixture provider");
    let mut catalog = Catalog::default();
    catalog.insert(ModelSpec::new(vendor, "root").with_tools(true));
    let actions = Arc::new(
        actions
            .into_iter()
            .enumerate()
            .map(|(index, (tool, args))| {
                AssistantContent::ToolCall(ToolCall::from_wire(
                    format!("eval-{index}"),
                    ToolFunction::new(ToolName::new(tool).expect("static tool name"), args),
                ))
            })
            .collect::<Vec<_>>(),
    );
    let cursor = Arc::new(AtomicUsize::new(0));
    let mut connector = Connector::new(catalog);
    connector.provide(
        vendor,
        move |spec: &ModelSpec, _: &Catalog, _: &Transport| {
            Ok(ErasedHandler::new(EvalFixtureModel {
                label: spec.reference(),
                actions: actions.clone(),
                cursor: cursor.clone(),
            }))
        },
    );
    let capabilities = Capabilities::empty().map_err(HarnessError::Agent)?;
    let harness = HarnessBuilder::new(
        HarnessConfig {
            workspace: workspace.to_owned(),
            session_dir: workspace.join(".ziagent/sessions").join(name),
        },
        connector,
    )?
    .with_capabilities(capabilities)?
    .open()?;
    LiveSession::from_harness(harness, EVAL_MODEL)
}

pub(crate) fn execute_model(
    session: &mut LiveSession,
    timeout: Duration,
) -> Result<SessionView, HarnessError> {
    let thread = std::thread::current();
    session.set_wake(move || thread.unpark());
    session.submit("执行本地离线评测。")?;
    let end = Instant::now() + timeout;
    loop {
        session.tick()?;
        let view = session.view();
        if !view.busy
            && !view.background_work
            && view.run.as_ref().is_some_and(|r| r.ended_ms.is_some())
        {
            return Ok(view);
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            session.cancel()?;
            return Err(HarnessError::Agent("离线评测等待工具超时".into()));
        }
        std::thread::park_timeout(left.min(Duration::from_millis(50)));
    }
}
