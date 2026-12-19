use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::PathBuf;

use regex::{Regex, RegexBuilder};

use super::structure::{SymbolSpan, enclosing_symbol, render_block_snippet};
use super::{ExpandMode, SearchArgs};

pub(crate) const MAX_RENDER_BYTES: usize = 48 * 1024;

#[derive(Clone, Debug)]
pub(crate) struct RankedChunk {
    pub path: PathBuf,
    pub start_line: usize,
    pub end_line: usize,
    pub symbol_label: Option<String>,
    pub score: f64,
    pub queries_matched: usize,
    pub total_queries: usize,
    pub hit_lines: Vec<usize>,
    pub snippet: String,
}

#[derive(Clone, Debug)]
pub(crate) struct SymbolHit {
    pub path: PathBuf,
    pub span: SymbolSpan,
    pub score: f64,
}

#[derive(Clone, Debug)]
pub(crate) struct FileOutline {
    pub path: PathBuf,
    pub line_count: usize,
    pub symbols: Vec<SymbolSpan>,
}

/// 将代码标识符与自然语言统一拆词（支持 camelCase、PascalCase、snake_case 与中文双字切片）。
pub(crate) fn tokenize_terms(text: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut seen = BTreeSet::new();
    let mut push = |t: String| {
        if t.chars().count() >= 2 && seen.insert(t.clone()) {
            terms.push(t);
        }
    };

    let mut ascii_buf = String::new();
    let mut cjk_buf = String::new();
    let flush_cjk = |buf: &mut String, push: &mut dyn FnMut(String)| {
        if buf.is_empty() {
            return;
        }
        let chars: Vec<char> = buf.chars().collect();
        if chars.len() >= 2 {
            push(buf.clone());
            if chars.len() > 2 {
                for w in chars.windows(2) {
                    let bg: String = w.iter().collect();
                    push(bg);
                }
            }
        }
        buf.clear();
    };
    let flush_ascii = |buf: &mut String, push: &mut dyn FnMut(String)| {
        if buf.is_empty() {
            return;
        }
        let full = buf.to_ascii_lowercase();
        push(full.clone());
        // Split camelCase / PascalCase / acronyms.
        let chars: Vec<char> = buf.chars().collect();
        let mut start = 0usize;
        for i in 1..chars.len() {
            let prev = chars[i - 1];
            let curr = chars[i];
            let next = chars.get(i + 1).copied();
            let boundary = (prev.is_ascii_lowercase() && curr.is_ascii_uppercase())
                || (prev.is_ascii_digit() && curr.is_ascii_alphabetic())
                || (prev.is_ascii_alphabetic() && curr.is_ascii_digit())
                || (prev.is_ascii_uppercase()
                    && curr.is_ascii_uppercase()
                    && next.is_some_and(|n| n.is_ascii_lowercase()));
            if boundary {
                let part: String = chars[start..i].iter().collect();
                push(part.to_ascii_lowercase());
                start = i;
            }
        }
        if start > 0 && start < chars.len() {
            let tail: String = chars[start..].iter().collect();
            push(tail.to_ascii_lowercase());
        }
        buf.clear();
    };

    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            flush_cjk(&mut cjk_buf, &mut push);
            ascii_buf.push(ch);
        } else if !ch.is_ascii() && ch.is_alphanumeric() {
            flush_ascii(&mut ascii_buf, &mut push);
            cjk_buf.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut push);
            flush_cjk(&mut cjk_buf, &mut push);
        }
    }
    flush_ascii(&mut ascii_buf, &mut push);
    flush_cjk(&mut cjk_buf, &mut push);
    terms
}

#[derive(Clone)]
pub(crate) struct QuerySpec {
    pub raw: String,
    pub regex: Option<Regex>,
    pub terms: Vec<String>,
}

