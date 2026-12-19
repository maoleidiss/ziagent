use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::PricingConfig;

pub const MODELS_DEV_URL: &str = "https://models.dev/api.json";
const BUILTIN_MODELS_DEV_JSON: &str = include_str!("../data/models_dev.json");

const PRIORITY_PROVIDERS: &[&str] = &[
    "google",
    "anthropic",
    "openai",
    "deepseek",
    "alibaba",
    "zhipuai",
    "moonshotai",
    "minimax",
    "xai",
    "mistral",
    "meta",
    "cohere",
    "perplexity",
    "xiaomi",
    "bytedance-seed",
    "tencent",
    "stepfun",
    "openrouter",
    "opencode-go",
    "opencode",
    "vercel",
    "github-models",
];

const VARIANT_SUFFIXES: &[&str] = &[
    "-xhigh",
    "-high",
    "-medium",
    "-low",
    "-minimal",
    "-max",
    "-ultra",
    "-none",
    "-off",
    "-thinking",
    "-nothinking",
    "-reasoning",
    "-fast",
    "-exacto",
    "-extended",
    "-free",
    "-preview",
    "-latest",
    "-exp",
    "-1m",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelsDevModalities {
    pub text: bool,
    pub image: bool,
    pub audio: bool,
    pub video: bool,
    pub pdf: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelsDevEntry {
    pub id: String,
    pub provider: String,
    pub name: String,
    pub modalities: ModelsDevModalities,
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub reasoning: bool,
    pub tool_call: bool,
    pub pricing: Option<PricingConfig>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelsDevMeta {
    pub count: usize,
    pub source: String,
    pub cached: bool,
}

#[derive(Deserialize)]
struct RawCompactCatalog {
    #[serde(default)]
    source: String,
    models: Vec<RawCompactEntry>,
}

#[derive(Deserialize)]
struct RawCompactEntry {
    id: String,
    p: String,
    n: String,
    #[serde(rename = "in", default)]
    in_mods: Vec<String>,
    #[serde(default)]
    ctx: Option<u32>,
    #[serde(default)]
    out: Option<u32>,
    #[serde(default)]
    r: bool,
    #[serde(default)]
    t: bool,
    #[serde(default)]
    c: Option<RawCost>,
}

#[derive(Deserialize)]
struct RawCost {
    #[serde(default)]
    input: f64,
    #[serde(default)]
    output: f64,
    #[serde(default)]
    cache_read: Option<f64>,
    #[serde(default)]
    cache_write: Option<f64>,
}

#[derive(Serialize)]
struct WriteCompactCatalog {
    source: &'static str,
    count: usize,
    models: Vec<WriteCompactEntry>,
}

#[derive(Serialize)]
struct WriteCompactEntry {
    id: String,
    p: String,
    n: String,
    #[serde(rename = "in")]
    in_mods: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ctx: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    out: Option<u32>,
    #[serde(skip_serializing_if = "is_false")]
    r: bool,
    #[serde(skip_serializing_if = "is_false")]
    t: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    c: Option<WriteCost>,
}

#[derive(Serialize)]
struct WriteCost {
    input: f64,
    output: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_read: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_write: Option<f64>,
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Clone, Debug)]
struct CompactCost {
    input: f64,
    output: f64,
    cache_read: Option<f64>,
    cache_write: Option<f64>,
}

struct CompactEntry {
    key: Box<str>,
    id: Box<str>,
    provider: Box<str>,
    name: Box<str>,
    modalities: ModelsDevModalities,
    context_window: Option<u32>,
    max_output_tokens: Option<u32>,
    reasoning: bool,
    tool_call: bool,
    pricing: Option<CompactCost>,
}

impl CompactEntry {
    fn to_entry(&self) -> ModelsDevEntry {
        ModelsDevEntry {
            id: self.id.as_ref().to_owned(),
            provider: self.provider.as_ref().to_owned(),
            name: self.name.as_ref().to_owned(),
            modalities: self.modalities,
            context_window: self.context_window,
            max_output_tokens: self.max_output_tokens,
            reasoning: self.reasoning,
            tool_call: self.tool_call,
            pricing: self.pricing.as_ref().map(|c| PricingConfig {
                input: c.input,
                output: c.output,
                cache_read: c.cache_read,
                cache_write: c.cache_write,
                currency: Some("USD".to_owned()),
            }),
        }
    }
}

struct ModelsDevIndex {
    meta: ModelsDevMeta,
    entries: Box<[CompactEntry]>,
    keys_desc: Box<[u32]>,
}

impl ModelsDevIndex {
    fn from_compact_json(raw: &str, cached: bool) -> Result<Self, String> {
        let parsed: RawCompactCatalog =
            serde_json::from_str(raw).map_err(|e| format!("解析内置模型库 JSON 失败：{e}"))?;
        let mut dedup: HashMap<Box<str>, CompactEntry> = HashMap::with_capacity(parsed.models.len());
        for m in parsed.models {
            let key = m.id.trim().to_ascii_lowercase();
            if key.is_empty() {
                continue;
            }
            let modalities = ModelsDevModalities {
                text: m.in_mods.iter().any(|s| s.eq_ignore_ascii_case("text")),
                image: m.in_mods.iter().any(|s| s.eq_ignore_ascii_case("image")),
                audio: m.in_mods.iter().any(|s| s.eq_ignore_ascii_case("audio")),
                video: m.in_mods.iter().any(|s| s.eq_ignore_ascii_case("video")),
                pdf: m.in_mods.iter().any(|s| s.eq_ignore_ascii_case("pdf")),
            };
            let pricing = m.c.map(|c| CompactCost {
                input: c.input,
                output: c.output,
                cache_read: c.cache_read,
                cache_write: c.cache_write,
            });
            let k_box: Box<str> = key.into_boxed_str();
            // 紧凑目录按优先级提供商顺序生成：同 id 时先到者胜，优先提供商声明不被后到者覆盖。
            dedup.entry(k_box.clone()).or_insert(
                CompactEntry {
                    key: k_box,
                    id: m.id.into_boxed_str(),
                    provider: m.p.into_boxed_str(),
                    name: m.n.into_boxed_str(),
                    modalities,
                    context_window: m.ctx.filter(|&v| v > 0),
                    max_output_tokens: m.out.filter(|&v| v > 0),
                    reasoning: m.r,
                    tool_call: m.t,
                    pricing,
                },
            );
        }
        let mut entries: Vec<CompactEntry> = dedup.into_values().collect();
        entries.sort_unstable_by(|a, b| a.key.cmp(&b.key));
        let mut keys_desc: Vec<u32> = (0..entries.len() as u32).collect();
        keys_desc.sort_unstable_by(|&ia, &ib| {
            let a = &entries[ia as usize].key;
            let b = &entries[ib as usize].key;
            b.len().cmp(&a.len()).then_with(|| a.cmp(b))
        });
        let source = if parsed.source.is_empty() {
            MODELS_DEV_URL.to_owned()
        } else {
            parsed.source
        };
        let meta = ModelsDevMeta {
            count: entries.len(),
            source,
            cached,
        };
        Ok(Self {
            meta,
            entries: entries.into_boxed_slice(),
            keys_desc: keys_desc.into_boxed_slice(),
        })
    }

    fn get(&self, key: &str) -> Option<&CompactEntry> {
        self.entries
            .binary_search_by(|e| e.key.as_ref().cmp(key))
            .ok()
            .map(|idx| &self.entries[idx])
    }
}

pub fn cache_path() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|h| PathBuf::from(h).join(".ziagent/local/models_dev_cache.json"))
}

