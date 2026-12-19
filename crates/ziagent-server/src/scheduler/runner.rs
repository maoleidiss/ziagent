//! 定时任务后台调度主循环与单次作业执行器。
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::Duration;

use tokio::sync::{Notify, RwLock, broadcast};
use ziagent_harness::usage::now_ms;

use crate::daemon::SessionManager;
use super::host::ScheduleHost;
// Protocol command/view types are consumed via scheduler::host::ScheduleHost.

use super::{MisfirePolicy, SchedulePushEvent, ScheduleRunStatus, ScheduleTarget, ScheduledJob, ScheduledRunRecord, SchedulerState, next_slot_after, refresh_job_computed_fields};

pub(super) async fn run_scheduler_loop(
    state: Arc<RwLock<SchedulerState>>,
    wake: Arc<Notify>,
    events_tx: broadcast::Sender<SchedulePushEvent>,
    manager: Weak<SessionManager>,
) {
    loop {
        let now = now_ms();
        let mut to_launch: Vec<(ScheduledJob, u64, bool)> = Vec::new();
        let mut earliest_next: Option<u64> = None;

        {
            let mut guard = state.write().await;
            let runs_snapshot = guard.runs_by_job.clone();
            let mut dirty = false;

            for idx in 0..guard.jobs.len() {
                let (job_snap, missed_slot_opt, next_run_opt) = {
                    let job = &mut guard.jobs[idx];
                    refresh_job_computed_fields(job, &runs_snapshot, now);
                    if !job.enabled || job.running {
                        continue;
                    }
                    (job.clone(), job.overdue_missed_slot_ms, job.next_run_at_ms)
                };

                // 1. 检测是否存在已超时且尚未完成执行的最近周期槽位（Misfire / Catch-up）
                if job_snap.misfire_policy == MisfirePolicy::CatchUpOnce
                    && let Some(missed_slot) = missed_slot_opt
                    && !guard
                        .attempted_catchup
                        .contains(&(job_snap.id.clone(), missed_slot))
                {
                    guard
                        .attempted_catchup
                        .insert((job_snap.id.clone(), missed_slot));
                    let is_catch_up = now.saturating_sub(missed_slot) >= 15_000;
                    to_launch.push((job_snap, missed_slot, is_catch_up));
                    dirty = true;
                    continue;
                }

                if let Some(next_at) = next_run_opt {
                    earliest_next = Some(earliest_next.map_or(next_at, |e| e.min(next_at)));
                }
            }
            if dirty {
                let _ = guard.save_jobs();
            }
        }

        for (job, slot_ms, catch_up) in to_launch {
            let _ = spawn_job_execution(
                state.clone(),
                wake.clone(),
                events_tx.clone(),
                manager.clone(),
                job,
                Some(slot_ms),
                catch_up,
            )
            .await;
        }

        match earliest_next {
            None => {
                // 零启用任务：纯阻塞休眠直到有新任务/配置变更
                wake.notified().await;
            }
            Some(next_ms) => {
                let wait_ms = next_ms.saturating_sub(now_ms()).min(3_600_000);
                if wait_ms == 0 {
                    tokio::task::yield_now().await;
                } else {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
                        _ = wake.notified() => {}
                    }
                }
            }
        }
    }
}