pub(crate) fn build_query_specs(args: &SearchArgs) -> Result<Vec<QuerySpec>, String> {
    let mut raw_list = Vec::new();
    if !args.pattern.trim().is_empty() {
        raw_list.push(args.pattern.trim().to_owned());
    }
    if let Some(qs) = &args.queries {
        for q in qs {
            let clean = q.trim();
            if !clean.is_empty() && !raw_list.iter().any(|x| x == clean) {
                raw_list.push(clean.to_owned());
                if raw_list.len() >= 16 {
                    break;
                }
            }
        }
    }
    let mut specs = Vec::with_capacity(raw_list.len());
    for raw in raw_list {
        let ci = args.case_insensitive
            || matches!(
                super::effective_mode(args),
                super::SearchMode::Ranked | super::SearchMode::Symbol
            );
        let regex = if raw.contains('\n') {
            None
        } else {
            match RegexBuilder::new(&raw).case_insensitive(ci).build() {
                Ok(re) => Some(re),
                Err(e) => {
                    if args.mode.is_none() && args.queries.is_none() {
                        return Err(format!("bad pattern: {e}"));
                    }
                    None
                }
            }
        };
        let terms = tokenize_terms(&raw);
        specs.push(QuerySpec { raw, regex, terms });
    }
    Ok(specs)
}

#[derive(Clone)]
pub(crate) struct FileCandidate {
    pub shown_path: PathBuf,
    pub text: String,
    pub symbols: Vec<SymbolSpan>,
    pub is_test_like: bool,
}

#[derive(Clone)]
struct ChunkUnit {
    file_idx: usize,
    start_line: usize,
    end_line: usize,
    header_line: Option<usize>,
    symbol_name: Option<String>,
    symbol_label: Option<String>,
    hit_lines: Vec<usize>,
    tf: HashMap<String, usize>,
    token_len: usize,
    exact_hits_per_q: Vec<usize>,
    sym_name_hits_per_q: Vec<bool>,
    path_hits_per_q: Vec<usize>,
}

