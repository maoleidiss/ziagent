//! 轻量 JS 计算线程；不持有 Registry、文件/进程 API 或模型连接。
use rquickjs::{CaughtError, Context, Function, Runtime};
use serde_json::Value;
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError},
    },
    time::{Duration, Instant},
};

const MAX_TEXT_EVENT_BYTES: usize = 4 * 1024 * 1024;
const MAX_IMAGE_EVENT_BYTES: usize = 12 * 1024 * 1024;
const MAX_REPLY_BYTES: usize = 8 * 1024 * 1024;

pub struct EngineInput {
    pub code: String,
    pub inputs: Value,
    pub all_tools: Value,
    pub compiled_skills: Value,
    pub store: Value,
    /// Prior script checkpoint to expose as __RESUME__ (resume_script_id flow), if any.
    pub resume: Option<Value>,
    pub parallel: usize,
    pub memory_bytes: usize,
    pub timeout: Duration,
}

pub struct EngineReply {
    pub id: u64,
    pub ok: bool,
    pub value: Value,
    pub all_tools: Option<Value>,
}

pub fn run(
    input: EngineInput,
    cancel: Arc<AtomicBool>,
    events: SyncSender<Value>,
    replies: Receiver<EngineReply>,
    wake: ziagent_runtime::Wake,
) -> Result<(), String> {
    let runtime = Runtime::new().map_err(|e| e.to_string())?;
    runtime.set_memory_limit(input.memory_bytes);
    // 必须低于 ziagent-js 线程栈(1 MiB)的物理栈底并留守卫余量：引擎上限若
    // 与线程栈等高（曾为 1 MiB），无界递归会先击穿守卫页崩进程而非抛错（P2-C 实测）。
    runtime.set_max_stack_size(512 * 1024);
    runtime.set_gc_threshold(input.memory_bytes / 2);
    let deadline = Instant::now() + input.timeout;
    let interrupt = cancel.clone();
    runtime.set_interrupt_handler(Some(Box::new(move || {
        interrupt.load(Ordering::Relaxed) || Instant::now() >= deadline
    })));
    let memory_bytes = input.memory_bytes;
    let code = input.code;
    let inputs = input.inputs;
    let all_tools = input.all_tools;
    let compiled_skills = input.compiled_skills;
    let store = input.store;
    let resume = input.resume;
    let parallel = input.parallel;
    let context = Context::full(&runtime).map_err(|e| e.to_string())?;
    let timers = Rc::new(RefCell::new(BTreeMap::<u64, Instant>::new()));
    context.with(|ctx| -> Result<(), String> {
        let schedule = timers.clone();
        let sleep = Function::new(
            ctx.clone(),
            move |ctx: rquickjs::Ctx<'_>, id: u64, millis: u64| -> rquickjs::Result<()> {
                if millis > 3_600_000 || schedule.borrow().len() >= 128 {
                    return Err(rquickjs::Exception::throw_message(
                        &ctx,
                        "sleep limit is 1h and at most 128 pending timers",
                    ));
                }
                schedule
                    .borrow_mut()
                    .insert(id, Instant::now() + Duration::from_millis(millis));
                Ok(())
            },
        )
        .map_err(|e| e.to_string())?;
        ctx.globals()
            .set("__zi_sleep", sleep)
            .map_err(|e| e.to_string())?;
        let clear_timers = timers.clone();
        let clear_timer = Function::new(
            ctx.clone(),
            move |id: u64| -> rquickjs::Result<()> {
                clear_timers.borrow_mut().remove(&id);
                Ok(())
            },
        )
        .map_err(|e| e.to_string())?;
        ctx.globals()
            .set("__zi_clear_timer", clear_timer)
            .map_err(|e| e.to_string())?;
        let send = events.clone();
        let emit_cancel = cancel.clone();
        let emit = Function::new(
            ctx.clone(),
            move |ctx: rquickjs::Ctx<'_>, data: String| -> rquickjs::Result<()> {
                if data.len() > MAX_IMAGE_EVENT_BYTES {
                    return Err(rquickjs::Exception::throw_message(
                        &ctx,
                        "single output event exceeds 4 MiB limit",
                    ));
                }
                let mut value: Value = serde_json::from_str(&data)
                    .map_err(|_| rquickjs::Exception::throw_message(&ctx, "output is not valid JSON"))?;
                if value["kind"].as_str() == Some("__store__") {
                    if data.len() > 2 * 1024 * 1024 {
                        return Err(rquickjs::Exception::throw_message(
                            &ctx,
                            "store state exceeds limit",
                        ));
                    }
                } else if value["kind"].as_str() != Some("image") && data.len() > MAX_TEXT_EVENT_BYTES {
                    return Err(rquickjs::Exception::throw_message(
                        &ctx,
                        "single text or call event exceeds 1 MiB",
                    ));
                }
                let mut backoff_ms = 1u64;
                loop {
                    if emit_cancel.load(Ordering::Relaxed) || Instant::now() >= deadline {
                        return Err(rquickjs::Exception::throw_message(
                            &ctx,
                            "script cancelled or timed out",
                        ));
                    }
                    match send.try_send(value) {
                        Ok(()) => {
                            wake.notify();
                            return Ok(());
                        }
                        Err(TrySendError::Disconnected(_)) => {
                            return Err(rquickjs::Exception::throw_message(
                                &ctx,
                                "script host channel closed",
                            ));
                        }
                        Err(TrySendError::Full(returned)) => {
                            value = returned;
                            wake.notify();
                            std::thread::sleep(Duration::from_millis(backoff_ms));
                            backoff_ms = (backoff_ms * 2).min(8);
                        }
                    }
                }
            },
        )
        .map_err(|e| e.to_string())?;
        ctx.globals()
            .set("__zi_emit", emit)
            .map_err(|e| e.to_string())?;
        ctx.globals()
            .set("__zi_parallel", parallel)
            .map_err(|e| e.to_string())?;
        ctx.globals()
            .set("__zi_inputs", inputs.to_string())
            .map_err(|e| e.to_string())?;
        ctx.globals()
            .set("__zi_all_tools", all_tools.to_string())
            .map_err(|e| e.to_string())?;
        ctx.globals()
            .set("__zi_skills", compiled_skills.to_string())
            .map_err(|e| e.to_string())?;
        ctx.globals()
            .set("__zi_store", store.to_string())
            .map_err(|e| e.to_string())?;
        ctx.globals()
            .set("__zi_resume", resume.map(|v| v.to_string()).unwrap_or_else(|| "null".to_owned()))
            .map_err(|e| e.to_string())?;
        ctx.eval::<(), _>(include_str!("script_guest.js"))
            .map_err(|e| CaughtError::from_error(&ctx, e).to_string())?;
        let start: Function = ctx.globals().get("__zi_start").map_err(|e| e.to_string())?;
        start.call::<_, ()>((code,)).map_err(|e| {
            map_interrupt_or(
                &cancel,
                deadline,
                format_js_caught(&ctx, e, memory_bytes),
                memory_bytes,
            )
        })?;
        Ok(())
    })?;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("script cancelled".into());
        }
        if Instant::now() >= deadline {
            return Err("script timed out".into());
        }
        let due = timers
            .borrow()
            .iter()
            .filter(|(_, at)| **at <= Instant::now())
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for id in due {
            timers.borrow_mut().remove(&id);
            context.with(|ctx| -> Result<(), String> {
                let resolve: Function =
                    ctx.globals().get("__zi_timer").map_err(|e| e.to_string())?;
                resolve
                    .call::<_, ()>((id,))
                    .map_err(|e| CaughtError::from_error(&ctx, e).to_string())
            })?;
        }
        for _ in 0..64 {
            match runtime.execute_pending_job() {
                Ok(true) => {}
                Ok(false) => break,
                Err(error) => {
                    let message = error.0.with(|ctx| {
                        format_js_caught(&ctx, rquickjs::Error::Exception, memory_bytes)
                    });
                    return Err(map_interrupt_or(&cancel, deadline, message, memory_bytes));
                }
            }
        }
        let finished = context.with(|ctx| {
            ctx.globals()
                .get::<_, bool>("__zi_finished")
                .unwrap_or(false)
        });
        if finished {
            return context.with(|ctx| {
                match ctx.globals().get::<_, Option<String>>("__zi_error") {
                    Ok(Some(error)) => Err(normalize_js_error(error, memory_bytes)),
                    Ok(None) => Ok(()),
                    Err(e) => Err(format_js_caught(&ctx, e, memory_bytes)),
                }
            });
        }
        if runtime.is_job_pending() {
            continue;
        }
        let pending_count = context.with(|ctx| {
            ctx.globals()
                .get::<_, Function>("__zi_pending_count")
                .and_then(|f| f.call::<_, usize>(()))
                .unwrap_or(0)
        });
        if pending_count == 0 && timers.borrow().is_empty() {
            if let Ok(first) = replies.try_recv() {
                deliver_reply(&context, memory_bytes, &cancel, deadline, first)?;
                while let Ok(next) = replies.try_recv() {
                    deliver_reply(&context, memory_bytes, &cancel, deadline, next)?;
                }
                continue;
            }
            return Err("unsettled promise with no pending tool calls or timers".into());
        }
        let first = match replies.recv_timeout(
            timers
                .borrow()
                .values()
                .copied()
                .min()
                .unwrap_or(deadline)
                .min(deadline)
                .saturating_duration_since(Instant::now()),
        ) {
            Ok(reply) => Some(reply),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err("script host channel closed".into());
            }
        };
        if cancel.load(Ordering::Relaxed) {
            return Err("script cancelled".into());
        }
        if let Some(first) = first {
            deliver_reply(&context, memory_bytes, &cancel, deadline, first)?;
            while let Ok(next) = replies.try_recv() {
                deliver_reply(&context, memory_bytes, &cancel, deadline, next)?;
            }
        }
    }
}

