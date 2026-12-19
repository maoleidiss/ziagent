//! 单会话事后全流程审计：还原用户输入、助手响应、工具调用与分段耗时统计。
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use ziagent_core::completion::{AssistantContent, Message as ChatMessage};
use ziagent_core::message::UserContent;
use ziagent_memory::{DirStore, Session, read_events};
use ziagent_tools::TerminalHub;

#[derive(Clone, Debug, Serialize)]
pub struct TraceModelCall {
    pub model: String,
    pub protocol: String,
    pub status: String,
    pub elapsed_ms: Option<u64>,
    pub ttft_ms: Option<u64>,
    pub input_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub tool_calls: Option<u64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TraceToolCall {
    pub call_id: String,
    pub name: String,
    pub args_preview: String,
    pub status: String,
    pub elapsed_ms: Option<u64>,
    pub exit_code: Option<i64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TraceTurn {
    pub index: u64,
    pub user: String,
    pub assistant: String,
    pub model_calls: Vec<TraceModelCall>,
    pub tools: Vec<TraceToolCall>,
    pub outcome: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionTrace {
    pub session_id: String,
    pub agents: usize,
    pub turns: Vec<TraceTurn>,
    pub total_model_calls: usize,
    pub total_api_ms: u64,
    pub avg_api_ms: Option<u64>,
    pub max_api_ms: Option<u64>,
    pub avg_ttft_ms: Option<u64>,
    pub total_input_tokens: u64,
    pub total_cached_tokens: u64,
    pub total_output_tokens: u64,
    pub total_reasoning_tokens: u64,
    pub slowest_model_calls: Vec<(u64, u64, Option<u64>, Option<u64>, Option<u64>, String)>,
    pub total_tool_calls: usize,
    pub failed_tool_calls: usize,
    pub slowest_tools: Vec<(String, u64, String)>,
    pub ccs_chains: usize,
    pub ccs_completed_steps: u64,
    pub ccs_fallbacks: usize,
    pub ccs_saved_model_calls: u64,
}

pub fn inspect_session(session_dir: &Path) -> Result<SessionTrace, String> {
    let store = DirStore::open(session_dir).map_err(|e| format!("无法打开会话：{e}"))?;
    let session = Session::read(&store).map_err(|e| format!("无法读取会话：{e}"))?;
    let session_id = session
        .saved
        .get("ziagent.session_identity")
        .or_else(|| session.saved.get("ziagent_runtime::session_log::SessionIdentity"))
        .and_then(|v| v.get("id").and_then(Value::as_str))
        .map(str::to_owned)
        .or_else(|| {
            session_dir
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "unknown".into());

    let mut op_elapsed: BTreeMap<u64, u64> = BTreeMap::new();
    let mut model_by_turn: BTreeMap<u64, Vec<TraceModelCall>> = BTreeMap::new();
    let mut total_model_calls = 0usize;
    let mut total_api_ms = 0u64;
    let mut timed_api_calls = 0u64;
    let mut max_api_ms: Option<u64> = None;
    let mut total_ttft_ms = 0u64;
    let mut timed_ttft = 0u64;
    let mut total_input_tokens = 0u64;
    let mut total_cached_tokens = 0u64;
    let mut total_output_tokens = 0u64;
    let mut total_reasoning_tokens = 0u64;
    let mut slowest_models = Vec::new();
    let mut ccs_chains = 0usize;
    let mut ccs_completed_steps = 0u64;
    let mut ccs_fallbacks = 0usize;
    let mut ccs_saved_model_calls = 0u64;
    let mut after = None;
    while let Ok(page) = read_events(&store, &session_id, after, 1000) {
        for ev in &page.events {
            if ev.kind == "harnessmm.ccs" {
                ccs_chains += 1;
                ccs_completed_steps = ccs_completed_steps
                    .saturating_add(ev.payload["completed_steps"].as_u64().unwrap_or(0));
                if ev.payload["fallback_to_model"].as_bool() == Some(true) {
                    ccs_fallbacks += 1;
                }
                ccs_saved_model_calls = ccs_saved_model_calls
                    .saturating_add(ev.payload["saved_model_calls"].as_u64().unwrap_or(0));
            } else if ev.kind == "operation.settled" {
                let family = ev.payload["family"].as_str();
                if family == Some("tool_call")
                    && let (Some(exec), Some(s), Some(f)) = (
                        ev.execution.as_ref(),
                        ev.payload["started_ms"].as_u64(),
                        ev.payload["finished_ms"].as_u64(),
                    )
                {
                    op_elapsed.insert(exec.operation_id.as_u64(), f.saturating_sub(s));
                } else if family == Some("completion") {
                    total_model_calls += 1;
                    let s = ev.payload["started_ms"].as_u64();
                    let first = ev.payload["first_item_ms"].as_u64();
                    let f = ev.payload["finished_ms"].as_u64();
                    let elapsed_ms = s.zip(f).map(|(s, f)| f.saturating_sub(s));
                    let ttft_ms = s.zip(first).map(|(s, first)| first.saturating_sub(s));
                    if let Some(ms) = elapsed_ms {
                        total_api_ms = total_api_ms.saturating_add(ms);
                        timed_api_calls += 1;
                        max_api_ms = Some(max_api_ms.map_or(ms, |m| m.max(ms)));
                    }
                    if let Some(ms) = ttft_ms {
                        total_ttft_ms = total_ttft_ms.saturating_add(ms);
                        timed_ttft += 1;
                    }
                    let usage = &ev.payload["usage"];
                    let input_tokens = usage["input_tokens"].as_u64();
                    let cached_tokens = usage["cached_input_tokens"].as_u64();
                    let output_tokens = usage["output_tokens"].as_u64();
                    let reasoning_tokens = usage["reasoning_tokens"].as_u64();
                    total_input_tokens = total_input_tokens.saturating_add(input_tokens.unwrap_or(0));
                    total_cached_tokens = total_cached_tokens.saturating_add(cached_tokens.unwrap_or(0));
                    total_output_tokens = total_output_tokens.saturating_add(output_tokens.unwrap_or(0));
                    total_reasoning_tokens = total_reasoning_tokens.saturating_add(reasoning_tokens.unwrap_or(0));
                    let status = ev.payload["status"].as_str().unwrap_or("unknown").to_owned();
                    let model = ev.payload["model"].as_str().unwrap_or("").to_owned();
                    let protocol = ev.payload["protocol"].as_str().unwrap_or("").to_owned();
                    let tool_calls = ev.payload["tool_calls"].as_u64();
                    let error = ev.payload["failure"]["message"]
                        .as_str()
                        .map(|m| clip_single_line(m, 140));
                    let turn_idx = ev.execution.as_ref().and_then(|e| e.turn_index).unwrap_or(0);
                    if let Some(ms) = elapsed_ms {
                        slowest_models.push((
                            turn_idx,
                            ms,
                            ttft_ms,
                            output_tokens,
                            tool_calls,
                            model.clone(),
                        ));
                    }
                    model_by_turn.entry(turn_idx).or_default().push(TraceModelCall {
                        model,
                        protocol,
                        status,
                        elapsed_ms,
                        ttft_ms,
                        input_tokens,
                        cached_tokens,
                        output_tokens,
                        reasoning_tokens,
                        tool_calls,
                        error,
                    });
                }
            }
        }
        after = page.next_sequence;
        if !page.has_more {
            break;
        }
    }

    let mut job_by_op: BTreeMap<u64, (u64, Option<i64>, String)> = BTreeMap::new();
    if let Ok(hub) = TerminalHub::open(session_dir.join("terminal")) {
        for job in hub.views() {
            if let Some(exec) = &job.execution {
                job_by_op.insert(
                    exec.operation_id.as_u64(),
                    (job.elapsed_ms, job.exit_code, job.status.clone()),
                );
            }
        }
    }

    let mut turns = Vec::new();
    let mut total_tool_calls = 0usize;
    let mut failed_tool_calls = 0usize;
    let mut slowest = Vec::new();

    if let Some(root) = session.agents.first() {
        let conv = &root.conversation;
        let all_turns: Vec<_> = conv.turns().map(|(_, t)| t).collect();
        for (idx, turn) in all_turns.iter().enumerate() {
            let next_start = all_turns.get(idx + 1).map(|t| t.start);
            let mut user_parts = Vec::new();
            let mut assistant_parts = Vec::new();
            let mut tools = Vec::new();
            let mut call_index: HashMap<String, usize> = HashMap::new();
            let mut started = false;
            for entry in conv.entries() {
                if Some(entry.id) == next_start {
                    break;
                }
                if entry.id == turn.start {
                    started = true;
                }
                if !started {
                    continue;
                }
                match entry.message {
                    ChatMessage::User { content } => {
                        for part in content.iter() {
                            match part {
                                UserContent::Text(t)
                                    if !ziagent_core::conversation::is_attachment_text(&t.text) =>
                                {
                                    user_parts
                                        .push(t.text.trim().chars().take(120).collect::<String>());
                                }
                                UserContent::ToolResult(res) => {
                                    let wire = res.call.wire().to_string();
                                    let op_id = entry
                                        .facts
                                        .iter()
                                        .find(|(id, _)| id.wire() == wire)
                                        .and_then(|(_, ctx)| {
                                            ctx.get::<ziagent_core::effect::ExecutionRef>()
                                                .ok()
                                                .flatten()
                                        })
                                        .map(|e| e.operation_id.as_u64());
                                    if let Some(&pos) = call_index.get(&wire) {
                                        let tool: &mut TraceToolCall = &mut tools[pos];
                                        let (text, _) = crate::rich_results::project(&res.content);
                                        if res.is_error {
                                            tool.status = "error".into();
                                            tool.error = Some(format_error_preview(&text));
                                            failed_tool_calls += 1;
                                        } else {
                                            tool.status = "ok".into();
                                        }
                                        let job = op_id.and_then(|id| job_by_op.get(&id));
                                        tool.elapsed_ms = job.map(|j| j.0).or_else(|| {
                                            op_id.and_then(|id| op_elapsed.get(&id).copied())
                                        });
                                        tool.exit_code = job.and_then(|j| j.1);
                                        if let Some(ms) = tool.elapsed_ms {
                                            slowest.push((
                                                tool.name.clone(),
                                                ms,
                                                tool.args_preview.clone(),
                                            ));
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    ChatMessage::Assistant(a) => {
                        for part in a.content.iter() {
                            if let AssistantContent::Text(t) = part {
                                let trimmed = t.text.trim();
                                if !trimmed.is_empty() {
                                    assistant_parts
                                        .push(trimmed.chars().take(160).collect::<String>());
                                }
                            }
                        }
                        for call in a.tool_calls() {
                            total_tool_calls += 1;
                            let wire = call.id.wire().to_string();
                            let name = call.function.name.as_str().to_owned();
                            let args_val = Value::Object(call.function.arguments.clone());
                            let args_preview = format_args_preview(&name, &args_val);
                            call_index.insert(wire.clone(), tools.len());
                            tools.push(TraceToolCall {
                                call_id: wire,
                                name,
                                args_preview,
                                status: "unsettled".into(),
                                elapsed_ms: None,
                                exit_code: None,
                                error: None,
                            });
                        }
                    }
                    ChatMessage::System { .. } => {}
                }
            }
            let outcome = match &turn.end {
                Some(ziagent_core::conversation::TurnEnd::Answered { .. }) => "answered",
                Some(ziagent_core::conversation::TurnEnd::Failed { .. }) => "failed",
                Some(ziagent_core::conversation::TurnEnd::Stopped { .. }) => "stopped",
                None => "running",
            }
            .to_owned();
            let model_calls = model_by_turn.remove(&turn.index).unwrap_or_default();
            turns.push(TraceTurn {
                index: turn.index,
                user: user_parts.join(" | "),
                assistant: assistant_parts.last().cloned().unwrap_or_default(),
                model_calls,
                tools,
                outcome,
            });
        }
    }
    slowest_models.sort_by(|a, b| b.1.cmp(&a.1));
    slowest_models.truncate(3);
    slowest.sort_by(|a, b| b.1.cmp(&a.1));
    slowest.truncate(5);
    Ok(SessionTrace {
        session_id,
        agents: session.agents.len(),
        turns,
        total_model_calls,
        total_api_ms,
        avg_api_ms: (timed_api_calls > 0).then(|| total_api_ms / timed_api_calls),
        max_api_ms,
        avg_ttft_ms: (timed_ttft > 0).then(|| total_ttft_ms / timed_ttft),
        total_input_tokens,
        total_cached_tokens,
        total_output_tokens,
        total_reasoning_tokens,
        slowest_model_calls: slowest_models,
        total_tool_calls,
        failed_tool_calls,
        slowest_tools: slowest,
        ccs_chains,
        ccs_completed_steps,
        ccs_fallbacks,
        ccs_saved_model_calls,
    })
}

pub fn format_trace(trace: &SessionTrace) -> String {
    let mut out = vec![format!(
        "会话审计 {} · 代理 {} · 轮次 {} · 模型请求 {} · 工具 {}（失败 {}）",
        trace.session_id,
        trace.agents,
        trace.turns.len(),
        trace.total_model_calls,
        trace.total_tool_calls,
        trace.failed_tool_calls
    )];
    if trace.total_model_calls > 0 {
        let avg = trace
            .avg_api_ms
            .map(|ms| format!("{ms}ms"))
            .unwrap_or_else(|| "—".into());
        let max = trace
            .max_api_ms
            .map(|ms| format!("{ms}ms"))
            .unwrap_or_else(|| "—".into());
        let ttft = trace
            .avg_ttft_ms
            .map(|ms| format!("{ms}ms"))
            .unwrap_or_else(|| "—".into());
        let cache = if trace.total_input_tokens > 0 {
            format!(
                "{:.1}%",
                100.0 * trace.total_cached_tokens as f64 / trace.total_input_tokens as f64
            )
        } else {
            "—".into()
        };
        out.push(format!(
            "API 汇总：总计 {}ms · 均值 {} · 峰值 {} · 平均 TTFT {} · 输入 {}（缓存 {}）· 输出 {}（思考 {}）",
            trace.total_api_ms,
            avg,
            max,
            ttft,
            trace.total_input_tokens,
            cache,
            trace.total_output_tokens,
            trace.total_reasoning_tokens
        ));
    }
    if trace.ccs_chains > 0 {
        out.push(format!(
            "HarnessMM 确定性链：{} 条 · 执行 {} 步 · 守卫回退 {} · 节省模型往返 {} 次",
            trace.ccs_chains,
            trace.ccs_completed_steps,
            trace.ccs_fallbacks,
            trace.ccs_saved_model_calls
        ));
    }
    if !trace.slowest_model_calls.is_empty() {
        out.push("最慢 API Top:".into());
        for (turn, ms, ttft, out_tok, tools, model) in &trace.slowest_model_calls {
            let ttft = ttft.map(|v| format!(" TTFT={v}ms")).unwrap_or_default();
            let out_tok = out_tok.map(|v| format!(" out={v}")).unwrap_or_default();
            let tools = tools.map(|v| format!(" tools={v}")).unwrap_or_default();
            out.push(format!("  - Turn {turn} {ms}ms{ttft}{out_tok}{tools}  {model}"));
        }
    }
    if !trace.slowest_tools.is_empty() {
        out.push("最慢工具 Top:".into());
        for (name, ms, args) in &trace.slowest_tools {
            out.push(format!("  - {name} {ms} ms  {args}"));
        }
    }
    for turn in &trace.turns {
        out.push(format!(
            "\n[Turn {} · {}] 用户：{}",
            turn.index, turn.outcome, turn.user
        ));
        for api in &turn.model_calls {
            let elapsed = api
                .elapsed_ms
                .map(|ms| format!(" {ms}ms"))
                .unwrap_or_default();
            let ttft = api
                .ttft_ms
                .map(|ms| format!(" (TTFT {ms}ms)"))
                .unwrap_or_default();
            let usage = match (api.input_tokens, api.output_tokens) {
                (Some(inp), Some(outp)) => {
                    let cache = api
                        .cached_tokens
                        .filter(|_| inp > 0)
                        .map(|c| format!(" cache {:.1}%", 100.0 * c as f64 / inp as f64))
                        .unwrap_or_default();
                    let think = api
                        .reasoning_tokens
                        .filter(|t| *t > 0)
                        .map(|t| format!(" think={t}"))
                        .unwrap_or_default();
                    format!(" in={inp}{cache} out={outp}{think}")
                }
                _ => String::new(),
            };
            let tools = api
                .tool_calls
                .map(|n| format!(" tools={n}"))
                .unwrap_or_default();
            let err = api
                .error
                .as_deref()
                .map(|e| format!(" -> {e}"))
                .unwrap_or_default();
            out.push(format!(
                "  @ API [{}]{}{}{}{}{}{}",
                api.status, elapsed, ttft, usage, tools, if api.model.is_empty() { String::new() } else { format!("  {}", api.model) }, err
            ));
        }
        for tool in &turn.tools {
            let timing = tool
                .elapsed_ms
                .map(|ms| format!(" {ms}ms"))
                .unwrap_or_default();
            let exit = tool
                .exit_code
                .map(|c| format!(" exit={c}"))
                .unwrap_or_default();
            let err = tool
                .error
                .as_deref()
                .map(|e| format!(" -> {e}"))
                .unwrap_or_default();
            out.push(format!(
                "  · {} [{}]{}{}  {}{}",
                tool.name, tool.status, timing, exit, tool.args_preview, err
            ));
        }
        if !turn.assistant.is_empty() {
            out.push(format!("  助手：{}", turn.assistant));
        }
    }
    out.join("\n")
}

fn clip_single_line(text: &str, max_chars: usize) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() <= max_chars {
        return single;
    }
    let mut clipped: String = single.chars().take(max_chars.saturating_sub(1)).collect();
    clipped.push('…');
    clipped
}

pub(crate) fn format_args_preview(name: &str, args: &Value) -> String {
    let summary = match name {
        "bash" => args
            .get("program")
            .and_then(Value::as_str)
            .map(|program| {
                let extra = args
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                if extra.is_empty() {
                    program.to_owned()
                } else {
                    format!("{program} {extra}")
                }
            })
            .or_else(|| args.get("command").and_then(Value::as_str).map(str::to_owned))
            .or_else(|| args.get("action").and_then(Value::as_str).map(str::to_owned)),
        "read" => args.get("path").and_then(Value::as_str).map(|path| {
            match (
                args.get("offset").and_then(Value::as_u64),
                args.get("limit").and_then(Value::as_u64),
            ) {
                (Some(o), Some(l)) => format!("{path}:{o}..{}", o + l.saturating_sub(1)),
                (Some(o), None) => format!("{path}:{o}+"),
                (None, Some(l)) => format!("{path}:1..{l}"),
                (None, None) => path.to_owned(),
            }
        }),
        "write" | "edit" => args.get("path").and_then(Value::as_str).map(|path| {
            let count = args.get("edits").and_then(Value::as_array).map_or(0, Vec::len);
            if count > 1 {
                format!("{path} ({count} 处修改)")
            } else {
                path.to_owned()
            }
        }),
        "search" => {
            let pat = args
                .get("pattern")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|p| format!("\"{p}\""))
                .or_else(|| {
                    args.get("queries")
                        .and_then(Value::as_array)
                        .filter(|arr| !arr.is_empty())
                        .map(|arr| {
                            let preview: Vec<&str> =
                                arr.iter().filter_map(Value::as_str).take(2).collect();
                            format!("[{}]", preview.join(" | "))
                        })
                })
                .or_else(|| args.get("mode").and_then(Value::as_str).map(str::to_owned))
                .or_else(|| (args.get("files").and_then(Value::as_bool) == Some(true)).then(|| "files".to_owned()))
                .or_else(|| args.get("glob").and_then(Value::as_str).map(str::to_owned));
            let scope = args.get("path").and_then(Value::as_str).map(|p| format!(" in {p}")).unwrap_or_default();
            pat.map(|p| format!("{p}{scope}"))
        }
        "tool_search" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or_default();
            let target = args.get("name").or_else(|| args.get("query")).and_then(Value::as_str).unwrap_or_default();
            let s = format!("{action} {target}").trim().to_owned();
            (!s.is_empty()).then_some(s)
        }
        "ptc" => args
            .get("code")
            .and_then(Value::as_str)
            .and_then(|c| c.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("//")))
            .map(str::to_owned)
            .or_else(|| args.get("action").and_then(Value::as_str).map(str::to_owned)),
        _ => None,
    };
    clip_single_line(&summary.unwrap_or_else(|| args.to_string()), 100)
}

pub(crate) fn format_error_preview(raw: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(raw) {
        if let Some(err) = v
            .get("job")
            .and_then(|j| j.get("error"))
            .and_then(Value::as_str)
            .or_else(|| v.get("error").and_then(Value::as_str))
            .filter(|s| !s.trim().is_empty())
        {
            return clip_single_line(err, 140);
        }
        if let Some(output) = v.get("output").and_then(Value::as_str) {
            let tail: Vec<&str> = output
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .rev()
                .take(2)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            if !tail.is_empty() {
                return clip_single_line(&tail.join(" | "), 140);
            }
        }
    }
    clip_single_line(raw, 140)
}
