use super::*;

impl CommandService {
    pub(super) async fn apply_slash(
        &mut self,
        input: &str,
        images: &[ImageInput],
        attachments: &[AttachmentInput],
        mode: InputMode,
        effort: Option<&str>,
        delivery_id: Option<String>,
    ) -> Result<Reply, HarnessError> {
        let trimmed = input.trim();
        let (head_raw, rest) = split_first_word(trimmed);
        if trimmed.is_empty() || !trimmed.starts_with('/') || head_raw[1..].contains('/') {
            self.session.deliver_command_with_media(
                trimmed,
                images,
                attachments,
                effort,
                mode,
                delivery_id,
            )?;
            return Ok(Reply::Accepted {
                run_id: self.session.run_id(),
            });
        }
        let head = head_raw.to_ascii_lowercase();
        match head.as_str() {
            "/help" => return Ok(Reply::Data(slash_help_payload())),
            "/status" => {
                if !rest.is_empty() {
                    return Err(HarnessError::Agent("/status 不接受参数".into()));
                }
                return Ok(Reply::Data(self.session.status_summary()));
            }
            "/model" => {
                if rest.is_empty() {
                    return Ok(Reply::Data(self.session.model_summary()));
                }
                if rest.eq_ignore_ascii_case("probe") {
                    let ids = tokio::time::timeout(
                        std::time::Duration::from_secs(12),
                        self.session.probe_models(),
                    )
                    .await
                    .map_err(|_| HarnessError::Model("模型目录探测超时".into()))??;
                    return Ok(Reply::Data(json!({"model_ids": ids})));
                }
                self.session.set_model(rest)?;
                return Ok(Reply::Data(self.session.model_summary()));
            }
            "/compact" => {
                if let Some(arg) = rest.strip_prefix("handover").map(str::trim) {
                    let brief = if arg.is_empty() {
                        "用户手动触发干净上下文新世代交接；保留当前目标、任务板与产物指针继续推进。"
                    } else {
                        arg
                    };
                    let out = self.session.handover_epoch(brief, Vec::new())?;
                    return Ok(Reply::Data(out));
                }
                if let Some(arg) = rest.strip_prefix("auto").map(str::trim)
                    && !arg.is_empty()
                {
                    return match arg.to_ascii_lowercase().as_str() {
                        "on" | "true" | "1" => Ok(Reply::Data(self.session.context_summary())),
                        "off" | "false" | "0" => Err(HarnessError::Agent(
                            "上下文自动压缩默认强制开启，不支持关闭".into(),
                        )),
                        _ => Err(HarnessError::Agent("上下文自动压缩默认强制开启".into())),
                    };
                }
                if let Some(arg) = rest.strip_prefix("threshold").map(str::trim) {
                    let nums: Vec<u8> = arg
                        .split_whitespace()
                        .map(|s| s.trim_end_matches('%').parse::<u8>())
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|_| {
                            HarnessError::Agent(
                                "/compact threshold <summary%> [keep%] 需要整数百分比".into(),
                            )
                        })?;
                    let (summary, keep) = match nums.as_slice() {
                        [s] => (*s, None),
                        [s, k] => (*s, Some(*k)),
                        [_, s, k] => (*s, Some(*k)),
                        _ => {
                            return Err(HarnessError::Agent(
                                "/compact threshold <summary%> [keep%]".into(),
                            ));
                        }
                    };
                    self.session
                        .set_compaction(Some(true), Some(summary), keep)?;
                    return Ok(Reply::Data(self.session.context_summary()));
                }
                self.session.compact(rest)?;
                return Ok(Reply::Accepted {
                    run_id: self.session.run_id(),
                });
            }
            "/uncompact" => {
                if !rest.is_empty() {
                    return Err(HarnessError::Agent("/uncompact 不接受参数".into()));
                }
                self.session.uncompact()?;
                return Ok(Reply::Accepted {
                    run_id: self.session.run_id(),
                });
            }
            "/context" => {
                if rest.is_empty() {
                    return Ok(Reply::Data(self.session.context_summary()));
                }
                if rest.eq_ignore_ascii_case("refresh") {
                    self.session.refresh_context()?;
                    return Ok(Reply::Data(self.session.context_summary()));
                }
                if rest.eq_ignore_ascii_case("tree") {
                    return Ok(Reply::Data(self.session.context_tree()?));
                }
                if let Some(raw_limit) = rest.strip_prefix("limit").map(str::trim) {
                    let limit = if matches!(
                        raw_limit.to_ascii_lowercase().as_str(),
                        "auto" | "default" | "reset"
                    ) {
                        None
                    } else {
                        Some(parse_token_limit(raw_limit).ok_or_else(|| {
                            HarnessError::Agent(
                                "/context limit 需要正整数、如 200K / 1M，或 auto".into(),
                            )
                        })?)
                    };
                    self.session.set_context_limit(limit)?;
                    return Ok(Reply::Data(self.session.context_summary()));
                }
                return Err(HarnessError::Agent(
                    "/context 支持无参数、refresh、tree 或 limit <N|auto>".into(),
                ));
            }
            "/agents" => {
                if rest.is_empty() {
                    return Ok(Reply::Data(json!({"agents": self.session.agent_views()})));
                }
                if let Some(raw_n) = rest.strip_prefix("limit").map(str::trim) {
                    let limit = raw_n
                        .parse::<usize>()
                        .map_err(|_| HarnessError::Agent("/agents limit 需要 1..64 的整数".into()))?;
                    self.session.agent_concurrency(limit)?;
                    return Ok(Reply::Data(json!({"agent_limit": limit})));
                }
                return Err(HarnessError::Agent(
                    "/agents 支持无参数查看或 limit <1..64>".into(),
                ));
            }
            "/bots" | "/bot" => {
                if !rest.is_empty() {
                    return Err(HarnessError::Agent("/bots 不接受参数".into()));
                }
                return Ok(Reply::Data(self.session.bot_views()?));
            }
            "/hooks" => {
                let (sub, _) = split_first_word(rest);
                return match sub.to_ascii_lowercase().as_str() {
                    "" | "status" | "list" => Ok(Reply::Data(self.session.hooks_summary())),
                    "trust" => Ok(Reply::Data(self.session.trust_hooks()?)),
                    "replay" => Ok(Reply::Data(self.session.hooks_replay()?)),
                    "audit" => Ok(Reply::Data(self.session.harness_audit())),
                    _ => Err(HarnessError::Agent(
                        "/hooks 支持 status、trust、replay、audit".into(),
                    )),
                };
            }
            "/usage" => {
                let cfg = self.session.active_model_config().cloned();
                let ws = self.session.workspace_dir().to_path_buf();
                let report = crate::usage::compute_usage_report(
                    cfg.as_ref(),
                    std::slice::from_ref(&ws),
                    &crate::usage::UsageQuery::default(),
                )
                .map_err(HarnessError::Agent)?;
                let formatted = crate::usage::format_usage_summary(&report);
                return Ok(Reply::Data(json!({ "usage": formatted, "report": report })));
            }
            "/style" => {
                if rest.is_empty() {
                    let cur = self.session.view().output_style;
                    return Ok(Reply::Data(json!({"output_style": cur})));
                }
                self.session.set_output_style(rest)?;
                return Ok(Reply::Data(json!({"output_style": self.session.view().output_style})));
            }
            "/pin" => {
                let (sub, sub_rest) = split_first_word(rest);
                if rest.is_empty() || sub.eq_ignore_ascii_case("list") {
                    return Ok(Reply::Data(json!({"pinned_constraints": self.session.view().pinned_constraints})));
                }
                if matches!(sub.to_ascii_lowercase().as_str(), "del" | "rm" | "remove") {
                    let idx: usize = sub_rest
                        .parse()
                        .map_err(|_| HarnessError::Agent("/pin del 需要约束序号（从 1 开始）".into()))?;
                    let removed = idx > 0 && self.session.remove_constraint(idx - 1);
                    return Ok(Reply::Data(json!({
                        "removed": removed,
                        "pinned_constraints": self.session.view().pinned_constraints,
                    })));
                }
                let added = self.session.pin_constraint(rest);
                return Ok(Reply::Data(json!({
                    "added": added,
                    "pinned_constraints": self.session.view().pinned_constraints,
                })));
            }
            "/evolve" => {
                let (sub, sub_rest) = split_first_word(rest);
                let op = match sub.to_ascii_lowercase().as_str() {
                    "" | "status" => EvolveCommand::Status,
                    "plan" => EvolveCommand::Plan {
                        goal: (!sub_rest.is_empty()).then(|| sub_rest.to_owned()),
                    },
                    "approve" if !sub_rest.is_empty() => EvolveCommand::Approve {
                        id: sub_rest.to_owned(),
                    },
                    "approve" => {
                        return Err(HarnessError::Agent("/evolve approve 需要草案 ID".into()));
                    }
                    "reject" if !sub_rest.is_empty() => EvolveCommand::Reject {
                        id: sub_rest.to_owned(),
                    },
                    "reject" => {
                        return Err(HarnessError::Agent("/evolve reject 需要草案 ID".into()));
                    }
                    "prune" => EvolveCommand::Prune,
                    "bench" => EvolveCommand::Bench,
                    _ => {
                        return Err(HarnessError::Agent(
                            "/evolve 支持 status、plan [目标]、approve <id>、reject <id>、bench"
                                .into(),
                        ));
                    }
                };
                return self.run_evolve(op).await;
            }
            "/memory" => {
                let parse_revoke = |raw: &str, cmd: &str| -> Result<(String, u64), HarnessError> {
                    let (key, ver_raw) = split_first_word(raw);
                    let version = ver_raw.parse::<u64>().map_err(|_| {
                        HarnessError::Agent(format!("{cmd} <key> <version> 需要整数版本号"))
                    })?;
                    Ok((key.to_owned(), version))
                };
                let (sub, sub_rest) = split_first_word(rest);
                let op = match sub.to_ascii_lowercase().as_str() {
                    "" | "list" => MemoryCommand::List {
                        query: sub_rest.to_owned(),
                    },
                    "pending" => MemoryCommand::Pending,
                    "approve" => {
                        if sub_rest.is_empty() {
                            return Err(HarnessError::Agent("/memory approve 需要草案 ID".into()));
                        }
                        MemoryCommand::Approve {
                            id: sub_rest.to_owned(),
                        }
                    }
                    "revoke" => {
                        let (key, version) = parse_revoke(sub_rest, "/memory revoke")?;
                        MemoryCommand::Revoke { key, version }
                    }
                    "user" => {
                        let (u_sub, u_rest) = split_first_word(sub_rest);
                        match u_sub.to_ascii_lowercase().as_str() {
                            "" | "list" => MemoryCommand::UserList {
                                query: u_rest.to_owned(),
                            },
                            "prune" => MemoryCommand::UserPrune,
                            "revoke" => {
                                let (key, version) = parse_revoke(u_rest, "/memory user revoke")?;
                                MemoryCommand::UserRevoke { key, version }
                            }
                            _ => {
                                return Err(HarnessError::Agent(
                                    "/memory user 支持 list [关键词]、prune、revoke <key> <version>"
                                        .into(),
                                ));
                            }
                        }
                    }
                    _ => {
                        return Err(HarnessError::Agent(
                            "/memory 支持 list [关键词]、pending、approve <id>、revoke <key> <version>、user [list|prune|revoke]"
                                .into(),
                        ));
                    }
                };
                return Ok(Reply::Data(self.session.project_memory(op)?));
            }
            "/rewind" => {
                let mut restore_files = false;
                let mut target_id = None;
                for tok in rest.split_whitespace() {
                    if matches!(tok, "--files" | "--code" | "-f") {
                        restore_files = true;
                    } else if target_id.is_none() {
                        target_id = Some(tok);
                    }
                }
                let Some(mid) = target_id else {
                    return Err(HarnessError::Agent(
                        "/rewind 需要消息 ID（如 /rewind m3 或 /rewind m3 --files）".into(),
                    ));
                };
                return Ok(Reply::Data(
                    self.session.rewind_with_files(mid, false, restore_files)?,
                ));
            }
            "/rename" => {
                if rest.is_empty() {
                    return Err(HarnessError::Agent("/rename 需要新会话名称".into()));
                }
                return Ok(Reply::Data(self.session.rename_session(rest)?));
            }
            _ => {}
        }

