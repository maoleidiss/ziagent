//! 全工作区模型供应、用量增量统计、单价配置与本地日历辅助。
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use memchr::memmem::Finder;
use serde::{Deserialize, Serialize};
use ziagent_provider::{ModelConfig, PricingConfig};

mod workspaces;

pub use workspaces::{known_chat_workspaces, record_known_workspace};
use workspaces::load_known_workspaces;


mod scanner;
mod time_pricing;

pub use scanner::DayModelBucket;
pub use time_pricing::{
    LocalDateTime, ModelPricingRule, civil_from_days, days_from_civil, delete_model_pricing,
    delete_model_pricing_at, list_model_pricing, list_model_pricing_at, local_parts_from_ms,
    ms_from_local_parts, now_ms, upsert_model_pricing, upsert_model_pricing_at,
    weekday_mon0_from_days, ymd_from_days,
};
use scanner::*;
use time_pricing::*;


#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionUsageSort {
    #[default]
    TokensDesc,
    RecentDesc,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UsageQuery {
    #[serde(default)]
    pub days: Option<u32>,
    #[serde(default)]
    pub workspace: Option<PathBuf>,
    #[serde(default)]
    pub sort: SessionUsageSort,
    #[serde(default)]
    pub force_refresh: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CurrencyTotal {
    pub currency: String,
    pub amount: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UsageSummary {
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub cache_creation_tokens: u64,
    pub reasoning_tokens: u64,
    pub cache_hit_percent: f64,
    pub total_calls: u64,
    pub error_calls: u64,
    pub active_days: u64,
    pub streak_days: u64,
    pub daily_avg_tokens: u64,
    pub total_sessions: usize,
    pub priced_calls: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub costs: Vec<CurrencyTotal>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProviderSupplyStat {
    pub id: String,
    pub protocol: String,
    pub endpoint_host: String,
    pub has_key: bool,
    pub is_default: bool,
    pub configured_models: Vec<String>,
    pub calls: u64,
    pub error_calls: u64,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub cache_creation_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub cache_hit_percent: f64,
    pub avg_ttft_ms: Option<u64>,
    pub share_percent: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub costs: Vec<CurrencyTotal>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModelUsageStat {
    pub model: String,
    pub catalog_id: String,
    pub provider: String,
    pub protocol: String,
    pub configured: bool,
    pub calls: u64,
    pub error_calls: u64,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub cache_creation_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    pub cache_hit_percent: f64,
    pub avg_ttft_ms: Option<u64>,
    pub share_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<ModelPricingRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DailyUsagePoint {
    pub date: String,
    pub weekday_mon0: u8,
    pub calls: u64,
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub token_level: u8,
    pub call_level: u8,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModelDaySlice {
    pub model: String,
    pub provider: String,
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub calls: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DailyModelUsagePoint {
    pub date: String,
    pub total_tokens: u64,
    pub calls: u64,
    pub models: Vec<ModelDaySlice>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SessionModelShare {
    pub model: String,
    pub provider: String,
    pub tokens: u64,
    pub calls: u64,
    pub percent: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SessionUsageItem {
    pub session_id: String,
    pub name: String,
    pub title: String,
    pub workspace: String,
    pub session_dir: String,
    pub kind: String,
    pub calls: u64,
    pub last_active_ms: u64,
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub share_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    pub models: Vec<SessionModelShare>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UsageReport {
    pub generated_at_ms: u64,
    pub default_model: String,
    pub summary: UsageSummary,
    pub providers: Vec<ProviderSupplyStat>,
    pub models: Vec<ModelUsageStat>,
    pub heatmap: Vec<DailyUsagePoint>,
    pub daily_series: Vec<DailyModelUsagePoint>,
    pub sessions: Vec<SessionUsageItem>,
    pub pricing_rules: Vec<ModelPricingRule>,
}

fn endpoint_host(base_url: &str) -> String {
    url::Url::parse(base_url)
        .ok()
        .map(|u| match (u.host_str(), u.port()) {
            (Some(h), Some(p)) => format!("{h}:{p}"),
            (Some(h), None) => h.to_owned(),
            _ => base_url.to_owned(),
        })
        .unwrap_or_else(|| base_url.to_owned())
}

fn level_from_max(value: u64, max_val: u64) -> u8 {
    if value == 0 || max_val == 0 {
        return 0;
    }
    let ratio = value as f64 / max_val as f64;
    if ratio <= 0.25 {
        1
    } else if ratio <= 0.50 {
        2
    } else if ratio <= 0.75 {
        3
    } else {
        4
    }
}

fn usage_cache_lock() -> &'static Mutex<(u64, UsageIndexFile)> {
    static CACHE: OnceLock<Mutex<(u64, UsageIndexFile)>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let loaded = ziagent_home()
            .and_then(|h| fs::read(h.join("local/usage_cache_v1.json")).ok())
            .and_then(|b| serde_json::from_slice::<UsageIndexFile>(&b).ok())
            .filter(|f| f.version == 1)
            .unwrap_or(UsageIndexFile {
                version: 1,
                sessions: BTreeMap::new(),
            });
        Mutex::new((0, loaded))
    })
}

pub fn invalidate_usage_cache() {
    if let Ok(mut guard) = usage_cache_lock().lock() {
        guard.0 = 0;
    }
}

pub fn compute_usage_report(
    config: Option<&ModelConfig>,
    extra_workspaces: &[PathBuf],
    query: &UsageQuery,
) -> Result<UsageReport, String> {
    compute_usage_report_inner(None, config, extra_workspaces, query)
}

pub fn compute_usage_report_at(
    home: &Path,
    config: Option<&ModelConfig>,
    extra_workspaces: &[PathBuf],
    query: &UsageQuery,
) -> Result<UsageReport, String> {
    compute_usage_report_inner(Some(home), config, extra_workspaces, query)
}

fn pct_1dp(part: u64, total: u64) -> f64 {
    if total > 0 {
        (1000.0 * part as f64 / total as f64).round() / 10.0
    } else {
        0.0
    }
}

fn scan_sessions_into_index(
    index: &mut UsageIndexFile,
    discovered: &[DiscoveredSession],
    prune_missing: bool,
) -> bool {
    let mut dirty = false;
    let mut live_keys = prune_missing.then(|| HashSet::with_capacity(discovered.len()));
    for disc in discovered {
        let key = strip_win_unc(&disc.session_dir);
        if let Some(ref mut live) = live_keys {
            live.insert(key.clone());
        }
        let prev = index.sessions.get(&key).cloned();
        let prev_marker = prev.as_ref().map(|p| (p.file_len, p.modified_ms, p.scanned_offset));
        if let Some(updated) = scan_session_incremental(disc, prev) {
            let next_marker = (updated.file_len, updated.modified_ms, updated.scanned_offset);
            if prev_marker != Some(next_marker) {
                dirty = true;
            }
            index.sessions.insert(key, updated);
        }
    }
    if let Some(live) = live_keys {
        let before = index.sessions.len();
        index.sessions.retain(|k, _| {
            live.contains(k) || Path::new(k).join("logs/session.jsonl").is_file()
        });
        if index.sessions.len() != before {
            dirty = true;
        }
    }
    dirty
}

fn compute_usage_report_inner(
    home_override: Option<&Path>,
    config: Option<&ModelConfig>,
    extra_workspaces: &[PathBuf],
    query: &UsageQuery,
) -> Result<UsageReport, String> {
    let now = now_ms();
    let default_home = ziagent_home();
    let active_home = home_override.or(default_home.as_deref());
    let user_rules = list_model_pricing_at(active_home).unwrap_or_default();

    // 1. 增量刷新缓存（5 秒内同进程无强制刷新可跳过全目录 stat）
    let cached_sessions: Vec<CachedSessionUsage> = if let Some(test_home) = home_override {
        let cache_path = test_home.join("local/usage_cache_v1.json");
        let mut index = fs::read(&cache_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<UsageIndexFile>(&b).ok())
            .filter(|f| f.version == 1)
            .unwrap_or(UsageIndexFile {
                version: 1,
                sessions: BTreeMap::new(),
            });
        let discovered = discover_all_sessions(Some(test_home), extra_workspaces, false);
        if scan_sessions_into_index(&mut index, &discovered, false) {
            let _ = atomic_write_json(&cache_path, &index);
        }
        index.sessions.into_values().collect()
    } else {
        let mut guard = usage_cache_lock()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if query.force_refresh || guard.0 == 0 || now.saturating_sub(guard.0) >= 5_000 {
            let discovered = discover_all_sessions(active_home, extra_workspaces, true);
            let dirty = scan_sessions_into_index(&mut guard.1, &discovered, true);
            guard.0 = now;
            if dirty && let Some(home) = active_home {
                let _ = atomic_write_json(&home.join("local/usage_cache_v1.json"), &guard.1);
            }
        }
        guard.1.sessions.values().cloned().collect()
    };

    // 2. 构建当前供应目录映射
    let mut resolved_models: BTreeMap<String, ModelConfig> = BTreeMap::new();
    let mut model_to_provider: HashMap<String, String> = HashMap::new();
    let mut model_to_catalog: HashMap<String, String> = HashMap::new();
    let mut config_prices: HashMap<(String, String), &PricingConfig> = HashMap::new();
    let mut provider_stats: BTreeMap<String, ProviderSupplyStat> = BTreeMap::new();
    let mut default_model = String::new();
    let mut default_provider = String::new();

    if let Some(cfg) = config {
        default_model = cfg
            .model
            .strip_prefix("configured/")
            .unwrap_or(&cfg.model)
            .to_owned();
        if let Ok(resolved) = cfg.resolved_models() {
            resolved_models = resolved;
        }
        if cfg.providers.is_empty() {
            let pid = "default".to_owned();
            default_provider = pid.clone();
            provider_stats.insert(
                pid.clone(),
                ProviderSupplyStat {
                    id: pid.clone(),
                    protocol: cfg.protocol.api().to_owned(),
                    endpoint_host: endpoint_host(&cfg.base_url),
                    has_key: cfg.has_api_key(),
                    is_default: true,
                    configured_models: vec![default_model.clone()],
                    ..Default::default()
                },
            );
            model_to_provider.insert(default_model.to_ascii_lowercase(), pid.clone());
            model_to_catalog.insert(default_model.to_ascii_lowercase(), default_model.clone());
            if let Some(ref p) = cfg.pricing {
                config_prices.insert((pid.to_ascii_lowercase(), default_model.to_ascii_lowercase()), p);
                config_prices.insert((String::new(), default_model.to_ascii_lowercase()), p);
            }
        } else {
            default_provider = cfg
                .models
                .get(&default_model)
                .map(|e| e.provider.clone())
                .unwrap_or_default();
            for (pid, pcfg) in &cfg.providers {
                let sample = resolved_models
                    .iter()
                    .find(|(cid, _)| {
                        cfg.models.get(*cid).is_some_and(|e| &e.provider == pid)
                    })
                    .map(|(_, m)| m);
                let has_key = sample
                    .map(ModelConfig::has_api_key)
                    .unwrap_or_else(|| cfg.has_api_key());
                let mut models_for_p = Vec::new();
                for (cid, entry) in &cfg.models {
                    if &entry.provider == pid {
                        models_for_p.push(cid.clone());
                        model_to_provider.insert(cid.to_ascii_lowercase(), pid.clone());
                        model_to_catalog.insert(cid.to_ascii_lowercase(), cid.clone());
                        if let Some(ref wire) = entry.model {
                            model_to_provider
                                .entry(wire.to_ascii_lowercase())
                                .or_insert_with(|| pid.clone());
                            model_to_catalog
                                .entry(wire.to_ascii_lowercase())
                                .or_insert_with(|| cid.clone());
                        }
                        if let Some(ref p) = entry.pricing.as_ref().or(cfg.pricing.as_ref()) {
                            config_prices.insert((pid.to_ascii_lowercase(), cid.to_ascii_lowercase()), p);
                            config_prices.insert((String::new(), cid.to_ascii_lowercase()), p);
                            if let Some(ref wire) = entry.model {
                                config_prices.insert((pid.to_ascii_lowercase(), wire.to_ascii_lowercase()), p);
                                config_prices.insert((String::new(), wire.to_ascii_lowercase()), p);
                            }
                        }
                    }
                }
                models_for_p.sort();
                provider_stats.insert(
                    pid.clone(),
                    ProviderSupplyStat {
                        id: pid.clone(),
                        protocol: pcfg.protocol.api().to_owned(),
                        endpoint_host: endpoint_host(&pcfg.base_url),
                        has_key,
                        is_default: *pid == default_provider,
                        configured_models: models_for_p,
                        ..Default::default()
                    },
                );
            }
        }
    }

    let resolve_prov_model = |b: &DayModelBucket| -> (String, String, String) {
        let cat_clean = b
            .catalog_id
            .strip_prefix("configured/")
            .unwrap_or(&b.catalog_id);
        let mod_clean = b.model.strip_prefix("configured/").unwrap_or(&b.model);
        let prov = model_to_provider
            .get(&cat_clean.to_ascii_lowercase())
            .or_else(|| model_to_provider.get(&mod_clean.to_ascii_lowercase()))
            .cloned()
            .unwrap_or_else(|| {
                if !b.protocol.is_empty() {
                    b.protocol.clone()
                } else {
                    "external".to_owned()
                }
            });
        let catalog = if !cat_clean.is_empty() {
            cat_clean.to_owned()
        } else {
            model_to_catalog
                .get(&mod_clean.to_ascii_lowercase())
                .cloned()
                .unwrap_or_else(|| mod_clean.to_owned())
        };
        let display_model = if !mod_clean.is_empty() && mod_clean != "unknown" {
            mod_clean.to_owned()
        } else if !catalog.is_empty() {
            catalog.clone()
        } else {
            "unknown".to_owned()
        };
        (prov, catalog, display_model)
    };

    // 3. 过滤工作区并聚合全局 / 热力图 / 趋势 / 会话 / 供应商 / 模型
    let ws_filter = query
        .workspace
        .as_ref()
        .map(|p| strip_win_unc(&fs::canonicalize(p).unwrap_or_else(|_| p.clone())));
    let today = local_parts_from_ms(now);
    let today_days = today.days_since_epoch();
    let window_days = i64::from(query.days.unwrap_or(365).clamp(1, 730));
    let min_window_day = today_days - window_days + 1;

    let mut summary = UsageSummary::default();
    let mut active_dates: BTreeSet<String> = BTreeSet::new();
    let mut cost_by_cur: BTreeMap<String, f64> = BTreeMap::new();
    let mut provider_costs: HashMap<String, BTreeMap<String, f64>> = HashMap::new();
    let mut provider_ttft: HashMap<String, (u64, u64)> = HashMap::new();
    let mut model_acc: BTreeMap<(String, String), (ModelUsageStat, u64, u64)> = BTreeMap::new();
    let mut day_totals: HashMap<String, (u64, u64, u64, u64, u64)> = HashMap::new();
    let mut day_model_acc: BTreeMap<String, BTreeMap<(String, String), ModelDaySlice>> = BTreeMap::new();
    let mut session_items: Vec<SessionUsageItem> = Vec::new();

    // 预填充已配置的模型到模型目录统计，即便尚未调用也支持直接配置单价
    for (cid, mc) in &resolved_models {
        let pid = config
            .and_then(|c| c.models.get(cid))
            .map(|e| e.provider.clone())
            .unwrap_or_else(|| "default".to_owned());
        let key = (pid.clone(), cid.clone());
        let matched_rule = match_pricing(&mc.model, cid, &pid, &user_rules, &config_prices)
            .map(|rp| rp.to_rule(cid.clone(), pid.clone()));
        model_acc.entry(key).or_insert_with(|| {
            (
                ModelUsageStat {
                    model: mc.model.clone(),
                    catalog_id: cid.clone(),
                    provider: pid,
                    protocol: mc.protocol.api().to_owned(),
                    configured: true,
                    pricing: matched_rule,
                    ..Default::default()
                },
                0,
                0,
            )
        });
    }

    for sess in &cached_sessions {
        if let Some(ref wf) = ws_filter
            && !sess.workspace.eq_ignore_ascii_case(wf)
        {
            continue;
        }
        let mut s_calls = 0u64;
        let mut s_total = 0u64;
        let mut s_in = 0u64;
        let mut s_out = 0u64;
        let mut s_cached = 0u64;
        let mut s_cost = 0.0f64;
        let mut s_has_cost = false;
        let mut s_currency: Option<String> = None;
        let mut s_models: HashMap<(String, String), (u64, u64)> = HashMap::new();

        for b in &sess.buckets {
            if b.calls == 0 {
                continue;
            }
            // 热力图始终纳入近 375 天全部日期；其余 KPI/趋势/会话按 window_days 统计
            let d_days = b
                .date
                .split('-')
                .collect::<Vec<_>>()
                .try_into()
                .ok()
                .and_then(|[y, m, d]: [&str; 3]| {
                    Some(days_from_civil(
                        y.parse().ok()?,
                        m.parse().ok()?,
                        d.parse().ok()?,
                    ))
                })
                .unwrap_or(today_days);

            let (prov, catalog, display_model) = resolve_prov_model(b);
            let canonical_name = if !catalog.is_empty() {
                catalog.clone()
            } else {
                display_model.clone()
            };

            if d_days >= today_days - 375 {
                let dt = day_totals.entry(b.date.clone()).or_default();
                dt.0 = dt.0.saturating_add(b.calls);
                dt.1 = dt.1.saturating_add(b.total_tokens);
                dt.2 = dt.2.saturating_add(b.input_tokens);
                dt.3 = dt.3.saturating_add(b.output_tokens);
                dt.4 = dt.4.saturating_add(b.cached_tokens);
            }

            if d_days < min_window_day || d_days > today_days {
                continue;
            }

            macro_rules! acc_tokens {
                ($dst:expr, $calls_field:ident, $b:expr) => {{
                    $dst.$calls_field = $dst.$calls_field.saturating_add($b.calls);
                    $dst.error_calls = $dst.error_calls.saturating_add($b.error_calls);
                    $dst.input_tokens = $dst.input_tokens.saturating_add($b.input_tokens);
                    $dst.cached_tokens = $dst.cached_tokens.saturating_add($b.cached_tokens);
                    $dst.cache_creation_tokens =
                        $dst.cache_creation_tokens.saturating_add($b.cache_creation_tokens);
                    $dst.output_tokens = $dst.output_tokens.saturating_add($b.output_tokens);
                    $dst.total_tokens = $dst.total_tokens.saturating_add($b.total_tokens);
                }};
            }

            active_dates.insert(b.date.clone());
            acc_tokens!(summary, total_calls, b);
            summary.reasoning_tokens = summary.reasoning_tokens.saturating_add(b.reasoning_tokens);

            let matched_price =
                match_pricing(&display_model, &catalog, &prov, &user_rules, &config_prices);
            let call_cost = matched_price.as_ref().map(|rp| {
                let c = bucket_cost(b, rp);
                summary.priced_calls = summary.priced_calls.saturating_add(b.calls);
                *cost_by_cur.entry(rp.currency.clone()).or_default() += c;
                *provider_costs
                    .entry(prov.clone())
                    .or_default()
                    .entry(rp.currency.clone())
                    .or_default() += c;
                (rp.currency.clone(), c)
            });

            // 供应商统计
            let ps = provider_stats
                .entry(prov.clone())
                .or_insert_with(|| ProviderSupplyStat {
                    id: prov.clone(),
                    protocol: b.protocol.clone(),
                    is_default: prov == default_provider,
                    ..Default::default()
                });
            if ps.protocol.is_empty() && !b.protocol.is_empty() {
                ps.protocol = b.protocol.clone();
            }
            acc_tokens!(ps, calls, b);
            if b.ttft_count > 0 {
                let pt = provider_ttft.entry(prov.clone()).or_default();
                pt.0 = pt.0.saturating_add(b.ttft_sum_ms);
                pt.1 = pt.1.saturating_add(b.ttft_count);
            }

            // 模型统计
            let (ms, m_ttft_sum, m_ttft_cnt) = model_acc
                .entry((prov.clone(), canonical_name.clone()))
                .or_insert_with(|| {
                    (
                        ModelUsageStat {
                            model: display_model.clone(),
                            catalog_id: catalog.clone(),
                            provider: prov.clone(),
                            protocol: b.protocol.clone(),
                            configured: resolved_models.contains_key(&catalog),
                            pricing: matched_price
                                .as_ref()
                                .map(|rp| rp.to_rule(canonical_name.clone(), prov.clone())),
                            ..Default::default()
                        },
                        0,
                        0,
                    )
                });
            acc_tokens!(ms, calls, b);
            ms.reasoning_tokens = ms.reasoning_tokens.saturating_add(b.reasoning_tokens);
            *m_ttft_sum = m_ttft_sum.saturating_add(b.ttft_sum_ms);
            *m_ttft_cnt = m_ttft_cnt.saturating_add(b.ttft_count);
            if let Some((ref cur, c)) = call_cost {
                ms.cost = Some(ms.cost.unwrap_or(0.0) + c);
                ms.currency = Some(cur.clone());
            }

            // 日趋势堆叠
            let dm = day_model_acc
                .entry(b.date.clone())
                .or_default()
                .entry((prov.clone(), canonical_name.clone()))
                .or_insert_with(|| ModelDaySlice {
                    model: canonical_name.clone(),
                    provider: prov.clone(),
                    ..Default::default()
                });
            dm.total_tokens = dm.total_tokens.saturating_add(b.total_tokens);
            dm.input_tokens = dm.input_tokens.saturating_add(b.input_tokens);
            dm.output_tokens = dm.output_tokens.saturating_add(b.output_tokens);
            dm.cached_tokens = dm.cached_tokens.saturating_add(b.cached_tokens);
            dm.calls = dm.calls.saturating_add(b.calls);
            if let Some((ref cur, c)) = call_cost {
                dm.cost = Some(dm.cost.unwrap_or(0.0) + c);
                dm.currency = Some(cur.clone());
            }

            // 会话汇总
            s_calls = s_calls.saturating_add(b.calls);
            s_total = s_total.saturating_add(b.total_tokens);
            s_in = s_in.saturating_add(b.input_tokens);
            s_out = s_out.saturating_add(b.output_tokens);
            s_cached = s_cached.saturating_add(b.cached_tokens);
            if let Some((cur, c)) = call_cost {
                s_has_cost = true;
                s_cost += c;
                s_currency.get_or_insert(cur);
            }
            let sm = s_models.entry((prov, canonical_name)).or_default();
            sm.0 = sm.0.saturating_add(b.total_tokens);
            sm.1 = sm.1.saturating_add(b.calls);
        }

        if s_calls > 0 {
            let mut models_vec: Vec<SessionModelShare> = s_models
                .into_iter()
                .map(|((provider, model), (tokens, calls))| SessionModelShare {
                    model,
                    provider,
                    tokens,
                    calls,
                    percent: pct_1dp(tokens, s_total),
                })
                .collect();
            models_vec.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| b.calls.cmp(&a.calls)));
            session_items.push(SessionUsageItem {
                session_id: sess.session_id.clone(),
                name: sess.name.clone(),
                title: if sess.title.is_empty() {
                    sess.name.clone()
                } else {
                    sess.title.clone()
                },
                workspace: sess.workspace.clone(),
                session_dir: sess.session_dir.clone(),
                kind: sess.kind.clone(),
                calls: s_calls,
                last_active_ms: sess.last_active_ms,
                total_tokens: s_total,
                input_tokens: s_in,
                output_tokens: s_out,
                cached_tokens: s_cached,
                share_percent: 0.0,
                cost: s_has_cost.then_some(s_cost),
                currency: s_currency,
                models: models_vec,
            });
        }
    }

    summary.active_days = active_dates.len() as u64;
    summary.cache_hit_percent = pct_1dp(summary.cached_tokens, summary.input_tokens);
    summary.daily_avg_tokens = if summary.active_days > 0 {
        summary.total_tokens / summary.active_days
    } else {
        0
    };
    summary.total_sessions = session_items.len();
    summary.costs = cost_by_cur
        .into_iter()
        .map(|(currency, amount)| CurrencyTotal { currency, amount })
        .collect();

    // 计算连续活跃天数（从今天或昨天起逆推）
    let mut streak = 0u64;
    let mut cursor = if day_totals
        .get(&ymd_from_days(today_days))
        .is_some_and(|d| d.0 > 0)
    {
        today_days
    } else if day_totals
        .get(&ymd_from_days(today_days - 1))
        .is_some_and(|d| d.0 > 0)
    {
        today_days - 1
    } else {
        i64::MIN
    };
    while cursor != i64::MIN {
        if day_totals
            .get(&ymd_from_days(cursor))
            .is_some_and(|d| d.0 > 0)
        {
            streak += 1;
            cursor -= 1;
        } else {
            break;
        }
    }
    summary.streak_days = streak;

    // 4. 补全 53 周热力图（周一对齐到今天）
    let heatmap_start = today_days - 52 * 7 - i64::from(today.weekday_mon0);
    let mut max_day_tokens = 0u64;
    let mut max_day_calls = 0u64;
    for d in heatmap_start..=today_days {
        let key = ymd_from_days(d);
        if let Some(&(calls, tok, _, _, _)) = day_totals.get(&key) {
            max_day_tokens = max_day_tokens.max(tok);
            max_day_calls = max_day_calls.max(calls);
        }
    }
    let mut heatmap = Vec::with_capacity((today_days - heatmap_start + 1) as usize);
    for d in heatmap_start..=today_days {
        let date = ymd_from_days(d);
        let (calls, total_tokens, input_tokens, output_tokens, cached_tokens) =
            day_totals.get(&date).copied().unwrap_or_default();
        heatmap.push(DailyUsagePoint {
            date,
            weekday_mon0: weekday_mon0_from_days(d),
            calls,
            total_tokens,
            input_tokens,
            output_tokens,
            cached_tokens,
            token_level: level_from_max(total_tokens, max_day_tokens),
            call_level: level_from_max(calls, max_day_calls),
        });
    }

    // 5. 补全每日模型趋势序列（近 window_days 天每日均有一条记录，方便前端直接滑窗渲染）
    let mut daily_series = Vec::with_capacity(window_days as usize);
    for d in min_window_day..=today_days {
        let date = ymd_from_days(d);
        let mut models_vec: Vec<ModelDaySlice> = day_model_acc
            .remove(&date)
            .map(|m| m.into_values().collect())
            .unwrap_or_default();
        models_vec.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens));
        let total_tokens = models_vec.iter().map(|m| m.total_tokens).sum();
        let calls = models_vec.iter().map(|m| m.calls).sum();
        daily_series.push(DailyModelUsagePoint {
            date,
            total_tokens,
            calls,
            models: models_vec,
        });
    }

    // 6. 完善供应商、模型与会话占比及排序
    let mut providers: Vec<ProviderSupplyStat> = provider_stats.into_values().collect();
    for p in &mut providers {
        p.cache_hit_percent = pct_1dp(p.cached_tokens, p.input_tokens);
        p.share_percent = pct_1dp(p.total_tokens, summary.total_tokens);
        if let Some((sum, cnt)) = provider_ttft.get(&p.id)
            && *cnt > 0
        {
            p.avg_ttft_ms = Some(sum / cnt);
        }
        if let Some(cm) = provider_costs.remove(&p.id) {
            p.costs = cm
                .into_iter()
                .map(|(currency, amount)| CurrencyTotal { currency, amount })
                .collect();
        }
    }
    providers.sort_by(|a, b| {
        b.is_default
            .cmp(&a.is_default)
            .then_with(|| b.total_tokens.cmp(&a.total_tokens))
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut models: Vec<ModelUsageStat> = model_acc
        .into_values()
        .map(|(mut m, ttft_sum, ttft_cnt)| {
            m.cache_hit_percent = pct_1dp(m.cached_tokens, m.input_tokens);
            m.avg_ttft_ms = (ttft_cnt > 0).then(|| ttft_sum / ttft_cnt);
            m.share_percent = pct_1dp(m.total_tokens, summary.total_tokens);
            m
        })
        .collect();
    models.sort_by(|a, b| {
        b.total_tokens
            .cmp(&a.total_tokens)
            .then_with(|| b.configured.cmp(&a.configured))
            .then_with(|| a.catalog_id.cmp(&b.catalog_id))
    });

    for s in &mut session_items {
        s.share_percent = pct_1dp(s.total_tokens, summary.total_tokens);
    }
    match query.sort {
        SessionUsageSort::TokensDesc => session_items.sort_by(|a, b| {
            b.total_tokens
                .cmp(&a.total_tokens)
                .then_with(|| b.last_active_ms.cmp(&a.last_active_ms))
        }),
        SessionUsageSort::RecentDesc => session_items.sort_by(|a, b| {
            b.last_active_ms
                .cmp(&a.last_active_ms)
                .then_with(|| b.total_tokens.cmp(&a.total_tokens))
        }),
    }

    Ok(UsageReport {
        generated_at_ms: now,
        default_model,
        summary,
        providers,
        models,
        heatmap,
        daily_series,
        sessions: session_items,
        pricing_rules: user_rules,
    })
}

pub fn format_usage_summary(report: &UsageReport) -> String {
    let s = &report.summary;
    let mut lines = vec![format!(
        "模型用量总览：总计 {} tokens（入 {} · 出 {}）· 缓存命中 {:.1}%（{}）· 调用 {} 次 · 活跃 {} 天 · 连续 {} 天",
        s.total_tokens,
        s.input_tokens,
        s.output_tokens,
        s.cache_hit_percent,
        s.cached_tokens,
        s.total_calls,
        s.active_days,
        s.streak_days,
    )];
    if !s.costs.is_empty() {
        let cost_str: Vec<String> = s
            .costs
            .iter()
            .map(|c| format!("{} {:.4}", c.currency, c.amount))
            .collect();
        lines.push(format!(
            "已配置单价估算费用（覆盖 {}/{} 次调用）：{}",
            s.priced_calls,
            s.total_calls,
            cost_str.join(" · ")
        ));
    }
    if !report.providers.is_empty() {
        lines.push("供应商统计：".into());
        for p in &report.providers {
            lines.push(format!(
                "  - {} [{}] {}：{} 次调用 · {} tokens · 命中 {:.1}%",
                p.id,
                p.protocol,
                if p.has_key { "已就绪" } else { "缺凭据" },
                p.calls,
                p.total_tokens,
                p.cache_hit_percent
            ));
        }
    }
    lines.join("\n")
}
