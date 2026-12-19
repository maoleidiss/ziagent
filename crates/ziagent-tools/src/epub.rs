use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::Path;

use flate2::read::DeflateDecoder;
use quick_xml::Reader as XmlReader;
use quick_xml::events::Event;

const MAX_EPUB_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_EPUB_ENTRY_BYTES: usize = 16 * 1024 * 1024;
const MAX_EPUB_OUTPUT_CHARS: usize = 450_000;

/// 将 EPUB 电子书解析为带完整章节标题与阅读顺序的结构化 Markdown。
pub fn extract_epub_markdown(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("无法读取 EPUB 文件：{e}"))?;
    if meta.len() > MAX_EPUB_FILE_BYTES {
        return Err("EPUB 文件超过 64 MB 预览上限".to_owned());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("读取 EPUB 失败：{e}"))?;
    extract_epub_markdown_bytes(&bytes)
}

pub fn extract_epub_markdown_bytes(bytes: &[u8]) -> Result<String, String> {
    let zip = EpubZip::open(bytes)?;
    let container_xml = zip.read_entry("META-INF/container.xml")?;
    let opf_path = parse_container_opf_path(&container_xml)
        .ok_or_else(|| "无法在 META-INF/container.xml 中定位 OPF 根目录".to_owned())?;
    let opf_dir = match opf_path.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/"),
        None => String::new(),
    };
    let opf_xml = zip.read_entry(&opf_path)?;
    let pkg = parse_opf_package(&opf_xml, &opf_dir);

    let mut out = String::new();
    if !pkg.title.is_empty() {
        let _ = writeln!(out, "# {}", pkg.title);
    }
    if !pkg.creator.is_empty() || !pkg.language.is_empty() {
        let mut meta_parts = Vec::new();
        if !pkg.creator.is_empty() {
            meta_parts.push(format!("**作者**：{}", pkg.creator));
        }
        if !pkg.language.is_empty() {
            meta_parts.push(format!("**语言**：{}", pkg.language));
        }
        let _ = writeln!(out, "\n> {}", meta_parts.join(" · "));
    }

    let mut nav_titles: HashMap<String, String> = HashMap::new();
    if let Some(ncx_href) = pkg.ncx_href.as_deref()
        && let Ok(ncx_bytes) = zip.read_entry(ncx_href)
    {
        let ncx_dir = match ncx_href.rsplit_once('/') {
            Some((d, _)) => format!("{d}/"),
            None => String::new(),
        };
        collect_ncx_titles(&ncx_bytes, &ncx_dir, &mut nav_titles);
    }

    let chapter_paths: Vec<String> = if !pkg.spine_hrefs.is_empty() {
        pkg.spine_hrefs
    } else {
        pkg.manifest_html
    };

    for (idx, ch_path) in chapter_paths.iter().enumerate() {
        if out.len() >= MAX_EPUB_OUTPUT_CHARS {
            out.push_str("\n\n---\n\n*（EPUB 篇幅较长，已截断后续章节以保持流畅预览）*\n");
            break;
        }
        let Ok(xhtml) = zip.read_entry(ch_path) else {
            continue;
        };
        let md = html_to_markdown(&xhtml);
        if md.trim().is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str("\n\n---\n\n");
        }
        if let Some(ch_title) = nav_titles.get(ch_path)
            && !md.trim_start().starts_with('#')
        {
            let _ = writeln!(out, "## {ch_title}\n");
        } else if idx == 0 && !md.trim_start().starts_with('#') && pkg.title.is_empty() {
            let _ = writeln!(out, "## Chapter {}\n", idx + 1);
        }
        out.push_str(md.trim());
    }

    if out.trim().is_empty() {
        return Err("EPUB 未包含可提取的文本章节".to_owned());
    }
    Ok(out)
}

struct OpfPackage {
    title: String,
    creator: String,
    language: String,
    ncx_href: Option<String>,
    spine_hrefs: Vec<String>,
    manifest_html: Vec<String>,
}