fn deliver_reply(
    context: &Context,
    memory_bytes: usize,
    cancel: &AtomicBool,
    deadline: Instant,
    reply: EngineReply,
) -> Result<(), String> {
    let cap = MAX_REPLY_BYTES.min(memory_bytes / 2);
    let mut ok = reply.ok;
    let mut payload = reply.value.to_string();
    if payload.len() > cap {
        ok = false;
        payload = serde_json::json!(format!(
            "单次嵌套工具结果过大（{} B，超出程序预算 {cap} B）；请缩小读取范围或从对应 Artifact 取回",
            payload.len()
        ))
        .to_string();
    }
    context.with(|ctx| -> Result<(), String> {
        if let Some(tools) = &reply.all_tools {
            let sync: Function = ctx
                .globals()
                .get("__zi_sync_tools")
                .map_err(|e| e.to_string())?;
            sync.call::<_, ()>((tools.to_string(),)).map_err(|e| {
                map_interrupt_or(
                    cancel,
                    deadline,
                    format_js_caught(&ctx, e, memory_bytes),
                    memory_bytes,
                )
            })?;
        }
        let resolve: Function = ctx
            .globals()
            .get("__zi_resolve")
            .map_err(|e| e.to_string())?;
        resolve.call::<_, ()>((reply.id, ok, payload)).map_err(|e| {
            map_interrupt_or(
                cancel,
                deadline,
                format_js_caught(&ctx, e, memory_bytes),
                memory_bytes,
            )
        })
    })
}

