//! 可注入的人类输入能力；问题、答案和等待均属于同一个 Runtime。
use crate::extensions::{ExtensionProjection, register_extension};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use ziagent_core::effect::{Answered, EffectId};
use ziagent_core::tool::{Scope, ToolExecutionError, ToolOutput, ToolResult, Touches};
use ziagent_runtime::prelude::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub id: String,
    pub question: String,
    #[serde(default)]
    pub header: String,
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    #[serde(default)]
    pub multi_select: bool,
}

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskArgs {
    #[schemars(length(min = 1, max = 4))]
    pub questions: Vec<Question>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserAnswer {
    pub question_id: String,
    pub selected: Vec<String>,
    pub text: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuestionBatch {
    pub id: String,
    pub call_id: String,
    pub status: String,
    pub questions: Vec<Question>,
    pub answers: Vec<UserAnswer>,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct QuestionLedger(pub Vec<QuestionBatch>);

#[derive(Default)]
pub struct QuestionHost {
    pub enabled: bool,
    pub waiting: Vec<AwaitAnswer>,
}

#[derive(Clone, Debug)]
pub struct AwaitAnswer {
    pub effect_id: EffectId,
    pub agent: Entity,
    pub batch: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuestionView {
    pub batch_id: String,
    pub agent_id: String,
    pub index: usize,
    pub total: usize,
    pub question: Question,
}

pub fn install(rt: &mut Runtime) {
    rt.store.init_resource::<QuestionHost>();
    rt.store.register_saved_component::<QuestionLedger>(
        "ziagent_harness::questions::QuestionLedger",
        ForkRule::Never,
    );
    rt.tools.register_stateful(
        "ask_user_question",
        "Ask the user for genuinely missing information or preferences that affect the outcome. Gather everything discoverable from context/tools first. Ask 1–4 questions with stable IDs, optional choices (single/multi-select), and free-text support. Deferred tool: load via `tool_search` on interactive hosts only; answers do not alter tool permissions.",
        ToolOptions {
            footprint: Some(Touches::Reads(Scope::Paths(vec![]))),
            deferred: Some(DeferredTool {
                capability: "ui.questions".into(),
                version: "1".into(),
                load_hint: Some("ask_user_question is only available on interactive hosts and cannot be loaded in non-interactive mode or subagents".into()),
            }),
            metadata: Some(ToolMetadata {
                source: "ziagent.interaction".into(),
                side_effect_scope: "runtime_control".into(),
                concurrency_safe: true,
                ..Default::default()
            }),
            ..Default::default()
        },
        queue,
    );
    if let Some(caps) = rt.store.get_resource_mut::<crate::capabilities::Capabilities>() {
        caps.register_native(
            crate::capabilities::CapabilityDescriptor {
                name: "ask_user_question".into(),
                kind: "native".into(),
                description: "Ask the user for genuinely missing information or preferences (1-4 questions, choices + free text); interactive hosts only."
                    .into(),
                source: "ziagent.interaction".into(),
            },
            "ask_user_question".into(),
        );
    }
    rt.hooks.on_pre_tick(maintain);
    register_extension(
        rt,
        "ziagent.questions",
        ExtensionProjection {
            background_work: |_| false,
        },
    );
}

fn queue(
    rt: &mut Runtime,
    event: StatefulCall,
    args: AskArgs,
) -> Result<StatefulReply, ziagent_core::error::ErrorReport> {
    let result = (|| -> Result<(), String> {
        if !rt.store.resource::<QuestionHost>().enabled
            || rt.store.get::<SpawnedBy>(event.agent).is_some()
        {
            return Err("no interactive user input channel on this host".into());
        }
        let questions = &args.questions;
        if questions.is_empty() || questions.len() > 4 {
            return Err("requires 1–4 questions per call".into());
        }
        let mut ids = std::collections::BTreeSet::new();
        for q in questions {
            if q.id.is_empty()
                || q.id.len() > 128
                || !ids.insert(&q.id)
                || q.question.trim().is_empty()
                || q.question.len() > 4096
                || q.options.len() > 8
            {
                return Err("question id must be unique, question text non-empty (<=4096 bytes), max 8 options".into());
            }
            let mut labels = std::collections::BTreeSet::new();
            if q.options.iter().any(|o| {
                o.label.trim().is_empty()
                    || o.label.len() > 512
                    || o.description.len() > 2048
                    || !labels.insert(&o.label)
            }) {
                return Err("option labels must be unique and non-empty (<=512 bytes), description <=2048 bytes".into());
            }
        }
        if !rt.store.has::<QuestionLedger>(event.agent) {
            rt.store.insert(event.agent, QuestionLedger::default());
        }
        let id = format!("question-{}-{}", event.agent_id.0, event.effect_id.as_u64());
        let ledger = rt.store.get_mut::<QuestionLedger>(event.agent).unwrap();
        while ledger.0.len() >= 16 {
            if let Some(index) = ledger.0.iter().position(|b| b.status != "pending") {
                ledger.0.remove(index);
            } else {
                return Err("pending question queue is full; wait for existing answers first".into());
            }
        }
        ledger.0.push(QuestionBatch {
            id: id.clone(),
            call_id: event.tool_call.id.to_string(),
            status: "pending".into(),
            questions: questions.clone(),
            answers: vec![],
        });
        rt.store
            .resource_mut::<QuestionHost>()
            .waiting
            .push(AwaitAnswer {
                effect_id: event.effect_id,
                agent: event.agent,
                batch: id,
            });
        Ok(())
    })();
    match result {
        Ok(()) => Ok(StatefulReply::Pending),
        Err(e) => Ok(StatefulReply::Immediate(ToolResult::failed(
            ToolExecutionError::other(e),
        ))),
    }
}

pub fn pending(rt: &Runtime) -> Option<QuestionView> {
    rt.store
        .get_resource::<LiveAgents>()?
        .roots(&rt.store)
        .filter_map(|agent| {
            let ledger = rt.store.get::<QuestionLedger>(agent)?;
            let batch = ledger.0.iter().find(|b| b.status == "pending")?;
            let (index, question) = batch
                .questions
                .iter()
                .enumerate()
                .find(|(_, q)| !batch.answers.iter().any(|a| a.question_id == q.id))?;
            Some(QuestionView {
                batch_id: batch.id.clone(),
                agent_id: rt.store.get::<AgentId>(agent)?.0.clone(),
                index,
                total: batch.questions.len(),
                question: question.clone(),
            })
        })
        .min_by(|a, b| a.batch_id.cmp(&b.batch_id))
}

pub fn skip(rt: &mut Runtime, batch: &str, reason: &str) -> Result<(), String> {
    if reason.trim().is_empty() {
        return Err("跳过需给出原因".into());
    }
    let waiting = rt
        .store
        .resource_mut::<QuestionHost>()
        .waiting
        .iter()
        .position(|a| a.batch == batch)
        .map(|idx| rt.store.resource_mut::<QuestionHost>().waiting.remove(idx));
    let await_item = waiting.ok_or("该问题已结束")?;
    let mut answers = Vec::new();
    if let Some(ledger) = rt.store.get_mut::<QuestionLedger>(await_item.agent)
        && let Some(b) = ledger.0.iter_mut().find(|b| b.id == batch)
    {
        b.status = "skipped".into();
        answers = b.answers.clone();
    }
    rt.complete_pending_call(
        await_item.effect_id,
        Ok(Answered::ToolResult {
            result: ToolResult::success(ToolOutput::json(
                json!({"status":"skipped","reason":reason,"answers":answers}),
            )),
        }),
        None,
    );
    Ok(())
}

pub fn respond(
    rt: &mut Runtime,
    batch_id: &str,
    question_id: &str,
    text: &str,
) -> Result<(), String> {
    respond_with_mode(rt, batch_id, question_id, text, false)
}

pub fn respond_with_mode(
    rt: &mut Runtime,
    batch_id: &str,
    question_id: &str,
    text: &str,
    custom: bool,
) -> Result<(), String> {
    if text.trim().is_empty() || text.len() > 8192 {
        return Err("回答不能为空且不能超过8192字节".into());
    }
    let (entity, index) = rt
        .store
        .entities_with::<QuestionLedger>()
        .into_iter()
        .find_map(|e| {
            rt.store
                .get::<QuestionLedger>(e)?
                .0
                .iter()
                .position(|b| b.id == batch_id && b.status == "pending")
                .map(|i| (e, i))
        })
        .ok_or("这个问题已结束或不存在")?;
    let batch = &rt.store.get::<QuestionLedger>(entity).unwrap().0[index];
    let q = batch
        .questions
        .iter()
        .find(|q| q.id == question_id)
        .ok_or("问题id不存在")?;
    if batch.answers.iter().any(|a| a.question_id == question_id) {
        return Err("这个问题已经回答，不重复覆盖".into());
    }
    let raw = text.trim();
    let mut selected = vec![];
    let mut free = Some(raw.to_owned());
    if !custom
        && !q.options.is_empty()
        && raw
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ',' | '，' | ' '))
    {
        for part in raw.split([',', '，', ' ']).filter(|p| !p.is_empty()) {
            let n = part.parse::<usize>().map_err(|_| "无效选项编号")?;
            let option = q.options.get(n.wrapping_sub(1)).ok_or("选项编号超出范围")?;
            if !selected.contains(&option.label) {
                selected.push(option.label.clone());
            }
        }
        if selected.is_empty() || (!q.multi_select && selected.len() != 1) {
            return Err("这道题只接受一个选项；多选题可用逗号分隔".into());
        }
        free = None;
    }
    let ledger = rt.store.get_mut::<QuestionLedger>(entity).unwrap();
    ledger.0[index].answers.push(UserAnswer {
        question_id: question_id.into(),
        selected,
        text: free,
    });
    maintain(rt);
    Ok(())
}

fn maintain(rt: &mut Runtime) {
    let host_enabled = rt.store.resource::<QuestionHost>().enabled;
    let agents: Vec<Entity> = rt.live_agents().to_vec();
    for agent in agents {
        // Fork 子代理保留与父会话 100% 字节一致的 LoadedTools 以命中父级 KV Cache（若调用则由 queue 拒绝）。
        if rt.store.has::<ForkedFrom>(agent)
            || rt
                .store
                .get::<crate::agents::AgentTask>(agent)
                .is_some_and(|t| t.lifetime == "fork")
        {
            continue;
        }
        let enabled = host_enabled && rt.store.get::<SpawnedBy>(agent).is_none();
        if !rt.store.has::<LoadedTools>(agent) {
            rt.store.insert(agent, LoadedTools::default());
        }
        let has = rt
            .store
            .get::<LoadedTools>(agent)
            .unwrap()
            .0
            .contains("ask_user_question");
        // 降级为延迟工具：不再为主会话自动注入常驻；仅在宿主不可用或子代理时剥离，
        // 模型经 tool_search 加载后保留（触发词：弹窗多选/让用户选）。
        if !enabled && has {
            rt.store
                .get_mut::<LoadedTools>(agent)
                .unwrap()
                .0
                .remove("ask_user_question");
        }
    }

    let waiting = std::mem::take(&mut rt.store.resource_mut::<QuestionHost>().waiting);
    let mut keep = Vec::new();
    let mut active = std::collections::BTreeSet::new();
    let mut completions = Vec::new();

    for item in waiting {
        let still_waiting = rt
            .turns
            .get(&item.agent)
            .is_some_and(|t| {
                t.tool_slots
                    .iter()
                    .any(|s| s.effect_id == item.effect_id && !s.settled)
            })
            || rt
                .programmatic
                .get(&item.effect_id)
                .is_some_and(|p| !p.settled);

        let Some(index) = rt
            .store
            .get::<QuestionLedger>(item.agent)
            .and_then(|l| l.0.iter().position(|b| b.id == item.batch))
        else {
            continue;
        };
        if !still_waiting {
            let ledger = rt.store.get_mut::<QuestionLedger>(item.agent).unwrap();
            if ledger.0[index].status == "pending" {
                ledger.0[index].status = "cancelled".into();
            }
            continue;
        }
        let batch = rt.store.get::<QuestionLedger>(item.agent).unwrap().0[index].clone();
        if batch.answers.len() == batch.questions.len() {
            rt.store.get_mut::<QuestionLedger>(item.agent).unwrap().0[index].status =
                "answered".into();
            completions.push((
                item.effect_id,
                json!({ "status": "answered", "question_id": item.batch, "answers": batch.answers }),
            ));
        } else {
            active.insert(item.batch.clone());
            keep.push(item);
        }
    }
    rt.store.resource_mut::<QuestionHost>().waiting = keep;

    for (effect_id, payload) in completions {
        rt.complete_pending_call(
            effect_id,
            Ok(Answered::ToolResult {
                result: ToolResult::success(ToolOutput::json(payload)),
            }),
            None,
        );
    }

    // 等待操作没有恢复时保留中断记录，不把缺失状态当成用户同意。
    let entities = rt.store.entities_with::<QuestionLedger>();
    for e in entities {
        let needs_mark = rt.store.get::<QuestionLedger>(e).is_some_and(|ledger| {
            ledger
                .0
                .iter()
                .any(|b| b.status == "pending" && !active.contains(&b.id))
        });
        if !needs_mark {
            continue;
        }
        if let Some(ledger) = rt.store.get_mut::<QuestionLedger>(e) {
            for batch in &mut ledger.0 {
                if batch.status == "pending" && !active.contains(&batch.id) {
                    batch.status = "interrupted".into();
                }
            }
        }
    }
}
