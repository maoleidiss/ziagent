use std::collections::{BTreeMap, HashMap};
use std::io::Read as _;
use std::path::Path;

use flate2::read::DeflateDecoder;
use quick_xml::Reader as XmlReader;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};

use crate::workspace::decode_text_bytes;

const MAX_TABLE_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ZIP_ENTRY_BYTES: usize = 32 * 1024 * 1024;
const MAX_COLS: usize = 1024;
const MAX_ROWS: usize = 250_000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TableMerge {
    pub top: usize,
    pub left: usize,
    pub bottom: usize,
    pub right: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TablePreviewData {
    pub format: String,
    pub sheet_names: Vec<String>,
    pub sheet_index: usize,
    pub sheet_name: String,
    pub total_rows: usize,
    pub total_cols: usize,
    pub row_offset: usize,
    pub rows: Vec<Vec<String>>,
    pub col_numeric: Vec<bool>,
    pub col_widths: Vec<u16>,
    pub merges: Vec<TableMerge>,
    pub truncated: bool,
}

pub fn extract_table_preview(
    path: &Path,
    sheet_index: Option<usize>,
    row_offset: Option<usize>,
    row_limit: Option<usize>,
) -> Result<TablePreviewData, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("无法读取表格文件：{e}"))?;
    if meta.len() > MAX_TABLE_FILE_BYTES {
        return Err(format!(
            "表格文件体积超过预览上限（最大 {} MB）",
            MAX_TABLE_FILE_BYTES / (1024 * 1024)
        ));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let bytes = std::fs::read(path).map_err(|e| format!("读取表格失败：{e}"))?;
    let limit = row_limit.unwrap_or(500).clamp(50, 2000);
    let offset = row_offset.unwrap_or(0);

    match ext.as_str() {
        "xlsx" | "xlsm" => extract_xlsx_table(&bytes, sheet_index.unwrap_or(0), offset, limit),
        "tsv" => extract_delimited_table(&bytes, '\t', "tsv", offset, limit),
        "csv" => extract_delimited_table(&bytes, ',', "csv", offset, limit),
        _ => Err("仅支持 xlsx / csv / tsv 表格预览".to_owned()),
    }
}

fn extract_delimited_table(
    bytes: &[u8],
    delimiter: char,
    format: &str,
    offset: usize,
    limit: usize,
) -> Result<TablePreviewData, String> {
    let (_enc, decoded) =
        decode_text_bytes(bytes).ok_or_else(|| "无法识别表格文本编码".to_owned())?;
    let mut all_rows = parse_rfc4180_rows(&decoded, delimiter);
    let truncated = all_rows.len() >= MAX_ROWS;
    let total_rows = all_rows.len();
    let total_cols = all_rows
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(0)
        .min(MAX_COLS);
    let (col_numeric, col_widths) = analyze_columns(&all_rows, total_cols);
    let safe_off = offset.min(total_rows);
    let end = (safe_off + limit).min(total_rows);
    let rows = if safe_off < end {
        all_rows.drain(safe_off..end).collect()
    } else {
        Vec::new()
    };
    Ok(TablePreviewData {
        format: format.to_owned(),
        sheet_names: vec![format.to_ascii_uppercase()],
        sheet_index: 0,
        sheet_name: format.to_ascii_uppercase(),
        total_rows,
        total_cols,
        row_offset: safe_off,
        rows,
        col_numeric,
        col_widths,
        merges: Vec::new(),
        truncated,
    })
}

fn parse_rfc4180_rows(input: &str, delimiter: char) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut at_field_start = true;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        if at_field_start && c == '"' {
            in_quotes = true;
            at_field_start = false;
            continue;
        }
        if c == delimiter {
            if row.len() < MAX_COLS {
                row.push(std::mem::take(&mut field));
            } else {
                field.clear();
            }
            at_field_start = true;
        } else if c == '\r' || c == '\n' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            if row.len() < MAX_COLS {
                row.push(std::mem::take(&mut field));
            } else {
                field.clear();
            }
            if rows.len() >= MAX_ROWS {
                break;
            }
            rows.push(std::mem::take(&mut row));
            at_field_start = true;
        } else {
            field.push(c);
            at_field_start = false;
        }
    }
    if (!field.is_empty() || !row.is_empty()) && rows.len() < MAX_ROWS {
        if row.len() < MAX_COLS {
            row.push(field);
        }
        rows.push(row);
    }
    rows
}