fn format_js_caught(ctx: &rquickjs::Ctx<'_>, err: rquickjs::Error, memory_bytes: usize) -> String {
    let raw = CaughtError::from_error(ctx, err).to_string();
    normalize_js_error(raw, memory_bytes)
}

fn normalize_js_error(message: String, memory_bytes: usize) -> String {
    let trimmed = message.trim();
    if trimmed.is_empty()
        || trimmed == "null"
        || trimmed == "undefined"
        || trimmed.eq_ignore_ascii_case("out of memory")
    {
        format!("out of memory (QuickJS heap limit {memory_bytes} B exceeded)")
    } else if trimmed.contains("invalid redefinition of parameter name") {
        format!("{trimmed}\n(hint: duplicate parameter name in strict mode \u{2014} check your function parameters for duplicates, and avoid redeclaring wrapper names inputs/tools/chain/mapLimit/batch/skills at top level)")
    } else {
        // v16: 剥掉宿主求值帧(eval_script/AsyncFunction/<anonymous>)——它们指向包装层行号，
        // 与用户脚本行号对不上，只会误导定位；Source excerpt 的行号即用户脚本行号。
        let kept: Vec<&str> = trimmed
            .lines()
            .filter(|line| {
                !line.contains("eval_script")
                    && !line.contains("AsyncFunction (native)")
                    && !line.contains("<anonymous>")
            })
            .collect();
        if kept.len() != trimmed.lines().count() {
            format!("{}\n(host frames omitted; excerpt lines refer to your script)", kept.join("\n"))
        } else {
            message
        }
    }
}