pub(crate) fn rank_candidates(
    candidates: &[FileCandidate],
    queries: &[QuerySpec],
    expand: Option<ExpandMode>,
    max_results: usize,
) -> Vec<RankedChunk> {
    if candidates.is_empty() || queries.is_empty() {
        return Vec::new();
    }

    let wants_tests = queries.iter().any(|q| {
        let lower = q.raw.to_ascii_lowercase();
        lower.contains("test") || lower.contains("mock") || lower.contains("fixture")
    });

    let mut chunks: Vec<ChunkUnit> = Vec::new();
    let mut df: HashMap<String, usize> = HashMap::new();
    let mut total_tokens: usize = 0;

    for (file_idx, file) in candidates.iter().enumerate() {
        let lines: Vec<&str> = file.text.lines().collect();
        if lines.is_empty() {
            continue;
        }
        let path_str = file.shown_path.to_string_lossy();
        let path_terms: BTreeSet<String> = tokenize_terms(&path_str).into_iter().collect();

        // Find hit lines across all queries and build covering blocks.
        let mut block_hits: BTreeMap<(usize, usize), (Option<usize>, Option<String>, Option<String>, Vec<usize>)> =
            BTreeMap::new();
        for (ln_idx, &line) in lines.iter().enumerate() {
            let ln = ln_idx + 1;
            let lower_line = line.to_ascii_lowercase();
            let mut line_matched = false;
            for q in queries {
                if q.regex.as_ref().is_some_and(|re| re.is_match(line)) {
                    line_matched = true;
                    break;
                }
                if !q.terms.is_empty()
                    && q.terms.iter().filter(|t| lower_line.contains(t.as_str())).count()
                        >= ((q.terms.len() + 1) / 2).max(1)
                {
                    line_matched = true;
                    break;
                }
            }
            if !line_matched {
                continue;
            }
            let (s, e, h, sname, slabel) = if let Some(sym) = enclosing_symbol(&file.symbols, ln) {
                (
                    sym.start_line,
                    sym.end_line,
                    Some(sym.header_line),
                    Some(sym.name.clone()),
                    Some(format!("{} {}", sym.kind.label(), sym.name)),
                )
            } else {
                let s = ln.saturating_sub(5).max(1);
                let e = (ln + 12).min(lines.len());
                (s, e, None, None, None)
            };
            let entry = block_hits
                .entry((s, e))
                .or_insert_with(|| (h, sname, slabel, Vec::new()));
            if entry.3.last().copied() != Some(ln) {
                entry.3.push(ln);
            }
        }
        // Also consider symbol headers whose name OR multi-line body matches query terms.
        for sym in &file.symbols {
            let sym_tokens = tokenize_terms(&sym.name);
            let name_hit = queries.iter().any(|q| {
                q.terms
                    .iter()
                    .any(|qt| sym_tokens.iter().any(|st| st == qt || st.contains(qt.as_str())))
            });
            let span_key = (sym.start_line, sym.end_line);
            if name_hit {
                block_hits.entry(span_key).or_insert_with(|| {
                    (
                        Some(sym.header_line),
                        Some(sym.name.clone()),
                        Some(format!("{} {}", sym.kind.label(), sym.name)),
                        vec![sym.header_line],
                    )
                });
                continue;
            }
            if !block_hits.contains_key(&span_key) && !sym.kind.is_container() {
                let lo = sym.start_line.saturating_sub(1).min(lines.len());
                let hi = sym.end_line.min(lines.len());
                let body_lower = lines[lo..hi].join("\n").to_ascii_lowercase();
                let body_hit = queries.iter().any(|q| {
                    q.terms.len() >= 2
                        && q.terms
                            .iter()
                            .filter(|t| body_lower.contains(t.as_str()))
                            .count()
                            >= ((q.terms.len() + 1) / 2)
                });
                if body_hit {
                    block_hits.insert(
                        span_key,
                        (
                            Some(sym.header_line),
                            Some(sym.name.clone()),
                            Some(format!("{} {}", sym.kind.label(), sym.name)),
                            vec![sym.header_line],
                        ),
                    );
                }
            }
        }
        if block_hits.is_empty() {
            // Fall back to sliding 48-line windows for files with multi-line spread matches.
            let mut s = 1usize;
            while s <= lines.len() {
                let e = (s + 47).min(lines.len());
                block_hits.insert((s, e), (None, None, None, Vec::new()));
                if e == lines.len() {
                    break;
                }
                s += 36;
            }
        }

        for ((start, end), (header_line, sym_name, sym_label, hit_lines)) in block_hits {
            let slice_start = start.saturating_sub(1).min(lines.len());
            let slice_end = end.min(lines.len());
            let mut tf: HashMap<String, usize> = HashMap::new();
            let mut token_len = 0usize;
            let mut exact_hits_per_q = vec![0usize; queries.len()];
            let mut sym_name_hits_per_q = vec![false; queries.len()];
            let mut path_hits_per_q = vec![0usize; queries.len()];

            for &line in &lines[slice_start..slice_end] {
                let line_lower = line.to_ascii_lowercase();
                for tok in tokenize_terms(line) {
                    *tf.entry(tok).or_default() += 1;
                    token_len += 1;
                }
                for (qi, q) in queries.iter().enumerate() {
                    if !q.raw.is_empty() && line.contains(&q.raw) {
                        exact_hits_per_q[qi] += 2;
                    } else if (!q.raw.is_empty() && line_lower.contains(&q.raw.to_ascii_lowercase()))
                        || q.regex.as_ref().is_some_and(|re| re.is_match(line))
                    {
                        exact_hits_per_q[qi] += 1;
                    }
                }
            }
            for (qi, q) in queries.iter().enumerate() {
                if let Some(name) = &sym_name {
                    let lower_name = name.to_ascii_lowercase();
                    sym_name_hits_per_q[qi] = q.terms.iter().any(|t| lower_name.contains(t.as_str()))
                        || lower_name.contains(&q.raw.to_ascii_lowercase());
                }
                path_hits_per_q[qi] = q
                    .terms
                    .iter()
                    .filter(|t| path_terms.contains(t.as_str()))
                    .count();
            }

            for term in tf.keys() {
                *df.entry(term.clone()).or_default() += 1;
            }
            total_tokens += token_len.max(1);
            chunks.push(ChunkUnit {
                file_idx,
                start_line: start,
                end_line: end,
                header_line,
                symbol_name: sym_name,
                symbol_label: sym_label,
                hit_lines,
                tf,
                token_len: token_len.max(1),
                exact_hits_per_q,
                sym_name_hits_per_q,
                path_hits_per_q,
            });
        }
    }

    if chunks.is_empty() {
        return Vec::new();
    }

    let n_docs = chunks.len() as f64;
    let avg_dl = (total_tokens as f64 / n_docs).max(8.0);
    let k1 = 1.2f64;
    let b = 0.65f64;

    // Score each chunk per query and compute RRF across rewritten queries.
    let mut per_query_scores: Vec<Vec<(usize, f64)>> = vec![Vec::new(); queries.len()];
    let mut chunk_query_hits = vec![0usize; chunks.len()];
    let mut chunk_best_score = vec![0.0f64; chunks.len()];

    for (ci, chunk) in chunks.iter().enumerate() {
        let is_test = candidates[chunk.file_idx].is_test_like;
        for (qi, q) in queries.iter().enumerate() {
            let mut bm25 = 0.0f64;
            let mut matched_terms = 0usize;
            for term in &q.terms {
                let tf_val = chunk.tf.get(term).copied().unwrap_or(0) as f64;
                if tf_val <= 0.0 {
                    continue;
                }
                matched_terms += 1;
                let doc_freq = df.get(term).copied().unwrap_or(1) as f64;
                let idf = ((n_docs - doc_freq + 0.5) / (doc_freq + 0.5) + 1.0).ln().max(0.2);
                let denom = tf_val + k1 * (1.0 - b + b * (chunk.token_len as f64 / avg_dl));
                bm25 += idf * (tf_val * (k1 + 1.0) / denom);
            }
            let exact_boost = (chunk.exact_hits_per_q[qi].min(5) as f64) * 2.2;
            let sym_boost = if chunk.sym_name_hits_per_q[qi] { 3.5 } else { 0.0 };
            let path_boost = (chunk.path_hits_per_q[qi].min(3) as f64) * 1.4;
            let coverage_boost = if !q.terms.is_empty() {
                (matched_terms as f64 / q.terms.len() as f64) * 1.8
            } else {
                0.0
            };
            let raw_score = bm25 + exact_boost + sym_boost + path_boost + coverage_boost;
            if raw_score > 0.0 && (matched_terms > 0 || chunk.exact_hits_per_q[qi] > 0) {
                let weighted = if is_test && !wants_tests {
                    raw_score * 0.72
                } else if !is_test {
                    raw_score * 1.1
                } else {
                    raw_score
                };
                chunk_query_hits[ci] += 1;
                if weighted > chunk_best_score[ci] {
                    chunk_best_score[ci] = weighted;
                }
                per_query_scores[qi].push((ci, weighted));
            }
        }
    }

    let mut rrf_scores = vec![0.0f64; chunks.len()];
    for q_list in &mut per_query_scores {
        q_list.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        for (rank, &(ci, _)) in q_list.iter().enumerate() {
            rrf_scores[ci] += 1.0 / (40.0 + (rank as f64) + 1.0);
        }
    }

    let mut combined: Vec<(usize, f64)> = (0..chunks.len())
        .filter(|&ci| chunk_query_hits[ci] > 0)
        .map(|ci| {
            let consensus = if queries.len() > 1 {
                (chunk_query_hits[ci] as f64 / queries.len() as f64) * 4.0
            } else {
                0.0
            };
            let final_score = chunk_best_score[ci] + rrf_scores[ci] * 60.0 + consensus;
            (ci, final_score)
        })
        .collect();

    combined.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                candidates[chunks[a.0].file_idx]
                    .shown_path
                    .cmp(&candidates[chunks[b.0].file_idx].shown_path)
            })
            .then_with(|| chunks[a.0].start_line.cmp(&chunks[b.0].start_line))
    });

    // Deduplicate overlapping chunks in the same file while preserving top-scoring outer/inner spans.
    let mut out = Vec::new();
    let mut kept_ranges: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
    let full_function = matches!(expand, Some(ExpandMode::Function));
    for (ci, score) in combined {
        let chunk = &chunks[ci];
        let ranges = kept_ranges.entry(chunk.file_idx).or_default();
        if ranges.iter().any(|&(ks, ke)| chunk.start_line >= ks && chunk.end_line <= ke) {
            continue;
        }
        ranges.push((chunk.start_line, chunk.end_line));
        let file = &candidates[chunk.file_idx];
        let lines: Vec<&str> = file.text.lines().collect();
        let line_budget = if full_function || out.len() < 8 { 90 } else { 18 };
        let snippet = render_block_snippet(
            &lines,
            chunk.start_line,
            chunk.end_line,
            chunk.header_line,
            &chunk.hit_lines,
            line_budget,
        );
        out.push(RankedChunk {
            path: file.shown_path.clone(),
            start_line: chunk.start_line,
            end_line: chunk.end_line,
            symbol_label: chunk.symbol_label.clone(),
            score: (score * 100.0).round() / 100.0,
            queries_matched: chunk_query_hits[ci],
            total_queries: queries.len(),
            hit_lines: chunk.hit_lines.clone(),
            snippet,
        });
        if out.len() >= max_results {
            break;
        }
    }
    let _ = &chunks.iter().map(|c| &c.symbol_name);
    out
}

