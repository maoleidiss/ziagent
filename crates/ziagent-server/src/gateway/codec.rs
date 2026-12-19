//! 网关配置持久化、去重队列、Markdown 分片与飞书 Protobuf 帧编解码。
use std::collections::{HashMap, HashSet, VecDeque};

use super::{PlatformConfig, PlatformId};

pub(super) const DEDUP_CAP: usize = 1024;

fn gateway_profiles_path() -> Option<std::path::PathBuf> {
    ziagent_core::paths::resolve_local_dir(None).map(|d| d.join("gateway_profiles.json"))
}

pub(super) fn load_all_saved_profiles() -> HashMap<String, PlatformConfig> {
    let Some(path) = gateway_profiles_path() else {
        return HashMap::new();
    };
    std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub(super) fn load_saved_platform_profile(platform: PlatformId) -> Option<PlatformConfig> {
    load_all_saved_profiles().get(platform.as_str()).cloned()
}

#[inline]
fn is_wecom_mode(mode: &str) -> bool {
    mode.contains("企业微信") || mode.to_ascii_lowercase().contains("wecom")
}

pub(crate) fn platform_has_credentials(platform: PlatformId, config: &PlatformConfig) -> bool {
    match platform {
        PlatformId::Telegram | PlatformId::Discord => {
            config.field(&["botToken", "bot_token"]).is_some()
        }
        PlatformId::Feishu => {
            config.field(&["appId", "app_id"]).is_some()
                && config.field(&["appSecret", "app_secret"]).is_some()
        }
        PlatformId::Qq => {
            config.field(&["appId", "app_id"]).is_some()
                && config.field(&["secret", "appSecret", "app_secret"]).is_some()
        }
        PlatformId::Wechat => {
            if is_wecom_mode(&config.mode) {
                config.field(&["corpId", "botId", "bot_id"]).is_some()
                    && config.field(&["secret", "appSecret"]).is_some()
            } else {
                config.field(&["token"]).is_some()
            }
        }
        PlatformId::Mobile => false,
    }
}

pub(super) fn save_platform_profile(platform: PlatformId, config: &PlatformConfig) {
    let Some(path) = gateway_profiles_path() else {
        return;
    };
    let mut map: HashMap<String, PlatformConfig> = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let mut stored = config.clone();
    stored.qr_login = false;
    map.insert(platform.as_str().to_owned(), stored);
    if let Ok(bytes) = serde_json::to_vec_pretty(&map) {
        let _ = crate::http::write_private_file_atomic(&path, &bytes);
    }
}

pub(super) fn persist_platform_field(platform: PlatformId, key: &str, value: String) {
    let mut cfg = load_saved_platform_profile(platform).unwrap_or_default();
    cfg.fields.insert(key.to_owned(), value);
    save_platform_profile(platform, &cfg);
}

pub(super) fn validate_platform_config(platform: PlatformId, config: &PlatformConfig) -> Result<(), String> {
    match platform {
        PlatformId::Telegram => {
            if config.field(&["botToken", "bot_token"]).is_none() {
                return Err("Telegram 需要填写 Bot Token".into());
            }
        }
        PlatformId::Discord => {
            if config.field(&["botToken", "bot_token"]).is_none() {
                return Err("Discord 需要填写 Bot Token".into());
            }
        }
        PlatformId::Feishu => {
            if config.field(&["appId", "app_id"]).is_none()
                || config.field(&["appSecret", "app_secret"]).is_none()
            {
                return Err("飞书需要填写 App ID 与 App Secret".into());
            }
        }
        PlatformId::Qq => {
            if config.field(&["appId", "app_id"]).is_none()
                || config.field(&["secret", "appSecret", "app_secret"]).is_none()
            {
                return Err("QQ 需要填写 App ID 与 App Secret".into());
            }
        }
        PlatformId::Wechat => {
            if is_wecom_mode(&config.mode)
                && (config.field(&["corpId", "botId", "bot_id"]).is_none()
                    || config.field(&["secret", "appSecret"]).is_none())
            {
                return Err("企业微信机器人需要填写 BotID/CorpID 与 Secret".into());
            }
        }
        PlatformId::Mobile => {}
    }
    Ok(())
}

// ── 有界去重与安全分片 ───────────────────────────────────────────────────

pub(crate) struct BoundedDedup {
    seen: HashSet<String>,
    order: VecDeque<String>,
    cap: usize,
}

impl BoundedDedup {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            seen: HashSet::new(),
            order: VecDeque::new(),
            cap: cap.max(16),
        }
    }

    pub(crate) fn insert_if_new(&mut self, key: String) -> bool {
        if key.is_empty() {
            return true;
        }
        if !self.seen.insert(key.clone()) {
            return false;
        }
        self.order.push_back(key);
        while self.order.len() > self.cap {
            if let Some(old) = self.order.pop_front() {
                self.seen.remove(&old);
            }
        }
        true
    }
}

