//! 用户级个人偏好与长期记忆（防信息茧房分层设计：HardRule vs SoftHabit + 用进废退衰减 + 稀疏按需召回）。
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read as _},
    path::PathBuf,
};

const DOCUMENT: &str = "profile.json";
const MAX_BYTES: usize = 1024 * 1024;
const MAX_RECORDS: usize = 256;
const HALF_LIFE_SECS: f64 = 30.0 * 86_400.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryBucket {
    /// 用户明确下达的长期硬性规则（不自动淘汰，除非显式撤回）。
    HardRule,
    /// 从交互提炼的软习惯参考（带用进废退衰减，当前任务有更优方案时可自由打破，防信息茧房）。
    #[default]
    SoftHabit,
}

impl MemoryBucket {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HardRule => "hard_rule",
            Self::SoftHabit => "soft_habit",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UserMemoryDraft {
    pub key: String,
    #[serde(default)]
    pub bucket: MemoryBucket,
    pub value: String,
    pub source: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub expected_version: Option<u64>,
}

impl UserMemoryDraft {
    pub fn validate(&self) -> io::Result<()> {
        validate_key(&self.key)?;
        if self.value.trim().is_empty()
            || self.value.len() > 2048
            || self.source.trim().is_empty()
            || self.source.len() > 512
        {
            return Err(invalid("用户记忆正文须为 1–2048 字节，来源须为 1–512 字节"));
        }
        if self.tags.len() > 16 || self.tags.iter().any(|t| t.len() > 48) {
            return Err(invalid("tags 最多 16 个，单个不超过 48 字节"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UserMemoryRecord {
    pub key: String,
    #[serde(default)]
    pub bucket: MemoryBucket,
    pub value: String,
    pub source: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub version: u64,
    pub updated_at: u64,
    #[serde(default)]
    pub last_used_at: u64,
    #[serde(default)]
    pub hits: u64,
    #[serde(default)]
    pub helpful: u64,
    #[serde(default)]
    pub reverted: u64,
    #[serde(default)]
    pub revoked: bool,
    #[serde(default)]
    pub approval_id: Option<String>,
}

impl UserMemoryRecord {
    /// 纯 Rust 轻量贝叶斯效用 + 指数遗忘评分（防过拟合与信息茧房）。
    pub fn utility_score(&self, now_secs: u64) -> f64 {
        if self.revoked {
            return 0.0;
        }
        if self.bucket == MemoryBucket::HardRule {
            return 1.0;
        }
        let posterior = (self.helpful as f64 + 1.0) / (self.helpful as f64 + self.reverted as f64 + 2.0);
        let anchor = self.last_used_at.max(self.updated_at);
        let age = now_secs.saturating_sub(anchor) as f64;
        let decay = 0.5_f64.powf(age / HALF_LIFE_SECS);
        (posterior * decay).clamp(0.0, 1.0)
    }

    pub fn status(&self, now_secs: u64) -> &'static str {
        if self.revoked {
            "revoked"
        } else if self.bucket == MemoryBucket::SoftHabit && self.utility_score(now_secs) < 0.15 {
            "fading"
        } else {
            "active"
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Document {
    schema_version: u32,
    records: BTreeMap<String, UserMemoryRecord>,
}

pub struct UserMemory {
    dir: PathBuf,
}

impl UserMemory {
    pub fn default_store() -> io::Result<Self> {
        let home = ziagent_core::paths::ziagent_home_dir()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "找不到用户主目录"))?;
        Ok(Self {
            dir: home.join("user-memory"),
        })
    }

    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn list(&self) -> io::Result<Vec<UserMemoryRecord>> {
        Ok(self.read()?.records.into_values().collect())
    }

    pub fn save(
        &self,
        draft: UserMemoryDraft,
        approval_id: &str,
        now: u64,
    ) -> io::Result<UserMemoryRecord> {
        self.change(|doc| {
            let current = doc.records.get(&draft.key);
            if let Some(old) = current.filter(|r| r.approval_id.as_deref() == Some(approval_id)) {
                return Ok((old.clone(), false));
            }
            draft.validate()?;
            let version = next_version(current, draft.expected_version)?;
            let is_new = current.is_none();

            // MemClaw 顺序：先做矛盾覆写（supersede），再做近义去重（dedup），防止新偏好被旧规则吞并。
            let new_neg = has_negation_polarity(&draft.value);
            let new_override = has_override_cue(&draft.value);
            let new_topic = topic_token_set(&draft.value, &draft.tags);
            let new_prefix = draft.key.rsplit_once('.').map(|(p, _)| p);

            let supersede_keys: Vec<String> = doc
                .records
                .values()
                .filter(|other| !other.revoked && other.key != draft.key && other.bucket == draft.bucket)
                .filter(|other| {
                    let other_neg = has_negation_polarity(&other.value);
                    let other_topic = topic_token_set(&other.value, &other.tags);
                    let overlap = set_jaccard(&new_topic, &other_topic);
                    let same_prefix = new_prefix.is_some()
                        && other.key.rsplit_once('.').map(|(p, _)| p) == new_prefix;
                    let polarity_flip = new_neg != other_neg && overlap >= 0.45;
                    let explicit_replace = new_override && (overlap >= 0.45 || (same_prefix && overlap >= 0.25));
                    polarity_flip || explicit_replace
                })
                .map(|r| r.key.clone())
                .collect();
            for sk in supersede_keys {
                if let Some(old) = doc.records.get_mut(&sk) {
                    old.revoked = true;
                    old.version = old.version.saturating_add(1);
                    old.updated_at = now;
                }
            }

            if is_new && draft.expected_version.is_none() {
                let new_full = full_token_set(&draft.value);
                let dup_key = doc
                    .records
                    .values()
                    .find(|other| {
                        !other.revoked
                            && other.key != draft.key
                            && other.bucket == draft.bucket
                            && has_negation_polarity(&other.value) == new_neg
                            && set_jaccard(&new_full, &full_token_set(&other.value)) >= 0.85
                    })
                    .map(|r| r.key.clone());
                if let Some(dk) = dup_key
                    && let Some(existing) = doc.records.get_mut(&dk)
                {
                    for t in &draft.tags {
                        if !existing.tags.contains(t) && existing.tags.len() < 8 {
                            existing.tags.push(t.clone());
                        }
                    }
                    existing.updated_at = now;
                    existing.last_used_at = now;
                    existing.helpful = existing.helpful.saturating_add(1);
                    existing.approval_id = Some(approval_id.to_owned());
                    return Ok((existing.clone(), true));
                }
            }

            let active_count = doc.records.values().filter(|r| !r.revoked).count();
            if is_new && active_count >= MAX_RECORDS {
                // 自动淘汰已撤回或效用最低的 SoftHabit，避免长期演化因容量满而卡死。
                let victim = doc
                    .records
                    .values()
                    .filter(|r| r.revoked)
                    .min_by_key(|r| r.updated_at)
                    .or_else(|| {
                        doc.records
                            .values()
                            .filter(|r| r.bucket == MemoryBucket::SoftHabit)
                            .min_by(|a, b| {
                                a.utility_score(now)
                                    .total_cmp(&b.utility_score(now))
                                    .then(a.updated_at.cmp(&b.updated_at))
                            })
                    })
                    .map(|r| r.key.clone());
                if let Some(vk) = victim {
                    doc.records.remove(&vk);
                } else {
                    return Err(invalid("用户记忆容量已满，请先清理过期软习惯"));
                }
            }
            let current = doc.records.get(&draft.key);
            let record = UserMemoryRecord {
                key: draft.key,
                bucket: draft.bucket,
                value: draft.value,
                source: draft.source,
                tags: draft.tags,
                version,
                updated_at: now,
                last_used_at: now,
                hits: current.map_or(0, |c| c.hits),
                helpful: current.map_or(0, |c| c.helpful),
                reverted: current.map_or(0, |c| c.reverted),
                revoked: false,
                approval_id: Some(approval_id.to_owned()),
            };
            doc.records.insert(record.key.clone(), record.clone());
            Ok((record, true))
        })
    }

    pub fn revoke(&self, key: &str, expected_version: u64, now: u64) -> io::Result<UserMemoryRecord> {
        validate_key(key)?;
        self.change(|doc| {
            let record = doc
                .records
                .get_mut(key)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "用户记忆不存在"))?;
            if record.revoked && expected_version.checked_add(1) == Some(record.version) {
                return Ok((record.clone(), false));
            }
            record.version = next_version(Some(record), Some(expected_version))?;
            record.updated_at = now;
            record.revoked = true;
            record.value.clear();
            record.source.clear();
            record.tags.clear();
            record.approval_id = None;
            Ok((record.clone(), true))
        })
    }

    /// 轻量在线效用反馈（不调模型，微秒级更新）。
    pub fn record_feedback(&self, key: &str, helpful: bool, now: u64) -> io::Result<UserMemoryRecord> {
        validate_key(key)?;
        self.change(|doc| {
            let record = doc
                .records
                .get_mut(key)
                .filter(|r| !r.revoked)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "活动用户记忆不存在"))?;
            record.hits = record.hits.saturating_add(1);
            if helpful {
                record.helpful = record.helpful.saturating_add(1);
            } else {
                record.reverted = record.reverted.saturating_add(1);
            }
            record.last_used_at = now;
            Ok((record.clone(), true))
        })
    }

    /// 中英混合 BM25 + 贝叶斯效用 + UCB 探索召回（支持无空格中文 2-gram 与英文词项，防信息茧房）。
    pub fn recall_relevant(
        &self,
        query: &str,
        now_secs: u64,
        limit: usize,
    ) -> io::Result<Vec<(UserMemoryRecord, f64)>> {
        let records: Vec<UserMemoryRecord> = self
            .list()?
            .into_iter()
            .filter(|r| {
                !r.revoked
                    && (r.bucket == MemoryBucket::HardRule || r.utility_score(now_secs) >= 0.12)
            })
            .collect();
        let total_hits: u64 = records.iter().map(|r| r.hits).sum::<u64>().saturating_add(2);
        let q_tokens = tokenize_bilingual(query);
        let docs: Vec<String> = records
            .iter()
            .map(|r| format!("{} {} {} {}", r.key, r.value, r.source, r.tags.join(" ")))
            .collect();
        let bm25 = bm25_rank(&docs, &q_tokens);

        let mut scored: Vec<(f64, UserMemoryRecord)> = records
            .into_iter()
            .enumerate()
            .filter_map(|(idx, r)| {
                let util = r.utility_score(now_secs);
                let relevance = if q_tokens.is_empty() {
                    1.0
                } else {
                    let s = bm25[idx];
                    if s <= 0.0 {
                        return None;
                    }
                    // 压缩至 (0, 1.5] 区间与贝叶斯效用平稳融合
                    (s / (s + 1.2)) * 1.5
                };
                // 轻量 UCB 新颖度探索奖励（防止单条老习惯长期垄断，缓解信息茧房）
                let novelty = if r.bucket == MemoryBucket::SoftHabit {
                    0.12 * ((total_hits as f64).ln() / (r.hits as f64 + 1.0)).sqrt()
                } else {
                    0.25
                };
                let score = relevance * (util + novelty);
                Some((score, r))
            })
            .collect();
        scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(b.1.updated_at.cmp(&a.1.updated_at))
        });
        Ok(scored
            .into_iter()
            .take(limit.clamp(1, 16))
            .map(|(s, r)| (r, (s * 1000.0).round() / 1000.0))
            .collect())
    }