pub(crate) fn rank_symbols(
    files: &[(PathBuf, bool, Vec<SymbolSpan>)],
    queries: &[QuerySpec],
    max_results: usize,
) -> Vec<SymbolHit> {
    let mut hits = Vec::new();
    for (path, is_test, spans) in files {
        for span in spans {
            let score = if queries.is_empty() {
                1.0
            } else {
                let lower_name = span.name.to_ascii_lowercase();
                let name_terms = tokenize_terms(&span.name);
                let mut best = 0.0f64;
                for q in queries {
                    let q_lower = q.raw.to_ascii_lowercase();
                    let mut s = 0.0f64;
                    if span.name == q.raw {
                        s = 12.0;
                    } else if lower_name == q_lower {
                        s = 10.0;
                    } else if lower_name.starts_with(&q_lower) {
                        s = 7.5;
                    } else if lower_name.contains(&q_lower) {
                        s = 5.5;
                    } else if is_camel_acronym(&span.name, &q.raw) {
                        s = 5.0;
                    } else if !q.terms.is_empty() {
                        let matched = q
                            .terms
                            .iter()
                            .filter(|qt| name_terms.iter().any(|nt| nt == *qt || nt.contains(qt.as_str())))
                            .count();
                        if matched > 0 {
                            s = (matched as f64 / q.terms.len() as f64) * 4.5;
                        }
                    }
                    if s == 0.0 && q.regex.as_ref().is_some_and(|re| re.is_match(&span.name) || re.is_match(&span.signature)) {
                        s = 4.0;
                    }
                    if s > best {
                        best = s;
                    }
                }
                if best == 0.0 {
                    continue;
                }
                if *is_test { best * 0.78 } else { best * 1.1 }
            };
            hits.push(SymbolHit {
                path: path.clone(),
                span: span.clone(),
                score: (score * 100.0).round() / 100.0,
            });
        }
    }
    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.span.header_line.cmp(&b.span.header_line))
    });
    hits.truncate(max_results);
    hits
}

