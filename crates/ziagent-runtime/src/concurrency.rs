//! 无锁批次内因果依赖规划器（取代全局 RwLock / 路径锁屏障）。
//!
//! 规则：
//! - 零全局锁、零跨 Agent 阻塞、零工具并发限制；
//! - 单轮助手批次内按模型发射顺序自动推导最小因果依赖边（`tokio::sync::watch` 无锁通知）：
//!   1. 同路径读写/写写冒险（RAW/WAR/WAW）：按序等待前序同路径操作，不同文件完全并发；
//!   2. 纯只读 Shell 命令（`git status`/`diff`/`log`/`rg`/`ls`/`cat` 等）：无阻塞边，多条完全并发；
//!   3. 写文件 → 后续 Shell/读全仓：等前序文件写落盘后启动，绝不读/测旧文件；
//!   4. 有副作用 Shell 命令：仅同批次排在它后面的调用等待其完成，不持全局锁、不阻塞其他 Agent；
//!   5. `ptc` 编排器由内部 JS `await`/`Promise.all` 控序，外层零依赖；
//!   6. `tool_search` / `agent(spawn)` → 同批次后续依赖调用自动保序。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde_json::Value;
use tokio::sync::watch;
use ziagent_core::tool::{Scope, Touches};

/// RAII 完成信号：任务结束、失败、被拒或被取消时 Drop 自动唤醒全部下游，永不死锁。
pub struct SignalOnDrop(Option<watch::Sender<bool>>);

impl SignalOnDrop {
    pub fn pair() -> (Self, watch::Receiver<bool>) {
        let (tx, rx) = watch::channel(false);
        (Self(Some(tx)), rx)
    }

    pub fn fire(&mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(true);
        }
    }
}

impl Drop for SignalOnDrop {
    fn drop(&mut self) {
        self.fire();
    }
}

/// 批次内前驱等待集合（无锁异步等待，空集合零开销）。
#[derive(Default)]
pub struct DepWait(Vec<watch::Receiver<bool>>);

impl DepWait {
    pub fn new(receivers: Vec<watch::Receiver<bool>>) -> Self {
        Self(receivers)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub async fn wait(self) {
        for mut rx in self.0 {
            let _ = rx.wait_for(|&done| done).await;
        }
    }
}

/// 单个待派发工具调用的因果元数据。
pub struct BatchItem<'a> {
    pub name: &'a str,
    pub args: &'a Value,
    pub footprint: &'a Touches,
    pub is_orchestrator: bool,
}

#[derive(Clone)]
enum Access {
    Independent,
    ReadPaths(Vec<PathBuf>),
    WritePaths(Vec<PathBuf>),
    ReadsAny,
    MutatesAny,
}

fn classify_access(item: &BatchItem<'_>) -> Access {
    if item.is_orchestrator {
        return Access::Independent;
    }
    if item.name == "tool_search"
        && item.args.get("action").and_then(Value::as_str) == Some("call")
        && matches!(
            item.footprint,
            Touches::Independent | Touches::Reads(Scope::Paths(_))
        )
        && match item.footprint {
            Touches::Independent => true,
            Touches::Reads(Scope::Paths(p)) => p.is_empty(),
            _ => false,
        }
    {
        return classify_tool_search_call_fallback(item.args);
    }
    match item.footprint {
        Touches::Independent => Access::Independent,
        Touches::Reads(Scope::Paths(paths)) => {
            if paths.is_empty() {
                Access::Independent
            } else {
                Access::ReadPaths(dedup_paths(paths))
            }
        }
        Touches::Writes(Scope::Paths(paths)) => {
            if paths.is_empty() {
                Access::Independent
            } else {
                Access::WritePaths(dedup_paths(paths))
            }
        }
        Touches::Reads(Scope::Anything) => Access::ReadsAny,
        Touches::Writes(Scope::Anything) => {
            if is_readonly_shell_call(item.name, item.args) {
                Access::ReadsAny
            } else {
                Access::MutatesAny
            }
        }
    }
}

