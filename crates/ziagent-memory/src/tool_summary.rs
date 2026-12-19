//! Deterministic, zero-LLM per-tool-call micro-summarizer for archival placeholders
//! (`ClearToolOutputs`) and retrieval-only `session recall`.

use serde_json::Value;
use ziagent_core::message::{ToolCall, ToolResult};

const MAX_SUMMARY_CHARS: usize = 200;

/// Returns `true` when `call` is an `artifact(action="recall")` invocation (either direct
/// or wrapped inside `tool_search(action="call", name="artifact", ...)`), so session recall
/// does not self-match its own query traffic.
pub fn is_recall_self_call(call: &ToolCall) -> bool {
    let (name, args) = unwrap_tool_call(call);
    name == "artifact"
        && args
            .get("action")
            .and_then(Value::as_str)
            .is_some_and(|a| a.eq_ignore_ascii_case("recall"))
}

/// Produce a compact single-line deterministic summary (<= 200 chars) of a tool call & result.
/// Never allocates an LLM call, never blocks, and never mutates live KV-cache prefixes.
pub fn summarize_tool_call(call: Option<&ToolCall>, result: &ToolResult) -> String {
    let (tool_name, args) = match call {
        Some(tc) => unwrap_tool_call(tc),
        None => (result.name.as_str().to_owned(), Value::Null),
    };
    summarize_tool_call_parts(&tool_name, &args, &result_plain_text(result), result.is_error)
}

/// 供界面呈现与存档/回溯共用的确定性微摘要：与 `summarize_tool_call` 同一套实现，
/// 输入为已投影的工具名、参数、结果文本与成败标记（结果未到时不要调用）。
pub fn summarize_tool_call_parts(tool_name: &str, args: &Value, result_text: &str, is_error: bool) -> String {
    // tool_search(action="call") 包装调用拆到内层工具，与存档摘要同一拆法。
    if tool_name == "tool_search"
        && args.get("action").and_then(Value::as_str) == Some("call")
        && let Some(inner) = args.get("name").and_then(Value::as_str)
    {
        let inner_args = args.get("arguments").cloned().unwrap_or(Value::Null);
        return summarize_tool_call_parts(inner, &inner_args, result_text, is_error);
    }
    let trimmed = result_text.trim();
    let parsed_json: Option<Value> = if trimmed.starts_with('{') || trimmed.starts_with('[') {
        serde_json::from_str(trimmed).ok()
    } else {
        None
    };

    let summary = match tool_name {
        "read" => summarize_read(&args, trimmed, is_error),
        "search" => summarize_search(&args, trimmed, is_error),
        "write" => summarize_write(&args, trimmed, is_error),
        "edit" => summarize_edit(&args, trimmed, is_error),
        "bash" => summarize_bash(&args, parsed_json.as_ref(), trimmed, is_error),
        "ptc" => summarize_ptc(&args, parsed_json.as_ref(), trimmed, is_error),
        "web_fetch" => summarize_web_fetch(&args, parsed_json.as_ref(), trimmed, is_error),
        "web_search" => summarize_web_search(&args, parsed_json.as_ref(), trimmed, is_error),
        "arxiv_search" => summarize_arxiv(&args, parsed_json.as_ref(), trimmed, is_error),
        "memory" => summarize_memory(&args, parsed_json.as_ref(), trimmed, is_error),
        "evolve" => summarize_evolve(&args, parsed_json.as_ref(), trimmed, is_error),
        "verify" => summarize_verify(parsed_json.as_ref(), trimmed, is_error),
        "artifact" => summarize_artifact(&args, parsed_json.as_ref(), trimmed, is_error),
        "agent" => summarize_agent(&args, parsed_json.as_ref(), trimmed, is_error),
        "desktop_preview" => {
            summarize_desktop_preview(&args, parsed_json.as_ref(), trimmed, is_error)
        }
        "todo" => summarize_todo(&args, parsed_json.as_ref(), trimmed),
        "tool_search" => summarize_tool_search(&args, parsed_json.as_ref(), trimmed, is_error),
        _ => summarize_generic(&tool_name, &args, parsed_json.as_ref(), trimmed, is_error),
    };

    compact_line(&summary, MAX_SUMMARY_CHARS)
}

fn unwrap_tool_call(call: &ToolCall) -> (String, Value) {
    let raw_name = call.function.name.as_str();
    let args = call.function.arguments_value();
    if raw_name == "tool_search"
        && args.get("action").and_then(Value::as_str) == Some("call")
        && let Some(inner) = args.get("name").and_then(Value::as_str)
    {
        let inner_args = args.get("arguments").cloned().unwrap_or(Value::Null);
        return (inner.to_owned(), inner_args);
    }
    (raw_name.to_owned(), args)
}