/// UTF-8 安全且自动闭合/重开 Markdown 代码围栏的分片器。
pub(crate) fn chunk_markdown_safe(text: &str, max_chars: usize) -> Vec<String> {
    let limit = max_chars.max(64);
    if text.chars().count() <= limit {
        return vec![text.to_owned()];
    }
    let mut chunks = Vec::new();
    let mut rest = text;
    let mut in_fence = false;
    while !rest.is_empty() {
        let reopen = if in_fence { "```\n" } else { "" };
        let reserve = reopen.len() + 5;
        let budget = limit.saturating_sub(reserve).max(32);
        if rest.chars().count() <= budget {
            chunks.push(format!("{reopen}{rest}"));
            break;
        }
        let hard = rest
            .char_indices()
            .nth(budget)
            .map(|(i, _)| i)
            .unwrap_or(rest.len());
        let split = rest[..hard]
            .rfind('\n')
            .filter(|&pos| rest[..pos].chars().count() >= budget / 2)
            .map(|pos| pos + 1)
            .unwrap_or(hard);
        let piece = &rest[..split];
        let mut next_fence = in_fence;
        for line in piece.lines() {
            if line.trim_start().starts_with("```") {
                next_fence = !next_fence;
            }
        }
        let mut out = String::with_capacity(reopen.len() + piece.len() + 6);
        out.push_str(reopen);
        out.push_str(piece);
        if next_fence {
            if !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str("```");
        }
        chunks.push(out);
        in_fence = next_fence;
        rest = &rest[split..];
    }
    chunks
}

/// 把 Markdown 转成 QQ 纯文本可读形式（QQ 普通文本消息 `msg_type=0` 不渲染 Markdown，
/// 原样发送会满屏 `**`/`#`/围栏）。QQ 单聊流式走原生 `content_type=markdown`、
/// 不经过这里；群聊整发与单聊流式失败回退共用本转换。
/// 代码围栏内的内容与 snake_case 标识符、乘法 `*` 等字面符号保持原样。
pub(super) fn markdown_to_qq_plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_fence = false;
    for raw_line in text.lines() {
        let trimmed = raw_line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            out.push_str(raw_line);
            out.push('\n');
            continue;
        }
        let t = trimmed;
        // 标题：去掉前导 # 与尾随闭合 #。
        let hashes = t.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && (t.len() == hashes || t[hashes..].starts_with([' ', '\t']))
        {
            let mut rest = t[hashes..].trim();
            while rest.ends_with('#') {
                let stripped = rest.trim_end_matches('#');
                if stripped.ends_with([' ', '\t']) {
                    rest = stripped.trim_end();
                } else {
                    break;
                }
            }
            out.push_str(&qq_inline_plain(rest));
            out.push('\n');
            continue;
        }
        // 分隔线：整行仅由 - * _ 组成（≥3）时丢弃。
        let compact: Vec<char> = t.chars().filter(|c| !c.is_whitespace()).collect();
        if compact.len() >= 3
            && matches!(compact[0], '-' | '*' | '_')
            && compact.iter().all(|c| *c == compact[0])
        {
            continue;
        }
        // 表格：行首尾带 | 时拆单元格以 | 连接；分隔行丢弃。
        if t.starts_with('|') && t.ends_with('|') && t.matches('|').count() >= 2 {
            let body = &t[1..t.len() - 1];
            if body.contains('-')
                && body
                    .chars()
                    .all(|c| c == '|' || c == '-' || c == ':' || c.is_whitespace())
            {
                continue;
            }
            let cells: Vec<String> = body
                .split('|')
                .map(|cell| qq_inline_plain(cell.trim()))
                .collect();
            out.push_str(&cells.join(" | "));
            out.push('\n');
            continue;
        }
        // 引用：逐层剥掉 > 标记。
        if t.starts_with('>') {
            let mut q = t;
            loop {
                let qq = q.trim_start();
                match qq.strip_prefix('>') {
                    Some(rest) => {
                        q = rest.strip_prefix(' ').unwrap_or(rest);
                    }
                    None => {
                        q = qq;
                        break;
                    }
                }
            }
            out.push_str(&qq_inline_plain(q));
            out.push('\n');
            continue;
        }
        // 任务列表：- [ ] / - [x] → 复选框符号。
        let indent_len = raw_line.len() - raw_line.trim_start().len();
        let indent = &raw_line[..indent_len];
        let mut handled = false;
        for (prefix, mark) in [
            ("- [ ] ", '\u{2610}'),
            ("* [ ] ", '\u{2610}'),
            ("- [] ", '\u{2610}'),
        ] {
            if let Some(after) = t.strip_prefix(prefix) {
                out.push_str(indent);
                out.push_str("- ");
                out.push(mark);
                out.push(' ');
                out.push_str(&qq_inline_plain(after));
                out.push('\n');
                handled = true;
                break;
            }
        }
        if handled {
            continue;
        }
        for (prefix, mark) in [
            ("- [x] ", '\u{2611}'),
            ("- [X] ", '\u{2611}'),
            ("* [x] ", '\u{2611}'),
            ("* [X] ", '\u{2611}'),
        ] {
            if let Some(after) = t.strip_prefix(prefix) {
                out.push_str(indent);
                out.push_str("- ");
                out.push(mark);
                out.push(' ');
                out.push_str(&qq_inline_plain(after));
                out.push('\n');
                handled = true;
                break;
            }
        }
        if handled {
            continue;
        }
        out.push_str(&qq_inline_plain(raw_line));
        out.push('\n');
    }
    while out.ends_with('\n') {
        out.pop();
    }
    out
}