fn load_initial_index() -> Arc<ModelsDevIndex> {
    if let Some(path) = cache_path()
        && let Ok(text) = std::fs::read_to_string(&path)
        && let Ok(idx) = ModelsDevIndex::from_compact_json(&text, true)
        && idx.meta.count > 0
    {
        return Arc::new(idx);
    }
    Arc::new(
        ModelsDevIndex::from_compact_json(BUILTIN_MODELS_DEV_JSON, false)
            .expect("内置 models_dev.json 必须合法"),
    )
}

fn store() -> &'static RwLock<Arc<ModelsDevIndex>> {
    static STORE: OnceLock<RwLock<Arc<ModelsDevIndex>>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(load_initial_index()))
}

pub fn meta() -> ModelsDevMeta {
    store()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .meta
        .clone()
}

fn strip_trailing_date(s: &str) -> Option<&str> {
    for sep in ['-', '_'] {
        if let Some((head, tail)) = s.rsplit_once(sep) {
            if tail.len() == 8 && tail.bytes().all(|b| b.is_ascii_digit()) {
                return Some(head);
            }
            if tail.len() == 4 && tail.bytes().all(|b| b.is_ascii_digit()) {
                if let Some((h2, t2)) = head.rsplit_once(sep)
                    && t2.len() == 4
                    && t2.bytes().all(|b| b.is_ascii_digit())
                {
                    return Some(h2);
                }
                return Some(head);
            }
        }
    }
    None
}

