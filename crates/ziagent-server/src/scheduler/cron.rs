//! 本地时区 Cron 5 段表达式解析与触发槽位计算。
use std::collections::HashSet;

use ziagent_harness::usage::{civil_from_days, local_parts_from_ms, ms_from_local_parts};

use super::ScheduleTrigger;

// ---------- Cron 5 段解析与槽位计算 ----------

#[derive(Clone, Debug)]
pub(crate) struct CronExpr {
    pub(crate) minutes: u64,   // bits 0..59
    pub(crate) hours: u32,     // bits 0..23
    pub(crate) doms: u32,      // bits 1..31
    pub(crate) months: u16,    // bits 1..12
    pub(crate) dows_mon0: u8,  // bits 0..6 (Mon=0..Sun=6)
    dom_wild: bool,
    dow_wild: bool,
}

fn parse_cron_field(field: &str, min: u32, max: u32, map_sunday: bool) -> Result<u64, String> {
    let mut mask = 0u64;
    for part in field.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err("Cron 字段存在空项".into());
        }
        let (range_part, step) = match part.split_once('/') {
            Some((r, s)) => {
                let st = s
                    .trim()
                    .parse::<u32>()
                    .map_err(|_| format!("无效 Cron 步长：{s}"))?;
                if st == 0 {
                    return Err("Cron 步长不能为 0".into());
                }
                (r.trim(), st)
            }
            None => (part, 1),
        };
        let (start, end) = if range_part == "*" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let mut s = a
                .trim()
                .parse::<u32>()
                .map_err(|_| format!("无效 Cron 起始值：{a}"))?;
            let mut e = b
                .trim()
                .parse::<u32>()
                .map_err(|_| format!("无效 Cron 结束值：{b}"))?;
            if map_sunday {
                if s == 7 {
                    s = 0;
                }
                if e == 7 {
                    e = 6;
                }
            }
            (s, e)
        } else {
            let mut v = range_part
                .parse::<u32>()
                .map_err(|_| format!("无效 Cron 数值：{range_part}"))?;
            if map_sunday && v == 7 {
                v = 0;
            }
            (v, v)
        };
        if start < min || end > max || start > end {
            return Err(format!("Cron 值越界：{part}（允许 {min}..={max}）"));
        }
        let mut cur = start;
        while cur <= end {
            mask |= 1u64 << cur;
            cur += step;
        }
    }
    Ok(mask)
}