fn result_plain_text(result: &ToolResult) -> String {
    let mut parts = Vec::new();
    for item in &result.content {
        let t = item.to_text("[media]");
        if !t.trim().is_empty() {
            parts.push(t);
        }
    }
    parts.join("\n")
}

fn leaf_name(raw: &str) -> String {
    let norm = raw.trim().replace('\\', "/");
    norm.rsplit('/').find(|s| !s.is_empty()).unwrap_or("?").to_owned()
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn first_nonempty_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
}

fn compact_line(input: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(input.len().min(max_chars + 4));
    let mut prev_ws = false;
    let mut count = 0usize;
    for ch in input.trim().chars() {
        let is_ws = ch.is_whitespace();
        if is_ws {
            if prev_ws {
                continue;
            }
            prev_ws = true;
            if count + 1 >= max_chars {
                out.push('…');
                return out;
            }
            out.push(' ');
            count += 1;
        } else {
            prev_ws = false;
            if count + 1 >= max_chars {
                out.push('…');
                return out;
            }
            out.push(ch);
            count += 1;
        }
    }
    out
}

fn summarize_read(args: &Value, text: &str, is_error: bool) -> String {
    let path = str_arg(args, "path").map(|p| leaf_name(&p)).unwrap_or_else(|| "?".into());
    if is_error {
        return format!("读取 {path} 失败");
    }
    if text.starts_with("[FILE_UNCHANGED_STUB:") {
        return format!("读取 {path} · 未变化");
    }
    let line_count = text.lines().count();
    format!("读取 {path} · {line_count} 行")
}

fn summarize_search(args: &Value, text: &str, is_error: bool) -> String {
    let mode = str_arg(args, "mode").unwrap_or(if args.get("filenames").and_then(Value::as_bool) == Some(true) {
        "filenames"
    } else {
        "grep"
    });
    let pat = str_arg(args, "pattern")
        .map(|s| compact_line(s, 18))
        .or_else(|| {
            args.get("queries").and_then(Value::as_array).map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .take(3)
                    .collect::<Vec<_>>()
                    .join(",")
            })
        })
        .unwrap_or_else(|| "*".into());
    if is_error {
        return format!("搜索 \"{pat}\" 失败");
    }
    let lines = text.lines().filter(|l| !l.trim().is_empty()).count();
    let spilled = if text.contains("blob:") { " · 已溢写" } else { "" };
    if mode == "filenames" {
        format!("查找文件 \"{pat}\" · {lines} 个{spilled}")
    } else {
        format!("搜索 \"{pat}\" · 命中 {lines} 行{spilled}")
    }
}

fn summarize_write(args: &Value, _text: &str, is_error: bool) -> String {
    let path = str_arg(args, "path").map(|p| leaf_name(&p)).unwrap_or_else(|| "?".into());
    if is_error {
        return format!("写入 {path} 失败");
    }
    format!("写入 {path}")
}

fn summarize_edit(args: &Value, _text: &str, is_error: bool) -> String {
    let path = str_arg(args, "path").map(|p| leaf_name(&p)).unwrap_or_else(|| "?".into());
    if is_error {
        return format!("修改 {path} 失败");
    }
    format!("修改 {path}")
}

fn bash_brief(cmd: &str) -> String {
    let mut rest = cmd.trim();
    while let Some(eq) = rest.find('=') {
        let head = rest[..eq].trim();
        if head.starts_with('$') && !head.contains(char::is_whitespace) {
            rest = rest[eq + 1..].trim();
        } else {
            break;
        }
    }
    let cmd = rest;
    let c = cmd.to_lowercase();
    let has = |k: &str| c.contains(k);
    let brief: String = if has("git commit") {
        "提交代码".into()
    } else if has("git push") {
        "推送远端".into()
    } else if has("git add") {
        "暂存改动".into()
    } else if has("install-ziagent") {
        "安装更新".into()
    } else if has("maint-map") && has("test") {
        "运行测试".into()
    } else if has("cargo test") || has("flutter test") || has("cargo nextest") {
        "运行测试".into()
    } else if has("cargo check") {
        "编译检查".into()
    } else if has("cargo build") {
        "构建".into()
    } else if has("dart analyze") || has("flutter analyze") {
        "静态检查".into()
    } else if has("git status") {
        "查看工作区".into()
    } else if has("git log") {
        "查看提交记录".into()
    } else if has("git diff") {
        "查看改动".into()
    } else if has("start-sleep") {
        "等待".into()
    } else if has("get-process") {
        "查看进程".into()
    } else if has("remove-item") || c.starts_with("rm ") || has(" rm -") {
        "删除文件".into()
    } else {
        let toks: Vec<&str> = cmd.split_whitespace().collect();
        let prog = toks.first().map(|t| leaf_name(t)).unwrap_or_else(|| "命令".into());
        match toks.get(1) {
            Some(sub) if sub.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_') && sub.len() <= 20 => format!("{prog} {sub}"),
            _ => prog,
        }
    };
    brief
}