fn extract_xlsx_table(
    bytes: &[u8],
    req_sheet_idx: usize,
    offset: usize,
    limit: usize,
) -> Result<TablePreviewData, String> {
    let zip = MemZip::open(bytes)?;
    let shared = zip
        .read_entry("xl/sharedStrings.xml")
        .ok()
        .map(|x| parse_shared_strings_rich(&x))
        .unwrap_or_default();
    let styles = zip
        .read_entry("xl/styles.xml")
        .ok()
        .map(|x| parse_styles(&x))
        .unwrap_or_default();
    let wb_xml = zip.read_entry("xl/workbook.xml")?;
    let rels_xml = zip.read_entry("xl/_rels/workbook.xml.rels").unwrap_or_default();
    let (sheets_meta, date1904) = parse_workbook_sheets(&wb_xml, &rels_xml);

    if sheets_meta.is_empty() {
        return Err("XLSX 工作簿中没有可显示的工作表".to_owned());
    }
    let sheet_names: Vec<String> = sheets_meta.iter().map(|s| s.name.clone()).collect();
    let idx = req_sheet_idx.min(sheets_meta.len() - 1);
    let target = &sheets_meta[idx];
    let sheet_xml = zip.read_entry(&target.path)?;
    let parsed = parse_worksheet_grid(&sheet_xml, &shared, &styles, date1904)?;

    let total_rows = parsed.rows.len();
    let total_cols = parsed.total_cols;
    let (col_numeric, col_widths) = analyze_columns(&parsed.rows, total_cols);
    let safe_off = offset.min(total_rows);
    let end = (safe_off + limit).min(total_rows);
    let slice_rows = if safe_off < end {
        parsed.rows[safe_off..end].to_vec()
    } else {
        Vec::new()
    };

    Ok(TablePreviewData {
        format: "xlsx".to_owned(),
        sheet_names,
        sheet_index: idx,
        sheet_name: target.name.clone(),
        total_rows,
        total_cols,
        row_offset: safe_off,
        rows: slice_rows,
        col_numeric,
        col_widths,
        merges: parsed.merges,
        truncated: parsed.truncated,
    })
}

fn analyze_columns(rows: &[Vec<String>], total_cols: usize) -> (Vec<bool>, Vec<u16>) {
    let mut num_hits = vec![0usize; total_cols];
    let mut non_empty = vec![0usize; total_cols];
    let mut widths = vec![4u16; total_cols];
    for row in rows.iter().take(250) {
        for (c, val) in row.iter().enumerate().take(total_cols) {
            let t = val.trim();
            if t.is_empty() {
                continue;
            }
            non_empty[c] += 1;
            if looks_numeric(t) {
                num_hits[c] += 1;
            }
            let first_line = t.lines().next().unwrap_or("");
            let w = first_line.chars().map(|ch| if ch.is_ascii() { 1u16 } else { 2u16 }).sum::<u16>();
            if w > widths[c] {
                widths[c] = w.min(48);
            }
        }
    }
    let col_numeric = (0..total_cols)
        .map(|c| non_empty[c] > 0 && num_hits[c] * 2 >= non_empty[c])
        .collect();
    (col_numeric, widths)
}

fn looks_numeric(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() {
        return false;
    }
    let stripped = s
        .trim_start_matches(['$', '¥', '€', '£', '+', '-'])
        .trim_end_matches('%')
        .trim();
    if stripped.is_empty() {
        return false;
    }
    let mut has_digit = false;
    for ch in stripped.chars() {
        if ch.is_ascii_digit() {
            has_digit = true;
        } else if !matches!(ch, '.' | ',' | ':' | '/' | '-' | ' ') {
            return false;
        }
    }
    has_digit
}

// ── Minimal Shared ZIP Reader ───────────────────────────────────────────────

struct MemZipEntry {
    method: u16,
    compressed_size: usize,
    uncompressed_size: usize,
    local_header_offset: usize,
}