pub(super) async fn spawn_job_execution(
    state: Arc<RwLock<SchedulerState>>,
    wake: Arc<Notify>,
    events_tx: broadcast::Sender<SchedulePushEvent>,
    manager: Weak<SessionManager>,
    job: ScheduledJob,
    scheduled_for_ms: Option<u64>,
    catch_up: bool,
) -> Result<ScheduledRunRecord, String> {
    let started_at_ms = now_ms();
    let run_id = format!("run_{}", uuid::Uuid::new_v4().simple());
    let record = ScheduledRunRecord {
        run_id: run_id.clone(),
        job_id: job.id.clone(),
        scheduled_for_ms,
        started_at_ms,
        finished_at_ms: None,
        duration_ms: None,
        status: ScheduleRunStatus::Running,
        catch_up,
        // v16: 手动运行记下它满足的下一个槽位，槽位到期不与 run_now 撞车双跑。
        satisfied_slot_ms: if scheduled_for_ms.is_none() && !catch_up {
            next_slot_after(&job.trigger, job.created_at_ms, started_at_ms)
        } else {
            None
        },
        trigger_kind: if catch_up {
            "catch_up".into()
        } else if scheduled_for_ms.is_some() {
            "scheduled".into()
        } else {
            "manual".into()
        },
        session_id: None,
        session_dir: None,
        workspace: Some(job.workspace.clone()),
        summary: None,
        error: None,
        tokens: None,
        model_calls: None,
    };

    {
        let mut guard = state.write().await;
        if let Some(j) = guard.jobs.iter_mut().find(|j| j.id == job.id) {
            j.running = true;
            j.last_run_at_ms = Some(started_at_ms);
            j.last_status = Some("running".into());
        }
        let _ = guard.append_run(&record);
        let _ = guard.save_jobs();
    }
    let _ = events_tx.send(SchedulePushEvent::JobRunUpdated {
        job_id: job.id.clone(),
        run: Box::new(record.clone()),
    });

    let state_done = state.clone();
    let wake_done = wake.clone();
    let tx_done = events_tx.clone();
    let job_clone = job.clone();
    let rec_init = record.clone();

    tokio::spawn(async move {
        let final_rec = execute_job_once(manager, &state_done, &job_clone, rec_init).await;
        let finish_ms = now_ms();
        {
            let mut guard = state_done.write().await;
            let _ = guard.append_run(&final_rec);
            let runs_snapshot = guard.runs_by_job.clone();
            if let Some(j) = guard.jobs.iter_mut().find(|j| j.id == job_clone.id) {
                j.running = false;
                j.last_duration_ms = final_rec.duration_ms;
                j.last_status = Some(final_rec.status.as_str().to_owned());
                if let Some(ref sid) = final_rec.session_id {
                    j.last_session_id = Some(sid.clone());
                }
                if let Some(ref sum) = final_rec.summary {
                    j.last_summary = Some(sum.clone());
                }
                // 一次性任务成功执行后自动标记完成并关闭
                if j.trigger.is_once() && final_rec.status == ScheduleRunStatus::Succeeded {
                    j.enabled = false;
                }
                refresh_job_computed_fields(j, &runs_snapshot, finish_ms);
            }
            let _ = guard.save_jobs();
        }
        let hook_ws = PathBuf::from(&job_clone.workspace);
        let hook_payload = serde_json::json!({
            "job_id": job_clone.id.clone(),
            "job_name": job_clone.name.clone(),
            "run_id": final_rec.run_id.clone(),
            "status": final_rec.status.as_str(),
            "summary": final_rec.summary.clone(),
            "error": final_rec.error.clone(),
            "duration_ms": final_rec.duration_ms,
        });
        let _ = tx_done.send(SchedulePushEvent::JobRunUpdated {
            job_id: job_clone.id,
            run: Box::new(final_rec),
        });
        wake_done.notify_one();
        tokio::task::spawn_blocking(move || {
            ziagent_harness::user_hooks::fire_workspace_daemon_event(
                &hook_ws,
                ziagent_harness::user_hooks::config::HookEventKind::DaemonJobCompleted,
                hook_payload,
            );
        });
    });

    Ok(record)
}

async fn execute_job_once(
    manager: Weak<SessionManager>,
    state: &Arc<RwLock<SchedulerState>>,
    job: &ScheduledJob,
    mut rec: ScheduledRunRecord,
) -> ScheduledRunRecord {
    let Some(mgr) = manager.upgrade() else {
        let fin = now_ms();
        rec.status = ScheduleRunStatus::Interrupted;
        rec.finished_at_ms = Some(fin);
        rec.duration_ms = Some(fin.saturating_sub(rec.started_at_ms));
        rec.error = Some("守护进程已停止".into());
        return rec;
    };

    let outcome: Result<(Option<String>, Option<String>, Option<String>, Option<u64>, Option<u64>), String> =
        match &job.target {
            ScheduleTarget::GroupChat { group_id } => {
                match mgr.send_group(job, group_id).await {
                    Ok(text) => Ok((None, None, Some(text), None, None)),
                    Err(e) => Err(e),
                }
            }
            ScheduleTarget::PersistentBot {
                scope,
                name,
                new_topic,
            } => {
                match mgr.open_persistent(scope, name, *new_topic).await {
                    Ok(sid) => {
                        let res = mgr.run_prompt(&sid, job).await;
                        res.map(|(txt, tok, calls)| (Some(sid), None, txt, tok, calls))
                    }
                    Err(e) => Err(e),
                }
            }
            ScheduleTarget::IsolatedSession => {
                match mgr.open_isolated(job, &rec.run_id).await {
                    Ok(sid) => {
                        let res = mgr.run_prompt(&sid, job).await;
                        ScheduleHost::close_session(mgr.as_ref(), &sid).await;
                        let sdir = state
                            .read()
                            .await
                            .root
                            .join("sessions")
                            .join(&job.id)
                            .join(&rec.run_id)
                            .display()
                            .to_string();
                        res.map(|(txt, tok, calls)| (Some(sid), Some(sdir), txt, tok, calls))
                    }
                    Err(e) => Err(e),
                }
            }
        };

    let fin = now_ms();
    rec.finished_at_ms = Some(fin);
    rec.duration_ms = Some(fin.saturating_sub(rec.started_at_ms));
    match outcome {
        Ok((sid, sdir, summary, tokens, calls)) => {
            rec.status = ScheduleRunStatus::Succeeded;
            rec.session_id = sid;
            rec.session_dir = sdir;
            rec.summary = summary;
            rec.tokens = tokens;
            rec.model_calls = calls;
        }
        Err(err) => {
            rec.status = ScheduleRunStatus::Failed;
            rec.error = Some(err);
        }
    }
    rec
}

