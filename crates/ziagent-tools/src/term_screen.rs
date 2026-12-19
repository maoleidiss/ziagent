//! 原生终端 VT100/xterm 屏幕网格仿真与增量回滚提取（基于 `vt100` + `unicode-width`）。
//! 供 Desktop 预览区 ConPTY 交互终端直连渲染，并在守护进程侧零延迟应答 DSR/DA 设备查询。

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

const DEFAULT_SCROLLBACK_LEN: usize = 8000;

/// 颜色编码：
/// - `0x0000_0000`：默认前景/背景色
/// - `0x0100_0000 | idx`：256 色索引 (`0..=255`)
/// - `0x0200_0000 | (r << 16) | (g << 8) | b`：24-bit TrueColor
#[inline]
fn encode_color(c: vt100::Color) -> u32 {
    match c {
        vt100::Color::Default => 0,
        vt100::Color::Idx(i) => 0x0100_0000 | u32::from(i),
        vt100::Color::Rgb(r, g, b) => {
            0x0200_0000 | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
        }
    }
}

/// 属性位掩码：bit 0 = bold, bit 1 = dim, bit 2 = italic, bit 3 = underline, bit 4 = inverse。
#[inline]
fn encode_attrs(cell: &vt100::Cell) -> u8 {
    let mut m = 0u8;
    if cell.bold() {
        m |= 1 << 0;
    }
    if cell.dim() {
        m |= 1 << 1;
    }
    if cell.italic() {
        m |= 1 << 2;
    }
    if cell.underline() {
        m |= 1 << 3;
    }
    if cell.inverse() {
        m |= 1 << 4;
    }
    m
}

