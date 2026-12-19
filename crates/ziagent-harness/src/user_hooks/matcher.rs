//! Hook 事件 `matcher` 与 `if` 二次条件剪枝（未命中零进程/脚本启动开销）。
use glob::Pattern;
use regex::Regex;
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

fn regex_cache() -> &'static Mutex<HashMap<String, Option<Regex>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Regex>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn is_plain_list_matcher(raw: &str) -> bool {
    raw.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(b, b'_' | b'-' | b' ' | b',' | b'|' | b':')
    })
}

/// 评估 `matcher`（对齐 Claude Code 语义：空/`*` 全匹配、纯字母数字+`|`/`,` 走精确匹配、其他字符走正则）。
pub fn matches_target(matcher: Option<&str>, target: &str) -> bool {
    let Some(raw) = matcher.map(str::trim).filter(|s| !s.is_empty() && *s != "*") else {
        return true;
    };
    if is_plain_list_matcher(raw) {
        return raw
            .split(['|', ','])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .any(|item| item == target);
    }
    let mut guard = regex_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard.len() > 256 {
        guard.clear();
    }
    let compiled = guard
        .entry(raw.to_owned())
        .or_insert_with(|| Regex::new(raw).ok());
    compiled.as_ref().is_some_and(|re| re.is_match(target))
}

/// 评估工具 `if` 条件表达式，例如：`bash(git *)`、`edit(*.g.dart)`、`write(.env*)`。
pub fn matches_if_expr(if_expr: Option<&str>, tool_name: &str, args: &Value) -> bool {
    let Some(expr) = if_expr.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let Some((lhs, rest)) = expr.split_once('(') else {
        return expr.eq_ignore_ascii_case(tool_name);
    };
    let Some(pattern_raw) = rest.strip_suffix(')') else {
        return false;
    };
    if !lhs.trim().eq_ignore_ascii_case(tool_name) {
        return false;
    }
    let pat_str = pattern_raw.trim();
    if pat_str.is_empty() || pat_str == "*" {
        return true;
    }
    let Ok(glob_pat) = Pattern::new(pat_str) else {
        return false;
    };
    match tool_name.to_ascii_lowercase().as_str() {
        "bash" => {
            let cmd = args
                .get("command")
                .and_then(Value::as_str)
                .or_else(|| args.get("program").and_then(Value::as_str))
                .unwrap_or("")
                .trim();
            if cmd.is_empty() {
                return false;
            }
            if glob_pat.matches(cmd) {
                return true;
            }
            // 按复合子命令切分检查（&& / || / ; / |）
            for segment in split_shell_segments(cmd) {
                if glob_pat.matches(segment) {
                    return true;
                }
            }
            false
        }
        "read" | "write" | "edit" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .replace('\\', "/");
            if path.is_empty() {
                return false;
            }
            let file_name = path.rsplit('/').next().unwrap_or(&path);
            glob_pat.matches(&path) || glob_pat.matches(file_name)
        }
        "search" => {
            let target = args
                .get("pattern")
                .and_then(Value::as_str)
                .or_else(|| args.get("path").and_then(Value::as_str))
                .unwrap_or("");
            !target.is_empty() && glob_pat.matches(target)
        }
        _ => {
            let serialized = args.to_string();
            glob_pat.matches(&serialized)
        }
    }
}

fn split_shell_segments(cmd: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = cmd.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\'' && !in_double {
            in_single = !in_single;
            i += 1;
            continue;
        }
        if b == b'"' && !in_single {
            in_double = !in_double;
            i += 1;
            continue;
        }
        if !in_single && !in_double {
            let sep_len = if b == b';' || b == b'\n' {
                1
            } else if i + 1 < bytes.len()
                && ((b == b'&' && bytes[i + 1] == b'&') || (b == b'|' && bytes[i + 1] == b'|'))
            {
                2
            } else if b == b'|' {
                1
            } else {
                0
            };
            if sep_len > 0 {
                let seg = cmd[start..i].trim();
                if !seg.is_empty() {
                    out.push(seg);
                }
                i += sep_len;
                start = i;
                continue;
            }
        }
        i += 1;
    }
    let tail = cmd[start..].trim();
    if !tail.is_empty() {
        out.push(tail);
    }
    out
}

pub fn path_matches_any_glob(raw_path: &str, patterns: &[String]) -> bool {
    if patterns.is_empty() || raw_path.is_empty() {
        return false;
    }
    let norm = raw_path.replace('\\', "/");
    let file_name = norm.rsplit('/').next().unwrap_or(&norm);
    patterns.iter().any(|p| {
        Pattern::new(p.trim())
            .ok()
            .is_some_and(|pat| pat.matches(&norm) || pat.matches(file_name))
    })
}
