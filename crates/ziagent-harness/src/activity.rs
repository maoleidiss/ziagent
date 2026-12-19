//! 从当前 Run、协议阶段与已结算/并发工具投影语义活动状态（唯一投影真相）。
use serde::{Deserialize, Serialize};

use crate::live::{DisplayItem, SessionView};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ActivityNote {
    pub title: String,
    pub progress: String,
    pub next: String,
    pub issue: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolPresentation {
    pub action: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub category: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// 确定性 Tool Summary（与存档/回溯同一套微摘要，后端零模型成本生成；无结果时为空）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
}

pub(crate) fn describe_tool(
    name: &str,
    arguments: &serde_json::Value,
    result: Option<&str>,
    is_error: bool,
    changes: &[ziagent_core::tool::FileChange],
) -> ToolPresentation {
    let s = |k: &str| {
        arguments
            .get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let u = |k: &str| arguments.get(k).and_then(|v| v.as_u64());

    let (action, target, category) = match name {
        "read" => {
            let path = short_path(s("path").unwrap_or_default());
            let range = match (u("offset"), u("limit")) {
                (Some(offset), Some(limit)) => format!("{path}:{offset}..{}", offset + limit.saturating_sub(1)),
                (Some(offset), None) => format!("{path}:{offset}+"),
                (None, Some(limit)) => format!("{path}:1..{limit}"),
                (None, None) => path,
            };
            ("读取".to_owned(), range, "file")
        }
        "write" => ("写入".to_owned(), short_path(s("path").unwrap_or_default()), "edit"),
        "edit" => {
            let path = short_path(s("path").unwrap_or_default());
            let count = arguments.get("edits").and_then(|v| v.as_array()).map_or(0, Vec::len);
            let target = if count > 1 {
                format!("{path} ({count} 处)")
            } else {
                path
            };
            ("修改".to_owned(), target, "edit")
        }
        "search" => {
            let pat = s("pattern")
                .map(|p| format!("\"{p}\""))
                .or_else(|| {
                    arguments
                        .get("queries")
                        .and_then(|v| v.as_array())
                        .filter(|arr| !arr.is_empty())
                        .map(|arr| {
                            let preview: Vec<&str> = arr.iter().filter_map(|v| v.as_str()).take(2).collect();
                            if arr.len() > 2 {
                                format!("[{} +{}]", preview.join(" | "), arr.len() - 2)
                            } else {
                                format!("[{}]", preview.join(" | "))
                            }
                        })
                })
                .or_else(|| s("glob").map(str::to_owned))
                .or_else(|| s("mode").map(str::to_owned))
                .unwrap_or_default();
            let scope = s("path")
                .map(|p| format!(" · {}", short_path(p)))
                .unwrap_or_default();
            ("搜索".to_owned(), clip_text(&format!("{pat}{scope}"), 64), "search")
        }
        "bash" => {
            if let Some(act) = s("action").filter(|_| s("command").is_none() && s("program").is_none()) {
                let act_label = match act {
                    "wait" => "等待命令",
                    "kill" | "stop" => "终止命令",
                    "list" => "查看后台命令",
                    "output" | "read" => "读取命令输出",
                    _ => "管理命令",
                };
                let target = s("job_id").unwrap_or_default().to_owned();
                (act_label.to_owned(), target, "terminal")
            } else {
                let raw_cmd = s("program")
                    .map(|program| {
                        let args = arguments
                            .get("args")
                            .and_then(|v| v.as_array())
                            .map(|v| v.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(" "))
                            .unwrap_or_default();
                        if args.is_empty() {
                            program.to_owned()
                        } else {
                            format!("{program} {args}")
                        }
                    })
                    .or_else(|| s("command").map(str::to_owned))
                    .unwrap_or_default();
                let (act, tgt) = classify_shell_command(&raw_cmd);
                (act, tgt, "terminal")
            }
        }
        "ptc" => {
            // 活动行用通俗类别词呈现 PTC 编排调用构成（调用 N 个工具 · 读取 8 · 搜索 4），不暴露脚本原文与实现术语。
            let steps = crate::quality::extract_ptc_steps(arguments, result, is_error);
            if steps.is_empty() {
                let target = s("code")
                    .and_then(|code| {
                        code.lines()
                            .map(str::trim)
                            .find(|l| !l.is_empty() && !l.starts_with("//") && !l.starts_with("/*"))
                    })
                    .map(|l| clip_text(l, 56))
                    .or_else(|| s("script_id").or_else(|| s("action")).map(str::to_owned))
                    .unwrap_or_default();
                ("PTC 脚本".to_owned(), target, "code")
            } else {
                let total: u32 = steps.iter().map(|s| s.count.max(1)).sum();
                let mut cats: Vec<(&str, u32)> = Vec::new();
                for st in &steps {
                    // 子调用显示名先归一（readRaw→read、bashSafe→bash），用户只看到常驻工具类别词。
                    let label = match crate::quality::ptc_display_name(st.name.as_str()) {
                        "read" | "artifact" => "读取",
                        "search" | "code_nav" | "web_search" | "web_fetch" | "arxiv_search" => "搜索",
                        "bash" | "bash_background" => "命令",
                        "edit" | "write" => "修改",
                        "agent" => "子代理",
                        "memory" | "tool_search" | "context_ctl" => "检索",
                        _ => "其他工具",
                    };
                    let c = st.count.max(1);
                    if let Some(e) = cats.iter_mut().find(|(l, _)| *l == label) {
                        e.1 += c;
                    } else {
                        cats.push((label, c));
                    }
                }
                cats.sort_by(|a, b| b.1.cmp(&a.1));
                let detail = cats
                    .iter()
                    .map(|(l, c)| format!("{l} {c}"))
                    .collect::<Vec<_>>()
                    .join(" · ");
                (
                    "PTC 编排".to_owned(),
                    clip_text(&format!("调用 {total} 个工具（{detail}）"), 72),
                    "code",
                )
            }
        }
        "tool_search" => {
            let act = match s("action") {
                Some("load") => "加载工具",
                Some("unload") => "卸载工具",
                Some("list") => "列出工具",
                _ => "检索工具",
            };
            let target = s("name").or_else(|| s("query")).unwrap_or_default().to_owned();
            (act.to_owned(), clip_text(&target, 48), "skill")
        }
        "todo" => {
            let act = match s("action") {
                Some("set" | "create") => "制定任务清单",
                Some("clear") => "清空任务清单",
                _ => "更新任务进度",
            };
            let target = s("title")
                .map(|t| clip_text(t, 44))
                .or_else(|| {
                    arguments
                        .get("steps")
                        .and_then(|v| v.as_array())
                        .map(|a| format!("{} 项任务", a.len()))
                })
                .or_else(|| s("step_id").map(str::to_owned))
                .unwrap_or_default();
            (act.to_owned(), target, "todo")
        }
        "agent" => {
            let act = match s("action") {
                Some("spawn" | "fork") => "启动子代理",
                Some("batch_tasks") => "批量委派子代理",
                Some("send") => "联系子代理",
                Some("wait") => "等待子代理",
                Some("list") => "查看子代理",
                _ => "委派子代理",
            };
            let who = s("bot_name")
                .or_else(|| s("profile"))
                .or_else(|| s("agent_id"))
                .unwrap_or_default();
            let goal = arguments
                .get("task")
                .and_then(|t| t.get("goal"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or_default();
            let target = [who, goal]
                .into_iter()
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            (act.to_owned(), clip_text(&target, 56), "chat")
        }
        "ask_user_question" => {
            let q = arguments
                .get("questions")
                .and_then(|v| v.get(0))
                .and_then(|q| q.get("header").or_else(|| q.get("question")))
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            ("向你确认".to_owned(), clip_text(q, 48), "chat")
        }
        "web_search" => ("联网搜索".to_owned(), clip_text(s("query").unwrap_or_default(), 56), "globe"),
        "web_fetch" => {
            let url = s("url")
                .unwrap_or_default()
                .trim_start_matches("https://")
                .trim_start_matches("http://");
            ("抓取网页".to_owned(), clip_text(url, 56), "globe")
        }
        "arxiv_search" => ("检索论文".to_owned(), clip_text(s("query").unwrap_or_default(), 56), "globe"),
        "generate_image" => ("生成图片".to_owned(), clip_text(s("prompt").unwrap_or_default(), 56), "image"),
        "vcs" => {
            let sub = s("action").unwrap_or("status");
            let target = s("path").or_else(|| s("rev")).unwrap_or_default();
            ("查看仓库".to_owned(), clip_text(format!("{sub} {target}").trim(), 56), "git")
        }
        "code_nav" => {
            let sub = s("action").unwrap_or("定位");
            let path = short_path(s("path").unwrap_or_default());
            let loc = match u("line") {
                Some(line) if line > 0 => format!("{sub} {path}:{line}"),
                _ => format!("{sub} {path}"),
            };
            ("代码导航".to_owned(), clip_text(loc.trim(), 56), "code")
        }
        "memory" => {
            let act = match s("action") {
                Some("save" | "write" | "propose" | "upsert") => "保存记忆",
                Some("delete" | "remove") => "删除记忆",
                _ => "检索记忆",
            };
            let target = s("query").or_else(|| s("key")).or_else(|| s("title")).unwrap_or_default();
            (act.to_owned(), clip_text(target, 52), "brain")
        }
        "evolve" => {
            let act = match s("action") {
                Some("update_self") => "自主进化配置",
                Some("create_skill") => "沉淀进化技能",
                Some("feedback") => "记录技能反馈",
                Some("prune") => "淘汰低效技能",
                Some("rollback") => "回滚进化快照",
                _ => "查看进化状态",
            };
            let target = s("id").or_else(|| s("target_scope")).unwrap_or_default();
            (act.to_owned(), clip_text(target, 52), "brain")
        }
        "verify" => {
            let checks = arguments.get("checks").and_then(|v| v.as_array()).map_or(0, Vec::len);
            let target = if checks > 0 { format!("{checks} 项条件") } else { String::new() };
            ("校验结果".to_owned(), target, "todo")
        }
        "artifact" => {
            if s("action") == Some("recall") {
                ("回溯日志".to_owned(), clip_text(s("query").unwrap_or_default(), 48), "file")
            } else {
                ("读取产物".to_owned(), clip_text(s("ref").unwrap_or("最近产物"), 48), "file")
            }
        }
        "research_update" => {
            let act = match s("action") {
                Some("upsert_hypothesis") => "更新研究假说",
                Some("log_evidence") => "记录研究证据",
                Some("query") => "查询研究图谱",
                Some("fold_branch") => "折叠研究分支",
                Some("set_phase") => "切换探索阶段",
                Some("snapshot") => "记录研究快照",
                _ => "更新探索图谱",
            };
            let target = s("hypothesis_id")
                .or_else(|| s("claim"))
                .or_else(|| s("phase"))
                .or_else(|| s("query_view"))
                .or_else(|| s("original"))
                .unwrap_or_default();
            (act.to_owned(), clip_text(target, 48), "brain")
        }
        "desktop" => ("桌面操作".to_owned(), clip_text(s("action").or_else(|| s("title")).unwrap_or_default(), 48), "terminal"),
        "delegate_task" => {
            let act = match s("action") {
                Some("create_and_dispatch") => "新建并派活给 Bot",
                Some("dispatch") => "委派任务给 Bot",
                Some("list_bots") => "查看可用 Bot",
                Some("status") => "查看委派进度",
                Some("steer") => "向 Bot 补充指示",
                Some("cancel") => "取消委派任务",
                _ => "调度 Bot",
            };
            let target = s("title")
                .or_else(|| s("bot"))
                .or_else(|| {
                    arguments
                        .get("create_bot")
                        .and_then(|v| v.get("display_name").or_else(|| v.get("name")))
                        .and_then(|v| v.as_str())
                })
                .or_else(|| s("delegation_id"))
                .unwrap_or_default();
            (act.to_owned(), clip_text(target, 52), "chat")
        }
        "inspect_workspace_sessions" => {
            let act = match s("action") {
                Some("peek_summary") => "查看会话进展",
                Some("steer") => "遥控桌面会话",
                Some("stop") => "停止会话任务",
                _ => "查看桌面会话",
            };
            (act.to_owned(), clip_text(s("session_id").unwrap_or_default(), 48), "terminal")
        }
        "peer_node" => {
            let act = match s("action") {
                Some("list_peers") => "列出互联电脑",
                Some("list_sessions") => "查看远程电脑会话",
                Some("inspect_session") => "查看远程会话详情",
                Some("send_message") => "向远程电脑发消息",
                Some("delegate_task") => "跨机委派电脑执行",
                Some("sync_personal") => "跨机同步个人空间",
                _ => "跨机协同",
            };
            let target = s("title")
                .or_else(|| s("peer"))
                .or_else(|| s("session_id"))
                .unwrap_or_default();
            (act.to_owned(), clip_text(target, 48), "terminal")
        }
        "im_send" => {
            let act = match s("action") {
                Some("list_targets") => "列出可发送的远程聊天",
                Some("send") => "向远程聊天发消息/文件",
                _ => "远程渠道发送",
            };
            let target = s("target").or_else(|| s("platform")).unwrap_or_default();
            (act.to_owned(), clip_text(target, 48), "terminal")
        }
        "personal_moments" => {
            let act = match s("action") {
                Some("comment") => "回应动态",
                Some("add_tags") => "给动态补标签",
                Some("search") => "搜索动态",
                _ => "翻看动态",
            };
            let target = s("query").or_else(|| s("tag")).or_else(|| s("post_id")).unwrap_or_default();
            (act.to_owned(), clip_text(target, 48), "chat")
        }
        "personal_notes" => {
            let act = match s("action") {
                Some("create") => "记下笔记",
                Some("append") => "补充笔记",
                Some("update_tags") => "整理笔记标签",
                Some("toggle_pin") => "调整笔记置顶",
                Some("search") => "搜索笔记",
                _ => "查看笔记",
            };
            let target = s("title").or_else(|| s("query")).or_else(|| s("note_id")).unwrap_or_default();
            (act.to_owned(), clip_text(target, 48), "file")
        }
        "manage_schedules" => {
            let act = match s("action") {
                Some("create") => "创建定时任务",
                Some("update") => "调整定时任务",
                Some("toggle") => "开关定时任务",
                Some("delete") => "删除定时任务",
                Some("run_now") => "立即执行定时任务",
                Some("history") => "查看调度记录",
                _ => "查看定时任务",
            };
            let target = s("name").or_else(|| s("job_id")).unwrap_or_default();
            (act.to_owned(), clip_text(target, 48), "todo")
        }
        "personal_memory" => {
            let act = match s("action") {
                Some("save") => "记住生活细节",
                Some("update") => "更新个人记忆",
                Some("forget") => "清理旧记忆",
                _ => "回忆生活线索",
            };
            let target = s("query").or_else(|| s("category")).or_else(|| s("fact")).unwrap_or_default();
            (act.to_owned(), clip_text(target, 48), "brain")
        }
        other => {
            let clean = other
                .strip_prefix("ext__")
                .unwrap_or(other)
                .replace("__", " · ");
            let hint = s("path")
                .map(short_path)
                .or_else(|| s("query").map(str::to_owned))
                .or_else(|| s("name").map(str::to_owned))
                .or_else(|| s("title").map(str::to_owned))
                .unwrap_or_default();
            let target = if hint.is_empty() {
                clean
            } else {
                format!("{clean} · {hint}")
            };
            ("调用".to_owned(), clip_text(&target, 56), "tool")
        }
    };

    let outcome = if is_error {
        Some("失败".to_owned())
    } else if !changes.is_empty() {
        let added: usize = changes.iter().map(|c| c.added).sum();
        let removed: usize = changes.iter().map(|c| c.removed).sum();
        if added > 0 || removed > 0 {
            Some(format!("+{added} -{removed}"))
        } else {
            None
        }
    } else if result.is_some() && name == "verify" {
        Some("通过".to_owned())
    } else if name == "bash"
        && let Some(raw_res) = result
        && raw_res.contains("\"auto_backgrounded\":true")
    {
        if raw_res.contains("\"yielded_for_steer\":true") {
            Some("转后台响应".to_owned())
        } else {
            Some("已转后台".to_owned())
        }
    } else {
        None
    };

    // 模型自带说明统一走通用 intent_summary 必填字段（注册时注入、解码前剥离、
    // 呈现层读取），ptc 不再自带结构体字段与专用校验，避免第二套机制。
    let intent_summary = s("intent_summary")
        .or_else(|| {
            arguments
                .get("arguments")
                .and_then(|v| v.get("intent_summary"))
                .and_then(serde_json::Value::as_str)
        })
        .map(str::trim)
        .map(|v| v.trim_end_matches(&['.', '。'][..]).trim())
        .filter(|v| !v.is_empty())
        .map(|v| clip_text(v, 48));
    ToolPresentation {
        action,
        target,
        category: category.to_owned(),
        outcome,
        summary: intent_summary.unwrap_or_else(|| result.map(|r| ziagent_memory::summarize_tool_call_parts(name, arguments, r, is_error)).unwrap_or_default()),
    }
}

fn short_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = trimmed
        .split(['/', '\\'])
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() <= 2 {
        return parts.join("/");
    }
    let two = format!("{}/{}", parts[parts.len() - 2], parts[parts.len() - 1]);
    if two.chars().count() <= 38 {
        two
    } else {
        parts.last().copied().unwrap_or(trimmed).to_owned()
    }
}

fn clip_text(raw: &str, max_chars: usize) -> String {
    let compact = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() <= max_chars {
        compact
    } else {
        let mut out: String = compact.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn classify_shell_command(raw: &str) -> (String, String) {
    let mut cmd = raw.trim();
    for prefix in [
        "powershell -NoProfile -Command ",
        "powershell -Command ",
        "pwsh -NoProfile -Command ",
        "pwsh -Command ",
    ] {
        if let Some(rest) = cmd.strip_prefix(prefix) {
            cmd = rest.trim().trim_matches('"').trim_matches('\'');
            break;
        }
    }
    let compact = clip_text(cmd, 52);
    let lower = compact.to_ascii_lowercase();
    let action = if lower.starts_with("cargo clean")
        || ((lower.contains("remove-item") || lower.starts_with("rm "))
            && (lower.contains("target") || lower.contains("cache") || lower.contains(".dart_tool")))
    {
        "清理构建缓存"
    } else if lower.contains("cargo test")
        || lower.contains("flutter test")
        || lower.contains("pytest")
        || lower.contains("npm test")
        || lower.contains("vitest")
    {
        "运行测试"
    } else if lower.contains("cargo check")
        || lower.contains("cargo clippy")
        || lower.contains("dart analyze")
        || lower.contains("flutter analyze")
        || lower.contains("tsc ")
    {
        "检查代码"
    } else if lower.contains("cargo build")
        || lower.contains("flutter build")
        || lower.contains("npm run build")
    {
        "构建项目"
    } else if lower.starts_with("git status")
        || lower.starts_with("git diff")
        || lower.starts_with("git log")
        || lower.starts_with("git show")
    {
        "查看 Git 状态"
    } else if lower.starts_with("git add") || lower.starts_with("git commit") {
        "提交 Git 变更"
    } else if lower.starts_with("rg ")
        || lower.starts_with("grep ")
        || lower.starts_with("select-string")
    {
        "命令检索"
    } else if lower.starts_with("ls")
        || lower.starts_with("dir")
        || lower.starts_with("get-childitem")
    {
        "查看目录"
    } else if lower.starts_with("python") {
        "运行脚本"
    } else {
        "执行命令"
    };
    (action.to_owned(), compact)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunActivity {
    pub label: String,
    pub waiting: bool,
    #[serde(default)]
    pub active_count: usize,
    #[serde(default)]
    pub settled_tools: usize,
    #[serde(default)]
    pub failed_tools: usize,
    pub checkpoint: Option<ActivityNote>,
}

pub(crate) fn project(
    view: &SessionView,
    waiting_for_network: Option<&str>,
) -> Option<RunActivity> {
    if !view.busy && view.pending_question.is_none() {
        return None;
    }
    let tools = view
        .items
        .get(view.run_item_start..)
        .unwrap_or_default()
        .iter();
    let (mut settled, mut failed) = (0usize, 0usize);
    let mut running_names: Vec<&str> = Vec::new();
    for item in tools {
        if let DisplayItem::Tool {
            name,
            result,
            is_error,
            self_healed,
            ..
        } = item
        {
            if result.is_some() {
                settled += 1;
                if *is_error && !*self_healed {
                    failed += 1;
                }
            } else {
                running_names.push(name.as_str());
            }
        }
    }
    for item in &view.active_tools {
        if let Some(name) = tool_name(item) {
            running_names.push(name);
        }
    }
    let active_count = running_names.len();
    let (label, next, waiting): (String, &'static str, bool) = if view.pending_question.is_some() {
        ("等待你的回答".into(), "收到回答后继续处理", true)
    } else if waiting_for_network.is_some() {
        (
            "等待网络恢复，恢复后自动继续".into(),
            "恢复联网或代理连通后自动重新请求模型",
            true,
        )
    } else if view
        .compaction
        .as_ref()
        .is_some_and(|state| state.status == "running")
    {
        ("正在整理会话上下文".into(), "整理完成后继续当前任务", false)
    } else if active_count > 1 {
        let same_name = running_names.first().copied().filter(|first| {
            running_names.iter().all(|n| n == first)
        });
        let label = match same_name {
            Some("read") => format!("正在并行读取 {active_count} 个文件"),
            Some("search") => format!("正在并行检索 {active_count} 项"),
            Some("edit" | "write") => format!("正在并行修改 {active_count} 个文件"),
            Some("bash") => format!("正在并行运行 {active_count} 条命令"),
            Some("agent") => format!("正在并行委派 {active_count} 个子代理"),
            _ => format!("正在并行执行 {active_count} 项操作"),
        };
        (label, "并发完成后核对结果并推进下一步", false)
    } else if let Some(&name) = running_names.last() {
        let action = match name {
            "read" => "正在读取资料",
            "search" => "正在搜索工作区",
            "bash" => "正在等待命令执行完成",
            "write" | "edit" => "正在更新文件",
            "ptc" => "正在用 PTC 批量调用工具",
            "agent" => "正在处理协作任务",
            "tool_search" => "正在加载所需工具",
            "research_update" => "正在更新探索研究图谱",
            _ => "正在执行工具",
        };
        (action.into(), "收到结果后核对，再选择下一步", false)
    } else if !view.planning_tools.is_empty() {
        let n = view.planning_tools.len();
        let label = if n > 1 {
            format!("正在编排 {n} 项并行调用")
        } else {
            "正在准备工具调用".into()
        };
        (label, "检查参数后执行", false)
    } else if !view.partial_text.is_empty() {
        ("正在撰写回复".into(), "完成后继续或交付", false)
    } else if settled > 0 {
        ("正在思考".into(), "核对结果并决定是否需要继续", false)
    } else {
        ("正在思考".into(), "确定处理步骤后继续", false)
    };
    let checkpoint = if let Some(net_msg) = waiting_for_network
        && view.pending_question.is_none()
    {
        Some(ActivityNote {
            title: "网络连接中断，任务已自动挂起".to_owned(),
            progress: net_msg.to_owned(),
            next: next.to_owned(),
            issue: String::new(),
        })
    } else if !waiting && (view.task_elapsed_secs >= 12 || settled >= 4 || failed > 0) {
        let progress = if settled == 0 {
            "这一阶段正在处理，暂无已结算的工具结果".to_owned()
        } else {
            format!("已结算 {settled} 次工具调用")
        };
        let issue = if failed > 0 {
            format!("{failed} 次调用失败，可查看上方结果")
        } else {
            String::new()
        };
        Some(ActivityNote {
            title: String::new(),
            progress,
            next: next.to_owned(),
            issue,
        })
    } else {
        None
    };
    Some(RunActivity {
        label,
        waiting,
        active_count,
        settled_tools: settled,
        failed_tools: failed,
        checkpoint,
    })
}

fn tool_name(item: &DisplayItem) -> Option<&str> {
    match item {
        DisplayItem::Tool { name, .. } => Some(name),
        _ => None,
    }
}