#[inline]
fn cell_has_visual_style(cell: &vt100::Cell) -> bool {
    cell.bgcolor() != vt100::Color::Default || cell.inverse() || cell.underline()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermRunSnapshot {
    pub start: u16,
    pub fg: u32,
    pub bg: u32,
    pub attrs: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermLineSnapshot {
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wide_cols: Vec<u16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<TermRunSnapshot>,
    #[serde(default)]
    pub wrapped: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermScreenSnapshot {
    pub cols: u16,
    pub rows: u16,
    pub cursor_row: u16,
    pub cursor_col: u16,
    pub cursor_visible: bool,
    pub cursor_shape: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_blink: Option<bool>,
    pub alt_screen: bool,
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub bracketed_paste: bool,
    pub focus_events: bool,
    pub mouse_mode: String,
    pub mouse_sgr: bool,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clipboard: Option<String>,
    #[serde(default)]
    pub bell: bool,
    #[serde(default)]
    pub history_reset: bool,
    #[serde(default)]
    pub appended_history: Vec<TermLineSnapshot>,
    pub lines: Vec<TermLineSnapshot>,
}

#[derive(Default)]
struct CallbackState {
    replies: Vec<Vec<u8>>,
    title: String,
    cwd: String,
    clipboard: Option<String>,
    bell: bool,
    cursor_shape: Option<&'static str>,
    cursor_blink: Option<bool>,
    focus_events: bool,
    clear_scrollback_seq: u64,
    dark_theme: bool,
}

struct TermCallbacks(Arc<Mutex<CallbackState>>);

impl TermCallbacks {
    fn lock_state(&self) -> std::sync::MutexGuard<'_, CallbackState> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl vt100::Callbacks for TermCallbacks {
    fn audible_bell(&mut self, _: &mut vt100::Screen) {
        self.lock_state().bell = true;
    }

    fn visual_bell(&mut self, _: &mut vt100::Screen) {
        self.lock_state().bell = true;
    }

    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.lock_state().title = String::from_utf8_lossy(title).into_owned();
    }

    fn copy_to_clipboard(&mut self, _: &mut vt100::Screen, ty: &[u8], data: &[u8]) {
        if ty.is_empty() || ty.contains(&b'c') {
            self.lock_state().clipboard = Some(String::from_utf8_lossy(data).into_owned());
        }
    }

    fn unhandled_escape(&mut self, _: &mut vt100::Screen, i1: Option<u8>, _: Option<u8>, b: u8) {
        if i1.is_none() && b == b'c' {
            let mut st = self.lock_state();
            st.clear_scrollback_seq = st.clear_scrollback_seq.wrapping_add(1);
            st.cursor_shape = None;
            st.cursor_blink = None;
            st.focus_events = false;
        }
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let p0 = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        match (i1, i2, c) {
            (None, None, 'n') if p0 == 6 => {
                let (r, col) = screen.cursor_position();
                self.lock_state()
                    .replies
                    .push(format!("\x1b[{};{}R", r + 1, col + 1).into_bytes());
            }
            (Some(b'?'), None, 'n') if p0 == 6 => {
                let (r, col) = screen.cursor_position();
                self.lock_state()
                    .replies
                    .push(format!("\x1b[?{};{}R", r + 1, col + 1).into_bytes());
            }
            (None, None, 'n') if p0 == 5 => {
                self.lock_state().replies.push(b"\x1b[0n".to_vec());
            }
            (Some(b'?'), None, 'n') if p0 == 996 => {
                let dark = self.lock_state().dark_theme;
                let code = if dark { 1 } else { 2 };
                self.lock_state()
                    .replies
                    .push(format!("\x1b[?997;{code}n").into_bytes());
            }
            (None, None, 'c') if p0 == 0 => {
                self.lock_state().replies.push(b"\x1b[?62;22c".to_vec());
            }
            (Some(b'>'), None, 'c') if p0 == 0 => {
                self.lock_state().replies.push(b"\x1b[>1;10;0c".to_vec());
            }
            (Some(b' '), None, 'q') => {
                let mut st = self.lock_state();
                match p0 {
                    0 => {
                        st.cursor_shape = None;
                        st.cursor_blink = None;
                    }
                    1 => {
                        st.cursor_shape = Some("block");
                        st.cursor_blink = Some(true);
                    }
                    2 => {
                        st.cursor_shape = Some("block");
                        st.cursor_blink = Some(false);
                    }
                    3 => {
                        st.cursor_shape = Some("underline");
                        st.cursor_blink = Some(true);
                    }
                    4 => {
                        st.cursor_shape = Some("underline");
                        st.cursor_blink = Some(false);
                    }
                    5 => {
                        st.cursor_shape = Some("bar");
                        st.cursor_blink = Some(true);
                    }
                    6 => {
                        st.cursor_shape = Some("bar");
                        st.cursor_blink = Some(false);
                    }
                    _ => {}
                }
            }
            (None, None, 'J') if p0 == 3 => {
                let mut st = self.lock_state();
                st.clear_scrollback_seq = st.clear_scrollback_seq.wrapping_add(1);
            }
            (Some(b'?'), None, 'h' | 'l') => {
                let on = c == 'h';
                for param in params {
                    if let Some(&1004) = param.first() {
                        self.lock_state().focus_events = on;
                    }
                }
            }
            _ => {}
        }
    }

    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        match params {
            [b"9", b"9", path, ..] => {
                let raw = String::from_utf8_lossy(path).trim().to_owned();
                if !raw.is_empty() {
                    self.lock_state().cwd = raw;
                }
            }
            [b"7", uri, ..] => {
                let raw = String::from_utf8_lossy(uri);
                if let Some(rest) = raw.strip_prefix("file://")
                    && let Some(idx) = rest.find('/')
                {
                    let mut decoded = percent_decode(&rest[idx..]);
                    if decoded.starts_with('/')
                        && decoded.as_bytes().get(2) == Some(&b':')
                    {
                        decoded.remove(0);
                    }
                    if !decoded.is_empty() {
                        self.lock_state().cwd = decoded;
                    }
                }
            }
            _ => {}
        }
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[inline]
fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub struct InteractiveTerminal {
    parser: vt100::Parser<TermCallbacks>,
    state: Arc<Mutex<CallbackState>>,
    prev_sb_len: usize,
    last_sb_tail: Option<TermLineSnapshot>,
    prev_clear_seq: u64,
}

impl InteractiveTerminal {
    pub fn new(rows: u16, cols: u16, dark_theme: bool) -> Self {
        let state = Arc::new(Mutex::new(CallbackState {
            dark_theme,
            ..Default::default()
        }));
        let parser = vt100::Parser::new_with_callbacks(
            rows.max(1),
            cols.max(1),
            DEFAULT_SCROLLBACK_LEN,
            TermCallbacks(Arc::clone(&state)),
        );
        Self {
            parser,
            state,
            prev_sb_len: 0,
            last_sb_tail: None,
            prev_clear_seq: 0,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        self.parser.process(bytes);
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut st.replies)
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        self.parser
            .screen_mut()
            .set_size(rows.max(1), cols.max(1));
    }

    pub fn snapshot(&mut self) -> TermScreenSnapshot {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let clear_seq = st.clear_scrollback_seq;
        let title = st.title.clone();
        let cwd = st.cwd.clone();
        let clipboard = st.clipboard.take();
        let bell = std::mem::take(&mut st.bell);
        let cursor_shape = st.cursor_shape.unwrap_or("block").to_owned();
        let cursor_blink = st.cursor_blink;
        let focus_events = st.focus_events;
        drop(st);

        let history_reset = clear_seq != self.prev_clear_seq;
        if history_reset {
            self.prev_clear_seq = clear_seq;
            self.prev_sb_len = 0;
            self.last_sb_tail = None;
        }

        let screen = self.parser.screen_mut();
        let (rows, cols) = screen.size();
        let alt_screen = screen.alternate_screen();

        let mut appended_history = Vec::new();
        if !alt_screen && rows > 0 && cols > 0 {
            screen.set_scrollback(usize::MAX);
            let cur_sb = screen.scrollback();
            let mut new_count = 0usize;
            if cur_sb > self.prev_sb_len {
                new_count = cur_sb - self.prev_sb_len;
            } else if cur_sb == DEFAULT_SCROLLBACK_LEN
                && self.prev_sb_len == DEFAULT_SCROLLBACK_LEN
                && let Some(ref prev_tail) = self.last_sb_tail
            {
                let probe_max = cur_sb.min(512);
                for off in 1..=probe_max {
                    screen.set_scrollback(off);
                    let row0 = extract_row(screen, 0, cols);
                    if &row0 == prev_tail {
                        new_count = off - 1;
                        break;
                    }
                }
            }
            if new_count > 0 {
                let mut remaining = new_count;
                let step = usize::from(rows);
                while remaining > 0 {
                    screen.set_scrollback(remaining);
                    let take = remaining.min(step);
                    for r in 0..take {
                        appended_history.push(extract_row(screen, r as u16, cols));
                    }
                    remaining -= take;
                }
            }
            screen.set_scrollback(0);
            self.prev_sb_len = cur_sb;
            if let Some(last) = appended_history.last() {
                self.last_sb_tail = Some(last.clone());
            }
        }

        let lines = (0..rows)
            .map(|r| extract_row(screen, r, cols))
            .collect();
        let (cursor_row, cursor_col) = screen.cursor_position();
        let mouse_mode = match screen.mouse_protocol_mode() {
            vt100::MouseProtocolMode::None => "none",
            vt100::MouseProtocolMode::Press | vt100::MouseProtocolMode::PressRelease => "press",
            vt100::MouseProtocolMode::ButtonMotion => "drag",
            vt100::MouseProtocolMode::AnyMotion => "motion",
        }
        .to_owned();
        let mouse_sgr = matches!(
            screen.mouse_protocol_encoding(),
            vt100::MouseProtocolEncoding::Sgr
        );

        TermScreenSnapshot {
            cols,
            rows,
            cursor_row,
            cursor_col,
            cursor_visible: !screen.hide_cursor(),
            cursor_shape,
            cursor_blink,
            alt_screen,
            app_cursor: screen.application_cursor(),
            app_keypad: screen.application_keypad(),
            bracketed_paste: screen.bracketed_paste(),
            focus_events,
            mouse_mode,
            mouse_sgr,
            title,
            cwd,
            clipboard,
            bell,
            history_reset,
            appended_history,
            lines,
        }
    }
}

fn extract_row(screen: &vt100::Screen, row: u16, cols: u16) -> TermLineSnapshot {
    let mut end_col = 0u16;
    for col in (0..cols).rev() {
        if let Some(cell) = screen.cell(row, col)
            && (cell.has_contents() || cell.is_wide_continuation() || cell_has_visual_style(cell))
        {
            end_col = col + 1;
            break;
        }
    }

    let mut text = String::with_capacity(usize::from(end_col));
    let mut wide_cols = Vec::new();
    let mut runs: Vec<TermRunSnapshot> = Vec::new();
    let mut prev_style: Option<(u32, u32, u8)> = None;

    for col in 0..end_col {
        let Some(cell) = screen.cell(row, col) else {
            continue;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        let fg = encode_color(cell.fgcolor());
        let bg = encode_color(cell.bgcolor());
        let attrs = encode_attrs(cell);
        let style = (fg, bg, attrs);
        if prev_style != Some(style) {
            runs.push(TermRunSnapshot {
                start: col,
                fg,
                bg,
                attrs,
            });
            prev_style = Some(style);
        }
        if cell.is_wide() {
            wide_cols.push(col);
        }
        let contents = cell.contents();
        if contents.is_empty() {
            text.push(' ');
        } else {
            text.push_str(contents);
        }
    }

    if runs.len() == 1 && runs[0].fg == 0 && runs[0].bg == 0 && runs[0].attrs == 0 {
        runs.clear();
    }

    TermLineSnapshot {
        text,
        wide_cols,
        runs,
        wrapped: screen.row_wrapped(row),
    }
}
