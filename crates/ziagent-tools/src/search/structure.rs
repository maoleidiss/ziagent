use std::fmt::Write as _;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SymbolKind {
    Function,
    Struct,
    Enum,
    Trait,
    Impl,
    Class,
    Interface,
    Type,
    Mod,
    Const,
    Heading,
}

impl SymbolKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Function => "fn",
            Self::Struct => "struct",
            Self::Enum => "enum",
            Self::Trait => "trait",
            Self::Impl => "impl",
            Self::Class => "class",
            Self::Interface => "interface",
            Self::Type => "type",
            Self::Mod => "mod",
            Self::Const => "const",
            Self::Heading => "heading",
        }
    }

    pub(crate) fn is_container(self) -> bool {
        matches!(
            self,
            Self::Impl | Self::Class | Self::Mod | Self::Trait | Self::Interface | Self::Struct | Self::Enum
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SymbolSpan {
    pub name: String,
    pub kind: SymbolKind,
    /// 1-based line including adjacent leading doc comment / decorator.
    pub start_line: usize,
    /// 1-based declaration header line.
    pub header_line: usize,
    /// 1-based closing line.
    pub end_line: usize,
    pub signature: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LangFlavor {
    Rust,
    JsTs,
    Go,
    CLike,
    Python,
    Markdown,
    Plain,
}

fn detect_lang(path: &Path) -> LangFlavor {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("rs") => LangFlavor::Rust,
        Some("ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "vue" | "svelte") => LangFlavor::JsTs,
        Some("go") => LangFlavor::Go,
        Some("c" | "cc" | "cpp" | "cxx" | "h" | "hpp" | "hh" | "java" | "cs" | "kt" | "kts" | "swift" | "dart" | "zig") => {
            LangFlavor::CLike
        }
        Some("py" | "pyi") => LangFlavor::Python,
        Some("md" | "mdx" | "rst") => LangFlavor::Markdown,
        _ => LangFlavor::Plain,
    }
}

const MAX_SYMBOLS_PER_FILE: usize = 256;

pub(crate) fn extract_symbols(path: &Path, text: &str) -> Vec<SymbolSpan> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Vec::new();
    }
    match detect_lang(path) {
        LangFlavor::Markdown => extract_markdown_headings(&lines),
        LangFlavor::Python => extract_python_symbols(&lines),
        LangFlavor::Rust | LangFlavor::JsTs | LangFlavor::Go | LangFlavor::CLike => {
            extract_brace_symbols(detect_lang(path), &lines)
        }
        LangFlavor::Plain => Vec::new(),
    }
}

fn clip_sig(line: &str) -> String {
    let trimmed = line.trim();
    let mut out = String::new();
    for ch in trimmed.chars().take(140) {
        out.push(ch);
    }
    if trimmed.chars().count() > 140 {
        out.push_str("...");
    }
    out
}

fn leading_doc_start(lines: &[&str], header_idx: usize, flavor: LangFlavor) -> usize {
    let mut idx = header_idx;
    let mut taken = 0usize;
    while idx > 0 && taken < 6 {
        let prev = lines[idx - 1].trim();
        let is_doc = match flavor {
            LangFlavor::Python => prev.starts_with('@') || prev.starts_with('#'),
            LangFlavor::Rust => {
                prev.starts_with("///") || prev.starts_with("//!") || prev.starts_with("#[")
            }
            _ => {
                prev.starts_with("///")
                    || prev.starts_with("/**")
                    || prev.starts_with('*')
                    || prev.starts_with("*/")
                    || prev.starts_with('@')
                    || prev.starts_with("//")
            }
        };
        if !is_doc {
            break;
        }
        idx -= 1;
        taken += 1;
    }
    idx + 1
}

fn extract_markdown_headings(lines: &[&str]) -> Vec<SymbolSpan> {
    let mut stack: Vec<(usize, SymbolSpan)> = Vec::new();
    let mut finished = Vec::new();
    let mut in_fence = false;
    for (i, &raw) in lines.iter().enumerate() {
        let trimmed = raw.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || !trimmed.starts_with('#') {
            continue;
        }
        let level = trimmed.bytes().take_while(|&b| b == b'#').count();
        if level == 0 || level > 6 {
            continue;
        }
        let title = trimmed[level..].trim().trim_end_matches('#').trim();
        if title.is_empty() {
            continue;
        }
        while let Some((prev_lvl, _)) = stack.last()
            && *prev_lvl >= level
        {
            let (_, mut span) = stack.pop().unwrap();
            span.end_line = i.max(span.header_line);
            finished.push(span);
        }
        if finished.len() + stack.len() >= MAX_SYMBOLS_PER_FILE {
            break;
        }
        let ln = i + 1;
        stack.push((
            level,
            SymbolSpan {
                name: title.to_owned(),
                kind: SymbolKind::Heading,
                start_line: ln,
                header_line: ln,
                end_line: ln,
                signature: clip_sig(raw),
            },
        ));
    }
    while let Some((_, mut span)) = stack.pop() {
        span.end_line = lines.len().max(span.header_line);
        finished.push(span);
    }
    finished.sort_by_key(|s| (s.header_line, s.end_line));
    finished
}

fn extract_python_symbols(lines: &[&str]) -> Vec<SymbolSpan> {
    let mut stack: Vec<(usize, SymbolSpan)> = Vec::new();
    let mut finished = Vec::new();
    for (i, &raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        while let Some((prev_indent, _)) = stack.last()
            && indent <= *prev_indent
        {
            let (_, mut span) = stack.pop().unwrap();
            span.end_line = trim_trailing_blank(lines, span.header_line, i);
            finished.push(span);
        }
        if finished.len() + stack.len() >= MAX_SYMBOLS_PER_FILE {
            break;
        }
        let parsed = if let Some(rest) = trimmed.strip_prefix("async def ") {
            ident_prefix(rest).map(|n| (SymbolKind::Function, n))
        } else if let Some(rest) = trimmed.strip_prefix("def ") {
            ident_prefix(rest).map(|n| (SymbolKind::Function, n))
        } else if let Some(rest) = trimmed.strip_prefix("class ") {
            ident_prefix(rest).map(|n| (SymbolKind::Class, n))
        } else {
            None
        };
        if let Some((kind, name)) = parsed {
            let ln = i + 1;
            stack.push((
                indent,
                SymbolSpan {
                    name,
                    kind,
                    start_line: leading_doc_start(lines, i, LangFlavor::Python),
                    header_line: ln,
                    end_line: ln,
                    signature: clip_sig(raw),
                },
            ));
        }
    }
    while let Some((_, mut span)) = stack.pop() {
        span.end_line = trim_trailing_blank(lines, span.header_line, lines.len());
        finished.push(span);
    }
    finished.sort_by_key(|s| (s.header_line, std::cmp::Reverse(s.end_line)));
    finished
}

fn trim_trailing_blank(lines: &[&str], min_line_1based: usize, exclusive_end: usize) -> usize {
    let mut end = exclusive_end;
    while end > min_line_1based && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    end.max(min_line_1based)
}

#[derive(Default)]
struct BraceState {
    in_block_comment: bool,
    in_backtick: bool,
    rust_raw_hashes: Option<usize>,
    depth: usize,
}

fn scan_line_braces(flavor: LangFlavor, line: &str, state: &mut BraceState) -> (usize, bool) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    let mut saw_open = false;
    let mut open_depth_target = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if state.in_block_comment {
            if b == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                state.in_block_comment = false;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if let Some(hashes) = state.rust_raw_hashes {
            if b == b'"' {
                let mut h = 0usize;
                while h < hashes && i + 1 + h < bytes.len() && bytes[i + 1 + h] == b'#' {
                    h += 1;
                }
                if h == hashes {
                    state.rust_raw_hashes = None;
                    i += 1 + hashes;
                    continue;
                }
            }
            i += 1;
            continue;
        }
        if state.in_backtick {
            if escaped {
                escaped = false;
            } else if b == b'\\' && flavor != LangFlavor::Go {
                escaped = true;
            } else if b == b'`' {
                state.in_backtick = false;
            }
            i += 1;
            continue;
        }
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                break;
            }
            if bytes[i + 1] == b'*' {
                state.in_block_comment = true;
                i += 2;
                continue;
            }
        }
        // Rust raw string: r"...", r#"..."#, br#"..."#
        if flavor == LangFlavor::Rust
            && b == b'r'
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] == b'#' {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'"' {
                state.rust_raw_hashes = Some(j - (i + 1));
                i = j + 1;
                continue;
            }
        }
        match b {
            b'"' => quote = Some(b'"'),
            b'`' => state.in_backtick = true,
            b'\'' => {
                if flavor == LangFlavor::Rust {
                    let is_char_lit = (i + 2 < bytes.len() && bytes[i + 2] == b'\'')
                        || (i + 3 < bytes.len() && bytes[i + 1] == b'\\' && bytes[i + 3] == b'\'');
                    if is_char_lit {
                        quote = Some(b'\'');
                    }
                } else {
                    quote = Some(b'\'');
                }
            }
            b'{' => {
                state.depth += 1;
                if !saw_open {
                    saw_open = true;
                    open_depth_target = state.depth;
                }
            }
            b'}' => {
                state.depth = state.depth.saturating_sub(1);
            }
            _ => {}
        }
        i += 1;
    }
    (open_depth_target, saw_open)
}