fn qq_find_marker(chars: &[char], from: usize, marker: &[char]) -> Option<usize> {
    if marker.is_empty() || chars.len() < marker.len() || from + marker.len() > chars.len() {
        return None;
    }
    (from..=chars.len() - marker.len()).find(|&i| &chars[i..i + marker.len()] == marker)
}

fn qq_parse_link(chars: &[char], open: usize) -> Option<(String, String, usize)> {
    let close_br = qq_find_marker(chars, open + 1, &[']'])?;
    if close_br + 1 >= chars.len() || chars[close_br + 1] != '(' {
        return None;
    }
    let close_pa = qq_find_marker(chars, close_br + 2, &[')'])?;
    Some((
        chars[open + 1..close_br].iter().collect(),
        chars[close_br + 2..close_pa].iter().collect(),
        close_pa + 1,
    ))
}

fn qq_inline_plain(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            if i + 1 < chars.len() && chars[i + 1].is_ascii_punctuation() {
                out.push(chars[i + 1]);
                i += 2;
            } else {
                out.push(c);
                i += 1;
            }
            continue;
        }
        if c == '`' {
            let mut r = 0;
            while i + r < chars.len() && chars[i + r] == '`' {
                r += 1;
            }
            let marker: Vec<char> = vec!['`'; r];
            if let Some(close) = qq_find_marker(&chars, i + r, &marker) {
                out.extend(&chars[i + r..close]);
                i = close + r;
            } else {
                i += r;
            }
            continue;
        }
        if c == '!' && i + 1 < chars.len() && chars[i + 1] == '[' {
            if let Some((label, url, next)) = qq_parse_link(&chars, i + 1) {
                let label_plain = qq_inline_plain(&label);
                if !label_plain.trim().is_empty() {
                    out.push_str(&label_plain);
                } else {
                    out.push_str(&url);
                }
                i = next;
                continue;
            }
            out.push(c);
            i += 1;
            continue;
        }
        if c == '[' {
            if let Some((label, url, next)) = qq_parse_link(&chars, i) {
                let label_plain = qq_inline_plain(&label);
                if label_plain.trim().is_empty() {
                    out.push_str(&url);
                } else if url.is_empty() || url == label_plain {
                    out.push_str(&label_plain);
                } else {
                    out.push_str(&label_plain);
                    out.push_str(" (");
                    out.push_str(&url);
                    out.push(')');
                }
                i = next;
                continue;
            }
            out.push(c);
            i += 1;
            continue;
        }
        if c == '<' {
            if let Some(close) = qq_find_marker(&chars, i + 1, &['>'])
                && close > i + 1
            {
                let inner: String = chars[i + 1..close].iter().collect();
                let inner = inner.trim();
                if inner.starts_with("http://") || inner.starts_with("https://") {
                    out.push_str(inner);
                    i = close + 1;
                    continue;
                }
                let first = inner.chars().next().unwrap_or_default();
                let second = inner.chars().nth(1).unwrap_or_default();
                let tag_like =
                    first.is_ascii_alphabetic() || (first == '/' && second.is_ascii_alphabetic());
                if tag_like && !inner.contains('<') {
                    i = close + 1;
                    continue;
                }
            }
            out.push(c);
            i += 1;
            continue;
        }
        if c == '*' || c == '~' {
            let mut r = 0;
            while i + r < chars.len() && chars[i + r] == c {
                r += 1;
            }
            let valid_run = if c == '*' { r <= 3 } else { r == 2 };
            let mut paired = None;
            if valid_run {
                let marker: Vec<char> = vec![c; r];
                if let Some(close) = qq_find_marker(&chars, i + r, &marker)
                    && close > i + r
                {
                    paired = Some(close);
                }
            }
            match paired {
                Some(close) => {
                    let inner: String = chars[i + r..close].iter().collect();
                    out.push_str(&qq_inline_plain(&inner));
                    i = close + r;
                }
                None => {
                    for _ in 0..r {
                        out.push(c);
                    }
                    i += r;
                }
            }
            continue;
        }
        if c == '_' {
            let mut r = 0;
            while i + r < chars.len() && chars[i + r] == '_' {
                r += 1;
            }
            let prev_ok = i == 0 || !chars[i - 1].is_alphanumeric();
            let mut paired = None;
            if prev_ok && r <= 2 {
                let mut j = i + r;
                while j < chars.len() {
                    if chars[j] == '_' {
                        let mut r2 = 0;
                        while j + r2 < chars.len() && chars[j + r2] == '_' {
                            r2 += 1;
                        }
                        let next_ok = j + r2 >= chars.len() || !chars[j + r2].is_alphanumeric();
                        if r2 == r && next_ok && j > i + r {
                            paired = Some(j);
                            break;
                        }
                        j += r2;
                    } else {
                        j += 1;
                    }
                }
            }
            match paired {
                Some(close) => {
                    let inner: String = chars[i + r..close].iter().collect();
                    out.push_str(&qq_inline_plain(&inner));
                    i = close + r;
                }
                None => {
                    for _ in 0..r {
                        out.push('_');
                    }
                    i += r;
                }
            }
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

#[cfg(test)]
mod qq_plain_tests {
    use super::markdown_to_qq_plain;

    #[test]
    fn strips_common_markdown() {
        assert_eq!(
            markdown_to_qq_plain(
                "## 标题\n\n这是 **加粗** 与 `code` 还有 [链接](https://example.com) 和 ![图](https://x/y.png)"
            ),
            "标题\n\n这是 加粗 与 code 还有 链接 (https://example.com) 和 图"
        );
        assert_eq!(
            markdown_to_qq_plain("> 引用 *斜体*\n---\n- [x] 已完成\n- [ ] 待办"),
            "引用 斜体\n- \u{2611} 已完成\n- \u{2610} 待办"
        );
    }

    #[test]
    fn keeps_code_and_identifiers() {
        assert_eq!(
            markdown_to_qq_plain(
                "```rust\nlet my_var = a * b;\n```\n变量 snake_case 与 2 * 3 不变"
            ),
            "let my_var = a * b;\n变量 snake_case 与 2 * 3 不变"
        );
        assert_eq!(
            markdown_to_qq_plain("| 名称 | 值 |\n| --- | --- |\n| a | 1 |"),
            "名称 | 值\na | 1"
        );
    }
}

// ── 飞书 pbbp2.proto 极简零依赖 Protobuf Varint 编解码 ───────────────────

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FeishuPbFrame {
    pub seq_id: u64,
    pub log_id: u64,
    pub service: i32,
    pub method: i32,
    pub headers: Vec<(String, String)>,
    pub payload: Vec<u8>,
}

impl FeishuPbFrame {
    pub(crate) fn header(&self, key: &str) -> &str {
        self.headers
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .unwrap_or("")
    }

    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if self.seq_id != 0 {
            pb_varint_field(&mut out, 1, self.seq_id);
        }
        if self.log_id != 0 {
            pb_varint_field(&mut out, 2, self.log_id);
        }
        if self.service != 0 {
            pb_varint_field(&mut out, 3, self.service as i64 as u64);
        }
        if self.method != 0 {
            pb_varint_field(&mut out, 4, self.method as i64 as u64);
        }
        for (k, v) in &self.headers {
            let mut h = Vec::new();
            pb_bytes_field(&mut h, 1, k.as_bytes());
            pb_bytes_field(&mut h, 2, v.as_bytes());
            pb_bytes_field(&mut out, 5, &h);
        }
        if !self.payload.is_empty() {
            pb_bytes_field(&mut out, 8, &self.payload);
        }
        out
    }

    pub(crate) fn decode(mut bytes: &[u8]) -> Result<Self, String> {
        let mut frame = Self::default();
        while !bytes.is_empty() {
            let tag = pb_read_varint(&mut bytes)?;
            let field = tag >> 3;
            let wire = tag & 0x7;
            match (field, wire) {
                (1, 0) => frame.seq_id = pb_read_varint(&mut bytes)?,
                (2, 0) => frame.log_id = pb_read_varint(&mut bytes)?,
                (3, 0) => frame.service = pb_read_varint(&mut bytes)? as i32,
                (4, 0) => frame.method = pb_read_varint(&mut bytes)? as i32,
                (5, 2) => {
                    let mut sub = pb_read_bytes(&mut bytes)?;
                    let (mut k, mut v) = (String::new(), String::new());
                    while !sub.is_empty() {
                        let st = pb_read_varint(&mut sub)?;
                        match (st >> 3, st & 0x7) {
                            (1, 2) => k = String::from_utf8_lossy(pb_read_bytes(&mut sub)?).into_owned(),
                            (2, 2) => v = String::from_utf8_lossy(pb_read_bytes(&mut sub)?).into_owned(),
                            (_, w) => pb_skip(&mut sub, w)?,
                        }
                    }
                    frame.headers.push((k, v));
                }
                (8, 2) => frame.payload = pb_read_bytes(&mut bytes)?.to_vec(),
                (_, w) => pb_skip(&mut bytes, w)?,
            }
        }
        Ok(frame)
    }
}