        // 单命令快捷子动作（探索已内化：仅保留账本摘要只读查询）
        if head == "/explore" && rest.eq_ignore_ascii_case("status") {
            return Ok(Reply::Data(self.session.explore_summary()));
        }
        let has_media = !images.is_empty() || !attachments.is_empty();
        if head == "/goal" && (rest.is_empty() || rest.eq_ignore_ascii_case("status")) && !has_media {
            return Ok(Reply::Data(self.session.goal_summary()));
        }
        if head == "/goal"
            && matches!(
                rest.to_ascii_lowercase().as_str(),
                "clear" | "stop" | "off" | "reset" | "none" | "cancel"
            )
            && !has_media
        {
            self.session.clear_goal()?;
            return Ok(Reply::Data(self.session.goal_summary()));
        }
        if head == "/todo"
            && (rest.is_empty() || rest.eq_ignore_ascii_case("show"))
            && !has_media
        {
            return Ok(Reply::Data(json!({ "todo": self.session.todo_state() })));
        }
        if head == "/todo" && rest.eq_ignore_ascii_case("clear") && !has_media {
            self.session.clear_todo()?;
            return Ok(Reply::Data(json!({ "todo": self.session.todo_state() })));
        }
        if head == "/effort" {
            if rest.is_empty() && !has_media {
                return Ok(Reply::Data(self.session.effort_summary()));
            }
            let (val, after_val) = split_first_word(rest);
            if after_val.is_empty() && !has_media && !val.starts_with('/') {
                self.session.set_effort(val)?;
                return Ok(Reply::Data(self.session.effort_summary()));
            }
        }

