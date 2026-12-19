use std::path::{Path, PathBuf};

use regex::Regex;
use ziagent_core::tool::ToolExecutionError;

use crate::documents::{doc_kind, extract_search_text};
use crate::workspace::{Observation, Workspace};
use crate::{Source, excerpt, shell_path};

use super::{
    ExpandMode, Found, Hit, MAX_COLLECT_GREP, MAX_CONTEXT_LINES, MAX_FILES, MAX_HITS_PER_FILE,
    MAX_LINE, MAX_MATCHES, MAX_RANKED_CANDIDATES, SEARCH_MAX_FILE_BYTES, SearchArgs, SearchIndex,
    SearchMode, Unread, display_rel, docs_enabled, index, lone_cr, push_mode_entry, rank,
    read_searchable_text, sort_found, structure, walked,
};

#[allow(clippy::too_many_arguments)]
pub(super) fn find_local_parallel(
    workspace: &dyn Workspace,
    root: &Path,
    args: &SearchArgs,
    mode: SearchMode,
    query_specs: &[rank::QuerySpec],
    pattern: &Regex,
    literal: Option<&[u8]>,
    whole: Option<&Regex>,
    index: &SearchIndex,
    display_base: Option<&Path>,
) -> Result<Found, ToolExecutionError> {
    use std::io::ErrorKind;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let stat = workspace
        .stat(root)
        .map_err(|err| crate::fs::io_error(&root.to_string_lossy(), err))?;
    let allow_docs = docs_enabled(args);
    let expand_fn = args.expand == Some(ExpandMode::Function);

    match stat {
        crate::workspace::Stat::Missing => {
            return Err(ToolExecutionError::not_found(format!(
                "{}: not found",
                root.display()
            )));
        }
        crate::workspace::Stat::File { .. } => {
            let mut found = Found::default();
            if args.filenames || (args.files && args.pattern.is_empty()) {
                let w = walked(root);
                if !args.filenames
                    || args.pattern.is_empty()
                    || pattern.is_match(&w.to_string_lossy().replace('\\', "/"))
                {
                    found.names.push(w.to_path_buf());
                }
                return Ok(found);
            }
            let context_lines = args.context_lines.unwrap_or(0).min(MAX_CONTEXT_LINES);
            let Some(text) = read_searchable_text(workspace, root, allow_docs, None, &mut found)
            else {
                return Ok(found);
            };
            if mode == SearchMode::Grep && !expand_fn {
                scan_text_file(
                    workspace,
                    root,
                    &text,
                    pattern,
                    args.files,
                    context_lines,
                    &mut found,
                );
                return Ok(found);
            }
            let rel = display_rel(root, display_base);
            let mut candidates = Vec::new();
            let mut symbol_files = Vec::new();
            let mut outlines = Vec::new();
            push_mode_entry(
                mode,
                rel,
                text,
                true,
                &mut candidates,
                &mut symbol_files,
                &mut outlines,
            );
            let total_matched = candidates.len();
            finalize_mode_output(
                mode,
                args,
                query_specs,
                pattern,
                candidates,
                total_matched,
                symbol_files,
                outlines,
                &mut found,
            );
            return Ok(found);
        }
        crate::workspace::Stat::Dir | crate::workspace::Stat::Other => {}
    }

    let mut walk = crate::workspace::walk(root, args.listing(), |_| true);
    if let Some(glob) = args.glob.as_deref() {
        let overrides = crate::workspace::globbed(root, glob)
            .map_err(|err| ToolExecutionError::invalid_args(err.to_string()))?;
        walk.overrides(overrides);
    }
    walk.threads(crate::workspace::parallel_threads());

    #[derive(Default)]
    struct Shared {
        found: Found,
        raw_hits: Vec<(Hit, bool, bool)>,
        candidates: Vec<(f64, rank::FileCandidate)>,
        total_matched_files: usize,
        symbol_files: Vec<(PathBuf, bool, Vec<structure::SymbolSpan>)>,
        outlines: Vec<rank::FileOutline>,
    }

    let shared = Mutex::new(Shared::default());
    let stop_flag = AtomicBool::new(false);
    let count = AtomicUsize::new(0);
    let context_lines = args.context_lines.unwrap_or(0).min(MAX_CONTEXT_LINES);
    let list_only = args.filenames || (args.files && args.pattern.is_empty());
    let file_cap = args
        .max_results
        .map(|m| m.clamp(1, MAX_FILES))
        .unwrap_or(MAX_FILES);
    let current_ns = index::now_ns();
    let cache_root = display_base.unwrap_or(root).to_path_buf();
    let needs_grep_raw = mode == SearchMode::Grep && !expand_fn && !list_only;

    walk.build_parallel().run(|| {
        let finder = literal.map(memchr::memmem::Finder::new);
        let shared = &shared;
        let stop_flag = &stop_flag;
        let count = &count;
        let cache_root = &cache_root;
        Box::new(move |entry| {
            if stop_flag.load(Ordering::Relaxed) {
                return ignore::WalkState::Quit;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    let path = crate::workspace::walk_path(&error).map(Path::to_path_buf);
                    let io_err = error.into_io_error();
                    if let (Some(path), Some(io_err)) = (path, io_err)
                        && io_err.kind() != ErrorKind::NotFound
                    {
                        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                        guard
                            .found
                            .unread
                            .push(Unread::of(&path, &crate::workspace::unwrapped(io_err)));
                    }
                    return ignore::WalkState::Continue;
                }
            };
            if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                return ignore::WalkState::Continue;
            }
            let path = entry.path();
            if list_only {
                let w = walked(path);
                if args.filenames
                    && !args.pattern.is_empty()
                    && !pattern.is_match(&w.to_string_lossy().replace('\\', "/"))
                {
                    return ignore::WalkState::Continue;
                }
                let prev = count.fetch_add(1, Ordering::Relaxed);
                if prev >= file_cap {
                    stop_flag.store(true, Ordering::Relaxed);
                    let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                    guard.found.stopped = true;
                    guard.found.user_limit = args.max_results;
                    return ignore::WalkState::Quit;
                }
                let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                guard.found.names.push(w.to_path_buf());
                if guard.found.names.len() >= file_cap {
                    guard.found.stopped = true;
                    guard.found.user_limit = args.max_results;
                    stop_flag.store(true, Ordering::Relaxed);
                    return ignore::WalkState::Quit;
                }
                return ignore::WalkState::Continue;
            }

            let rel = display_rel(path, display_base);
            let stamp = entry.metadata().ok().map(|m| index::file_stamp(&m));
            let cached = stamp.and_then(|(mtime_ns, size)| {
                (!index::is_recently_modified(mtime_ns, current_ns))
                    .then(|| index.lookup_fresh(cache_root, &rel, mtime_ns, size))
                    .flatten()
            });

            // Cache fast paths (0 disk reads when mtime+size valid)
            if let Some(ref cf) = cached {
                match mode {
                    SearchMode::Outline => {
                        if let Some(ref syms) = cf.symbols {
                            if !syms.is_empty() {
                                let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                                guard.outlines.push(rank::FileOutline {
                                    path: rel,
                                    line_count: cf.line_count,
                                    symbols: syms.clone(),
                                });
                            }
                            return ignore::WalkState::Continue;
                        }
                    }
                    SearchMode::Symbol => {
                        if let Some(ref syms) = cf.symbols {
                            if !syms.is_empty() {
                                let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                                guard.symbol_files.push((rel, cf.is_test_like, syms.clone()));
                            }
                            return ignore::WalkState::Continue;
                        }
                    }
                    SearchMode::Grep => {
                        if !index::bloom_may_match_pattern(&cf.bloom, &args.pattern) {
                            return ignore::WalkState::Continue;
                        }
                    }
                    SearchMode::Ranked => {
                        if !ranked_bloom_may_match(&rel, &cf.bloom, query_specs) {
                            return ignore::WalkState::Continue;
                        }
                    }
                }
            }

            // Read file (or extract document)
            let doc = allow_docs.then(|| doc_kind(path)).flatten();
            let is_doc = doc.is_some();
            let max_bytes = if is_doc {
                32 * 1024 * 1024
            } else {
                SEARCH_MAX_FILE_BYTES
            };
            let bytes = match crate::workspace::read_file(workspace, path, max_bytes) {
                Observation::Found(bytes) => bytes,
                Observation::Failed(error) => {
                    let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                    guard.found.unread.push(Unread::of(path, &error));
                    return ignore::WalkState::Continue;
                }
                Observation::Missing => return ignore::WalkState::Continue,
                Observation::Excluded => {
                    let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                    guard.found.skipped += 1;
                    return ignore::WalkState::Continue;
                }
            };
            let text = if let Some(kind) = doc {
                match extract_search_text(kind, &bytes) {
                    Some(t) => t,
                    None => {
                        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                        guard.found.skipped += 1;
                        return ignore::WalkState::Continue;
                    }
                }
            } else {
                if needs_grep_raw
                    && let Some(f) = &finder
                    && f.find(&bytes).is_none()
                {
                    match std::str::from_utf8(&bytes) {
                        Err(_) => {
                            let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                            guard.found.skipped += 1;
                        }
                        Ok(text_str) => {
                            if let Some((mtime_ns, size)) = stamp {
                                index.insert(cache_root, &rel, mtime_ns, size, text_str, None);
                            }
                        }
                    }
                    return ignore::WalkState::Continue;
                }
                let Ok(text) = String::from_utf8(bytes) else {
                    let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                    guard.found.skipped += 1;
                    return ignore::WalkState::Continue;
                };
                text
            };

            let syms = if needs_grep_raw && !expand_fn {
                Vec::new()
            } else if let Some(existing) = cached.as_ref().and_then(|c| c.symbols.clone()) {
                existing
            } else {
                let extracted = structure::extract_symbols(&rel, &text);
                if let Some((mtime_ns, size)) = stamp
                    && !is_doc
                {
                    index.insert(
                        cache_root,
                        &rel,
                        mtime_ns,
                        size,
                        &text,
                        Some(extracted.clone()),
                    );
                }
                extracted
            };

            match mode {
                SearchMode::Outline => {
                    if !syms.is_empty() {
                        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                        guard.outlines.push(rank::FileOutline {
                            path: rel,
                            line_count: text.lines().count(),
                            symbols: syms,
                        });
                    }
                    return ignore::WalkState::Continue;
                }
                SearchMode::Symbol => {
                    if !syms.is_empty() {
                        let rel_for_test = rel.strip_prefix(root).unwrap_or(&rel);
                        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                        guard
                            .symbol_files
                            .push((rel.clone(), index::is_test_like_path(rel_for_test), syms));
                    }
                    return ignore::WalkState::Continue;
                }
                SearchMode::Ranked | SearchMode::Grep
                    if !matches!(mode, SearchMode::Grep) || expand_fn =>
                {
                    if matches!(mode, SearchMode::Grep) && !pattern.is_match(&text) {
                        return ignore::WalkState::Continue;
                    }
                    let is_test = index::is_test_like_path(rel.strip_prefix(root).unwrap_or(&rel));
                    let score = if matches!(mode, SearchMode::Grep) {
                        if is_test { 1.0 } else { 2.0 }
                    } else {
                        let s = quick_file_score(&rel, &text, &syms, query_specs, is_test);
                        if s <= 0.0 {
                            return ignore::WalkState::Continue;
                        }
                        s
                    };
                    let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                    guard.total_matched_files += 1;
                    push_top_candidate(
                        &mut guard.candidates,
                        score,
                        rank::FileCandidate {
                            is_test_like: is_test,
                            shown_path: rel,
                            text,
                            symbols: syms,
                        },
                        MAX_RANKED_CANDIDATES,
                    );
                    return ignore::WalkState::Continue;
                }
                SearchMode::Grep | SearchMode::Ranked => {}
            }

            if let Some(whole) = whole
                && !lone_cr(&text)
                && !whole.is_match(&text)
            {
                return ignore::WalkState::Continue;
            }
            let mut local = Found::default();
            scan_text_file(
                workspace,
                path,
                &text,
                pattern,
                args.files,
                context_lines,
                &mut local,
            );
            if local.names.is_empty() && local.hits.is_empty() {
                return ignore::WalkState::Continue;
            }
            let is_test_like = index::is_test_like_path(&rel);
            let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
            if args.files {
                for name in local.names {
                    if guard.found.names.len() >= MAX_FILES {
                        guard.found.stopped = true;
                        stop_flag.store(true, Ordering::Relaxed);
                        return ignore::WalkState::Quit;
                    }
                    guard.found.names.push(name);
                }
                if guard.found.names.len() >= MAX_FILES {
                    guard.found.stopped = true;
                    stop_flag.store(true, Ordering::Relaxed);
                    return ignore::WalkState::Quit;
                }
            } else {
                let mut tagged: Vec<(Hit, bool, bool)> = local
                    .hits
                    .into_iter()
                    .map(|hit| {
                        let is_def = syms.iter().any(|s| s.header_line == hit.line);
                        (hit, is_def, is_test_like)
                    })
                    .collect();
                if tagged.len() > MAX_HITS_PER_FILE {
                    tagged.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.line.cmp(&b.0.line)));
                    tagged.truncate(MAX_HITS_PER_FILE);
                    guard.found.stopped = true;
                }
                for item in tagged {
                    guard.raw_hits.push(item);
                    if guard.raw_hits.len() >= MAX_COLLECT_GREP {
                        guard.found.stopped = true;
                        stop_flag.store(true, Ordering::Relaxed);
                        return ignore::WalkState::Quit;
                    }
                }
            }
            ignore::WalkState::Continue
        })
    });

    let mut state = shared.into_inner().unwrap_or_else(|e| e.into_inner());
    let mut found = state.found;
    if needs_grep_raw && !args.files {
        let cap = args.max_results.unwrap_or(MAX_MATCHES).clamp(1, MAX_MATCHES);
        if state.raw_hits.len() > cap {
            found.stopped = true;
            found.user_limit = args.max_results;
            state.raw_hits.sort_by(|a, b| {
                let pa = (!a.2, a.1); // source before test, definition before usage
                let pb = (!b.2, b.1);
                pb.cmp(&pa)
                    .then_with(|| a.0.path.cmp(&b.0.path))
                    .then_with(|| a.0.line.cmp(&b.0.line))
            });
            state.raw_hits.truncate(cap);
        }
        found.hits = state.raw_hits.into_iter().map(|(h, _, _)| h).collect();
        sort_found(&mut found);
        return Ok(found);
    }

    if list_only || args.files {
        sort_found(&mut found);
        if found.names.len() > file_cap {
            found.names.truncate(file_cap);
            found.stopped = true;
            found.user_limit = args.max_results;
        }
        return Ok(found);
    }

    let ranked_candidates: Vec<rank::FileCandidate> =
        state.candidates.into_iter().map(|(_, c)| c).collect();
    finalize_mode_output(
        mode,
        args,
        query_specs,
        pattern,
        ranked_candidates,
        state.total_matched_files,
        state.symbol_files,
        state.outlines,
        &mut found,
    );
    Ok(found)
}