    /// 淘汰长期失用或反复被用户推翻的 SoftHabit；HardRule 永不自动淘汰。
    pub fn prune_stale(&self, now_secs: u64, min_score: f64) -> io::Result<Vec<String>> {
        self.change(|doc| {
            let mut pruned = Vec::new();
            for rec in doc.records.values_mut() {
                if rec.revoked || rec.bucket == MemoryBucket::HardRule {
                    continue;
                }
                let bad_ratio = rec.hits >= 4 && rec.reverted > rec.helpful;
                if rec.utility_score(now_secs) < min_score || bad_ratio {
                    rec.revoked = true;
                    rec.version = rec.version.saturating_add(1);
                    rec.updated_at = now_secs;
                    pruned.push(rec.key.clone());
                }
            }
            let changed = !pruned.is_empty();
            Ok((pruned, changed))
        })
    }

    fn read(&self) -> io::Result<Document> {
        let path = self.dir.join(DOCUMENT);
        let file = match File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(Document {
                    schema_version: 1,
                    records: BTreeMap::new(),
                });
            }
            Err(e) => return Err(e),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > MAX_BYTES {
            return Err(invalid("用户记忆文件超过 1 MiB 上限"));
        }
        let doc: Document = serde_json::from_slice(&bytes).map_err(|e| invalid(&e.to_string()))?;
        if doc.schema_version != 1 {
            return Err(invalid("用户记忆版本不受支持"));
        }
        Ok(doc)
    }

    fn change<T>(&self, f: impl FnOnce(&mut Document) -> io::Result<(T, bool)>) -> io::Result<T> {
        fs::create_dir_all(&self.dir)?;
        let lock_path = self.dir.join(".lock");
        let lock = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)?;
        lock.lock()?;
        let mut doc = self.read()?;
        let (out, changed) = f(&mut doc)?;
        if changed {
            let bytes = serde_json::to_vec_pretty(&doc).map_err(|e| invalid(&e.to_string()))?;
            if bytes.len() > MAX_BYTES {
                return Err(invalid("用户记忆文件超过 1 MiB 上限"));
            }
            let dest = self.dir.join(DOCUMENT);
            let tmp = self.dir.join(format!(
                ".{DOCUMENT}.{}.tmp",
                std::process::id()
            ));
            fs::write(&tmp, &bytes)?;
            #[cfg(windows)]
            if dest.exists() {
                let _ = fs::remove_file(&dest);
            }
            fs::rename(&tmp, &dest)?;
        }
        let _ = lock.unlock();
        Ok(out)
    }
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x3040..=0x30FF | 0xAC00..=0xD7AF
    )
}

