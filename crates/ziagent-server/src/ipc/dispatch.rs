//! ZIMP 请求分发处理（会话、Bot、群聊、网关、预览、模型管理、用量与定时任务）。
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex, RwLock};

use serde_json::json;
use tokio::sync::{Mutex, mpsc};

use crate::daemon::SessionManager;
use crate::msgpack::MsgBytes;
use crate::protocol::{ClientKind, CommandRequest, EntrypointProfile, Reply};

use super::protocol::{IpcPush, IpcRequest, RpcBody};
use super::{
    SessionSubCounts, body_rpc_reply, fail_rpc_reply, json_rpc_reply, send_json_rpc,
    send_push, spawn_group_view_rpc, spawn_json_rpc, stream_session_deltas, sub_count, sub_dec,
    sub_inc,
};

/// 订阅代次表（代次计数与句柄表同锁）：`generations` 单调计数不随句柄移除而丢失，
/// 使 Unsubscribe/Close/Delete 能作废 ack 等待中的 pending Subscribe（防僵尸流任务在退订后复活）；
/// `handles` 值为 (插入时代次, 流任务句柄)。锁内禁止 await。
#[derive(Default)]
pub(super) struct SubTables {
    pub(super) generations: HashMap<String, u64>,
    pub(super) handles: HashMap<String, (u64, tokio::task::JoinHandle<()>)>,
}

fn bump_sub_generation(table: &mut SubTables, sid: &str) -> u64 {
    let generation = table.generations.entry(sid.to_owned()).or_insert(0);
    *generation += 1;
    *generation
}

pub(super) struct IpcSessionCtx {
    pub manager: Arc<SessionManager>,
    pub gateway: Arc<crate::gateway::GatewayHub>,
    pub out_tx: mpsc::Sender<Vec<u8>>,
    pub session_subs: SessionSubCounts,
    pub subs: Arc<Mutex<SubTables>>,
    pub pending_pair_platforms: Arc<StdMutex<HashSet<crate::gateway::PlatformId>>>,
    pub subscribed_groups: Arc<RwLock<HashSet<String>>>,
    pub pty_hub: crate::preview_host::PtySessionHub,
    pub preview_srv: Arc<Mutex<crate::preview_host::StaticPreviewHost>>,
}