impl CronExpr {
    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        let parts: Vec<&str> = raw.split_whitespace().collect();
        if parts.len() != 5 {
            return Err("Cron 表达式需要 5 个字段：分 时 日 月 周".into());
        }
        let minutes = parse_cron_field(parts[0], 0, 59, false)?;
        let hours = parse_cron_field(parts[1], 0, 23, false)? as u32;
        let dom_wild = parts[2].trim() == "*";
        let doms = parse_cron_field(parts[2], 1, 31, false)? as u32;
        let months = parse_cron_field(parts[3], 1, 12, false)? as u16;
        let dow_wild = parts[4].trim() == "*";
        // Cron standard: 0 or 7 = Sun, 1 = Mon .. 6 = Sat -> convert to mon0 (0=Mon..6=Sun)
        let dow_sun0 = parse_cron_field(parts[4], 0, 7, true)? as u8;
        let mut dows_mon0 = 0u8;
        for sun0 in 0..7u8 {
            if (dow_sun0 & (1 << sun0)) != 0 {
                let mon0 = (sun0 + 6) % 7;
                dows_mon0 |= 1 << mon0;
            }
        }
        Ok(Self {
            minutes,
            hours,
            doms,
            months,
            dows_mon0,
            dom_wild,
            dow_wild,
        })
    }

    fn matches_day(&self, month: u8, day: u8, dow_mon0: u8) -> bool {
        if (self.months & (1 << month)) == 0 {
            return false;
        }
        let dom_hit = (self.doms & (1 << day)) != 0;
        let dow_hit = (self.dows_mon0 & (1 << dow_mon0)) != 0;
        if self.dom_wild && self.dow_wild {
            true
        } else if self.dom_wild {
            dow_hit
        } else if self.dow_wild {
            dom_hit
        } else {
            dom_hit || dow_hit
        }
    }

    /// 沿日期区间逐分钟枚举符合 cron 表达式的本地时间戳，闭包返回 `false` 时提前终止。
    fn visit_slots(&self, d_start: i64, d_end: i64, mut on_slot: impl FnMut(u64) -> bool) {
        for d in d_start..=d_end {
            let (year, month, day) = civil_from_days(d);
            if !self.matches_day(month, day, weekday_of_day(d)) {
                continue;
            }
            for h in 0..24u8 {
                if (self.hours & (1 << h)) == 0 {
                    continue;
                }
                for m in 0..60u8 {
                    if (self.minutes & (1u64 << m)) == 0 {
                        continue;
                    }
                    if let Some(ts) = ms_from_local_parts(year, month, day, h, m, 0)
                        && !on_slot(ts)
                    {
                        return;
                    }
                }
            }
        }
    }

    fn slots_in_range(&self, start_ms: u64, end_ms: u64) -> Vec<u64> {
        let mut out = Vec::new();
        if end_ms < start_ms {
            return out;
        }
        let d_start = local_parts_from_ms(start_ms).days_since_epoch();
        let d_end = local_parts_from_ms(end_ms).days_since_epoch();
        if d_end - d_start > 90 {
            return out;
        }
        self.visit_slots(d_start, d_end, |ts| {
            if ts >= start_ms && ts <= end_ms {
                out.push(ts);
            }
            true
        });
        out.sort_unstable();
        out.dedup();
        out
    }

    fn next_after(&self, after_ms: u64) -> Option<u64> {
        let d_start = local_parts_from_ms(after_ms.saturating_add(60_000)).days_since_epoch();
        let mut found = None;
        self.visit_slots(d_start, d_start + 400, |ts| {
            if ts > after_ms {
                found = Some(ts);
                return false;
            }
            true
        });
        found
    }
}

fn weekday_of_day(days_since_epoch: i64) -> u8 {
    ((days_since_epoch + 3).rem_euclid(7)) as u8
}

fn local_day_slot(days_since_epoch: i64, hour: u8, minute: u8) -> Option<u64> {
    let (y, m, day) = civil_from_days(days_since_epoch);
    ms_from_local_parts(y, m, day, hour, minute, 0)
}

pub fn validate_trigger(trigger: &ScheduleTrigger) -> Result<(), String> {
    match trigger {
        ScheduleTrigger::Daily { hour, minute } => {
            if *hour >= 24 || *minute >= 60 {
                return Err("每日时间格式无效（时 0..23，分 0..59）".into());
            }
        }
        ScheduleTrigger::Weekly {
            weekdays,
            hour,
            minute,
        } => {
            if *hour >= 24 || *minute >= 60 {
                return Err("每周时间格式无效".into());
            }
            if weekdays.is_empty() || weekdays.iter().any(|&w| w >= 7) {
                return Err("每周触发必须至少选择一个有效的星期（0..6）".into());
            }
        }
        ScheduleTrigger::Interval { every_minutes } => {
            if *every_minutes == 0 || *every_minutes > 525_600 {
                return Err("间隔分钟数需在 1..=525600 之间".into());
            }
        }
        ScheduleTrigger::Cron { expr } => {
            CronExpr::parse(expr)?;
        }
        ScheduleTrigger::Once { at_ms } => {
            if *at_ms == 0 {
                return Err("一次性任务必须指定有效的触发时间".into());
            }
        }
    }
    Ok(())
}

