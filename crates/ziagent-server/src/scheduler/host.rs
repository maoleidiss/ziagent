//! Scheduler host abstraction: the runner depends only on this surface,
//! not on the concrete `SessionManager`. Implemented by `SessionManager`
//! in daemon.rs; the default `run_prompt` here is the former
//! runner-local `run_session_prompt` logic.
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use crate::protocol::{Command, CommandRequest, DisplayItem, Failure, InputMode, Reply};
use crate::worker::View;

use super::ScheduledJob;

pub trait ScheduleHost: Send + Sync {
    fn dispatch(
        &self,
        session_id: &str,
        request: CommandRequest,
    ) -> impl Future<Output = Result<Result<Reply, Failure>, String>> + Send;

    fn subscribe(
        &self,
        session_id: &str,
    ) -> impl Future<Output = Result<watch::Receiver<Arc<View>>, String>> + Send;

    /// Open a fresh isolated session for one run; returns the session id.
    fn open_isolated(
        &self,
        job: &ScheduledJob,
        run_id: &str,
    ) -> impl Future<Output = Result<String, String>> + Send;

    /// Open/attach a persistent-bot session for a schedule target.
    fn open_persistent(
        &self,
        scope: &str,
        name: &str,
        new_topic: bool,
    ) -> impl Future<Output = Result<String, String>> + Send;

    /// Deliver the job prompt to a group chat; returns the summary text.
    fn send_group(
        &self,
        job: &ScheduledJob,
        group_id: &str,
    ) -> impl Future<Output = Result<String, String>> + Send;

    fn close_session(&self, session_id: &str) -> impl Future<Output=()> + Send;

    /// Submit the job prompt and wait for the turn to settle.
    /// Returns (summary, tokens, model_calls).
    fn run_prompt(
        &self,
        session_id: &str,
        job: &ScheduledJob,
    ) -> impl Future<Output = Result<(Option<String>, Option<u64>, Option<u64>), String>> + Send {
        async move {
        let effective_budget = job.run_budget.clone().or_else(|| {
            job.light.then(|| ziagent_core::execution::RunBudget {
                max_model_calls: Some(2),
                max_tool_calls: Some(8),
                max_tokens: None,
                timeout_secs: Some(180),
            })
        });
        if let Some(ref budget) = effective_budget {
            let _ = self
                .dispatch(
                    session_id,
                    CommandRequest {
                        request_id: None,
                        command: Command::Budget {
                            budget: budget.clone(),
                        },
                    },
                )
                .await;
        }
        if let Some(ref model) = job.model
            && !model.trim().is_empty()
        {
            let _ = self
                .dispatch(
                    session_id,
                    CommandRequest {
                        request_id: None,
                        command: Command::Model {
                            name: model.clone(),
                        },
                    },
                )
                .await;
        }

        let mut rx = self.subscribe(session_id).await?;
        let reply = self
            .dispatch(
                session_id,
                CommandRequest {
                    request_id: Some(format!("sched-{}", uuid::Uuid::new_v4().simple())),
                    command: Command::Submit {
                        text: job.prompt.clone(),
                        images: Vec::new(),
                        attachments: Vec::new(),
                        mode: InputMode::Queue,
                        effort: job.effort.clone(),
                    },
                },
            )
            .await?;
        if let Err(failure) = reply {
            return Err(failure.message);
        }

        let timeout_dur = Duration::from_secs(
            job.run_budget
                .as_ref()
                .and_then(|b| b.timeout_secs)
                .unwrap_or(1800)
                .clamp(30, 7200),
        );
        let mut saw_busy = false;
        let wait_res = tokio::time::timeout(timeout_dur, async {
            loop {
                {
                    let v = rx.borrow_and_update();
                    if v.closed {
                        return Err("定时会话已意外关闭".to_owned());
                    }
                    if v.session.busy {
                        saw_busy = true;
                    } else if saw_busy && v.session.activity.is_none() {
                        if let Some(ref err) = v.error {
                            return Err(err.clone());
                        }
                        let summary = v
                            .session
                            .items
                            .iter()
                            .rev()
                            .find_map(|item| match item {
                                DisplayItem::Assistant { text, .. } if !text.trim().is_empty() => {
                                    Some(text.chars().take(180).collect::<String>())
                                }
                                _ => None,
                            });
                        let tokens = v.session.task_tokens;
                        let calls = v.session.run.as_ref().map(|r| r.model_calls);
                        return Ok((summary, tokens, calls));
                    }
                }
                if rx.changed().await.is_err() {
                    return Err("定时会话状态流中断".to_owned());
                }
            }
        })
        .await;

        match wait_res {
            Ok(res) => res,
            Err(_) => {
                let _ = self
                    .dispatch(
                        session_id,
                        CommandRequest {
                            request_id: None,
                            command: Command::Cancel,
                        },
                    )
                    .await;
                Err("定时任务执行超时".into())
            }
        }
        }
    }
}