fn parse_container_opf_path(xml: &[u8]) -> Option<String> {
    let mut r = XmlReader::from_reader(xml);
    let mut buf = Vec::new();
    loop {
        match r.read_event_into(&mut buf) {
            Ok(Event::Start(ref e) | Event::Empty(ref e))
                if local_name(e.name().as_ref()) == "rootfile" =>
            {
                if let Some(path) = attr_val(e, "full-path") {
                    return Some(path.trim_start_matches('/').to_owned());
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    None
}

fn resolve_rel(base_dir: &str, href: &str) -> String {
    let raw = href.split('#').next().unwrap_or(href).trim();
    let combined = if base_dir.is_empty() || raw.starts_with('/') {
        raw.trim_start_matches('/').to_owned()
    } else {
        format!("{base_dir}{raw}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in combined.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            parts.pop();
        } else {
            parts.push(seg);
        }
    }
    parts.join("/")
}

fn parse_opf_package(xml: &[u8], opf_dir: &str) -> OpfPackage {
    let mut r = XmlReader::from_reader(xml);
    let mut buf = Vec::new();
    let mut title = String::new();
    let mut creator = String::new();
    let mut language = String::new();
    let mut in_tag = String::new();
    let mut manifest: HashMap<String, (String, String)> = HashMap::new();
    let mut manifest_html = Vec::new();
    let mut spine_ids = Vec::new();
    let mut ncx_id: Option<String> = None;

    loop {
        match r.read_event_into(&mut buf) {
            Ok(ev @ (Event::Start(_) | Event::Empty(_))) => {
                let is_start = matches!(ev, Event::Start(_));
                let (Event::Start(e) | Event::Empty(e)) = ev else { unreachable!() };
                let qname = e.name();
                let lname = local_name(qname.as_ref());
                match lname {
                    "title" | "creator" | "language" if is_start => in_tag = lname.to_owned(),
                    "item" => {
                        if let (Some(id), Some(href)) = (attr_val(&e, "id"), attr_val(&e, "href")) {
                            let mt = attr_val(&e, "media-type").unwrap_or_default();
                            let full = resolve_rel(opf_dir, &href);
                            if mt.contains("html") || full.ends_with(".xhtml") || full.ends_with(".html") {
                                manifest_html.push(full.clone());
                            }
                            if mt.contains("dtbncx") || full.ends_with(".ncx") {
                                ncx_id.get_or_insert_with(|| id.clone());
                            }
                            manifest.insert(id, (full, mt));
                        }
                    }
                    "spine" => {
                        if let Some(toc) = attr_val(&e, "toc") {
                            ncx_id = Some(toc);
                        }
                    }
                    "itemref" => {
                        if let Some(idref) = attr_val(&e, "idref") {
                            spine_ids.push(idref);
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(ref e)) if !in_tag.is_empty() => match in_tag.as_str() {
                "title" => title.push_str(e.as_ref()),
                "creator" => creator.push_str(e.as_ref()),
                "language" => language.push_str(e.as_ref()),
                _ => {}
            },
            Ok(Event::End(ref e)) => {
                let qname = e.name();
                let lname = local_name(qname.as_ref());
                if lname == in_tag {
                    in_tag.clear();
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    let spine_hrefs = spine_ids
        .into_iter()
        .filter_map(|id| manifest.get(&id).map(|(p, _)| p.clone()))
        .collect();
    let ncx_href = ncx_id.and_then(|id| manifest.get(&id).map(|(p, _)| p.clone()));

    OpfPackage {
        title: title.trim().to_owned(),
        creator: creator.trim().to_owned(),
        language: language.trim().to_owned(),
        ncx_href,
        spine_hrefs,
        manifest_html,
    }
}

fn collect_ncx_titles(xml: &[u8], ncx_dir: &str, out: &mut HashMap<String, String>) {
    let mut r = XmlReader::from_reader(xml);
    let mut buf = Vec::new();
    let mut in_text = false;
    let mut cur_title = String::new();
    loop {
        match r.read_event_into(&mut buf) {
            Ok(Event::Start(ref e) | Event::Empty(ref e)) => match local_name(e.name().as_ref()) {
                "navPoint" => cur_title.clear(),
                "text" => in_text = true,
                "content" => {
                    if let Some(src) = attr_val(e, "src")
                        && !cur_title.trim().is_empty()
                    {
                        let resolved = resolve_rel(ncx_dir, &src);
                        out.entry(resolved).or_insert_with(|| cur_title.trim().to_owned());
                    }
                }
                _ => {}
            },
            Ok(Event::Text(ref e)) if in_text => cur_title.push_str(e.as_ref()),
            Ok(Event::End(ref e)) if local_name(e.name().as_ref()) == "text" => in_text = false,
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
}

fn html_to_markdown(xhtml: &[u8]) -> String {
    let mut r = XmlReader::from_reader(xhtml);
    r.config_mut().check_end_names = false;
    let mut buf = Vec::new();
    let mut out = String::new();
    let mut in_body = false;
    let mut skip_depth = 0usize;
    let mut in_pre = false;
    let mut in_code = false;
    let mut bold = false;
    let mut italic = false;
    let mut list_depth = 0usize;
    let mut ol_stack: Vec<bool> = Vec::new();
    let mut link_href: Option<String> = None;
    let mut link_text = String::new();

    loop {
        match r.read_event_into(&mut buf) {
            Ok(ev @ (Event::Start(_) | Event::Empty(_))) => {
                let is_start = matches!(ev, Event::Start(_));
                let (Event::Start(e) | Event::Empty(e)) = ev else { unreachable!() };
                let tag = local_name(e.name().as_ref()).to_ascii_lowercase();
                if tag == "body" {
                    in_body = true;
                    buf.clear();
                    continue;
                }
                if !in_body {
                    buf.clear();
                    continue;
                }
                if matches!(tag.as_str(), "script" | "style" | "head") && is_start {
                    skip_depth += 1;
                    buf.clear();
                    continue;
                }
                if skip_depth > 0 {
                    buf.clear();
                    continue;
                }
                match tag.as_str() {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        ensure_blank_line(&mut out);
                        let lvl = tag[1..].parse::<usize>().unwrap_or(2);
                        for _ in 0..lvl {
                            out.push('#');
                        }
                        out.push(' ');
                    }
                    "p" | "div" if is_start => ensure_blank_line(&mut out),
                    "blockquote" if is_start => {
                        ensure_blank_line(&mut out);
                        out.push_str("> ");
                    }
                    "br" => out.push('\n'),
                    "hr" => {
                        ensure_blank_line(&mut out);
                        out.push_str("---\n\n");
                    }
                    "ul" if is_start => {
                        list_depth += 1;
                        ol_stack.push(false);
                    }
                    "ol" if is_start => {
                        list_depth += 1;
                        ol_stack.push(true);
                    }
                    "li" if is_start => {
                        if !out.ends_with('\n') {
                            out.push('\n');
                        }
                        for _ in 0..list_depth.saturating_sub(1) {
                            out.push_str("  ");
                        }
                        out.push_str(if ol_stack.last().copied() == Some(true) { "1. " } else { "- " });
                    }
                    "pre" if is_start => {
                        ensure_blank_line(&mut out);
                        in_pre = true;
                        out.push_str("```\n");
                    }
                    "code" if is_start && !in_pre => {
                        in_code = true;
                        out.push('`');
                    }
                    "strong" | "b" if is_start => {
                        bold = true;
                        out.push_str("**");
                    }
                    "em" | "i" if is_start => {
                        italic = true;
                        out.push('*');
                    }
                    "a" if is_start => {
                        link_href = attr_val(&e, "href");
                        link_text.clear();
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(ref e)) if in_body && skip_depth == 0 => {
                let txt = if in_pre {
                    e.as_ref().to_owned()
                } else {
                    collapse_ws(e.as_ref())
                };
                if link_href.is_some() {
                    link_text.push_str(&txt);
                } else {
                    out.push_str(&txt);
                }
            }
            Ok(Event::GeneralRef(ref e)) if in_body && skip_depth == 0 => {
                let ch = match e.as_ref() {
                    "amp" => "&",
                    "lt" => "<",
                    "gt" => ">",
                    "quot" => "\"",
                    "apos" => "'",
                    "nbsp" => " ",
                    _ => "",
                };
                if link_href.is_some() {
                    link_text.push_str(ch);
                } else {
                    out.push_str(ch);
                }
            }
            Ok(Event::End(ref e)) => {
                let tag = local_name(e.name().as_ref()).to_ascii_lowercase();
                if matches!(tag.as_str(), "script" | "style" | "head") && skip_depth > 0 {
                    skip_depth -= 1;
                    buf.clear();
                    continue;
                }
                if !in_body || skip_depth > 0 {
                    buf.clear();
                    continue;
                }
                match tag.as_str() {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "blockquote" => out.push('\n'),
                    "ul" | "ol" => {
                        list_depth = list_depth.saturating_sub(1);
                        ol_stack.pop();
                        out.push('\n');
                    }
                    "pre" => {
                        if in_pre {
                            if !out.ends_with('\n') {
                                out.push('\n');
                            }
                            out.push_str("```\n");
                            in_pre = false;
                        }
                    }
                    "code" if !in_pre => {
                        if in_code {
                            out.push('`');
                            in_code = false;
                        }
                    }
                    "strong" | "b" => {
                        if bold {
                            out.push_str("**");
                            bold = false;
                        }
                    }
                    "em" | "i" => {
                        if italic {
                            out.push('*');
                            italic = false;
                        }
                    }
                    "a" => {
                        if let Some(href) = link_href.take() {
                            let label = link_text.trim();
                            if href.starts_with("http://") || href.starts_with("https://") {
                                let _ = write!(out, "[{}]({href})", if label.is_empty() { &href } else { label });
                            } else {
                                out.push_str(label);
                            }
                            link_text.clear();
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn ensure_blank_line(out: &mut String) {
    if out.is_empty() {
        return;
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    if !out.ends_with("\n\n") {
        out.push('\n');
    }
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_ws = false;
    for ch in s.chars() {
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

struct EpubZipEntry {
    method: u16,
    compressed_size: usize,
    uncompressed_size: usize,
    local_header_offset: usize,
}

struct EpubZip<'a> {
    data: &'a [u8],
    entries: BTreeMap<String, EpubZipEntry>,
}

impl<'a> EpubZip<'a> {
    fn open(data: &'a [u8]) -> Result<Self, String> {
        if data.len() < 22 {
            return Err("无效的 EPUB/ZIP 文件".into());
        }
        let search_start = data.len().saturating_sub(65_557);
        let eocd = (search_start..=(data.len() - 22))
            .rev()
            .find(|&i| &data[i..i + 4] == b"PK\x05\x06")
            .ok_or_else(|| "找不到 EPUB ZIP 目录".to_owned())?;
        let total = u16::from_le_bytes([data[eocd + 10], data[eocd + 11]]) as usize;
        let cd_size = u32::from_le_bytes([data[eocd + 12], data[eocd + 13], data[eocd + 14], data[eocd + 15]]) as usize;
        let cd_offset = u32::from_le_bytes([data[eocd + 16], data[eocd + 17], data[eocd + 18], data[eocd + 19]]) as usize;
        if cd_offset.saturating_add(cd_size) > data.len() {
            return Err("EPUB ZIP 边界异常".into());
        }
        let mut entries = BTreeMap::new();
        let mut pos = cd_offset;
        let cd_end = cd_offset + cd_size;
        for _ in 0..total {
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
            entries.insert(name, EpubZipEntry { method, compressed_size, uncompressed_size, local_header_offset });
            pos = name_end.saturating_add(extra_len).saturating_add(comment_len);
        }
        Ok(Self { data, entries })
    }

    fn read_entry(&self, name: &str) -> Result<Vec<u8>, String> {
        let entry = self.entries.get(name).ok_or_else(|| format!("缺少 EPUB 条目：{name}"))?;
        if entry.uncompressed_size > MAX_EPUB_ENTRY_BYTES {
            return Err("EPUB 章节过大".to_owned());
        }
        let off = entry.local_header_offset;
        if off + 30 > self.data.len() || &self.data[off..off + 4] != b"PK\x03\x04" {
            return Err("EPUB 条目头损坏".to_owned());
        }
        let nl = u16::from_le_bytes([self.data[off + 26], self.data[off + 27]]) as usize;
        let el = u16::from_le_bytes([self.data[off + 28], self.data[off + 29]]) as usize;
        let start = off + 30 + nl + el;
        let end = start.saturating_add(entry.compressed_size);
        if end > self.data.len() {
            return Err("EPUB 条目越界".to_owned());
        }
        let raw = &self.data[start..end];
        match entry.method {
            0 => Ok(raw.to_vec()),
            8 => {
                let mut dec = DeflateDecoder::new(raw).take((MAX_EPUB_ENTRY_BYTES + 1) as u64);
                let mut out = Vec::with_capacity(entry.uncompressed_size.min(64 * 1024));
                dec.read_to_end(&mut out).map_err(|e| format!("解压 EPUB 失败：{e}"))?;
                Ok(out)
            }
            other => Err(format!("不支持的 ZIP 压缩方式 {other}")),
        }
    }
}