fn lookup_exact_or_ver<'a>(idx: &'a ModelsDevIndex, key: &str) -> Option<&'a CompactEntry> {
    if let Some(e) = idx.get(key) {
        return Some(e);
    }
    let bytes = key.as_bytes();
    for i in 1..bytes.len().saturating_sub(1) {
        if bytes[i] == b'-' && bytes[i - 1].is_ascii_digit() && bytes[i + 1].is_ascii_digit() {
            let mut dotted = key.as_bytes().to_vec();
            dotted[i] = b'.';
            if let Ok(s) = std::str::from_utf8(&dotted)
                && let Some(e) = idx.get(s)
            {
                return Some(e);
            }
        } else if bytes[i] == b'.' && bytes[i - 1].is_ascii_digit() && bytes[i + 1].is_ascii_digit() {
            let mut dashed = key.as_bytes().to_vec();
            dashed[i] = b'-';
            if let Ok(s) = std::str::from_utf8(&dashed)
                && let Some(e) = idx.get(s)
            {
                return Some(e);
            }
        }
    }
    None
}

pub fn lookup(raw_model_id: &str) -> Option<ModelsDevEntry> {
    let trimmed = raw_model_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = trimmed
        .strip_prefix("configured/")
        .or_else(|| trimmed.strip_prefix("models/"))
        .unwrap_or(trimmed);
    let short = stripped.rsplit('/').next().unwrap_or(stripped).trim();
    if short.is_empty() {
        return None;
    }
    let idx = store().read().unwrap_or_else(|e| e.into_inner()).clone();
    let mut base = short.to_ascii_lowercase();
    for delim in ['@', ':', '['] {
        if let Some((head, _)) = base.split_once(delim)
            && !head.is_empty()
        {
            base = head.to_owned();
        }
    }
    if let Some(hit) = lookup_exact_or_ver(&idx, &base) {
        return Some(hit.to_entry());
    }
    let mut cur = base.clone();
    loop {
        let mut changed = false;
        for suf in VARIANT_SUFFIXES {
            if let Some(head) = cur.strip_suffix(suf)
                && head.len() >= 3
            {
                cur = head.to_owned();
                changed = true;
                break;
            }
        }
        if !changed
            && let Some(head) = strip_trailing_date(&cur)
            && head.len() >= 3
        {
            cur = head.to_owned();
            changed = true;
        }
        if !changed {
            break;
        }
        if let Some(hit) = lookup_exact_or_ver(&idx, &cur) {
            return Some(hit.to_entry());
        }
    }
    for cand in [&cur, &base] {
        for &entry_idx in idx.keys_desc.iter() {
            let entry = &idx.entries[entry_idx as usize];
            let known = entry.key.as_ref();
            if known.len() < 4 || cand.len() <= known.len() {
                continue;
            }
            if let Some(rest) = cand.strip_prefix(known)
                && rest.starts_with(['-', '_', '.', ':', '@'])
            {
                return Some(entry.to_entry());
            }
        }
    }
    None
}