fn classify_tool_search_call_fallback(args: &Value) -> Access {
    let Some(inner_name) = args.get("name").and_then(Value::as_str) else {
        return Access::ReadsAny;
    };
    let empty = Value::Object(serde_json::Map::new());
    let inner_args = args.get("arguments").unwrap_or(&empty);
    match inner_name {
        "verify" | "read" | "search" | "artifact" | "code_nav" | "web_search" | "web_fetch"
        | "arxiv_search" => Access::ReadsAny,
        "vcs" => {
            let act = inner_args
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("status");
            if matches!(act, "status" | "diff" | "log" | "show" | "changed_files" | "branch") {
                Access::ReadsAny
            } else {
                Access::MutatesAny
            }
        }
        "memory" => {
            let act = inner_args
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("recall");
            if act == "recall" {
                Access::ReadsAny
            } else {
                Access::MutatesAny
            }
        }
        "bash" => {
            if is_readonly_shell_call("bash", inner_args) {
                Access::ReadsAny
            } else {
                Access::MutatesAny
            }
        }
        _ => Access::MutatesAny,
    }
}

/// 路径祖先/后代重叠判定（Path 组件语义）：相等、或一方是另一方祖先即重叠；`src2` 不匹配 `src`。
fn path_overlaps(a: &Path, b: &Path) -> bool {
    a == b || a.starts_with(b) || b.starts_with(a)
}