fn summarize_bash(args: &Value, json: Option<&Value>, _text: &str, is_error: bool) -> String {
    let cmd = str_arg(args, "command")
        .or_else(|| str_arg(args, "program"))
        .unwrap_or_else(|| str_arg(args, "action").unwrap_or("exec"));
    let brief = bash_brief(first_nonempty_line(cmd));
    let outcome = if let Some(v) = json {
        let code = v
            .pointer("/job/exit_code")
            .or_else(|| v.get("exit_code"))
            .and_then(Value::as_i64);
        match code {
            Some(n) if n != 0 => format!("失败（exit={n}）"),
            Some(_) => String::new(),
            None if is_error => "失败".into(),
            None => String::new(),
        }
    } else if is_error {
        "失败".into()
    } else {
        String::new()
    };
    if outcome.is_empty() {
        brief
    } else {
        format!("{brief} · {outcome}")
    }
}

fn summarize_ptc(_args: &Value, json: Option<&Value>, _text: &str, is_error: bool) -> String {
    if let Some(v) = json {
        let s = v.get("script").unwrap_or(v);
        let calls = s.get("calls").and_then(Value::as_u64).unwrap_or(0);
        let failed = s.get("failed_calls").and_then(Value::as_u64).unwrap_or(0);
        if s.get("error").and_then(Value::as_str).is_some() || failed > 0 {
            return format!("运行脚本 · {calls} 次调用，{failed} 次失败");
        }
        return format!("运行脚本 · {calls} 次调用");
    }
    format!("运行脚本{}", if is_error { " · 失败" } else { "" })
}

fn summarize_web_fetch(args: &Value, json: Option<&Value>, _text: &str, is_error: bool) -> String {
    let url = str_arg(args, "url")
        .or_else(|| json.and_then(|v| v.get("url").and_then(Value::as_str)))
        .unwrap_or("?");
    let host = url.split('/').nth(2).unwrap_or(url);
    if let Some(v) = json {
        let status = v.get("status").and_then(Value::as_u64).unwrap_or(0);
        let blocked = v.get("blocked_reason").and_then(Value::as_str);
        return if let Some(b) = blocked {
            format!("抓取 {host} 失败（{b}）")
        } else {
            format!("抓取 {host} · HTTP {status}")
        };
    }
    format!("抓取 {host}{}", if is_error { " 失败" } else { "" })
}

fn summarize_web_search(args: &Value, json: Option<&Value>, _text: &str, is_error: bool) -> String {
    let q = str_arg(args, "query").map(|s| compact_line(s, 18)).unwrap_or_else(|| "?".into());
    if let Some(v) = json {
        let n = v.get("results").and_then(Value::as_array).map_or(0, Vec::len);
        return format!("联网搜索 \"{q}\" · {n} 条");
    }
    format!("联网搜索 \"{q}\"{}", if is_error { " 失败" } else { "" })
}

fn summarize_arxiv(args: &Value, json: Option<&Value>, _text: &str, is_error: bool) -> String {
    let q = str_arg(args, "query").map(|s| compact_line(s, 18)).unwrap_or_else(|| "?".into());
    if let Some(v) = json {
        let count = v.get("count").and_then(Value::as_u64).unwrap_or(0);
        let total = v.get("total_results").and_then(Value::as_u64).unwrap_or(count);
        return format!("检索论文 \"{q}\" · {total} 篇");
    }
    format!("检索论文 \"{q}\"{}", if is_error { " 失败" } else { "" })
}

fn summarize_memory(args: &Value, json: Option<&Value>, _text: &str, is_error: bool) -> String {
    let target = str_arg(args, "key").or_else(|| str_arg(args, "query")).unwrap_or("");
    let q = compact_line(target, 18);
    if let Some(v) = json {
        if let Some(recs) = v.get("records").and_then(Value::as_array) {
            return if q.is_empty() {
                format!("检索记忆 · {} 条", recs.len())
            } else {
                format!("检索记忆 \"{q}\" · {} 条", recs.len())
            };
        }
        let status = v.get("status").and_then(Value::as_str).unwrap_or("ok");
        return format!("记忆操作{}", if status == "ok" { String::new() } else { format!(" · {status}") });
    }
    format!("检索记忆{}", if is_error { "失败" } else { "" })
}