const BILINGUAL_SYNONYM_GROUPS: &[(&str, &[&str])] = &[
    ("syn:format", &["format", "formatting", "formatter", "biome", "prettier", "rustfmt", "dartfmt", "格式", "格式化", "排版"]),
    ("syn:lint", &["lint", "linter", "linting", "clippy", "eslint", "analyze", "check", "静态检查", "检查", "规范"]),
    ("syn:test", &["test", "tests", "testing", "unittest", "verify", "verification", "assert", "测试", "单测", "验证", "校验", "核验", "回归"]),
    ("syn:hash", &["hash", "sha256", "sha", "checksum", "digest", "hex", "哈希", "散列", "校验和"]),
    ("syn:truncate", &["truncate", "truncated", "prefix", "slice", "limit", "cap", "length", "截断", "前缀", "长度", "上限"]),
    ("syn:compact", &["compact", "compaction", "summary", "summarize", "recall", "archive", "压缩", "摘要", "总结", "召回", "归档"]),
    ("syn:proxy", &["proxy", "network", "fetch", "url", "search", "crawl", "代理", "联网", "抓取", "网页", "搜索"]),
    ("syn:concurrency", &["concurrency", "concurrent", "parallel", "async", "lock", "batch", "isolate", "并发", "并行", "异步", "批量"]),
    ("syn:evolve", &["evolve", "evolution", "skill", "draft", "promote", "rollback", "prune", "进化", "技能", "草案", "回滚", "淘汰"]),
    ("syn:cache", &["cache", "caching", "cached", "memo", "kv", "缓存"]),
    ("syn:auth", &["auth", "oauth", "token", "login", "credential", "key", "鉴权", "认证", "登录", "凭据", "密钥"]),
    ("syn:config", &["config", "configuration", "settings", "env", "option", "配置", "设置", "环境变量"]),
    ("syn:dep", &["dep", "deps", "dependency", "dependencies", "package", "crate", "pubspec", "cargo", "依赖", "包管理"]),
    ("syn:deploy", &["deploy", "release", "publish", "install", "stage", "build", "部署", "发布", "安装", "构建", "编译"]),
    ("syn:log", &["log", "logs", "logging", "trace", "audit", "日志", "追踪", "审计"]),
    ("syn:perf", &["perf", "performance", "memory", "ram", "latency", "ttft", "oom", "性能", "内存", "延迟", "优化"]),
    ("syn:db", &["db", "database", "sql", "sqlite", "storage", "jsonl", "数据库", "存储", "持久化"]),
    ("syn:api", &["api", "rpc", "ipc", "http", "protocol", "schema", "contract", "接口", "协议", "契约"]),
    ("syn:ui", &["ui", "ux", "desktop", "flutter", "widget", "preview", "sidebar", "前端", "界面", "桌面", "预览", "侧栏"]),
    ("syn:shell", &["shell", "bash", "pwsh", "powershell", "cmd", "terminal", "pty", "conpty", "终端", "命令", "命令行"]),
    ("syn:git", &["git", "commit", "branch", "diff", "version", "changelog", "版本", "提交", "分支"]),
    ("syn:error", &["error", "bug", "crash", "panic", "fail", "failure", "race", "错误", "崩溃", "故障", "竞态", "报错"]),
];

