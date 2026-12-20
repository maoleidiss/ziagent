use std::collections::HashMap;
use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use iroh::{EndpointAddr, TransportAddr};
use iroh::endpoint::Connection;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::{
    MAX_PUSH_FRAME_BYTES, MobileNetClient, PushAuthHeader, PushControlOp, STREAM_PUSH,
    ZI_MOBILE_ALPN, conn_direct_addrs, inspect_conn_path, is_lan_ip, probe_now_ms,
    write_stream_header_json,
};

#[derive(Default)]
struct SlotSettlement {
    rev: u64,
    busy: bool,
    has_partial: bool,
    has_tools: bool,
    has_pending: bool,
}

impl SlotSettlement {
    fn is_idle_stable(&self) -> bool {
        self.rev > 0 && !self.busy && !self.has_partial && !self.has_tools && !self.has_pending
    }
}

impl MobileNetClient {
    pub(crate) async fn supervisor_loop(&self) {
        let mut backoff_ms = 250u64;
        let mut target = self.push_gen.load(Ordering::Acquire);
        while !self.stop_flag.load(Ordering::Acquire) {
            if self.config.lock().await.is_none() { break; }
            let generation = self.push_gen.load(Ordering::Acquire);
            if target != generation {
                target = generation;
                backoff_ms = 250;
            }
            match self.ensure_connected().await {
                Ok(conn) => {
                    let id = conn.stable_id();
                    if self.run_push_session(conn, generation).await { backoff_ms = 250; }
                    let _gate = self.configure_gate.lock().await;
                    let mut current = self.conn.lock().await;
                    if generation != self.push_gen.load(Ordering::Acquire) { continue; }
                    *self.push_ctrl.lock().await = None;
                    if let Some(active) = current.as_ref() {
                        // 已有探针接管时直接在新连接上重放，旧流不得回写离线。
                        if active.stable_id() != id { continue; }
                        if active.close_reason().is_some() { *current = None; }
                    }
                    drop(current);
                    if !self.stop_flag.load(Ordering::Acquire) {
                        self.set_telemetry(|t| {
                            t.state = "reconnecting".into();
                            t.path_type = "offline".into();
                        });
                    }
                }
                Err(err) => {
                    let _gate = self.configure_gate.lock().await;
                    if generation != self.push_gen.load(Ordering::Acquire) { continue; }
                    // 不再每两次失败就 network_change：那会重置 NAT 映射与选路，
                    // 反而让直连更难成立；真实网络切换由系统网卡事件驱动。
                    self.set_telemetry(|t| {
                        t.state = "reconnecting".into();
                        t.path_type = "offline".into();
                        t.last_error = Some(err);
                    });
                }
            }
            if self.stop_flag.load(Ordering::Acquire) { break; }
            // 前台恢复/真实换网可抢跑一次，但只有稳定推送才重置连续失败退避。
            let cap = if self.events.ui_active.load(Ordering::Acquire) { 8_000 } else { 30_000 };
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(backoff_ms.min(cap))) => {}
                _ = self.wake_reconnect.notified() => {}
            }
            backoff_ms = (backoff_ms * 2).min(30_000);
        }
    }

    // 同一临界区内截取订阅、预排重放再发布写端。实时变更只能排在重放之后；锁不跨网络等待。
    pub(super) async fn prepare_push(&self, my_gen: u64, tx: &mpsc::Sender<Value>) -> Option<PushAuthHeader> {
        let _gate = self.configure_gate.lock().await;
        if my_gen != self.push_gen.load(Ordering::Acquire) { return None; }
        let cfg = self.config.lock().await.clone()?;
        let sids = self.subscribed_sessions.lock().await.clone();
        let revs = self.settled_revs.lock().await;
        let rev = |sid: &String| revs.get(&(cfg.peer_endpoint_id.clone(), sid.clone())).copied();
        // The server counts auth as slot zero and evicts from the front. Replay oldest
        // first or the next live subscription evicts the most recent session instead.
        let first = sids.first().or(cfg.session_id.as_ref());
        let auth = PushAuthHeader {
            token: cfg.device_token,
            session_id: first.cloned(),
            known_rev: first.and_then(rev),
            known_catalog_epoch: self.host_catalog_epochs.lock().await.get(&cfg.peer_endpoint_id).copied(),
        };
        for sid in sids.iter().skip(1) {
            let op = PushControlOp::SubscribeSession { session_id: sid.clone(), known_rev: rev(sid) };
            tx.try_send(serde_json::to_value(op).ok()?).ok()?;
        }
        for gid in self.subscribed_groups.lock().await.iter() {
            let op = PushControlOp::SubscribeGroup { group_id: gid.clone() };
            tx.try_send(serde_json::to_value(op).ok()?).ok()?;
        }
        *self.push_ctrl.lock().await = Some(tx.clone());
        Some(auth)
    }

    // 返回是否已稳定收帧，用于区分正常断线和反复握手后立即 EOF。
    async fn run_push_session(&self, conn: Connection, my_gen: u64) -> bool {
        let Some(cfg) = self.config.lock().await.clone() else { return false; };
        if my_gen != self.push_gen.load(Ordering::Acquire)
            || cfg.peer_endpoint_id.trim().parse::<iroh::EndpointId>().ok() != Some(conn.remote_id())
        { return false; }
        let Ok(Ok((mut send, mut recv))) = tokio::time::timeout(Duration::from_secs(15), conn.open_bi()).await else { return false; };
        let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<Value>(24);
        let Some(auth) = self.prepare_push(my_gen, &ctrl_tx).await else { return false; };
        // 新 Push 会话从零开始统计实测 RTT/抖动，避免上一条连接的样本污染诊断。
        *self.ping_rtt_ema.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.ping_jitter_ema.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.set_telemetry(|t| {
            t.ping_rtt_ms = None;
            t.jitter_ms = None;
        });
        if write_stream_header_json(&mut send, STREAM_PUSH, &auth).await.is_err()
            || my_gen != self.push_gen.load(Ordering::Acquire) { return false; }
        let generation = self.push_gen.clone();
        let writer_task = tokio::spawn(async move {
            while let Some(val) = ctrl_rx.recv().await {
                if my_gen != generation.load(Ordering::Acquire) { break; }
                if ziagent_iroh_wire::write_len_prefixed_json(&mut send, &val)
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });

        // 独立读帧任务独占 `RecvStream`，严禁将非 cancel-safe 的 `read_exact` 放入 `tokio::select!`
        // 超限帧：wire 层 `read_len_prefixed` 对 `len > MAX_PUSH_FRAME_BYTES` 先分块排空
        // 帧体再返回 `None`（保流内对齐）。本任务随之结束、`frame_tx` 关闭，
        // 主循环 `frame_rx.recv()` 得到 `None` 后 break 断开会话并走重连恢复；服务端
        // 发送守卫保证正常帧不超限，该路径仅作防御性终止，无需在此层做续读恢复。
        let (frame_tx, mut frame_rx) = mpsc::channel::<Vec<u8>>(64);
        let reader_task = tokio::spawn(async move {
            while let Some(buf) =
                ziagent_iroh_wire::read_len_prefixed(&mut recv, MAX_PUSH_FRAME_BYTES).await
            {
                if frame_tx.send(buf).await.is_err() {
                    break;
                }
            }
        });

        // 上报自身 STUN 实测公网候选：电脑端据此在中继会话期间按端口窗口发起对称 NAT 打洞。
        {
            let guard = self.ep_state.lock().await;
            if let Some(st) = guard.as_ref() {
                if !st.externals.is_empty() {
                    if let Ok(v) = serde_json::to_value(PushControlOp::DirectCandidates {
                        addrs: st.externals.iter().map(|a| a.to_string()).collect(),
                        symmetric: st.nat_symmetric,
                    }) {
                        let _ = ctrl_tx.try_send(v);
                    }
                }
            }
        }

        let mut path_tick = tokio::time::interval(Duration::from_secs(3));
        path_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_rx = tokio::time::Instant::now();
        let mut last_ping = tokio::time::Instant::now();
        let mut lan_probe_task: Option<tokio::task::JoinHandle<(Option<Connection>, u8, bool)>> =
            None;
        let mut slot_states: HashMap<String, SlotSettlement> = HashMap::new();
        let mut ready_at = None;
        let mut timeout_probe = false;

        loop {
            tokio::select! {
                _ = conn.closed() => break,
                _ = ctrl_tx.closed() => break,
                _ = self.wake_reconnect.notified() => {
                    let _gate = self.configure_gate.lock().await;
                    if self.stop_flag.load(Ordering::Acquire) || my_gen != self.push_gen.load(Ordering::Acquire) {
                        break;
                    }
                    if ready_at.is_some() && !self.refresh_path_telemetry(&conn).await { break; }
                    if !timeout_probe && last_ping.elapsed() >= Duration::from_secs(1) {
                        let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
                        let _ = ctrl_tx.try_send(json!({ "op": "ping", "ts": ts }));
                        last_ping = tokio::time::Instant::now();
                    }
                }
                _ = path_tick.tick() => {
                    let _gate = self.configure_gate.lock().await;
                    if self.stop_flag.load(Ordering::Acquire) || my_gen != self.push_gen.load(Ordering::Acquire) {
                        break;
                    }
                    if ready_at.is_some() && !self.refresh_path_telemetry(&conn).await { break; }
                    self.conns.lock().await.retain(|_, c| c.close_reason().is_none());
                    let ui_active = self.events.ui_active.load(Ordering::Acquire);
                    let timeout_dur = Duration::from_secs(if ui_active { 20 } else { 35 });
                    let probe_idle = Duration::from_secs(if ui_active { 8 } else { 15 });
                    let ping_gap = Duration::from_millis(if ui_active { 2_500 } else { 8_000 });
                    // 休眠恢复可能跳过整个探活窗口，至少给一次新 ping 的应答机会。
                    if timeout_probe && last_ping.elapsed() >= Duration::from_secs(3) {
                        conn.close(0u32.into(), b"ping-timeout");
                        break;
                    }
                    if !timeout_probe && (last_rx.elapsed() >= timeout_dur ||
                        (last_rx.elapsed() >= probe_idle && last_ping.elapsed() >= ping_gap)) {
                        timeout_probe = last_rx.elapsed() >= timeout_dur;
                        let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
                        if ctrl_tx.try_send(json!({ "op": "ping", "ts": ts })).is_err() { break; }
                        last_ping = tokio::time::Instant::now();
                    }
                    // 直连钉住升级（局域网探针泛化到远程）：中继会话期间周期探直连——先走已知地址直连、
                    // 再凭身份经地址发现与中继牵引打洞，探通且选路落到直连才无缝接管，失败退避重试
                    // （前台 20s 起、后台 60s 起、10 分钟封顶，网络切换清零）。稳态默认路径是直连，
                    // 中继只承担打洞牵引与直连物理不可达时的兜底。
                    if ready_at.is_none() || self.loopback_only || lan_probe_task.is_some()
                        || self.telemetry.read().unwrap_or_else(|e| e.into_inner()).path_type != "relay"
                    { continue; }
                    let probe_due = {
                        let mut guard = self
                            .direct_probe_state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let entry = guard
                            .entry(cfg.peer_endpoint_id.clone())
                            .or_insert((0, 0));
                        let base = if ui_active { 20_000u64 } else { 60_000u64 };
                        let required = (base << entry.1.min(4)).min(600_000);
                        if probe_now_ms().saturating_sub(entry.0) >= required {
                            entry.0 = probe_now_ms();
                            true
                        } else {
                            false
                        }
                    };
                    if probe_due && let Ok(pid) = iroh::EndpointId::from_str(cfg.peer_endpoint_id.trim())
                    {
                        let Some(cfg_now) = self.config.lock().await.clone() else { break; };
                        if cfg_now.peer_endpoint_id != cfg.peer_endpoint_id { break; }
                        let mut probe_addrs: Vec<SocketAddr> = cfg_now
                            .direct_addrs
                            .iter()
                            .filter_map(|s| SocketAddr::from_str(s.trim()).ok())
                            .collect();
                        for sa_text in conn_direct_addrs(&conn) {
                            if let Ok(sa) = SocketAddr::from_str(sa_text.trim())
                                && !probe_addrs.contains(&sa)
                            {
                                probe_addrs.push(sa);
                            }
                        }
                        // 全局 IPv6 候选置前：双边都有公网 v6 时它不受 NAT 映射漂移影响，是最稳的直连路径。
                        probe_addrs.sort_by_key(|sa| match sa.ip() {
                            std::net::IpAddr::V6(v6) if !v6.is_unique_local() && !v6.is_loopback() => 0,
                            std::net::IpAddr::V4(_) if !is_lan_ip(sa.ip()) => 1,
                            _ => 2,
                        });
                        // 每轮探针前刷新上报候选（端口随映射漂移，电脑端窗口据此重新打洞）。
                        let ep = {
                            let guard = self.ep_state.lock().await;
                            let Some(st) = guard.as_ref() else { break; };
                            if !st.externals.is_empty()
                                && let Ok(v) = serde_json::to_value(PushControlOp::DirectCandidates {
                                    addrs: st.externals.iter().map(|a| a.to_string()).collect(),
                                    symmetric: st.nat_symmetric,
                                }) {
                                let _ = ctrl_tx.try_send(v);
                            }
                            st.endpoint.clone()
                        };
                        lan_probe_task = Some(tokio::spawn(async move {
                            // 阶段一：已知地址逐个直连（不经中继）：逐地址独立尝试，使每个候选都在对称 NAT 上
                            // 建立自己对应的映射留待双向打通，命中即返回。
                            for sa in probe_addrs.iter().take(4) {
                                let addr = EndpointAddr::new(pid).with_ip_addr(*sa);
                                if let Ok(Ok(c)) = tokio::time::timeout(
                                    Duration::from_millis(2500),
                                    ep.connect(addr, ZI_MOBILE_ALPN),
                                )
                                .await
                                {
                                    let (settled, _) = probe_settled_direct(&c, 2_500).await;
                                    if settled {
                                        return (Some(c), 1, true);
                                    }
                                    c.close(0u32.into(), b"probe-not-direct");
                                }
                            }
                            // 阶段二：仅身份连接，地址发现给出最新地址并经中继牵引打洞；
                            // 打洞选路可达十余秒，等待窗口放宽到 12 秒（期间中继主连接不受影响）。
                            if let Ok(Ok(c)) = tokio::time::timeout(
                                Duration::from_secs(8),
                                ep.connect(EndpointAddr::new(pid), ZI_MOBILE_ALPN),
                            )
                            .await
                            {
                                let (settled, saw_direct) = probe_settled_direct(&c, 12_000).await;
                                if settled {
                                    return (Some(c), 2, saw_direct);
                                }
                                c.close(0u32.into(), b"probe-not-direct");
                                return (None, 2, saw_direct);
                            }
                            (None, 2, false)
                        }));
                    }
                }
                probe_res = async {
                    match &mut lan_probe_task {
                        Some(h) => h.await,
                        None => std::future::pending().await,
                    }
                } => {
                    lan_probe_task = None;
                    let _gate = self.configure_gate.lock().await;
                    if my_gen != self.push_gen.load(Ordering::Acquire) { break; }
                    let fail_peer = cfg.peer_endpoint_id.clone();
                    let stamp_failure =
                        |state: &std::sync::Mutex<HashMap<String, (u64, u32)>>| {
                            let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
                            let e = g.entry(fail_peer.clone()).or_insert((0, 0));
                            e.0 = probe_now_ms();
                            e.1 = e.1.saturating_add(1);
                        };
                    match probe_res {
                        Ok((Some(new_conn), stage, _)) => {
                            let (next_path, next_rtt) = inspect_conn_path(&new_conn);
                            if next_path != "relay" && next_path != "offline" {
                                self.direct_probe_state
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .remove(&cfg.peer_endpoint_id);
                                self.apply_discovered_direct_addrs(&cfg, &new_conn).await;
                                self.conns.lock().await.insert(cfg.peer_endpoint_id.clone(), new_conn.clone());
                                *self.conn.lock().await = Some(new_conn);
                                self.set_telemetry(|t| {
                                    t.state = "connected".into();
                                    t.path_type = next_path;
                                    t.rtt_ms = next_rtt;
                                    t.probe_last = format!("direct-ok·s{stage}");
                                });
                                conn.close(0u32.into(), b"upgrade-direct");
                                break;
                            }
                            new_conn.close(0u32.into(), b"probe-not-direct");
                            stamp_failure(&self.direct_probe_state);
                        }
                        Ok((None, stage, saw_direct)) => {
                            stamp_failure(&self.direct_probe_state);
                            self.set_telemetry(|t| {
                                t.probe_last = if saw_direct {
                                    format!("seen-direct-not-selected·s{stage}")
                                } else {
                                    format!("fail·s{stage}")
                                };
                            });
                        }
                        _ => stamp_failure(&self.direct_probe_state),
                    }
                }
                frame = frame_rx.recv() => match frame {
                    Some(raw) => {
                        let _gate = self.configure_gate.lock().await;
                        if my_gen != self.push_gen.load(Ordering::Acquire) { break; }
                        last_rx = tokio::time::Instant::now();
                        timeout_probe = false;
                        if let Ok(text) = std::str::from_utf8(&raw) {
                            if ready_at.is_none() {
                                if !serde_json::from_str::<Value>(text).is_ok_and(|v| v["type"] == "hello")
                                    || !self.refresh_path_telemetry(&conn).await { break; }
                                ready_at = Some(last_rx);
                            }
                            if let Some(pong_ts) = parse_pong_ts(text) {
                                let now_ms = SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .map(|d| d.as_millis() as f64)
                                    .unwrap_or(0.0);
                                self.record_ping_rtt(now_ms - pong_ts as f64);
                                continue;
                            }
                            // 先 push_all 入队、成功后再推进 settled_revs（阶段2合同 (1)）：
                            // `EventHub::push_all` 无条件写入 Slot 0，队列满时淘汰最旧帧后
                            // 必然 `push_back` 本帧（delta 合并命中时内容已并入队尾），入队恒
                            // 成功、不改其签名；若先推进 settled 而入队失败丢帧，断线重连会
                            // 以虚高 known_rev 跳过未达 UI 的增量。
                            self.events.push_all(text);
                            self.track_push_metadata(&cfg.peer_endpoint_id, text, &mut slot_states).await;
                        }
                    }
                    None => break,
                }
            }
        }
        if let Some(h) = lan_probe_task {
            h.abort();
        }
        reader_task.abort();
        writer_task.abort();
        // 读写流单独结束不代表 QUIC 失效。重建推送流即可，RPC 继续复用连接。
        ready_at.is_some_and(|t| last_rx.duration_since(t) >= Duration::from_secs(10))
    }

    async fn track_push_metadata(
        &self,
        host_id: &str,
        text: &str,
        slot_states: &mut HashMap<String, SlotSettlement>,
    ) {
        let Ok(v) = serde_json::from_str::<Value>(text) else { return; };
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "hello" | "host_hint" => {
                if let Some(ep_epoch) = v.get("catalog_epoch").and_then(Value::as_u64)
                    && ep_epoch > 0
                {
                    self.host_catalog_epochs.lock().await.insert(host_id.to_owned(), ep_epoch);
                }
                self.apply_hello_value(&v).await;
            }
            "session_ack" => {
                if let Some(sid) = v.get("session_id").and_then(Value::as_str)
                    && let Some(rev) = v.get("event_revision").and_then(Value::as_u64)
                    && rev > 0
                {
                    slot_states.insert(sid.to_owned(), SlotSettlement { rev, ..Default::default() });
                    self.settled_revs.lock().await.insert((host_id.to_owned(), sid.to_owned()), rev);
                }
            }
            "session" => {
                if let Some(sid) = v.get("session_id").and_then(Value::as_str)
                    && let Some(view) = v.get("view")
                {
                    let rev = v.get("event_revision").and_then(Value::as_u64).unwrap_or(0);
                    let st = SlotSettlement {
                        rev,
                        busy: view.get("busy").and_then(Value::as_bool).unwrap_or(false),
                        has_partial: !view.get("partial_text").and_then(Value::as_str).unwrap_or("").is_empty()
                            || !view.get("partial_reasoning_summary").and_then(Value::as_str).unwrap_or("").is_empty(),
                        has_tools: view.get("active_tools").and_then(Value::as_array).is_some_and(|a| !a.is_empty()),
                        has_pending: view.get("pending_inputs").and_then(Value::as_array).is_some_and(|a| !a.is_empty())
                            || !view.get("pending_question").is_none_or(Value::is_null)
                            || v.get("error").is_some_and(|e| !e.is_null()),
                    };
                    let settled = st.is_idle_stable();
                    slot_states.insert(sid.to_owned(), st);
                    if settled {
                        self.settled_revs.lock().await.insert((host_id.to_owned(), sid.to_owned()), rev);
                    }
                }
            }
            "delta" => {
                if let Some(sid) = v.get("session_id").and_then(Value::as_str)
                    && let Some(d) = v.get("delta").and_then(Value::as_object)
                {
                    let st = slot_states.entry(sid.to_owned()).or_default();
                    if let Some(rev) = d.get("event_revision").and_then(Value::as_u64) {
                        st.rev = rev;
                    }
                    if let Some(busy) = d.get("busy").and_then(Value::as_bool) {
                        st.busy = busy;
                    }
                    if d.contains_key("partial_text_append") || d.contains_key("partial_reasoning_append") {
                        st.has_partial = true;
                    } else if d.contains_key("partial_text") || d.contains_key("partial_reasoning_summary") {
                        let pt = d.get("partial_text").and_then(Value::as_str).unwrap_or("");
                        let pr = d.get("partial_reasoning_summary").and_then(Value::as_str).unwrap_or("");
                        st.has_partial = !pt.is_empty() || !pr.is_empty();
                    }
                    if let Some(tools) = d.get("active_tools").and_then(Value::as_array) {
                        st.has_tools = !tools.is_empty();
                    }
                    if let Some(pi) = d.get("pending_inputs").and_then(Value::as_array) {
                        st.has_pending = !pi.is_empty();
                    }
                    if let Some(err) = d.get("error") && !err.is_null() {
                        st.has_pending = true;
                    } else if d.contains_key("error") && d.get("error").is_some_and(Value::is_null) {
                        st.has_pending = false;
                    }
                    if st.is_idle_stable() {
                        let rev = st.rev;
                        self.settled_revs.lock().await.insert((host_id.to_owned(), sid.to_owned()), rev);
                    }
                }
            }
            _ => {}
        }
    }

    async fn apply_hello_value(&self, v: &Value) {
        // 直连优先、中继兜底：host_hint 同时采纳 direct_addrs 与 relay_url（任一非空即更新）。
        let addrs: Vec<String> = v.get("direct_addrs").and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
        let relay_url = v.get("relay_url").and_then(Value::as_str).map(str::trim)
            .filter(|s| !s.is_empty()).map(str::to_owned);
        if addrs.is_empty() && relay_url.is_none() { return; }
        let frame_peer = v.get("peer_endpoint_id").and_then(Value::as_str).map(str::to_owned);
        let mut peer_id = None;
        let mut updated_cfg = None;
        if let Some(cfg) = self.config.lock().await.as_mut() {
            // 提示指向非当前主控时只更新主机表，绝不污染当前连接配置。
            let is_current = frame_peer.as_deref().is_none_or(|pid| pid == cfg.peer_endpoint_id);
            if is_current {
                if !addrs.is_empty() {
                    cfg.direct_addrs = addrs.clone();
                }
                if let Some(relay) = &relay_url {
                    cfg.relay_url = Some(relay.clone());
                }
                peer_id = Some(cfg.peer_endpoint_id.clone());
                updated_cfg = Some(cfg.clone());
            }
        }
        if let Some(pid) = peer_id.or(frame_peer) && let Some(h) = self.hosts.lock().await.get_mut(&pid) {
            if !addrs.is_empty() {
                h.direct_addrs = addrs;
            }
            if relay_url.is_some() {
                h.relay_url = relay_url;
            }
        }
        if let Some(cfg) = updated_cfg
            && let Some(ref ep) = *self.ep_state.lock().await
        {
            Self::record_cfg_in_lookup(&ep.mem_lookup, &cfg);
        }
    }

    async fn refresh_path_telemetry(&self, conn: &Connection) -> bool {
        if conn.close_reason().is_some() { return false; }
        // if-let 临时 guard 会跨过分支，地址回收再次取 config 会锁死推送和所有 RPC。
        let current = self.config.lock().await.clone();
        if let Some(cfg_now) = current {
            self.apply_discovered_direct_addrs(&cfg_now, conn).await;
        }
        let (path_type, rtt_ms) = inspect_conn_path(conn);
        let changed = {
            let cur = self.telemetry.read().unwrap_or_else(|e| e.into_inner());
            let rtt_changed = match (cur.rtt_ms, rtt_ms) {
                (Some(a), Some(b)) => a.abs_diff(b) >= 3,
                (a, b) => a != b,
            };
            cur.state != "connected" || cur.path_type != path_type || rtt_changed
        };
        if changed {
            self.set_telemetry(|t| {
                t.state = "connected".into();
                t.last_error = None;
                t.path_type = path_type;
                t.rtt_ms = rtt_ms;
            });
        }
        true
    }
}