fn compact_from_api_json(raw: &Value) -> Result<String, String> {
    let obj = raw
        .as_object()
        .ok_or_else(|| "models.dev 返回格式不是 JSON 对象".to_owned())?;
    let mut ordered: Vec<&str> = Vec::with_capacity(obj.len());
    for &p in PRIORITY_PROVIDERS {
        if obj.contains_key(p) {
            ordered.push(p);
        }
    }
    let mut rest: Vec<&str> = obj
        .keys()
        .map(String::as_str)
        .filter(|k| !PRIORITY_PROVIDERS.contains(k))
        .collect();
    rest.sort_unstable();
    ordered.extend(rest);

    let mut seen: HashMap<String, WriteCompactEntry> = HashMap::new();
    for pid in ordered {
        let Some(models) = obj.get(pid).and_then(|v| v.get("models")).and_then(Value::as_object) else {
            continue;
        };
        for (mid, m) in models {
            let short = mid.rsplit('/').next().unwrap_or(mid).trim();
            let key = short.to_ascii_lowercase();
            if key.is_empty() || seen.contains_key(&key) {
                continue;
            }
            let in_mods = m
                .pointer("/modalities/input")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(|s| s.to_ascii_lowercase())
                        .collect()
                })
                .unwrap_or_else(|| vec!["text".to_owned()]);
            let ctx = m.pointer("/limit/context").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok());
            let out = m.pointer("/limit/output").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok());
            let cost = m.get("cost").and_then(Value::as_object).and_then(|c| {
                let input = c.get("input").and_then(Value::as_f64);
                let output = c.get("output").and_then(Value::as_f64);
                if input.is_none() && output.is_none() {
                    return None;
                }
                Some(WriteCost {
                    input: input.unwrap_or(0.0),
                    output: output.unwrap_or(0.0),
                    cache_read: c.get("cache_read").and_then(Value::as_f64),
                    cache_write: c.get("cache_write").and_then(Value::as_f64),
                })
            });
            seen.insert(
                key,
                WriteCompactEntry {
                    id: short.to_owned(),
                    p: pid.to_owned(),
                    n: m.get("name").and_then(Value::as_str).unwrap_or(short).to_owned(),
                    in_mods,
                    ctx,
                    out,
                    r: m.get("reasoning").and_then(Value::as_bool).unwrap_or(false),
                    t: m.get("tool_call").and_then(Value::as_bool).unwrap_or(false),
                    c: cost,
                },
            );
        }
    }
    let mut keys: Vec<String> = seen.keys().cloned().collect();
    keys.sort_unstable();
    let models: Vec<WriteCompactEntry> = keys.into_iter().filter_map(|k| seen.remove(&k)).collect();
    serde_json::to_string(&WriteCompactCatalog {
        source: MODELS_DEV_URL,
        count: models.len(),
        models,
    })
    .map_err(|e| format!("序列化 models.dev 缓存失败：{e}"))
}

pub async fn sync_from_remote(timeout_secs: u64) -> Result<ModelsDevMeta, String> {
    let client = crate::bridge::shared_http_client(MODELS_DEV_URL, timeout_secs.clamp(10, 60))
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(MODELS_DEV_URL)
        .header("User-Agent", "ZiAgent/1.0")
        .send()
        .await
        .map_err(|e| format!("拉取 models.dev 失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("models.dev 返回 HTTP {}", resp.status()));
    }
    let raw: Value = resp
        .json()
        .await
        .map_err(|e| format!("解析 models.dev 响应失败：{e}"))?;
    let compact = compact_from_api_json(&raw)?;
    let idx = Arc::new(ModelsDevIndex::from_compact_json(&compact, true)?);
    if let Some(path) = cache_path() {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("创建模型缓存目录失败：{e}"))?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, compact.as_bytes())
            .map_err(|e| format!("写入模型缓存临时文件失败：{e}"))?;
        if let Err(err) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("保存模型缓存失败：{err}"));
        }
    }
    let meta = idx.meta.clone();
    *store().write().unwrap_or_else(|e| e.into_inner()) = idx;
    Ok(meta)
}