fn append_bilingual_synonyms(raw_lower: &str, tokens: &mut Vec<String>) {
    let mut added = std::collections::BTreeSet::new();
    for &(canon, terms) in BILINGUAL_SYNONYM_GROUPS {
        let hit = terms.iter().any(|&t| {
            if t.is_ascii() {
                tokens.iter().any(|tok| tok == t || tok.starts_with(t) && tok.len() <= t.len() + 3)
            } else {
                raw_lower.contains(t)
            }
        });
        if hit && added.insert(canon) {
            tokens.push(canon.to_owned());
        }
    }
}

/// 零依赖双语分词：英文/数字按词元切分，中日韩文字按字符 2-gram 切分（单字保底），并注入中英研发同义词锚点供 BM25 跨语检索。
pub fn tokenize_bilingual(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut ascii_buf = String::new();
    let mut cjk_run: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, out: &mut Vec<String>| {
        if !buf.is_empty() {
            out.push(std::mem::take(buf));
        }
    };
    let flush_cjk = |run: &mut Vec<char>, out: &mut Vec<String>| {
        if run.len() == 1 {
            out.push(run[0].to_string());
        } else if run.len() >= 2 {
            for w in run.windows(2) {
                let mut bg = String::with_capacity(8);
                bg.push(w[0]);
                bg.push(w[1]);
                out.push(bg);
            }
        }
        run.clear();
    };

    for ch in text.chars() {
        if is_cjk(ch) {
            flush_ascii(&mut ascii_buf, &mut tokens);
            cjk_run.push(ch);
        } else if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            flush_cjk(&mut cjk_run, &mut tokens);
            ascii_buf.push(ch.to_ascii_lowercase());
        } else {
            flush_ascii(&mut ascii_buf, &mut tokens);
            flush_cjk(&mut cjk_run, &mut tokens);
        }
    }
    flush_ascii(&mut ascii_buf, &mut tokens);
    flush_cjk(&mut cjk_run, &mut tokens);
    append_bilingual_synonyms(&text.to_lowercase(), &mut tokens);
    tokens
}