fn is_camel_acronym(symbol: &str, query: &str) -> bool {
    if query.len() < 2 || !query.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    let initials: String = symbol
        .chars()
        .enumerate()
        .filter_map(|(i, c)| {
            if i == 0 || c.is_ascii_uppercase() {
                Some(c.to_ascii_lowercase())
            } else {
                None
            }
        })
        .collect();
    initials.contains(&query.to_ascii_lowercase())
}

pub(crate) fn render_ranked_chunks(chunks: &[RankedChunk], total_candidates: usize) -> String {
    if chunks.is_empty() {
        return "No matches. Try a shorter pattern, a wider path/glob, or grep mode.".to_owned();
    }
    let mut out = String::new();
    for (idx, chunk) in chunks.iter().enumerate() {
        let sym = chunk
            .symbol_label
            .as_deref()
            .map(|s| format!(" [{s}]"))
            .unwrap_or_default();
        let qinfo = if chunk.total_queries > 1 {
            format!(" · queries {}/{}", chunk.queries_matched, chunk.total_queries)
        } else {
            String::new()
        };
        let header = format!(
            "#{} {}:{}-{}{} (score {:.2}{})\n{}\n",
            idx + 1,
            chunk.path.display(),
            chunk.start_line,
            chunk.end_line,
            sym,
            chunk.score,
            qinfo,
            chunk.snippet
        );
        if out.len() + header.len() > MAX_RENDER_BYTES && idx > 0 {
            let _ = writeln!(
                out,
                "[truncated at {} KB; showing top {idx} of {total_candidates} ranked matches]",
                MAX_RENDER_BYTES / 1024
            );
            break;
        }
        out.push_str(&header);
        if idx + 1 < chunks.len() {
            out.push('\n');
        }
    }
    if out.ends_with('\n') {
        out.pop();
    }
    out
}