fn pb_write_varint(out: &mut Vec<u8>, mut val: u64) {
    loop {
        let mut byte = (val & 0x7F) as u8;
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if val == 0 {
            break;
        }
    }
}

fn pb_varint_field(out: &mut Vec<u8>, field: u64, val: u64) {
    pb_write_varint(out, field << 3);
    pb_write_varint(out, val);
}

fn pb_bytes_field(out: &mut Vec<u8>, field: u64, data: &[u8]) {
    pb_write_varint(out, (field << 3) | 2);
    pb_write_varint(out, data.len() as u64);
    out.extend_from_slice(data);
}

fn pb_read_varint(input: &mut &[u8]) -> Result<u64, String> {
    let mut val = 0u64;
    let mut shift = 0u32;
    loop {
        let (&b, rest) = input.split_first().ok_or("protobuf 意外截断")?;
        *input = rest;
        val |= u64::from(b & 0x7F) << shift;
        if b & 0x80 == 0 {
            return Ok(val);
        }
        shift += 7;
        if shift >= 64 {
            return Err("protobuf varint 溢出".into());
        }
    }
}

fn pb_read_bytes<'a>(input: &mut &'a [u8]) -> Result<&'a [u8], String> {
    let len = pb_read_varint(input)? as usize;
    if input.len() < len {
        return Err("protobuf 长度越界".into());
    }
    let (head, rest) = input.split_at(len);
    *input = rest;
    Ok(head)
}

fn pb_skip(input: &mut &[u8], wire: u64) -> Result<(), String> {
    match wire {
        0 => {
            let _ = pb_read_varint(input)?;
        }
        1 => {
            if input.len() < 8 {
                return Err("protobuf 64-bit 截断".into());
            }
            *input = &input[8..];
        }
        2 => {
            let _ = pb_read_bytes(input)?;
        }
        5 => {
            if input.len() < 4 {
                return Err("protobuf 32-bit 截断".into());
            }
            *input = &input[4..];
        }
        _ => return Err("未知 protobuf wire type".into()),
    }
    Ok(())
}

