//! 本地日历换算、JSON 原子落盘与模型单价规则匹配。
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub weekday_mon0: u8, // 0 = Mon .. 6 = Sun
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl LocalDateTime {
    pub fn ymd(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    pub fn days_since_epoch(self) -> i64 {
        days_from_civil(self.year, self.month, self.day)
    }
}

pub fn days_from_civil(y: i32, m: u8, d: u8) -> i64 {
    let y = i64::from(y) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let d = i64::from(d);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn civil_from_days(z: i64) -> (i32, u8, u8) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    ((y + i64::from(m <= 2)) as i32, m as u8, d as u8)
}

pub fn weekday_mon0_from_days(days: i64) -> u8 {
    // 1970-01-01 was Thursday (3 in Mon=0..Sun=6).
    (days + 3).rem_euclid(7) as u8
}

pub fn ymd_from_days(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(windows)]
mod win_time {
    use super::*;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub(super) struct SystemTime {
        pub w_year: u16,
        pub w_month: u16,
        pub w_day_of_week: u16,
        pub w_day: u16,
        pub w_hour: u16,
        pub w_minute: u16,
        pub w_second: u16,
        pub w_milliseconds: u16,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub(super) struct FileTime {
        pub dw_low_date_time: u32,
        pub dw_high_date_time: u32,
    }

    const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;

    unsafe extern "system" {
        fn FileTimeToSystemTime(ft: *const FileTime, st: *mut SystemTime) -> i32;
        fn SystemTimeToFileTime(st: *const SystemTime, ft: *mut FileTime) -> i32;
        fn SystemTimeToTzSpecificLocalTime(
            tz: *const core::ffi::c_void,
            utc: *const SystemTime,
            local: *mut SystemTime,
        ) -> i32;
        fn TzSpecificLocalTimeToSystemTime(
            tz: *const core::ffi::c_void,
            local: *const SystemTime,
            utc: *mut SystemTime,
        ) -> i32;
    }

    pub(super) fn local_from_ms(epoch_ms: u64) -> LocalDateTime {
        let ticks = epoch_ms.saturating_mul(10_000).saturating_add(EPOCH_DIFF_100NS);
        let ft = FileTime {
            dw_low_date_time: ticks as u32,
            dw_high_date_time: (ticks >> 32) as u32,
        };
        let mut utc = SystemTime::default();
        let mut local = SystemTime::default();
        // SAFETY: Valid pointers to stack-allocated Win32 structs.
        let ok = unsafe {
            FileTimeToSystemTime(&ft, &mut utc) != 0
                && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0
        };
        if !ok {
            return utc_parts_from_ms(epoch_ms);
        }
        let dow_mon0 = ((local.w_day_of_week + 6) % 7) as u8;
        LocalDateTime {
            year: i32::from(local.w_year),
            month: local.w_month as u8,
            day: local.w_day as u8,
            weekday_mon0: dow_mon0,
            hour: local.w_hour as u8,
            minute: local.w_minute as u8,
            second: local.w_second as u8,
        }
    }

    pub(super) fn ms_from_local(
        year: i32,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
        second: u8,
    ) -> Option<u64> {
        let local = SystemTime {
            w_year: u16::try_from(year).ok()?,
            w_month: u16::from(month),
            w_day_of_week: 0,
            w_day: u16::from(day),
            w_hour: u16::from(hour),
            w_minute: u16::from(minute),
            w_second: u16::from(second),
            w_milliseconds: 0,
        };
        let mut utc = SystemTime::default();
        let mut ft = FileTime::default();
        // SAFETY: Valid pointers to stack-allocated Win32 structs.
        let ok = unsafe {
            TzSpecificLocalTimeToSystemTime(std::ptr::null(), &local, &mut utc) != 0
                && SystemTimeToFileTime(&utc, &mut ft) != 0
        };
        if !ok {
            return None;
        }
        let ticks = (u64::from(ft.dw_high_date_time) << 32) | u64::from(ft.dw_low_date_time);
        ticks.checked_sub(EPOCH_DIFF_100NS).map(|t| t / 10_000)
    }
}

pub(super) fn utc_parts_from_ms(epoch_ms: u64) -> LocalDateTime {
    let secs = (epoch_ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    LocalDateTime {
        year,
        month,
        day,
        weekday_mon0: weekday_mon0_from_days(days),
        hour: (rem / 3600) as u8,
        minute: ((rem % 3600) / 60) as u8,
        second: (rem % 60) as u8,
    }
}

pub fn local_parts_from_ms(epoch_ms: u64) -> LocalDateTime {
    #[cfg(windows)]
    {
        win_time::local_from_ms(epoch_ms)
    }
    #[cfg(not(windows))]
    {
        utc_parts_from_ms(epoch_ms)
    }
}

pub fn ms_from_local_parts(
    year: i32,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
) -> Option<u64> {
    #[cfg(windows)]
    {
        win_time::ms_from_local(year, month, day, hour, minute, second)
    }
    #[cfg(not(windows))]
    {
        let days = days_from_civil(year, month, day);
        let secs = days
            .checked_mul(86_400)?
            .checked_add(i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second))?;
        u64::try_from(secs).ok().map(|s| s * 1000)
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(super) fn ziagent_home() -> Option<PathBuf> {
    ziagent_core::paths::ziagent_home_dir()
}

pub(super) fn strip_win_unc(path: &Path) -> String {
    let s = path.display().to_string();
    ziagent_core::paths::clean_path_str(&s).to_owned()
}

pub(super) fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp.{}.{n}", std::process::id()));
    fs::write(&tmp, bytes).map_err(|e| format!("写入失败：{e}"))?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(path);
        fs::rename(&tmp, path).map_err(|_| {
            let _ = fs::remove_file(&tmp);
            format!("替换文件失败：{err}")
        })?;
    }
    Ok(())
}

// ---------- 可选模型单价配置 ----------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelPricingRule {
    pub pattern: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default = "default_currency")]
    pub currency: String,
    pub input_per_million: f64,
    pub output_per_million: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_per_million: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_per_million: Option<f64>,
    #[serde(default)]
    pub updated_at_ms: u64,
}