/// 纯 Rust Okapi BM25 排序（k1=1.2, b=0.75），零外部依赖、微秒级响应。
pub fn bm25_rank(docs: &[String], query_tokens: &[String]) -> Vec<f64> {
    let n = docs.len();
    if n == 0 || query_tokens.is_empty() {
        return vec![0.0; n];
    }
    let mut doc_terms: Vec<BTreeMap<String, usize>> = Vec::with_capacity(n);
    let mut doc_lens: Vec<usize> = Vec::with_capacity(n);
    let mut df: BTreeMap<String, usize> = BTreeMap::new();

    for doc in docs {
        let toks = tokenize_bilingual(doc);
        doc_lens.push(toks.len().max(1));
        let mut tf: BTreeMap<String, usize> = BTreeMap::new();
        for tok in toks {
            *tf.entry(tok).or_default() += 1;
        }
        for k in tf.keys() {
            *df.entry(k.clone()).or_default() += 1;
        }
        doc_terms.push(tf);
    }

    let avgdl = (doc_lens.iter().sum::<usize>() as f64 / n as f64).max(1.0);
    let k1 = 1.2;
    let b = 0.75;
    let mut uniq_q: Vec<&String> = Vec::new();
    for q in query_tokens {
        if !uniq_q.contains(&q) {
            uniq_q.push(q);
        }
    }

    let mut scores = vec![0.0f64; n];
    for (i, tf_map) in doc_terms.iter().enumerate() {
        let dl = doc_lens[i] as f64;
        let mut sum = 0.0;
        for q in &uniq_q {
            let tf = tf_map.get(*q).copied().unwrap_or(0) as f64;
            if tf <= 0.0 {
                continue;
            }
            let df_q = df.get(*q).copied().unwrap_or(0) as f64;
            let idf = (((n as f64) - df_q + 0.5) / (df_q + 0.5) + 1.0).ln();
            let numer = tf * (k1 + 1.0);
            let denom = tf + k1 * (1.0 - b + b * dl / avgdl);
            sum += idf * (numer / denom);
        }
        scores[i] = sum;
    }
    scores
}

