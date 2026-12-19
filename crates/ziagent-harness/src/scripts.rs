//! 程序化工具编排。JS 只经唯一 Runtime 派发普通工具调用，执行、并发门、预算与结算全统一。
use crate::{
    extensions::{ExtensionProjection, register_extension},
    script_directives::{
        compact_spill_item, extract_image, normalize_bash_ptc_value, parse_ptc_directives,
    },
    script_engine::{self, EngineInput, EngineReply},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use ziagent_core::{
    conversation::Author,
    effect::{Answered, EffectId, ExecutionRef},
    execution::ArtifactRef,
    message::{MimeType, ToolCall, ToolFunction, ToolName, ToolResultContent},
    tool::{Scope, ToolExecutionError, ToolOutput, ToolResult, Touches},
};
use ziagent_runtime::prelude::*;

pub const DESCRIPTION: &str = "Bulk programmatic orchestrator in embedded JS for dozens-to-hundreds of targets. Hard rule: NEVER use ptc for 1-12 calls — not 3 reads, not 3 commands, not 8 searches. When there are about 10-12 or fewer independent calls whose results you must read directly into context (e.g. 4 searches + 4 reads = 8 native calls in one turn), call the native tools directly in ONE turn — a script adds a layer, keeps results in JS memory, and loses numbered lines. Reach for ptc only when (a) fanning out over more than a dozen enumerable targets (dozens-hundreds of files/items via mapLimit(items, item => tools.X(...), 32)) or an unknown-size list (count inside the script, then loop), (b) filtering, aggregation or computation must happen in JS before returning (counts, dedup, top-k, extracted fields), or (c) a multi-stage dependent pipeline or a compiled skill. NEVER wrap a single call in ptc - call the tool directly instead (only invoking a compiled skill via skills.<name>() is exempt); wrapping exactly one tools.* call is flagged, and so is wrapping 2-10 plain read/search calls that should have been native calls. Runtime: Promise.all, mapLimit(items, item => tools.X(...), 32), batch(items, size, item => ...), chain([...]) DAGs, skills.<name>(args), Object.keys(skills), Object.keys(tools), signatures() for compact discovery ([{name, required, return_shape}]). max_inflight (default 16, max 64; 32 for 100+ calls) caps concurrency, NOT total calls. tools.* call the same registry as native tools; nested results stay in JS memory - only text()/notify()/image()/return reach the model. tools.read returns numbered lines (same as native read); tools.readRaw/readJson are sugar over read(raw=true) that strip line numbers (up to 256 KiB / 16384 lines) - use readRaw only for JS-side scanning, and tools.read whenever you must actually see the numbered lines; tools.bashSafe resolves non-zero exits into {ok, exit_code, output} instead of throwing (plain tools.bash throws on non-zero exit). Other helpers: tools.safeFetch, tools.fetchJson, tools.readArtifact / tools.readArtifactText ({ok, ref, text, bytes, truncated, error} up to 512 KiB), tools.checkpoint(state). Return a designed result: a compact summary plus the evidence excerpts you must reason over. Scan tasks return {n, ok, errors:[first 3]} plus hit lines with path:line and context; comprehension tasks return the actual numbered slices (counts alone are not reading; never claim you read something you did not emit via text()/return); execution tasks return per-item outcomes. Keep returned evidence within output_limit_bytes (default 128 KiB, max 256 KiB): emit each excerpt with text('== path:lines ==\\n' + slice) - outputs over budget are head/tail-cut with a notice, and text emitted after the cap is log-only (it lands in the script result artifact, not in your context). Results larger than max(48 KiB, output_limit_bytes + 16 KiB) spill to the script result artifact and are previewed by 1-2 head/tail items only; when that happens, read the blob ref directly with native read(blob: <uri>) or refine the script instead of re-running it. Parameter names in JS callbacks must avoid fn/event/args/tool (host-wrapper reserved; use item/path/id) - redefining them throws SyntaxError for the whole script. Use allSettled semantics for fallible parallel work (Promise.all drops successful siblings on first failure). Repo-sweep pattern: enumerate with tools.search({files:true, path}), match with mapLimit(..., 32), read only matching slices with tools.read({path, offset, limit}), return distilled evidence - never stop to ask the model between mechanical phases. Mutation batches: parallelize edits only across DIFFERENT files; same-file edits must be sequential (one edit call with multiple edits[] entries, or awaited one-by-one; the host serializes same-path programmatic calls in submission order as a safety net). Use Promise.allSettled for mutation batches and report per-file outcomes; a failed edit leaves earlier edits applied, so re-read changed files to verify before finishing. Template (batch read + echo): const files=[...]; const parts = await mapLimit(files, item => tools.read({path:item, limit:120}), 8); for (let i=0;i<files.length;i++) text('== '+files[i]+' ==\\n'+parts[i]); return {n:files.length}; Search template: await mapLimit(queries, q => tools.search({pattern:q, path}), 8) and return the first hit per query. Write to DIFFERENT files: await mapLimit(items, item => tools.write({path:item.path, content:item.content}), 8). Verify: tools.verify({checks:[...up to 16]}) in one call. Deferred tools (web_search/web_fetch/vcs/code_nav/memory/artifact/verify/schedules/desktop_screenshot/evolve/...) auto-activate when called inside a batch script, but for a one-off call prefer tool_search(action='load', name=...) and then call the tool directly yourself; to read a spilled artifact prefer native read(blob: ref). Long/background scripts: action=status/wait/cancel with script_id; cancel takes effect at the next queued-call boundary and already-applied mutations are NOT rolled back - re-read to verify after cancelling. Dry-run: dry_run:true records the call list (name/label/arguments) without executing tools. Foreground runs auto-detach after 60 s with a detached:true partial result (script_id inside) and keep running in background. intent_summary is required on execute only (full rule in system prompt); inner tools.* calls are exempt.";

const MAX_IMAGE_BYTES: usize = 12 * 1024 * 1024;
const MAX_IMAGES: usize = 8;
const MAX_LEDGER_RECORDS: usize = 16;
const MAX_LEDGER_SUB_ARTIFACTS: usize = 16;
const PTC_ARTIFACT_SPILL_BYTES: usize = 48 * 1024;
/// Upper bound for a ptc result kept inline by the runtime (output_limit_bytes max 256 KiB + envelope).
const PTC_RESULT_INLINE_CEILING: usize = 320 * 1024;

/// `ptc` 结果溢写阈值：默认 48 KiB，但脚本一旦把输出预算调大（`output_limit_bytes`），
/// 阈值同步放宽到「预算 + 16 KiB 信封」，否则模型在预算内 echo 的 numbered 摘抄会被
/// 48 KiB 硬阈值换成 400 字预览，读进去的原文等于白读。
fn ptc_spill_budget(output_limit: usize) -> usize {
    PTC_ARTIFACT_SPILL_BYTES.max(output_limit.saturating_add(16 * 1024))
}

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScriptArgs {
    /// Action: execute (default), status, wait, or cancel.
    #[serde(default = "execute")]
    pub action: String,
    pub code: Option<String>,
    pub script_id: Option<String>,
    /// Resume a prior script: its last checkpoint (tools.checkpoint state or host auto-cursor) is injected as globalThis.__RESUME__.
    #[serde(default)]
    pub resume_script_id: Option<String>,
    #[serde(default)]
    pub inputs: Value,
    #[serde(default)]
    pub background: bool,
    /// Dry-run oracle: record the tool call list (name/label/arguments) without executing any tool.
    #[serde(default)]
    pub dry_run: bool,
    /// Execution timeout in ms (1..=3600000, default 120000).
    #[serde(default = "timeout")]
    #[schemars(range(min = 1, max = 3_600_000))]
    pub timeout_ms: u64,
    /// Max concurrent in-flight tool calls (1..=64, default 16). Controls concurrency only, NOT total tool calls; use mapLimit/batch for 100-300+ calls.
    #[serde(default = "parallel")]
    #[schemars(range(min = 1, max = 64))]
    pub max_inflight: usize,
    /// QuickJS heap limit in bytes (1 MiB..=64 MiB, default 4 MiB).
    #[serde(default = "memory")]
    #[schemars(range(min = 1_048_576, max = 67_108_864))]
    pub memory_limit_bytes: usize,
    /// Output cap in bytes (1024..=262144, default 131072).
    #[serde(default = "output")]
    #[schemars(range(min = 1024, max = 262_144))]
    pub output_limit_bytes: usize,
    #[serde(default = "wait_time")]
    #[schemars(range(min = 0, max = 30_000))]
    pub wait_ms: u64,
}
fn execute() -> String {
    "execute".into()
}
fn timeout() -> u64 {
    120_000
}
fn parallel() -> usize {
    16
}
fn memory() -> usize {
    4 * 1024 * 1024
}
fn output() -> usize {
    128 * 1024
}
fn wait_time() -> u64 {
    1000
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ScriptRecord {
    pub id: String,
    pub status: String,
    pub calls: u64,
    pub failed_calls: u64,
    /// bashSafe 等已在脚本内捕获的结构化失败（ok=false），与未处理失败分账。
    #[serde(default)]
    pub handled_failures: u64,
    /// 已完成子调用数（与派发计数 calls 分账：calls 含在途或被取消的那一发）。
    #[serde(default)]
    pub completed_calls: u64,
    /// 脚本通过 tools.checkpoint(state) 主动存的恢复状态（最后一份，<=256KiB），超时/取消时随记录回显供手动续跑。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checkpoint: Option<Value>,
    /// 成功子调用摘要（失败脚本顶层回显，免两跳工件考古）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub partial_results: Vec<Value>,
    /// Per-tool runtime execution counts (real executions, incl. loop iterations) for honest progress display.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub tool_counts: std::collections::BTreeMap<String, u64>,
    /// PTC 内部编辑/写入的改动文件（按路径合并），供活动行归集呈现，不再绕行到回合末尾单独出现。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_changes: Vec<ziagent_core::tool::FileChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ArtifactRef>,
    pub result: Option<ArtifactRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sub_artifacts: Vec<ArtifactRef>,
    /// 已实际回显给模型的文本字节数（emit 通道，含裁剪后保留部分）。
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub echoed_bytes: u64,
    /// emit 超预算被头尾裁剪掉的中间字节数。
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub cut_bytes: u64,
    /// 输出预算耗尽后只落盘（未进上下文）的 emit 条数。
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub text_after_cap: u64,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScriptProgressView {
    pub id: String,
    pub status: String,
    pub calls: u64,
    pub failed_calls: u64,
    #[serde(default)]
    pub completed_calls: u64,
    pub inflight: usize,
    #[serde(default)]
    pub active_tools: Vec<String>,
    pub elapsed_ms: u64,
    #[serde(default)]
    pub recent_output: Vec<String>,
    #[serde(default)]
    pub result: Option<ArtifactRef>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct ScriptLedger(pub BTreeMap<String, ScriptRecord>);

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct ScriptKvStore(pub BTreeMap<String, Value>);

struct PendingCall {
    effect_id: EffectId,
    id: u64,
    name: String,
    /// 调用标签（file_path/path/command/pattern/description 首个字符串字段，截 80 字），供失败回显与账本溯源。
    label: String,
    /// 文件类调用的规范化路径键（同路径串行化用）；非文件工具为空。
    paths: Vec<String>,
    is_write: bool,
}

struct ScriptWaiter {
    effect_id: EffectId,
    deadline: Instant,
    timer: Option<tokio::task::AbortHandle>,
}

impl Drop for ScriptWaiter {
    fn drop(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.abort();
        }
    }
}

struct Run {
    agent: Entity,
    parent_effect: EffectId,
    record: ScriptRecord,
    started_at: Instant,
    events: Mutex<Receiver<Value>>,
    replies: Mutex<Sender<EngineReply>>,
    cancel: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    cancelled: bool,
    suppressed_by_stop: bool,
    stop_reason: Option<String>,
    thread: Option<JoinHandle<Result<(), String>>>,
    calls: Vec<PendingCall>,
    /// 因同路径冲突被挂起待提交的调用事件（按提交顺序泵入）。
    held_events: Vec<Value>,
    foreground: Option<EffectId>,
    /// 前台已自动脱离（部分结果已送、只送一次）。
    detached_notified: bool,
    waiters: Vec<ScriptWaiter>,
    output: Vec<Value>,
    delivered_output: usize,
    images: Vec<ToolResultContent>,
    image_bytes: usize,
    output_bytes: usize,
    output_limit: usize,
    output_truncated: bool,
    failure: Option<String>,
    inherited: Option<ExecutionRef>,
    delivered: bool,
    pending_wake: bool,
    pending_store: Option<BTreeMap<String, Value>>,
    /// 超出输出预算后只落盘、不进上下文的 emit 事件（终局并入结果产物，不丢弃）。
    log_only_output: Vec<Value>,
    log_only_bytes: usize,
    /// 只落盘总量超过上限后被真正丢弃的字节数（仅计数）。
    dropped_log_only_bytes: u64,
    /// partial_results 超过账本上限后溢出的条目（终局并入产物，不静默丢弃）。
    dropped_partials: Vec<Value>,
    dry_run: bool,
    dry_calls: Vec<Value>,
}

#[derive(Default)]
pub struct ScriptRuns(BTreeMap<String, Run>);

impl ScriptRuns {
    pub(crate) fn live_records_for(&self, agent: Entity) -> Vec<ScriptRecord> {
        self.0
            .values()
            .filter(|r| r.agent == agent)
            .map(|r| r.record.clone())
            .collect()
    }
}

impl Run {
    fn cancel_engine(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Ok(tx) = self.replies.lock() {
            let _ = tx.send(EngineReply {
                id: 0,
                ok: false,
                value: Value::Null,
                all_tools: None,
            });
        }
    }

    fn send_reply(&self, reply: EngineReply) {
        if let Ok(tx) = self.replies.lock() {
            let _ = tx.send(reply);
        }
    }

    fn reply_error(&mut self, id: u64, msg: &str) {
        self.send_reply(EngineReply {
            id,
            ok: false,
            value: json!(msg),
            all_tools: None,
        });
        self.record.failed_calls += 1;
    }

    fn stop_with(&mut self, reason: &str, suppress_wake: bool) {
        self.cancelled = true;
        if suppress_wake {
            self.suppressed_by_stop = true;
            self.pending_wake = false;
        }
        self.stop_reason.get_or_insert_with(|| reason.into());
        self.cancel_engine();
    }
}

impl Drop for ScriptRuns {
    fn drop(&mut self) {
        for run in self.0.values_mut() {
            run.cancel_engine();
        }
        for run in self.0.values_mut() {
            if let Some(thread) = run.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

pub fn install(rt: &mut Runtime) {
    rt.store.init_resource::<ScriptRuns>();
    rt.store.register_saved_component::<ScriptLedger>(
        "ziagent_harness::scripts::ScriptLedger",
        ForkRule::Never,
    );
    rt.store.register_saved_component::<ScriptKvStore>(
        "ziagent_harness::scripts::ScriptKvStore",
        ForkRule::Copy,
    );
    rt.tools.register_stateful(
        "ptc",
        DESCRIPTION,
        ToolOptions {
            footprint: Some(Touches::Reads(Scope::Paths(vec![]))),
            is_orchestrator: true,
            inline_threshold: Some(PTC_RESULT_INLINE_CEILING),
            metadata: Some(ToolMetadata {
                source: "ziagent.scripts".into(),
                side_effect_scope: "runtime_control".into(),
                concurrency_safe: true,
                backgrounding: true,
                ..Default::default()
            }),
            ..Default::default()
        },
        start,
    );
    rt.hooks.on_reconcile(mark_interrupted);
    rt.hooks.on_pre_tick(poll);
    rt.hooks.on_stop(stop);
    rt.hooks.on_shutdown(shutdown);
    register_extension(
        rt,
        "ziagent.scripts",
        ExtensionProjection {
            background_work: |rt| {
                rt.store
                    .resource::<ScriptRuns>()
                    .0
                    .values()
                    .any(|r| r.record.status == "running" || r.pending_wake)
            },
        },
    );
}

pub(crate) fn progress_views(rt: &Runtime, agent: Entity) -> Vec<ScriptProgressView> {
    let runs = rt.store.resource::<ScriptRuns>();
    let Some(ledger) = rt.store.get::<ScriptLedger>(agent) else {
        return Vec::new();
    };
    ledger
        .0
        .values()
        .map(|record| {
            if let Some(run) = runs.0.get(&record.id) {
                let mut active_tools: Vec<String> =
                    run.calls.iter().map(|c| c.name.clone()).collect();
                active_tools.sort();
                active_tools.dedup();
                let recent_output = run
                    .output
                    .iter()
                    .rev()
                    .filter_map(preview_entry)
                    .take(3)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                ScriptProgressView {
                    id: record.id.clone(),
                    status: record.status.clone(),
                    calls: record.calls,
                    failed_calls: record.failed_calls,
                    completed_calls: record.completed_calls,
                    inflight: run.calls.len(),
                    active_tools,
                    elapsed_ms: run.started_at.elapsed().as_millis() as u64,
                    recent_output,
                    result: record.result.clone(),
                    error: record.error.clone(),
                }
            } else {
                ScriptProgressView {
                    id: record.id.clone(),
                    status: record.status.clone(),
                    calls: record.calls,
                    failed_calls: record.failed_calls,
                    completed_calls: record.completed_calls,
                    inflight: 0,
                    active_tools: Vec::new(),
                    elapsed_ms: 0,
                    recent_output: Vec::new(),
                    result: record.result.clone(),
                    error: record.error.clone(),
                }
            }
        })
        .collect()
}

fn preview_entry(entry: &Value) -> Option<String> {
    let kind = entry["kind"].as_str()?;
    match kind {
        "image" => Some(format!(
            "[image {}]",
            entry["media_type"].as_str().unwrap_or("image")
        )),
        "notify" | "text" => {
            let val = &entry["value"];
            let text = match val {
                Value::String(s) => s.clone(),
                Value::Null => "null".into(),
                other => other.to_string(),
            };
            let line = text.lines().next().unwrap_or_default().trim();
            (!line.is_empty()).then(|| {
                let shown: String = line.chars().take(120).collect();
                if kind == "notify" {
                    format!("! {shown}")
                } else {
                    shown
                }
            })
        }
        _ => None,
    }
}

fn build_tool_result(
    value: Value,
    images: Vec<ToolResultContent>,
    error: Option<String>,
    cancelled: bool,
) -> ToolResult {
    let output = if images.is_empty() {
        ToolOutput::json(value)
    } else {
        let mut blocks = Vec::with_capacity(1 + images.len());
        blocks.push(ToolResultContent::json(value));
        blocks.extend(images);
        ToolOutput::content(blocks).unwrap_or_else(|_| ToolOutput::text("script output"))
    };
    match error {
        Some(e) if cancelled => {
            ToolResult::failed(ToolExecutionError::cancelled(e)).with_output(output)
        }
        Some(e) => ToolResult::failed(ToolExecutionError::other(e)).with_output(output),
        None => ToolResult::success(output),
    }
}

fn answer(
    rt: &mut Runtime,
    call: EffectId,
    value: Value,
    images: Vec<ToolResultContent>,
    error: Option<String>,
    cancelled: bool,
) {
    let result = build_tool_result(value, images, error, cancelled);
    rt.complete_pending_call(call, Ok(Answered::ToolResult { result }), None);
}

fn put(rt: &Runtime, value: &Value, media: &str) -> Result<ArtifactRef, String> {
    let store = rt.store.resource::<SessionStore>();
    ziagent_memory::put_artifact(
        &*store.0,
        &serde_json::to_vec(value).map_err(|e| e.to_string())?,
        media,
    )
    .map_err(|e| e.to_string())
}

fn belongs(rt: &Runtime, mut agent: Entity, target: Entity) -> bool {
    loop {
        if agent == target {
            return true;
        }
        match rt.store.get::<SpawnedBy>(agent) {
            Some(parent) => agent = parent.parent(),
            None => return false,
        }
    }
}

pub fn busy_for(rt: &Runtime, agent: Entity) -> bool {
    rt.store.get_resource::<ScriptRuns>().is_some_and(|runs| {
        runs.0.values().any(|r| {
            (r.record.status == "running" || r.pending_wake) && belongs(rt, r.agent, agent)
        })
    })
}

fn running_view(run: &mut Run) -> Value {
    let mut active_tools: Vec<String> = run.calls.iter().map(|c| c.name.clone()).collect();
    active_tools.sort();
    active_tools.dedup();
    let delta = run.output[run.delivered_output..].to_vec();
    run.delivered_output = run.output.len();
    json!({
        "script": run.record,
        "elapsed_ms": run.started_at.elapsed().as_millis() as u64,
        "inflight": run.calls.len(),
        "active_tools": active_tools,
        "output": delta,
    })
}

fn trim_ledger(ledger: &mut ScriptLedger) {
    if ledger.0.len() <= MAX_LEDGER_RECORDS {
        return;
    }
    let removable: Vec<String> = ledger
        .0
        .iter()
        .filter(|(_, r)| r.status != "running")
        .map(|(id, _)| id.clone())
        .take(ledger.0.len() - MAX_LEDGER_RECORDS)
        .collect();
    for id in removable {
        ledger.0.remove(&id);
    }
}

fn start(
    rt: &mut Runtime,
    event: StatefulCall,
    mut args: ScriptArgs,
) -> Result<StatefulReply, ziagent_core::error::ErrorReport> {
    let result = (|| -> Result<Option<Value>, String> {
        if args.action != "execute" {
            let id = args.script_id.as_deref().ok_or("script_id is required")?;
            let saved = rt
                .store
                .get::<ScriptLedger>(event.agent)
                .and_then(|l| l.0.get(id))
                .cloned()
                .ok_or("script not found on this agent")?;
            match args.action.as_str() {
                "cancel" => {
                    let record_snap = if let Some(run) =
                        rt.store.resource_mut::<ScriptRuns>().0.get_mut(id)
                    {
                        run.cancelled = true;
                        run.suppressed_by_stop = true;
                        run.pending_wake = false;
                        run.stop_reason = Some("script cancelled".into());
                        run.cancel_engine();
                        let deadline = Instant::now() + Duration::from_millis(150);
                        while !run.finished.load(Ordering::Acquire) && Instant::now() < deadline {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        if run.record.status == "running" {
                            run.record.status = "cancelled".into();
                            if run.record.error.is_none() {
                                run.record.error = Some("script cancelled".into());
                            }
                        }
                        Some(run.record.clone())
                    } else {
                        None
                    };
                    if let Some(rec) = record_snap {
                        if let Some(ledger) = rt.store.get_mut::<ScriptLedger>(event.agent)
                            && let Some(entry) = ledger.0.get_mut(id)
                        {
                            entry.status = rec.status.clone();
                            if entry.error.is_none() {
                                entry.error = rec.error.clone();
                            }
                        }
                        return Ok(Some(json!(rec)));
                    }
                    return Ok(Some(json!(saved)));
                }
                "status" => {
                    if let Some(run) = rt.store.resource_mut::<ScriptRuns>().0.get_mut(id) {
                        if run.record.status == "running" {
                            return Ok(Some(running_view(run)));
                        }
                        run.delivered = true;
                        run.pending_wake = false;
                    }
                    return Ok(Some(snapshot(rt, event.agent, id)?));
                }
                "wait" => {
                    if !(0..=30_000).contains(&args.wait_ms) {
                        return Err("wait_ms must be between 0 and 30000".into());
                    }
                    let is_running = saved.status == "running"
                        && rt
                            .store
                            .resource::<ScriptRuns>()
                            .0
                            .get(id)
                            .is_some_and(|r| r.record.status == "running");
                    if is_running {
                        if args.wait_ms == 0 {
                            let run = rt.store.resource_mut::<ScriptRuns>().0.get_mut(id).unwrap();
                            return Ok(Some(running_view(run)));
                        }
                        let delay = Duration::from_millis(args.wait_ms);
                        let timer = rt.schedule_wake(delay);
                        if let Some(run) = rt.store.resource_mut::<ScriptRuns>().0.get_mut(id)
                            && run.record.status == "running"
                        {
                            run.waiters.push(ScriptWaiter {
                                effect_id: event.effect_id,
                                deadline: Instant::now() + delay,
                                timer: Some(timer),
                            });
                            return Ok(None);
                        }
                        timer.abort();
                    }
                    if let Some(run) = rt.store.resource_mut::<ScriptRuns>().0.get_mut(id) {
                        run.delivered = true;
                        run.pending_wake = false;
                    }
                    return Ok(Some(snapshot(rt, event.agent, id)?));
                }
                _ => return Err("action must be execute, status, wait, or cancel".into()),
            }
        }
        // Prevent recursive ptc execution; status/wait on existing runs are allowed.
        if rt.programmatic.contains_key(&event.effect_id) {
            return Err("cannot execute ptc recursively; organize calls with functions/loops in one script".into());
        }
        let raw_code = args
            .code
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or("execute requires code")?
            .to_owned();
        let code = parse_ptc_directives(
            &raw_code,
            &mut args.inputs,
            &mut args.background,
            &mut args.timeout_ms,
            &mut args.max_inflight,
            &mut args.memory_limit_bytes,
            &mut args.output_limit_bytes,
        )?;
        let inputs_len = args.inputs.to_string().len();
        if code.len() + inputs_len > 256 * 1024 {
            return Err("code + inputs exceed 256 KiB".into());
        }
        if !(1..=64).contains(&args.max_inflight)
            || !(1_048_576..=67_108_864).contains(&args.memory_limit_bytes)
            || !(1024..=262_144).contains(&args.output_limit_bytes)
            || !(1..=3_600_000).contains(&args.timeout_ms)
        {
            return Err("script budget parameters out of schema range (max_inflight 1..=64, memory_limit_bytes 1MiB..=64MiB, output_limit_bytes 1024..=262144)".into());
        }
        let resume_value = match args.resume_script_id.as_deref() {
            Some(rid) => {
                let cp = rt
                    .store
                    .resource::<ScriptRuns>()
                    .0
                    .get(rid)
                    .and_then(|r| r.record.last_checkpoint.clone())
                    .ok_or_else(|| format!("resume_script_id {rid}: no checkpoint found (unknown script id, or it never reached a checkpoint)"))?;
                Some(cp)
            }
            None => None,
        };
        if rt
            .store
            .resource::<ScriptRuns>()
            .0
            .values()
            .filter(|r| r.record.status == "running")
            .count()
            >= 8
        {
            return Err("at most 8 scripts may run concurrently; wait or cancel an existing script".into());
        }
        let source = if args.background || raw_code.len() + inputs_len > PTC_ARTIFACT_SPILL_BYTES {
            Some(put(
                rt,
                &json!({"code": raw_code, "inputs": args.inputs}),
                "application/vnd.ziagent.program+json",
            )?)
        } else {
            None
        };
        let id = format!(
            "script-{}-{}",
            rt.store.resource::<RuntimeInstance>().0,
            event.effect_id.as_u64()
        );
        let record = ScriptRecord {
            id: id.clone(),
            status: "running".into(),
            calls: 0,
            failed_calls: 0,
            handled_failures: 0,
            completed_calls: 0,
            last_checkpoint: None,
            partial_results: Vec::new(),
            tool_counts: Default::default(),
            file_changes: Vec::new(),
            source,
            result: None,
            sub_artifacts: Vec::new(),
            echoed_bytes: 0,
            cut_bytes: 0,
            text_after_cap: 0,
            error: None,
        };
        let all_tools = snapshot_all_tools(rt, event.agent);
        let store_val = rt
            .store
            .get::<ScriptKvStore>(event.agent)
            .map(|s| json!(s.0))
            .unwrap_or_else(|| json!({}));
        let (send, events) = mpsc::sync_channel(256);
        let (replies, receive) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stopped = cancel.clone();
        let finished = Arc::new(AtomicBool::new(false));
        let finished_flag = finished.clone();
        let compiled_skills = {
            let ws = rt
                .store
                .get_resource::<crate::extensions::RuntimePaths>()
                .map(|p| p.workspace.clone());
            if let Some(ws) = ws {
                let bot_dir = rt
                    .store
                    .get::<crate::agents::BotIdentity>(event.agent)
                    .and_then(|ident| {
                        crate::agents::bot_folder_in_rt(rt, &ident.scope, &ident.name).ok()
                    })
                    .or_else(|| {
                        rt.store
                            .get::<crate::agents::AgentTask>(event.agent)
                            .and_then(|t| {
                                let name = t.bot_name.as_deref()?;
                                let scope = if t.bot_scope.is_empty() {
                                    "project"
                                } else {
                                    t.bot_scope.as_str()
                                };
                                crate::agents::bot_folder_in_rt(rt, scope, name).ok()
                            })
                    });
                Value::Array(crate::evolution::collect_compiled_ptc_skills(
                    &ws,
                    bot_dir.as_deref(),
                ))
            } else {
                json!([])
            }
        };
        let input = EngineInput {
            code,
            inputs: args.inputs.clone(),
            all_tools,
            compiled_skills,
            store: store_val,
            resume: resume_value,
            parallel: args.max_inflight,
            memory_bytes: args.memory_limit_bytes,
            timeout: Duration::from_millis(args.timeout_ms),
        };
        let wake = rt.wake.clone();
        let thread = std::thread::Builder::new()
            .name("ziagent-js".into())
            .stack_size(1024 * 1024)
            .spawn(move || {
                let result = script_engine::run(input, stopped, send, receive, wake.clone());
                // 先置位完成原子标志再唤醒宿主，彻底消除 `JoinHandle::is_finished()` 竞态导致的 1s 空等。
                finished_flag.store(true, Ordering::Release);
                wake.notify();
                result
            })
            .map_err(|e| e.to_string())?;
        if !rt.store.has::<ScriptLedger>(event.agent) {
            rt.store.insert(event.agent, ScriptLedger::default());
        }
        {
            let ledger = rt.store.get_mut::<ScriptLedger>(event.agent).unwrap();
            ledger.0.insert(id.clone(), record.clone());
            trim_ledger(ledger);
        }
        rt.store.resource_mut::<ScriptRuns>().0.insert(
            id.clone(),
            Run {
                agent: event.agent,
                parent_effect: event.effect_id,
                record: record.clone(),
                started_at: Instant::now(),
                events: Mutex::new(events),
                replies: Mutex::new(replies),
                cancel,
                finished,
                cancelled: false,
                suppressed_by_stop: false,
                stop_reason: None,
                thread: Some(thread),
                calls: vec![],
                held_events: vec![],
                foreground: (!args.background).then_some(event.effect_id),
                detached_notified: false,
                waiters: vec![],
                output: vec![],
                delivered_output: 0,
                images: vec![],
                image_bytes: 0,
                output_bytes: 0,
                output_limit: args.output_limit_bytes,
                output_truncated: false,
                failure: None,
                inherited: event.execution_ref.clone(),
                delivered: false,
                pending_wake: false,
                pending_store: None,
                log_only_output: vec![],
                log_only_bytes: 0,
                dropped_log_only_bytes: 0,
                dropped_partials: vec![],
                dry_run: args.dry_run,
                dry_calls: vec![],
            },
        );
        Ok(args.background.then_some(json!(record)))
    })();
    match result {
        Ok(Some(value)) => Ok(StatefulReply::Immediate(build_tool_result(
            value,
            vec![],
            None,
            false,
        ))),
        Ok(None) => Ok(StatefulReply::Pending),
        Err(e) => Ok(StatefulReply::Immediate(build_tool_result(
            json!({"error": e}),
            vec![],
            Some(e),
            false,
        ))),
    }
}

fn snapshot(rt: &Runtime, agent: Entity, id: &str) -> Result<Value, String> {
    let record = rt
        .store
        .get::<ScriptLedger>(agent)
        .and_then(|l| l.0.get(id))
        .ok_or("script not found")?;
    if let Some(reference) = &record.result {
        let store = rt.store.resource::<SessionStore>();
        let bytes =
            ziagent_memory::read_artifact(&*store.0, reference).map_err(|e| e.to_string())?;
        serde_json::from_slice(&bytes).map_err(|e| e.to_string())
    } else {
        Ok(json!(record))
    }
}

fn stop(rt: &mut Runtime, target: Entity) {
    let mut to_cancel_calls = Vec::new();
    let ids: Vec<String> = rt
        .store
        .resource::<ScriptRuns>()
        .0
        .iter()
        .filter(|(_, r)| belongs(rt, r.agent, target))
        .map(|(id, _)| id.clone())
        .collect();
    for id in ids {
        let ledger_update = if let Some(run) = rt.store.resource_mut::<ScriptRuns>().0.get_mut(&id) {
            run.stop_with("script stopped with task", true);
            for pending in &run.calls {
                to_cancel_calls.push(pending.effect_id);
            }
            for pending in std::mem::take(&mut run.calls) {
                run.reply_error(pending.id, "script stopped; operation aborted");
            }
            run.record.status = "cancelled".into();
            run.record.error = run.stop_reason.clone();
            let mut persisted = run.record.clone();
            persisted.sub_artifacts.truncate(MAX_LEDGER_SUB_ARTIFACTS);
            Some((run.agent, persisted))
        } else {
            None
        };
        if let Some((agent, persisted)) = ledger_update
            && let Some(ledger) = rt.store.get_mut::<ScriptLedger>(agent)
        {
            ledger.0.insert(id.clone(), persisted);
            trim_ledger(ledger);
        }
    }
    for effect_id in to_cancel_calls {
        rt.cancel_programmatic_call(effect_id);
    }
}

fn shutdown(rt: &mut Runtime) {
    let mut runs = std::mem::take(&mut rt.store.resource_mut::<ScriptRuns>().0);
    let was_cancelled: BTreeMap<String, bool> = runs
        .iter()
        .map(|(id, run)| (id.clone(), run.cancelled))
        .collect();
    for run in runs.values_mut() {
        run.stop_with("host shutdown", true);
    }
    let deadline = Instant::now() + Duration::from_millis(300);
    for (id, run) in &mut runs {
        for pending in &run.calls {
            rt.cancel_programmatic_call(pending.effect_id);
        }
        while run.thread.as_ref().is_some_and(|t| !t.is_finished()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        let finished = run.thread.as_ref().is_some_and(|t| t.is_finished());
        if finished && let Some(thread) = run.thread.take() {
            let _ = thread.join();
        }
        let status = if was_cancelled.get(id).copied().unwrap_or(false) && finished {
            "cancelled"
        } else {
            "interrupted"
        };
        run.record.status = status.into();
        run.record.error = run.stop_reason.clone();
        if let Some(ledger) = rt.store.get_mut::<ScriptLedger>(run.agent) {
            let mut persisted = run.record.clone();
            persisted.sub_artifacts.truncate(MAX_LEDGER_SUB_ARTIFACTS);
            ledger.0.insert(id.clone(), persisted);
            trim_ledger(ledger);
        }
    }
    rt.store.resource_mut::<ScriptRuns>().0 = runs;
}

fn call_still_active(rt: &Runtime, agent: Entity, call: EffectId) -> bool {
    rt.turns.get(&agent).is_some_and(|t| {
        t.tool_slots
            .iter()
            .any(|s| s.effect_id == call && !s.settled)
    }) || rt.programmatic.get(&call).is_some_and(|p| !p.settled)
}

/// 前台脚本跑满该时长仍未交付则自动脱离为后台（本轮以部分结果放行，不再冻结对话）。
const AUTO_DETACH_MS: u64 = 60_000;

fn poll(rt: &mut Runtime) {
    if rt.store.resource::<ScriptRuns>().0.is_empty() {
        return;
    }
    let mut runs = std::mem::take(&mut rt.store.resource_mut::<ScriptRuns>().0);
    let mut wake_needed = false;
    let mut pending_deliveries: Vec<(Entity, String, String)> = Vec::new();
    for (id, run) in &mut runs {
        if !rt.store.has::<Agent>(run.agent) {
            run.stop_with("agent ended", true);
        }
        if let Some(call) = run.foreground
            && !call_still_active(rt, run.agent, call)
        {
            run.stop_with("parent call stopped", false);
        }
        if run.record.status == "running" {
            wake_needed |= drain_script_events(rt, id, run, 512);
            // 前台自动脱离：超阈值未交付则把本轮以部分结果放行，脚本继续后台跑；收尾走后台通知路径。
            if !run.detached_notified
                && run.foreground.is_some()
                && run.started_at.elapsed().as_millis() as u64 >= AUTO_DETACH_MS
            {
                run.detached_notified = true;
                if let Some(call) = run.foreground.take() {
                    let elapsed_ms = run.started_at.elapsed().as_millis() as u64;
                    answer(
                        rt,
                        call,
                        json!({
                            "detached": true,
                            "script_id": run.record.id.clone(),
                            "status": "running",
                            "completed_calls": run.record.completed_calls,
                            "calls": run.record.calls,
                            "elapsed_ms": elapsed_ms,
                            "hint": "script continues in background; poll ptc action=status/wait with this script_id for progress and the final result",
                        }),
                        Vec::new(),
                        None,
                        false,
                    );
                }
            }
            let mut waiting = Vec::new();
            for pending in std::mem::take(&mut run.calls) {
                if let Some((outcome, facts)) = rt.take_programmatic_outcome(pending.effect_id) {
                    let machine_val = facts
                        .as_ref()
                        .and_then(|f| f.get::<ziagent_core::tool::MachineValue>().ok().flatten())
                        .map(|m| m.0);
                    if let Some(ref_val) = facts.as_ref().and_then(|f| f.get::<ArtifactRef>().ok().flatten())
                        && run.record.sub_artifacts.len() < 64
                        && !run.record.sub_artifacts.contains(&ref_val)
                    {
                        run.record.sub_artifacts.push(ref_val);
                    }
                    if let Some(changes_fact) = facts.as_ref().and_then(|f| f.get::<ziagent_core::tool::FilesChanged>().ok().flatten()) {
                        use ziagent_core::tool::ChangeKind;
                        for fc in changes_fact.0 {
                            let existing_idx = run.record.file_changes.iter().position(|c| c.path == fc.path);
                            match existing_idx {
                                Some(idx) => {
                                    let existing = &mut run.record.file_changes[idx];
                                    existing.added += fc.added;
                                    existing.removed += fc.removed;
                                    let deleted = matches!(existing.kind, ChangeKind::Deleted) || matches!(fc.kind, ChangeKind::Deleted);
                                    let created = matches!(existing.kind, ChangeKind::Created) || matches!(fc.kind, ChangeKind::Created);
                                    existing.kind = if deleted {
                                        ChangeKind::Deleted
                                    } else if created {
                                        ChangeKind::Created
                                    } else {
                                        ChangeKind::Modified
                                    };
                                    // v185: 同路径多次写入时只保留「最后一笔」的 hunks 与 after 终态——
                                    // 旧逻辑把每一笔中间 diff 全部攒进回执（取消探针里 1 行文件回执胀到 7KB）。
                                    // before_text/before 保留首笔，供终态 diff 的起点参照。
                                    existing.hunks = fc.hunks.clone();
                                    if fc.after.is_some() {
                                        existing.after = fc.after.clone();
                                    }
                                    if existing.before_text.is_none() {
                                        existing.before_text = fc.before_text;
                                        existing.before = fc.before;
                                    }
                                }
                                None => {
                                    if run.record.file_changes.len() < 64 {
                                        run.record.file_changes.push(fc);
                                    }
                                }
                            }
                        }
                    }
                    let result = match outcome {
                        Ok(Answered::ToolResult { result }) => result,
                        Err(err) => ToolResult::failed(ToolExecutionError::from(err)),
                        _ => ToolResult::failed(ToolExecutionError::other("tool did not produce a terminal result")),
                    };
                    let failed = !result.is_success() && !result.is_skipped();
                    let raw_value = if !failed && let Some(mv) = machine_val {
                        mv
                    } else {
                        result
                            .output()
                            .as_json()
                            .cloned()
                            .or_else(|| result.output().as_text().map(|s| json!(s)))
                            .unwrap_or_else(|| {
                                serde_json::to_value(result.output()).unwrap_or(Value::Null)
                            })
                    };
                    let value = if pending.name == "bash" {
                        normalize_bash_ptc_value(raw_value, failed)
                    } else {
                        raw_value
                    };
                    let handled = failed
                        && value.get("ok").and_then(Value::as_bool) == Some(false)
                        && value.get("exit_code").is_some();
                    if handled {
                        run.record.handled_failures += 1;
                    } else {
                        run.record.failed_calls += u64::from(failed);
                    }
                    let summary: String = if let Some(out) = value.get("output").and_then(Value::as_str) {
                        let code = value.get("exit_code").and_then(Value::as_i64);
                        match code {
                            Some(c) => format!("exit={c} {}", out.chars().take(140).collect::<String>()),
                            None => out.chars().take(160).collect(),
                        }
                    } else if let Some(err) = value.get("error").and_then(Value::as_str) {
                        format!("{}: {}", pending.name, err.chars().take(160).collect::<String>())
                    } else {
                        serde_json::to_string(&value).unwrap_or_default().chars().take(160).collect()
                    };
                    // v16: 失败调用也入 partial_results(ok=false)，顶层失败回显能直接看出哪一步死在哪个工具；
                    // 脚本内已捕获的 bashSafe 型失败标 handled=true，与未处理失败分账但不隐藏。
                    run.record.completed_calls += 1;
                    // 宿主自动存档点：脚本未主动 checkpoint 时，每 25 次完成存一份进度游标，超时/取消后至少知道跑到了哪。
                    if run.record.last_checkpoint.is_none() && run.record.completed_calls % 25 == 0 {
                        run.record.last_checkpoint = Some(json!({"auto": true, "completed_calls": run.record.completed_calls, "last_tool": pending.name.clone()}));
                    }
                    let value_bytes = serde_json::to_string(&value).map(|s| s.len()).unwrap_or(0);
                    run.record.partial_results.push(json!({
                        "tool": pending.name.clone(),
                        "label": pending.label.clone(),
                        "ok": !failed,
                        "handled": handled,
                        "bytes": value_bytes,
                        "summary": summary,
                    }));
                    if run.record.partial_results.len() > 50 {
                        let excess = run.record.partial_results.len() - 50;
                        let drained: Vec<Value> = run.record.partial_results.drain(..excess).collect();
                        // 溢出条目不再静默丢弃：进溢写账本，终局并入结果产物（总量封顶 4096 条）。
                        for item in drained {
                            if run.dropped_partials.len() < 4096 {
                                run.dropped_partials.push(item);
                            }
                        }
                    }
                    let all_tools = (pending.name == "tool_search" && !failed)
                        .then(|| snapshot_all_tools(rt, run.agent));
                    run.send_reply(EngineReply {
                        id: pending.id,
                        ok: !failed,
                        value,
                        all_tools,
                    });
                    wake_needed = true;
                } else if !rt.programmatic.contains_key(&pending.effect_id) {
                    run.reply_error(pending.id, "tool interrupted");
                    wake_needed = true;
                } else {
                    if run.cancel.load(Ordering::Relaxed) {
                        rt.cancel_programmatic_call(pending.effect_id);
                        run.reply_error(pending.id, "script stopped; operation aborted");
                        wake_needed = true;
                    } else {
                        waiting.push(pending);
                    }
                }
            }
            run.calls = waiting;
            // 冲突调用结算后立即再泵一轮，减少挂起调用的空转等待。
            if !run.held_events.is_empty() {
                wake_needed |= drain_script_events(rt, id, run, 512);
            }
            if (run.finished.load(Ordering::Acquire)
                || run.thread.as_ref().is_some_and(|t| t.is_finished()))
                && let Some(thread) = run.thread.take()
            {
                match thread.join() {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        if !run.cancelled {
                            run.failure.get_or_insert(e);
                        }
                    }
                    Err(_) => {
                        if !run.cancelled {
                            run.failure = Some("JS worker thread panicked".into());
                        }
                    }
                }
                wake_needed |= drain_script_events(rt, id, run, usize::MAX);
            }
            if run.thread.is_none() && run.calls.is_empty() {
                let (status, error, is_cancelled) = if run.cancelled {
                    (
                        "cancelled",
                        run.stop_reason
                            .clone()
                            .or_else(|| Some("script cancelled".into())),
                        true,
                    )
                } else if let Some(err) = run.failure.clone() {
                    ("failed", Some(err), false)
                } else {
                    ("completed", None, false)
                };
                run.record.status = status.into();
                run.record.error = error;
                if status == "completed"
                    && let Some(updated_store) = run.pending_store.take()
                {
                    if let Some(kv) = rt.store.get_mut::<ScriptKvStore>(run.agent) {
                        kv.0 = updated_store;
                    } else {
                        rt.store.insert(run.agent, ScriptKvStore(updated_store));
                    }
                }
                let is_background = run.foreground.is_none();
                let mut result = json!({"script": run.record, "output": run.output});
                // 白读防护：脚本跑了工具却什么都没回显（无 text()/return/image），结果只留在 JS 内存里，
                // 模型上下文里一个字都没有——必须明说，否则模型会以为已经读过这些文件。
                if run.record.calls > 0
                    && run.output.is_empty()
                    && run.record.echoed_bytes == 0
                    && !run.dry_run
                {
                    result["context_note"] = json!(
                        "No text()/notify()/return was emitted: the sub-call results stayed in JS memory and are NOT in your context. Emit the numbered excerpts you need with text('== path:lines ==\\n' + slice) (or return them) - do not claim to have read what you did not emit."
                    );
                }
                if !run.log_only_output.is_empty() {
                    result["log_only_output"] = json!(run.log_only_output);
                }
                if run.dry_run {
                    result["dry_calls"] = json!(run.dry_calls);
                    result["dry_run"] = json!(true);
                }
                let result_bytes = serde_json::to_vec(&result).map(|v| v.len()).unwrap_or(0);
                // 溢写阈值与脚本输出预算对齐：默认 48 KiB，预算调大（output_limit_bytes）时同步放宽，
                // 避免模型在预算内回显的 numbered 摘抄又被 48 KiB 硬阈值换成 400 字预览（白读）。
                let spill_budget = ptc_spill_budget(run.output_limit);
                if result_bytes > spill_budget
                    || run.output_truncated
                    || is_background
                    || status != "completed"
                {
                    match put(rt, &result, "application/vnd.ziagent.script-result+json") {
                        Ok(reference) => {
                            run.record.result = Some(reference);
                        }
                        Err(error) => {
                            run.record.status = "failed".into();
                            run.record.error = Some(format!("failed to save script result: {error}"));
                            rt.store
                                .resource::<SessionLog>()
                                .fail(format!("failed to save script result: {error}"));
                        }
                    }
                }
                result["script"] = compact_script_record_json(&run.record);
                if result_bytes > spill_budget && run.record.result.is_some() {
                    let total_items = run.output.len();
                    let head: Vec<Value> = run.output.iter().take(2).map(compact_spill_item).collect();
                    let tail: Vec<Value> = if total_items > 4 {
                        run.output
                            .iter()
                            .rev()
                            .take(2)
                            .rev()
                            .map(compact_spill_item)
                            .collect()
                    } else {
                        Vec::new()
                    };
                    result["output"] = json!({
                        "spilled": true,
                        "total_items": total_items,
                        "total_bytes": result_bytes,
                        "head": head,
                        "tail": tail,
                        "note": "full output spilled to artifact; read it with native read(blob: <uri>) or inside ptc via tools.readArtifact(ref) / artifact(ref=..., filter=...). For deep reading next time keep each emit within budget or batch fewer files per script."
                    });
                }
                // v19.3: 溢出账本原样回灌会把上千条 partial_results 塞进上下文（实测单次 60–77 KB，一次会话四次共约 293 KB）。
                // 仅当完整结果已落 artifact 时才压缩模型侧视图：计数 + 少量样本 + 尾部；原文按 script.result 的 ref 回看。
                if run.record.result.is_some() && !run.dropped_partials.is_empty() {
                    let total = run.dropped_partials.len();
                    let sample: Vec<Value> = run
                        .dropped_partials
                        .iter()
                        .take(3)
                        .map(compact_spill_item)
                        .collect();
                    let tail: Vec<Value> = if total > 5 {
                        run.dropped_partials
                            .iter()
                            .rev()
                            .take(2)
                            .rev()
                            .map(compact_spill_item)
                            .collect()
                    } else {
                        Vec::new()
                    };
                    result["partial_results_overflow"] = json!({
                        "count": total,
                        "sample": sample,
                        "tail": tail,
                        "note": "overflow ledger compacted for the model; every entry is in the script result artifact (script.result) — read it with tools.readArtifact instead of re-running"
                    });
                }
                let images = std::mem::take(&mut run.images);
                let mut delivered_now = false;
                if let Some(call) = run.foreground.take() {
                    answer(
                        rt,
                        call,
                        result.clone(),
                        images.clone(),
                        run.record.error.clone(),
                        is_cancelled,
                    );
                    delivered_now = true;
                }
                for waiter in run.waiters.drain(..) {
                    let call = waiter.effect_id;
                    drop(waiter);
                    let delta = result["output"]
                        .as_array()
                        .map(|items| {
                            Value::Array(items[run.delivered_output.min(items.len())..].to_vec())
                        })
                        .unwrap_or_else(|| json!([]));
                    let mut waiter_result = result.clone();
                    waiter_result["output"] = delta;
                    answer(
                        rt,
                        call,
                        waiter_result,
                        images.clone(),
                        run.record.error.clone(),
                        is_cancelled,
                    );
                    delivered_now = true;
                }
                run.delivered_output = run.output.len();
                run.delivered = delivered_now;
                if !delivered_now
                    && !run.suppressed_by_stop
                    && rt.store.has::<Agent>(run.agent)
                {
                    run.pending_wake = true;
                }
                wake_needed = true;
            } else {
                let steered = rt
                    .store
                    .get::<AgentInbox>(run.agent)
                    .is_some_and(AgentInbox::has_steer_or_inform);
                let mut waiters = Vec::new();
                for waiter in std::mem::take(&mut run.waiters) {
                    if Instant::now() >= waiter.deadline || steered {
                        let call = waiter.effect_id;
                        drop(waiter);
                        let partial = running_view(run);
                        answer(rt, call, partial, vec![], None, false);
                        wake_needed = true;
                    } else if call_still_active(rt, run.agent, waiter.effect_id) {
                        waiters.push(waiter);
                    }
                }
                run.waiters = waiters;
            }
            if run.record.status != "running"
                && let Some(ledger) = rt.store.get_mut::<ScriptLedger>(run.agent)
            {
                let mut persisted = run.record.clone();
                persisted.sub_artifacts.truncate(MAX_LEDGER_SUB_ARTIFACTS);
                if ledger.0.get(id) != Some(&persisted) {
                    ledger.0.insert(id.clone(), persisted);
                    trim_ledger(ledger);
                }
            }
        }
        if run.pending_wake {
            if run.suppressed_by_stop || !rt.store.has::<Agent>(run.agent) {
                run.pending_wake = false;
            } else if !rt.turns.contains_key(&run.agent) {
                let compact_payload = if let Some(ref_val) = &run.record.result {
                    let preview_items: Vec<Value> =
                        run.output.iter().take(4).map(compact_spill_item).collect();
                    json!({
                        "script": compact_script_record_json(&run.record),
                        "output_preview": preview_items,
                        "total_output_items": run.output.len(),
                        "artifact": ref_val,
                    })
                } else {
                    json!({"script": compact_script_record_json(&run.record), "output": run.output})
                };
                let text = format!(
                    "Background script {} finished (status: {}, calls: {}, failed: {}): {}",
                    id,
                    run.record.status,
                    run.record.calls,
                    run.record.failed_calls,
                    compact_payload
                );
                pending_deliveries.push((run.agent, id.clone(), text));
                run.pending_wake = false;
                run.delivered = true;
                wake_needed = true;
            }
        }
    }
    runs.retain(|_, r| r.record.status == "running" || r.pending_wake);
    rt.store.resource_mut::<ScriptRuns>().0 = runs;
    for (agent, id, text) in pending_deliveries {
        let delivery_id = format!("ziagent.script:{id}");
        let _ = rt.deliver(
            agent,
            Incoming::new(text, DeliveryMode::Queue)
                .with_author(Author::ziagent())
                .with_delivery_id(delivery_id),
        );
    }
    mark_interrupted(rt);
    if wake_needed {
        rt.wake.notify();
    }
}

fn compact_script_record_json(record: &ScriptRecord) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("id".into(), json!(record.id));
    obj.insert("status".into(), json!(record.status));
    obj.insert("calls".into(), json!(record.calls));
    if record.status != "completed" {
        obj.insert("completed_calls".into(), json!(record.completed_calls));
    }
    if record.status != "completed"
        && let Some(cp) = &record.last_checkpoint
    {
        obj.insert("last_checkpoint".into(), cp.clone());
    }
    obj.insert("failed_calls".into(), json!(record.failed_calls));
    if record.handled_failures > 0 {
        obj.insert("handled_failures".into(), json!(record.handled_failures));
    }
    if record.echoed_bytes > 0 {
        obj.insert("echoed_bytes".into(), json!(record.echoed_bytes));
    }
    if record.cut_bytes > 0 {
        obj.insert("cut_bytes".into(), json!(record.cut_bytes));
    }
    if record.text_after_cap > 0 {
        obj.insert("text_after_cap".into(), json!(record.text_after_cap));
    }
    if !record.partial_results.is_empty() && record.status != "completed" {
        let start = record.partial_results.len().saturating_sub(20);
        obj.insert("partial_results".into(), json!(record.partial_results[start..]));
    }
    if !record.tool_counts.is_empty() {
        obj.insert("tool_calls".into(), json!(record.tool_counts));
    }
    if !record.file_changes.is_empty() {
        obj.insert(
            "file_changes".into(),
            json!(record
                .file_changes
                .iter()
                .take(64)
                .map(|c| json!({
                    "path": c.path,
                    "kind": match c.kind {
                        ziagent_core::tool::ChangeKind::Created => "created",
                        ziagent_core::tool::ChangeKind::Modified => "modified",
                        ziagent_core::tool::ChangeKind::Deleted => "deleted",
                    },
                    "added": c.added,
                    "removed": c.removed,
                }))
                .collect::<Vec<_>>()),
        );
    }
    if let Some(src) = &record.source {
        obj.insert("source".into(), json!(src));
    }
    if let Some(res) = &record.result {
        obj.insert("result".into(), json!(res));
    }
    if let Some(err) = &record.error {
        obj.insert("error".into(), json!(err));
    }
    if !record.sub_artifacts.is_empty() {
        obj.insert("sub_artifacts_count".into(), json!(record.sub_artifacts.len()));
        // Only expand sub-artifact refs when nested tool calls actually failed (keeps script errors & normal runs compact).
        if record.failed_calls > 0 {
            obj.insert(
                "sub_artifacts".into(),
                json!(record.sub_artifacts.iter().take(4).collect::<Vec<_>>()),
            );
        }
    }
    Value::Object(obj)
}

/// 路径键规范化：绝对化 + 词法归一 + 小写（Windows 大小写不敏感），只用于同路径碰撞比较。
fn normalize_path_key(raw: &str) -> String {
    use std::path::Component;
    let p = std::path::Path::new(raw.trim());
    let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    let mut parts: Vec<String> = Vec::new();
    for comp in abs.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop();
            }
            Component::RootDir => parts.push(String::new()),
            Component::Prefix(prefix) => parts.push(prefix.as_os_str().to_string_lossy().trim_end_matches(['\\', '/']).to_ascii_lowercase()),
            Component::Normal(os) => parts.push(os.to_string_lossy().to_ascii_lowercase()),
        }
    }
    parts.join("/")
}

/// 文件类工具的路径与读写属性（同路径串行化用）；非文件工具返回空、不受限。
/// `search` 按其 `path` 键登记（缺省 "." → 工作区根键）、只读；`bash` 以 "." 通配键登记为写（与任意文件写冲突）。
fn ptc_call_file_key(name: &str, args: &Value) -> (Vec<String>, bool) {
    match name {
        "edit" | "write" => (args.get("path").and_then(Value::as_str).map(|p| vec![normalize_path_key(p)]).unwrap_or_default(), true),
        "read" => (args.get("path").and_then(Value::as_str).map(|p| vec![normalize_path_key(p)]).unwrap_or_default(), false),
        "search" => (vec![normalize_path_key(args.get("path").and_then(Value::as_str).unwrap_or("."))], false),
        "bash" => (vec![".".to_string()], true),
        _ => (Vec::new(), false),
    }
}

/// 取调用标签：file_path/path/command/pattern/description 首个非空字符串字段，截 80 字；无则工具名兜底。
fn ptc_call_label(name: &str, args: &Value) -> String {
    for key in ["file_path", "path", "command", "pattern", "description"] {
        if let Some(s) = args.get(key).and_then(Value::as_str) {
            let t = s.trim();
            if !t.is_empty() {
                return t.chars().take(80).collect();
            }
        }
    }
    name.to_owned()
}

/// 单工具回显预算：普通工具逐字回显上限 32KiB；Read 免除单工具预算（只受共享总预算约束，与 droid Script 一致）。
const ECHO_BUDGET_BYTES: usize = 32 * 1024;

fn echo_budget_for(tool: Option<&str>) -> usize {
    match tool {
        Some("read") => usize::MAX,
        Some(_) => ECHO_BUDGET_BYTES,
        None => usize::MAX,
    }
}

/// 只落盘账本入账：总量封顶 4MiB/1024 条，超出部分只累计丢弃字节数（终局随产物回显）。
fn push_log_only(run: &mut Run, ev: Value) {
    let bytes = ev.to_string().len();
    if run.log_only_bytes + bytes <= 4 * 1024 * 1024 && run.log_only_output.len() < 1024 {
        run.log_only_bytes += bytes;
        run.log_only_output.push(ev);
    } else {
        run.dropped_log_only_bytes += bytes as u64;
    }
}

/// 头尾裁剪：预算内保头尾各约一半，中间以通知替代（注明被截字节数与全文落盘位置）。
/// 返回 (裁剪后文本, 被截字节数)。预算连通知都装不下时返回空串与全文长。
fn cut_text_head_tail(text: &str, budget: usize, notice_for: &dyn Fn(usize) -> String) -> (String, usize) {
    let total = text.len();
    if total <= budget {
        return (text.to_owned(), 0);
    }
    let probe = notice_for(total);
    if budget <= probe.len() + 8 {
        return (String::new(), total);
    }
    let available = budget - probe.len();
    let head_budget = available.div_ceil(2);
    let tail_budget = available - head_budget;
    let mut head_len = 0usize;
    for (idx, ch) in text.char_indices() {
        if head_len + ch.len_utf8() > head_budget {
            head_len = idx;
            break;
        }
        head_len = idx + ch.len_utf8();
    }
    if head_len >= total {
        head_len = total;
    }
    let tail_start = if head_len >= total {
        total
    } else {
        let mut acc = 0usize;
        let mut start = total;
        for (idx, ch) in text.char_indices().rev() {
            if acc + ch.len_utf8() > tail_budget {
                break;
            }
            acc += ch.len_utf8();
            start = idx;
        }
        start.max(head_len)
    };
    let kept = head_len + (total - tail_start);
    let notice = notice_for(total - kept);
    let emitted = format!("{}{}{}", &text[..head_len], notice, &text[tail_start..]);
    // 通知长度随位数变化可能微超预算：再裁一次尾部（极端情形）。
    if emitted.len() > budget && emitted.len() > notice.len() {
        let over = emitted.len() - budget;
        let cut_at = emitted.len() - over - notice.len();
        let mut at = cut_at.min(emitted.len());
        while at > 0 && !emitted.is_char_boundary(at) {
            at -= 1;
        }
        let head = &emitted[..at];
        let fixed = format!("{}{}", head, notice);
        return (fixed, total - (at + 0).min(total));
    }
    (emitted, total - kept)
}

/// 归一化键按 '/' 切分后互为前缀即祖先重叠（`src` 覆盖 `src/a.rs`，但不覆盖 `src2`）；
/// 字面 "." 是 bash 的通配键（整棵工作区），与任意键重叠。
fn ptc_keys_overlap(a: &str, b: &str) -> bool {
    if a == "." || b == "." {
        return true;
    }
    let a_parts: Vec<&str> = a.split('/').collect();
    let b_parts: Vec<&str> = b.split('/').collect();
    a_parts.starts_with(&b_parts) || b_parts.starts_with(&a_parts)
}

/// 新调用与在途调用是否路径冲突（任一为写且路径交叠即冲突）。
/// 直连批量路径有按足迹的因果 DAG 保护，PTC 内部调用此前没有——这是等价物：
/// 同文件编辑在 Promise.all 里也会被强制按提交顺序串行，杜绝互相覆盖丢更新。
fn ptc_paths_conflict(new_paths: &[String], new_write: bool, inflight: &[PendingCall]) -> bool {
    if new_paths.is_empty() {
        return false;
    }
    inflight.iter().any(|c| {
        !c.paths.is_empty()
            && (new_write || c.is_write)
            && c.paths
                .iter()
                .any(|p| new_paths.iter().any(|np| ptc_keys_overlap(np, p)))
    })
}

fn submit_ptc_call_event(rt: &mut Runtime, id: &str, run: &mut Run, event: &Value) -> bool {
    let sequence = event["id"].as_u64().unwrap_or(0);
    if run.cancel.load(Ordering::Relaxed) {
        run.send_reply(EngineReply { id: sequence, ok: false, value: json!("script stopped"), all_tools: None });
        return false;
    }
    let raw_name = event["name"].as_str().unwrap_or_default();
    if run.dry_run {
        // 干跑 oracle：只记录调用不执行任何工具，回占位值让脚本走完可走的路径（形状启发式）。
        let label = ptc_call_label(raw_name, &event["arguments"]);
        run.record.calls += 1;
        *run.record.tool_counts.entry(raw_name.to_owned()).or_insert(0) += 1;
        run.record.completed_calls += 1;
        let mut args_preview = event["arguments"].clone();
        let args_str = args_preview.to_string();
        if args_str.len() > 400 {
            args_preview = json!(args_str.chars().take(400).collect::<String>());
        }
        run.dry_calls.push(json!({"name": raw_name, "label": label, "arguments": args_preview}));
        run.send_reply(EngineReply {
            id: sequence,
            ok: true,
            value: json!({"dry_run": true, "output": "", "text": "", "path": "", "command": "", "id": "dry-run", "matches": [], "results": [], "content": []}),
            all_tools: None,
        });
        return true;
    }
    if raw_name == "__checkpoint" {
        let value = event["arguments"].get("value").cloned().unwrap_or(Value::Null);
        let bytes = serde_json::to_string(&value).map(|s| s.len()).unwrap_or(0);
        if bytes > 256 * 1024 {
            run.send_reply(EngineReply { id: sequence, ok: false, value: json!({"ok": false, "error": "checkpoint exceeds 256KiB"}), all_tools: None });
            return true;
        }
        run.record.last_checkpoint = Some(value);
        run.send_reply(EngineReply { id: sequence, ok: true, value: json!({"ok": true, "checkpointed": true, "bytes": bytes}), all_tools: None });
        return true;
    }
    let Ok(name) = ToolName::new(raw_name) else {
        run.send_reply(EngineReply { id: sequence, ok: false, value: json!("invalid tool name"), all_tools: None });
        return false;
    };
    if rt
        .store
        .get::<ziagent_runtime::tools::ToolTierLimit>(run.agent)
        .is_some_and(|f| !f.0.contains(raw_name))
    {
        run.send_reply(EngineReply {
            id: sequence,
            ok: false,
            value: json!(format!("tool `{raw_name}` is not available in this session's tool tier")),
            all_tools: None,
        });
        return true;
    }
    // 脚本内直接调用未加载的内置延迟工具（如 web_search/vcs/code_nav/memory/artifact/verify）时自动按需激活，降低脚本失败率。
    if rt.tools.get(raw_name).is_some_and(|reg| reg.deferred.is_some())
        && !rt.store.get::<LoadedTools>(run.agent).is_some_and(|l| l.0.contains(raw_name))
    {
        let _ = crate::capabilities::auto_activate_native_tool(rt, run.agent, raw_name);
    }
    let call = ToolCall::from_wire(format!("{id}:{sequence}"), ToolFunction::new(name, event["arguments"].clone()));
    let (paths, is_write) = ptc_call_file_key(raw_name, &event["arguments"]);
    match rt.submit_programmatic_call(run.agent, Some(run.parent_effect), run.inherited.clone(), call) {
        Ok(effect_id) => {
            run.calls.push(PendingCall { effect_id, id: sequence, name: raw_name.to_owned(), label: ptc_call_label(raw_name, &event["arguments"]), paths, is_write });
            run.record.calls += 1;
            *run.record.tool_counts.entry(raw_name.to_owned()).or_insert(0) += 1;
            true
        }
        Err(err) => {
            run.record.calls += 1;
            *run.record.tool_counts.entry(raw_name.to_owned()).or_insert(0) += 1;
            run.record.failed_calls += 1;
            run.send_reply(EngineReply { id: sequence, ok: false, value: json!(err.to_string()), all_tools: None });
            true
        }
    }
}

/// 泵入因路径冲突被挂起的调用：冲突解除后按原提交顺序提交（保持同文件编辑的因果顺序）。
fn pump_held_ptc_calls(rt: &mut Runtime, id: &str, run: &mut Run) -> bool {
    let mut wake = false;
    let mut remaining: Vec<Value> = Vec::new();
    for event in std::mem::take(&mut run.held_events) {
        let raw_name = event["name"].as_str().unwrap_or_default();
        let (paths, is_write) = ptc_call_file_key(raw_name, &event["arguments"]);
        if ptc_paths_conflict(&paths, is_write, &run.calls) {
            remaining.push(event);
        } else {
            wake |= submit_ptc_call_event(rt, id, run, &event);
        }
    }
    run.held_events = remaining;
    wake
}

fn drain_script_events(rt: &mut Runtime, id: &str, run: &mut Run, limit: usize) -> bool {
    let mut wake_needed = pump_held_ptc_calls(rt, id, run);
    for _ in 0..limit {
        let Ok(event) = run.events.get_mut().unwrap().try_recv() else {
            break;
        };
        match event["kind"].as_str() {
            Some("call") => {
                let raw_name = event["name"].as_str().unwrap_or_default();
                let (paths, is_write) = ptc_call_file_key(raw_name, &event["arguments"]);
                if ptc_paths_conflict(&paths, is_write, &run.calls) {
                    // 同路径文件操作串行化：与在途调用冲突时先挂起，结算后按提交顺序泵入。
                    run.held_events.push(event);
                } else {
                    wake_needed |= submit_ptc_call_event(rt, id, run, &event);
                }
            }
            Some("text" | "notify") => {
                let kind = event["kind"].as_str().unwrap_or("text").to_owned();
                let echo_tool = event.get("_echoTool").and_then(Value::as_str).map(str::to_owned);
                let mut ev = event.clone();
                if let Some(obj) = ev.as_object_mut() {
                    obj.remove("_echoTool");
                }
                let remaining = run.output_limit.saturating_sub(run.output_bytes);
                let effective = remaining.min(echo_budget_for(echo_tool.as_deref()));
                let ev_bytes = ev.to_string().len();
                if ev_bytes <= effective {
                    run.output_bytes += ev_bytes;
                    run.record.echoed_bytes += ev_bytes as u64;
                    run.output.push(ev);
                } else if effective >= 1024 {
                    // 保头尾裁剪：字符串值直接裁，非字符串值序列化后裁成字符串；全文同时只落盘保留。
                    let raw_text = match ev.get("value") {
                        Some(Value::String(s)) => s.clone(),
                        Some(v) => v.to_string(),
                        None => String::new(),
                    };
                    let section = format!("output[{}]", run.output.len());
                    let total_len = raw_text.len();
                    let (cut_text, cut_n) = cut_text_head_tail(&raw_text, effective, &|cut| {
                        format!("\n[... {} bytes cut from the middle of {}; whole output: script result artifact {}]\n", cut, total_len, section)
                    });
                    let mut out_ev = json!({"kind": kind, "value": cut_text});
                    if cut_n > 0 {
                        out_ev["truncated"] = json!(true);
                    }
                    let out_bytes = out_ev.to_string().len();
                    run.output_bytes += out_bytes;
                    run.record.echoed_bytes += out_bytes as u64;
                    run.record.cut_bytes += cut_n as u64;
                    run.output_truncated = true;
                    run.output.push(out_ev);
                    push_log_only(run, ev);
                } else {
                    // 预算耗尽：只落盘不进上下文（首次留一条通知项，后续只计数）；事件全文在终局产物 log_only_output 中。
                    run.record.text_after_cap += 1;
                    run.output_truncated = true;
                    let already_noted = run.output.iter().any(|o| o.get("log_only").and_then(Value::as_bool) == Some(true));
                    if !already_noted {
                        run.output.push(json!({"kind": "text", "value": "[output budget reached; further text/notify is log-only and preserved in the script result artifact]", "truncated": true, "log_only": true}));
                    }
                    push_log_only(run, ev);
                }
            }
            Some("image") => {
                if run.images.len() >= MAX_IMAGES {
                    run.failure = Some(format!("script image count exceeds limit (max {MAX_IMAGES})"));
                    run.cancel_engine();
                } else {
                    match extract_image(&event["value"]) {
                        Ok((block, img_bytes)) => {
                            if run.image_bytes + img_bytes > MAX_IMAGE_BYTES {
                                run.failure = Some("script image bytes exceed 4 MiB limit".into());
                                run.cancel_engine();
                            } else {
                                run.image_bytes += img_bytes;
                                let media_type = match &block {
                                    ToolResultContent::Image(img) => img
                                        .media_type
                                        .as_ref()
                                        .map(|m| m.to_mime_type().to_owned())
                                        .unwrap_or_else(|| "image".into()),
                                    _ => "image".into(),
                                };
                                run.images.push(block);
                                run.output.push(json!({
                                    "kind": "image",
                                    "media_type": media_type,
                                    "bytes": img_bytes,
                                }));
                            }
                        }
                        Err(why) => {
                            run.failure = Some(why);
                            run.cancel_engine();
                        }
                    }
                }
            }
            Some("__ccs__") => {
                if let Some(ev) = event.get("event").filter(|v| v.is_object()) {
                    let mut payload = ev.clone();
                    if let Some(obj) = payload.as_object_mut() {
                        obj.insert("script_id".into(), json!(id));
                    }
                    let _ = ziagent_runtime::execution::record_control_event_buffered(
                        &rt.store,
                        run.agent,
                        "harnessmm.ccs",
                        payload,
                    );
                }
            }
            Some("__skill_used__") => {
                if let Some(skill_id) = event["skill_id"].as_str().filter(|s| !s.is_empty()) {
                    let ok = event["ok"].as_bool().unwrap_or(true);
                    let workspace = rt.store.resource::<crate::extensions::RuntimePaths>().workspace.clone();
                    crate::evolution::record_skill_exposure(
                        &workspace,
                        skill_id,
                        ok,
                        ziagent_core::now_ms(),
                    );
                }
            }
            Some("__store__") => {
                if let Some(map) = event["entries"].as_object() {
                    let updated: BTreeMap<String, Value> = map
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    run.pending_store = Some(updated);
                }
            }
            _ => {
                run.failure = Some("unknown script event".into());
                run.cancel_engine();
            }
        }
    }
    wake_needed
}

fn snapshot_all_tools(rt: &Runtime, agent: Entity) -> Value {
    Value::Array(
        rt.tools
            .available(&rt.store, agent)
            .into_iter()
            .filter(|d| d.name.as_str() != "ptc")
            .map(|d| {
                let short: String = d.description.chars().take(120).collect();
                let mut item = json!({ "name": d.name.as_str(), "description": short });
                // v16: 必填字段一并快照，供 ptc 内 signatures() 轻量发现，免去先 load 全量 schema 的恐惧成本。
                if let Some(req) = d.parameters.get("required").and_then(Value::as_array) {
                    item["required"] = json!(
                        req.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                    );
                }
                if let Some(reg) = rt.tools.get(d.name.as_str()) {
                    let shape = reg
                        .metadata
                        .return_shape
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .or_else(|| crate::capabilities::builtin_return_shape(d.name.as_str()));
                    if let Some(shape) = shape {
                        item["return_shape"] = json!(shape);
                    }
                }
                item
            })
            .collect(),
    )
}

fn mark_interrupted(rt: &mut Runtime) {
    let active: Vec<String> = rt.store.resource::<ScriptRuns>().0.keys().cloned().collect();
    let entities = rt.store.entities_with::<ScriptLedger>();
    for e in entities {
        if let Some(ledger) = rt.store.get_mut::<ScriptLedger>(e) {
            for (id, record) in &mut ledger.0 {
                if record.status == "running" && !active.contains(id) {
                    record.status = "interrupted".into();
                    record.error =
                        Some("process restarted; script was not replayed automatically; check tool events/artifacts first".into());
                }
            }
        }
    }
}

#[cfg(test)]
mod ptc_path_serialization_tests {
    use super::*;

    fn pending(paths: &[&str], is_write: bool) -> PendingCall {
        PendingCall {
            effect_id: EffectId::from_raw(1),
            id: 1,
            name: if is_write { "edit" } else { "read" }.into(),
            label: if is_write { "edit".into() } else { "read".into() },
            paths: paths.iter().map(|p| normalize_path_key(p)).collect(),
            is_write,
        }
    }

    #[test]
    fn same_path_writes_conflict_and_serialize() {
        let inflight = vec![pending(&["src/lib.rs"], true)];
        let (paths, is_write) = ptc_call_file_key("edit", &json!({"path": "src/lib.rs"}));
        assert!(is_write);
        assert!(ptc_paths_conflict(&paths, is_write, &inflight), "same-file parallel edit must be held");
        let (paths2, w2) = ptc_call_file_key("edit", &json!({"path": "src/other.rs"}));
        assert!(!ptc_paths_conflict(&paths2, w2, &inflight), "different files run truly parallel");
        let inflight_read = vec![pending(&["src/lib.rs"], false)];
        assert!(ptc_paths_conflict(&paths, true, &inflight_read), "write after in-flight read of same file must wait");
        let (rpaths, rwrite) = ptc_call_file_key("read", &json!({"path": "src/lib.rs"}));
        assert!(!ptc_paths_conflict(&rpaths, rwrite, &inflight_read), "read-read does not conflict");
        let (epaths, ewrite) = ptc_call_file_key("search", &json!({"pattern": "x"}));
        assert!(!epaths.is_empty() && !ewrite, "search without path defaults to the workspace-root key");
        assert!(ptc_paths_conflict(&epaths, ewrite, &inflight), "whole-tree search after in-flight write must wait");
    }

    #[test]
    fn search_subdir_and_bash_conflict_with_file_writes() {
        let inflight_write = vec![pending(&["src/a.rs"], true)];
        let (spaths, swrite) = ptc_call_file_key("search", &json!({"pattern": "x", "path": "src"}));
        assert!(!swrite);
        assert!(ptc_paths_conflict(&spaths, swrite, &inflight_write), "search(src) after in-flight write src/a.rs must wait");
        let inflight_read = vec![pending(&["src/a.rs"], false)];
        assert!(!ptc_paths_conflict(&spaths, swrite, &inflight_read), "read-read under a searched dir does not conflict");
        let (s2paths, s2write) = ptc_call_file_key("search", &json!({"pattern": "x", "path": "src2"}));
        assert!(!ptc_paths_conflict(&s2paths, s2write, &inflight_write), "search(src2) does not overlap write src/a.rs");

        let (bpaths, bwrite) = ptc_call_file_key("bash", &json!({"command": "cargo test"}));
        assert_eq!(bpaths, vec![".".to_string()]);
        assert!(bwrite);
        assert!(ptc_paths_conflict(&bpaths, bwrite, &inflight_write), "bash after in-flight file write must wait");
        let inflight_bash = vec![PendingCall {
            effect_id: EffectId::from_raw(2),
            id: 2,
            name: "bash".into(),
            label: "bash".into(),
            paths: bpaths.clone(),
            is_write: bwrite,
        }];
        let (wpaths, wwrite) = ptc_call_file_key("write", &json!({"path": "src/a.rs"}));
        assert!(ptc_paths_conflict(&wpaths, wwrite, &inflight_bash), "file write after in-flight bash must wait");
        assert!(ptc_paths_conflict(&spaths, swrite, &inflight_bash), "search after in-flight bash must wait");
    }

    #[test]
    fn path_key_normalizes_case_and_separators() {
        assert_eq!(normalize_path_key("C:\\Proj\\Src\\Lib.rs"), normalize_path_key("c:/proj/src/lib.rs"));
        assert_eq!(normalize_path_key("./src/lib.rs"), normalize_path_key("src/lib.rs"));
    }

    #[test]
    fn head_tail_cut_preserves_ends_and_notice() {
        let text = "HEADMARKER".to_owned() + &"x".repeat(5000) + "TAILMARKER";
        let (out, cut) = cut_text_head_tail(&text, 400, &|c| format!("\n[... {} bytes cut from the middle of {}; whole output: script result artifact output[0]]\n", c, text.len()));
        assert!(out.len() <= 400, "cut output must fit budget, got {}", out.len());
        assert!(out.starts_with("HEADMARKER"), "head preserved");
        assert!(out.ends_with("TAILMARKER"), "tail preserved");
        assert!(cut > 0 && out.contains(&cut.to_string()), "notice names cut bytes: {out}");
        assert!(out.contains("script result artifact"), "notice names the artifact: {out}");
        let (full, cut0) = cut_text_head_tail("short", 400, &|_| "unused".into());
        assert_eq!(full, "short");
        assert_eq!(cut0, 0);
        let (empty, cut_all) = cut_text_head_tail(&text, 8, &|c| format!("[... {} cut]", c));
        assert!(empty.is_empty());
        assert_eq!(cut_all, text.len());
    }

    #[test]
    fn spill_budget_tracks_raised_output_limit() {
        // 默认 128 KiB 预算下溢写阈值仍是 48 KiB 保底；预算调到 256 KiB 时阈值必须放宽，
        // 否则预算内 echo 的摘抄会被溢写预览顶掉（白读）。
        assert_eq!(ptc_spill_budget(128 * 1024), 144 * 1024);
        assert_eq!(ptc_spill_budget(262_144), 278_528);
        assert_eq!(PTC_RESULT_INLINE_CEILING, 320 * 1024);
        assert!(PTC_RESULT_INLINE_CEILING >= ptc_spill_budget(262_144));
        assert_eq!(ptc_spill_budget(4 * 1024), PTC_ARTIFACT_SPILL_BYTES);
    }

    #[test]
    fn echo_budget_exempts_read_only() {
        assert_eq!(echo_budget_for(Some("read")), usize::MAX);
        assert_eq!(echo_budget_for(Some("search")), ECHO_BUDGET_BYTES);
        assert_eq!(echo_budget_for(Some("bash")), ECHO_BUDGET_BYTES);
        assert_eq!(echo_budget_for(None), usize::MAX);
    }

    #[test]
    fn script_args_default_memory_is_4mib() {
        let args: ScriptArgs = serde_json::from_value(json!({"code": "1"})).expect("defaults parse");
        assert_eq!(args.memory_limit_bytes, 4 * 1024 * 1024);
        assert_eq!(args.max_inflight, 16);
    }

    #[test]
    fn intent_summary_is_stripped_before_script_args_decode() {
        // 通用必填 intent_summary 在解码前统一剥离：ScriptArgs 带 deny_unknown_fields
        // 也不再声明该字段，带说明的调用应正常解码（必填校验在注册/派发层）。
        let parsed = ziagent_core::tool::decode_args::<ScriptArgs>(
            &json!({"code": "1", "intent_summary": "批量处理测试文件"}),
        )
        .expect("intent_summary stripped before decode");
        assert_eq!(parsed.code.as_deref(), Some("1"));
    }

    /// 回归（P2-C）：ziagent-js 线程栈 1 MiB 下，无界递归必须由引擎抛可捕获的
    /// 栈溢出错误返回 Err，绝不能击穿守卫页崩进程。前置修复：引擎侧
    /// max_stack_size 已降至 512 KiB（script_engine.rs），在物理栈底之前触发守卫。
    #[test]
    fn deep_recursion_on_1mib_thread_errors_cleanly() {
        // ziagent-js 线程栈现为 1 MiB，引擎栈上限 512 KiB：
        // 深递归必须由引擎抛可捕获的栈溢出错误返回 Err，绝不能击穿守卫页崩进程。
        let (send, _events) = std::sync::mpsc::sync_channel(256);
        let (_replies, receive) = std::sync::mpsc::channel();
        let input = EngineInput {
            code: "function f(n) { return f(n + 1) + 1; } text(String(f(0)));".into(),
            inputs: json!({}),
            all_tools: json!([]),
            compiled_skills: json!([]),
            store: json!({}),
            resume: None,
            parallel: 16,
            memory_bytes: 4 * 1024 * 1024,
            timeout: Duration::from_secs(10),
        };
        let handle = std::thread::Builder::new()
            .name("ziagent-js-probe".into())
            .stack_size(1024 * 1024)
            .spawn(move || {
                script_engine::run(
                    input,
                    Arc::new(AtomicBool::new(false)),
                    send,
                    receive,
                    ziagent_runtime::prelude::Wake::default(),
                )
            })
            .expect("spawn probe thread");
        let result = handle.join().expect("probe thread must not panic");
        assert!(result.is_err(), "unbounded recursion must error, got {result:?}");
    }

    #[test]
    fn call_label_prefers_path_fields_and_truncates() {
        assert_eq!(ptc_call_label("read", &json!({"path": "src/lib.rs"})), "src/lib.rs");
        assert_eq!(ptc_call_label("bash", &json!({"command": "cargo test"})), "cargo test");
        assert_eq!(ptc_call_label("todo", &json!({})), "todo");
        let long = "x".repeat(200);
        assert_eq!(ptc_call_label("read", &json!({"file_path": long})).chars().count(), 80);
    }
}