        // 可组合策略 / Goal / Todo / Effort 前缀链解析（支持任意顺序叠加）
        let mut mode_ops: Vec<(&'static str, bool, bool)> = Vec::new();
        let mut clear_goal_flag = false;
        let mut goal_flag = false;
        let mut todo_flag = false;
        let mut todo_require: Option<bool> = None;
        let mut effort_override: Option<String> = None;
        let mut cursor = trimmed;
        let mut parsed_any = false;

        while cursor.starts_with('/') {
            let (tok, next_rest) = split_first_word(cursor);
            if tok[1..].contains('/') {
                break;
            }
            match tok.to_ascii_lowercase().as_str() {
                "/normal" => {
                    mode_ops.push(("normal", true, true));
                    cursor = next_rest;
                    parsed_any = true;
                }
                "/plan" | "/swarm" => {
                    let mode_name = if tok.eq_ignore_ascii_case("/plan") { "plan" } else { "swarm" };
                    let (enabled, explicit, after) = consume_toggle_with_explicit(tok, next_rest)?;
                    mode_ops.push((mode_name, enabled, explicit));
                    cursor = after;
                    parsed_any = true;
                }
                "/explore" => {
                    return Err(HarnessError::Agent(
                        "探索模式已内化删除：竞争假设与证据账本已并入计划模式，直接使用 /plan（research_update 随计划自动解锁）；查看账本用 /explore status".into(),
                    ));
                }
                "/goal" => {
                    let (arg, after_arg) = split_first_word(next_rest);
                    if matches!(
                        arg.to_ascii_lowercase().as_str(),
                        "clear" | "stop" | "off" | "reset" | "none" | "cancel"
                    ) && (after_arg.is_empty() || after_arg.starts_with('/'))
                    {
                        clear_goal_flag = true;
                        cursor = after_arg;
                    } else {
                        goal_flag = true;
                        cursor = next_rest;
                    }
                    parsed_any = true;
                }
                "/todo" => {
                    let (arg, after_arg) = split_first_word(next_rest);
                    if matches!(arg.to_ascii_lowercase().as_str(), "require" | "on" | "off")
                        && (after_arg.is_empty() || after_arg.starts_with('/'))
                    {
                        todo_require = Some(!arg.eq_ignore_ascii_case("off"));
                        cursor = after_arg;
                    } else {
                        todo_flag = true;
                        cursor = next_rest;
                    }
                    parsed_any = true;
                }
                "/effort" => {
                    let (val, after_val) = split_first_word(next_rest);
                    if val.is_empty() || val.starts_with('/') {
                        return Err(HarnessError::Agent(
                            "/effort 需要档位（如 low/high/max/ultra/unset）或 budget:N".into(),
                        ));
                    }
                    effort_override = Some(val.to_owned());
                    cursor = after_val;
                    parsed_any = true;
                }
                "/ultrathink" => {
                    return Err(HarnessError::Agent(
                        "深思模式已删除；深度思考请改用 /effort ultra 选择档位".into(),
                    ));
                }
                _ => {
                    if !parsed_any {
                        return Err(HarnessError::Agent(format!(
                            "未知命令 {tok}；输入 /help 查看可用命令"
                        )));
                    }
                    break;
                }
            }
        }

        let prompt = cursor.trim();
        let has_payload = !prompt.is_empty() || has_media;
        if goal_flag && prompt.is_empty() {
            return Err(HarnessError::Agent(
                "/goal 需要目标条件，或使用 /goal clear 清除".into(),
            ));
        }
        let effective_effort = effort_override.as_deref().or(effort);
        if has_payload {
            if (goal_flag || todo_flag || effective_effort.is_some()) && self.session.is_busy() {
                return Err(HarnessError::Busy);
            }
            if effective_effort.is_some() {
                self.session.validate_request_effort(effective_effort)?;
            }
        } else if let Some(val) = effort_override.as_deref() {
            // 无后续指令时，先校验再切换会话级 effort
            self.session.set_effort(val)?;
        }

        if clear_goal_flag {
            self.session.clear_goal()?;
        }
        if let Some(req) = todo_require {
            self.session.set_todo_required(req)?;
        }
        let was_sticky_plan = {
            let st = self.session.strategy();
            st.plan && !st.plan_one_shot
        };
        let mut submit_modes: Vec<String> = Vec::new();
        for (m, enabled, explicit) in mode_ops {
            if m == "normal" {
                submit_modes.clear();
            } else if enabled {
                if !submit_modes.iter().any(|x| x == m) {
                    submit_modes.push(m.to_owned());
                }
            } else {
                submit_modes.retain(|x| x != m);
            }
            if m == "plan" && enabled && !explicit && !was_sticky_plan {
                self.session.plan_one_shot_for_mode(mode)?;
            } else {
                self.session.mode(m, enabled)?;
            }
        }
        if goal_flag && !submit_modes.iter().any(|x| x == "goal") {
            submit_modes.push("goal".to_owned());
        }
        if todo_flag && !submit_modes.iter().any(|x| x == "todo") {
            submit_modes.push("todo".to_owned());
        }

        if !has_payload {
            if todo_flag && todo_require.is_none() {
                return Ok(Reply::Data(json!({ "todo": self.session.todo_state() })));
            }
            let view = self.session.view();
            let payload = json!({
                "modes": view.modes,
                "explore_phase": view.explore_phase,
                "effort": view.effort,
                "effort_source": view.effort_source,
            });
            return Ok(Reply::Data(payload));
        }

        if goal_flag && todo_flag {
            self.session.set_todo_required(true)?;
            let todo_prompt = LiveSession::todo_plan_prompt(prompt);
            self.session.goal_with_options(
                prompt,
                Vec::new(),
                default_goal_steps(),
                Some(&todo_prompt),
                effective_effort,
                images,
                attachments,
                mode,
                delivery_id,
                &submit_modes,
            )?;
        } else if goal_flag {
            self.session.goal_with_options(
                prompt,
                Vec::new(),
                default_goal_steps(),
                None,
                effective_effort,
                images,
                attachments,
                mode,
                delivery_id,
                &submit_modes,
            )?;
        } else if todo_flag {
            self.session.todo_plan_with_options(
                prompt,
                effective_effort,
                images,
                attachments,
                mode,
                delivery_id,
                &submit_modes,
            )?;
        } else {
            self.session.deliver_command_with_media_and_modes(
                prompt,
                images,
                attachments,
                effective_effort,
                mode,
                delivery_id,
                &submit_modes,
            )?;
        }
        Ok(Reply::Accepted {
            run_id: self.session.run_id(),
        })
    }
}