/// 确定性有界 Top-K 文件预筛选：避免并行遍历时随机丢弃高相关或新建文件，同时控制内存占用。
fn push_top_candidate(
    pool: &mut Vec<(f64, rank::FileCandidate)>,
    score: f64,
    candidate: rank::FileCandidate,
    cap: usize,
) {
    if pool.len() < cap {
        pool.push((score, candidate));
        return;
    }
    let mut worst_idx = 0usize;
    for i in 1..pool.len() {
        let cmp = pool[i]
            .0
            .partial_cmp(&pool[worst_idx].0)
            .unwrap_or(std::cmp::Ordering::Equal);
        if cmp == std::cmp::Ordering::Less
            || (cmp == std::cmp::Ordering::Equal
                && pool[i].1.shown_path > pool[worst_idx].1.shown_path)
        {
            worst_idx = i;
        }
    }
    let better = score > pool[worst_idx].0
        || ((score - pool[worst_idx].0).abs() < f64::EPSILON
            && candidate.shown_path < pool[worst_idx].1.shown_path);
    if better {
        pool[worst_idx] = (score, candidate);
    }
}

fn quick_file_score(
    rel_path: &Path,
    text: &str,
    syms: &[structure::SymbolSpan],
    queries: &[rank::QuerySpec],
    is_test: bool,
) -> f64 {
    let path_lower = rel_path.to_string_lossy().to_ascii_lowercase();
    let text_lower = text.to_ascii_lowercase();
    let mut score = 0.0f64;
    let mut matched_q = 0usize;
    for q in queries {
        let mut q_score = 0.0f64;
        let q_low = q.raw.to_ascii_lowercase();
        if !q.raw.is_empty() && text.contains(&q.raw) {
            q_score += 5.0;
        } else if !q_low.is_empty() && text_lower.contains(&q_low) {
            q_score += 3.5;
        } else if q.regex.as_ref().is_some_and(|re| re.is_match(text)) {
            q_score += 3.0;
        }
        if !q.terms.is_empty() {
            let term_hits = q
                .terms
                .iter()
                .filter(|t| text_lower.contains(t.as_str()))
                .count();
            if term_hits > 0 {
                q_score += (term_hits as f64 / q.terms.len() as f64) * 2.5;
            }
            let path_hits = q
                .terms
                .iter()
                .filter(|t| path_lower.contains(t.as_str()))
                .count();
            q_score += (path_hits as f64) * 1.8;
        }
        if syms.iter().any(|s| {
            let sn = s.name.to_ascii_lowercase();
            (!q_low.is_empty() && sn.contains(&q_low))
                || q.terms.iter().any(|t| sn.contains(t.as_str()))
        }) {
            q_score += 3.0;
        }
        if q_score > 0.0 {
            matched_q += 1;
            score += q_score;
        }
    }
    if matched_q == 0 {
        return 0.0;
    }
    score += (matched_q as f64) * 2.0;
    if is_test { score * 0.72 } else { score * 1.1 }
}

