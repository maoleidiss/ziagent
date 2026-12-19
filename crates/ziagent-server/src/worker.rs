use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use ziagent_harness::{
    HarnessConfig,
    command_service::{CommandRequest, CommandService, Reply},
    execution::Failure,
    live::{LiveSession, SessionView},
};
use ziagent_provider::ModelConfig;

pub use ziagent_harness::command_service::Command;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub ready: bool,
    pub session: SessionView,
    pub error: Option<String>,
    pub failure: Option<Failure>,
    pub closed: bool,
    pub notice: Option<String>,
    pub event_revision: u64,
}

impl View {
    pub(crate) fn is_idle_stable(&self) -> bool {
        !self.closed
            && !self.session.busy
            && self.session.partial_text.is_empty()
            && self.session.partial_reasoning_summary.is_empty()
            && self.session.active_tools.is_empty()
            && self.session.pending_question.is_none()
            && self.session.pending_inputs.is_empty()
            && self.error.is_none()
    }
}

/// 通道关闭后仍消费最后一次发布。
pub fn closed_view(views: &mut watch::Receiver<Arc<View>>) -> Arc<View> {
    let mut last = (**views.borrow_and_update()).clone();
    if !last.closed {
        last.error
            .get_or_insert_with(|| "后端 Worker 状态通道已关闭，任务未确认完成".into());
    }
    last.closed = true;
    last.session.busy = false;
    last.session.background_work = false;
    last.session.active_tools.clear();
    last.session.partial_text.clear();
    last.session.partial_reasoning_summary.clear();
    last.session.pending_inputs.clear();
    last.session.activity = None;
    Arc::new(last)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PolicySyncFlags {
    pub clear_limit: bool,
    pub clear_summary: bool,
    pub clear_keep: bool,
    pub clear_effort: bool,
}

pub enum Envelope {
    Command {
        request: CommandRequest,
        /// 守护进程已解析来源（内存信封内传递，不上链路）；仅新鲜执行的来源策略生效，回执命中不生效。
        origin: Option<crate::protocol::EntrypointProfile>,
        reply: Option<oneshot::Sender<Result<Reply, Failure>>>,
    },
    ReloadModels {
        config: Box<ModelConfig>,
        clear_policy: Option<PolicySyncFlags>,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Flush {
        reply: oneshot::Sender<Result<(), String>>,
    },
    ShutdownForRestart {
        reply: oneshot::Sender<Result<(), String>>,
    },
}

#[derive(Clone)]
pub struct CommandPort(async_channel::Sender<Envelope>);

impl CommandPort {
    pub fn channel(capacity: usize) -> (Self, async_channel::Receiver<Envelope>) {
        let (send, receive) = async_channel::bounded(capacity);
        (Self(send), receive)
    }

    pub fn try_send(&self, command: Command) -> Result<(), String> {
        self.0
            .try_send(Envelope::Command {
                request: CommandRequest {
                    command,
                    request_id: None,
                },
                origin: None,
                reply: None,
            })
            .map_err(|e| e.to_string())
    }

    pub async fn reload_models(&self, config: ModelConfig) -> Result<(), String> {
        self.reload_models_with_policy_sync(config, None).await
    }

    pub async fn reload_models_with_policy_sync(
        &self,
        config: ModelConfig,
        clear_policy: Option<PolicySyncFlags>,
    ) -> Result<(), String> {
        let (send, receive) = oneshot::channel();
        self.0
            .send(Envelope::ReloadModels {
                config: Box::new(config),
                clear_policy,
                reply: send,
            })
            .await
            .map_err(|e| e.to_string())?;
        receive.await.map_err(|e| e.to_string())?
    }

    pub async fn call(&self, request: CommandRequest) -> Result<Result<Reply, Failure>, String> {
        self.call_with_origin(request, None).await
    }

    pub async fn call_with_origin(
        &self,
        request: CommandRequest,
        origin: Option<crate::protocol::EntrypointProfile>,
    ) -> Result<Result<Reply, Failure>, String> {
        let (send, receive) = oneshot::channel();
        self.0
            .send(Envelope::Command {
                request,
                origin,
                reply: Some(send),
            })
            .await
            .map_err(|e| e.to_string())?;
        receive.await.map_err(|e| e.to_string())
    }

    pub async fn flush(&self) -> Result<(), String> {
        let (send, receive) = oneshot::channel();
        self.0
            .send(Envelope::Flush { reply: send })
            .await
            .map_err(|e| e.to_string())?;
        receive.await.map_err(|e| e.to_string())?
    }

    pub async fn shutdown_for_restart(&self) -> Result<(), String> {
        let (send, receive) = oneshot::channel();
        self.0
            .send(Envelope::ShutdownForRestart { reply: send })
            .await
            .map_err(|e| e.to_string())?;
        receive.await.map_err(|e| e.to_string())?
    }
}

pub struct Worker {
    pub commands: CommandPort,
    pub views: watch::Receiver<Arc<View>>,
    task: Option<JoinHandle<()>>,
}

impl Worker {
    pub async fn ready(&self) -> Result<Arc<View>, String> {
        let mut views = self.views.clone();
        loop {
            let view = views.borrow_and_update().clone();
            if view.closed {
                return Err(view.error.clone().unwrap_or_else(|| "后端已停止".into()));
            }
            if view.ready {
                return Ok(view);
            }
            if views.changed().await.is_err() {
                return Err(closed_view(&mut views)
                    .error
                    .clone()
                    .unwrap_or_else(|| "后端已停止".into()));
            }
        }
    }

    pub fn start_with(launch: crate::protocol::SessionLaunch) -> Self {
        let entrypoint = launch.client.to_entrypoint_profile();
        let interactive = launch.client.interactive;
        let crate::protocol::SessionLaunch {
            config,
            catalog_views,
            workspace,
            session_dir,
            run_budget,
            client: _,
            persona_prompt,
            model_override,
            effort_override,
            session_title,
            group_collab,
            bot_group,
            bot_profile,
            personal_companion,
            schedule_tool,
            peer_node,
            im_send,
        } = launch;
        Self::spawn_async(move |publish, receive| async move {
            let handle = tokio::runtime::Handle::current();
            let mut session = tokio::task::spawn_blocking(move || -> Result<LiveSession, String> {
                // 同一会话允许多窗口/多分屏、乃至跨进程（双实例守护）同时打开：会话层无独占租约，
                // 不再因「其他进程占用」拒绝打开。同守护进程内的并发打开在登记层挂接同一 Worker；
                // 跨进程则各建 Worker 并行读写同一会话目录（日志追加式写入，状态以落盘为准）。
                let (connector, model) =
                    ziagent_provider::connector(config.clone(), handle.clone())
                        .map_err(|e| e.to_string())?;
                let mut session = LiveSession::open(
                    HarnessConfig {
                        workspace: workspace.clone(),
                        session_dir: session_dir.clone(),
                    },
                    connector,
                    &model,
                )
                .map_err(|e| e.to_string())?;
                session
                    .configure_models_with_views(
                        config,
                        catalog_views,
                        false,
                    )
                    .map_err(|e| e.to_string())?;
                Ok(session)
            })
            .await
            .map_err(|e| e.to_string())??;
            if let Some(m) = model_override
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && let Err(err) = session.set_model(m)
            {
                crate::daemon_log::write("WARN", &format!("bot model_override '{m}' fallback to default: {err}"));
            }
            if let Some(e) = effort_override
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && let Err(err) = session.set_effort(e)
            {
                crate::daemon_log::write("WARN", &format!("bot effort_override '{e}' ignored: {err}"));
            }
            let is_personal = personal_companion.is_some();
            let is_one_on_one_bot = bot_profile.is_some() && group_collab.is_none();
            if let Some(title) = session_title.as_deref()
                && !is_one_on_one_bot
            {
                session.set_session_title_if_empty(title);
            }
            if let Some(handler) = personal_companion {
                session.configure_personal_companion(handler, persona_prompt.as_deref());
            } else {
                if let Some(persona) = persona_prompt.as_deref() {
                    session.set_persona_prompt("ziagent.bot_persona", Some(persona));
                }
                if let Some(handler) = schedule_tool {
                    session.install_schedules(handler, true);
                }
            }
            if let Some((ref bot, ref bot_dir)) = bot_profile {
                session
                    .configure_bot(bot, bot_dir)
                    .map_err(|e| e.to_string())?;
            }
            session.set_auto_session_title(
                !is_personal && (is_one_on_one_bot || (session_title.is_none() && persona_prompt.is_none())),
            );
            if let Some(handler) = group_collab {
                session.install_group_collab(handler);
            }
            if let Some((handler, deferred)) = bot_group {
                session.install_bot_group(handler, deferred);
            }
            if let Some(handler) = peer_node {
                session.install_peer_node(handler);
            }
            if let Some(handler) = im_send {
                session.install_im_send(handler);
            }
            let verify_gate = if is_personal {
                false
            } else {
                bot_profile
                    .as_ref()
                    .and_then(|(b, _)| b.verify_gate)
                    .unwrap_or(interactive && persona_prompt.is_none())
            };
            session.set_verify_gate(verify_gate);
            session.set_entrypoint(entrypoint);
            session.set_interactive_deferred(interactive);
            let notify = Arc::new(tokio::sync::Notify::new());
            let signal = notify.clone();
            session.set_wake(move || signal.notify_one());
            let mut service = CommandService::new(session);
            if let Some(budget) = run_budget {
                startup(&mut service, Command::Budget { budget }).await?;
            }
            drive(&mut service, notify, publish, receive).await
        })
    }

    /// 直接在共享 Tokio 运行时上派生纯异步后端 Worker（零额外 OS 线程与第二套 Tokio 运行时）。
    pub fn spawn_async<F, Fut>(run: F) -> Self
    where
        F: FnOnce(watch::Sender<Arc<View>>, async_channel::Receiver<Envelope>) -> Fut
            + Send
            + 'static,
        Fut: std::future::Future<Output = Result<(), String>> + Send + 'static,
    {
        let (commands, receive) = CommandPort::channel(16);
        let (publish, views) = watch::channel(Arc::new(View::default()));
        let on_exit = publish.clone();
        let inner = tokio::spawn(run(publish, receive));
        let task = tokio::spawn(async move {
            let error = match inner.await {
                Ok(Ok(())) => None,
                Ok(Err(err)) => Some(err),
                Err(join_err) if join_err.is_panic() => {
                    Some("后端 Worker 任务发生 panic，任务未确认完成".into())
                }
                Err(_) => Some("后端 Worker 任务已取消".into()),
            };
            ziagent_harness::diagnostic::event(
                "worker.closed",
                serde_json::json!({"failed": error.is_some()}),
            );
            on_exit.send_modify(|old| {
                let mut next = (**old).clone();
                next.closed = true;
                next.error = error;
                next.session.busy = false;
                next.session.background_work = false;
                next.session.active_tools.clear();
                next.session.partial_text.clear();
                next.session.partial_reasoning_summary.clear();
                next.session.pending_inputs.clear();
                next.session.activity = None;
                if next.error.is_some() && next.session.outcome.is_none() {
                    next.session.outcome = Some("已中断".into());
                }
                *old = Arc::new(next);
            });
        });
        Self {
            commands,
            views,
            task: Some(task),
        }
    }
}

async fn startup(service: &mut CommandService, command: Command) -> Result<(), String> {
    service
        .execute(CommandRequest {
            command,
            request_id: None,
        })
        .await
        .map_err(|e| e.message)?;
    Ok(())
}

/// 全局正在运行/推流的 worker 数量，用于在多开并发时自适应拉长流式发布间隔（33ms -> 60ms），
/// 降低多会话同时流式输出时的 CPU 序列化与内存抖动。
static ACTIVE_BUSY_WORKERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct BusyWorkerSlot(bool);

impl BusyWorkerSlot {
    fn set(&mut self, busy: bool) {
        if self.0 == busy {
            return;
        }
        self.0 = busy;
        if busy {
            ACTIVE_BUSY_WORKERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        } else {
            ACTIVE_BUSY_WORKERS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn publish_interval() -> Duration {
        let active = ACTIVE_BUSY_WORKERS.load(std::sync::atomic::Ordering::Relaxed);
        if active >= 2 {
            Duration::from_millis(80)
        } else {
            Duration::from_millis(45)
        }
    }
}

impl Drop for BusyWorkerSlot {
    fn drop(&mut self) {
        if self.0 {
            ACTIVE_BUSY_WORKERS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// 循环外探测完成事件：快照 + 探测结果 + 原命令回复通道（无回复通道时仅应用展开）。
type ProbeDone = (
    ziagent_harness::live::ProbeSnapshot,
    Result<Vec<String>, String>,
    Option<oneshot::Sender<Result<Reply, Failure>>>,
);

async fn drive(
    service: &mut CommandService,
    notify: Arc<tokio::sync::Notify>,
    publish: watch::Sender<Arc<View>>,
    receive: async_channel::Receiver<Envelope>,
) -> Result<(), String> {
    let (mut error, mut failure, mut notice) = (None, None, None);
    let mut force_publish = true;
    let mut last_busy = false;
    let mut busy_slot = BusyWorkerSlot(false);
    let mut last_event_rev = u64::MAX;
    let mut last_first_token_epoch = service.first_token_epoch();
    let mut last_visible_epoch = service.visible_epoch();
    let mut idle_trimmed = false;
    let (probe_tx, mut probe_rx) = tokio::sync::mpsc::unbounded_channel::<ProbeDone>();
    let mut last_view_at = tokio::time::Instant::now() - Duration::from_millis(80);
    loop {
        service.tick().map_err(|e| e.to_string())?;
        let busy_now = service.is_busy();
        busy_slot.set(busy_now);
        let cadence = BusyWorkerSlot::publish_interval();
        let rev_now = service.event_revision();
        let ft_now = service.first_token_epoch();
        let vis_now = service.visible_epoch();
        // 事件版本号有变化时按流式节拍即时刷新；在途任务无新事件时降频至 500ms 刷新耗时计数，避免每 80ms 无谓克隆 SessionView。
        let effective_cadence = if rev_now != last_event_rev || ft_now != last_first_token_epoch || vis_now != last_visible_epoch {
            cadence
        } else {
            cadence.max(Duration::from_millis(500))
        };
        let view_due = force_publish
            || last_busy != busy_now
            || rev_now != last_event_rev
            || ft_now != last_first_token_epoch
            || vis_now != last_visible_epoch
            || (busy_now && last_view_at.elapsed() >= effective_cadence);
        let maintain = if view_due {
            let session = service.view();
            let maintain = session.busy || session.background_work;
            last_busy = maintain;
            last_event_rev = rev_now;
            last_first_token_epoch = ft_now;
            last_visible_epoch = vis_now;
            if maintain {
                idle_trimmed = false;
            }
            force_publish = false;
            last_view_at = tokio::time::Instant::now();
            let current = View {
                ready: true,
                session,
                error: error.clone(),
                failure: failure.clone(),
                closed: false,
                notice: notice.clone(),
                event_revision: rev_now,
            };
            // 即使持续轮询在途任务，也只向消费者发布变化。
            publish.send_if_modified(|old| {
                if **old == current {
                    return false;
                }
                *old = Arc::new(current);
                true
            });
            maintain
        } else {
            last_busy = busy_now;
            if busy_now {
                idle_trimmed = false;
            }
            busy_now
        };
        enum DriveWake {
            Cmd(Option<Envelope>),
            Probe(ProbeDone),
        }
        let wake = tokio::select! {
            result = receive.recv() => DriveWake::Cmd(match result {
                Ok(envelope) => {
                    force_publish = true;
                    idle_trimmed = false;
                    Some(envelope)
                }
                Err(_) => { service.shutdown().map_err(|e|e.to_string())?; return Ok(()); },
            }),
            _ = notify.notified() => DriveWake::Cmd(None),
            _ = tokio::time::sleep_until(last_view_at + effective_cadence), if busy_now && !view_due => DriveWake::Cmd(None),
            _ = tokio::time::sleep(Duration::from_secs(1)), if maintain => DriveWake::Cmd(None),
            _ = tokio::time::sleep(Duration::from_secs(20)), if !maintain && !idle_trimmed => {
                idle_trimmed = true;
                service.shrink_idle_caches();
                crate::trim_process_memory();
                DriveWake::Cmd(None)
            }
            done = probe_rx.recv() => match done {
                Some(done) => DriveWake::Probe(done),
                None => DriveWake::Cmd(None),
            }
        };
        let envelope = match wake {
            DriveWake::Probe((snapshot, result, reply)) => {
                let out = service.finish_probe(&snapshot, result);
                if let Some(reply) = reply {
                    let _ = reply.send(out);
                }
                force_publish = true;
                continue;
            }
            DriveWake::Cmd(envelope) => envelope,
        };
        let (request, reply, origin) = match envelope {
            Some(Envelope::Command {
                request,
                origin,
                reply,
            }) => (request, reply, origin),
            Some(Envelope::ReloadModels {
                config,
                clear_policy,
                reply,
            }) => {
                let res = service.reload_models(*config).map_err(|e| e.to_string());
                if let Some(flags) = clear_policy {
                    service.sync_global_compaction_policy(
                        flags.clear_limit,
                        flags.clear_summary,
                        flags.clear_keep,
                    );
                    if flags.clear_effort {
                        service.sync_global_effort_policy();
                    }
                    let _ = service.tick();
                }
                if let Err(ref err) = res {
                    crate::daemon_log::write("WARN", &format!("worker reload_models failed: {err}"));
                }
                let current = View {
                    ready: true,
                    session: service.view(),
                    error: error.clone(),
                    failure: failure.clone(),
                    closed: false,
                    notice: notice.clone(),
                    event_revision: service.event_revision(),
                };
                publish.send_if_modified(|old| {
                    if **old == current {
                        return false;
                    }
                    *old = Arc::new(current);
                    true
                });
                let _ = reply.send(res);
                continue;
            }
            Some(Envelope::Flush { reply }) => {
                let _ = reply.send(service.flush().map_err(|e| e.to_string()));
                continue;
            }
            Some(Envelope::ShutdownForRestart { reply }) => {
                let res = service.shutdown_for_restart().map_err(|e| e.to_string());
                let _ = reply.send(res);
                return Ok(());
            }
            None => continue,
        };
        let stop = matches!(request.command, Command::Shutdown);
        // 模型探测慢操作移出 Worker 循环：取快照后独立任务探测（12s 超时），完成回写时校验并回复，
        // 期间同会话其他命令照常处理。ProbeModels 为无负载单元变体，回执去重对其无指纹冲突面，
        // 故不走 execute 的回执登记（重放至多多一次无害探测调用）；斜杠 /model probe 仍走旧同步路径。
        if matches!(&request.command, Command::ProbeModels) {
            match service.probe_snapshot() {
                Ok(snapshot) => {
                    let tx = probe_tx.clone();
                    tokio::spawn(async move {
                        let result = match tokio::time::timeout(
                            Duration::from_secs(12),
                            ziagent_harness::command_service::run_probe(&snapshot),
                        )
                        .await
                        {
                            Ok(result) => result,
                            Err(_) => Err("模型目录探测超时".to_string()),
                        };
                        let _ = tx.send((snapshot, result, reply));
                    });
                    continue;
                }
                Err(problem) => {
                    if let Some(reply) = reply {
                        let _ = reply.send(Err(problem));
                    }
                    continue;
                }
            }
        }
        let result = service.execute_with_origin(request, origin).await;
        if let Some(reply) = reply {
            let _ = reply.send(result);
        } else {
            (error, failure, notice) = (None, None, None);
            match result {
                Ok(Reply::Data(value)) => notice = Some(format_notice(value)),
                Ok(_) => {}
                Err(problem) => {
                    if stop {
                        return Err(problem.message);
                    }
                    error = Some(problem.message.clone());
                    failure = Some(problem);
                }
            }
        }
        if stop {
            return Ok(());
        }
    }
}

fn format_notice(data: serde_json::Value) -> String {
    if let Some(notice) = data["notice"].as_str().filter(|s| !s.is_empty()) {
        return notice.to_owned();
    }
    if let Some(modes) = data["modes"].as_array() {
        let joined = modes
            .iter()
            .filter_map(|v| v.as_str())
            .collect::<Vec<_>>()
            .join(" + ");
        return if joined.is_empty() {
            "已切回普通默认模式".into()
        } else {
            format!("已激活策略：{joined}")
        };
    }
    if let Some(title) = data["session_title"].as_str() {
        return format!("会话已重命名为：{title}");
    }
    if let Some(tree) = data.get("context_tree") {
        let count = tree["count"].as_u64().unwrap_or(0);
        let nodes = tree["nodes"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .rev()
                    .take(16)
                    .rev()
                    .map(|n| {
                        format!(
                            "{} [{}] {}",
                            n["id"].as_str().unwrap_or(""),
                            n["role"].as_str().unwrap_or(""),
                            n["preview"].as_str().unwrap_or("").replace('\n', " ")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let edits = tree["edits"].as_array().map_or(0, Vec::len);
        return format!("会话树（共 {count} 条消息 · 可逆编辑记录 {edits} 条）\n{nodes}");
    }
    if let Some(rewound) = data.get("rewound") {
        return format!(
            "已可逆回退至 {}（归档尾部 {} 条消息，可用 /uncompact 恢复）",
            rewound["target"].as_str().unwrap_or(""),
            rewound["removed"].as_u64().unwrap_or(0)
        );
    }
    if let Some(trace) = data["trace"].as_str() {
        return trace.to_owned();
    }
    if let Some(usage) = data["usage"].as_str() {
        return usage.to_owned();
    }
    if let Some(todo_val) = data.get("todo") {
        if todo_val.is_null() {
            return "当前暂无分阶段 To Do List；可用 /todo plan <目标> 先制定分阶段清单再执行。".into();
        }
        if let Ok(todo) = serde_json::from_value::<crate::protocol::TodoList>(todo_val.clone()) {
            if todo.is_empty() {
                return if todo.require_before_execute {
                    "To Do List 已开启“先计划后执行”门禁，当前清单为空。".into()
                } else {
                    "当前暂无分阶段 To Do List。".into()
                };
            }
            let st = todo.stats();
            let mut lines = vec![format!(
                "To Do List · {}（v{} · 已完成 {}/{} · 进行中 {} · 待办 {}）",
                todo.title, todo.revision, st.done, st.total, st.running, st.pending
            )];
            for phase in &todo.phases {
                lines.push(format!("[{}]", phase.label));
                for step in &phase.steps {
                    let icon = match step.status {
                        crate::protocol::TodoStatus::Completed => "✓",
                        crate::protocol::TodoStatus::InProgress => "▸",
                        crate::protocol::TodoStatus::Blocked => "!",
                        crate::protocol::TodoStatus::Cancelled => "−",
                        crate::protocol::TodoStatus::Pending => "□",
                    };
                    let owner = step
                        .owner
                        .as_deref()
                        .filter(|o| !o.is_empty())
                        .map(|o| format!(" @{o}"))
                        .unwrap_or_default();
                    lines.push(format!("  {icon} {} · {}{owner}", step.id, step.title));
                }
            }
            return lines.join("\n");
        }
    }
    if let Some(evo) = data.get("evolution") {
        if let Some(bench) = evo.get("bench") {
            return format!(
                "离线评测消融 · {} / {} 通过 · 耗时 {} ms · 工具数 {}\n{}",
                bench["passed"],
                bench["total"],
                bench["elapsed_ms"],
                bench["tool_calls"],
                bench["cases"]
                    .as_array()
                    .map(|arr| arr
                        .iter()
                        .map(|c| format!(
                            "{}  {} ({}ms)",
                            if c["passed"] == true { "通过" } else { "失败" },
                            c["name"].as_str().unwrap_or(""),
                            c["elapsed_ms"]
                        ))
                        .collect::<Vec<_>>()
                        .join("\n"))
                    .unwrap_or_default()
            );
        }
        if let Some(id) = evo["approved"].as_str() {
            return format!(
                "已批准进化草案 {id}，写入 {}",
                evo["skill_path"].as_str().unwrap_or("")
            );
        }
        if let Some(id) = evo["rejected"].as_str() {
            return format!("已删除进化草案 {id}");
        }
        let exp = evo["experience_count"].as_u64().unwrap_or(0);
        let drafts = evo["drafts"]
            .as_array()
            .map(|arr| {
                if arr.is_empty() {
                    "暂无待审草案".into()
                } else {
                    arr.iter()
                        .map(|d| {
                            format!(
                                "{} · {}（出现 {} 次） -> /evolve approve {}",
                                d["id"].as_str().unwrap_or(""),
                                d["pattern"].as_str().unwrap_or(""),
                                d["occurrences"],
                                d["id"].as_str().unwrap_or("")
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            })
            .unwrap_or_default();
        return format!("自进化状态 · 经验账本 {exp} 条\n{drafts}");
    }
    if let Some(memory) = data.get("project_memory") {
        if let Some(message) = memory["message"].as_str() { return message.to_owned(); }
        if let Some(records) = memory["records"].as_array() {
            if records.is_empty() { return "暂无匹配的项目知识".into(); }
            return records.iter().map(|record| format!("{} · 版本 {} · {}\n{}\n来源 {}",
                record["key"].as_str().unwrap_or_default(), record["version"], record["status"].as_str().unwrap_or_default(),
                record["value"].as_str().unwrap_or_default(), record["source"].as_str().unwrap_or_default())).collect::<Vec<_>>().join("\n\n");
        }
        if let Some(pending) = memory["pending"].as_array() {
            if pending.is_empty() { return "暂无待批准的知识草案".into(); }
            return pending.iter().map(|proposal| {
                let draft = proposal
                    .get("draft")
                    .filter(|v| !v.is_null())
                    .or_else(|| proposal.get("user_draft"))
                    .unwrap_or(&serde_json::Value::Null);
                let scope = proposal["scope"].as_str().unwrap_or("project");
                format!("[{scope}] {}\n{}\n来源 {} · 预期版本 {}\n/memory approve {}",
                    draft["key"].as_str().unwrap_or_default(), draft["value"].as_str().unwrap_or_default(),
                    draft["source"].as_str().unwrap_or_default(), draft["expected_version"],
                    proposal["id"].as_str().unwrap_or_default())
            }).collect::<Vec<_>>().join("\n\n");
        }
    }
    if let Some(ids) = data["model_ids"].as_array() {
        return format!(
            "探测到的模型 ID（能力待配置）\n{}",
            ids.iter()
                .filter_map(|v| v.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    if let Some(agents) = data["agents"].as_array() {
        if agents.is_empty() {
            return "暂无子代理".into();
        }
        return agents
            .iter()
            .map(|a| {
                format!(
                    "{}  {}  {} · {}轮 · {}s",
                    a["agent_id"].as_str().unwrap_or(""),
                    a["task"]["title"].as_str().unwrap_or(""),
                    a["task"]["status"].as_str().unwrap_or(""),
                    a["turns"].as_u64().unwrap_or(0),
                    a["elapsed_secs"].as_u64().unwrap_or(0),
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    format!(
        "项目 Bot  {}\n全局 Bot  {}",
        data["project"], data["global"]
    )
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.commands.try_send(Command::Shutdown);
        self.commands.0.close();
        let _ = self.task.take();
    }
}