fn has_negation_polarity(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    const NEGATIONS: &[&str] = &[
        "不要",
        "禁止",
        "严禁",
        "避免",
        "不再",
        "切勿",
        "拒绝",
        "不采用",
        "不使用",
        "不用",
        "never",
        "do not",
        "don't",
        "avoid",
        "forbid",
        "no longer",
        "disable",
    ];
    NEGATIONS.iter().any(|n| lower.contains(n))
}

fn has_override_cue(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    const OVERRIDES: &[&str] = &[
        "改为",
        "改用",
        "换成",
        "替换为",
        "切换为",
        "instead of",
        "switch to",
        "replace with",
    ];
    OVERRIDES.iter().any(|c| lower.contains(c))
}

fn is_polarity_noise(tok: &str) -> bool {
    matches!(
        tok,
        "不要"
            | "禁止"
            | "严禁"
            | "避免"
            | "不再"
            | "切勿"
            | "拒绝"
            | "不用"
            | "使用"
            | "改为"
            | "改用"
            | "换成"
            | "never"
            | "do"
            | "not"
            | "don"
            | "avoid"
            | "forbid"
            | "no"
            | "longer"
            | "instead"
            | "of"
            | "use"
            | "always"
    )
}

fn full_token_set(text: &str) -> std::collections::BTreeSet<String> {
    tokenize_bilingual(text).into_iter().collect()
}

fn topic_token_set(value: &str, tags: &[String]) -> std::collections::BTreeSet<String> {
    let mut set: std::collections::BTreeSet<String> = tokenize_bilingual(value)
        .into_iter()
        .filter(|t| !is_polarity_noise(t))
        .collect();
    for tag in tags {
        for tok in tokenize_bilingual(tag) {
            if !is_polarity_noise(&tok) {
                set.insert(tok);
            }
        }
    }
    set
}

fn set_jaccard(
    a: &std::collections::BTreeSet<String>,
    b: &std::collections::BTreeSet<String>,
) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    if union == 0.0 { 0.0 } else { inter / union }
}

fn validate_key(key: &str) -> io::Result<()> {
    if key.is_empty()
        || key.len() > 64
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err(invalid("key 需为 1–64 位字母/数字/-/_/./:"));
    }
    Ok(())
}

fn next_version(current: Option<&UserMemoryRecord>, expected: Option<u64>) -> io::Result<u64> {
    match (current.map(|r| r.version), expected) {
        (None, None) => Ok(1),
        (Some(v), Some(e)) if v == e => Ok(v.saturating_add(1)),
        (actual, exp) => Err(invalid(&format!(
            "用户记忆版本冲突：当前 {actual:?}，期望 {exp:?}"
        ))),
    }
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg.to_owned())
}
