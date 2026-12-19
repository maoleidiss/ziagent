//! `SessionManager` 的会话删除/归档/导出、项目工作区管理、Bot 实时状态追踪与用量统计扩展。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use tokio::sync::watch;

use crate::daemon::{
    BotLiveRuntime, ForkSessionParams, ManagedSession, OpenSessionParams, SessionManager,
    SessionSummary, user_home_dir,
};
use crate::daemon_catalog::{
    ArchivedSessionRecord, add_archived_record, format_session_view_markdown,
    remove_archived_record, same_workspace, strip_win_unc, summary_from_view,
    validate_and_resolve_session_dir,
};
use crate::protocol::{
    BotGlobalSettings, BotSessionRecord, BotSettingsUpdate, BotSummary, ClientKind, ClientProfile,
    Command, CommandRequest, EntrypointProfile,
};
use crate::session::Selection;
use crate::worker::{CommandPort, View};

/// 常驻会话数量帽默认值（不含豁免会话）；`ZIAGENT_MAX_RESIDENT_SESSIONS` 可覆盖，`0`/负值=不限。
const DEFAULT_MAX_RESIDENT_SESSIONS: i64 = 2;

fn parse_max_resident_sessions(raw: Option<&str>) -> i64 {
    raw.and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(DEFAULT_MAX_RESIDENT_SESSIONS)
}

/// 常驻数量帽豁免口径：仅忙碌（含后台工作）或有待答问题时豁免（不计数、不驱逐）。
/// 订阅者不再豁免计数——订阅会话改由调用方按空闲时长门槛（120 秒）控制进入候选时机，
/// 避免全部标签被订阅后数量帽恒不生效、常驻内存随标签数无界增长。
fn resident_cap_exempt(busy: bool, has_pending_question: bool, _external_subs: usize) -> bool {
    busy || has_pending_question
}

/// 从非豁免常驻候选（session_id, 最后活跃时间ms）中按最久未活跃（LRU，时间相同按 id 升序确定性）选出须驱逐者：
/// 超过上限的部分从最旧开始驱逐直至达上限；上限 `<=0` 表示不限（旧行为）。
fn resident_cap_victims(candidates: &[(String, u64)], cap: i64) -> Vec<String> {
    if cap <= 0 || candidates.len() <= cap as usize {
        return Vec::new();
    }
    let mut sorted: Vec<(String, u64)> = candidates.to_vec();
    sorted.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    sorted
        .into_iter()
        .take(candidates.len() - cap as usize)
        .map(|(sid, _)| sid)
        .collect()
}