pub(super) fn default_currency() -> String {
    "USD".to_owned()
}

pub(super) fn normalize_currency(raw: &str) -> String {
    match raw.trim().to_ascii_uppercase().as_str() {
        "CNY" | "RMB" | "¥" | "￥" => "CNY".to_owned(),
        "EUR" | "€" => "EUR".to_owned(),
        _ => "USD".to_owned(),
    }
}

pub(super) fn validate_pricing_rule(rule: &mut ModelPricingRule) -> Result<(), String> {
    rule.pattern = rule.pattern.trim().to_owned();
    if rule.pattern.is_empty() {
        return Err("模型匹配名称不能为空".into());
    }
    rule.provider = rule
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    rule.currency = normalize_currency(&rule.currency);
    let check_rate = |v: f64, label: &str| {
        if !v.is_finite() || v < 0.0 {
            Err(format!("{label} 单价必须为非负数字"))
        } else {
            Ok(())
        }
    };
    check_rate(rule.input_per_million, "输入")?;
    check_rate(rule.output_per_million, "输出")?;
    if let Some(cr) = rule.cache_read_per_million {
        check_rate(cr, "缓存读取")?;
    }
    if let Some(cw) = rule.cache_write_per_million {
        check_rate(cw, "缓存写入")?;
    }
    if rule.updated_at_ms == 0 {
        rule.updated_at_ms = now_ms();
    }
    Ok(())
}

pub fn list_model_pricing() -> Result<Vec<ModelPricingRule>, String> {
    list_model_pricing_at(ziagent_home().as_deref())
}

pub fn list_model_pricing_at(home: Option<&Path>) -> Result<Vec<ModelPricingRule>, String> {
    let path = home
        .map(|h| h.join("local/model_pricing.json"))
        .ok_or_else(|| "无法定位用户 .ziagent 目录".to_owned())?;
    let Ok(bytes) = fs::read(&path) else {
        return Ok(Vec::new());
    };
    serde_json::from_slice(&bytes).map_err(|e| format!("读取模型单价配置失败：{e}"))
}

pub fn upsert_model_pricing(rule: ModelPricingRule) -> Result<Vec<ModelPricingRule>, String> {
    upsert_model_pricing_at(ziagent_home().as_deref(), rule)
}

pub fn upsert_model_pricing_at(
    home: Option<&Path>,
    mut rule: ModelPricingRule,
) -> Result<Vec<ModelPricingRule>, String> {
    validate_pricing_rule(&mut rule)?;
    let path = home
        .map(|h| h.join("local/model_pricing.json"))
        .ok_or_else(|| "无法定位用户 .ziagent 目录".to_owned())?;
    let mut rules = list_model_pricing_at(home).unwrap_or_default();
    if let Some(existing) = rules.iter_mut().find(|r| {
        r.pattern.eq_ignore_ascii_case(&rule.pattern)
            && r.provider
                .as_deref()
                .unwrap_or("")
                .eq_ignore_ascii_case(rule.provider.as_deref().unwrap_or(""))
    }) {
        *existing = rule;
    } else {
        rules.push(rule);
    }
    atomic_write_json(&path, &rules)?;
    Ok(rules)
}

pub fn delete_model_pricing(
    pattern: &str,
    provider: Option<&str>,
) -> Result<Vec<ModelPricingRule>, String> {
    delete_model_pricing_at(ziagent_home().as_deref(), pattern, provider)
}

pub fn delete_model_pricing_at(
    home: Option<&Path>,
    pattern: &str,
    provider: Option<&str>,
) -> Result<Vec<ModelPricingRule>, String> {
    let path = home
        .map(|h| h.join("local/model_pricing.json"))
        .ok_or_else(|| "无法定位用户 .ziagent 目录".to_owned())?;
    let mut rules = list_model_pricing_at(home).unwrap_or_default();
    let pat = pattern.trim();
    let prov = provider.map(str::trim).unwrap_or("");
    rules.retain(|r| {
        !(r.pattern.eq_ignore_ascii_case(pat)
            && r.provider.as_deref().unwrap_or("").eq_ignore_ascii_case(prov))
    });
    atomic_write_json(&path, &rules)?;
    Ok(rules)
}

