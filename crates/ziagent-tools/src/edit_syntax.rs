//! `edit` 工具轻量语法/定界符预警与 V4A patch 归一化辅助模块。
use std::fmt::Write as _;
use std::path::Path;

pub(crate) fn normalize_v4a_patch(
    raw: &str,
    file_text: &str,
    loose_key: fn(&str) -> String,
) -> String {
    let trimmed = raw.trim();
    if !trimmed.contains("*** Begin Patch") && !trimmed.contains("*** Update File:") {
        return raw.to_owned();
    }
    let mut hunk_lines: Vec<Vec<String>> = Vec::new();
    let mut current: Option<Vec<String>> = None;
    for line in trimmed.lines() {
        if line.starts_with("*** Begin Patch")
            || line.starts_with("*** End Patch")
            || line.starts_with("*** Update File:")
            || line.starts_with("*** Add File:")
            || line.starts_with("*** Delete File:")
            || line.starts_with("*** End of File")
        {
            continue;
        }
        if line.starts_with("@@") {
            if let Some(h) = current.take()
                && !h.is_empty()
            {
                hunk_lines.push(h);
            }
            current = Some(Vec::new());
            continue;
        }
        if line.starts_with(' ') || line.starts_with('+') || line.starts_with('-') {
            current.get_or_insert_with(Vec::new).push(line.to_owned());
        }
    }
    if let Some(h) = current
        && !h.is_empty()
    {
        hunk_lines.push(h);
    }
    if hunk_lines.is_empty() {
        return raw.to_owned();
    }
    let file_lines: Vec<&str> = file_text.lines().collect();
    let mut out = String::from("--- a/file\n+++ b/file\n");
    for hunk in hunk_lines {
        let old_lines: Vec<&str> = hunk
            .iter()
            .filter_map(|l| {
                if l.starts_with(' ') || l.starts_with('-') {
                    Some(&l[1..])
                } else {
                    None
                }
            })
            .collect();
        let new_count = hunk
            .iter()
            .filter(|l| l.starts_with(' ') || l.starts_with('+'))
            .count();
        let old_count = old_lines.len();
        let start_1 = if old_lines.is_empty() {
            1
        } else {
            file_lines
                .windows(old_count)
                .position(|w| {
                    w.iter()
                        .zip(&old_lines)
                        .all(|(a, b)| loose_key(a) == loose_key(b))
                })
                .map_or(1, |idx| idx + 1)
        };
        let _ = writeln!(out, "@@ -{start_1},{old_count} +{start_1},{new_count} @@");
        for l in hunk {
            out.push_str(&l);
            out.push('\n');
        }
    }
    out
}

/// 零外部依赖快速语法/定界符检查（JSON 严格校验 + 常见代码文件括号配对扫描），帮助模型同轮即刻自纠。
pub(crate) fn fast_syntax_warning(path: &Path, text: &str) -> Option<String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)?;
    if ext == "json" {
        if let Err(err) = serde_json::from_str::<serde_json::Value>(text) {
            return Some(format!("JSON syntax error: {err}"));
        }
        return None;
    }
    if !matches!(
        ext.as_str(),
        "rs" | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "dart"
            | "go"
            | "c"
            | "cpp"
            | "h"
            | "hpp"
            | "java"
            | "kt"
            | "cs"
    ) {
        return None;
    }
    let bytes = text.as_bytes();
    let mut stack: Vec<(u8, usize)> = Vec::new();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut in_str: Option<u8> = None;
    let mut in_line_comment = false;
    let mut block_comment_depth = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            in_line_comment = false;
            i += 1;
            continue;
        }
        if in_line_comment {
            i += 1;
            continue;
        }
        if block_comment_depth > 0 {
            if b == b'/' && bytes.get(i + 1) == Some(&b'*') && ext == "rs" {
                block_comment_depth += 1;
                i += 2;
                continue;
            }
            if b == b'*' && bytes.get(i + 1) == Some(&b'/') {
                block_comment_depth -= 1;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if let Some(q) = in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_str = None;
            }
            i += 1;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            in_line_comment = true;
            i += 2;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            block_comment_depth = 1;
            i += 2;
            continue;
        }
        if ext == "rs" && b == b'r' {
            let mut j = i + 1;
            while bytes.get(j) == Some(&b'#') {
                j += 1;
            }
            if bytes.get(j) == Some(&b'"') {
                let hashes = j - (i + 1);
                let mut k = j + 1;
                let mut closed = false;
                while k < bytes.len() {
                    if bytes[k] == b'\n' {
                        line += 1;
                    }
                    if bytes[k] == b'"'
                        && bytes
                            .get(k + 1..k + 1 + hashes)
                            .is_some_and(|s| s.iter().all(|&c| c == b'#'))
                    {
                        i = k + 1 + hashes;
                        closed = true;
                        break;
                    }
                    k += 1;
                }
                if closed {
                    continue;
                }
                return Some(format!(
                    "possible unclosed raw string starting near line {line}"
                ));
            }
        }
        if b == b'"' || (b == b'`' && matches!(ext.as_str(), "ts" | "tsx" | "js" | "jsx" | "go")) {
            in_str = Some(b);
            i += 1;
            continue;
        }
        if b == b'\'' {
            if ext == "rs" {
                if bytes.get(i + 1) == Some(&b'\\') {
                    let mut k = i + 2;
                    while k < bytes.len() && bytes[k] != b'\'' && bytes[k] != b'\n' && k < i + 12 {
                        k += 1;
                    }
                    if bytes.get(k) == Some(&b'\'') {
                        i = k + 1;
                        continue;
                    }
                } else if bytes.get(i + 2) == Some(&b'\'') {
                    i += 3;
                    continue;
                }
                i += 1;
                continue;
            }
            in_str = Some(b'\'');
            i += 1;
            continue;
        }
        match b {
            b'{' | b'(' | b'[' => stack.push((b, line)),
            b'}' | b')' | b']' => {
                let expected = match b {
                    b'}' => b'{',
                    b')' => b'(',
                    _ => b'[',
                };
                match stack.pop() {
                    Some((open, _)) if open == expected => {}
                    Some((open, open_line)) => {
                        return Some(format!(
                            "mismatched `{}` at line {line} (expected closing for `{}` opened at line {open_line})",
                            b as char, open as char
                        ));
                    }
                    None => {
                        return Some(format!("unmatched closing `{}` at line {line}", b as char));
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    if let Some((open, open_line)) = stack.last() {
        return Some(format!(
            "unclosed `{}` opened at line {open_line} ({} unclosed delimiter(s))",
            *open as char,
            stack.len()
        ));
    }
    None
}