fn extract_brace_symbols(flavor: LangFlavor, lines: &[&str]) -> Vec<SymbolSpan> {
    let mut state = BraceState::default();
    let mut pending: Option<(SymbolKind, String, usize, usize, String)> = None;
    let mut active: Vec<(usize, SymbolSpan)> = Vec::new();
    let mut finished: Vec<SymbolSpan> = Vec::new();

    for (i, &raw) in lines.iter().enumerate() {
        let ln = i + 1;
        let depth_before = state.depth;
        let was_ignored = state.in_block_comment || state.in_backtick || state.rust_raw_hashes.is_some();
        let (first_open_depth, saw_open) = scan_line_braces(flavor, raw, &mut state);

        // Close any active blocks whose brace depth dropped below their opening depth.
        while let Some((open_depth, _)) = active.last()
            && state.depth < *open_depth
        {
            let (_, mut span) = active.pop().unwrap();
            span.end_line = ln.max(span.header_line);
            finished.push(span);
        }

        if was_ignored {
            continue;
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with("/*") {
            continue;
        }

        // Complete a pending multi-line signature if `{` or `;` appeared on this line.
        if let Some((kind, name, start_line, header_line, sig)) = pending.take() {
            if saw_open {
                active.push((
                    first_open_depth,
                    SymbolSpan {
                        name,
                        kind,
                        start_line,
                        header_line,
                        end_line: ln,
                        signature: sig,
                    },
                ));
                if state.depth < first_open_depth {
                    let (_, mut span) = active.pop().unwrap();
                    span.end_line = ln;
                    finished.push(span);
                }
                continue;
            } else if trimmed.ends_with(';') {
                finished.push(SymbolSpan {
                    name,
                    kind,
                    start_line,
                    header_line,
                    end_line: ln,
                    signature: sig,
                });
                continue;
            } else if ln - header_line <= 12 {
                pending = Some((kind, name, start_line, header_line, sig));
                continue;
            }
        }

        if finished.len() + active.len() >= MAX_SYMBOLS_PER_FILE {
            continue;
        }

        // Only parse declarations at reasonable depths (top-level or inside impl/class/mod).
        if depth_before <= 2
            && let Some((kind, name)) = parse_brace_declaration(flavor, trimmed)
        {
            let start_line = leading_doc_start(lines, i, flavor);
            let sig = clip_sig(raw);
            if saw_open {
                if state.depth >= first_open_depth {
                    active.push((
                        first_open_depth,
                        SymbolSpan {
                            name,
                            kind,
                            start_line,
                            header_line: ln,
                            end_line: ln,
                            signature: sig,
                        },
                    ));
                } else {
                    finished.push(SymbolSpan {
                        name,
                        kind,
                        start_line,
                        header_line: ln,
                        end_line: ln,
                        signature: sig,
                    });
                }
            } else if trimmed.ends_with(';') {
                finished.push(SymbolSpan {
                    name,
                    kind,
                    start_line,
                    header_line: ln,
                    end_line: ln,
                    signature: sig,
                });
            } else {
                pending = Some((kind, name, start_line, ln, sig));
            }
        }
    }
    while let Some((_, mut span)) = active.pop() {
        span.end_line = lines.len().max(span.header_line);
        finished.push(span);
    }
    finished.sort_by_key(|s| (s.header_line, std::cmp::Reverse(s.end_line)));
    finished
}

fn strip_qualifiers(mut s: &str) -> &str {
    loop {
        s = s.trim_start();
        if let Some(rest) = s.strip_prefix("pub(")
            && let Some((_, after)) = rest.split_once(')')
        {
            s = after;
            continue;
        }
        let mut matched = false;
        for kw in [
            "pub ", "export ", "default ", "async ", "unsafe ", "extern ", "static ", "inline ",
            "virtual ", "override ", "abstract ", "final ", "private ", "protected ", "public ",
            "declare ",
        ] {
            if let Some(rest) = s.strip_prefix(kw) {
                s = rest;
                matched = true;
                break;
            }
        }
        if !matched {
            return s;
        }
    }
}

fn ident_prefix(s: &str) -> Option<String> {
    let s = s.trim_start();
    let end = s
        .bytes()
        .position(|b| !(b.is_ascii_alphanumeric() || b == b'_' || b == b'$'))
        .unwrap_or(s.len());
    (end > 0).then(|| s[..end].to_owned())
}

fn parse_brace_declaration(flavor: LangFlavor, trimmed: &str) -> Option<(SymbolKind, String)> {
    let s = strip_qualifiers(trimmed);
    let kw_match = |table: &[(&str, SymbolKind)]| -> Option<(SymbolKind, String)> {
        for &(kw, kind) in table {
            if let Some(r) = s.strip_prefix(kw) {
                return ident_prefix(r).map(|n| (kind, n));
            }
        }
        None
    };
    match flavor {
        LangFlavor::Rust => {
            if let Some(hit) = kw_match(&[
                ("fn ", SymbolKind::Function),
                ("struct ", SymbolKind::Struct),
                ("enum ", SymbolKind::Enum),
                ("trait ", SymbolKind::Trait),
                ("mod ", SymbolKind::Mod),
                ("type ", SymbolKind::Type),
            ]) {
                return Some(hit);
            }
            if let Some(r) = s.strip_prefix("const ") {
                let name = ident_prefix(r)?;
                if !r.trim_start().starts_with("fn ") {
                    return Some((SymbolKind::Const, name));
                }
                return ident_prefix(r.trim_start().strip_prefix("fn ")?)
                    .map(|n| (SymbolKind::Function, n));
            }
            if let Some(r) = s.strip_prefix("impl")
                && (r.starts_with(' ') || r.starts_with('<'))
            {
                let header = r.split('{').next().unwrap_or(r).trim();
                let target = header
                    .rsplit_once(" for ")
                    .map_or(header, |(_, ty)| ty.trim());
                let clean = target
                    .trim_start_matches('<')
                    .split(['<', ' ', '{', ';'])
                    .find(|p| !p.is_empty())?;
                return Some((SymbolKind::Impl, clean.to_owned()));
            }
            None
        }
        LangFlavor::JsTs => {
            if let Some(r) = s.strip_prefix("function ") {
                return ident_prefix(r.trim_start_matches('*')).map(|n| (SymbolKind::Function, n));
            }
            if let Some(hit) = kw_match(&[
                ("class ", SymbolKind::Class),
                ("interface ", SymbolKind::Interface),
                ("type ", SymbolKind::Type),
                ("enum ", SymbolKind::Enum),
            ]) {
                return Some(hit);
            }
            for kw in ["const ", "let ", "var "] {
                if let Some(r) = s.strip_prefix(kw) {
                    let name = ident_prefix(r)?;
                    let after = r[name.len()..].trim_start();
                    let rhs = after.split_once('=').map(|(_, v)| v.trim_start()).unwrap_or("");
                    // The arrow must belong to this initializer, not a nested
                    // callback: `const f = (a) => ...` is a function, but
                    // `const total = xs.reduce((a) => a, 0);` is not.
                    let own_arrow = {
                        let v = rhs.strip_prefix("async").unwrap_or(rhs).trim_start();
                        if let Some(rest) = v.strip_prefix('(') {
                            rest.split_once(')').is_some_and(|(_, after)| {
                                let after = after.trim_start();
                                after.starts_with("=>")
                                    || (after.starts_with(':')
                                        && after.split("\n").next().is_some_and(|h| h.contains("=>")))
                            })
                        } else if let Some(idx) = v.find("=>") {
                            !v[..idx].contains(|c: char| {
                                !(c.is_ascii_alphanumeric() || c == '_' || c == '$')
                            })
                        } else {
                            false
                        }
                    };
                    if own_arrow
                        || rhs.starts_with("function")
                        || rhs.starts_with("async function")
                    {
                        return Some((SymbolKind::Function, name));
                    }
                    if kw == "const " && trimmed.starts_with("export ") {
                        return Some((SymbolKind::Const, name));
                    }
                    return None;
                }
            }
            // Class/object method (supports single-line and multi-line signatures)
            if let Some(name) = ident_prefix(s)
                && !matches!(
                    name.as_str(),
                    "if" | "for" | "while" | "switch" | "catch" | "return" | "else" | "try" | "do"
                        | "new" | "await" | "throw" | "yield" | "case" | "import" | "from"
                )
            {
                let rest = s[name.len()..].trim_start();
                if (rest.starts_with('(') || rest.starts_with('<'))
                    && (s.contains('{') || (!s.ends_with(';') && !s.contains('=')))
                {
                    return Some((SymbolKind::Function, name));
                }
            }
            None
        }
        LangFlavor::Go => {
            if let Some(r) = s.strip_prefix("func ") {
                let r = r.trim_start();
                let after_recv = if r.starts_with('(') {
                    r.split_once(')').map_or(r, |(_, after)| after)
                } else {
                    r
                };
                return ident_prefix(after_recv).map(|n| (SymbolKind::Function, n));
            }
            if let Some(r) = s.strip_prefix("type ") {
                let name = ident_prefix(r)?;
                let kind = if r.contains("struct") {
                    SymbolKind::Struct
                } else if r.contains("interface") {
                    SymbolKind::Interface
                } else {
                    SymbolKind::Type
                };
                return Some((kind, name));
            }
            None
        }
        LangFlavor::CLike => {
            if let Some(hit) = kw_match(&[
                ("fn ", SymbolKind::Function),
                ("func ", SymbolKind::Function),
                ("fun ", SymbolKind::Function),
                ("class ", SymbolKind::Class),
                ("mixin ", SymbolKind::Class),
                ("extension ", SymbolKind::Class),
                ("typedef ", SymbolKind::Type),
                ("struct ", SymbolKind::Struct),
                ("enum ", SymbolKind::Enum),
                ("interface ", SymbolKind::Interface),
            ]) {
                return Some(hit);
            }
            if let Some(paren) = s.find('(')
                && !s[..paren].contains('=')
                && !s[..paren].contains(';')
                && !s[..paren].contains('.')
                && !s[..paren].contains("->")
                && (s.contains('{') || !s.ends_with(';'))
            {
                let before = s[..paren].trim();
                let first = before.split_whitespace().next().unwrap_or("");
                if matches!(
                    first,
                    "return" | "throw" | "await" | "yield" | "new" | "delete" | "else" | "case"
                        | "if" | "for" | "while" | "switch" | "catch" | "assert" | "super" | "this"
                ) {
                    return None;
                }
                let name = before.split([' ', '*', '&', ':']).next_back()?;
                let clean = ident_prefix(name)?;
                if !matches!(
                    clean.as_str(),
                    "if" | "for" | "while" | "switch" | "catch" | "return" | "sizeof"
                ) && before.contains(' ')
                {
                    return Some((SymbolKind::Function, clean));
                }
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn enclosing_symbol(spans: &[SymbolSpan], line_1based: usize) -> Option<&SymbolSpan> {
    spans
        .iter()
        .filter(|s| s.start_line <= line_1based && line_1based <= s.end_line)
        .min_by_key(|s| {
            let len = s.end_line.saturating_sub(s.start_line);
            let container_penalty = if s.kind.is_container() { 10_000 } else { 0 };
            (container_penalty + len, std::cmp::Reverse(s.start_line))
        })
}

pub(crate) fn render_block_snippet(
    lines: &[&str],
    start_line: usize,
    end_line: usize,
    header_line: Option<usize>,
    hit_lines: &[usize],
    max_rendered_lines: usize,
) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let start = start_line.max(1).min(lines.len());
    let end = end_line.max(start).min(lines.len());
    let total = end - start + 1;
    let mut keep = vec![false; total];
    if total <= max_rendered_lines {
        keep.fill(true);
    } else {
        let head_end = header_line
            .unwrap_or(start)
            .saturating_sub(start)
            .saturating_add(3)
            .min(total);
        for k in &mut keep[..head_end] {
            *k = true;
        }
        for &hl in hit_lines {
            if hl >= start && hl <= end {
                let rel = hl - start;
                let lo = rel.saturating_sub(4);
                let hi = (rel + 5).min(total);
                for k in &mut keep[lo..hi] {
                    *k = true;
                }
            }
        }
        keep[total - 1] = true;
    }

    let mut out = String::new();
    let mut omitted = 0usize;
    let mut shown = 0usize;
    for idx in 0..total {
        if !keep[idx] || shown >= max_rendered_lines {
            omitted += 1;
            continue;
        }
        if omitted > 0 {
            let _ = writeln!(out, "  ... ({omitted} lines omitted) ...");
            omitted = 0;
        }
        let line_no = start + idx;
        let is_hit = hit_lines.binary_search(&line_no).is_ok();
        let mark = if is_hit { '*' } else { ' ' };
        let clipped = crate::excerpt(lines[line_no - 1], None, 220);
        let _ = writeln!(out, "{line_no:>5}{mark}| {}", clipped.kept());
        shown += 1;
    }
    if omitted > 0 {
        let _ = writeln!(out, "  ... ({omitted} lines omitted) ...");
    }
    if out.ends_with('\n') {
        out.pop();
    }
    out
}