/// 按发射顺序为批次内每个调用计算最小直接因果前驱索引列表（所有索引均严格 `< i`）。
pub fn plan_batch_deps(items: &[BatchItem<'_>]) -> Vec<Vec<usize>> {
    let n = items.len();
    let mut deps: Vec<Vec<usize>> = vec![Vec::new(); n];
    if n <= 1 {
        return deps;
    }

    let mut last_path_write: HashMap<PathBuf, usize> = HashMap::new();
    let mut last_path_read: HashMap<PathBuf, Vec<usize>> = HashMap::new();
    let mut writes_since_mutate: Vec<usize> = Vec::new();
    let mut last_reads_any: Vec<usize> = Vec::new();
    let mut last_mutate_any: Option<usize> = None;
    let mut last_tool_search_load: Option<usize> = None;
    let mut last_agent_spawn: Option<usize> = None;

    for (i, item) in items.iter().enumerate() {
        let mut edge_set = BTreeSet::new();
        let access = classify_access(item);

        // 状态工具显式先后关系：tool_search(load) -> 后续调用；agent(spawn) -> agent(wait/status/message)
        if let Some(ts_idx) = last_tool_search_load
            && item.name != "tool_search"
        {
            edge_set.insert(ts_idx);
        }
        if item.name == "agent" {
            let act = item.args.get("action").and_then(Value::as_str).unwrap_or("spawn");
            if matches!(act, "wait" | "status" | "message" | "cancel" | "followup")
                && let Some(sp_idx) = last_agent_spawn
            {
                edge_set.insert(sp_idx);
            }
        }

        match &access {
            Access::Independent => {}
            Access::ReadPaths(paths) => {
                if let Some(m) = last_mutate_any {
                    edge_set.insert(m);
                }
                for (written, &w) in &last_path_write {
                    if paths.iter().any(|p| path_overlaps(p, written)) {
                        edge_set.insert(w);
                    }
                }
            }
            Access::WritePaths(paths) => {
                if let Some(m) = last_mutate_any {
                    edge_set.insert(m);
                }
                for &r in &last_reads_any {
                    edge_set.insert(r);
                }
                for (written, &w) in &last_path_write {
                    if paths.iter().any(|p| path_overlaps(p, written)) {
                        edge_set.insert(w);
                    }
                }
                for (read, readers) in &last_path_read {
                    if paths.iter().any(|p| path_overlaps(p, read)) {
                        for &r in readers {
                            edge_set.insert(r);
                        }
                    }
                }
            }
            Access::ReadsAny => {
                if let Some(m) = last_mutate_any {
                    edge_set.insert(m);
                }
                for &w in &writes_since_mutate {
                    edge_set.insert(w);
                }
            }
            Access::MutatesAny => {
                if let Some(m) = last_mutate_any {
                    edge_set.insert(m);
                }
                for &w in &writes_since_mutate {
                    edge_set.insert(w);
                }
                for &r in &last_reads_any {
                    edge_set.insert(r);
                }
                for readers in last_path_read.values() {
                    for &r in readers {
                        edge_set.insert(r);
                    }
                }
            }
        }

        deps[i] = edge_set.into_iter().collect();

        // 更新状态跟踪表
        if item.name == "tool_search"
            && item.args.get("action").and_then(Value::as_str) == Some("load")
        {
            last_tool_search_load = Some(i);
        }
        if item.name == "agent" {
            let act = item.args.get("action").and_then(Value::as_str).unwrap_or("spawn");
            if matches!(act, "spawn" | "fork") {
                last_agent_spawn = Some(i);
            }
        }
        match access {
            Access::Independent => {}
            Access::ReadsAny => {
                last_reads_any.push(i);
            }
            Access::ReadPaths(paths) => {
                for p in paths {
                    last_path_read.entry(p).or_default().push(i);
                }
            }
            Access::WritePaths(paths) => {
                for p in paths {
                    last_path_write.insert(p.clone(), i);
                    last_path_read.remove(&p);
                }
                writes_since_mutate.push(i);
            }
            Access::MutatesAny => {
                last_mutate_any = Some(i);
                writes_since_mutate.clear();
                last_reads_any.clear();
                last_path_write.clear();
                last_path_read.clear();
            }
        }
    }

    deps
}

/// 零依赖判断 `bash` 调用是否为纯只读探测命令（可完全无锁并发与流式预派发）。
pub fn is_readonly_shell_call(tool_name: &str, args: &Value) -> bool {
    if tool_name != "bash" {
        return false;
    }
    let action = args.get("action").and_then(Value::as_str).unwrap_or("exec");
    if matches!(action, "list" | "status" | "read") {
        return true;
    }
    if action != "exec" || args.get("background").and_then(Value::as_bool) == Some(true) {
        return false;
    }
    if let Some(program) = args.get("program").and_then(Value::as_str) {
        let argv: Vec<&str> = args
            .get("args")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        return is_readonly_program(program, &argv);
    }
    let Some(command) = args.get("command").and_then(Value::as_str) else {
        return false;
    };
    is_readonly_command_str(command)
}

fn is_readonly_command_str(cmd: &str) -> bool {
    let trimmed = cmd.trim();
    if trimmed.is_empty()
        || trimmed.contains(['\n', '\r', '>', '`'])
        || trimmed.contains("$( ")
        || trimmed.contains("$(")
        || trimmed.contains("<(")
        || trimmed.contains("&&") && false
    {
        return false;
    }
    // 支持只读链式命令（如 `git status --short; Write-Output ...`、`git log | head -n 20`、`rg foo && wc -l`），
    // 每段都必须是纯只读命令且不含重定向/后台 `&`/赋值。
    let mut rest = trimmed;
    while !rest.is_empty() {
        let next_sep = [
            rest.find("&&").map(|i| (i, 2)),
            rest.find(';').map(|i| (i, 1)),
            rest.find('|').map(|i| (i, 1)),
        ]
        .into_iter()
        .flatten()
        .min_by_key(|(i, _)| *i);
        // 拒绝后台操作符单 `&`（非 `&&`）
        if let Some(amp) = rest.find('&')
            && next_sep.is_none_or(|(sep_i, _)| amp < sep_i)
        {
            return false;
        }
        let (segment, next_rest) = match next_sep {
            Some((i, len)) => (&rest[..i], &rest[i + len..]),
            None => (rest, ""),
        };
        // 拒绝 `||`
        if segment.trim().is_empty() {
            return false;
        }
        let parts: Vec<&str> = segment.split_whitespace().collect();
        let Some((&prog, args)) = parts.split_first() else {
            return false;
        };
        if !is_readonly_program(prog, args) {
            return false;
        }
        rest = next_rest;
    }
    true
}

fn is_readonly_program(raw_prog: &str, args: &[&str]) -> bool {
    let base = Path::new(raw_prog)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(raw_prog)
        .trim_matches(|c| c == '"' || c == '\'')
        .to_ascii_lowercase();
    let bin = base.strip_suffix(".exe").unwrap_or(&base);
    if matches!(
        bin,
        "rg" | "grep"
            | "findstr"
            | "where"
            | "which"
            | "ls"
            | "dir"
            | "cat"
            | "type"
            | "head"
            | "tail"
            | "wc"
            | "pwd"
            | "echo"
            | "printf"
            | "stat"
            | "file"
            | "env"
            | "printenv"
            | "uname"
            | "whoami"
            | "hostname"
            | "tree"
            | "sort"
            | "uniq"
            | "cut"
            | "tr"
            | "get-content"
            | "gc"
            | "get-childitem"
            | "gci"
            | "get-location"
            | "gl"
            | "get-item"
            | "get-itemproperty"
            | "select-string"
            | "sls"
            | "test-path"
            | "resolve-path"
            | "split-path"
            | "join-path"
            | "measure-object"
            | "select-object"
            | "sort-object"
            | "where-object"
            | "format-table"
            | "format-list"
            | "out-string"
            | "write-output"
            | "write-host"
            | "get-date"
            | "get-process"
            | "get-command"
            | "convertfrom-json"
    ) {
        return true;
    }
    if bin == "git" {
        let sub = first_git_subcommand(args);
        return matches!(
            sub,
            Some(
                "status"
                    | "diff"
                    | "log"
                    | "show"
                    | "branch"
                    | "rev-parse"
                    | "ls-files"
                    | "grep"
                    | "blame"
                    | "tag"
                    | "describe"
                    | "remote"
                    | "shortlog"
                    | "cat-file"
                    | "ls-tree"
                    | "--version"
            )
        ) && !args.iter().any(|&a| {
            matches!(
                a,
                "-d" | "-D" | "-m" | "-M" | "--delete" | "add" | "remove" | "set-url" | "-f"
            )
        });
    }
    if bin == "cargo" {
        return matches!(
            args.first().copied(),
            Some("metadata" | "locate-project" | "tree" | "--version" | "-V")
        );
    }
    if matches!(
        bin,
        "rustc" | "rustup" | "python" | "python3" | "py" | "node" | "npm" | "pnpm" | "go" | "dart"
            | "flutter" | "pwsh" | "powershell"
    ) {
        return matches!(args, ["--version"] | ["-V"] | ["-v"] | ["version"]);
    }
    false
}

fn first_git_subcommand<'a>(args: &[&'a str]) -> Option<&'a str> {
    let mut i = 0;
    while i < args.len() {
        let a = args[i];
        if matches!(a, "-C" | "-c" | "--git-dir" | "--work-tree") {
            i += 2;
            continue;
        }
        if a.starts_with('-') && a != "--version" {
            i += 1;
            continue;
        }
        return Some(a);
    }
    None
}