pub(super) fn glob_match_ci(pattern: &str, candidate: &str) -> bool {
    let p: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let s: Vec<char> = candidate.to_ascii_lowercase().chars().collect();
    if !p.contains(&'*') {
        return p == s;
    }
    let mut dp = vec![false; s.len() + 1];
    dp[0] = true;
    for &pch in &p {
        if pch == '*' {
            for j in 1..=s.len() {
                dp[j] = dp[j] || dp[j - 1];
            }
        } else {
            let mut next = vec![false; s.len() + 1];
            for j in 1..=s.len() {
                next[j] = dp[j - 1] && pch == s[j - 1];
            }
            dp = next;
        }
    }
    dp[s.len()]
}

#[derive(Clone, Debug)]
pub(super) struct ResolvedPrice<'a> {
    pub(super) currency: String,
    pub(super) input: f64,
    pub(super) output: f64,
    pub(super) cache_read: Option<f64>,
    pub(super) cache_write: Option<f64>,
    pub(super) _source: &'a str,
}

impl ResolvedPrice<'_> {
    pub(super) fn to_rule(&self, pattern: String, provider: String) -> ModelPricingRule {
        ModelPricingRule {
            pattern,
            provider: Some(provider),
            currency: self.currency.clone(),
            input_per_million: self.input,
            output_per_million: self.output,
            cache_read_per_million: self.cache_read,
            cache_write_per_million: self.cache_write,
            updated_at_ms: 0,
        }
    }
}

pub(super) fn match_pricing<'a>(
    model: &str,
    catalog_id: &str,
    provider: &str,
    user_rules: &'a [ModelPricingRule],
    config_prices: &HashMap<(String, String), &'a PricingConfig>,
) -> Option<ResolvedPrice<'a>> {
    let candidates = [
        catalog_id.strip_prefix("configured/").unwrap_or(catalog_id),
        model.strip_prefix("configured/").unwrap_or(model),
    ];
    let mut best: Option<(usize, &ModelPricingRule)> = None;
    for rule in user_rules {
        if let Some(ref rp) = rule.provider
            && !rp.is_empty()
            && !rp.eq_ignore_ascii_case(provider)
        {
            continue;
        }
        let pat = rule.pattern.strip_prefix("configured/").unwrap_or(&rule.pattern);
        for cand in candidates.iter().filter(|c| !c.is_empty()) {
            let score = if pat.eq_ignore_ascii_case(cand) {
                10_000 + pat.len() + usize::from(rule.provider.is_some()) * 500
            } else if glob_match_ci(pat, cand) {
                1_000 + pat.replace('*', "").len() + usize::from(rule.provider.is_some()) * 200
            } else {
                0
            };
            if score > best.map_or(0, |(s, _)| s) {
                best = Some((score, rule));
            }
        }
    }
    if let Some((_, r)) = best {
        return Some(ResolvedPrice {
            currency: r.currency.clone(),
            input: r.input_per_million,
            output: r.output_per_million,
            cache_read: r.cache_read_per_million,
            cache_write: r.cache_write_per_million,
            _source: "user_override",
        });
    }
    for cand in candidates.iter().filter(|c| !c.is_empty()) {
        if let Some(p) = config_prices
            .get(&(provider.to_ascii_lowercase(), cand.to_ascii_lowercase()))
            .or_else(|| config_prices.get(&(String::new(), cand.to_ascii_lowercase())))
        {
            return Some(ResolvedPrice {
                currency: p
                    .currency
                    .as_deref()
                    .map(normalize_currency)
                    .unwrap_or_else(default_currency),
                input: p.input,
                output: p.output,
                cache_read: p.cache_read,
                cache_write: p.cache_write,
                _source: "config",
            });
        }
    }
    for cand in candidates.iter().filter(|c| !c.is_empty()) {
        if let Some(entry) = ziagent_provider::models_dev::lookup(cand)
            && let Some(p) = entry.pricing
        {
            return Some(ResolvedPrice {
                currency: p
                    .currency
                    .as_deref()
                    .map(normalize_currency)
                    .unwrap_or_else(default_currency),
                input: p.input,
                output: p.output,
                cache_read: p.cache_read,
                cache_write: p.cache_write,
                _source: "models_dev",
            });
        }
    }
    None
}

pub(super) fn bucket_cost(b: &DayModelBucket, price: &ResolvedPrice<'_>) -> f64 {
    let uncached_in = b
        .input_tokens
        .saturating_sub(b.cached_tokens)
        .saturating_sub(b.cache_creation_tokens);
    let in_cost = uncached_in as f64 * price.input / 1_000_000.0;
    let out_cost = b.output_tokens as f64 * price.output / 1_000_000.0;
    let cr_cost = b.cached_tokens as f64 * price.cache_read.unwrap_or(0.0) / 1_000_000.0;
    let cw_cost = b.cache_creation_tokens as f64 * price.cache_write.unwrap_or(0.0) / 1_000_000.0;
    in_cost + out_cost + cr_cost + cw_cost
}

// ---------- 增量会话索引缓存 ----------