pub(crate) fn render_symbol_hits(hits: &[SymbolHit]) -> String {
    if hits.is_empty() {
        return "No symbols found.".to_owned();
    }
    let mut out = String::new();
    for (idx, hit) in hits.iter().enumerate() {
        let line = format!(
            "{}:{}-{} [{} {}] {}",
            hit.path.display(),
            hit.span.start_line,
            hit.span.end_line,
            hit.span.kind.label(),
            hit.span.name,
            hit.span.signature
        );
        if out.len() + line.len() + 1 > MAX_RENDER_BYTES && idx > 0 {
            let _ = writeln!(out, "[truncated at {} KB]", MAX_RENDER_BYTES / 1024);
            break;
        }
        out.push_str(&line);
        out.push('\n');
    }
    if out.ends_with('\n') {
        out.pop();
    }
    out
}

pub(crate) fn render_outlines(outlines: &[FileOutline], max_entries: usize) -> String {
    if outlines.is_empty() {
        return "No symbols found. (Plain-text files have no outline - use mode=\"grep\" or read with offset/limit.)".to_owned();
    }
    let total_symbols: usize = outlines.iter().map(|f| f.symbols.len()).sum();
    let mut out = String::new();
    let mut emitted = 0usize;
    let mut truncated_bytes = false;
    for file in outlines {
        let header = format!("== {} ({} lines) ==\n", file.path.display(), file.line_count);
        if out.len() + header.len() > MAX_RENDER_BYTES && !out.is_empty() {
            let _ = writeln!(out, "[truncated at {} KB]", MAX_RENDER_BYTES / 1024);
            truncated_bytes = true;
            break;
        }
        out.push_str(&header);
        for sym in &file.symbols {
            if emitted >= max_entries {
                break;
            }
            let row = format!(
                "  L{}-{} [{} {}] {}\n",
                sym.start_line,
                sym.end_line,
                sym.kind.label(),
                sym.name,
                sym.signature
            );
            if out.len() + row.len() > MAX_RENDER_BYTES {
                let _ = writeln!(out, "  [truncated at {} KB]", MAX_RENDER_BYTES / 1024);
                truncated_bytes = true;
                break;
            }
            out.push_str(&row);
            emitted += 1;
        }
        if truncated_bytes || emitted >= max_entries {
            break;
        }
    }
    if !truncated_bytes && emitted < total_symbols {
        let _ = writeln!(
            out,
            "[showing {emitted} of {total_symbols} symbols; narrow path/glob or raise max_results]"
        );
    }
    if out.ends_with('\n') {
        out.pop();
    }
    out
}