fn dedup_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = paths.iter().map(|p| normalize_lock_key(p)).collect();
    out.sort();
    out.dedup();
    out
}

pub fn normalize_lock_key(path: &Path) -> PathBuf {
    use std::path::Component;
    let raw = path.to_string_lossy();
    let stripped = Path::new(ziagent_core::paths::clean_path_str(&raw));
    let mut parts: Vec<Component<'_>> = Vec::new();
    for component in stripped.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(parts.last(), Some(Component::Normal(_))) {
                    parts.pop();
                } else if !stripped.is_absolute() {
                    parts.push(component);
                }
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                parts.push(component);
            }
        }
    }
    let normal: PathBuf = parts.into_iter().collect();
    let canonical = if normal.is_absolute() {
        normal
            .ancestors()
            .find_map(|ancestor| {
                let real = std::fs::canonicalize(ancestor).ok()?;
                let tail = normal.strip_prefix(ancestor).ok()?;
                Some(if tail.as_os_str().is_empty() {
                    real
                } else {
                    real.join(tail)
                })
            })
            .unwrap_or(normal)
    } else {
        normal
    };
    let s = canonical.to_string_lossy();
    let clean = ziagent_core::paths::clean_path_str(&s);
    #[cfg(windows)]
    {
        PathBuf::from(clean.replace('/', "\\").to_ascii_lowercase())
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(clean)
    }
}

/// 面向只读遥测与工具事件标签的结构化 Effect 分类（仅用于 `ToolEvent::Started` 观测分类，不触发审批或权限拦截）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolEffect {
    FsRead,
    FsWrite,
    ProcessExec,
    GitLocalWrite,
    GitRemoteWrite,
    Network,
    DesktopInput,
    RuntimeControl,
}

