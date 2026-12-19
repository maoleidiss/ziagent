use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use super::structure::SymbolSpan;

const MAX_INDEX_BYTES: usize = 1024 * 1024;
const MAX_INDEX_FILES: usize = 3_000;
const BLOOM_WORDS: usize = 32; // 2048 bits (256 bytes per file)
const HOT_WINDOW_NS: u64 = 2_000_000_000;

#[derive(Clone, Debug)]
pub(crate) struct CachedFile {
    pub mtime_ns: u64,
    pub size: u64,
    pub line_count: usize,
    pub is_test_like: bool,
    pub bloom: [u64; BLOOM_WORDS],
    pub symbols: Option<Vec<SymbolSpan>>,
    approx_bytes: usize,
}

#[derive(Debug, Default)]
struct IndexStore {
    workspaces: HashMap<PathBuf, WorkspaceIndex>,
    lru: VecDeque<(PathBuf, PathBuf)>,
    total_bytes: usize,
}

#[derive(Debug, Default)]
struct WorkspaceIndex {
    files: HashMap<PathBuf, CachedFile>,
}

/// 进程内轻量化工作区缓存（总上限 1 MiB / 3,000 文件，实际占用约为估算的 2 倍）：存储文件 mtime+size、2048-bit trigram Bloom 与符号表。
#[derive(Clone, Debug, Default)]
pub struct SearchIndex {
    inner: Arc<Mutex<IndexStore>>,
}

impl SearchIndex {
    pub fn shared() -> &'static Self {
        static SHARED: std::sync::OnceLock<SearchIndex> = std::sync::OnceLock::new();
        SHARED.get_or_init(Self::default)
    }
    pub(crate) fn lookup_fresh(
        &self,
        workspace: &Path,
        rel_path: &Path,
        mtime_ns: u64,
        size: u64,
    ) -> Option<CachedFile> {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let ws = guard.workspaces.get(workspace)?;
        let entry = ws.files.get(rel_path)?;
        if entry.mtime_ns == mtime_ns && entry.size == size {
            Some(entry.clone())
        } else {
            None
        }
    }

    /// 写入或编辑文件后立即失效对应缓存项，消除任何跨工具陈旧窗口。
    pub fn invalidate(&self, path: &Path) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let mut removed_bytes = 0usize;
        let mut dropped_pairs: Vec<(PathBuf, PathBuf)> = Vec::new();
        for (ws_root, ws) in &mut guard.workspaces {
            if let Some(old) = ws.files.remove(path) {
                removed_bytes += old.approx_bytes;
                dropped_pairs.push((ws_root.clone(), path.to_path_buf()));
            }
            if let Ok(rel) = path.strip_prefix(ws_root)
                && let Some(old) = ws.files.remove(rel)
            {
                removed_bytes += old.approx_bytes;
                dropped_pairs.push((ws_root.clone(), rel.to_path_buf()));
            }
            if let Some(fname) = path.file_name() {
                let to_drop: Vec<PathBuf> = ws
                    .files
                    .keys()
                    .filter(|k| {
                        k.file_name() == Some(fname)
                            && (path.ends_with(k) || ws_root.join(k) == path)
                    })
                    .cloned()
                    .collect();
                for k in to_drop {
                    if let Some(old) = ws.files.remove(&k) {
                        removed_bytes += old.approx_bytes;
                        dropped_pairs.push((ws_root.clone(), k));
                    }
                }
            }
        }
        if !dropped_pairs.is_empty() {
            guard
                .lru
                .retain(|pair| !dropped_pairs.iter().any(|d| d == pair));
        }
        guard.total_bytes = guard.total_bytes.saturating_sub(removed_bytes);
    }

    pub(crate) fn insert(
        &self,
        workspace: &Path,
        rel_path: &Path,
        mtime_ns: u64,
        size: u64,
        text: &str,
        symbols: Option<Vec<SymbolSpan>>,
    ) -> CachedFile {
        let bloom = build_trigram_bloom(text.as_bytes());
        let line_count = text.lines().count();
        let is_test_like = is_test_like_path(rel_path);
        let sym_bytes: usize = symbols
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|s| s.name.len() + s.signature.len() + 48)
            .sum();
        let approx_bytes = 320 + rel_path.as_os_str().len() + sym_bytes;
        let record = CachedFile {
            mtime_ns,
            size,
            line_count,
            is_test_like,
            bloom,
            symbols,
            approx_bytes,
        };
        if approx_bytes > 64 * 1024 {
            return record;
        }
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(old_bytes) = guard
            .workspaces
            .get_mut(workspace)
            .and_then(|ws| ws.files.remove(rel_path))
            .map(|old| old.approx_bytes)
        {
            guard.total_bytes = guard.total_bytes.saturating_sub(old_bytes);
        }
        while guard.total_bytes + approx_bytes > MAX_INDEX_BYTES || guard.lru.len() >= MAX_INDEX_FILES
        {
            let Some((old_ws, old_rel)) = guard.lru.pop_front() else {
                break;
            };
            if let Some(ws) = guard.workspaces.get_mut(&old_ws)
                && let Some(removed) = ws.files.remove(&old_rel)
            {
                guard.total_bytes = guard.total_bytes.saturating_sub(removed.approx_bytes);
            }
        }
        guard
            .workspaces
            .entry(workspace.to_path_buf())
            .or_default()
            .files
            .insert(rel_path.to_path_buf(), record.clone());
        guard
            .lru
            .push_back((workspace.to_path_buf(), rel_path.to_path_buf()));
        guard.total_bytes += approx_bytes;
        record
    }

    pub fn shrink(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.workspaces.clear();
        guard.workspaces.shrink_to_fit();
        guard.lru.clear();
        guard.lru.shrink_to_fit();
        guard.total_bytes = 0;
    }
}