pub(super) async fn dispatch_ipc_request(
    ctx: &mut IpcSessionCtx,
    req: IpcRequest,
) -> Option<IpcPush> {
    let IpcSessionCtx {
        manager,
        gateway,
        out_tx,
        session_subs,
        subs,
        pending_pair_platforms,
        subscribed_groups,
        pty_hub,
        preview_srv,
    } = ctx;
        let push: Option<IpcPush> = match req {
            IpcRequest::Hello { .. } => None,
            IpcRequest::Ping { ts_ms } => Some(IpcPush::Pong { ts_ms }),
            IpcRequest::ListSessions { id, workspace } => {
                let mgr = manager.clone();
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let msg = body_rpc_reply(
                        id,
                        mgr.catalog(workspace.as_deref())
                            .await
                            .map(|catalog| RpcBody::Catalog { catalog }),
                    );
                    let _ = send_push(&tx, &msg).await;
                });
                None
            }
            IpcRequest::OpenSession { id, params } => {
                let mgr = manager.clone();
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let res = match mgr.open_or_attach(params).await {
                        Ok(summary) => {
                            crate::daemon_log::write(
                                "INFO",
                                &format!("open_session ok id={} model={}", summary.session_id, summary.model),
                            );
                            Ok(RpcBody::Opened { summary })
                        }
                        Err(e) => {
                            crate::daemon_log::write("ERROR", &format!("open_session failed: {e}"));
                            Err(e)
                        }
                    };
                    let _ = send_push(&tx, &body_rpc_reply(id, res)).await;
                });
                None
            }
            IpcRequest::ForkSession { id, params } => {
                let mgr = manager.clone();
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let res = mgr.fork_session(params).await.map(|summary| RpcBody::Opened { summary });
                    let _ = send_push(&tx, &body_rpc_reply(id, res)).await;
                });
                None
            }
            IpcRequest::CloseSession { id, session_id } => {
                let mgr = manager.clone();
                let tx = out_tx.clone();
                let subs_ref = subs.clone();
                let sub_counts = session_subs.clone();
                tokio::spawn(async move {
                    // bump 代次作废 pending Subscribe，并移除/abort 本地流任务（计数配平）。
                    let removed = {
                        let mut table = subs_ref.lock().await;
                        bump_sub_generation(&mut table, &session_id);
                        table.handles.remove(&session_id)
                    };
                    let remaining = if let Some((_, h)) = removed {
                        h.abort();
                        sub_dec(&sub_counts, &session_id)
                    } else {
                        sub_count(&sub_counts, &session_id)
                    };
                    let res = if remaining > 0 {
                        Ok(RpcBody::Closed { session_id })
                    } else {
                        mgr.close_session(&session_id)
                            .await
                            .map(|()| RpcBody::Closed { session_id })
                    };
                    let _ = send_push(&tx, &body_rpc_reply(id, res)).await;
                });
                None
            }
            IpcRequest::DeleteSession { id, session_id } => {
                let mgr = manager.clone();
                let tx = out_tx.clone();
                let subs_ref = subs.clone();
                let sub_counts = session_subs.clone();
                tokio::spawn(async move {
                    let removed = {
                        let mut table = subs_ref.lock().await;
                        bump_sub_generation(&mut table, &session_id);
                        table.handles.remove(&session_id)
                    };
                    if let Some((_, h)) = removed {
                        h.abort();
                        sub_dec(&sub_counts, &session_id);
                    }
                    let res = mgr
                        .delete_session(&session_id)
                        .await
                        .map(|()| json!({ "deleted": session_id }));
                    let _ = send_json_rpc(&tx, &id, res).await;
                });
                None
            }
            IpcRequest::DeleteSavedSession {
                id,
                workspace,
                name,
                session_dir,
            } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    mgr.delete_saved_session(
                        workspace.as_deref(),
                        name.as_deref(),
                        session_dir.as_deref(),
                    )
                    .await?;
                    Ok(json!({ "deleted": true }))
                });
                None
            }
            IpcRequest::Subscribe {
                id,
                session_id,
                tail_limit,
            } => {
                let mgr = manager.clone();
                let tx = out_tx.clone();
                let subs_ref = subs.clone();
                let sub_counts = session_subs.clone();
                tokio::spawn(async move {
                    // 先在锁内 bump 代次并移除/abort 旧流任务（旧任务此前已成功 insert 计数，移除即配平 dec）；
                    // ack 等待期间并发的 Unsubscribe/Close/Delete/新 Subscribe 再 bump 即可作废本次订阅。
                    let my_gen = {
                        let mut table = subs_ref.lock().await;
                        let generation = bump_sub_generation(&mut table, &session_id);
                        if let Some((_, old)) = table.handles.remove(&session_id) {
                            old.abort();
                            sub_dec(&sub_counts, &session_id);
                        }
                        generation
                    };
                    match mgr.subscribe(&session_id).await {
                        Ok(rx) => {
                            let ack = body_rpc_reply(
                                id,
                                Ok(RpcBody::Subscribed {
                                    session_id: session_id.clone(),
                                }),
                            );
                            if !send_push(&tx, &ack).await {
                                // 发送失败：未 spawn、未 insert、未 inc；旧任务已在 bump 时配平。
                                return;
                            }
                            let sid = session_id.clone();
                            let task = tokio::spawn(stream_session_deltas(sid, rx, tx, tail_limit));
                            let mut table = subs_ref.lock().await;
                            if table.generations.get(&session_id).copied() == Some(my_gen) {
                                // 代次未变才 insert+inc；插入时 prev 句柄必须 abort 并配平（防御并行插入路径）。
                                if let Some((_, prev)) =
                                    table.handles.insert(session_id.clone(), (my_gen, task))
                                {
                                    prev.abort();
                                    sub_dec(&sub_counts, &session_id);
                                }
                                sub_inc(&sub_counts, &session_id);
                            } else {
                                // 代次已变：本次订阅已被退订/关闭/删除或更新的 Subscribe 作废，
                                // abort 新任务且不计数（从未 inc，无需配平）。
                                task.abort();
                            }
                        }
                        Err(e) => {
                            let _ = send_push(&tx, &body_rpc_reply(id, Err(e))).await;
                        }
                    }
                });
                None
            }
            IpcRequest::Unsubscribe { id, session_id } => {
                let tx = out_tx.clone();
                let subs_ref = subs.clone();
                let sub_counts = session_subs.clone();
                tokio::spawn(async move {
                    let removed = {
                        let mut table = subs_ref.lock().await;
                        bump_sub_generation(&mut table, &session_id);
                        table.handles.remove(&session_id)
                    };
                    if let Some((_, h)) = removed {
                        h.abort();
                        sub_dec(&sub_counts, &session_id);
                    }
                    let _ = send_push(
                        &tx,
                        &body_rpc_reply(id, Ok(RpcBody::Unsubscribed { session_id })),
                    )
                    .await;
                });
                None
            }
            IpcRequest::LoadHistoryBefore {
                id,
                session_id,
                before_index,
                limit,
            } => {
                let mgr = manager.clone();
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let res = match mgr.subscribe(&session_id).await {
                        Ok(rx) => {
                            let view = rx.borrow().clone();
                            let total = view.session.items.len();
                            let end = before_index.min(total);
                            let take_n = limit.unwrap_or(60).clamp(1, 400);
                            let start = end.saturating_sub(take_n);
                            Ok(RpcBody::HistoryPage {
                                session_id,
                                items_offset: start,
                                total_items: total,
                                items: view.session.items[start..end].to_vec(),
                            })
                        }
                        Err(e) => Err(e),
                    };
                    let _ = send_push(&tx, &body_rpc_reply(id, res)).await;
                });
                None
            }
            IpcRequest::Preconnect {
                id,
                session_id,
                model_reference,
            } => {
                let mgr = manager.clone();
                tokio::spawn(async move {
                    mgr.preconnect_model(session_id.as_deref(), model_reference.as_deref())
                        .await;
                });
                Some(json_rpc_reply(id, Ok(json!({ "ok": true }))))
            }
            IpcRequest::Command { id, session_id, request } => {
                let mgr = manager.clone();
                let tx = out_tx.clone();
                let panic_tx = tx.clone();
                let panic_id = id.clone();
                let handle = tokio::spawn(async move {
                    // Looking up display capabilities must not wake a cold session for a rename.
                    let visual = mgr.sessions.read().await.get(&session_id)
                        .is_some_and(|m| m.worker.views.borrow().session.entrypoint.capabilities.visual_components);
                    let desktop_origin = EntrypointProfile::desktop(visual).with_device(
                        if cfg!(target_os = "macos") {
                            crate::protocol::ClientPlatform::Macos
                        } else if cfg!(target_os = "windows") {
                            crate::protocol::ClientPlatform::Windows
                        } else {
                            crate::protocol::ClientPlatform::Linux
                        },
                        crate::protocol::FormFactor::Desktop,
                    );
                    let mut request = request;
                    crate::uploads::materialize_command_attachments(mgr.personal(), &mut request.command);
                    let msg = match mgr
                        .dispatch_from(&session_id, Some(desktop_origin), request)
                        .await
                    {
                        Ok(Ok(reply)) => body_rpc_reply(id, Ok(RpcBody::CommandReply { reply })),
                        Ok(Err(failure)) => {
                            let msg_text = failure.message.clone();
                            crate::daemon_log::write("WARN", &format!("command failure sid={session_id} err={msg_text}"));
                            fail_rpc_reply(id, Some(failure), Some(msg_text))
                        }
                        Err(e) => {
                            crate::daemon_log::write("ERROR", &format!("command error sid={session_id} err={e}"));
                            body_rpc_reply(id, Err(e))
                        }
                    };
                    let _ = send_push(&tx, &msg).await;
                });
                // 任务异常结束时不回话客户端只能等 RPC 超时误判网络故障；补一帧错误回复。
                tokio::spawn(async move { if let Err(e) = handle.await { let _ = send_push(&panic_tx, &body_rpc_reply(panic_id, Err(format!("守护进程命令处理异常结束：{e}")))).await; } });
                None
            }
            IpcRequest::ReadArtifact { id, session_id, reference } => {
                let mgr = manager.clone();
                let tx = out_tx.clone();
                let panic_tx = tx.clone();
                let panic_id = id.clone();
                let mime = reference.media_type.clone();
                let handle = tokio::spawn(async move {
                    let req = CommandRequest { request_id: None, command: crate::protocol::Command::Artifact { reference } };
                    let msg = match mgr.dispatch(&session_id, req).await {
                        Ok(Ok(Reply::Artifact(bytes))) => body_rpc_reply(id, Ok(RpcBody::Artifact { mime, data: MsgBytes(bytes) })),
                        Ok(Ok(_)) => body_rpc_reply(id, Err("产物响应类型错误".into())),
                        Ok(Err(f)) => fail_rpc_reply(id, Some(f), None),
                        Err(e) => body_rpc_reply(id, Err(e)),
                    };
                    let _ = send_push(&tx, &msg).await;
                });
                tokio::spawn(async move { if let Err(e) = handle.await { let _ = send_push(&panic_tx, &body_rpc_reply(panic_id, Err(format!("守护进程取产物异常结束：{e}")))).await; } });
                None
            }
            IpcRequest::ListBots { id, scope } => {
                Some(json_rpc_reply(id, manager.list_bots(scope.as_deref()).map(|bots| json!({ "bots": bots }))))
            }
            IpcRequest::UpsertBot { id, bot } => {
                Some(json_rpc_reply(id, manager.upsert_bot(bot).map(|saved| json!({ "bot": saved }))))
            }
            IpcRequest::DeleteBot { id, scope, name } => Some(json_rpc_reply(
                id,
                manager
                    .delete_bot(&scope, &name)
                    .map(|deleted| json!({ "deleted": deleted, "scope": scope, "name": name })),
            )),
            IpcRequest::DispatchBot {
                id,
                scope,
                name,
                prompt,
                urgent,
            } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    mgr.dispatch_to_bot(&scope, &name, prompt, EntrypointProfile::desktop(false), urgent)
                        .await
                });
                None
            }
            IpcRequest::GetBotSettings { id } => Some(json_rpc_reply(id, manager.get_bot_settings())),
            IpcRequest::UpdateBotSettings { id, settings } => {
                Some(json_rpc_reply(id, manager.update_bot_settings(settings)))
            }
            IpcRequest::OpenBotSession {
                id,
                scope,
                name,
                new_topic,
                topic,
            } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    mgr.open_bot_session_topic(
                        &scope,
                        &name,
                        new_topic,
                        topic.as_deref(),
                        ClientKind::Desktop,
                    )
                    .await
                    .map(|(summary, bot)| json!({ "summary": summary, "bot": bot }))
                });
                None
            }
            IpcRequest::ListBotSessions {
                id,
                scope,
                name,
                include_archived,
            } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    mgr.list_bot_sessions(&scope, &name, include_archived)
                        .await
                        .map(|sessions| json!({ "sessions": sessions }))
                });
                None
            }
            IpcRequest::RenameBotSession {
                id,
                scope,
                name,
                topic,
                title,
            } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    mgr.rename_bot_session(&scope, &name, &topic, &title)
                        .await
                        .map(|sessions| json!({ "sessions": sessions }))
                });
                None
            }
            IpcRequest::ArchiveBotSession {
                id,
                scope,
                name,
                topic,
                archived,
            } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    mgr.archive_bot_session(&scope, &name, &topic, archived)
                        .await
                        .map(|sessions| json!({ "sessions": sessions }))
                });
                None
            }
            IpcRequest::DeleteBotSession {
                id,
                scope,
                name,
                topic,
            } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    mgr.delete_bot_session(&scope, &name, &topic)
                        .await
                        .map(|deleted| json!({ "deleted": deleted, "topic": topic }))
                });
                None
            }
            IpcRequest::ListGroups { id } => {
                Some(json_rpc_reply(id, manager.groups().list_group_summaries().map(|groups| json!({ "groups": groups }))))
            }
            IpcRequest::GetGroup { id, group_id } => {
                Some(json_rpc_reply(id, manager.groups().get_group_view(&group_id).map(|view| json!({ "view": view }))))
            }
            IpcRequest::CreateGroup { id, req } => {
                spawn_group_view_rpc(&manager, &out_tx, id, |mgr| async move { mgr.groups().create_group(req).await });
                None
            }
            IpcRequest::UpdateGroup { id, group_id, patch } => {
                spawn_group_view_rpc(&manager, &out_tx, id, |mgr| async move { mgr.groups().update_group(&group_id, patch).await });
                None
            }
            IpcRequest::DeleteGroup { id, group_id } => {
                let filter = subscribed_groups.clone();
                spawn_json_rpc(&manager, &out_tx, id, |mgr| async move {
                    filter.write().unwrap_or_else(|e| e.into_inner()).remove(&group_id);
                    mgr.groups()
                        .delete_group(&group_id)
                        .await
                        .map(|deleted| json!({ "deleted": deleted, "group_id": group_id }))
                });
                None
            }
            IpcRequest::SubscribeGroup { id, group_id } => {
                subscribed_groups.write().unwrap_or_else(|e| e.into_inner()).insert(group_id.clone());
                Some(json_rpc_reply(id, manager.groups().get_group_view(&group_id).map(|view| json!({ "view": view }))))
            }
            IpcRequest::UnsubscribeGroup { id, group_id } => {
                subscribed_groups.write().unwrap_or_else(|e| e.into_inner()).remove(&group_id);
                Some(json_rpc_reply(id, Ok(json!({ "unsubscribed": group_id }))))
            }
            IpcRequest::SendGroupMessage {
                id,
                group_id,
                text,
                mentions,
                reply_to_id,
            } => {
                spawn_group_view_rpc(&manager, &out_tx, id, |mgr| async move {
                    mgr.groups().send_group_message(&group_id, text, mentions, reply_to_id).await
                });
                None
            }
            IpcRequest::SetGroupPaused { id, group_id, paused } => {
                spawn_group_view_rpc(&manager, &out_tx, id, move |mgr| async move { mgr.groups().set_group_paused(&group_id, paused).await });
                None
            }
            IpcRequest::ContinueGroupRounds { id, group_id, new_limit } => {
                spawn_group_view_rpc(&manager, &out_tx, id, move |mgr| async move { mgr.groups().continue_group_rounds(&group_id, new_limit).await });
                None
            }
            IpcRequest::StopGroupMember { id, group_id, bot_key } => {
                spawn_group_view_rpc(&manager, &out_tx, id, |mgr| async move { mgr.groups().stop_group_member(&group_id, &bot_key).await });
                None
            }
            IpcRequest::ClearGroupHistory { id, group_id } => {
                spawn_group_view_rpc(&manager, &out_tx, id, |mgr| async move { mgr.groups().clear_group_history(&group_id).await });
                None
            }
            IpcRequest::RelayGroupMessage {
                id,
                from_group_id,
                to_group_id,
                text,
            } => {
                spawn_json_rpc(&manager, &out_tx, id, |mgr| async move {
                    mgr.groups().relay_between_groups(&from_group_id, &to_group_id, text, None, 0).await
                });
                None
            }
            IpcRequest::OpenPersonalMuse { id, resume } => {
                let mgr = manager.clone();
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let msg = body_rpc_reply(
                        id,
                        mgr.open_personal_muse(resume)
                            .await
                            .map(|summary| RpcBody::Opened { summary }),
                    );
                    let _ = send_push(&tx, &msg).await;
                });
                None
            }
            IpcRequest::GatewayStatus { id } => {
                let gw = gateway.clone();
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let _ = send_json_rpc(&tx, &id, Ok(gw.snapshot().await)).await;
                });
                None
            }
            IpcRequest::GatewayConnect {
                id,
                platform,
                config,
            } => {
                let gw = gateway.clone();
                let tx = out_tx.clone();
                let pending = pending_pair_platforms.clone();
                tokio::spawn(async move {
                    let res = match crate::gateway::PlatformId::parse(&platform) {
                        Some(pid) => {
                            let requested_qr = config.qr_login;
                            let out = gw.connect_platform(pid, config).await;
                            if let Ok(ref st) = out {
                                let mut set = pending.lock().unwrap_or_else(|e| e.into_inner());
                                if requested_qr || st.state == crate::gateway::ConnectionState::Pairing {
                                    set.insert(pid);
                                } else {
                                    set.remove(&pid);
                                }
                            }
                            out
                        }
                        None => Err(format!("不支持的平台：{platform}")),
                    };
                    let _ = send_json_rpc(&tx, &id, res).await;
                });
                None
            }
            IpcRequest::GatewayDisconnect {
                id,
                platform,
                only_if_pairing,
            } => {
                let gw = gateway.clone();
                let tx = out_tx.clone();
                let pending = pending_pair_platforms.clone();
                tokio::spawn(async move {
                    let res = match crate::gateway::PlatformId::parse(&platform) {
                        Some(pid) => {
                            let cancelled = if only_if_pairing {
                                gw.cancel_pairing_if_pending(pid).await
                            } else {
                                gw.disconnect_platform(pid).await;
                                true
                            };
                            if !only_if_pairing || cancelled {
                                pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&pid);
                            }
                            let state = if only_if_pairing && !cancelled {
                                "unchanged"
                            } else {
                                "dormant"
                            };
                            Ok(json!({ "id": pid.as_str(), "state": state, "cancelled": cancelled }))
                        }
                        None => Err(format!("不支持的平台：{platform}")),
                    };
                    let _ = send_json_rpc(&tx, &id, res).await;
                });
                None
            }
            IpcRequest::MobilePairStart { id, mode } => {
                let gw = gateway.clone();
                let tx = out_tx.clone();
                let pending = pending_pair_platforms.clone();
                tokio::spawn(async move {
                    let res = gw
                        .start_mobile_pairing(mode, crate::pairing::DEFAULT_PAIRING_TTL_SECS)
                        .await;
                    if res.is_ok() {
                        pending
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(crate::gateway::PlatformId::Mobile);
                    }
                    let _ = send_json_rpc(&tx, &id, res).await;
                });
                None
            }
            IpcRequest::MobilePairCancel { id } => {
                let gw = gateway.clone();
                let tx = out_tx.clone();
                let pending = pending_pair_platforms.clone();
                tokio::spawn(async move {
                    gw.cancel_mobile_pairing(false).await;
                    pending
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&crate::gateway::PlatformId::Mobile);
                    let _ = send_json_rpc(&tx, &id, Ok(json!({ "cancelled": true }))).await;
                });
                None
            }
            IpcRequest::MobileDeviceRevoke { id, device_id } => {
                let gw = gateway.clone();
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let revoked = gw.revoke_mobile_device(&device_id).await;
                    let _ = send_json_rpc(
                        &tx,
                        &id,
                        Ok(json!({ "revoked": revoked, "device_id": device_id })),
                    )
                    .await;
                });
                None
            }
            IpcRequest::PtyOpen {
                id,
                cwd,
                cols,
                rows,
                shell,
                key,
                force_new,
            } => {
                let dir = cwd
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| manager.default_workspace());
                let res = pty_hub
                    .open(dir.clone(), cols.unwrap_or(96), rows.unwrap_or(28), shell.as_deref(), out_tx.clone(), key.as_deref(), force_new)
                    .map(|(pty_id, shell_label)| json!({ "pty_id": pty_id, "shell": shell_label }));
                if let Err(e) = &res {
                    crate::daemon_log::write(
                        "WARN",
                        &format!("pty open failed (cwd={}): {e}", dir.display()),
                    );
                }
                Some(json_rpc_reply(id, res))
            }
            IpcRequest::PtyWrite { id, pty_id, data } => {
                Some(json_rpc_reply(id, pty_hub.write(&pty_id, &data.0).map(|()| json!({ "ok": true }))))
            }
            IpcRequest::PtyResize {
                id,
                pty_id,
                cols,
                rows,
            } => Some(json_rpc_reply(id, pty_hub.resize(&pty_id, cols, rows).map(|()| json!({ "ok": true })))),
            IpcRequest::PtyClose { id, pty_id } => {
                pty_hub.close(&pty_id);
                Some(json_rpc_reply(id, Ok(json!({ "closed": pty_id }))))
            }
            IpcRequest::PreviewServeStart { id, root } => {
                let srv = preview_srv.clone();
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let res = srv
                        .lock()
                        .await
                        .start(PathBuf::from(&root))
                        .await
                        .map(|(base_url, canon)| json!({ "base_url": base_url, "root": canon.display().to_string() }));
                    let _ = send_json_rpc(&tx, &id, res).await;
                });
                None
            }
            IpcRequest::PreviewServeStop { id, root } => {
                let srv = preview_srv.clone();
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    match root.as_deref().map(str::trim) {
                        Some(r) if !r.is_empty() => {
                            srv.lock().await.stop_root(std::path::Path::new(r)).await
                        }
                        _ => srv.lock().await.stop().await,
                    }
                    let _ = send_json_rpc(&tx, &id, Ok(json!({ "stopped": true }))).await;
                });
                None
            }
            IpcRequest::ReadDocumentPreview { id, path } => {
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let target = PathBuf::from(&path);
                    let res = tokio::task::spawn_blocking(move || crate::preview_host::read_document_preview(&target))
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r)
                        .map(|(format, text)| json!({ "format": format, "text": text, "path": path }));
                    let _ = send_json_rpc(&tx, &id, res).await;
                });
                None
            }
            IpcRequest::ReadPdfOutline { id, path } => {
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let target = PathBuf::from(&path);
                    let res = tokio::task::spawn_blocking(move || crate::preview_host::read_pdf_outline(&target))
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r)
                        .map(|items| json!({ "items": items, "path": path }));
                    let _ = send_json_rpc(&tx, &id, res).await;
                });
                None
            }
            IpcRequest::ReadTablePreview {
                id,
                path,
                sheet,
                row_offset,
                row_limit,
            } => {
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let target = PathBuf::from(&path);
                    let res = tokio::task::spawn_blocking(move || {
                        crate::preview_host::read_table_preview(&target, sheet, row_offset, row_limit)
                    })
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r)
                    .and_then(|tbl| serde_json::to_value(tbl).map_err(|e| e.to_string()));
                    let _ = send_json_rpc(&tx, &id, res).await;
                });
                None
            }
            IpcRequest::ReadFileChunk {
                id,
                path,
                offset,
                length,
            } => {
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let target = PathBuf::from(&path);
                    let len = length.unwrap_or(65_536);
                    let res = tokio::task::spawn_blocking(move || {
                        crate::preview_host::read_file_chunk(&target, offset, len)
                    })
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r)
                    .map(|(total_bytes, off, b64)| {
                        json!({
                            "total_bytes": total_bytes,
                            "offset": off,
                            "base64": b64,
                            "path": path
                        })
                    });
                    let _ = send_json_rpc(&tx, &id, res).await;
                });
                None
            }
            IpcRequest::StatPath { id, path } => {
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let target = PathBuf::from(&path);
                    let res = tokio::task::spawn_blocking(move || crate::preview_host::stat_path(&target))
                        .await
                        .map_err(|e| e.to_string());
                    let _ = send_json_rpc(&tx, &id, res).await;
                });
                None
            }
            IpcRequest::WriteTextFile {
                id,
                path,
                content,
                expected_modified_ms,
                force,
            } => {
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let target = PathBuf::from(&path);
                    let res = tokio::task::spawn_blocking(move || {
                        crate::preview_host::write_text_file(&target, &content, expected_modified_ms, force)
                    })
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r);
                    let _ = send_json_rpc(&tx, &id, res).await;
                });
                None
            }
            IpcRequest::ProbeWorkspace { id, path } => {
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let target = PathBuf::from(&path);
                    let res = tokio::task::spawn_blocking(move || crate::preview_host::probe_workspace(&target))
                        .await
                        .map_err(|e| e.to_string());
                    let _ = send_json_rpc(&tx, &id, res).await;
                });
                None
            }
            IpcRequest::CreateOrOpenProject {
                id,
                path,
                create_new,
                init_git,
                create_agents_md,
            } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    let (workspace, name) = mgr
                        .create_or_open_project(
                            Some(PathBuf::from(&path)),
                            None,
                            None,
                            create_new,
                            init_git,
                            create_agents_md,
                        )
                        .await?;
                    // 项目创建/打开只定位本项目，绝不改写默认工作区（默认目录仅设置页显式设定修改）。
                    Ok(json!({ "workspace": workspace, "name": name, "custom": false }))
                });
                None
            }
            IpcRequest::ListDirectory { id, path } => {
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let target = path.map(PathBuf::from);
                    let res = tokio::task::spawn_blocking(move || {
                        crate::preview_host::list_directory(target.as_deref())
                    })
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r);
                    let _ = send_json_rpc(&tx, &id, res).await;
                });
                None
            }
            IpcRequest::SetDefaultWorkspace { id, workspace } => Some(json_rpc_reply(
                id,
                manager
                    .set_default_workspace(workspace.as_deref())
                    .map(|(ws, custom)| json!({ "workspace": ws, "custom": custom })),
            )),
            IpcRequest::SetDefaultModel { id, model } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    let snapshot = mgr.apply_default_model(&model).await?;
                    Ok(json!({ "model": snapshot.default_model, "snapshot": snapshot }))
                });
                None
            }
            IpcRequest::GetModelAdminState { id } => {
                let snapshot = manager.model_admin_snapshot();
                Some(json_rpc_reply(id, serde_json::to_value(snapshot).map_err(|e| e.to_string())))
            }
            IpcRequest::SaveModelProvider { id, req } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    let (provider_id, snapshot) = mgr.save_model_provider(req).await?;
                    Ok(json!({ "provider_id": provider_id, "snapshot": snapshot }))
                });
                None
            }
            IpcRequest::DeleteModelProvider { id, provider_id } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    let snapshot = mgr.delete_model_provider(&provider_id).await?;
                    Ok(json!({ "deleted": true, "provider_id": provider_id, "snapshot": snapshot }))
                });
                None
            }
            IpcRequest::FetchProviderModels { id, req } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    let res = mgr.fetch_provider_models(req).await?;
                    serde_json::to_value(res).map_err(|e| e.to_string())
                });
                None
            }
            IpcRequest::DetectProviderProtocol { id, req } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    let res = mgr.detect_provider_protocol(req).await?;
                    serde_json::to_value(res).map_err(|e| e.to_string())
                });
                None
            }
            IpcRequest::UpsertProviderModel { id, req } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    let snapshot = mgr.upsert_provider_model(req).await?;
                    Ok(json!({ "snapshot": snapshot }))
                });
                None
            }
            IpcRequest::DeleteProviderModel { id, provider_id, model_id } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    let snapshot = mgr.delete_provider_model(&provider_id, &model_id).await?;
                    Ok(json!({ "deleted": true, "snapshot": snapshot }))
                });
                None
            }
            IpcRequest::AddFetchedModels { id, provider_id, request_ids } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    let (added, snapshot) = mgr.add_fetched_models(&provider_id, &request_ids).await?;
                    Ok(json!({ "added": added, "snapshot": snapshot }))
                });
                None
            }
            IpcRequest::UpdateModelPolicy { id, req } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    let snapshot = mgr.update_model_policy(req).await?;
                    Ok(json!({ "snapshot": snapshot }))
                });
                None
            }
            IpcRequest::SyncModelsDev { id } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    let (meta, snapshot) = mgr.sync_models_dev_catalog().await?;
                    Ok(json!({ "meta": meta, "snapshot": snapshot }))
                });
                None
            }
            IpcRequest::GetUsageStats { id, query } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    mgr.usage_report(query).await
                });
                None
            }
            IpcRequest::ListModelPricing { id } => Some(json_rpc_reply(
                id,
                manager.list_model_pricing().map(|rules| json!({ "rules": rules })),
            )),
            IpcRequest::UpsertModelPricing { id, rule } => Some(json_rpc_reply(
                id,
                manager.upsert_model_pricing(rule).map(|rules| json!({ "rules": rules })),
            )),
            IpcRequest::DeleteModelPricing { id, pattern, provider } => Some(json_rpc_reply(
                id,
                manager
                    .delete_model_pricing(&pattern, provider.as_deref())
                    .map(|rules| json!({ "rules": rules })),
            )),
            IpcRequest::ListSchedules { id } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    Ok(json!({ "jobs": mgr.schedules().list_jobs().await }))
                });
                None
            }
            IpcRequest::GetScheduleTimeline {
                id,
                range_start_ms,
                range_end_ms,
                project,
                status,
            } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    Ok(mgr
                        .schedules()
                        .timeline(
                            range_start_ms,
                            range_end_ms,
                            project.as_deref(),
                            status.as_deref(),
                        )
                        .await)
                });
                None
            }
            IpcRequest::UpsertSchedule { id, req } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    mgr.schedules().create_or_update(req).await.map(|job| json!({ "job": job }))
                });
                None
            }
            IpcRequest::DeleteSchedule { id, job_id } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    mgr.schedules()
                        .delete_job(&job_id)
                        .await
                        .map(|deleted| json!({ "deleted": deleted, "job_id": job_id }))
                });
                None
            }
            IpcRequest::ToggleSchedule { id, job_id, enabled } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    mgr.schedules()
                        .toggle_job(&job_id, enabled)
                        .await
                        .map(|job| json!({ "job": job }))
                });
                None
            }
            IpcRequest::RunScheduleNow { id, job_id } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    mgr.schedules()
                        .run_now(&job_id)
                        .await
                        .map(|run| json!({ "run": run }))
                });
                None
            }
            IpcRequest::GetScheduleRuns { id, job_id, limit } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    Ok(json!({ "runs": mgr.schedules().get_runs(&job_id, limit.unwrap_or(50)).await }))
                });
                None
            }
            IpcRequest::PeerMeshList { id } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    let mesh = mgr.peer_mesh();
                    Ok(json!({
                        "local": mesh.local_node_info(),
                        "peers": mesh.list_peers().await,
                    }))
                });
                None
            }
            IpcRequest::PeerMeshPair { id, qr_payload } => {
                let gw = gateway.clone();
                let mgr = manager.clone();
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let res = mgr.peer_mesh().pair_with_qr(&qr_payload).await;
                    if res.is_ok() {
                        let _ = gw.ensure_mobile_iroh_if_paired().await;
                    }
                    let _ = send_json_rpc(&tx, &id, res.map(|peer| json!({ "peer": peer }))).await;
                });
                None
            }
            IpcRequest::PeerMeshRemove { id, peer } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    let removed = mgr.peer_mesh().remove_peer(&peer).await;
                    Ok(json!({ "removed": removed, "peer": peer }))
                });
                None
            }
            IpcRequest::PeerMeshSyncPersonal { id, peer } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    mgr.peer_mesh().sync_personal_with_peer(&peer).await
                });
                None
            }
            IpcRequest::PeerMeshRemoteSessions { id, peer } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    let (_st, val) = mgr
                        .peer_mesh()
                        .rpc_peer(&peer, "GET", "/v1/sessions", None)
                        .await?;
                    Ok(val)
                });
                None
            }
            IpcRequest::PeerMeshRemoteCommand {
                id,
                peer,
                session_id,
                workspace,
                message,
            } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    let body = json!({
                        "session_id": session_id,
                        "workspace": workspace,
                        "message": message,
                        "mode": "steer",
                        "sender_host": crate::pairing::local_host_name(),
                    });
                    let (_st, val) = mgr
                        .peer_mesh()
                        .rpc_peer(&peer, "POST", "/v1/peers/incoming-message", Some(&body))
                        .await?;
                    Ok(val)
                });
                None
            }
            IpcRequest::ListArchivedSessions { id } => Some(json_rpc_reply(
                id,
                Ok(json!({ "archived": manager.list_archived_sessions() })),
            )),
            IpcRequest::ArchiveSession {
                id,
                session_id,
                workspace,
                name,
                session_dir,
                title,
            } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    let record = mgr
                        .archive_session(
                            session_id.as_deref(),
                            workspace.as_deref(),
                            name.as_deref(),
                            session_dir.as_deref(),
                            title.as_deref(),
                        )
                        .await?;
                    Ok(json!({ "record": record }))
                });
                None
            }
            IpcRequest::RestoreArchivedSession {
                id,
                unique_key,
                session_dir,
                session_id,
            } => {
                manager.restore_archived_session(
                    unique_key.as_deref(),
                    session_dir.as_deref(),
                    session_id.as_deref(),
                );
                Some(json_rpc_reply(id, Ok(json!({ "restored": true }))))
            }
            IpcRequest::DeleteArchivedSession {
                id,
                unique_key,
                workspace,
                name,
                session_dir,
                session_id,
            } => {
                spawn_json_rpc(&manager, &out_tx, id, move |mgr| async move {
                    mgr.delete_archived_session(
                        unique_key.as_deref(),
                        workspace.as_deref(),
                        name.as_deref(),
                        session_dir.as_deref(),
                        session_id.as_deref(),
                    )
                    .await?;
                    Ok(json!({ "deleted": true }))
                });
                None
            }
            IpcRequest::ShutdownDaemon { id } => {
                let mgr = manager.clone();
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let _ = send_json_rpc(&tx, &id, Ok(json!({ "shutting_down": true }))).await;
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    mgr.request_shutdown();
                });
                None
            }
        };
    push
}