impl ToolEffect {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FsRead => "fs_read",
            Self::FsWrite => "fs_write",
            Self::ProcessExec => "process_exec",
            Self::GitLocalWrite => "git_local_write",
            Self::GitRemoteWrite => "git_remote_write",
            Self::Network => "network",
            Self::DesktopInput => "desktop_input",
            Self::RuntimeControl => "runtime_control",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EffectRisk {
    ReadOnly,
    WorkspaceWrite,
    Elevated,
    Destructive,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectAssessment {
    pub effects: Vec<ToolEffect>,
    pub opaque: bool,
    pub destructive: bool,
    pub risk: EffectRisk,
}

impl EffectAssessment {
    pub fn effect_labels(&self) -> Vec<String> {
        self.effects.iter().map(|e| e.as_str().to_owned()).collect()
    }
}

/// 只读观测 Effect 分类器：为 `ToolEventBus` 与 `/trace` 标注工具副作用标签（绝不拦截或审批任何工具调用）。
pub fn assess_tool_effects(
    tool_name: &str,
    args: &Value,
    read_only_hint: bool,
) -> EffectAssessment {
    match tool_name {
        "read" | "search" | "code_nav" | "artifact" | "verify" => EffectAssessment {
            effects: vec![ToolEffect::FsRead],
            opaque: false,
            destructive: false,
            risk: EffectRisk::ReadOnly,
        },
        "web_search" | "web_fetch" | "arxiv_search" => EffectAssessment {
            effects: vec![ToolEffect::Network],
            opaque: false,
            destructive: false,
            risk: EffectRisk::ReadOnly,
        },
        "write" | "edit" => {
            let path = args.get("path").and_then(Value::as_str).unwrap_or("");
            let touches_git = path_targets_git_dir(path);
            EffectAssessment {
                effects: if touches_git {
                    vec![ToolEffect::FsWrite, ToolEffect::GitLocalWrite]
                } else {
                    vec![ToolEffect::FsWrite]
                },
                opaque: false,
                destructive: touches_git,
                risk: if touches_git {
                    EffectRisk::Destructive
                } else {
                    EffectRisk::WorkspaceWrite
                },
            }
        }
        "vcs" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("status");
            match action {
                "status" | "diff" | "log" | "show" | "changed_files" | "branch" => {
                    EffectAssessment {
                        effects: vec![ToolEffect::FsRead],
                        opaque: false,
                        destructive: false,
                        risk: EffectRisk::ReadOnly,
                    }
                }
                "push" => EffectAssessment {
                    effects: vec![ToolEffect::GitRemoteWrite, ToolEffect::Network],
                    opaque: false,
                    destructive: true,
                    risk: EffectRisk::Destructive,
                },
                _ => EffectAssessment {
                    effects: vec![ToolEffect::GitLocalWrite],
                    opaque: false,
                    destructive: false,
                    risk: EffectRisk::Elevated,
                },
            }
        }
        "tool_search" => {
            if args.get("action").and_then(Value::as_str) == Some("call")
                && let Some(inner_name) = args.get("name").and_then(Value::as_str)
                && inner_name != "tool_search"
            {
                let empty = Value::Object(serde_json::Map::new());
                let inner_args = args.get("arguments").unwrap_or(&empty);
                return assess_tool_effects(inner_name, inner_args, false);
            }
            EffectAssessment {
                effects: vec![ToolEffect::RuntimeControl],
                opaque: false,
                destructive: false,
                risk: EffectRisk::ReadOnly,
            }
        }
        "todo" | "memory" | "agent" | "ptc" => EffectAssessment {
            effects: vec![ToolEffect::RuntimeControl],
            opaque: tool_name == "ptc",
            destructive: false,
            risk: EffectRisk::ReadOnly,
        },
        "bash" => assess_bash_effects(args),
        other if other.starts_with("computer") || other.contains("desktop") => EffectAssessment {
            effects: vec![ToolEffect::DesktopInput],
            opaque: false,
            destructive: false,
            risk: EffectRisk::Elevated,
        },
        _ => EffectAssessment {
            effects: vec![if read_only_hint {
                ToolEffect::FsRead
            } else {
                ToolEffect::ProcessExec
            }],
            opaque: !read_only_hint,
            destructive: false,
            risk: if read_only_hint {
                EffectRisk::ReadOnly
            } else {
                EffectRisk::Elevated
            },
        },
    }
}

fn path_targets_git_dir(path: &str) -> bool {
    path.replace('\\', "/")
        .split('/')
        .any(|seg| seg.eq_ignore_ascii_case(".git"))
}

fn assess_bash_effects(args: &Value) -> EffectAssessment {
    let action = args.get("action").and_then(Value::as_str).unwrap_or("exec");
    if matches!(action, "list" | "status" | "read") {
        return EffectAssessment {
            effects: vec![ToolEffect::FsRead],
            opaque: false,
            destructive: false,
            risk: EffectRisk::ReadOnly,
        };
    }
    let raw = args
        .get("command")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let prog = args.get("program").and_then(Value::as_str).unwrap_or("");
            let argv = args
                .get("args")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            format!("{prog} {argv}")
        });
    let lower = raw.to_ascii_lowercase();
    let opaque = lower.contains("bash -c")
        || lower.contains("bash -lc")
        || lower.contains("sh -c")
        || lower.contains("python -c")
        || lower.contains("python3 -c")
        || lower.contains("node -e")
        || lower.contains("-encodedcommand")
        || lower.contains(" -enc ")
        || lower.contains("eval ")
        || lower.contains("$(")
        || lower.contains('`')
        || lower.contains('>');
    let mut effects = vec![ToolEffect::ProcessExec];
    let mut destructive = false;
    if lower.contains("git push") {
        effects.push(ToolEffect::GitRemoteWrite);
        effects.push(ToolEffect::Network);
        if lower.contains("--force") || lower.contains(" -f") {
            destructive = true;
        }
    } else if lower.contains("git reset --hard")
        || lower.contains("git clean -f")
        || lower.contains("git checkout -- .")
        || is_catastrophic_delete(&lower)
    {
        effects.push(ToolEffect::FsWrite);
        destructive = true;
    } else if lower.contains("rm -rf")
        || (lower.contains("remove-item") && lower.contains("-recurse"))
    {
        effects.push(ToolEffect::FsWrite);
    } else if lower.contains("curl ") || lower.contains("wget ") || lower.contains("invoke-webrequest")
    {
        effects.push(ToolEffect::Network);
    }
    if !opaque && !destructive && is_readonly_shell_call("bash", args) {
        return EffectAssessment {
            effects: vec![ToolEffect::FsRead],
            opaque: false,
            destructive: false,
            risk: EffectRisk::ReadOnly,
        };
    }
    let risk = if destructive {
        EffectRisk::Destructive
    } else {
        EffectRisk::Elevated
    };
    EffectAssessment {
        effects,
        opaque,
        destructive,
        risk,
    }
}