/// 探针连接建立后等待选路落定：中继牵引打洞需要数秒到十余秒，期间持续观察选中路径，
/// 一旦落到 IP 直连（局域网或公网）即为可接管的直连连接；同时记录是否出现过未被选中的
/// 直连路径（打洞其实已通、只是尚未选中，供诊断区分“完全不通”与“差一次选路”）。
async fn probe_settled_direct(conn: &Connection, max_wait_ms: u64) -> (bool, bool) {
    let mut saw_direct = false;
    let mut waited_ms: u64 = 0;
    loop {
        let (kind, _) = inspect_conn_path(conn);
        if kind != "relay" && kind != "offline" {
            return (true, true);
        }
        if !saw_direct
            && conn
                .paths()
                .iter()
                .any(|p| matches!(p.remote_addr(), TransportAddr::Ip(_)))
        {
            saw_direct = true;
        }
        if conn.close_reason().is_some() || waited_ms >= max_wait_ms {
            return (false, saw_direct);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        waited_ms += 500;
    }
}

fn parse_pong_ts(text: &str) -> Option<u64> {
    let v: Value = serde_json::from_str(text).ok()?;
    if v.get("type").and_then(Value::as_str) != Some("pong") {
        return None;
    }
    v.get("ts").and_then(Value::as_u64)
}