struct MemZip<'a> {
    data: &'a [u8],
    entries: BTreeMap<String, MemZipEntry>,
}

impl<'a> MemZip<'a> {
    fn open(data: &'a [u8]) -> Result<Self, String> {
        if data.len() < 22 {
            return Err("不是有效的 ZIP/XLSX 容器".into());
        }
        let search_start = data.len().saturating_sub(65_557);
        let eocd = (search_start..=(data.len() - 22))
            .rev()
            .find(|&i| &data[i..i + 4] == b"PK\x05\x06")
            .ok_or_else(|| "找不到 ZIP 中央目录".to_owned())?;
        let total_entries = u16::from_le_bytes([data[eocd + 10], data[eocd + 11]]) as usize;
        let cd_size = u32::from_le_bytes([data[eocd + 12], data[eocd + 13], data[eocd + 14], data[eocd + 15]]) as usize;
        let cd_offset = u32::from_le_bytes([data[eocd + 16], data[eocd + 17], data[eocd + 18], data[eocd + 19]]) as usize;
        if cd_offset.saturating_add(cd_size) > data.len() {
            return Err("ZIP 目录边界异常".into());
        }
        let mut entries = BTreeMap::new();
        let mut pos = cd_offset;
        let cd_end = cd_offset + cd_size;
        for _ in 0..total_entries {
            if pos + 46 > cd_end || &data[pos..pos + 4] != b"PK\x01\x02" {
                break;
            }
            let method = u16::from_le_bytes([data[pos + 10], data[pos + 11]]);
            let compressed_size = u32::from_le_bytes([data[pos + 20], data[pos + 21], data[pos + 22], data[pos + 23]]) as usize;
            let uncompressed_size = u32::from_le_bytes([data[pos + 24], data[pos + 25], data[pos + 26], data[pos + 27]]) as usize;
            let name_len = u16::from_le_bytes([data[pos + 28], data[pos + 29]]) as usize;
            let extra_len = u16::from_le_bytes([data[pos + 30], data[pos + 31]]) as usize;
            let comment_len = u16::from_le_bytes([data[pos + 32], data[pos + 33]]) as usize;
            let local_header_offset = u32::from_le_bytes([data[pos + 42], data[pos + 43], data[pos + 44], data[pos + 45]]) as usize;
            let name_start = pos + 46;
            let name_end = name_start + name_len;
            if name_end > cd_end {
                break;
            }
            let name = String::from_utf8_lossy(&data[name_start..name_end]).into_owned();
            entries.insert(name, MemZipEntry { method, compressed_size, uncompressed_size, local_header_offset });
            pos = name_end.saturating_add(extra_len).saturating_add(comment_len);
        }
        Ok(Self { data, entries })
    }

    fn read_entry(&self, name: &str) -> Result<Vec<u8>, String> {
        let entry = self.entries.get(name).ok_or_else(|| format!("缺少压缩条目：{name}"))?;
        if entry.uncompressed_size > MAX_ZIP_ENTRY_BYTES {
            return Err(format!("条目 {name} 超过解压体积上限"));
        }
        let off = entry.local_header_offset;
        if off + 30 > self.data.len() || &self.data[off..off + 4] != b"PK\x03\x04" {
            return Err(format!("条目 {name} 头部损坏"));
        }
        let name_len = u16::from_le_bytes([self.data[off + 26], self.data[off + 27]]) as usize;
        let extra_len = u16::from_le_bytes([self.data[off + 28], self.data[off + 29]]) as usize;
        let start = off + 30 + name_len + extra_len;
        let end = start.saturating_add(entry.compressed_size);
        if end > self.data.len() {
            return Err(format!("条目 {name} 数据越界"));
        }
        let raw = &self.data[start..end];
        match entry.method {
            0 => Ok(raw.to_vec()),
            8 => {
                let mut dec = DeflateDecoder::new(raw).take((MAX_ZIP_ENTRY_BYTES + 1) as u64);
                let mut out = Vec::with_capacity(entry.uncompressed_size.min(64 * 1024));
                dec.read_to_end(&mut out).map_err(|e| format!("解压 {name} 失败：{e}"))?;
                Ok(out)
            }
            other => Err(format!("不支持的 ZIP 压缩方式 {other}")),
        }
    }
}

