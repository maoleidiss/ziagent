use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::Path;

use flate2::read::DeflateDecoder;
use quick_xml::Reader as XmlReader;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use ziagent_core::tool::{FileRead, ToolExecutionError, ToolOutput, content_hash};

use crate::workspace::Workspace;
use crate::{MAX_BYTES, ReadArgs};

const MAX_DOC_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ZIP_ENTRY_BYTES: usize = 32 * 1024 * 1024;
const DEFAULT_PDF_PAGES: usize = 40;
const MAX_PDF_PAGES: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DocKind {
    Pdf,
    Docx,
    Pptx,
    Xlsx,
    Epub,
}

pub(crate) fn doc_kind(path: &Path) -> Option<DocKind> {
    let ext = path.extension()?.to_str()?;
    if ext.eq_ignore_ascii_case("pdf") {
        Some(DocKind::Pdf)
    } else if ext.eq_ignore_ascii_case("docx") {
        Some(DocKind::Docx)
    } else if ext.eq_ignore_ascii_case("pptx") {
        Some(DocKind::Pptx)
    } else if ext.eq_ignore_ascii_case("xlsx") {
        Some(DocKind::Xlsx)
    } else if ext.eq_ignore_ascii_case("epub") {
        Some(DocKind::Epub)
    } else {
        None
    }
}

pub(crate) fn read_document(
    workspace: &dyn Workspace,
    path: &Path,
    shown: &str,
    kind: DocKind,
    args: &ReadArgs,
) -> Result<(ToolOutput, FileRead), ToolExecutionError> {
    let contents = workspace
        .read(path, MAX_DOC_FILE_BYTES + 1)
        .map_err(|err| crate::workspace::text_error(shown, err))?;
    if contents.size > MAX_DOC_FILE_BYTES {
        return Err(ToolExecutionError::invalid_args(format!(
            "{shown}: document size {} MB exceeds limit {} MB",
            contents.size / (1024 * 1024),
            MAX_DOC_FILE_BYTES / (1024 * 1024)
        )));
    }
    let hash = content_hash(&contents.bytes);
    let rendered = match kind {
        DocKind::Pdf => extract_pdf(&contents.bytes, shown, args)?,
        DocKind::Docx => {
            let text = extract_docx(&contents.bytes)
                .map_err(|msg| ToolExecutionError::invalid_args(format!("{shown}: {msg}")))?;
            format_paginated_doc("DOCX", shown, &text, args)
        }
        DocKind::Pptx => {
            let text = extract_pptx(&contents.bytes)
                .map_err(|msg| ToolExecutionError::invalid_args(format!("{shown}: {msg}")))?;
            format_paginated_doc("PPTX", shown, &text, args)
        }
        DocKind::Xlsx => {
            let text = extract_xlsx(&contents.bytes)
                .map_err(|msg| ToolExecutionError::invalid_args(format!("{shown}: {msg}")))?;
            format_paginated_doc("XLSX", shown, &text, args)
        }
        DocKind::Epub => {
            let text = crate::epub::extract_epub_markdown_bytes(&contents.bytes)
                .map_err(|msg| ToolExecutionError::invalid_args(format!("{shown}: {msg}")))?;
            format_paginated_doc("EPUB", shown, &text, args)
        }
    };
    let read = FileRead::new(shown, hash);
    Ok((ToolOutput::text(rendered), read))
}