fn ranked_bloom_may_match(
    rel_path: &Path,
    bloom: &[u64; 32],
    queries: &[rank::QuerySpec],
) -> bool {
    let path_str = rel_path.to_string_lossy().to_ascii_lowercase();
    for q in queries {
        if q.terms.iter().any(|t| path_str.contains(t.as_str())) {
            return true;
        }
        if q.terms
            .iter()
            .any(|t| t.len() < 3 || index::bloom_contains_literal(bloom, t.as_bytes()))
        {
            return true;
        }
        if index::bloom_may_match_pattern(bloom, &q.raw) {
            return true;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub(super) fn finalize_mode_output(
    mode: SearchMode,
    args: &SearchArgs,
    query_specs: &[rank::QuerySpec],
    pattern: &Regex,
    candidates: Vec<rank::FileCandidate>,
    total_matched_files: usize,
    mut symbol_files: Vec<(PathBuf, bool, Vec<structure::SymbolSpan>)>,
    mut outlines: Vec<rank::FileOutline>,
    found: &mut Found,
) {
    match mode {
        SearchMode::Outline => {
            let max_entries = args.max_results.unwrap_or(80).clamp(1, 200);
            outlines.sort_by(|a, b| a.path.cmp(&b.path));
            if !args.pattern.trim().is_empty() {
                for outline in &mut outlines {
                    outline
                        .symbols
                        .retain(|s| pattern.is_match(&s.name) || pattern.is_match(&s.signature));
                }
                outlines.retain(|o| !o.symbols.is_empty());
            }
            for o in &outlines {
                if let Some(first) = o.symbols.first() {
                    found.hits.push(Hit {
                        path: o.path.clone(),
                        line: first.header_line,
                        text: first.signature.clone(),
                        before: Vec::new(),
                        after: Vec::new(),
                    });
                }
            }
            found.formatted = Some(rank::render_outlines(&outlines, max_entries));
        }
        SearchMode::Symbol => {
            let max_res = args.max_results.unwrap_or(40).clamp(1, 200);
            symbol_files.sort_by(|a, b| a.0.cmp(&b.0));
            let hits = rank::rank_symbols(&symbol_files, query_specs, max_res);
            for h in &hits {
                found.hits.push(Hit {
                    path: h.path.clone(),
                    line: h.span.header_line,
                    text: h.span.signature.clone(),
                    before: Vec::new(),
                    after: Vec::new(),
                });
            }
            found.formatted = Some(rank::render_symbol_hits(&hits));
        }
        SearchMode::Ranked | SearchMode::Grep => {
            let max_res = args.max_results.unwrap_or(24).clamp(1, 200);
            let total_cand = total_matched_files.max(candidates.len());
            let expand = if mode == SearchMode::Grep {
                Some(ExpandMode::Function)
            } else {
                args.expand
            };
            let ranked = rank::rank_candidates(&candidates, query_specs, expand, max_res);
            for r in &ranked {
                let first_line = r.hit_lines.first().copied().unwrap_or(r.start_line);
                found.hits.push(Hit {
                    path: r.path.clone(),
                    line: first_line,
                    text: r
                        .symbol_label
                        .clone()
                        .unwrap_or_else(|| format!("lines {}-{}", r.start_line, r.end_line)),
                    before: Vec::new(),
                    after: Vec::new(),
                });
            }
            found.formatted = Some(rank::render_ranked_chunks(&ranked, total_cand));
        }
    }
}

pub(super) fn scan_text_file(
    workspace: &dyn Workspace,
    file: &Path,
    text: &str,
    pattern: &Regex,
    files_only: bool,
    context_lines: usize,
    found: &mut Found,
) {
    let path = walked(file);
    let all_lines: Vec<&str> = if context_lines > 0 {
        text.lines().collect()
    } else {
        Vec::new()
    };
    let mut lines = text
        .lines()
        .enumerate()
        .filter_map(|(number, line)| Some((number, line, pattern.find(line)?.range())))
        .peekable();
    if lines.peek().is_none() {
        return;
    }
    if files_only {
        found.names.push(path.to_path_buf());
        if found.names.len() == MAX_FILES {
            found.stopped = true;
        }
        return;
    }
    // 仅在真正出现超长行截断时才惰性调用 `workspace.canonical()`，避免每个命中文件支付昂贵的 NTFS `canonicalize` 系统调用。
    let mut resolved_computed = false;
    let mut resolved: Option<String> = None;

    for (number, line, span) in lines {
        let cut = excerpt(line, Some(span), MAX_LINE);
        let shown = cut.hidden().and_then(|_| {
            if !resolved_computed {
                resolved_computed = true;
                let canonical_str = workspace.canonical(path).to_string_lossy().into_owned();
                resolved = shell_path(&canonical_str);
            }
            resolved.take()
        });
        let source = shown.as_deref().map(|path| Source {
            path,
            line: number + 1,
        });
        let before = if context_lines > 0 {
            let start = number.saturating_sub(context_lines);
            (start..number)
                .map(|idx| {
                    (
                        idx + 1,
                        excerpt(all_lines[idx], None, MAX_LINE).kept().to_owned(),
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        let after = if context_lines > 0 {
            let end = (number + 1 + context_lines).min(all_lines.len());
            ((number + 1)..end)
                .map(|idx| {
                    (
                        idx + 1,
                        excerpt(all_lines[idx], None, MAX_LINE).kept().to_owned(),
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        found.hits.push(Hit {
            path: path.to_path_buf(),
            line: number + 1,
            text: format!("{}{}", cut.kept(), cut.mark("the match", source)),
            before,
            after,
        });
        if found.hits.len() == MAX_MATCHES {
            found.stopped = true;
            return;
        }
    }
}