fn local_name(name: &str) -> &str {
    match name.rsplit_once(':') {
        Some((_, local)) => local,
        None => name,
    }
}

fn attr_val(e: &quick_xml::events::BytesStart<'_>, target: &str) -> Option<String> {
    for attr in e.attributes().flatten() {
        if local_name(attr.key.as_ref()) == target
            && let Ok(val) = attr.normalized_value(Default::default())
        {
            return Some(val.into_owned());
        }
    }
    None
}

fn decode_entity(raw: &str) -> Option<&'static str> {
    match raw {
        "amp" => Some("&"),
        "lt" => Some("<"),
        "gt" => Some(">"),
        "quot" => Some("\""),
        "apos" => Some("'"),
        _ => None,
    }
}

// ── XLSX Metadata / Styles / Grid ───────────────────────────────────────────

struct SheetMeta {
    name: String,
    path: String,
}

fn parse_workbook_sheets(wb_xml: &[u8], rels_xml: &[u8]) -> (Vec<SheetMeta>, bool) {
    let mut rels: HashMap<String, (String, String)> = HashMap::new();
    if !rels_xml.is_empty() {
        let mut r = XmlReader::from_reader(rels_xml);
        let mut buf = Vec::new();
        loop {
            match r.read_event_into(&mut buf) {
                Ok(Event::Start(ref e) | Event::Empty(ref e))
                    if local_name(e.name().as_ref()) == "Relationship" =>
                {
                    if let (Some(id), Some(target)) = (attr_val(e, "Id"), attr_val(e, "Target")) {
                        let ty = attr_val(e, "Type").unwrap_or_default();
                        let clean = target.trim_start_matches('/');
                        let full = if clean.starts_with("xl/") {
                            clean.to_owned()
                        } else {
                            format!("xl/{clean}")
                        };
                        rels.insert(id, (ty, full));
                    }
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
            buf.clear();
        }
    }

    let mut out = Vec::new();
    let mut date1904 = false;
    let mut r = XmlReader::from_reader(wb_xml);
    let mut buf = Vec::new();
    let mut fallback_idx = 0usize;
    loop {
        match r.read_event_into(&mut buf) {
            Ok(Event::Start(ref e) | Event::Empty(ref e)) => match local_name(e.name().as_ref()) {
                "workbookPr" => {
                    if let Some(v) = attr_val(e, "date1904") {
                        date1904 = v == "1" || v.eq_ignore_ascii_case("true");
                    }
                }
                "sheet" => {
                    let state = attr_val(e, "state").unwrap_or_default();
                    if matches!(state.as_str(), "hidden" | "veryHidden") {
                        buf.clear();
                        continue;
                    }
                    fallback_idx += 1;
                    let name = attr_val(e, "name")
                        .unwrap_or_else(|| format!("Sheet{fallback_idx}"));
                    let rid = attr_val(e, "id").unwrap_or_default();
                    let path = rels
                        .get(&rid)
                        .filter(|(ty, _)| ty.ends_with("/worksheet") || ty.is_empty())
                        .map(|(_, p)| p.clone())
                        .unwrap_or_else(|| format!("xl/worksheets/sheet{fallback_idx}.xml"));
                    out.push(SheetMeta { name, path });
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    (out, date1904)
}

fn parse_shared_strings_rich(xml: &[u8]) -> Vec<String> {
    let mut r = XmlReader::from_reader(xml);
    let (mut buf, mut out, mut cur) = (Vec::new(), Vec::new(), String::new());
    let (mut in_si, mut in_t) = (false, false);
    let mut in_rph = false;
    loop {
        match r.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match local_name(e.name().as_ref()) {
                "si" => {
                    in_si = true;
                    cur.clear();
                }
                "rPh" => in_rph = true,
                "t" if in_si && !in_rph => in_t = true,
                _ => {}
            },
            Ok(Event::Text(ref e)) if in_t => cur.push_str(e.as_ref()),
            Ok(Event::GeneralRef(ref e)) if in_t => {
                if let Some(ch) = decode_entity(e.as_ref()) {
                    cur.push_str(ch);
                }
            }
            Ok(Event::End(ref e)) => match local_name(e.name().as_ref()) {
                "t" => in_t = false,
                "rPh" => in_rph = false,
                "si" => {
                    in_si = false;
                    out.push(std::mem::take(&mut cur));
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

#[derive(Default)]
struct XlsxStyles {
    custom_formats: HashMap<u32, String>,
    xf_num_fmt_ids: Vec<u32>,
}

impl XlsxStyles {
    fn format_code(&self, xf_idx: usize) -> Option<String> {
        let fmt_id = *self.xf_num_fmt_ids.get(xf_idx)?;
        if let Some(code) = self.custom_formats.get(&fmt_id) {
            return Some(code.clone());
        }
        builtin_format_code(fmt_id).map(str::to_owned)
    }
}

fn builtin_format_code(id: u32) -> Option<&'static str> {
    match id {
        0 => None,
        1 => Some("0"),
        2 => Some("0.00"),
        3 => Some("#,##0"),
        4 => Some("#,##0.00"),
        9 => Some("0%"),
        10 => Some("0.00%"),
        11 => Some("0.00E+00"),
        14 => Some("yyyy-mm-dd"),
        15 => Some("d-mmm-yy"),
        16 => Some("d-mmm"),
        17 => Some("mmm-yy"),
        18 => Some("h:mm AM/PM"),
        19 => Some("h:mm:ss AM/PM"),
        20 => Some("h:mm"),
        21 => Some("h:mm:ss"),
        22 => Some("yyyy-mm-dd h:mm"),
        45 => Some("mm:ss"),
        46 => Some("[h]:mm:ss"),
        47 => Some("mmss.0"),
        _ => None,
    }
}

fn parse_styles(xml: &[u8]) -> XlsxStyles {
    let mut styles = XlsxStyles::default();
    let mut r = XmlReader::from_reader(xml);
    let mut buf = Vec::new();
    let mut in_cell_xfs = false;
    loop {
        match r.read_event_into(&mut buf) {
            Ok(Event::Start(ref e) | Event::Empty(ref e)) => match local_name(e.name().as_ref()) {
                "numFmt" => {
                    if let (Some(id_s), Some(code)) = (attr_val(e, "numFmtId"), attr_val(e, "formatCode"))
                        && let Ok(id) = id_s.parse::<u32>()
                    {
                        styles.custom_formats.insert(id, code);
                    }
                }
                "cellXfs" => in_cell_xfs = true,
                "xf" if in_cell_xfs => {
                    let fid = attr_val(e, "numFmtId")
                        .and_then(|s| s.parse::<u32>().ok())
                        .unwrap_or(0);
                    styles.xf_num_fmt_ids.push(fid);
                }
                _ => {}
            },
            Ok(Event::End(ref e)) if local_name(e.name().as_ref()) == "cellXfs" => {
                in_cell_xfs = false;
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    styles
}

struct ParsedSheetGrid {
    rows: Vec<Vec<String>>,
    total_cols: usize,
    merges: Vec<TableMerge>,
    truncated: bool,
}

fn parse_cell_ref(ref_str: &str) -> Option<(usize, usize)> {
    let mut col = 0usize;
    let mut row_start = None;
    for (idx, b) in ref_str.bytes().enumerate() {
        if b.is_ascii_alphabetic() {
            col = col * 26 + ((b.to_ascii_uppercase() - b'A') as usize + 1);
        } else if b.is_ascii_digit() {
            row_start = Some(idx);
            break;
        }
    }
    let r_idx = row_start?;
    let row = ref_str[r_idx..].parse::<usize>().ok()?.checked_sub(1)?;
    let col = col.checked_sub(1)?;
    Some((row, col))
}

fn parse_merge_ref(ref_str: &str) -> Option<TableMerge> {
    let (a, b) = ref_str.split_once(':')?;
    let (r1, c1) = parse_cell_ref(a.trim())?;
    let (r2, c2) = parse_cell_ref(b.trim())?;
    Some(TableMerge {
        top: r1.min(r2),
        left: c1.min(c2),
        bottom: r1.max(r2),
        right: c1.max(c2),
    })
}

fn parse_worksheet_grid(
    xml: &[u8],
    shared: &[String],
    styles: &XlsxStyles,
    date1904: bool,
) -> Result<ParsedSheetGrid, String> {
    let mut r = XmlReader::from_reader(xml);
    let mut buf = Vec::new();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut merges: Vec<TableMerge> = Vec::new();
    let mut total_cols = 0usize;
    let mut truncated = false;

    let mut cur_row_idx = 0usize;
    let mut next_col_fallback = 0usize;
    let mut cur_col_idx = 0usize;
    let mut cell_type = String::new();
    let mut cell_style: Option<usize> = None;
    let mut cell_val = String::new();
    let mut in_v = false;
    let mut in_is_t = false;
    let mut in_is = false;

    loop {
        match r.read_event_into(&mut buf) {
            Ok(ev @ (Event::Start(_) | Event::Empty(_))) => {
                let is_start = matches!(ev, Event::Start(_));
                let (Event::Start(e) | Event::Empty(e)) = ev else { unreachable!() };
                match local_name(e.name().as_ref()) {
                    "row" => {
                        cur_row_idx = attr_val(&e, "r")
                            .and_then(|s| s.parse::<usize>().ok())
                            .and_then(|n| n.checked_sub(1))
                            .unwrap_or(rows.len());
                        next_col_fallback = 0;
                    }
                    "c" => {
                        cell_type = attr_val(&e, "t").unwrap_or_default();
                        cell_style = attr_val(&e, "s").and_then(|s| s.parse::<usize>().ok());
                        if let Some(cref) = attr_val(&e, "r")
                            && let Some((rr, cc)) = parse_cell_ref(&cref)
                        {
                            cur_row_idx = rr;
                            cur_col_idx = cc;
                            next_col_fallback = cc + 1;
                        } else {
                            cur_col_idx = next_col_fallback;
                            next_col_fallback += 1;
                        }
                        cell_val.clear();
                    }
                    "v" | "t" if is_start && !in_is => in_v = true,
                    "is" if is_start => in_is = true,
                    "t" if is_start && in_is => in_is_t = true,
                    "mergeCell" => {
                        if let Some(mref) = attr_val(&e, "ref")
                            && let Some(m) = parse_merge_ref(&mref)
                        {
                            total_cols = total_cols.max((m.right + 1).min(MAX_COLS));
                            merges.push(m);
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(ref e)) if in_v || in_is_t => cell_val.push_str(e.as_ref()),
            Ok(Event::GeneralRef(ref e)) if in_v || in_is_t => {
                if let Some(ch) = decode_entity(e.as_ref()) {
                    cell_val.push_str(ch);
                }
            }
            Ok(Event::End(ref e)) => match local_name(e.name().as_ref()) {
                "v" => in_v = false,
                "t" if in_is => in_is_t = false,
                "t" => in_v = false,
                "is" => in_is = false,
                "c" => {
                    if cur_row_idx >= MAX_ROWS || cur_col_idx >= MAX_COLS {
                        truncated = true;
                        cell_val.clear();
                        buf.clear();
                        continue;
                    }
                    let rendered = format_xlsx_cell(
                        &cell_type,
                        cell_style.and_then(|s| styles.format_code(s)).as_deref(),
                        &cell_val,
                        shared,
                        date1904,
                    );
                    if !rendered.is_empty() {
                        if cur_row_idx >= rows.len() {
                            rows.resize_with(cur_row_idx + 1, Vec::new);
                        }
                        let row_vec = &mut rows[cur_row_idx];
                        if cur_col_idx >= row_vec.len() {
                            row_vec.resize(cur_col_idx + 1, String::new());
                        }
                        row_vec[cur_col_idx] = rendered;
                        total_cols = total_cols.max(cur_col_idx + 1);
                    }
                    cell_val.clear();
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(err) => return Err(format!("解析工作表 XML 失败：{err}")),
            _ => {}
        }
        buf.clear();
    }
    merges.sort_by_key(|m| (m.top, m.left));
    Ok(ParsedSheetGrid {
        rows,
        total_cols,
        merges,
        truncated,
    })
}

fn format_xlsx_cell(
    cell_type: &str,
    fmt_code: Option<&str>,
    raw: &str,
    shared: &[String],
    date1904: bool,
) -> String {
    match cell_type {
        "s" => raw
            .trim()
            .parse::<usize>()
            .ok()
            .and_then(|i| shared.get(i))
            .cloned()
            .unwrap_or_else(|| raw.to_owned()),
        "b" => {
            if raw.trim() == "1" {
                "TRUE".to_owned()
            } else {
                "FALSE".to_owned()
            }
        }
        "str" | "inlineStr" | "e" => raw.to_owned(),
        _ => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return String::new();
            }
            if let Some(code) = fmt_code
                && let Ok(num) = trimmed.parse::<f64>()
            {
                if is_date_format(code) {
                    return format_excel_serial_date(num, code, date1904);
                }
                if code.contains('%') {
                    return format_percent(num, code);
                }
                return format_number_clean(num, code);
            }
            if let Ok(num) = trimmed.parse::<f64>() {
                return format_clean_float(num, trimmed);
            }
            raw.to_owned()
        }
    }
}

fn is_date_format(code: &str) -> bool {
    let mut in_quotes = false;
    let mut in_bracket = false;
    for ch in code.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if !in_quotes && ch == '[' {
            in_bracket = true;
        } else if !in_quotes && ch == ']' {
            in_bracket = false;
        } else if !in_quotes && !in_bracket && matches!(ch, 'y' | 'Y' | 'd' | 'D' | 'h' | 'H' | 's' | 'S') {
            return true;
        }
    }
    false
}

fn format_excel_serial_date(serial: f64, code: &str, date1904: bool) -> String {
    if !serial.is_finite() || serial < 0.0 || serial > 2_958_465.0 {
        return format!("{serial}");
    }
    let has_date = code.chars().any(|c| matches!(c, 'y' | 'Y' | 'd' | 'D'));
    let has_time = code.chars().any(|c| matches!(c, 'h' | 'H' | 's' | 'S'));
    let days_floor = serial.floor() as i64;
    let frac = (serial - serial.floor()).max(0.0);
    let total_secs = (frac * 86_400.0).round() as u32;
    let hh = (total_secs / 3600) % 24;
    let mm = (total_secs % 3600) / 60;
    let ss = total_secs % 60;

    if !has_date && has_time {
        return if code.to_ascii_lowercase().contains('s') {
            format!("{hh:02}:{mm:02}:{ss:02}")
        } else {
            format!("{hh:02}:{mm:02}")
        };
    }

    // Excel 1900 epoch has a phantom 1900-02-29 at serial 60.
    let adj_days = if date1904 {
        days_floor + 24_107 // days from 1904-01-01 to 1970-01-01 = 24107
    } else if days_floor >= 60 {
        days_floor - 25_569 // days from 1899-12-30 to 1970-01-01 = 25569
    } else {
        days_floor - 25_568
    };
    let (y, m, d) = civil_from_days(adj_days);
    if has_time && total_secs > 0 {
        format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}")
    } else {
        format!("{y:04}-{m:02}-{d:02}")
    }
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (y + if m <= 2 { 1 } else { 0 }, m, d)
}

fn format_percent(val: f64, code: &str) -> String {
    let pct = val * 100.0;
    let decimals = code
        .split('.')
        .nth(1)
        .map(|part| part.chars().take_while(|c| *c == '0' || *c == '#').count())
        .unwrap_or(0)
        .min(4);
    format!("{pct:.decimals$}%")
}

fn format_number_clean(val: f64, code: &str) -> String {
    if code.contains('.') {
        let dec = code
            .split('.')
            .nth(1)
            .map(|p| p.chars().take_while(|c| *c == '0').count())
            .unwrap_or(2)
            .min(6);
        return format!("{val:.dec$}");
    }
    format_clean_float(val, "")
}

fn format_clean_float(val: f64, raw: &str) -> String {
    if val.fract() == 0.0 && val.abs() < 1e15 {
        return format!("{}", val as i64);
    }
    if !raw.is_empty() && raw.len() <= 14 {
        return raw.to_owned();
    }
    let s = format!("{val:.10}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_owned()
}
