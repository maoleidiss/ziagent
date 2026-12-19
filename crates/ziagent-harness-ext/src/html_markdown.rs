//! 零外部 HTML 解析依赖的纯 Rust HTML → Markdown / 纯文本转换器。

pub fn decode_entities(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';').filter(|&pos| pos > 0 && pos <= 12) {
            let entity = &after[..semi];
            if let Some(ch) = decode_named_or_numeric(entity) {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn decode_named_or_numeric(entity: &str) -> Option<char> {
    if let Some(hex) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
        return u32::from_str_radix(hex, 16).ok().and_then(char::from_u32);
    }
    if let Some(dec) = entity.strip_prefix('#') {
        return dec.parse::<u32>().ok().and_then(char::from_u32);
    }
    match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        "mdash" => Some('—'),
        "ndash" => Some('–'),
        "hellip" => Some('…'),
        "laquo" => Some('«'),
        "raquo" => Some('»'),
        "lsquo" => Some('‘'),
        "rsquo" => Some('’'),
        "ldquo" => Some('“'),
        "rdquo" => Some('”'),
        "copy" => Some('©'),
        "reg" => Some('®'),
        "trade" => Some('™'),
        "times" => Some('×'),
        "divide" => Some('÷'),
        _ => None,
    }
}

fn is_omitted_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script"
            | "style"
            | "noscript"
            | "iframe"
            | "object"
            | "embed"
            | "svg"
            | "template"
            | "head"
    )
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "details"
            | "dialog"
            | "div"
            | "dl"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "header"
            | "main"
            | "nav"
            | "p"
            | "section"
            | "summary"
    )
}

fn is_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link" | "meta"
            | "param" | "source" | "track" | "wbr"
    )
}

fn find_tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn parse_attr(attrs: &str, name: &str) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let bytes = attrs.as_bytes();
    let lbytes = lower.as_bytes();
    let target = name.as_bytes();
    let mut i = 0;
    while i < lbytes.len() {
        while i < lbytes.len() && lbytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= lbytes.len() {
            break;
        }
        let key_start = i;
        while i < lbytes.len() && !lbytes[i].is_ascii_whitespace() && lbytes[i] != b'=' {
            i += 1;
        }
        let key = &lbytes[key_start..i];
        while i < lbytes.len() && lbytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut val = String::new();
        if i < lbytes.len() && lbytes[i] == b'=' {
            i += 1;
            while i < lbytes.len() && lbytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < lbytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let vstart = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                val = String::from_utf8_lossy(&bytes[vstart..i]).into_owned();
                if i < bytes.len() {
                    i += 1;
                }
            } else {
                let vstart = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                val = String::from_utf8_lossy(&bytes[vstart..i]).into_owned();
            }
        }
        if key == target {
            return Some(decode_entities(&val));
        }
    }
    None
}

fn has_attr_flag(attrs: &str, name: &str) -> bool {
    let lower = attrs.to_ascii_lowercase();
    lower
        .split_whitespace()
        .any(|tok| tok == name || tok.starts_with(&format!("{name}=")))
}

fn sanitize_destination(raw: &str, base: Option<&url::Url>) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("javascript:")
        || lower.starts_with("vbscript:")
        || lower.starts_with("data:")
    {
        return None;
    }
    let resolved = if let Some(base) = base {
        base.join(trimmed)
            .map(|u| u.to_string())
            .unwrap_or_else(|_| trimmed.to_owned())
    } else {
        trimmed.to_owned()
    };
    Some(resolved.replace('(', "%28").replace(')', "%29"))
}

struct ListFrame {
    ordered: bool,
    next: usize,
}

struct TableState {
    rows: Vec<Vec<String>>,
    current_row: Option<Vec<String>>,
    cell_buf: Option<String>,
}

