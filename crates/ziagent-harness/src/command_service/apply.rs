use super::*;

impl CommandService {
    pub(super) async fn apply(
        &mut self,
        command: Command,
        delivery_id: Option<String>,
    ) -> Result<Reply, HarnessError> {
        let s = &mut self.session;
        match command {
            Command::Submit {
                text,
                images,
                attachments,
                mode,
                effort,
            } => s.deliver_command_with_media(
                &text,
                &images,
                &attachments,
                effort.as_deref(),
                mode,
                delivery_id,
            )?,
            Command::AgentMessage { agent_id, text, mode } => {
                let delivered_to = s.deliver_to_agent(&agent_id, &text, mode)?;
                return Ok(Reply::Data(json!({"agent_message": true, "agent_id": delivered_to})));
            }
            Command::Slash {
                input,
                images,
                attachments,
                mode,
                effort,
            } => {
                return self
                    .apply_slash(&input, &images, &attachments, mode, effort.as_deref(), delivery_id)
                    .await;
            }
            Command::Cancel => {
                let restored_draft = s.cancel_with_draft()?;
                return Ok(Reply::Data(json!({
                    "cancelled": true,
                    "restored_draft": restored_draft,
                })));
            }
            Command::CancelRun { expected_run_id } => {
                let current = s.run_id();
                if current.as_deref() != Some(expected_run_id.as_str()) {
                    return Ok(Reply::Data(json!({
                        "cancelled": false,
                        "stale_run": true,
                        "current_run_id": current,
                    })));
                }
                let restored_draft = s.cancel_with_draft()?;
                return Ok(Reply::Data(json!({
                    "cancelled": true,
                    "restored_draft": restored_draft,
                })));
            }
            Command::RetryInterrupted => {
                s.retry_interrupted()?;
                return Ok(Reply::Data(json!({ "retried": true })));
            }
            Command::RecallPendingInput { id } => {
                // 抽回即放弃随附来源，不生效（与自动消费的 tick 差分互斥）。
                if let Some(req_id) = s.pending_request_id_for(&id) {
                    let _ = take_stored_origin(&mut self.pending_origins, &req_id);
                }
                return Ok(Reply::Data(s.recall_pending_input(&id)?));
            }
            Command::PromotePendingInput { id } => {
                // 提升即该排队输入被接纳的时点：随附来源此刻生效。
                if let Some(req_id) = s.pending_request_id_for(&id) {
                    if let Some(profile) = take_stored_origin(&mut self.pending_origins, &req_id) {
                        let resolved = resolve_origin_entrypoint(s.entrypoint_profile(), profile);
                        s.set_active_entrypoint(resolved);
                    }
                }
                return Ok(Reply::Data(s.promote_pending_input(&id)?));
            }
            Command::YieldActiveTool => {
                let yielded = s.yield_active_tools();
                return Ok(Reply::Data(json!({"yielded": yielded})));
            }
            Command::SetOutputStyle { style } => {
                s.set_output_style(&style)?;
            }
            Command::SetContentStyle { style } => {
                s.set_content_style(&style)?;
            }
            Command::PinConstraint { text } => {
                let added = s.pin_constraint(&text);
                return Ok(Reply::Data(json!({"added": added})));
            }
            Command::RemoveConstraint { index } => {
                let removed = s.remove_constraint(index);
                return Ok(Reply::Data(json!({"removed": removed})));
            }
            Command::Model { name } => s.set_model(&name)?,
            Command::Effort { value } => s.set_effort(&value)?,
            Command::ProbeModels => {
                let ids =
                    tokio::time::timeout(std::time::Duration::from_secs(12), s.probe_models())
                        .await
                        .map_err(|_| HarnessError::Model("模型目录探测超时".into()))??;
                return Ok(Reply::Data(json!({"model_ids":ids})));
            }
            Command::Mode { mode, enabled } => {
                s.mode(mode.name(), enabled)?;
            }
            Command::AgentLimit { limit } => s.agent_concurrency(limit)?,
            Command::Budget { budget } => s.set_run_budget(budget)?,
            Command::ResetExplore => s.reset_explore()?,
            Command::Goal {
                condition,
                criteria,
                max_continuations,
            } => s.goal(&condition, criteria, max_continuations)?,
            Command::ClearGoal => s.clear_goal()?,
            Command::Compact { focus } => {
                if let Some(arg) = focus.trim().strip_prefix("handover").map(str::trim) {
                    let brief = if arg.is_empty() {
                        "用户手动触发干净上下文新世代交接；保留当前目标、任务板与产物指针继续推进。"
                    } else {
                        arg
                    };
                    return Ok(Reply::Data(s.handover_epoch(brief, Vec::new())?));
                }
                s.compact(&focus)?
            }
            Command::Uncompact => s.uncompact()?,
            Command::SetCompaction {
                auto_compact,
                clear_percent: _,
                summary_percent,
                keep_percent,
            } => s.set_compaction(auto_compact, summary_percent, keep_percent)?,
            Command::SetContextLimit { limit } => s.set_context_limit(limit)?,
            Command::ContextTree => return Ok(Reply::Data(s.context_tree()?)),
            Command::Rewind {
                message_id,
                before,
                restore_files,
            } => {
                let data = s.rewind_with_files(&message_id, before, restore_files)?;
                return Ok(Reply::Data(data));
            }
            Command::RefreshContext => s.refresh_context()?,
            Command::Answer {
                batch,
                question,
                text,
                custom,
            } => s.answer_question_with_mode(&batch, &question, &text, custom)?,
            Command::SkipQuestion { batch, reason } => s.skip_question(&batch, &reason)?,
            Command::Session => return Ok(Reply::Session(Box::new(s.view()))),
            Command::SetEntrypoint { profile } => {
                s.set_active_entrypoint(profile);
                return Ok(Reply::Data(json!({ "entrypoint": s.entrypoint_profile() })));
            }
            Command::SetDynamicPrompt { tag, text } => {
                s.set_dynamic_prompt(&tag, Some(&text));
                return Ok(Reply::Data(json!({ "dynamic_prompt": tag })));
            }
            Command::SetToolTier { tier } => {
                s.set_tool_tier(&tier);
                return Ok(Reply::Data(json!({ "tool_tier": tier })));
            }
            Command::PreviewAck {
                seq,
                tab_id,
                ok,
                error,
                open_tabs,
            } => {
                crate::desktop_preview::record_ack(
                    s.harness.rt_mut(),
                    s.agent,
                    seq,
                    tab_id,
                    ok,
                    error,
                    open_tabs,
                );
                return Ok(Reply::Data(json!({ "acked": true, "seq": seq })));
            }
            Command::PreviewInteraction {
                kind,
                tab_id,
                path,
                summary,
            } => {
                crate::desktop_preview::record_interaction(
                    s.harness.rt_mut(),
                    s.agent,
                    &kind,
                    tab_id.as_deref(),
                    path.as_deref(),
                    summary.as_deref(),
                );
                return Ok(Reply::Data(json!({ "recorded": true })));
            }
            Command::RenameSession { title } => {
                return Ok(Reply::Data(s.rename_session(&title)?));
            }
            Command::SetShell { shell } => {
                let env = ziagent_tools::shell::set_preferred_shell(shell.as_deref())
                    .map_err(|e| HarnessError::Agent(e.to_string()))?;
                return Ok(Reply::Data(json!({ "shell_env": env })));
            }
            Command::Agents => return Ok(Reply::Data(json!({"agents":s.agent_views()}))),
            Command::Bots => return Ok(Reply::Data(s.bot_views()?)),
            Command::Memory { operation } => return Ok(Reply::Data(s.project_memory(operation)?)),
            Command::Trace => {
                let trace = crate::trace::inspect_session(s.session_dir())
                    .map_err(HarnessError::Agent)?;
                let formatted = crate::trace::format_trace(&trace);
                let tool_events = s.recent_tool_events(64);
                return Ok(Reply::Data(json!({
                    "trace": formatted,
                    "detail": trace,
                    "tool_events": tool_events,
                })));
            }
            Command::Usage => {
                let cfg = s.active_model_config().cloned();
                let ws = s.workspace_dir().to_path_buf();
                let report = crate::usage::compute_usage_report(
                    cfg.as_ref(),
                    std::slice::from_ref(&ws),
                    &crate::usage::UsageQuery::default(),
                )
                .map_err(HarnessError::Agent)?;
                let formatted = crate::usage::format_usage_summary(&report);
                return Ok(Reply::Data(json!({ "usage": formatted, "report": report })));
            }
            Command::Todo { operation } => match operation {
                TodoCommand::Show => {
                    return Ok(Reply::Data(json!({ "todo": s.todo_state() })));
                }
                TodoCommand::Plan { text } => {
                    s.todo_plan(&text)?;
                }
                TodoCommand::Require { enabled } => {
                    s.set_todo_required(enabled)?;
                    return Ok(Reply::Data(json!({ "todo": s.todo_state() })));
                }
                TodoCommand::SetCollapsed { collapsed } => {
                    s.set_todo_collapsed(collapsed)?;
                    return Ok(Reply::Data(json!({ "todo": s.todo_state() })));
                }
                TodoCommand::Clear => {
                    s.clear_todo()?;
                    return Ok(Reply::Data(json!({ "todo": s.todo_state() })));
                }
            },
            Command::Evolve { operation } => return self.run_evolve(operation).await,
            Command::Events { after, limit } => return Ok(Reply::Events(s.events(after, limit)?)),
            Command::Artifact { reference } => return Ok(Reply::Artifact(s.artifact(&reference)?)),
            Command::Shutdown => {
                s.shutdown()?;
                return Ok(Reply::Closed);
            }
        }
        Ok(Reply::Accepted { run_id: s.run_id() })
    }