fn summarize_evolve(args: &Value, json: Option<&Value>, _text: &str, is_error: bool) -> String {
    let act = str_arg(args, "action").unwrap_or("status");
    let verb = match act {
        "create" => "创建",
        "update" => "更新",
        "promote" => "发布",
        "rollback" => "回滚",
        "feedback" => "反馈",
        _ => "查看",
    };
    if let Some(v) = json {
        if act == "status" {
            let skills = v.get("active_skills").and_then(Value::as_array).map_or(0, Vec::len);
            return format!("查看技能 · {skills} 个");
        }
        let outcome = if v.get("promoted").and_then(Value::as_bool) == Some(true) {
            "已发布"
        } else if v.get("rolled_back").and_then(Value::as_bool) == Some(true) {
            "已回滚"
        } else if v.get("updated").and_then(Value::as_bool) == Some(true) {
            "已更新"
        } else {
            ""
        };
        return if outcome.is_empty() {
            format!("技能{verb}")
        } else {
            format!("技能{verb} · {outcome}")
        };
    }
    format!("技能{verb}{}", if is_error { "失败" } else { "" })
}

fn summarize_verify(json: Option<&Value>, _text: &str, is_error: bool) -> String {
    if let Some(v) = json
        && let Some(checks) = v.get("checks").and_then(Value::as_array)
    {
        let pass = checks
            .iter()
            .filter(|c| matches!(c.get("status").and_then(Value::as_str), Some("pass" | "observed")))
            .count();
        return format!("校验 · {pass}/{} 通过", checks.len());
    }
    format!("校验{}", if is_error { "失败" } else { "" })
}

fn summarize_artifact(args: &Value, json: Option<&Value>, _text: &str, is_error: bool) -> String {
    if let Some(v) = json {
        if let Some(total) = v.get("total_matches").and_then(Value::as_u64) {
            let q = compact_line(str_arg(args, "query").unwrap_or(""), 18);
            return format!("回溯会话 \"{q}\" · {total} 处记录");
        }
        if let Some(list) = v.get("artifacts").and_then(Value::as_array) {
            return format!("查看产物 · {} 个", list.len());
        }
        if v.get("preview").and_then(Value::as_str).is_some() {
            return "读取产物".into();
        }
    }
    format!("查看产物{}", if is_error { "失败" } else { "" })
}