impl SessionManager {
    pub(crate) fn spawn_bot_live_watcher(
        &self,
        bot_meta: Option<(String, String)>,
        session_id: &str,
        ready_view: &View,
        mut rx: watch::Receiver<Arc<View>>,
    ) -> Option<tokio::task::JoinHandle<()>> {
        let (b_scope, b_name) = bot_meta?;
        let tx = self.bot_events_tx.clone();
        let live_map = self.bot_live_states.clone();
        let sid = session_id.to_owned();
        let initial_act = ready_view
            .session
            .activity
            .as_ref()
            .map(|a| a.label.clone())
            .filter(|s| !s.is_empty());
        let initial_rt = BotLiveRuntime {
            session_id: sid.clone(),
            busy: ready_view.session.busy,
            activity: initial_act,
            has_error: ready_view.error.is_some(),
        };
        {
            let mut g = live_map.write().unwrap_or_else(|e| e.into_inner());
            g.insert((b_scope.clone(), b_name.clone()), initial_rt.clone());
        }
        let _ = tx.send(serde_json::json!({
            "kind": "bot_status_changed",
            "scope": b_scope,
            "name": b_name,
            "active_session_id": sid,
            "busy": initial_rt.busy,
            "activity": initial_rt.activity,
            "has_error": initial_rt.has_error,
        }));
        let default_ws = self.default_workspace();
        let profile_path = ziagent_harness::agents::bot_folder_for_workspace(&default_ws, &b_scope, &b_name)
            .ok()
            .map(|f| f.join("profile.json"));
        let mut last_profile_mtime = profile_path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok()?.modified().ok());
        let mut prev_title = ready_view.session.session_title.clone();
        Some(tokio::spawn(async move {
            let mut prev = initial_rt;
            while rx.changed().await.is_ok() {
                let v = rx.borrow_and_update().clone();
                if v.closed {
                    break;
                }
                if !v.session.session_title.is_empty() && v.session.session_title != prev_title {
                    prev_title = v.session.session_title.clone();
                    let _ = tx.send(serde_json::json!({
                        "kind": "bot_sessions_changed",
                        "scope": b_scope,
                        "name": b_name,
                    }));
                }
                let act = v
                    .session
                    .activity
                    .as_ref()
                    .map(|a| a.label.clone())
                    .filter(|s| !s.is_empty());
                let cur = BotLiveRuntime {
                    session_id: sid.clone(),
                    busy: v.session.busy,
                    activity: act,
                    has_error: v.error.is_some(),
                };
                let just_settled = prev.busy && !cur.busy;
                if cur != prev {
                    prev = cur.clone();
                    {
                        let mut g = live_map.write().unwrap_or_else(|e| e.into_inner());
                        g.insert((b_scope.clone(), b_name.clone()), cur.clone());
                    }
                    let _ = tx.send(serde_json::json!({
                        "kind": "bot_status_changed",
                        "scope": b_scope,
                        "name": b_name,
                        "active_session_id": sid,
                        "busy": cur.busy,
                        "activity": cur.activity,
                        "has_error": cur.has_error,
                    }));
                }
                // Bot 回合结束后若自身配置在磁盘发生了自主进化改写，实时推送 `bot_upserted` 刷新桌面/手机端 Bot 卡片。
                if just_settled
                    && let Some(ref pp) = profile_path
                    && let Ok(meta) = std::fs::metadata(pp)
                    && let Ok(mtime) = meta.modified()
                    && last_profile_mtime != Some(mtime)
                {
                    last_profile_mtime = Some(mtime);
                    if let Ok(Some((mut updated, _))) =
                        ziagent_harness::agents::get_bot_on_disk(&default_ws, &b_scope, &b_name)
                    {
                        if let Some(live) = live_map
                            .read()
                            .unwrap_or_else(|e| e.into_inner())
                            .get(&(b_scope.clone(), b_name.clone()))
                        {
                            updated.active_session_id = Some(live.session_id.clone());
                            updated.busy = live.busy;
                            updated.activity = live.activity.clone();
                            updated.has_error = live.has_error;
                        }
                        let _ = tx.send(serde_json::json!({
                            "kind": "bot_upserted",
                            "bot": updated,
                        }));
                    }
                }
            }
            {
                let mut g = live_map.write().unwrap_or_else(|e| e.into_inner());
                if g.get(&(b_scope.clone(), b_name.clone()))
                    .is_some_and(|cur| cur.session_id == sid)
                {
                    g.remove(&(b_scope.clone(), b_name.clone()));
                }
            }
            let _ = tx.send(serde_json::json!({
                "kind": "bot_status_changed",
                "scope": b_scope,
                "name": b_name,
                "active_session_id": serde_json::Value::Null,
                "busy": false,
                "activity": serde_json::Value::Null,
                "has_error": false,
            }));
        }))
    }

    /// 启动后台 0-RAM Dormant 闲置会话回收器：无前端订阅且闲置超时的后台/群成员/定时会话自动落盘休眠释放全部内存，下次消息到来透明秒级唤醒。
    pub fn start_dormant_reaper(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let idle_secs: u64 = std::env::var("ZIAGENT_DORMANT_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&s| s >= 15)
            .unwrap_or(90);
        tokio::spawn(async move {
            let mut tracker: std::collections::HashMap<String, (u64, std::time::Instant)> =
                std::collections::HashMap::new();
            // 反抖动冷却登记(sid -> (驱逐时 revision, 驱逐时刻))跨 tick 持久持有, 防驱逐-唤醒死循环。
            let mut evict_cooldown: std::collections::HashMap<String, (u64, std::time::Instant)> =
                std::collections::HashMap::new();
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            interval.tick().await;
            let mut idle_ticks: u32 = 0;
            let mut tick_count: u32 = 0;
            loop {
                interval.tick().await;
                let Some(mgr) = weak.upgrade() else {
                    break;
                };
                let evicted = mgr
                    .evict_dormant_sessions_tracked(
                        &mut tracker,
                        std::time::Duration::from_secs(idle_secs),
                        &mut evict_cooldown,
                    )
                    .await;
                if evicted > 0 {
                    crate::trim_process_memory();
                    idle_ticks = 0;
                    crate::daemon_log::write(
                        "INFO",
                        &format!("dormant evicted {evicted} session(s); memory trimmed"),
                    );
                }
                // 仅当全部会话空闲时，用三重门禁检查是否需要执行后台 AutoDream 记忆整合
                let (any_busy, has_sessions) = {
                    let guard = mgr.sessions.read().await;
                    (
                        guard.values().any(|m| {
                            let v = m.worker.views.borrow();
                            v.session.busy || v.session.background_work
                        }),
                        !guard.is_empty(),
                    )
                };
                if any_busy {
                    idle_ticks = 0;
                }
                if !any_busy {
                    // 全空闲满 5 分钟（10×30s）深度修剪一次：把囤积页归还系统，忙时不扰动。
                    idle_ticks += 1;
                    if idle_ticks >= 10 {
                        idle_ticks = 0;
                        // 先释放目录单槽缓存（下一次目录请求自动重建），再归还系统内存页。
                        mgr.clear_catalog_cache().await;
                        crate::trim_process_memory();
                        crate::daemon_log::write("INFO", "idle deep trim executed");
                    }
                    // 无任何活会话且无休眠登记时（典型为刚启动、前端尚未开会话），
                    // AutoDream 无新会话来源可整合：跳过本轮 spawn_blocking 检查，
                    // 待首个会话打开或进入休眠后再恢复（pending 整合仅延迟到下一次会话活动，
                    // 不丢失——三重门禁状态全在磁盘，首个会话空闲时即被检出）。
                    let has_hibernated = !mgr.hibernated_dirs.read().await.is_empty();
                    if has_sessions || has_hibernated {
                        let ws = mgr.default_workspace();
                        // 异步发车：不再在本回收器循环里 `await` 阻塞任务结果。
                        // 该循环同时负责每 60 秒写 memstat 心跳与 30 秒一轮驱逐；一旦阻塞池
                        // （仅 8 线程）被其他任务长期占住，`await` 会把整个回收循环拖停——
                        // 日志里能见到 memstat 连续 19 分钟不再出现、同时前端请求集体
                        // 25 秒超时。AutoDream 是幂等后台检查（自身带文件锁），不等待结果即
                        // 跳过检查也不会产生副作用。
                        tokio::spawn(async move {
                            let _ = tokio::task::spawn_blocking(move || {
                                let policy = crate::autodream::AutoDreamPolicy::default();
                                crate::autodream::check_and_run_autodream(&ws, &policy)
                            })
                            .await;
                        });
                    }
                }
                tick_count += 1;
                if tick_count % 2 == 0 {
                    if let Some((ws_priv, priv_bytes, peak_ws)) = crate::process_memory_stats() {
                        let (n_sessions, total_items, proj_bytes, max_proj) = {
                            let guard = mgr.sessions.read().await;
                            let mut items = 0usize;
                            let mut proj = 0usize;
                            let mut maxp = 0usize;
                            for m in guard.values() {
                                let v = m.worker.views.borrow();
                                items += v.session.total_items;
                                let b: usize = v
                                    .session
                                    .items
                                    .iter()
                                    .map(|it| match it {
                                        ziagent_harness::live::DisplayItem::User { text, .. }
                                        | ziagent_harness::live::DisplayItem::Assistant {
                                            text,
                                            ..
                                        }
                                        | ziagent_harness::live::DisplayItem::ReasoningSummary {
                                            text,
                                            ..
                                        } => text.len(),
                                        ziagent_harness::live::DisplayItem::Tool {
                                            result, ..
                                        } => result.as_ref().map_or(0, |r| r.len()),
                                    })
                                    .sum();
                                proj += b;
                                maxp = maxp.max(b);
                            }
                            (guard.len(), items, proj, maxp)
                        };
                        crate::daemon_log::write(
                            "INFO",
                            &format!(
                                "memstat wspriv={:.1}MB priv={:.1}MB peak={:.1}MB sessions={} total_items={} projMB={:.1} maxprojMB={:.1}",
                                ws_priv as f64 / 1048576.0,
                                priv_bytes as f64 / 1048576.0,
                                peak_ws as f64 / 1048576.0,
                                n_sessions,
                                total_items,
                                proj_bytes as f64 / 1048576.0,
                                max_proj as f64 / 1048576.0
                            ),
                        );
                        // 内存水位压力修剪：私有提交超过 64MiB 时主动归还——全清搜索索引
                        // （下次检索自动重建）、释放目录单槽缓存、强制分配器回收并清空工作集。
                        if priv_bytes > 64 * 1024 * 1024 {
                            ziagent_tools::SearchIndex::shared().shrink();
                            mgr.clear_catalog_cache().await;
                            crate::trim_process_memory();
                        }
                    }
                }
            }
        });
    }

    /// 扫描并驱逐已闲置且无外部订阅者（如已停歇的群聊成员会话、后台定时会话、未聚焦后台会话）至 0 RAM 休眠态。
    pub async fn evict_dormant_sessions(&self) -> usize {
        let mut tracker = std::collections::HashMap::new();
        // 一次性显式驱逐不走冷却(调用方明确要求立即驱逐), 空映射保持原语义。
        let mut evict_cooldown = std::collections::HashMap::new();
        self.evict_dormant_sessions_tracked(
            &mut tracker,
            std::time::Duration::ZERO,
            &mut evict_cooldown,
        )
        .await
    }

    async fn evict_dormant_sessions_tracked(
        &self,
        tracker: &mut std::collections::HashMap<String, (u64, std::time::Instant)>,
        idle_threshold: std::time::Duration,
        // 反抖动冷却登记: sid -> (驱逐时刻的 event_revision, 驱逐时刻)。回收器循环持有同一映射跨 tick 延续;
        // 一次性显式驱逐传入空映射。被订阅/投递路径立即唤醒且 revision 未变时, 冷却期内跳过再次驱逐,
        // 避免"驱逐->目录变更通知->桌面重订阅唤醒->再驱逐"的死循环(实测日志呈约60秒一轮的连环冷开)。
        evict_cooldown: &mut std::collections::HashMap<String, (u64, std::time::Instant)>,
    ) -> usize {
        let now = std::time::Instant::now();
        // 冷却登记只保留30分钟内的条目, 防 map 随历史会话无界增长; revision 变化时在扫描处即时失效(见下方)。
        evict_cooldown.retain(|_, (_, evicted_at)| {
            now.saturating_duration_since(*evicted_at) < std::time::Duration::from_secs(1800)
        });
        // 订阅中会话的内存休眠阈值：前台可见会话空闲超过该时长同样释放内存，唤醒透明。
        // a) 自适应：常驻会话数 >1 时用 30 秒，=1 时保持 180 秒；
        //    ZIAGENT_RAM_IDLE_SECS 合法值（>=60）仍全权覆盖自适应结果（逻辑不变）。
        let env_ram_idle_secs = std::env::var("ZIAGENT_RAM_IDLE_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&s| s >= 60);
        // b) 水位触发：memstat 的 priv 字段（process_memory_stats 第二元私有提交字节，
        //    非 Windows 返回 None 时水位不触发、仅走 a) 自适应）。超过 32MB 时把无显式
        //    环境覆盖且单会话（否则已走 a) 的 30 秒）的阈值压到 60 秒；订阅会话最终阈值另受
        //    180 秒下限与驱逐冷却约束（见扫描处），水位只决定自适应档位、不再单方面压短订阅侧。
        let priv_watermark_triggered = crate::process_memory_stats()
            .is_some_and(|(_, priv_bytes, _)| priv_bytes > 32 * 1024 * 1024);
        let mut to_evict = Vec::new();
        // 常驻数量帽候选：非豁免常驻会话 (session_id, 最后活跃时间ms)，在持读锁扫描时收集。
        let mut cap_candidates: Vec<(String, u64)> = Vec::new();
        let now_epoch_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let mut active_sids = std::collections::HashSet::new();
        {
            let guard = self.sessions.read().await;
            let ram_idle_threshold = std::time::Duration::from_secs(match env_ram_idle_secs {
                Some(secs) => secs,
                None if guard.len() > 1 => 30,
                None if priv_watermark_triggered => 60,
                None => 180,
            });
            for (sid, managed) in guard.iter() {
                active_sids.insert(sid.clone());
                let v = managed.worker.views.borrow().clone();
                let busy = v.session.busy || v.session.background_work;
                // receiver_count == 1 表示仅 ManagedSession 自身持有 watch 通道，无任何 UI / 远程推送 / 活跃轮次监听；
                // 对隐藏会话（群成员/Bot 内部会话）若同时有 bot_live_watcher 则 receiver_count <= 2 且无外部 session_subs。
                let external_subs = self
                    .session_subs()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(sid)
                    .copied()
                    .unwrap_or(0);
                // 有待答问题或忙碌中的会话永不休眠：待答状态只在内存里，唤醒会丢失。
                if busy || v.session.pending_question.is_some() {
                    tracker.insert(sid.clone(), (v.event_revision, now));
                    continue;
                }
                // 后台/无订阅会话才允许内存休眠：仍有前端订阅（桌面/手机/分屏正在看）的会话一旦被驱逐，
                // 目录变更通知与前端对账会在毫秒级立刻重新订阅并冷开（实测 "dormant evicted" 后 80~200ms
                // 即 "session wake (ram-idle)" + "session cold-open"），形成每 2~3 分钟一轮的冷开读盘、
                // 堆内存反复冲高与点击卡顿。会话的订阅计数由连接与流任务维护，最后一个订阅者撤走后
                // external_subs 归零，下个 tick 自然回到普通休眠判定，无需在订阅期间抢驱逐。
                // ZIAGENT_RAM_IDLE_SECS 显式覆盖时仍允许按旧行为驱逐可见会话（保留运维手段）。
                if external_subs > 0 && env_ram_idle_secs.is_none() {
                    tracker.insert(sid.clone(), (v.event_revision, now));
                    continue;
                }
                // 反抖动: 刚被驱逐后又被订阅/投递路径唤醒、且期间无任何新事件(revision 未变)的会话,
                // 冷却期内不再驱逐——它必然还会被再次唤醒, 反复驱逐只剩冷开读盘与 CPU 空烧。
                // revision 若已变化(真实新活动)下方清除登记恢复正常判定; 条目过期在函数入口统一修剪。
                let cooled = evict_cooldown.get(sid).is_some_and(|(rev_at_eviction, evicted_at)| {
                    *rev_at_eviction == v.event_revision
                        && now.saturating_duration_since(*evicted_at)
                            < std::time::Duration::from_secs(1800)
                });
                if cooled {
                    continue;
                }
                evict_cooldown.remove(sid);
                // 常驻数量帽候选收集：非忙碌、无待答、当前无订阅者（豁免口径与上方一致），
                // 按最后活跃时间在扫描后统一做 LRU 超帽判定（与下方按闲置时长的时间型驱逐叠加）。
                let last_active_ms = managed
                    .last_active_ms
                    .load(std::sync::atomic::Ordering::Relaxed);
                // 订阅中会话同样计数，仅在空闲满 120 秒后才进入数量帽候选：可见会话被驱逐后
                // 前端会立即重订阅唤醒，故不用即刻驱逐制造循环；后台标签空闲足够久后仍会腾位。
                let idle_long_enough = now_epoch_ms.saturating_sub(last_active_ms) >= 120_000;
                if !resident_cap_exempt(busy, v.session.pending_question.is_some(), external_subs)
                    && (external_subs == 0 || idle_long_enough)
                {
                    cap_candidates.push((sid.clone(), last_active_ms));
                }
                // 无订阅沿用短阈值；有订阅（桌面可见会话）走 RAM 长阈值，唤醒由
                // wake_hibernated_session 在订阅/分发时透明完成，桌面镜像不受影响。
                let threshold = if external_subs > 0 {
                    // 有订阅(桌面可见)会话的自适应短阈值(30s/60s)会被目录变更通知即刻唤醒抵消,
                    // 实测呈约60秒一轮的驱逐-唤醒循环; 故无环境显式覆盖时给订阅会话留 180 秒下限。
                    // ZIAGENT_RAM_IDLE_SECS 显式设置时仍全权生效。
                    if env_ram_idle_secs.is_some() {
                        ram_idle_threshold
                    } else {
                        ram_idle_threshold.max(std::time::Duration::from_secs(180))
                    }
                } else {
                    idle_threshold
                };
                let entry = tracker
                    .entry(sid.clone())
                    .or_insert((v.event_revision, now));
                if entry.0 != v.event_revision {
                    *entry = (v.event_revision, now);
                } else if now.saturating_duration_since(entry.1) >= threshold {
                    to_evict.push(sid.clone());
                }
            }
        }
        tracker.retain(|sid, _| active_sids.contains(sid));
        // 常驻数量帽（30s tick 内顺带判定，不新建定时器）：非豁免常驻超过上限时按最后活跃时间
        // 从最久未活跃开始驱逐直至达上限；上限由 ZIAGENT_MAX_RESIDENT_SESSIONS 控制，0/负值=不限（旧行为）。
        let max_resident = parse_max_resident_sessions(
            std::env::var("ZIAGENT_MAX_RESIDENT_SESSIONS").ok().as_deref(),
        );
        let cap_victims = resident_cap_victims(&cap_candidates, max_resident);
        let cap_victim_set: std::collections::HashSet<String> =
            cap_victims.iter().cloned().collect();
        for sid in cap_victims {
            if !to_evict.contains(&sid) {
                to_evict.push(sid);
            }
        }
        let mut evicted = 0usize;
        for sid in to_evict {
            let removed = {
                let mut guard = self.sessions.write().await;
                // 二次校验：写锁下仍非忙碌、无待答问题且无新订阅者再驱逐，防止与刚到来的消息竞态。
                let still_idle = guard.get(&sid).is_some_and(|m| {
                    let v = m.worker.views.borrow();
                    (!v.session.busy
                        && !v.session.background_work
                        && v.session.pending_question.is_none())
                        // 数量帽受害者额外校验：写锁下无订阅、或订阅但已空闲满 120 秒才驱逐（防唤醒竞态）。
                        && (!cap_victim_set.contains(&sid)
                            || (self
                                .session_subs()
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .get(&sid)
                                .copied()
                                .unwrap_or(0)
                                == 0
                                || now_epoch_ms.saturating_sub(
                                    m.last_active_ms
                                        .load(std::sync::atomic::Ordering::Relaxed),
                                ) >= 120_000))
                });
                if still_idle {
                    guard.remove(&sid)
                } else {
                    None
                }
            };
            if let Some(managed) = removed {
                // 登记本次驱逐的 revision 与时刻供反抖动冷却判定(now 为本 tick 扫描起点, 足够精确)。
                let rev_at_eviction = managed.worker.views.borrow().event_revision;
                evict_cooldown.insert(sid.clone(), (rev_at_eviction, now));
                self.hibernated_dirs.write().await.insert(
                    sid.clone(),
                    (managed.workspace.clone(), managed.session_dir.clone()),
                );
                let _ = managed.worker.commands.try_send(Command::Shutdown);
                drop(managed);
                self.groups.evict_member_session_by_sid(&sid);
                self.clear_bot_live_by_session(&sid);
                self.remove_switch_lock_for_session(&sid);
                tracker.remove(&sid);
                evicted += 1;
            }
        }
        if evicted > 0 {
            self.notify_catalog_changed("evicted");
        }
        evicted
    }

    pub(crate) fn overlay_bot_live(&self, bot: &mut BotSummary) {
        let guard = self.bot_live_states.read().unwrap_or_else(|e| e.into_inner());
        if let Some(rt) = guard.get(&(bot.scope.clone(), bot.name.clone())) {
            bot.active_session_id = Some(rt.session_id.clone());
            bot.busy = rt.busy;
            bot.activity = rt.activity.clone();
            bot.has_error = rt.has_error;
        }
    }

    pub(crate) fn clear_bot_live_by_session(&self, session_id: &str) {
        let removed: Vec<(String, String)> = {
            let mut g = self.bot_live_states.write().unwrap_or_else(|e| e.into_inner());
            let keys: Vec<(String, String)> = g
                .iter()
                .filter_map(|(k, v)| (v.session_id == session_id).then(|| k.clone()))
                .collect();
            for k in &keys {
                g.remove(k);
            }
            keys
        };
        for (scope, name) in removed {
            let _ = self.bot_events_tx.send(serde_json::json!({
                "kind": "bot_status_changed",
                "scope": scope,
                "name": name,
                "active_session_id": serde_json::Value::Null,
                "busy": false,
                "activity": serde_json::Value::Null,
                "has_error": false,
            }));
        }
    }

    pub async fn usage_report(
        &self,
        query: ziagent_harness::usage::UsageQuery,
    ) -> Result<ziagent_harness::usage::UsageReport, String> {
        let cfg = self.current_default_config();
        let custom_home = self.custom_zi_home.clone();
        let mut workspaces = vec![self.default_workspace()];
        {
            let guard = self.sessions.read().await;
            for m in guard.values() {
                workspaces.push(m.workspace.clone());
            }
        }
        tokio::task::spawn_blocking(move || match custom_home.as_deref() {
            Some(home) => {
                ziagent_harness::usage::compute_usage_report_at(home, Some(&cfg), &workspaces, &query)
            }
            None => ziagent_harness::usage::compute_usage_report(Some(&cfg), &workspaces, &query),
        })
        .await
        .map_err(|e| format!("统计模型用量失败：{e}"))?
    }

    pub fn list_model_pricing(&self) -> Result<Vec<ziagent_harness::usage::ModelPricingRule>, String> {
        match self.custom_zi_home.as_deref() {
            Some(home) => ziagent_harness::usage::list_model_pricing_at(Some(home)),
            None => ziagent_harness::usage::list_model_pricing(),
        }
    }

    pub fn upsert_model_pricing(
        &self,
        rule: ziagent_harness::usage::ModelPricingRule,
    ) -> Result<Vec<ziagent_harness::usage::ModelPricingRule>, String> {
        match self.custom_zi_home.as_deref() {
            Some(home) => ziagent_harness::usage::upsert_model_pricing_at(Some(home), rule),
            None => ziagent_harness::usage::upsert_model_pricing(rule),
        }
    }

    pub fn delete_model_pricing(
        &self,
        pattern: &str,
        provider: Option<&str>,
    ) -> Result<Vec<ziagent_harness::usage::ModelPricingRule>, String> {
        match self.custom_zi_home.as_deref() {
            Some(home) => {
                ziagent_harness::usage::delete_model_pricing_at(Some(home), pattern, provider)
            }
            None => ziagent_harness::usage::delete_model_pricing(pattern, provider),
        }
    }

    async fn shutdown_managed_and_wait(m: ManagedSession) -> PathBuf {
        let dir = m.session_dir.clone();
        let mut views = m.worker.views.clone();
        let _ = m
            .worker
            .commands
            .call(CommandRequest {
                request_id: None,
                command: Command::Shutdown,
            })
            .await;
        drop(m);
        let _ = tokio::time::timeout(std::time::Duration::from_millis(600), async {
            while !views.borrow().closed {
                if views.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
        dir
    }

    async fn remove_session_dir_checked(dir: PathBuf) -> Result<(), String> {
        tokio::task::spawn_blocking(move || -> Result<(), String> {
            let parent_ok = dir
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                == Some("sessions");
            if !parent_ok {
                return Err("只允许删除 .ziagent/sessions 下的会话目录".into());
            }
            if !dir.exists() {
                return Ok(());
            }
            let mut last_err = None;
            for _ in 0..4 {
                match std::fs::remove_dir_all(&dir) {
                    Ok(()) => return Ok(()),
                    Err(e) => {
                        last_err = Some(e);
                        std::thread::sleep(std::time::Duration::from_millis(45));
                    }
                }
            }
            Err(format!(
                "删除会话目录失败：{}",
                last_err
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "未知错误".into())
            ))
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub async fn delete_session(&self, session_id: &str) -> Result<(), String> {
        let managed = {
            let mut guard = self.sessions.write().await;
            guard.remove(session_id)
        };
        let Some(m) = managed else {
            return Err(format!("未找到活动会话：{session_id}"));
        };
        let dir = Self::shutdown_managed_and_wait(m).await;
        self.saved_meta_cache.write().await.remove(&dir);
        self.db_delete_by_directory(&dir);
        self.clear_bot_live_by_session(session_id);
        self.remove_switch_lock_for_session(session_id);
        remove_archived_record(&self.local_root, &strip_win_unc(&dir));
        Self::remove_session_dir_checked(dir).await?;
        self.notify_catalog_changed(session_id.to_owned());
        Ok(())
    }

    pub async fn delete_saved_session(
        &self,
        workspace: Option<&Path>,
        name: Option<&str>,
        session_dir: Option<&Path>,
    ) -> Result<(), String> {
        let default_ws = self.default_workspace();
        let resolved = validate_and_resolve_session_dir(workspace, &default_ws, name, session_dir)?;
        let canon = std::fs::canonicalize(&resolved).unwrap_or(resolved);
        let open_id = {
            let guard = self.sessions.read().await;
            guard.iter().find_map(|(id, m)| {
                let mc =
                    std::fs::canonicalize(&m.session_dir).unwrap_or_else(|_| m.session_dir.clone());
                (mc == canon).then(|| id.clone())
            })
        };
        if let Some(sid) = open_id {
            let managed = self.sessions.write().await.remove(&sid);
            if let Some(m) = managed {
                Self::shutdown_managed_and_wait(m).await;
                self.remove_switch_lock_for_session(&sid);
            }
        }
        self.saved_meta_cache.write().await.remove(&canon);
        self.db_delete_by_directory(&canon);
        remove_archived_record(&self.local_root, &strip_win_unc(&canon));
        Self::remove_session_dir_checked(canon).await?;
        self.notify_catalog_changed("deleted");
        Ok(())
    }

    pub fn list_archived_sessions(&self) -> Vec<ArchivedSessionRecord> {
        crate::daemon_catalog::load_archived_records(&self.local_root)
    }

    pub fn restore_archived_session(
        &self,
        unique_key: Option<&str>,
        session_dir: Option<&str>,
        session_id: Option<&str>,
    ) {
        for key in [session_dir, unique_key, session_id].into_iter().flatten() {
            remove_archived_record(&self.local_root, key);
        }
        self.notify_catalog_changed("restored");
    }

    pub async fn delete_archived_session(
        &self,
        unique_key: Option<&str>,
        workspace: Option<&Path>,
        name: Option<&str>,
        session_dir: Option<&Path>,
        session_id: Option<&str>,
    ) -> Result<(), String> {
        let dir_str = session_dir.map(strip_win_unc);
        for key in [dir_str.as_deref(), unique_key, session_id]
            .into_iter()
            .flatten()
        {
            remove_archived_record(&self.local_root, key);
        }
        let _ = self
            .delete_saved_session(workspace, name, session_dir)
            .await;
        self.notify_catalog_changed("deleted");
        Ok(())
    }

    pub async fn archive_session(
        &self,
        session_id: Option<&str>,
        workspace: Option<&Path>,
        name: Option<&str>,
        session_dir: Option<&Path>,
        title: Option<&str>,
    ) -> Result<ArchivedSessionRecord, String> {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let req_title = title.unwrap_or("").trim();
        let rec = if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty())
            && let Some(info) = {
                let guard = self.sessions.read().await;
                guard.get(sid).map(|m| {
                    let sum = m.summary();
                    (sum.name, if sum.title.is_empty() { req_title.to_owned() } else { sum.title }, sum.workspace, strip_win_unc(&m.session_dir), sum.model)
                })
            }
        {
            let (sname, stitle, sws, sdir, smodel) = info;
            let rec = ArchivedSessionRecord {
                unique_key: if !sdir.is_empty() { sdir.clone() } else { format!("{sws}::{sname}") },
                session_id: Some(sid.to_owned()),
                name: sname,
                title: stitle,
                workspace: sws,
                session_dir: sdir,
                model: smodel,
                archived_at_ms: now_ms,
            };
            add_archived_record(&self.local_root, rec.clone())?;
            self.close_session(sid).await?;
            rec
        } else {
            let default_ws = self.default_workspace();
            let resolved = validate_and_resolve_session_dir(workspace, &default_ws, name, session_dir)?;
            let canon = std::fs::canonicalize(&resolved).unwrap_or(resolved);
            let dir_str = strip_win_unc(&canon);
            let dir_name = canon.file_name().and_then(|s| s.to_str()).unwrap_or(name.unwrap_or("session")).to_owned();
            let ws_str = workspace.map(strip_win_unc).unwrap_or_else(|| strip_win_unc(&default_ws));
            let open_id = {
                let guard = self.sessions.read().await;
                guard.iter().find_map(|(id, m)| (std::fs::canonicalize(&m.session_dir).unwrap_or_else(|_| m.session_dir.clone()) == canon).then(|| id.clone()))
            };
            if let Some(sid) = open_id {
                self.close_session(&sid).await?;
            }
            let rec = ArchivedSessionRecord {
                unique_key: dir_str.clone(),
                session_id: session_id.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned),
                name: dir_name,
                title: req_title.to_owned(),
                workspace: ws_str,
                session_dir: dir_str,
                model: String::new(),
                archived_at_ms: now_ms,
            };
            add_archived_record(&self.local_root, rec.clone())?;
            rec
        };
        self.notify_catalog_changed("archived");
        Ok(rec)
    }

    pub async fn export_session_markdown(
        &self,
        session_id: Option<&str>,
        workspace: Option<&Path>,
        name: Option<&str>,
        session_dir: Option<&Path>,
        title: Option<&str>,
    ) -> Result<(String, String), String> {
        if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty())
            && let Ok(rx) = self.subscribe(sid).await
        {
            let view = rx.borrow().clone();
            let md = format_session_view_markdown(&view.session, title);
            let out_title = if !view.session.session_title.trim().is_empty() {
                view.session.session_title.clone()
            } else {
                title.unwrap_or("ZiAgent 会话").to_owned()
            };
            return Ok((md, out_title));
        }

        let resolved_dir =
            validate_and_resolve_session_dir(workspace, &self.default_workspace(), name, session_dir)?;
        let canon = std::fs::canonicalize(&resolved_dir).unwrap_or(resolved_dir);
        let already_open = {
            let guard = self.sessions.read().await;
            guard.values().find_map(|m| {
                let mc =
                    std::fs::canonicalize(&m.session_dir).unwrap_or_else(|_| m.session_dir.clone());
                (mc == canon).then(|| m.session_id.clone())
            })
        };
        if let Some(sid) = already_open
            && let Ok(rx) = self.subscribe(&sid).await
        {
            let view = rx.borrow().clone();
            let md = format_session_view_markdown(&view.session, title);
            let out_title = if !view.session.session_title.trim().is_empty() {
                view.session.session_title.clone()
            } else {
                title.unwrap_or("ZiAgent 会话").to_owned()
            };
            return Ok((md, out_title));
        }

        let summary = self
            .open_or_attach(OpenSessionParams {
                workspace: workspace.map(Path::to_path_buf),
                name: None,
                resume: None,
                session_dir: Some(canon),
                client: ClientProfile {
                    kind: ClientKind::Web,
                    interactive: false,
                    ..Default::default()
                },
                run_budget: None,
            })
            .await?;
        let res = match self.subscribe(&summary.session_id).await {
            Ok(rx) => {
                let view = rx.borrow().clone();
                let md = format_session_view_markdown(&view.session, title.or(Some(&summary.title)));
                let out_title = if !view.session.session_title.trim().is_empty() {
                    view.session.session_title.clone()
                } else if !summary.title.trim().is_empty() {
                    summary.title.clone()
                } else {
                    title.unwrap_or("ZiAgent 会话").to_owned()
                };
                Ok((md, out_title))
            }
            Err(e) => Err(e),
        };
        let _ = self.close_session(&summary.session_id).await;
        res
    }

    pub async fn list_workspaces_overview(&self) -> Value {
        let def_ws = self.default_workspace();
        tokio::task::spawn_blocking(move || {
            let canon_def = std::fs::canonicalize(&def_ws).unwrap_or(def_ws);
            let def_str = strip_win_unc(&canon_def);
            let home = user_home_dir().ok();
            let default_parent = home
                .as_ref()
                .map(|h| {
                    let p = h.join("Projects");
                    if p.is_dir() {
                        strip_win_unc(&p)
                    } else {
                        strip_win_unc(h)
                    }
                })
                .unwrap_or_default();
            let list = ziagent_harness::usage::known_chat_workspaces(&[canon_def.clone()]);
            let items: Vec<Value> = list
                .into_iter()
                .map(|p| {
                    let s = strip_win_unc(&p);
                    let leaf = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&s)
                        .to_owned();
                    let has_git = p.join(".git").exists();
                    let has_agents = p.join("AGENTS.md").is_file();
                    let saved_count = crate::session::list(&p.join(".ziagent/sessions"))
                        .map(|v| v.len())
                        .unwrap_or(0);
                    let is_def = same_workspace(&p, &canon_def);
                    serde_json::json!({
                        "path": s,
                        "name": leaf,
                        "is_default": is_def,
                        "has_git": has_git,
                        "has_agents_md": has_agents,
                        "saved_count": saved_count,
                    })
                })
                .collect();
            serde_json::json!({
                "default_workspace": def_str,
                "default_parent": default_parent,
                "workspaces": items,
            })
        })
        .await
        .unwrap_or_else(|_| {
            serde_json::json!({ "default_workspace": "", "default_parent": "", "workspaces": [] })
        })
    }

    pub async fn create_or_open_project(
        &self,
        path: Option<PathBuf>,
        parent: Option<PathBuf>,
        name: Option<String>,
        create_new: bool,
        init_git: bool,
        create_agents_md: bool,
    ) -> Result<(String, String), String> {
        let target = tokio::task::spawn_blocking(move || -> Result<(PathBuf, String), String> {
            let resolved = if let Some(p) = path.filter(|v| !v.as_os_str().is_empty()) {
                p
            } else {
                let raw_name = name.unwrap_or_default();
                let clean_name = raw_name.trim();
                if clean_name.is_empty()
                    || clean_name == "."
                    || clean_name == ".."
                    || clean_name.contains('/')
                    || clean_name.contains('\\')
                {
                    return Err("项目文件夹名称不合法".into());
                }
                let base_parent = match parent.filter(|v| !v.as_os_str().is_empty()) {
                    Some(p) => p,
                    None => {
                        let home = user_home_dir()?;
                        let proj = home.join("Projects");
                        if proj.is_dir() { proj } else { home }
                    }
                };
                base_parent.join(clean_name)
            };

            if create_new {
                std::fs::create_dir_all(&resolved)
                    .map_err(|e| format!("创建项目目录失败：{e}"))?;
                if create_agents_md {
                    let agents_path = resolved.join("AGENTS.md");
                    if !agents_path.exists() {
                        let leaf = resolved
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("Project");
                        let _ = std::fs::write(
                            &agents_path,
                            format!("# {leaf}\n\n项目上下文与工程规范说明。\n"),
                        );
                    }
                }
                if init_git && !resolved.join(".git").exists() {
                    let mut cmd = std::process::Command::new("git");
                    cmd.arg("init").current_dir(&resolved);
                    #[cfg(windows)]
                    {
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(0x0800_0000);
                    }
                    let _ = cmd.output();
                }
            } else if !resolved.is_dir() {
                return Err(format!("文件夹不存在：{}", resolved.display()));
            }
            let canon = std::fs::canonicalize(&resolved).unwrap_or(resolved);
            ziagent_harness::usage::record_known_workspace(&canon);
            let disp = strip_win_unc(&canon);
            let leaf = canon
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&disp)
                .to_owned();
            Ok((canon, leaf))
        })
        .await
        .map_err(|e| e.to_string())??;
        let disp = strip_win_unc(&target.0);
        self.notify_catalog_changed("workspace");
        Ok((disp, target.1))
    }

    pub async fn fork_session(&self, params: ForkSessionParams) -> Result<crate::daemon::SessionSummary, String> {
        let mut active_match: Option<(PathBuf, PathBuf, CommandPort)> = None;
        if let Some(ref sid) = params.session_id
            && let Some(m) = self.sessions.read().await.get(sid)
        {
            active_match = Some((m.workspace.clone(), m.session_dir.clone(), m.worker.commands.clone()));
        }
        let (workspace, source_dir) = if let Some((ws, dir, port)) = active_match {
            let _ = port.flush().await;
            (ws, dir)
        } else {
            let ws_raw = params.workspace.unwrap_or_else(|| self.default_workspace());
            let ws = std::fs::canonicalize(&ws_raw)
                .map_err(|e| format!("无法打开工作区 {}：{e}", ws_raw.display()))?;
            let dir = validate_and_resolve_session_dir(
                Some(&ws),
                &ws,
                params.name.as_deref(),
                params.session_dir.as_deref(),
            )?;
            let canon = std::fs::canonicalize(&dir).unwrap_or(dir);
            let open_port = self.sessions.read().await.values().find_map(|m| {
                let mc = std::fs::canonicalize(&m.session_dir).unwrap_or_else(|_| m.session_dir.clone());
                (mc == canon).then(|| m.worker.commands.clone())
            });
            if let Some(port) = open_port {
                let _ = port.flush().await;
            }
            (ws, canon)
        };
        let (new_id, target_dir) = Selection::Fresh.open(&workspace.join(".ziagent/sessions"))?;
        let (target_clone, title) = (target_dir.clone(), params.title);
        let fork_res = tokio::task::spawn_blocking(move || {
            ziagent_harness::fork_session_to_dir(&source_dir, &target_clone, &new_id, title.as_deref())
                .map_err(|e| format!("创建会话分支失败：{e}"))
        })
        .await
        .map_err(|e| e.to_string())?;
        if let Err(err) = fork_res {
            let _ = std::fs::remove_dir_all(&target_dir);
            return Err(err);
        }
        self.open_or_attach(OpenSessionParams {
            workspace: Some(workspace),
            session_dir: Some(target_dir),
            client: params.client,
            ..OpenSessionParams::default()
        })
        .await
    }

    pub async fn close_session(&self, session_id: &str) -> Result<(), String> {
        let managed = self.sessions.write().await.remove(session_id);
        if let Some(m) = managed {
            crate::daemon_catalog::record_busy_session_state(
                &self.local_root,
                &m.session_dir,
                &m.workspace,
                &m.name,
                false,
            );
            let _ = m.worker.commands.call(CommandRequest { request_id: None, command: Command::Shutdown }).await;
            self.saved_meta_cache.write().await.remove(&m.session_dir);
            self.clear_bot_live_by_session(session_id);
            self.remove_switch_lock_for_session(session_id);
            self.notify_catalog_changed(session_id.to_owned());
        }
        Ok(())
    }

    pub async fn shutdown_all(&self) {
        #[cfg(feature = "serve")]
        self.peer_mesh.shutdown().await;
        let drained: Vec<ManagedSession> = self.sessions.write().await.drain().map(|(_, v)| v).collect();
        let mut recovery_records = Vec::new();
        for m in &drained {
            if !m.hidden_from_catalog && m.worker.views.borrow().session.busy {
                recovery_records.push(crate::daemon_catalog::ActiveSessionRecord {
                    name: m.name.clone(),
                    workspace: crate::daemon_catalog::strip_win_unc(&m.workspace),
                    session_dir: crate::daemon_catalog::strip_win_unc(&m.session_dir),
                    was_busy: true,
                    updated_ms: crate::daemon_catalog::now_epoch_ms(),
                });
            }
        }
        crate::daemon_catalog::write_restart_recovery_records(&self.local_root, &recovery_records);
        for m in drained {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                m.worker.commands.shutdown_for_restart(),
            )
            .await;
        }
    }

    /// 守护进程启动时主动加载上次崩溃或重启前仍在运行中的会话并自动续跑中断回合。
    pub async fn resume_interrupted_sessions(&self) -> usize {
        let records = crate::daemon_catalog::take_recovery_records(&self.local_root);
        if records.is_empty() {
            return 0;
        }
        // 最多 4 路并行打开会话（每个会话要等 worker 加载完历史），计数与逐个续跑语义一致。
        use futures::StreamExt as _;
        let mgr = self;
        let mut stream = futures::stream::iter(records)
            .map(move |rec| async move {
                let ws = PathBuf::from(&rec.workspace);
                let sdir = PathBuf::from(&rec.session_dir);
                let Ok(summary) = mgr
                    .open_or_attach(OpenSessionParams {
                        workspace: ws.is_dir().then_some(ws),
                        session_dir: Some(sdir),
                        client: ClientProfile {
                            kind: ClientKind::Desktop,
                            interactive: true,
                            supports_images: true,
                            sidebar_preview: true,
                            visual_components: false,
                            prompt_hint: None,
                            ..Default::default()
                        },
                        ..Default::default()
                    })
                    .await
                else {
                    return false;
                };
                let should_retry = mgr.subscribe(&summary.session_id).await.ok().is_some_and(|rx| {
                    let s = &rx.borrow().session;
                    !s.busy
                        && s.pending_question.is_none()
                        && matches!(s.outcome.as_deref(), Some("已中断") | None)
                });
                if should_retry {
                    let _ = mgr
                        .dispatch(
                            &summary.session_id,
                            CommandRequest {
                                request_id: None,
                                command: Command::RetryInterrupted,
                            },
                        )
                        .await;
                }
                true
            })
            .buffer_unordered(4);
        let mut resumed = 0usize;
        while let Some(done) = stream.next().await {
            if done {
                resumed += 1;
            }
        }
        resumed
    }

    pub fn get_bot_settings(&self) -> Result<BotGlobalSettings, String> {
        ziagent_harness::agents::get_bot_settings()
    }

    pub fn update_bot_settings(&self, req: BotSettingsUpdate) -> Result<BotGlobalSettings, String> {
        let saved = ziagent_harness::agents::update_bot_settings(req)?;
        let _ = self.bot_events_tx.send(serde_json::json!({
            "kind": "bot_settings_updated",
            "settings": &saved,
        }));
        Ok(saved)
    }

    /// 打开或恢复某个持久 Bot 的专属单聊会话（工作区遵循 Bot 单独覆写 -> 全局 Bot 默认路径 -> ~/.ziagent/bot-workspace）。
    pub async fn open_bot_session(
        &self,
        scope: &str,
        name: &str,
        new_topic: bool,
        client_kind: ClientKind,
    ) -> Result<(SessionSummary, BotSummary), String> {
        self.open_bot_session_topic(scope, name, new_topic, None, client_kind)
            .await
    }

    pub async fn open_bot_session_topic(
        &self,
        scope: &str,
        name: &str,
        new_topic: bool,
        topic: Option<&str>,
        client_kind: ClientKind,
    ) -> Result<(SessionSummary, BotSummary), String> {
        let Some((bot, _)) = self.get_bot(scope, name)? else {
            return Err(format!("未找到 Bot：{scope}:{name}"));
        };
        let workspace =
            ziagent_harness::agents::resolve_bot_workspace(bot.default_workspace.as_deref())?;
        let cur_ws = self.default_workspace();
        let bot_folder = ziagent_harness::agents::bot_folder_for_workspace(&cur_ws, scope, name)?;
        let bot_sessions_root = bot_folder.join("sessions");
        std::fs::create_dir_all(&bot_sessions_root)
            .map_err(|e| format!("无法初始化 Bot 会话目录：{e}"))?;

        let requested_topic = topic
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(t) = requested_topic
            && !crate::protocol::valid_topic_name(t)
        {
            return Err("Bot 话题名称无效".into());
        }

        let active_bot_topic = if !new_topic && requested_topic.is_none() {
            let live_sid = self
                .bot_live_states
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .get(&(scope.to_owned(), name.to_owned()))
                .map(|rt| rt.session_id.clone());
            if let Some(sid) = live_sid {
                self.sessions
                    .read()
                    .await
                    .get(&sid)
                    .and_then(|m| m.session_dir.file_name())
                    .and_then(|s| s.to_str())
                    .map(str::to_owned)
            } else {
                None
            }
        } else {
            None
        };

        let topic_name = if let Some(t) = requested_topic {
            t.to_owned()
        } else if new_topic {
            format!("topic_{}", crate::group_store::now_ms())
        } else if let Some(open_topic) = active_bot_topic {
            open_topic
        } else {
            let archived = crate::protocol::read_archived_bot_topics(&bot_folder);
            let mut existing = crate::session::list(&bot_sessions_root).unwrap_or_default();
            existing.retain(|t| !archived.contains(t));
            existing.sort_by_key(|t| {
                std::cmp::Reverse(
                    ziagent_harness::saved_session_modified(&bot_sessions_root.join(t))
                        .ok()
                        .flatten()
                        .and_then(|st| st.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0),
                )
            });
            existing
                .into_iter()
                .next()
                .unwrap_or_else(|| "default".to_owned())
        };
        let session_dir = bot_sessions_root.join(&topic_name);
        let existed_before = session_dir.exists();
        let display = bot
            .display_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&bot.name)
            .to_owned();
        let base_persona = ziagent_harness::agents::compose_bot_persona_prompt(&cur_ws, &bot);
        let persona = format!(
            "{base_persona}\n\n\
            Bot 与群聊协作能力：如需创建或联系其他持久 Bot，或开展多角色协同群聊，可调用 `bot_group` 工具（list_bots / create_bot / message_bot / list_groups / create_group / send_message）。"
        );
        let caller_ref = crate::group_store::BotRef {
            scope: scope.to_owned(),
            name: name.to_owned(),
        };
        let session_label = format!("bot-{scope}-{name}-{topic_name}");
        let (session_id, _port, views) = self
            .open_managed_session(
                session_label.clone(),
                workspace.clone(),
                session_dir,
                ClientProfile {
                    kind: client_kind,
                    interactive: true,
                    supports_images: true,
                    sidebar_preview: client_kind == ClientKind::Desktop,
                    visual_components: false,
                    prompt_hint: None,
                    ..Default::default()
                },
                Some(persona),
                bot.model.clone(),
                bot.effort.clone(),
                None,
                None,
                Some((self.groups.bot_group_handler(Some(caller_ref)), false)),
                Some((bot.clone(), bot_folder)),
            )
            .await?;
        let ready_view = views.borrow().clone();
        let mut summary = summary_from_view(&session_label, &workspace, &ready_view, Some(&session_id));
        if summary.title.trim().is_empty() {
            summary.title = if topic_name == "default" {
                format!("{display} · 默认对话")
            } else {
                format!("{display} · 新话题")
            };
        }
        let mut bot_out = bot;
        self.overlay_bot_live(&mut bot_out);
        if new_topic || !existed_before {
            let _ = self.bot_events_tx.send(serde_json::json!({
                "kind": "bot_sessions_changed",
                "scope": scope,
                "name": name,
            }));
        }
        Ok((summary, bot_out))
    }

    pub async fn list_bot_sessions(
        &self,
        scope: &str,
        name: &str,
        include_archived: bool,
    ) -> Result<Vec<BotSessionRecord>, String> {
        let cur_ws = self.default_workspace();
        let mut records = crate::protocol::list_bot_sessions_on_disk(
            &cur_ws,
            scope,
            name,
            include_archived,
        )?;
        let bot_folder = ziagent_harness::agents::bot_folder_for_workspace(&cur_ws, scope, name)?;
        let archived_set = crate::protocol::read_archived_bot_topics(&bot_folder);
        let sessions_root = bot_folder.join("sessions");
        let canon_root = std::fs::canonicalize(&sessions_root).unwrap_or(sessions_root);
        let guard = self.sessions.read().await;
        for managed in guard.values() {
            let m_canon = std::fs::canonicalize(&managed.session_dir)
                .unwrap_or_else(|_| managed.session_dir.clone());
            let Ok(rel) = m_canon.strip_prefix(&canon_root) else {
                continue;
            };
            let Some(topic) = rel.to_str().filter(|t| crate::protocol::valid_topic_name(t)) else {
                continue;
            };
            let is_archived = archived_set.contains(topic);
            if is_archived && !include_archived {
                continue;
            }
            let view = managed.worker.views.borrow().clone();
            if view.closed {
                continue;
            }
            let live_title = view.session.session_title.trim();
            let live_ms = view.session.last_request_ms;
            if let Some(existing) = records.iter_mut().find(|r| r.topic == topic) {
                existing.session_id = managed.session_id.clone();
                existing.busy = view.session.busy;
                if !live_title.is_empty() {
                    existing.title = live_title.to_owned();
                }
                if live_ms > existing.updated_ms {
                    existing.updated_ms = live_ms;
                }
            } else {
                records.push(BotSessionRecord {
                    topic: topic.to_owned(),
                    title: if !live_title.is_empty() {
                        live_title.to_owned()
                    } else if topic == "default" {
                        "默认对话".to_owned()
                    } else {
                        "新话题".to_owned()
                    },
                    session_id: managed.session_id.clone(),
                    updated_ms: if live_ms > 0 {
                        live_ms
                    } else {
                        crate::group_store::now_ms()
                    },
                    turn_count: 0,
                    busy: view.session.busy,
                    archived: is_archived,
                });
            }
        }
        records.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms).then_with(|| b.topic.cmp(&a.topic)));
        Ok(records)
    }

    pub async fn rename_bot_session(
        &self,
        scope: &str,
        name: &str,
        topic: &str,
        title: &str,
    ) -> Result<Vec<BotSessionRecord>, String> {
        let cur_ws = self.default_workspace();
        let topic_dir = crate::protocol::bot_session_dir_for_topic(&cur_ws, scope, name, topic)?;
        let canon_topic = std::fs::canonicalize(&topic_dir).unwrap_or(topic_dir);
        let active_sid = {
            let guard = self.sessions.read().await;
            guard.values().find_map(|m| {
                let m_canon = std::fs::canonicalize(&m.session_dir)
                    .unwrap_or_else(|_| m.session_dir.clone());
                (m_canon == canon_topic && !m.worker.views.borrow().closed)
                    .then(|| m.session_id.clone())
            })
        };
        if let Some(sid) = active_sid {
            let reply = self
                .dispatch(
                    &sid,
                    CommandRequest {
                        request_id: None,
                        command: Command::RenameSession {
                            title: title.to_owned(),
                        },
                    },
                )
                .await?;
            if let Err(f) = reply {
                return Err(f.message);
            }
        } else {
            crate::protocol::rename_bot_topic_on_disk(&cur_ws, scope, name, topic, title)?;
        }
        let _ = self.bot_events_tx.send(serde_json::json!({
            "kind": "bot_sessions_changed",
            "scope": scope,
            "name": name,
        }));
        self.list_bot_sessions(scope, name, true).await
    }

    pub async fn archive_bot_session(
        &self,
        scope: &str,
        name: &str,
        topic: &str,
        archived: bool,
    ) -> Result<Vec<BotSessionRecord>, String> {
        let cur_ws = self.default_workspace();
        if archived {
            let topic_dir = crate::protocol::bot_session_dir_for_topic(&cur_ws, scope, name, topic)?;
            let canon_topic = std::fs::canonicalize(&topic_dir).unwrap_or(topic_dir);
            let active = {
                let guard = self.sessions.read().await;
                guard.values().find_map(|m| {
                    let m_canon = std::fs::canonicalize(&m.session_dir)
                        .unwrap_or_else(|_| m.session_dir.clone());
                    (m_canon == canon_topic && !m.worker.views.borrow().closed)
                        .then(|| (m.session_id.clone(), m.worker.views.borrow().session.busy))
                })
            };
            if let Some((sid, busy)) = active {
                if busy {
                    return Err("Bot 正在执行该话题，请先停止后再收纳".into());
                }
                let _ = self.close_session(&sid).await;
            }
        }
        crate::protocol::set_bot_topic_archived(&cur_ws, scope, name, topic, archived)?;
        let _ = self.bot_events_tx.send(serde_json::json!({
            "kind": "bot_sessions_changed",
            "scope": scope,
            "name": name,
        }));
        self.list_bot_sessions(scope, name, true).await
    }

    pub async fn delete_bot_session(
        &self,
        scope: &str,
        name: &str,
        topic: &str,
    ) -> Result<bool, String> {
        let cur_ws = self.default_workspace();
        let topic_dir = crate::protocol::bot_session_dir_for_topic(&cur_ws, scope, name, topic)?;
        let canon_topic = std::fs::canonicalize(&topic_dir).unwrap_or(topic_dir);
        let active = {
            let guard = self.sessions.read().await;
            guard.values().find_map(|m| {
                let m_canon = std::fs::canonicalize(&m.session_dir)
                    .unwrap_or_else(|_| m.session_dir.clone());
                (m_canon == canon_topic && !m.worker.views.borrow().closed)
                    .then(|| (m.session_id.clone(), m.worker.views.borrow().session.busy))
            })
        };
        if let Some((sid, busy)) = active {
            if busy {
                return Err("Bot 正在执行该话题，请先停止后再删除".into());
            }
            self.close_session(&sid).await?;
        }
        let deleted = crate::protocol::delete_bot_topic_on_disk(&cur_ws, scope, name, topic)?;
        let _ = self.bot_events_tx.send(serde_json::json!({
            "kind": "bot_sessions_changed",
            "scope": scope,
            "name": name,
        }));
        Ok(deleted)
    }

    /// 向持久 Bot 派发消息：校验 Bot 存在、登记 AgentBus 投递，并投递到其专属命名会话。
    pub async fn dispatch_to_bot(
        &self,
        scope: &str,
        name: &str,
        prompt: String,
        origin: EntrypointProfile,
        urgent: bool,
    ) -> Result<Value, String> {
        self.dispatch_to_bot_topic(scope, name, prompt, origin, urgent, false)
            .await
    }

    pub async fn dispatch_to_bot_topic(
        &self,
        scope: &str,
        name: &str,
        prompt: String,
        origin: EntrypointProfile,
        urgent: bool,
        new_topic: bool,
    ) -> Result<Value, String> {
        let Some((bot, _)) = self.get_bot(scope, name)? else {
            return Err(format!("未找到 Bot：{scope}:{name}"));
        };
        if prompt.trim().is_empty() {
            return Err("发送给 Bot 的消息不能为空".into());
        }
        let report = self
            .send_bus_envelope(crate::agent_bus::BusEnvelope {
                id: String::new(),
                from_session: "control".into(),
                from_handle: format!("{:?}", origin.kind).to_lowercase(),
                target: crate::agent_bus::BusTarget::Bot {
                    name: name.to_owned(),
                    scope: scope.to_owned(),
                },
                kind: ziagent_harness::agent_comms::EnvelopeKind::Directive,
                urgent,
                summary: prompt.clone(),
                refs: Vec::new(),
                proof: ziagent_harness::agent_comms::ProofStatus::Unverified,
                created_at_ms: 0,
            })
            .await?;
        let client_kind = if origin.kind == ziagent_harness::entrypoint::EntrypointKind::Desktop {
            ClientKind::Desktop
        } else {
            ClientKind::MobileBotAdmin
        };
        let (summary, _) = self
            .open_bot_session_topic(scope, name, new_topic, None, client_kind)
            .await?;
        let reply = self
            .dispatch_from(
                &summary.session_id,
                Some(origin),
                CommandRequest {
                    request_id: Some(format!("bot-{}", uuid::Uuid::new_v4().simple())),
                    command: Command::Submit {
                        text: prompt,
                        images: Vec::new(),
                        attachments: Vec::new(),
                        mode: if urgent {
                            ziagent_harness::command_service::InputMode::Steer
                        } else {
                            ziagent_harness::command_service::InputMode::Queue
                        },
                        effort: bot.effort.clone(),
                    },
                },
            )
            .await?;
        match reply {
            Ok(r) => Ok(serde_json::json!({
                "bot": bot,
                "session_id": summary.session_id,
                "bus_envelope_id": report.envelope_id,
                "reply": r,
            })),
            Err(f) => Err(f.message),
        }
    }

    pub fn personal_memory(&self, query: &str, limit: usize) -> Result<Value, String> {
        ziagent_harness::list_global_user_memory(query, limit)
    }
}