pub fn extract_document_preview(path: &Path) -> Result<(String, String), String> {
    let kind = doc_kind(path).ok_or_else(|| "仅支持 pdf/docx/pptx/xlsx/epub 文档预览".to_owned())?;
    let meta = std::fs::metadata(path).map_err(|e| format!("无法读取文档：{e}"))?;
    if meta.len() > MAX_DOC_FILE_BYTES {
        return Err(format!(
            "文档体积超过预览上限（最大 {} MB）",
            MAX_DOC_FILE_BYTES / (1024 * 1024)
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("读取文档内容失败：{e}"))?;
    let (ext, text) = match kind {
        DocKind::Pdf => ("pdf", extract_search_text(kind, &bytes).unwrap_or_default()),
        DocKind::Docx => ("docx", extract_docx_markdown(&bytes).unwrap_or_default()),
        DocKind::Pptx => ("pptx", extract_pptx_markdown(&bytes).unwrap_or_default()),
        DocKind::Xlsx => ("xlsx", extract_xlsx_markdown(&bytes).unwrap_or_default()),
        DocKind::Epub => ("epub", crate::epub::extract_epub_markdown_bytes(&bytes).unwrap_or_default()),
    };
    Ok((ext.to_owned(), text))
}

/// 从内存 PDF 字节流抽取纯文本（供 `web_fetch` 远程 PDF 直读复用，上限 `MAX_PDF_PAGES` 页）。
pub fn extract_pdf_text_bytes(bytes: &[u8]) -> Result<String, String> {
    let doc = lopdf::Document::load_mem(bytes).map_err(|e| format!("PDF 解析失败：{e}"))?;
    let pages: Vec<(u32, lopdf::ObjectId)> = doc.get_pages().into_iter().collect();
    let total_pages = pages.len();
    if total_pages == 0 {
        return Ok("[empty PDF]\n".to_owned());
    }
    let mut out = format!("[PDF | {total_pages} pages]\n");
    for &(page_num, page_id) in pages.iter().take(MAX_PDF_PAGES) {
        let cleaned = extract_pdf_page_text(&doc, page_num, page_id);
        if !cleaned.is_empty() {
            let _ = writeln!(out, "--- Page {page_num} ---");
            out.push_str(&cleaned);
            if !out.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    if total_pages > MAX_PDF_PAGES {
        let _ = writeln!(
            out,
            "[truncated after {MAX_PDF_PAGES} of {total_pages} pages]"
        );
    }
    Ok(out)
}

pub(crate) fn extract_search_text(kind: DocKind, bytes: &[u8]) -> Option<String> {
    if bytes.len() as u64 > MAX_DOC_FILE_BYTES {
        return None;
    }
    match kind {
        DocKind::Pdf => {
            let doc = lopdf::Document::load_mem(bytes).ok()?;
            let pages: Vec<(u32, lopdf::ObjectId)> = doc.get_pages().into_iter().collect();
            let mut out = String::new();
            for &(page_num, page_id) in pages.iter().take(MAX_PDF_PAGES) {
                let cleaned = extract_pdf_page_text(&doc, page_num, page_id);
                if !cleaned.is_empty() {
                    let _ = writeln!(out, "--- Page {page_num} ---");
                    out.push_str(&cleaned);
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
            }
            (!out.is_empty()).then_some(out)
        }
        DocKind::Docx => extract_docx(bytes).ok(),
        DocKind::Pptx => extract_pptx(bytes).ok(),
        DocKind::Xlsx => extract_xlsx(bytes).ok(),
        DocKind::Epub => crate::epub::extract_epub_markdown_bytes(bytes).ok(),
    }
}

fn format_paginated_doc(kind: &str, shown: &str, text: &str, args: &ReadArgs) -> String {
    let first = args.offset.unwrap_or(1).max(1);
    let limit = args
        .limit
        .unwrap_or(crate::DEFAULT_LINES)
        .min(crate::MAX_LINES);
    let body = crate::show_lines(text, first, limit, MAX_BYTES);
    format!("[{kind} document: {shown}]\n{body}")
}

fn extract_pdf(bytes: &[u8], shown: &str, args: &ReadArgs) -> Result<String, ToolExecutionError> {
    let doc = lopdf::Document::load_mem(bytes)
        .map_err(|err| ToolExecutionError::invalid_args(format!("{shown}: PDF parse failed: {err}")))?;
    let pages: Vec<(u32, lopdf::ObjectId)> = doc.get_pages().into_iter().collect();
    let total_pages = pages.len();
    if total_pages == 0 {
        return Ok(format!("[PDF document: {shown} | 0 pages]\n[empty PDF]\n"));
    }
    let start_page = args.offset.unwrap_or(1).max(1);
    if start_page > total_pages {
        return Ok(format!(
            "[PDF document: {shown} | {total_pages} pages]\n[offset {start_page} exceeds total pages {total_pages}]\n"
        ));
    }
    let max_pages = args
        .limit
        .unwrap_or(DEFAULT_PDF_PAGES)
        .clamp(1, MAX_PDF_PAGES);
    let end_idx = (start_page - 1 + max_pages).min(total_pages);
    let mut out = format!("[PDF document: {shown} | {total_pages} pages]\n");
    let mut last_shown = start_page - 1;
    let mut reached_cap = false;

    for &(page_num, page_id) in &pages[(start_page - 1)..end_idx] {
        let cleaned = extract_pdf_page_text(&doc, page_num, page_id);
        let section = if cleaned.is_empty() {
            format!("--- Page {page_num} ---\n[no selectable text; may be a scanned image]\n")
        } else {
            format!("--- Page {page_num} ---\n{cleaned}\n")
        };
        if last_shown >= start_page && out.len() + section.len() > MAX_BYTES {
            reached_cap = true;
            break;
        }
        if out.len() + section.len() > MAX_BYTES {
            let budget = MAX_BYTES.saturating_sub(out.len()).max(256);
            let cut = truncate_utf8(&section, budget);
            out.push_str(cut);
            out.push_str("\n[page output reached per-read byte limit]\n");
            last_shown = page_num as usize;
            reached_cap = true;
            break;
        }
        out.push_str(&section);
        last_shown = page_num as usize;
    }

    if last_shown < total_pages {
        let cap_note = if reached_cap {
            format!(" (reached {} KB limit)", MAX_BYTES / 1024)
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "[shown pages {start_page}–{last_shown} of {total_pages}{cap_note}; pass offset={} to continue]",
            last_shown + 1
        );
    }
    Ok(out)
}

fn extract_pdf_page_text(doc: &lopdf::Document, page_num: u32, page_id: lopdf::ObjectId) -> String {
    if let Ok(extracted) = doc.extract_text(&[page_num]) {
        let cleaned = normalize_pdf_text(&extracted);
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    // Fallback for LaTeX/arXiv/Type0 PDFs where lopdf::extract_text aborts on a single unsupported font encoding.
    let Ok(raw_content) = doc.get_page_content(page_id) else {
        return String::new();
    };
    let Ok(content) = lopdf::content::Content::decode(&raw_content) else {
        return String::new();
    };
    let cmaps = collect_page_tounicode_cmaps(doc, page_id);
    let mut cur_font: Option<String> = None;
    let mut buf = String::new();
    for op in &content.operations {
        match op.operator.as_str() {
            "Tf" => {
                if let Some(lopdf::Object::Name(name)) = op.operands.first() {
                    cur_font = Some(String::from_utf8_lossy(name).into_owned());
                }
            }
            "Tj" | "'" | "\"" => {
                if op.operator != "Tj" && !buf.ends_with('\n') && !buf.is_empty() {
                    buf.push('\n');
                }
                if let Some(lopdf::Object::String(bytes, _)) = op.operands.last() {
                    let cmap = cur_font.as_deref().and_then(|f| cmaps.get(f));
                    decode_pdf_bytes_into(bytes, cmap, &mut buf);
                }
            }
            "TJ" => {
                if let Some(lopdf::Object::Array(items)) = op.operands.first() {
                    let cmap = cur_font.as_deref().and_then(|f| cmaps.get(f));
                    for item in items {
                        match item {
                            lopdf::Object::String(bytes, _) => {
                                decode_pdf_bytes_into(bytes, cmap, &mut buf);
                            }
                            lopdf::Object::Integer(n) if *n <= -120 => {
                                if !buf.ends_with([' ', '\n']) && !buf.is_empty() {
                                    buf.push(' ');
                                }
                            }
                            lopdf::Object::Real(n) if *n <= -120.0 => {
                                if !buf.ends_with([' ', '\n']) && !buf.is_empty() {
                                    buf.push(' ');
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            "T*" | "ET" => {
                if !buf.ends_with('\n') && !buf.is_empty() {
                    buf.push('\n');
                }
            }
            "Td" | "TD" => {
                let ty = op.operands.get(1).and_then(pdf_obj_f32).unwrap_or(0.0);
                if ty.abs() > 1.0 && !buf.ends_with('\n') && !buf.is_empty() {
                    buf.push('\n');
                } else if !buf.ends_with([' ', '\n']) && !buf.is_empty() {
                    buf.push(' ');
                }
            }
            _ => {}
        }
    }
    normalize_pdf_text(&buf)
}

fn pdf_obj_f32(obj: &lopdf::Object) -> Option<f32> {
    match obj {
        lopdf::Object::Integer(v) => Some(*v as f32),
        lopdf::Object::Real(v) => Some(*v),
        _ => None,
    }
}

fn collect_page_tounicode_cmaps(
    doc: &lopdf::Document,
    page_id: lopdf::ObjectId,
) -> std::collections::HashMap<String, std::collections::HashMap<u32, String>> {
    let mut out = std::collections::HashMap::new();
    let Ok(fonts) = doc.get_page_fonts(page_id) else {
        return out;
    };
    for (name_bytes, font_dict) in fonts {
        let Ok(to_uni_ref) = font_dict.get(b"ToUnicode") else {
            continue;
        };
        let stream_obj = match to_uni_ref {
            lopdf::Object::Reference(id) => doc.get_object(*id).ok(),
            other => Some(other),
        };
        let Some(lopdf::Object::Stream(stream)) = stream_obj else {
            continue;
        };
        let Ok(raw) = stream.decompressed_content() else {
            continue;
        };
        let map = parse_tounicode_cmap(&String::from_utf8_lossy(&raw));
        if !map.is_empty() {
            out.insert(String::from_utf8_lossy(&name_bytes).into_owned(), map);
        }
    }
    out
}

fn parse_tounicode_cmap(cmap: &str) -> std::collections::HashMap<u32, String> {
    let mut map = std::collections::HashMap::new();
    let mut mode = 0u8; // 1 = bfchar, 2 = bfrange
    for line in cmap.lines() {
        let l = line.trim();
        if l.contains("beginbfchar") {
            mode = 1;
            continue;
        }
        if l.contains("endbfchar") || l.contains("endbfrange") {
            mode = 0;
            continue;
        }
        if l.contains("beginbfrange") {
            mode = 2;
            continue;
        }
        if mode == 0 {
            continue;
        }
        let hexes = extract_angle_hexes(l);
        if mode == 1 && hexes.len() >= 2 {
            if let Some(code) = u32::from_str_radix(hexes[0], 16).ok()
                && let Some(decoded) = decode_cmap_hex_utf16(hexes[1])
            {
                map.insert(code, decoded);
            }
        } else if mode == 2 && hexes.len() >= 3 {
            if let (Ok(start), Ok(end), Ok(mut dst)) = (
                u32::from_str_radix(hexes[0], 16),
                u32::from_str_radix(hexes[1], 16),
                u32::from_str_radix(hexes[2], 16),
            ) {
                for code in start..=end.min(start.saturating_add(512)) {
                    if let Some(ch) = char::from_u32(dst) {
                        map.insert(code, ch.to_string());
                    }
                    dst = dst.saturating_add(1);
                }
            }
        }
    }
    map
}

fn extract_angle_hexes(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(open) = rest.find('<') {
        rest = &rest[open + 1..];
        let Some(close) = rest.find('>') else { break };
        out.push(rest[..close].trim());
        rest = &rest[close + 1..];
    }
    out
}

fn decode_cmap_hex_utf16(hex: &str) -> Option<String> {
    if hex.is_empty() || hex.len() % 2 != 0 {
        return None;
    }
    let bytes: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect::<Option<Vec<_>>>()?;
    if bytes.len() >= 2 && bytes.len() % 2 == 0 {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16(&units).ok()
    } else {
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

fn decode_pdf_bytes_into(
    bytes: &[u8],
    cmap: Option<&std::collections::HashMap<u32, String>>,
    out: &mut String,
) {
    if bytes.starts_with(&[0xFE, 0xFF]) && bytes.len() >= 4 {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        out.push_str(&String::from_utf16_lossy(&units));
        return;
    }
    if let Some(map) = cmap {
        let has_2byte = map.keys().any(|&k| k > 0xFF);
        if has_2byte && bytes.len() >= 2 && bytes.len() % 2 == 0 {
            let mut matched = 0usize;
            let mut tmp = String::new();
            for chunk in bytes.chunks_exact(2) {
                let code = u32::from(u16::from_be_bytes([chunk[0], chunk[1]]));
                if let Some(s) = map.get(&code) {
                    tmp.push_str(s);
                    matched += 1;
                }
            }
            if matched > 0 {
                out.push_str(&tmp);
                return;
            }
        }
        let mut matched = 0usize;
        let mut tmp = String::new();
        for &b in bytes {
            if let Some(s) = map.get(&u32::from(b)) {
                tmp.push_str(s);
                matched += 1;
            } else if (0x20..=0x7E).contains(&b) {
                tmp.push(b as char);
            }
        }
        if matched > 0 {
            out.push_str(&tmp);
            return;
        }
    }
    for &b in bytes {
        if (0x20..=0x7E).contains(&b) || b == b'\t' {
            out.push(b as char);
        } else if b >= 0xA0 {
            out.push(b as char);
        }
    }
}

fn normalize_pdf_text(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_blank = true;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !prev_blank {
                out.push('\n');
                prev_blank = true;
            }
            continue;
        }
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(trimmed);
        prev_blank = false;
    }
    out
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

// ---------------------------------------------------------------------------
// Minimal Pure-Rust ZIP Central Directory Reader (Stored + Deflate)
// ---------------------------------------------------------------------------

struct ZipEntry {
    method: u16,
    compressed_size: usize,
    uncompressed_size: usize,
    local_header_offset: usize,
}

struct ZipReader<'a> {
    data: &'a [u8],
    entries: BTreeMap<String, ZipEntry>,
}

impl<'a> ZipReader<'a> {
    fn open(data: &'a [u8]) -> Result<Self, String> {
        if data.len() < 22 {
            return Err("file is not a valid ZIP/Office container (too short)".into());
        }
        let search_start = data.len().saturating_sub(65_557);
        let eocd = (search_start..=(data.len() - 22))
            .rev()
            .find(|&i| &data[i..i + 4] == b"PK\x05\x06")
            .ok_or_else(|| "ZIP end of central directory (EOCD) not found".to_owned())?;
        let total_entries = read_u16(data, eocd + 10) as usize;
        let cd_size = read_u32(data, eocd + 12) as usize;
        let cd_offset = read_u32(data, eocd + 16) as usize;
        if cd_offset.saturating_add(cd_size) > data.len() {
            return Err("ZIP central directory out of bounds".into());
        }
        let mut entries = BTreeMap::new();
        let mut pos = cd_offset;
        let cd_end = cd_offset + cd_size;
        for _ in 0..total_entries {
            if pos + 46 > cd_end || &data[pos..pos + 4] != b"PK\x01\x02" {
                break;
            }
            let method = read_u16(data, pos + 10);
            let compressed_size = read_u32(data, pos + 20) as usize;
            let uncompressed_size = read_u32(data, pos + 24) as usize;
            let name_len = read_u16(data, pos + 28) as usize;
            let extra_len = read_u16(data, pos + 30) as usize;
            let comment_len = read_u16(data, pos + 32) as usize;
            let local_header_offset = read_u32(data, pos + 42) as usize;
            let name_start = pos + 46;
            let name_end = name_start + name_len;
            if name_end > cd_end {
                break;
            }
            let name = String::from_utf8_lossy(&data[name_start..name_end]).into_owned();
            entries.insert(
                name,
                ZipEntry {
                    method,
                    compressed_size,
                    uncompressed_size,
                    local_header_offset,
                },
            );
            pos = name_end
                .saturating_add(extra_len)
                .saturating_add(comment_len);
        }
        Ok(Self { data, entries })
    }

    fn read_entry(&self, name: &str) -> Result<Vec<u8>, String> {
        let entry = self
            .entries
            .get(name)
            .ok_or_else(|| format!("missing archive entry: {name}"))?;
        if entry.uncompressed_size > MAX_ZIP_ENTRY_BYTES {
            return Err(format!("archive entry {name} uncompressed size exceeds 16 MB limit"));
        }
        let off = entry.local_header_offset;
        if off + 30 > self.data.len() || &self.data[off..off + 4] != b"PK\x03\x04" {
            return Err(format!("archive entry {name} has corrupt local header"));
        }
        let name_len = read_u16(self.data, off + 26) as usize;
        let extra_len = read_u16(self.data, off + 28) as usize;
        let start = off + 30 + name_len + extra_len;
        let end = start.saturating_add(entry.compressed_size);
        if end > self.data.len() {
            return Err(format!("archive entry {name} data range out of bounds"));
        }
        let raw = &self.data[start..end];
        match entry.method {
            0 => Ok(raw.to_vec()),
            8 => {
                let mut decoder = DeflateDecoder::new(raw).take((MAX_ZIP_ENTRY_BYTES + 1) as u64);
                let mut out = Vec::with_capacity(entry.uncompressed_size.min(64 * 1024));
                decoder
                    .read_to_end(&mut out)
                    .map_err(|err| format!("failed to decompress {name}: {err}"))?;
                if out.len() > MAX_ZIP_ENTRY_BYTES {
                    return Err(format!("archive entry {name} decompressed size exceeds 16 MB limit"));
                }
                Ok(out)
            }
            other => Err(format!("unsupported ZIP compression method {other} (entry {name})")),
        }
    }
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn local_name(name: &str) -> &str {
    match name.rsplit_once(':') {
        Some((_, local)) => local,
        None => name,
    }
}

// ---------------------------------------------------------------------------
// DOCX / PPTX / XLSX Extractors via quick-xml
// ---------------------------------------------------------------------------

fn extract_docx(bytes: &[u8]) -> Result<String, String> {
    let zip = ZipReader::open(bytes)?;
    let xml = zip.read_entry("word/document.xml")?;
    let mut reader = XmlReader::from_reader(xml.as_slice());
    let mut buf = Vec::new();
    let mut out = String::new();
    let mut in_text = false;
    let mut in_table_row = false;
    let mut cell_in_row = 0usize;
    let mut para_buf = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                "t" => in_text = true,
                "tr" => {
                    in_table_row = true;
                    cell_in_row = 0;
                }
                "tc" => {
                    if in_table_row && cell_in_row > 0 {
                        out.push_str(" | ");
                    }
                    cell_in_row += 1;
                }
                _ => {}
            },
            Ok(Event::Empty(e)) => match local_name(e.name().as_ref()) {
                "tab" => para_buf.push('\t'),
                "br" | "cr" => para_buf.push('\n'),
                _ => {}
            },
            Ok(Event::Text(e)) if in_text => {
                para_buf.push_str(e.as_ref());
            }
            Ok(Event::GeneralRef(e)) if in_text => {
                if let Some(ch) = resolve_xml_entity(e.as_ref()) {
                    para_buf.push_str(ch);
                }
            }
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                "t" => in_text = false,
                "p" => {
                    if in_table_row {
                        let trimmed = para_buf.trim();
                        if !trimmed.is_empty() {
                            if !out.is_empty() && !out.ends_with('\n') && !out.ends_with(" | ") {
                                out.push(' ');
                            }
                            out.push_str(trimmed);
                        }
                    } else if !para_buf.is_empty() {
                        out.push_str(&para_buf);
                        out.push('\n');
                    }
                    para_buf.clear();
                }
                "tr" => {
                    in_table_row = false;
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(err) => return Err(format!("word/document.xml parse failed: {err}")),
            _ => {}
        }
        buf.clear();
    }
    if !para_buf.is_empty() {
        out.push_str(&para_buf);
        out.push('\n');
    }
    Ok(out)
}

fn attr_val(e: &quick_xml::events::BytesStart<'_>, target: &str) -> Option<String> {
    for attr in e.attributes().flatten() {
        if local_name(attr.key.as_ref()) == target && let Ok(val) = attr.normalized_value(Default::default()) {
            return Some(val.into_owned());
        }
    }
    None
}

fn bool_attr_on(e: &quick_xml::events::BytesStart<'_>) -> bool {
    !matches!(attr_val(e, "val").as_deref().map(str::trim), Some("0" | "false" | "False" | "off"))
}

fn parse_docx_heading_level(style: &str) -> u8 {
    let s = style.trim().to_ascii_lowercase();
    if s == "title" || s == "标题" { return 1; }
    if s == "subtitle" || s == "副标题" { return 7; }
    for prefix in ["heading", "heading ", "标题", "标题 "] {
        if let Some(rest) = s.strip_prefix(prefix) && let Ok(n) = rest.trim().parse::<u8>() && (1..=6).contains(&n) {
            return n;
        }
    }
    0
}

fn parse_docx_ordered_num_ids(zip: &ZipReader<'_>) -> std::collections::HashSet<String> {
    let (mut abstract_ordered, mut ordered_num_ids) = (std::collections::HashSet::new(), std::collections::HashSet::new());
    let Ok(xml) = zip.read_entry("word/numbering.xml") else { return ordered_num_ids; };
    let (mut reader, mut buf, mut cur_abstract, mut cur_num) = (XmlReader::from_reader(xml.as_slice()), Vec::new(), None::<String>, None::<String>);
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e) | Event::Empty(ref e)) => match local_name(e.name().as_ref()) {
                "abstractNum" => cur_abstract = attr_val(e, "abstractNumId"),
                "num" => cur_num = attr_val(e, "numId"),
                "numFmt" => if let (Some(aid), Some(fmt)) = (&cur_abstract, attr_val(e, "val")) && !matches!(fmt.as_str(), "bullet" | "none") {
                    abstract_ordered.insert(aid.clone());
                },
                "abstractNumId" => if let (Some(nid), Some(aid)) = (&cur_num, attr_val(e, "val")) && abstract_ordered.contains(&aid) {
                    ordered_num_ids.insert(nid.clone());
                },
                _ => {}
            },
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                "abstractNum" => cur_abstract = None,
                "num" => cur_num = None,
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    ordered_num_ids
}

fn format_docx_run(raw: &str, heading: u8, bold: bool, italic: bool, strike: bool, code: bool) -> String {
    if raw.is_empty() { return String::new(); }
    let trimmed = raw.trim();
    if trimmed.is_empty() { return raw.to_owned(); }
    let (lead, trail) = (&raw[..raw.len() - raw.trim_start().len()], &raw[raw.trim_end().len()..]);
    let mut core = trimmed.to_owned();
    if code {
        core = format!("`{}`", core.replace('`', "'"));
    } else {
        if strike { core = format!("~~{core}~~"); }
        if italic { core = format!("*{core}*"); }
        if bold && heading == 0 { core = format!("**{core}**"); }
    }
    format!("{lead}{core}{trail}")
}

fn push_gfm_table(out: &mut String, rows: &[Vec<String>]) {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.is_empty() || cols == 0 { return; }
    if !out.is_empty() && !out.ends_with("\n\n") {
        if !out.ends_with('\n') { out.push('\n'); }
        out.push('\n');
    }
    let write_row = |dst: &mut String, cells: &[String]| {
        dst.push('|');
        for idx in 0..cols {
            let cell = cells.get(idx).map(|s| s.trim().replace('|', "\\|").replace('\n', "<br>")).unwrap_or_default();
            let _ = write!(dst, " {cell} |");
        }
        dst.push('\n');
    };
    write_row(out, &rows[0]);
    out.push('|');
    for _ in 0..cols { out.push_str(" --- |"); }
    out.push('\n');
    for row in rows.iter().skip(1) { write_row(out, row); }
}

/// 将 DOCX 解析为结构化 GFM Markdown（保留标题/列表/加粗斜体/表格/超链接/嵌入图片/批注/脚注）。
fn extract_docx_markdown(bytes: &[u8]) -> Result<String, String> {
    let zip = ZipReader::open(bytes)?;
    let ordered_nums = parse_docx_ordered_num_ids(&zip);
    let rels = parse_docx_rels(&zip);
    let footnotes = parse_docx_notes_xml(&zip, "word/footnotes.xml", "footnote");
    let comments = parse_docx_notes_xml(&zip, "word/comments.xml", "comment");
    let xml = zip.read_entry("word/document.xml")?;
    let (mut reader, mut buf, mut out) = (XmlReader::from_reader(xml.as_slice()), Vec::new(), String::new());
    let (mut in_text, mut in_p, mut in_r, mut is_list, mut last_was_list, mut list_ordered) = (false, false, false, false, false, false);
    let (mut bold, mut italic, mut strike, mut code, mut in_tc) = (false, false, false, false, false);
    let (mut heading, mut list_level, mut tbl_depth) = (0u8, 0usize, 0usize);
    let (mut para_buf, mut run_buf, mut cell_buf) = (String::new(), String::new(), String::new());
    let (mut table_rows, mut current_row): (Vec<Vec<String>>, Vec<String>) = (Vec::new(), Vec::new());
    let mut active_hyperlink: Option<String> = None;
    let mut hyperlink_text = String::new();
    let mut embedded_images = 0usize;
    let mut used_footnotes: Vec<String> = Vec::new();
    let mut used_comments: Vec<String> = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(ev @ (Event::Start(_) | Event::Empty(_))) => {
                let is_start = matches!(ev, Event::Start(_));
                let (Event::Start(e) | Event::Empty(e)) = ev else { unreachable!() };
                match local_name(e.name().as_ref()) {
                    "tbl" if is_start => { tbl_depth += 1; if tbl_depth == 1 { table_rows.clear(); } }
                    "tr" if is_start && tbl_depth == 1 => current_row.clear(),
                    "tc" if is_start && tbl_depth == 1 => { in_tc = true; cell_buf.clear(); }
                    "p" if is_start => { in_p = true; heading = 0; is_list = false; list_level = 0; list_ordered = false; para_buf.clear(); }
                    "hyperlink" if is_start => {
                        if let Some(rid) = attr_val(&e, "id")
                            && let Some((target, is_ext)) = rels.get(&rid)
                            && *is_ext
                        {
                            active_hyperlink = Some(target.clone());
                            hyperlink_text.clear();
                        }
                    }
                    "r" if is_start => { in_r = true; bold = false; italic = false; strike = false; code = false; run_buf.clear(); }
                    "t" if is_start => in_text = true,
                    "tab" => if in_r { run_buf.push(' '); } else { para_buf.push(' '); },
                    "br" | "cr" => if in_r { run_buf.push('\n'); } else { para_buf.push('\n'); },
                    "blip" | "imagedata" if embedded_images < 12 => {
                        let rid = attr_val(&e, "embed").or_else(|| attr_val(&e, "id"));
                        if let Some(rid) = rid
                            && let Some((target, false)) = rels.get(&rid)
                            && let Some(data_uri) = load_docx_image_data_uri(&zip, target)
                        {
                            embedded_images += 1;
                            para_buf.push_str(&format!("\n![image]({data_uri})\n"));
                        }
                    }
                    "footnoteReference" => {
                        if let Some(fid) = attr_val(&e, "id")
                            && footnotes.contains_key(&fid)
                        {
                            para_buf.push_str(&format!("[^{fid}]"));
                            if !used_footnotes.contains(&fid) {
                                used_footnotes.push(fid);
                            }
                        }
                    }
                    "commentReference" => {
                        if let Some(cid) = attr_val(&e, "id")
                            && comments.contains_key(&cid)
                        {
                            para_buf.push_str(&format!(" `[批注#{cid}]`"));
                            if !used_comments.contains(&cid) {
                                used_comments.push(cid);
                            }
                        }
                    }
                    "pStyle" if in_p => if let Some(v) = attr_val(&e, "val") { heading = parse_docx_heading_level(&v); },
                    "numPr" if in_p => is_list = true,
                    "ilvl" if in_p && is_list => if let Some(v) = attr_val(&e, "val").and_then(|s| s.parse::<usize>().ok()) { list_level = v.min(4); },
                    "numId" if in_p && is_list => if let Some(v) = attr_val(&e, "val") { list_ordered = ordered_nums.contains(v.trim()); },
                    "b" if in_r => bold = bool_attr_on(&e),
                    "i" if in_r => italic = bool_attr_on(&e),
                    "strike" | "dstrike" if in_r => strike = bool_attr_on(&e),
                    "rStyle" if in_r => if let Some(v) = attr_val(&e, "val") {
                        let lv = v.to_ascii_lowercase();
                        if lv.contains("code") || lv.contains("verbatim") { code = true; }
                    },
                    "rFonts" if in_r => if let Some(v) = attr_val(&e, "ascii").or_else(|| attr_val(&e, "eastAsia")) {
                        let l = v.to_ascii_lowercase();
                        if ["consolas", "courier", "cascadia", "mono", "menlo"].iter().any(|k| l.contains(k)) { code = true; }
                    },
                    _ => {}
                }
            }
            Ok(Event::Text(e)) if in_text => if in_r { run_buf.push_str(e.as_ref()); } else { para_buf.push_str(e.as_ref()); },
            Ok(Event::GeneralRef(e)) if in_text => if let Some(ch) = resolve_xml_entity(e.as_ref()) {
                if in_r { run_buf.push_str(ch); } else { para_buf.push_str(ch); }
            },
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                "t" => in_text = false,
                "r" => {
                    in_r = false;
                    if !run_buf.is_empty() {
                        let seg = format_docx_run(&run_buf, heading, bold, italic, strike, code);
                        if active_hyperlink.is_some() {
                            hyperlink_text.push_str(&seg);
                        } else {
                            para_buf.push_str(&seg);
                        }
                        run_buf.clear();
                    }
                }
                "hyperlink" => {
                    if let Some(url) = active_hyperlink.take() {
                        let label = hyperlink_text.trim();
                        if !label.is_empty() {
                            let _ = write!(para_buf, "[{label}]({url})");
                        }
                        hyperlink_text.clear();
                    }
                }
                "p" => {
                    in_p = false;
                    let text = para_buf.trim();
                    if in_tc && tbl_depth == 1 {
                        if !text.is_empty() {
                            if !cell_buf.is_empty() { cell_buf.push_str("<br>"); }
                            cell_buf.push_str(text);
                        }
                    } else if !text.is_empty() {
                        if !out.is_empty() {
                            if !out.ends_with('\n') { out.push('\n'); }
                            if !(is_list && last_was_list) && !out.ends_with("\n\n") { out.push('\n'); }
                        }
                        last_was_list = is_list && heading == 0;
                        match heading {
                            1..=6 => { for _ in 0..heading { out.push('#'); } out.push(' '); out.push_str(text); }
                            7 => { out.push_str("> "); out.push_str(text); }
                            _ if is_list => {
                                for _ in 0..list_level { out.push_str("  "); }
                                out.push_str(if list_ordered { "1. " } else { "- " });
                                out.push_str(text);
                            }
                            _ => out.push_str(text),
                        }
                        out.push('\n');
                    }
                    para_buf.clear();
                }
                "tc" if tbl_depth == 1 => { in_tc = false; current_row.push(std::mem::take(&mut cell_buf)); }
                "tr" if tbl_depth == 1 => if !current_row.is_empty() { table_rows.push(std::mem::take(&mut current_row)); },
                "tbl" => {
                    if tbl_depth == 1 { push_gfm_table(&mut out, &table_rows); table_rows.clear(); last_was_list = false; }
                    tbl_depth = tbl_depth.saturating_sub(1);
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(err) => return Err(format!("word/document.xml parse failed: {err}")),
            _ => {}
        }
        buf.clear();
    }

    if !used_comments.is_empty() {
        out.push_str("\n---\n\n> [!NOTE] 文档批注\n");
        for cid in used_comments {
            if let Some(txt) = comments.get(&cid) {
                let _ = writeln!(out, "> - **批注 #{cid}**：{txt}");
            }
        }
    }
    if !used_footnotes.is_empty() {
        out.push('\n');
        for fid in used_footnotes {
            if let Some(txt) = footnotes.get(&fid) {
                let _ = writeln!(out, "[^{fid}]: {txt}");
            }
        }
    }
    Ok(out.trim().to_owned())
}

fn parse_docx_rels(zip: &ZipReader<'_>) -> HashMap<String, (String, bool)> {
    let mut map = HashMap::new();
    let Ok(xml) = zip.read_entry("word/_rels/document.xml.rels") else { return map; };
    let mut r = XmlReader::from_reader(xml.as_slice());
    let mut buf = Vec::new();
    loop {
        match r.read_event_into(&mut buf) {
            Ok(Event::Start(ref e) | Event::Empty(ref e))
                if local_name(e.name().as_ref()) == "Relationship" =>
            {
                if let (Some(id), Some(target)) = (attr_val(e, "Id"), attr_val(e, "Target")) {
                    let is_ext = attr_val(e, "TargetMode")
                        .map(|m| m.eq_ignore_ascii_case("External"))
                        .unwrap_or(false)
                        || target.starts_with("http://")
                        || target.starts_with("https://");
                    let clean_target = if is_ext {
                        target
                    } else {
                        let t = target.trim_start_matches('/');
                        if t.starts_with("word/") { t.to_owned() } else { format!("word/{t}") }
                    };
                    map.insert(id, (clean_target, is_ext));
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    map
}

fn parse_docx_notes_xml(zip: &ZipReader<'_>, entry: &str, item_tag: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(xml) = zip.read_entry(entry) else { return map; };
    let mut r = XmlReader::from_reader(xml.as_slice());
    let mut buf = Vec::new();
    let mut cur_id: Option<String> = None;
    let mut cur_author: Option<String> = None;
    let mut cur_text = String::new();
    let mut in_t = false;
    loop {
        match r.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let qname = e.name();
                let name = local_name(qname.as_ref());
                if name == item_tag {
                    let id = attr_val(e, "id").unwrap_or_default();
                    if item_tag == "footnote" && matches!(id.as_str(), "-1" | "0") {
                        cur_id = None;
                    } else {
                        cur_id = (!id.is_empty()).then_some(id);
                        cur_author = attr_val(e, "author");
                        cur_text.clear();
                    }
                } else if name == "t" && cur_id.is_some() {
                    in_t = true;
                }
            }
            Ok(Event::Text(ref e)) if in_t => cur_text.push_str(e.as_ref()),
            Ok(Event::GeneralRef(ref e)) if in_t => {
                if let Some(ch) = resolve_xml_entity(e.as_ref()) {
                    cur_text.push_str(ch);
                }
            }
            Ok(Event::End(ref e)) => {
                let qname = e.name();
                let name = local_name(qname.as_ref());
                if name == "t" {
                    in_t = false;
                } else if name == item_tag
                    && let Some(id) = cur_id.take()
                {
                    let clean = cur_text.trim().replace('\n', " ");
                    if !clean.is_empty() {
                        let val = match cur_author.take() {
                            Some(a) if !a.is_empty() => format!("{a}: {clean}"),
                            _ => clean,
                        };
                        map.insert(id, val);
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    map
}

fn load_docx_image_data_uri(zip: &ZipReader<'_>, entry_path: &str) -> Option<String> {
    let ext = entry_path.rsplit('.').next()?.to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        _ => return None,
    };
    let bytes = zip.read_entry(entry_path).ok()?;
    if bytes.is_empty() || bytes.len() > 512 * 1024 {
        return None;
    }
    Some(format!("data:{mime};base64,{}", encode_base64(&bytes)))
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((triple >> 6) & 0x3F) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(triple & 0x3F) as usize] as char } else { '=' });
    }
    out
}

fn extract_pptx_markdown(bytes: &[u8]) -> Result<String, String> {
    let mut out = String::new();
    for line in extract_pptx(bytes)?.lines() {
        if let Some(rest) = line.strip_prefix("=== ").and_then(|s| s.strip_suffix(" ===")) {
            if !out.is_empty() { out.push('\n'); }
            let _ = writeln!(out, "## {rest}");
        } else if !line.trim().is_empty() {
            let _ = writeln!(out, "- {}", line.trim());
        }
    }
    Ok(out.trim().to_owned())
}

fn collect_xlsx_sheets(bytes: &[u8]) -> Result<Vec<(String, Vec<Vec<String>>)>, String> {
    let zip = ZipReader::open(bytes)?;
    let shared_strings = zip.read_entry("xl/sharedStrings.xml").ok().and_then(|x| parse_shared_strings(&x).ok()).unwrap_or_default();
    let sheet_names = zip.read_entry("xl/workbook.xml").ok().map(|x| parse_workbook_sheet_names(&x)).unwrap_or_default();
    let mut sheets: Vec<(usize, String)> = zip.entries.keys().filter_map(|name| {
        let num = name.strip_prefix("xl/worksheets/sheet")?.strip_suffix(".xml")?.parse::<usize>().ok()?;
        Some((num, name.clone()))
    }).collect();
    sheets.sort_by_key(|(num, _)| *num);
    if sheets.is_empty() { return Err("no worksheet XML found in XLSX".into()); }
    sheets.into_iter().enumerate().map(|(idx, (num, entry_name))| {
        let title = sheet_names.get(idx).cloned().unwrap_or_else(|| format!("Sheet{num}"));
        let rows = parse_worksheet_rows(&zip.read_entry(&entry_name)?, &shared_strings)?;
        Ok((title, rows))
    }).collect()
}

fn extract_xlsx_markdown(bytes: &[u8]) -> Result<String, String> {
    let mut out = String::new();
    for (sheet_title, rows) in collect_xlsx_sheets(bytes)? {
        if !out.is_empty() { out.push('\n'); }
        let _ = writeln!(out, "## {sheet_title}");
        push_gfm_table(&mut out, &rows);
    }
    Ok(out.trim().to_owned())
}

fn extract_pptx(bytes: &[u8]) -> Result<String, String> {
    let zip = ZipReader::open(bytes)?;
    let mut slides: Vec<(usize, String)> = zip.entries.keys().filter_map(|name| {
        let num = name.strip_prefix("ppt/slides/slide")?.strip_suffix(".xml")?.parse::<usize>().ok()?;
        Some((num, name.clone()))
    }).collect();
    slides.sort_by_key(|(num, _)| *num);
    if slides.is_empty() { return Err("no slide XML found in PPTX".into()); }
    let mut out = String::new();
    for (num, entry_name) in slides {
        let slide_text = extract_xml_paragraphs(&zip.read_entry(&entry_name)?, "p", "t")?;
        let _ = writeln!(out, "=== Slide {num} ===");
        if slide_text.trim().is_empty() { out.push_str("[blank or graphics-only slide]\n"); }
        else { out.push_str(&slide_text); if !out.ends_with('\n') { out.push('\n'); } }
    }
    Ok(out)
}

fn extract_xml_paragraphs(xml: &[u8], para_tag: &str, text_tag: &str) -> Result<String, String> {
    let (mut reader, mut buf, mut out, mut para, mut in_text) = (XmlReader::from_reader(xml), Vec::new(), String::new(), String::new(), false);
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) if local_name(e.name().as_ref()) == text_tag => in_text = true,
            Ok(Event::Empty(e)) if local_name(e.name().as_ref()) == "br" => para.push('\n'),
            Ok(Event::Text(e)) if in_text => para.push_str(e.as_ref()),
            Ok(Event::GeneralRef(e)) if in_text => if let Some(ch) = resolve_xml_entity(e.as_ref()) { para.push_str(ch); },
            Ok(Event::End(e)) => {
                let qname = e.name();
                let tag = local_name(qname.as_ref());
                if tag == text_tag { in_text = false; }
                else if tag == para_tag {
                    let trimmed = para.trim();
                    if !trimmed.is_empty() { out.push_str(trimmed); out.push('\n'); }
                    para.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(format!("XML parse failed: {err}")),
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

fn extract_xlsx(bytes: &[u8]) -> Result<String, String> {
    let mut out = String::new();
    for (sheet_title, rows) in collect_xlsx_sheets(bytes)? {
        let _ = writeln!(out, "=== Sheet: {sheet_title} ===");
        for row in rows { out.push_str(&row.join("\t")); out.push('\n'); }
    }
    Ok(out)
}

fn parse_shared_strings(xml: &[u8]) -> Result<Vec<String>, String> {
    let (mut reader, mut buf, mut strings, mut current, mut in_si, mut in_t) = (XmlReader::from_reader(xml), Vec::new(), Vec::new(), String::new(), false, false);
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                "si" => { in_si = true; current.clear(); }
                "t" if in_si => in_t = true,
                _ => {}
            },
            Ok(Event::Text(e)) if in_t => current.push_str(e.as_ref()),
            Ok(Event::GeneralRef(e)) if in_t => if let Some(ch) = resolve_xml_entity(e.as_ref()) { current.push_str(ch); },
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                "t" => in_t = false,
                "si" => { in_si = false; strings.push(std::mem::take(&mut current)); }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(err) => return Err(format!("sharedStrings.xml parse failed: {err}")),
            _ => {}
        }
        buf.clear();
    }
    Ok(strings)
}

fn parse_workbook_sheet_names(xml: &[u8]) -> Vec<String> {
    let (mut reader, mut buf, mut names) = (XmlReader::from_reader(xml), Vec::new(), Vec::new());
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if local_name(e.name().as_ref()) == "sheet" => {
                for attr in e.attributes().flatten() {
                    if attr.key.as_ref() == "name" && let Ok(val) = attr.normalized_value(Default::default()) {
                        names.push(val.into_owned());
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    names
}

fn parse_worksheet_rows(xml: &[u8], shared: &[String]) -> Result<Vec<Vec<String>>, String> {
    let (mut reader, mut buf, mut rows, mut current_row) = (XmlReader::from_reader(xml), Vec::new(), Vec::new(), Vec::new());
    let (mut cell_type, mut cell_val, mut in_val) = (String::new(), String::new(), false);
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                "row" => current_row.clear(),
                "c" => {
                    cell_type.clear();
                    cell_val.clear();
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == "t" && let Ok(val) = attr.normalized_value(Default::default()) {
                            cell_type = val.into_owned();
                        }
                    }
                }
                "v" | "t" => in_val = true,
                _ => {}
            },
            Ok(Event::Text(e)) if in_val => cell_val.push_str(e.as_ref()),
            Ok(Event::GeneralRef(e)) if in_val => if let Some(ch) = resolve_xml_entity(e.as_ref()) { cell_val.push_str(ch); },
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                "v" | "t" => in_val = false,
                "c" => {
                    let resolved = if cell_type == "s" {
                        cell_val.trim().parse::<usize>().ok().and_then(|idx| shared.get(idx)).cloned().unwrap_or_else(|| cell_val.clone())
                    } else if cell_type == "b" {
                        if cell_val.trim() == "1" { "TRUE".into() } else { "FALSE".into() }
                    } else {
                        cell_val.clone()
                    };
                    current_row.push(resolved);
                    cell_val.clear();
                }
                "row" => if current_row.iter().any(|c| !c.is_empty()) { rows.push(std::mem::take(&mut current_row)); } else { current_row.clear(); },
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(err) => return Err(format!("worksheet XML parse failed: {err}")),
            _ => {}
        }
        buf.clear();
    }
    Ok(rows)
}

fn resolve_xml_entity(raw: &str) -> Option<&'static str> {
    match raw { "amp" => Some("&"), "lt" => Some("<"), "gt" => Some(">"), "quot" => Some("\""), "apos" => Some("'"), _ => None }
}

// ---------------------------------------------------------------------------
// PDF Bookmark Outline Extraction via lopdf
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PdfOutlineItem {
    pub title: String,
    pub level: usize,
    pub page: usize,
}

pub fn extract_pdf_outline(path: &Path) -> Result<Vec<PdfOutlineItem>, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("无法读取 PDF：{e}"))?;
    if meta.len() > MAX_DOC_FILE_BYTES {
        return Err("PDF 文件过大".to_owned());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("读取 PDF 失败：{e}"))?;
    let doc = lopdf::Document::load_mem(&bytes).map_err(|e| format!("解析 PDF 目录失败：{e}"))?;
    let page_map: HashMap<lopdf::ObjectId, usize> = doc
        .get_pages()
        .into_iter()
        .enumerate()
        .map(|(idx, (_, obj_id))| (obj_id, idx))
        .collect();
    if page_map.is_empty() {
        return Ok(Vec::new());
    }
    let Ok(catalog) = doc.catalog() else {
        return Ok(Vec::new());
    };
    let Ok(outlines_obj) = catalog.get(b"Outlines") else {
        return Ok(Vec::new());
    };
    let Ok((_, lopdf::Object::Dictionary(outlines_dict))) = doc.dereference(outlines_obj) else {
        return Ok(Vec::new());
    };
    let Ok(first_ref) = outlines_dict.get(b"First") else {
        return Ok(Vec::new());
    };

    let mut items = Vec::new();
    let mut seen = HashSet::new();
    collect_outline_siblings(&doc, catalog, &page_map, first_ref, 0, &mut seen, &mut items);
    Ok(items)
}

fn collect_outline_siblings(
    doc: &lopdf::Document,
    catalog: &lopdf::Dictionary,
    page_map: &HashMap<lopdf::ObjectId, usize>,
    first: &lopdf::Object,
    level: usize,
    seen: &mut HashSet<lopdf::ObjectId>,
    items: &mut Vec<PdfOutlineItem>,
) {
    if level > 24 || items.len() >= 4000 {
        return;
    }
    let mut cur = Some(first.clone());
    while let Some(obj) = cur {
        if items.len() >= 4000 {
            break;
        }
        let Ok((maybe_id, deref)) = doc.dereference(&obj) else {
            break;
        };
        if let Some(oid) = maybe_id
            && !seen.insert(oid)
        {
            break;
        }
        let lopdf::Object::Dictionary(dict) = deref else {
            break;
        };
        if let Ok(title_obj) = dict.get(b"Title")
            && let Some(title) = decode_pdf_text_string(doc, title_obj)
            && !title.is_empty()
        {
            let page = resolve_outline_page(doc, catalog, page_map, dict).unwrap_or(0);
            items.push(PdfOutlineItem { title, level, page });
        }
        if let Ok(child) = dict.get(b"First") {
            collect_outline_siblings(doc, catalog, page_map, child, level + 1, seen, items);
        }
        cur = dict.get(b"Next").ok().cloned();
    }
}

fn decode_pdf_text_string(doc: &lopdf::Document, obj: &lopdf::Object) -> Option<String> {
    let (_, resolved) = doc.dereference(obj).ok()?;
    let lopdf::Object::String(bytes, _) = resolved else {
        return None;
    };
    let raw = if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if let Ok(s) = std::str::from_utf8(bytes) {
        s.to_owned()
    } else {
        bytes.iter().map(|&b| b as char).collect()
    };
    let clean = raw.trim().replace(['\r', '\n'], " ");
    (!clean.is_empty()).then_some(clean)
}

fn resolve_outline_page(
    doc: &lopdf::Document,
    catalog: &lopdf::Dictionary,
    page_map: &HashMap<lopdf::ObjectId, usize>,
    dict: &lopdf::Dictionary,
) -> Option<usize> {
    if let Ok(dest) = dict.get(b"Dest") {
        return resolve_dest_page(doc, catalog, page_map, dest, 0);
    }
    let action_obj = dict.get(b"A").ok()?;
    let (_, lopdf::Object::Dictionary(action)) = doc.dereference(action_obj).ok()? else {
        return None;
    };
    let (_, lopdf::Object::Name(kind)) = doc.dereference(action.get(b"S").ok()?).ok()? else {
        return None;
    };
    if kind.as_slice() == b"GoTo"
        && let Ok(d) = action.get(b"D")
    {
        return resolve_dest_page(doc, catalog, page_map, d, 0);
    }
    None
}

fn resolve_dest_page(
    doc: &lopdf::Document,
    catalog: &lopdf::Dictionary,
    page_map: &HashMap<lopdf::ObjectId, usize>,
    dest: &lopdf::Object,
    depth: usize,
) -> Option<usize> {
    if depth > 4 {
        return None;
    }
    let (_, obj) = doc.dereference(dest).ok()?;
    match obj {
        lopdf::Object::Array(arr) => match arr.first()? {
            lopdf::Object::Reference(id) => page_map.get(id).copied(),
            lopdf::Object::Integer(n) => {
                usize::try_from(*n).ok().filter(|&i| i < page_map.len())
            }
            _ => None,
        },
        lopdf::Object::Dictionary(d) => {
            let inner = d.get(b"D").ok()?;
            resolve_dest_page(doc, catalog, page_map, inner, depth + 1)
        }
        lopdf::Object::Name(name) | lopdf::Object::String(name, _) => {
            let target = lookup_named_dest(doc, catalog, name)?;
            resolve_dest_page(doc, catalog, page_map, &target, depth + 1)
        }
        _ => None,
    }
}

fn lookup_named_dest(
    doc: &lopdf::Document,
    catalog: &lopdf::Dictionary,
    name: &[u8],
) -> Option<lopdf::Object> {
    if let Ok(names_obj) = catalog.get(b"Names")
        && let Ok((_, lopdf::Object::Dictionary(names))) = doc.dereference(names_obj)
        && let Ok(dests_obj) = names.get(b"Dests")
    {
        let mut seen = HashSet::new();
        if let Some(found) = lookup_name_tree(doc, dests_obj, name, 0, &mut seen) {
            return Some(found);
        }
    }
    if let Ok(dests_obj) = catalog.get(b"Dests")
        && let Ok((_, lopdf::Object::Dictionary(dests))) = doc.dereference(dests_obj)
        && let Ok(val) = dests.get(name)
    {
        return Some(val.clone());
    }
    None
}

fn lookup_name_tree(
    doc: &lopdf::Document,
    node: &lopdf::Object,
    name: &[u8],
    depth: usize,
    seen: &mut HashSet<lopdf::ObjectId>,
) -> Option<lopdf::Object> {
    if depth > 32 {
        return None;
    }
    let (maybe_id, deref) = doc.dereference(node).ok()?;
    if let Some(oid) = maybe_id
        && !seen.insert(oid)
    {
        return None;
    }
    let lopdf::Object::Dictionary(dict) = deref else {
        return None;
    };
    if let Ok(names_obj) = dict.get(b"Names")
        && let Ok((_, lopdf::Object::Array(pairs))) = doc.dereference(names_obj)
    {
        for pair in pairs.chunks_exact(2) {
            if let Ok((_, lopdf::Object::String(k, _))) = doc.dereference(&pair[0])
                && k.as_slice() == name
            {
                return Some(pair[1].clone());
            }
        }
    }
    if let Ok(kids_obj) = dict.get(b"Kids")
        && let Ok((_, lopdf::Object::Array(kids))) = doc.dereference(kids_obj)
    {
        for kid in kids {
            if let Ok((_, lopdf::Object::Dictionary(kdict))) = doc.dereference(kid)
                && let Ok(lim_obj) = kdict.get(b"Limits")
                && let Ok((_, lopdf::Object::Array(lims))) = doc.dereference(lim_obj)
                && lims.len() >= 2
                && let (
                    Ok((_, lopdf::Object::String(low, _))),
                    Ok((_, lopdf::Object::String(high, _))),
                ) = (doc.dereference(&lims[0]), doc.dereference(&lims[1]))
                && (name < low.as_slice() || name > high.as_slice())
            {
                continue;
            }
            if let Some(found) = lookup_name_tree(doc, kid, name, depth + 1, seen) {
                return Some(found);
            }
        }
    }
    None
}

/// 按偏移分块读取文件并编码为 Base64，供 Desktop Hex 十六进制视图零膨胀检视超大文件。
pub fn read_file_chunk_b64(path: &Path, offset: u64, length: u32) -> Result<(u64, u64, String), String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).map_err(|e| format!("打开文件失败：{e}"))?;
    let total = f.metadata().map_err(|e| format!("读取文件信息失败：{e}"))?.len();
    let safe_off = offset.min(total);
    let len = (length as usize).clamp(256, 256 * 1024);
    f.seek(SeekFrom::Start(safe_off)).map_err(|e| format!("定位偏移失败：{e}"))?;
    let mut buf = vec![0u8; len.min((total - safe_off) as usize)];
    let n = f.read(&mut buf).map_err(|e| format!("读取字节块失败：{e}"))?;
    buf.truncate(n);
    Ok((total, safe_off, encode_base64(&buf)))
}