fn map_interrupt_or(
    cancel: &AtomicBool,
    deadline: Instant,
    message: String,
    memory_bytes: usize,
) -> String {
    if cancel.load(Ordering::Relaxed) {
        "程序已取消".into()
    } else if Instant::now() >= deadline {
        "程序执行超时".into()
    } else {
        normalize_js_error(message, memory_bytes)
    }
}

/// 在轻量 QuickJS 上下文内做只编译不执行的语法核验（用于 DoppelVet 晋升门禁验证 `compiled_ptc_skill`）。
pub fn check_js_syntax(code: &str) -> Result<(), String> {
    let runtime = Runtime::new().map_err(|e| e.to_string())?;
    runtime.set_memory_limit(1024 * 1024);
    runtime.set_max_stack_size(128 * 1024);
    let context = Context::full(&runtime).map_err(|e| e.to_string())?;
    let wrapped = format!(
        "(async function(inputs, tools, chain, mapLimit, batch, skills) {{\n\"use strict\";\n{code}\n}})"
    );
    context.with(|ctx| {
        ctx.eval::<rquickjs::Value, _>(wrapped)
            .map(|_| ())
            .map_err(|e| CaughtError::from_error(&ctx, e).to_string())
    })
}

/// 面向声明式 `type: "script"` Hook 与 `SelfWake` 零 Token 前置条件的进程内毫秒级 JS 执行器。
/// 严格纯计算沙箱（无文件/网络/进程 API、8 MiB 堆上限、默认 500ms 硬超时中断）。
pub fn eval_hook_js(code: &str, event: &Value, timeout_ms: u64) -> Result<Value, String> {
    let runtime = Runtime::new().map_err(|e| e.to_string())?;
    runtime.set_memory_limit(8 * 1024 * 1024);
    runtime.set_max_stack_size(512 * 1024);
    let deadline = Instant::now() + Duration::from_millis(timeout_ms.clamp(20, 5_000));
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let event_json = serde_json::to_string(event).unwrap_or_else(|_| "{}".to_owned());
    let context = Context::full(&runtime).map_err(|e| e.to_string())?;
    let wrapped = format!(
        r#"(function() {{
  "use strict";
  const event = JSON.parse(__zi_hook_event_json);
  const __res = (function(event) {{
{code}
  }})(event);
  return JSON.stringify(__res === undefined ? null : __res);
}})()"#
    );
    context.with(|ctx| {
        ctx.globals()
            .set("__zi_hook_event_json", event_json)
            .map_err(|e| e.to_string())?;
        let raw: String = ctx.eval(wrapped).map_err(|e| {
            if Instant::now() >= deadline {
                "Hook JS 脚本执行超时".to_owned()
            } else {
                CaughtError::from_error(&ctx, e).to_string()
            }
        })?;
        serde_json::from_str(&raw).map_err(|e| format!("Hook JS 返回值非合法 JSON：{e}"))
    })
}