#[cfg(test)]
mod resident_cap_tests {
    use super::*;

    fn candidates(specs: &[(&str, u64)]) -> Vec<(String, u64)> {
        specs.iter().map(|(sid, ms)| (sid.to_string(), *ms)).collect()
    }

    #[test]
    fn parse_max_resident_sessions_env() {
        assert_eq!(parse_max_resident_sessions(None), 2);
        assert_eq!(parse_max_resident_sessions(Some("5")), 5);
        assert_eq!(parse_max_resident_sessions(Some(" 3 ")), 3);
        assert_eq!(parse_max_resident_sessions(Some("0")), 0);
        assert_eq!(parse_max_resident_sessions(Some("-1")), -1);
        assert_eq!(parse_max_resident_sessions(Some("abc")), 2);
    }

    #[test]
    fn cap_evicts_least_recently_active_first() {
        let c = candidates(&[
            ("newest", 300),
            ("oldest", 100),
            ("middle", 200),
            ("oldest2", 50),
        ]);
        // 上限2：驱逐最久未活跃的2个（50,100），与输入顺序无关。
        assert_eq!(
            resident_cap_victims(&c, 2),
            vec!["oldest2".to_string(), "oldest".to_string()]
        );
        // 未超上限不驱逐。
        assert!(resident_cap_victims(&c, 4).is_empty());
        assert!(resident_cap_victims(&c, 9).is_empty());
    }