    pub(super) async fn run_evolve(&mut self, operation: EvolveCommand) -> Result<Reply, HarnessError> {
        let workspace = self.session.workspace_dir().to_path_buf();
        let data = match operation {
            EvolveCommand::Status => {
                json!({ "evolution": crate::evolution::list_status(&workspace) })
            }
            EvolveCommand::Plan { goal } => {
                self.session.evolve_plan(goal.as_deref())?;
                return Ok(Reply::Accepted {
                    run_id: self.session.run_id(),
                });
            }
            EvolveCommand::Approve { id } => {
                let dest = crate::evolution::approve_draft(&workspace, &id)
                    .map_err(HarnessError::Agent)?;
                let _ = self.session.register_evolved_skill(&id, &dest);
                json!({ "evolution": { "approved": id, "skill_path": dest, "hot_registered": true } })
            }
            EvolveCommand::Reject { id } => {
                crate::evolution::reject_draft(&workspace, &id).map_err(HarnessError::Agent)?;
                json!({ "evolution": { "rejected": id } })
            }
            EvolveCommand::Prune => {
                let retired = crate::evolution::prune_underperforming(
                    &workspace,
                    ziagent_core::now_ms(),
                )
                .map_err(HarnessError::Agent)?;
                json!({ "evolution": { "retired": retired } })
            }
            EvolveCommand::Bench => {
                let report = tokio::task::spawn_blocking(crate::evolution::eval_bench)
                    .await
                    .map_err(|e| HarnessError::Agent(format!("评测执行失败：{e}")))??;
                json!({ "evolution": { "bench": report } })
            }
        };
        Ok(Reply::Data(data))
    }

}