pub(crate) fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64
}

pub(crate) fn is_recently_modified(mtime_ns: u64, current_ns: u64) -> bool {
    mtime_ns == 0 || current_ns.saturating_sub(mtime_ns) < HOT_WINDOW_NS
}

pub(crate) fn file_stamp(meta: &std::fs::Metadata) -> (u64, u64) {
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    (mtime_ns, meta.len())
}

pub(crate) fn is_test_like_path(path: &Path) -> bool {
    for comp in path.components() {
        let s = comp.as_os_str().to_string_lossy().to_ascii_lowercase();
        if matches!(
            s.as_str(),
            "test" | "tests" | "__tests__" | "spec" | "specs" | "fixture" | "fixtures" | "mock"
                | "mocks" | "vendor" | "node_modules" | "target"
        ) || s.ends_with("_tests.rs")
            || s.ends_with("_checks.rs")
            || s.ends_with("_test.rs")
            || s.ends_with(".test.ts")
            || s.ends_with(".test.tsx")
            || s.ends_with(".test.js")
            || s.ends_with(".spec.ts")
            || s.starts_with("test_")
        {
            return true;
        }
    }
    false
}

#[inline]
fn trigram_hashes(a: u8, b: u8, c: u8) -> (usize, usize) {
    let x = ((a.to_ascii_lowercase() as u32) << 16)
        | ((b.to_ascii_lowercase() as u32) << 8)
        | (c.to_ascii_lowercase() as u32);
    let h1 = x.wrapping_mul(0x9E37_79B1) ^ (x >> 11);
    let h2 = x.wrapping_mul(0x85EB_CA6B) ^ (x >> 13);
    let mask = (BLOOM_WORDS * 64) - 1;
    ((h1 as usize) & mask, (h2 as usize) & mask)
}

#[inline]
fn set_bit(bloom: &mut [u64; BLOOM_WORDS], bit: usize) {
    bloom[bit >> 6] |= 1u64 << (bit & 63);
}

#[inline]
fn has_bit(bloom: &[u64; BLOOM_WORDS], bit: usize) -> bool {
    (bloom[bit >> 6] & (1u64 << (bit & 63))) != 0
}

pub(crate) fn build_trigram_bloom(bytes: &[u8]) -> [u64; BLOOM_WORDS] {
    let mut bloom = [0u64; BLOOM_WORDS];
    if bytes.len() < 3 {
        return bloom;
    }
    for win in bytes.windows(3) {
        let (b1, b2) = trigram_hashes(win[0], win[1], win[2]);
        set_bit(&mut bloom, b1);
        set_bit(&mut bloom, b2);
    }
    bloom
}

pub(crate) fn bloom_contains_literal(bloom: &[u64; BLOOM_WORDS], literal: &[u8]) -> bool {
    if literal.len() < 3 {
        return true;
    }
    for win in literal.windows(3) {
        let (b1, b2) = trigram_hashes(win[0], win[1], win[2]);
        if !has_bit(bloom, b1) || !has_bit(bloom, b2) {
            return false;
        }
    }
    true
}

/// 保守估算正则/字面量是否有可能命中当前文件 Bloom 签名（绝不产生假阴性）。
pub(crate) fn bloom_may_match_pattern(bloom: &[u64; BLOOM_WORDS], pattern: &str) -> bool {
    if pattern.is_empty() {
        return true;
    }
    // 纯字面量或 `foo|bar|baz` 无复杂元字符的分支，直接查 trigram；含其它正则语法回退到保守放行或固定锚点检查。
    if !has_regex_meta_except_pipe(pattern) {
        return pattern
            .split('|')
            .any(|branch| branch.len() < 3 || bloom_contains_literal(bloom, branch.as_bytes()));
    }
    true
}

fn has_regex_meta_except_pipe(pattern: &str) -> bool {
    pattern.bytes().any(|b| {
        matches!(
            b,
            b'\\' | b'.' | b'+' | b'*' | b'?' | b'(' | b')' | b'[' | b']' | b'{' | b'}' | b'^'
                | b'$'
        )
    })
}