    #[test]
    fn cap_unlimited_when_zero_or_negative() {
        let c = candidates(&[("a", 1), ("b", 2), ("c", 3)]);
        assert!(resident_cap_victims(&c, 0).is_empty());
        assert!(resident_cap_victims(&c, -5).is_empty());
    }

    #[test]
    fn exempt_sessions_are_not_counted_nor_evicted() {
        // 豁免口径：仅忙碌/待答；有订阅者不再豁免计数（订阅会话由调用方按空闲 120 秒门槛控制进入候选）。
        assert!(resident_cap_exempt(true, false, 0));
        assert!(resident_cap_exempt(false, true, 0));
        assert!(!resident_cap_exempt(false, false, 1));
        assert!(!resident_cap_exempt(false, false, 0));
        // 5 个常驻里最旧的是豁免者（忙碌，不计数），其余 4 个计数（含订阅空闲会话）、上限 2 驱逐最旧的 2 个。
        let all: Vec<(&str, u64, bool)> = vec![
            ("busy-exempt", 10, true),
            ("subscribed-idle", 20, false),
            ("idle-old", 30, false),
            ("idle-mid", 40, false),
            ("idle-new", 50, false),
        ];
        let counted: Vec<(String, u64)> = all
            .iter()
            .filter(|(_, _, exempt)| !exempt)
            .map(|(sid, ms, _)| (sid.to_string(), *ms))
            .collect();
        assert_eq!(
            resident_cap_victims(&counted, 2),
            vec!["subscribed-idle".to_string(), "idle-old".to_string()]
        );
    }
}