pub fn slots_in_range(
    trigger: &ScheduleTrigger,
    anchor_ms: u64,
    start_ms: u64,
    end_ms: u64,
) -> Vec<u64> {
    if end_ms < start_ms {
        return Vec::new();
    }
    match trigger {
        ScheduleTrigger::Daily { hour, minute } => {
            let d_start = local_parts_from_ms(start_ms).days_since_epoch();
            let d_end = local_parts_from_ms(end_ms).days_since_epoch();
            (d_start..=d_end)
                .filter_map(|d| local_day_slot(d, *hour, *minute))
                .filter(|&ts| ts >= start_ms && ts <= end_ms)
                .collect()
        }
        ScheduleTrigger::Weekly {
            weekdays,
            hour,
            minute,
        } => {
            let allowed: HashSet<u8> = weekdays.iter().copied().collect();
            let d_start = local_parts_from_ms(start_ms).days_since_epoch();
            let d_end = local_parts_from_ms(end_ms).days_since_epoch();
            (d_start..=d_end)
                .filter(|&d| allowed.contains(&weekday_of_day(d)))
                .filter_map(|d| local_day_slot(d, *hour, *minute))
                .filter(|&ts| ts >= start_ms && ts <= end_ms)
                .collect()
        }
        ScheduleTrigger::Interval { every_minutes } => {
            let step = (*every_minutes).max(1).saturating_mul(60_000);
            let anchor = (anchor_ms / 60_000) * 60_000;
            let mut cur = if start_ms <= anchor {
                anchor
            } else {
                let k = (start_ms - anchor).div_ceil(step);
                anchor.saturating_add(k.saturating_mul(step))
            };
            let mut out = Vec::new();
            while cur <= end_ms && out.len() < 512 {
                if cur >= start_ms {
                    out.push(cur);
                }
                cur = cur.saturating_add(step);
            }
            out
        }
        ScheduleTrigger::Cron { expr } => CronExpr::parse(expr)
            .map(|c| c.slots_in_range(start_ms, end_ms))
            .unwrap_or_default(),
        ScheduleTrigger::Once { at_ms } => {
            if *at_ms >= start_ms && *at_ms <= end_ms {
                vec![*at_ms]
            } else {
                Vec::new()
            }
        }
    }
}

pub fn next_slot_after(trigger: &ScheduleTrigger, anchor_ms: u64, after_ms: u64) -> Option<u64> {
    match trigger {
        ScheduleTrigger::Daily { hour, minute } => {
            let d0 = local_parts_from_ms(after_ms).days_since_epoch();
            (0..=3)
                .filter_map(|offset| local_day_slot(d0 + offset, *hour, *minute))
                .find(|&ts| ts > after_ms)
        }
        ScheduleTrigger::Weekly {
            weekdays,
            hour,
            minute,
        } => {
            let allowed: HashSet<u8> = weekdays.iter().copied().collect();
            let d0 = local_parts_from_ms(after_ms).days_since_epoch();
            (0..=14)
                .map(|offset| d0 + offset)
                .filter(|&d| allowed.contains(&weekday_of_day(d)))
                .filter_map(|d| local_day_slot(d, *hour, *minute))
                .find(|&ts| ts > after_ms)
        }
        ScheduleTrigger::Interval { every_minutes } => {
            let step = (*every_minutes).max(1).saturating_mul(60_000);
            let anchor = (anchor_ms / 60_000) * 60_000;
            if after_ms < anchor {
                Some(anchor)
            } else {
                let k = (after_ms - anchor) / step + 1;
                Some(anchor.saturating_add(k.saturating_mul(step)))
            }
        }
        ScheduleTrigger::Cron { expr } => CronExpr::parse(expr).ok()?.next_after(after_ms),
        ScheduleTrigger::Once { at_ms } => (*at_ms > after_ms).then_some(*at_ms),
    }
}

pub fn latest_due_slot(
    trigger: &ScheduleTrigger,
    anchor_ms: u64,
    baseline_ms: u64,
    now_ms: u64,
) -> Option<u64> {
    if now_ms < baseline_ms {
        return None;
    }
    let lookback_start = match trigger {
        ScheduleTrigger::Once { .. } => baseline_ms,
        _ => baseline_ms.max(now_ms.saturating_sub(35 * 86_400_000)),
    };
    slots_in_range(trigger, anchor_ms, lookback_start, now_ms)
        .into_iter()
        .last()
}