/// 零分配 ASCII 大小写无关子串查找，避免每个 `<script>`/`<style>` 把数 MB 剩余 HTML 整篇 `to_ascii_lowercase()` 拷贝。
fn find_ascii_ci(haystack: &[u8], needle_lower: &[u8]) -> Option<usize> {
    let n = needle_lower.len();
    if n == 0 || haystack.len() < n {
        return None;
    }
    let first = needle_lower[0];
    let first_upper = first.to_ascii_uppercase();
    let end = haystack.len() - n;
    let mut i = 0;
    while i <= end {
        let b = haystack[i];
        if (b == first || b == first_upper)
            && haystack[i..i + n].eq_ignore_ascii_case(needle_lower)
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

enum HtmlAdvance {
    Proceed,
    Continue,
    Break,
}

fn advance_raw_skip_or_comment(
    html: &str,
    bytes: &[u8],
    i: &mut usize,
    raw_skip_until: &mut Option<&'static str>,
) -> HtmlAdvance {
    if let Some(close_tag) = *raw_skip_until {
        if let Some(pos) = find_ascii_ci(&bytes[*i..], close_tag.as_bytes()) {
            let after = *i + pos + close_tag.len();
            if let Some(end) = find_tag_end(bytes, after) {
                *i = end + 1;
                *raw_skip_until = None;
                return HtmlAdvance::Continue;
            }
        }
        return HtmlAdvance::Break;
    }
    if bytes[*i] == b'<' && html[*i..].starts_with("<!--") {
        if let Some(end) = html[*i + 4..].find("-->") {
            *i += 4 + end + 3;
            return HtmlAdvance::Continue;
        }
        return HtmlAdvance::Break;
    }
    HtmlAdvance::Proceed
}

pub fn extract_text_from_html(html: &str) -> String {
    let mut out = String::new();
    let bytes = html.as_bytes();
    let mut i = 0;
    let mut skip_depth = 0usize;
    let mut raw_skip_until: Option<&'static str> = None;

    while i < bytes.len() {
        match advance_raw_skip_or_comment(html, bytes, &mut i, &mut raw_skip_until) {
            HtmlAdvance::Continue => continue,
            HtmlAdvance::Break => break,
            HtmlAdvance::Proceed => {}
        }
        if bytes[i] == b'<' {
            if let Some(end) = find_tag_end(bytes, i + 1) {
                let inner = html[i + 1..end].trim();
                i = end + 1;
                if inner.starts_with('!') || inner.starts_with('?') {
                    continue;
                }
                let closing = inner.starts_with('/');
                let body = inner.trim_start_matches('/').trim_end_matches('/');
                let name = body
                    .split(|c: char| c.is_ascii_whitespace())
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !closing && matches!(name.as_str(), "script" | "style") {
                    raw_skip_until = Some(if name == "script" { "</script" } else { "</style" });
                    continue;
                }
                if closing {
                    if skip_depth > 0 && is_omitted_tag(&name) {
                        skip_depth -= 1;
                    }
                    if skip_depth == 0 && (is_block_tag(&name) || name == "li" || name == "tr") {
                        push_newline(&mut out);
                    }
                } else {
                    if is_omitted_tag(&name) {
                        if !inner.ends_with('/') {
                            skip_depth += 1;
                        }
                        continue;
                    }
                    if skip_depth == 0 && (name == "br" || is_block_tag(&name) || name == "li") {
                        push_newline(&mut out);
                    }
                }
                continue;
            }
        }
        let next_lt = html[i..].find('<').map(|p| i + p).unwrap_or(bytes.len());
        if skip_depth == 0 {
            let chunk = decode_entities(&html[i..next_lt]);
            for ch in chunk.chars() {
                if ch.is_whitespace() {
                    if !out.ends_with([' ', '\n']) && !out.is_empty() {
                        out.push(' ');
                    }
                } else {
                    out.push(ch);
                }
            }
        }
        i = next_lt;
    }
    normalize_blank_lines(&out)
}

pub fn convert_html_to_markdown(html: &str, base_url: Option<&url::Url>) -> String {
    let mut out = String::new();
    let bytes = html.as_bytes();
    let mut i = 0;
    let mut skip_stack: Vec<String> = Vec::new();
    let mut raw_skip_until: Option<&str> = None;
    let mut in_pre = false;
    let mut pre_lang: Option<String> = None;
    let mut pre_buf = String::new();
    let mut in_inline_code = false;
    let mut code_buf = String::new();
    let mut link_stack: Vec<(Option<String>, usize)> = Vec::new();
    let mut list_stack: Vec<ListFrame> = Vec::new();
    let mut quote_depth = 0usize;
    let mut table: Option<TableState> = None;

    while i < bytes.len() {
        match advance_raw_skip_or_comment(html, bytes, &mut i, &mut raw_skip_until) {
            HtmlAdvance::Continue => continue,
            HtmlAdvance::Break => break,
            HtmlAdvance::Proceed => {}
        }
        if bytes[i] == b'<' {
            if let Some(end) = find_tag_end(bytes, i + 1) {
                let raw_tag = html[i + 1..end].trim();
                i = end + 1;
                if raw_tag.starts_with('!') || raw_tag.starts_with('?') {
                    continue;
                }
                let closing = raw_tag.starts_with('/');
                let self_closing = raw_tag.ends_with('/');
                let body = raw_tag.trim_start_matches('/').trim_end_matches('/').trim();
                let (name_raw, attrs) = match body.find(|c: char| c.is_ascii_whitespace()) {
                    Some(idx) => (&body[..idx], body[idx..].trim()),
                    None => (body, ""),
                };
                let name = name_raw.to_ascii_lowercase();

                if !closing && matches!(name.as_str(), "script" | "style") {
                    raw_skip_until = Some(if name == "script" { "</script" } else { "</style" });
                    continue;
                }
                if !closing {
                    if !skip_stack.is_empty() {
                        if !self_closing && !is_void_tag(&name) {
                            skip_stack.push(name);
                        }
                        continue;
                    }
                    let hidden = has_attr_flag(attrs, "hidden")
                        || parse_attr(attrs, "aria-hidden")
                            .is_some_and(|v| v.eq_ignore_ascii_case("true"));
                    if is_omitted_tag(&name) || hidden {
                        if !self_closing && !is_void_tag(&name) {
                            skip_stack.push(name);
                        }
                        continue;
                    }
                    if in_pre {
                        if name == "br" {
                            pre_buf.push('\n');
                        } else if name == "code"
                            && pre_lang.is_none()
                            && let Some(cls) = parse_attr(attrs, "class")
                        {
                            pre_lang = cls
                                .split_whitespace()
                                .find_map(|tok| {
                                    tok.strip_prefix("language-")
                                        .or_else(|| tok.strip_prefix("lang-"))
                                })
                                .map(str::to_owned);
                        }
                        continue;
                    }
                    match name.as_str() {
                        "pre" => {
                            ensure_block(&mut out, quote_depth);
                            in_pre = true;
                            pre_lang = None;
                            pre_buf.clear();
                        }
                        "code" => {
                            in_inline_code = true;
                            code_buf.clear();
                        }
                        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                            ensure_block(&mut out, quote_depth);
                            let level = name[1..].parse::<usize>().unwrap_or(1);
                            out.push_str(&"#".repeat(level));
                            out.push(' ');
                        }
                        "br" => {
                            out.push_str("  \n");
                            if quote_depth > 0 {
                                out.push_str(&"> ".repeat(quote_depth));
                            }
                        }
                        "hr" => {
                            ensure_block(&mut out, quote_depth);
                            out.push_str("---");
                            ensure_block(&mut out, quote_depth);
                        }
                        "strong" | "b" => emit_inline(&mut out, &mut table, "**"),
                        "em" | "i" => emit_inline(&mut out, &mut table, "*"),
                        "del" | "s" => emit_inline(&mut out, &mut table, "~~"),
                        "a" => {
                            let href = parse_attr(attrs, "href")
                                .and_then(|h| sanitize_destination(&h, base_url));
                            if let Some(cell) = table.as_mut().and_then(|t| t.cell_buf.as_mut()) {
                                link_stack.push((href, cell.len()));
                                cell.push('[');
                            } else {
                                link_stack.push((href, out.len()));
                                out.push('[');
                            }
                        }
                        "img" => {
                            if let Some(src) = parse_attr(attrs, "src")
                                .and_then(|s| sanitize_destination(&s, base_url))
                            {
                                let alt = parse_attr(attrs, "alt")
                                    .unwrap_or_default()
                                    .replace(['[', ']'], "");
                                emit_inline(&mut out, &mut table, &format!("![{alt}]({src})"));
                            }
                        }
                        "blockquote" => {
                            ensure_block(&mut out, quote_depth);
                            quote_depth += 1;
                            out.push_str("> ");
                        }
                        "ul" | "ol" => {
                            ensure_block(&mut out, quote_depth);
                            let start = parse_attr(attrs, "start")
                                .and_then(|s| s.parse::<usize>().ok())
                                .unwrap_or(1);
                            list_stack.push(ListFrame {
                                ordered: name == "ol",
                                next: start,
                            });
                        }
                        "li" => {
                            push_newline(&mut out);
                            let indent = "  ".repeat(list_stack.len().saturating_sub(1));
                            let marker = match list_stack.last_mut() {
                                Some(frame) if frame.ordered => {
                                    let n = frame.next;
                                    frame.next += 1;
                                    format!("{n}. ")
                                }
                                _ => "- ".to_owned(),
                            };
                            if quote_depth > 0 {
                                out.push_str(&"> ".repeat(quote_depth));
                            }
                            out.push_str(&indent);
                            out.push_str(&marker);
                        }
                        "table" => {
                            ensure_block(&mut out, quote_depth);
                            table = Some(TableState {
                                rows: Vec::new(),
                                current_row: None,
                                cell_buf: None,
                            });
                        }
                        "tr" => {
                            if let Some(t) = table.as_mut() {
                                t.current_row = Some(Vec::new());
                            }
                        }
                        "th" | "td" => {
                            if let Some(t) = table.as_mut() {
                                t.cell_buf = Some(String::new());
                            }
                        }
                        _ if is_block_tag(&name) => {
                            ensure_block(&mut out, quote_depth);
                        }
                        _ => {}
                    }
                } else {
                    if let Some(top) = skip_stack.last() {
                        if top == &name {
                            skip_stack.pop();
                        }
                        continue;
                    }
                    if in_pre {
                        if name == "pre" {
                            in_pre = false;
                            let fence = if pre_buf.contains("```") { "````" } else { "```" };
                            let lang = pre_lang.take().unwrap_or_default();
                            out.push_str(&format!("{fence}{lang}\n{}\n{fence}", pre_buf.trim_end()));
                            ensure_block(&mut out, quote_depth);
                            pre_buf.clear();
                        }
                        continue;
                    }
                    match name.as_str() {
                        "code" if in_inline_code => {
                            in_inline_code = false;
                            let ticks = if code_buf.contains('`') { "``" } else { "`" };
                            let trimmed = code_buf.trim();
                            emit_inline(&mut out, &mut table, &format!("{ticks}{trimmed}{ticks}"));
                            code_buf.clear();
                        }
                        "strong" | "b" => emit_inline(&mut out, &mut table, "**"),
                        "em" | "i" => emit_inline(&mut out, &mut table, "*"),
                        "del" | "s" => emit_inline(&mut out, &mut table, "~~"),
                        "a" => {
                            if let Some((href, open_idx)) = link_stack.pop() {
                                if let Some(cell) = table.as_mut().and_then(|t| t.cell_buf.as_mut())
                                {
                                    if let Some(slice) = cell.get(open_idx + 1..) {
                                        let label = slice.trim().to_owned();
                                        cell.truncate(open_idx);
                                        if let Some(url) = href.filter(|_| !label.is_empty()) {
                                            cell.push_str(&format!("[{label}]({url})"));
                                        } else {
                                            cell.push_str(&label);
                                        }
                                    }
                                } else if let Some(slice) = out.get(open_idx + 1..) {
                                    let label = slice.trim().to_owned();
                                    out.truncate(open_idx);
                                    if let Some(url) = href.filter(|_| !label.is_empty()) {
                                        out.push_str(&format!("[{label}]({url})"));
                                    } else {
                                        out.push_str(&label);
                                    }
                                }
                            }
                        }
                        "blockquote" => {
                            quote_depth = quote_depth.saturating_sub(1);
                            ensure_block(&mut out, quote_depth);
                        }
                        "ul" | "ol" => {
                            list_stack.pop();
                            ensure_block(&mut out, quote_depth);
                        }
                        "li" => push_newline(&mut out),
                        "th" | "td" => {
                            if let Some(t) = table.as_mut()
                                && let Some(cell) = t.cell_buf.take()
                            {
                                let clean = cell
                                    .split_whitespace()
                                    .collect::<Vec<_>>()
                                    .join(" ")
                                    .replace('|', "\\|");
                                if let Some(row) = t.current_row.as_mut() {
                                    row.push(clean);
                                }
                            }
                        }
                        "tr" => {
                            if let Some(t) = table.as_mut()
                                && let Some(row) = t.current_row.take()
                                && !row.is_empty()
                            {
                                t.rows.push(row);
                            }
                        }
                        "table" => {
                            if let Some(t) = table.take()
                                && !t.rows.is_empty()
                            {
                                let cols = t.rows.iter().map(Vec::len).max().unwrap_or(1);
                                for (r_idx, row) in t.rows.iter().enumerate() {
                                    let mut padded = row.clone();
                                    padded.resize(cols, String::new());
                                    out.push_str(&format!("| {} |\n", padded.join(" | ")));
                                    if r_idx == 0 {
                                        out.push_str(&format!(
                                            "|{}|\n",
                                            vec![" --- "; cols].join("|")
                                        ));
                                    }
                                }
                                ensure_block(&mut out, quote_depth);
                            }
                        }
                        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => ensure_block(&mut out, quote_depth),
                        _ if is_block_tag(&name) => ensure_block(&mut out, quote_depth),
                        _ => {}
                    }
                }
                continue;
            }
        }
        let next_lt = html[i..].find('<').map(|p| i + p).unwrap_or(bytes.len());
        if skip_stack.is_empty() {
            let chunk = decode_entities(&html[i..next_lt]);
            if in_pre {
                pre_buf.push_str(&chunk);
            } else if in_inline_code {
                code_buf.push_str(&chunk);
            } else {
                let collapsed = collapse_inline_ws(&chunk);
                if !collapsed.is_empty() {
                    if let Some(cell) = table.as_mut().and_then(|t| t.cell_buf.as_mut()) {
                        push_spaced(cell, &collapsed);
                    } else {
                        push_spaced(&mut out, &collapsed);
                    }
                }
            }
        }
        i = next_lt;
    }
    normalize_blank_lines(&out)
}

fn emit_inline(out: &mut String, table: &mut Option<TableState>, s: &str) {
    if let Some(cell) = table.as_mut().and_then(|t| t.cell_buf.as_mut()) {
        cell.push_str(s);
    } else {
        out.push_str(s);
    }
}

fn collapse_inline_ws(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_ws = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out
}

fn push_spaced(out: &mut String, chunk: &str) {
    if chunk == " " && (out.is_empty() || out.ends_with([' ', '\n', '[', '(', '*', '`'])) {
        return;
    }
    let text = if out.is_empty() || out.ends_with(['\n', ' ']) {
        chunk.trim_start()
    } else {
        chunk
    };
    out.push_str(text);
}

fn push_newline(out: &mut String) {
    while out.ends_with(' ') {
        out.pop();
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn ensure_block(out: &mut String, quote_depth: usize) {
    while out.ends_with(' ') {
        out.pop();
    }
    if out.is_empty() {
        return;
    }
    if !out.ends_with("\n\n") {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
        if quote_depth > 0 {
            out.push_str(&"> ".repeat(quote_depth));
        }
    }
}

fn normalize_blank_lines(raw: &str) -> String {
    let mut lines = Vec::new();
    let mut blank_run = 0usize;
    for line in raw.lines() {
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !lines.is_empty() {
                lines.push("");
            }
        } else {
            blank_run = 0;
            lines.push(trimmed);
        }
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}