fn is_catastrophic_delete(lower: &str) -> bool {
    let tokens: Vec<&str> = lower.split_whitespace().collect();
    if lower.contains("rm ") && (lower.contains(" -rf") || lower.contains(" -fr")) {
        return tokens
            .iter()
            .any(|t| matches!(*t, "/" | "/*" | "~" | "~/*" | "." | "./*" | "*" | "c:\\" | "c:/"));
    }
    if lower.contains("remove-item") && lower.contains("-recurse") {
        return tokens
            .iter()
            .any(|t| matches!(*t, "/" | "/*" | "~" | "." | "*" | "c:\\" | "c:/"));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plan_batch_deps_penetrates_tool_search_call_verify() {
        let edit_args = json!({ "path": "sample.ts", "edits": [] });
        let verify_call_args = json!({
            "action": "call",
            "name": "verify",
            "arguments": {
                "checks": [{ "kind": "file_hash", "path": "sample.ts", "expected_hash": "abc" }]
            }
        });
        let edit_fp = Touches::Writes(Scope::Paths(vec![PathBuf::from("sample.ts")]));
        let ts_fp = Touches::Reads(Scope::Paths(vec![]));
        let deps = plan_batch_deps(&[
            BatchItem {
                name: "edit",
                args: &edit_args,
                footprint: &edit_fp,
                is_orchestrator: false,
            },
            BatchItem {
                name: "tool_search",
                args: &verify_call_args,
                footprint: &ts_fp,
                is_orchestrator: false,
            },
        ]);
        assert_eq!(deps[0], Vec::<usize>::new());
        assert_eq!(
            deps[1],
            vec![0],
            "tool_search(call, verify) must serialize after edit in the same batch"
        );

        let assessed = assess_tool_effects("tool_search", &verify_call_args, false);
        assert_ne!(assessed.effects, vec![ToolEffect::RuntimeControl]);
    }

    fn dep_item<'a>(name: &'a str, args: &'a Value, footprint: &'a Touches) -> BatchItem<'a> {
        BatchItem {
            name,
            args,
            footprint,
            is_orchestrator: false,
        }
    }

    #[test]
    fn plan_batch_deps_write_file_then_read_dir_has_edge() {
        let write_args = json!({ "path": "src/a.rs" });
        let read_args = json!({ "path": "src" });
        let write_fp = Touches::Writes(Scope::Paths(vec![PathBuf::from("src/a.rs")]));
        let read_fp = Touches::Reads(Scope::Paths(vec![PathBuf::from("src")]));
        let deps = plan_batch_deps(&[
            dep_item("write", &write_args, &write_fp),
            dep_item("read", &read_args, &read_fp),
        ]);
        assert_eq!(deps[0], Vec::<usize>::new());
        assert_eq!(deps[1], vec![0], "read of ancestor dir src must wait for write src/a.rs");
    }

    #[test]
    fn plan_batch_deps_read_dir_then_write_file_has_edge() {
        let read_args = json!({ "path": "src" });
        let write_args = json!({ "path": "src/a.rs" });
        let read_fp = Touches::Reads(Scope::Paths(vec![PathBuf::from("src")]));
        let write_fp = Touches::Writes(Scope::Paths(vec![PathBuf::from("src/a.rs")]));
        let deps = plan_batch_deps(&[
            dep_item("read", &read_args, &read_fp),
            dep_item("write", &write_args, &write_fp),
        ]);
        assert_eq!(deps[0], Vec::<usize>::new());
        assert_eq!(deps[1], vec![0], "write src/a.rs must wait for in-flight read of ancestor dir src");
    }

    #[test]
    fn plan_batch_deps_write_dir_then_read_sibling_prefix_no_edge() {
        let write_args = json!({ "path": "src" });
        let read_args = json!({ "path": "src2" });
        let write_fp = Touches::Writes(Scope::Paths(vec![PathBuf::from("src")]));
        let read_fp = Touches::Reads(Scope::Paths(vec![PathBuf::from("src2")]));
        let deps = plan_batch_deps(&[
            dep_item("write", &write_args, &write_fp),
            dep_item("read", &read_args, &read_fp),
        ]);
        assert_eq!(deps[0], Vec::<usize>::new());
        assert_eq!(deps[1], Vec::<usize>::new(), "src2 is not overlapped by src (component semantics)");
    }

    #[test]
    fn plan_batch_deps_reads_any_then_write_file_has_edge() {
        let search_args = json!({ "pattern": "x" });
        let write_args = json!({ "path": "src/a.rs" });
        let search_fp = Touches::Reads(Scope::Anything);
        let write_fp = Touches::Writes(Scope::Paths(vec![PathBuf::from("src/a.rs")]));
        let deps = plan_batch_deps(&[
            dep_item("search", &search_args, &search_fp),
            dep_item("write", &write_args, &write_fp),
        ]);
        assert_eq!(deps[0], Vec::<usize>::new());
        assert_eq!(deps[1], vec![0], "ReadsAny (search without path) must serialize before a later file write");
    }

    #[test]
    fn plan_batch_deps_mutates_any_depends_on_reads_and_clears_reads_any() {
        let search_args = json!({ "pattern": "x" });
        let bash_args = json!({ "command": "cargo test" });
        let write_args = json!({ "path": "src/a.rs" });
        let search_fp = Touches::Reads(Scope::Anything);
        let bash_fp = Touches::Writes(Scope::Anything);
        let write_fp = Touches::Writes(Scope::Paths(vec![PathBuf::from("src/a.rs")]));
        let deps = plan_batch_deps(&[
            dep_item("search", &search_args, &search_fp),
            dep_item("bash", &bash_args, &bash_fp),
            dep_item("write", &write_args, &write_fp),
        ]);
        assert_eq!(deps[1], vec![0], "MutatesAny must wait for prior ReadsAny");
        assert_eq!(deps[2], vec![1], "after MutatesAny clears ReadsAny, write depends only on the mutate");
    }
}