fn summarize_agent(args: &Value, json: Option<&Value>, _text: &str, is_error: bool) -> String {
    let act = str_arg(args, "action").unwrap_or("agent");
    let verb = match act {
        "spawn" | "fork" => "启动",
        "batch_tasks" => "批量委派",
        "send" => "联系",
        "wait" => "等待",
        _ => "查看",
    };
    if let Some(v) = json {
        if let Some(bots) = v.get("bots").and_then(Value::as_array) {
            return format!("查看子代理 · {} 个", bots.len());
        }
        if let Some(agents) = v.get("agents").and_then(Value::as_array) {
            let done = v.get("completed").and_then(Value::as_array).map_or(0, Vec::len);
            return format!("子代理进度 · {done}/{} 完成", agents.len());
        }
        let status = v
            .pointer("/task/status")
            .or_else(|| v.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("ok");
        let st = match status {
            "ok" | "completed" => "",
            "running" => "运行中",
            other => other,
        };
        return if st.is_empty() {
            format!("{verb}子代理")
        } else {
            format!("{verb}子代理 · {st}")
        };
    }
    format!("{verb}子代理{}", if is_error { "失败" } else { "" })
}

fn summarize_desktop_preview(args: &Value, json: Option<&Value>, _text: &str, is_error: bool) -> String {
    let act = str_arg(args, "action").unwrap_or("open");
    if let Some(v) = json {
        if act == "state" {
            let tabs = v.get("open_tabs").and_then(Value::as_array).map_or(0, Vec::len);
            return format!("查看预览 · {tabs} 个页签");
        }
        let title = v.get("title").and_then(Value::as_str).unwrap_or("");
        let short = compact_line(title, 14);
        return if short.is_empty() { "打开预览".into() } else { format!("打开预览 {short}") };
    }
    format!("预览操作{}", if is_error { "失败" } else { "" })
}

fn summarize_todo(_args: &Value, json: Option<&Value>, _text: &str) -> String {
    if let Some(v) = json
        && let Some(stats) = v.get("stats")
    {
        let done = stats.get("done").and_then(Value::as_u64).unwrap_or(0);
        let total = stats.get("total").and_then(Value::as_u64).unwrap_or(0);
        return format!("任务 {done}/{total} 完成");
    }
    "更新任务清单".into()
}

fn summarize_tool_search(args: &Value, json: Option<&Value>, _text: &str, is_error: bool) -> String {
    let act = str_arg(args, "action").unwrap_or("search");
    if let Some(v) = json {
        if let Some(caps) = v.get("capabilities").and_then(Value::as_array) {
            return format!("检索工具 · {} 个", caps.len());
        }
        if let Some(loaded) = v.get("loaded_tools").and_then(Value::as_array) {
            return format!("加载工具 · {} 个", loaded.len());
        }
    }
    let label = match act {
        "load" => "加载工具",
        "unload" => "卸载工具",
        "list" => "查看工具",
        _ => "检索工具",
    };
    format!("{label}{}", if is_error { "失败" } else { "" })
}

fn summarize_generic(tool: &str, args: &Value, _json: Option<&Value>, _text: &str, is_error: bool) -> String {
    let label = match tool {
        "code_nav" => "代码导航",
        "context_ctl" => "上下文",
        "ask_user_question" => "向你提问",
        "schedules" => "定时任务",
        other => other,
    };
    let hint = str_arg(args, "action")
        .or_else(|| str_arg(args, "path"))
        .or_else(|| str_arg(args, "query"))
        .map(|s| compact_line(s, 18))
        .unwrap_or_default();
    let hint = if hint.is_empty() { String::new() } else { format!(" {hint}") };
    format!("{label}{hint}{}", if is_error { " · 失败" } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use ziagent_core::message::{CallId, ToolFunction, ToolName, ToolResultContent};

    fn make_call(name: &str, args: Value) -> ToolCall {
        ToolCall::new(
            CallId::from_wire("c1"),
            ToolFunction::new(ToolName::new(name).unwrap(), args),
        )
    }

    fn make_result(name: &str, text: &str, is_error: bool) -> ToolResult {
        ToolResult {
            call: CallId::from_wire("c1"),
            name: ToolName::new(name).unwrap(),
            content: vec![ToolResultContent::text(text)],
            is_error,
        }
    }

    #[test]
    fn summarizes_bash_and_unwraps_tool_search_web_fetch() {
        let bash_call = make_call("bash", json!({"command": "cargo check --offline"}));
        let bash_res = make_result(
            "bash",
            &json!({"job": {"exit_code": 0, "elapsed_ms": 420, "status": "completed"}, "output": "Checking foo\nFinished dev"}).to_string(),
            false,
        );
        let s = summarize_tool_call(Some(&bash_call), &bash_res);
        assert!(s.contains("编译检查") && !s.contains("成功") && !s.contains("Finished"));

        let wrapped = make_call(
            "tool_search",
            json!({
                "action": "call",
                "name": "web_fetch",
                "arguments": {"url": "https://blog.rust-lang.org/post"}
            }),
        );
        let wf_res = make_result(
            "tool_search",
            &json!({"url": "https://blog.rust-lang.org/post", "status": 200, "total_chars": 8200, "content": "# Announcing Rust\nBody"}).to_string(),
            false,
        );
        let ws = summarize_tool_call(Some(&wrapped), &wf_res);
        assert!(ws.contains("抓取") && ws.contains("HTTP 200") && !ws.contains("Announcing"));
        let via_parts = summarize_tool_call_parts(
            "tool_search",
            &json!({"action": "call", "name": "web_search", "arguments": {"query": "rust borrow checker"}}),
            &json!({"results": [{"title": "Borrow Checker"}, {"title": "Lifetimes"}]}).to_string(),
            false,
        );
        assert!(via_parts.contains("联网搜索") && via_parts.contains("2 条") && !via_parts.contains("->"));
    }

    #[test]
    fn detects_recall_self_calls_direct_and_wrapped() {
        let direct = make_call("artifact", json!({"action": "recall", "query": "foo"}));
        assert!(is_recall_self_call(&direct));

        let wrapped = make_call(
            "tool_search",
            json!({"action": "call", "name": "artifact", "arguments": {"action": "recall", "query": "foo"}}),
        );
        assert!(is_recall_self_call(&wrapped));

        let normal = make_call("artifact", json!({"ref": "blob:abc.artifact"}));
        assert!(!is_recall_self_call(&normal));
    }
}
