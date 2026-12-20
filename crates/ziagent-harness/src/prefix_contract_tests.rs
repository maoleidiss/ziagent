//! KV 前缀冻结、Tier-0 常驻工具顺序与 Model/Effort/PTC 核心契约测试。
use serde_json::json;
use ziagent_core::test_utils::{MockCompletionModel, MockStreamEvent};

use crate::HarnessConfig;
use crate::entrypoint::{EntrypointKind, EntrypointProfile};
use crate::live::LiveSession;
use crate::test_utils::{finish_live, open_live, text_turn, tool_turn};

#[test]
fn ptc_settles_mixed_reads_without_dropping_later_jobs() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("ok.txt"), "ok").unwrap();
    let code = r#"const r = await mapSettled(Array.from({length:16}, (_,i)=>i), i => {
        if (i === 1) throw Error('sync failure');
        return tools.readRaw(i === 2 ? 'absent.txt' : 'ok.txt');
    }, 3);
    return [r.length, r.filter(x=>x.status==='fulfilled').length, r[1].reason,
        r[2].status, r[2].reason.includes('absent.txt'), r[15].value].join('|');"#;
    let model = MockCompletionModel::from_stream_turns([
        tool_turn("mixed", "ptc", json!({"code":code})), text_turn("done")]);
    let mut s = open_live(dir.path(), model.clone());
    s.submit("mixed reads").unwrap();
    finish_live(&mut s);
    let hist = serde_json::to_string(&model.requests().last().unwrap().chat_history).unwrap();
    assert!(hist.contains("16|14|sync failure|rejected|true|ok"), "{hist}");
    assert!(!hist.contains("Single-call ptc wrap"), "mapSettled fan-out is not a single call");
    s.shutdown().unwrap();
}

#[test]
fn batching_hint_targets_repeated_tiny_batches_not_healthy_parallel_reads() {
    let dir = tempfile::tempdir().unwrap();
    let mut turns = Vec::new();
    for (batch, size) in [2, 2, 2, 2, 8, 8, 8, 8].into_iter().enumerate() {
        let mut calls = Vec::new();
        for i in 0..size {
            let path = format!("{batch}-{i}.txt");
            std::fs::write(dir.path().join(&path), "ok").unwrap();
            calls.push(MockStreamEvent::tool_call(&format!("r{batch}-{i}"), "read", json!({"path":path})));
        }
        calls.push(MockStreamEvent::final_response_with_default_usage());
        turns.push(calls);
    }
    turns.push(text_turn("done"));
    let model = MockCompletionModel::from_stream_turns(turns);
    let mut s = open_live(dir.path(), model.clone());
    s.submit("read files").unwrap();
    finish_live(&mut s);
    // Later requests retain the earlier hint in their history. Count actual occurrences, not requests.
    let counts: Vec<_> = model.requests().iter()
        .map(|req| serde_json::to_string(&req.chat_history).unwrap().matches("Batching hint:").count())
        .collect();
    assert_eq!(counts, [0, 0, 0, 0, 1, 1, 1, 1, 1]);
    s.shutdown().unwrap();
}

#[test]
fn context_prefix_frozen_permanent_tools_and_desktop_ui_gate() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(dir.path().join("AGENTS.md"), "initial marker\n").unwrap();
    std::fs::write(dir.path().join("note.txt"), "ptc marker\n").unwrap();
    let load_ui = |id: &str| MockStreamEvent::tool_call(id, "tool_search", json!({"action": "load", "name": "skill:desktop_ui"}));
    let model = MockCompletionModel::from_stream_turns([
        text_turn("desktop"),
        text_turn("feishu"),
        vec![load_ui("c1"), MockStreamEvent::final_response_with_default_usage()],
        text_turn("blocked off"),
        tool_turn("ptc-1", "ptc", json!({"code": "const txt = await tools.readRaw({path:'note.txt'}); return {ok: String(txt).includes('ptc marker')};"})),
        text_turn("ptc ok"),
    ]);
    let mut s = open_live(dir.path(), model.clone());
    // 测试装配无桌面边栏与交互宿主时常驻为 9；桌面端 offered=10（+desktop_preview 边栏能力；ask_user_question 已降级为延迟工具，差异来自宿主能力注入而非合同漂移）。
    assert_eq!(s.harness.rt().tools.offered(&s.harness.rt().store, s.agent).0.len(), 9);
    s.set_entrypoint(EntrypointProfile::desktop(false));

    s.submit("first").unwrap();
    finish_live(&mut s);
    std::fs::write(dir.path().join("AGENTS.md"), "changed marker").unwrap();
    s.set_active_entrypoint(EntrypointProfile::remote(EntrypointKind::GatewayFeishu));
    s.submit("feishu").unwrap();
    finish_live(&mut s);
    s.set_active_entrypoint(EntrypointProfile::desktop(false));
    s.submit("try ui gate").unwrap();
    finish_live(&mut s);
    s.submit("run ptc").unwrap();
    finish_live(&mut s);

    let reqs = model.requests();
    let first9: Vec<&str> = reqs[0].tools.iter().take(9).map(|t| t.name.as_str()).collect();
    assert_eq!(first9, ["read", "search", "write", "edit", "bash", "tool_search", "agent", "todo", "ptc"]);
    assert!(reqs.iter().all(|r| r.tools == reqs[0].tools && r.system_instructions() == reqs[0].system_instructions()));
    let hist_last = serde_json::to_string(&reqs.last().unwrap().chat_history).unwrap();
    assert!(hist_last.contains("not enabled on this entrypoint"), "missing gate in: {hist_last}");
    assert!(hist_last.contains("\"ok\":true"), "missing ptc ok in: {hist_last}");
    assert!(!hist_last.contains("changed marker"));
    s.shutdown().unwrap();
}

/// 一条 ptc 脚本只跑 1–12 个子调用时，运行时遥测记下真实子调用数，
/// 质量层据此在下一轮点名「这批读取/搜索本该同轮原生并发」，而不是继续放任小批量包装。
#[test]
fn small_batch_ptc_reports_subcalls_and_nudges_native_batching() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        std::fs::write(dir.path().join(name), format!("{name} line1\n{name} line2\n")).unwrap();
    }
    let code = "const files=['a.txt','b.txt','c.txt','d.txt']; const parts=[]; for (const f of files) { parts.push(String(await tools.read({path:f}))); } return {n: parts.length};";
    let model = MockCompletionModel::from_stream_turns([
        tool_turn("ptc-small", "ptc", json!({"code": code})),
        text_turn("done"),
    ]);
    let mut s = open_live(dir.path(), model.clone());
    s.submit("read four files").unwrap();
    finish_live(&mut s);

    let reqs = model.requests();
    let last = reqs.last().expect("at least one request");
    let hist = serde_json::to_string(&last.chat_history).unwrap();
    assert!(
        hist.contains("Small-batch ptc detected this turn: the script ran only 4 sub-calls"),
        "expected small-batch ptc nudge with real runtime subcall count, got: {hist}"
    );
    s.shutdown().unwrap();
}

#[test]
fn model_and_effort_changes_validate_before_commit_and_survive_reopen() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _entered = runtime.enter();
    let dir = tempfile::tempdir().unwrap();
    let mut config: ziagent_provider::ModelConfig = serde_json::from_value(json!({
        "model": "first",
        "global_effort": "high",
        "providers": {"local": {"base_url": "http://127.0.0.1:1", "protocol": "openai_chat"}},
        "models": {
            "first": {"provider": "local", "model": "exact-one", "context_window": 32000, "reasoning": {"mode": "openai", "levels": ["low", "high"], "can_disable": true}},
            "second": {"provider": "local", "model": "exact-two", "context_window": 64000, "reasoning": {"mode": "openai", "levels": ["low"]}}
        }
    })).unwrap();
    config.set_provider_api_key("local", Some("fixture-only".into()));
    let open = || {
        let (conn, model) = ziagent_provider::connector(config.clone(), runtime.handle().clone()).unwrap();
        let mut s = LiveSession::open(HarnessConfig { workspace: dir.path().into(), session_dir: dir.path().join("session") }, conn, &model).unwrap();
        s.configure_models(config.clone()).unwrap();
        s
    };
    let mut s = open();
    assert_eq!(s.view().effort.as_deref(), Some("high"));
    s.set_effort("ultra").unwrap();
    s.set_model("second").unwrap();
    assert_eq!((s.view().model.as_str(), s.view().context_limit, s.view().effort.as_deref()), ("exact-two", Some(64000), Some("ultra")));
    assert!(s.set_effort("not-a-valid-effort").is_err());
    s.set_effort("unset").unwrap();
    assert!(s.view().effort.is_none());
    s.shutdown().unwrap();
    drop(s);

    let mut reopened = open();
    assert_eq!((reopened.view().model.as_str(), reopened.view().effort.as_deref()), ("exact-two", None));
    reopened.shutdown().unwrap();
}

#[test]
fn same_session_dir_opens_twice_concurrently_without_exclusive_lease() {
    // 同一会话目录同时开两个活会话（模拟多窗口/跨进程同时打开）：后开者必须成功，
    // 不再有任何独占租约拒绝（此前第二开必得 SessionInUse）。
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _entered = runtime.enter();
    let dir = tempfile::tempdir().unwrap();
    let mut config: ziagent_provider::ModelConfig = serde_json::from_value(json!({
        "model": "only",
        "providers": {"local": {"base_url": "http://127.0.0.1:1", "protocol": "openai_chat"}},
        "models": {
            "only": {"provider": "local", "model": "exact-one", "context_window": 32000, "reasoning": {"mode": "openai", "levels": ["low"]}}
        }
    })).unwrap();
    config.set_provider_api_key("local", Some("fixture-only".into()));
    let open = || {
        let (conn, model) = ziagent_provider::connector(config.clone(), runtime.handle().clone()).unwrap();
        LiveSession::open(HarnessConfig { workspace: dir.path().into(), session_dir: dir.path().join("session") }, conn, &model)
            .expect("concurrent open of the same session dir must succeed")
    };
    let mut first = open();
    let mut second = open();
    assert_eq!(first.view().model, second.view().model);
    second.shutdown().unwrap();
    first.shutdown().unwrap();
}

#[test]
fn reopened_session_restores_bot_memories_without_cleared_overlay() {
    let dir = tempfile::tempdir().unwrap();
    let bot_dir = crate::agents::bot_folder_for_workspace(dir.path(), "project", "qa_mem_bot").unwrap();
    std::fs::create_dir_all(&bot_dir).unwrap();
    let req = crate::agents::BotUpsertRequest {
        scope: "project".into(),
        name: "qa_mem_bot".into(),
        display_name: Some("QA Bot".into()),
        role_prompt: Some("Verify memory persistence.".into()),
        ..Default::default()
    };
    let bot = crate::agents::upsert_bot_on_disk(dir.path(), req).unwrap();
    crate::agents::append_bot_memory(
        &bot_dir,
        crate::agents::BotMemoryEntry {
            summary: "Remember: always use biome check.".into(),
            updated_at: 1,
            session_id: "s1".into(),
            ..Default::default()
        },
    )
    .unwrap();

    let model1 = MockCompletionModel::from_stream_turns([text_turn("first")]);
    let mut s1 = open_live(dir.path(), model1);
    s1.configure_bot(&bot, &bot_dir).unwrap();
    s1.submit("hello").unwrap();
    finish_live(&mut s1);
    s1.shutdown().unwrap();
    drop(s1);

    // 重开会话（不显式再调 configure_bot）：必须自动恢复 ziagent.bot_memories 且绝不注入 Cleared.
    let model2 = MockCompletionModel::from_stream_turns([text_turn("second")]);
    let mut s2 = open_live(dir.path(), model2.clone());
    s2.submit("continue").unwrap();
    finish_live(&mut s2);
    let reqs = model2.requests();
    let hist = serde_json::to_string(&reqs.last().unwrap().chat_history).unwrap();
    assert!(
        !hist.contains("<system-reminder name=\"ziagent.bot_memories\">Cleared.</system-reminder>"),
        "reopened session must not emit Cleared. for bot_memories: {hist}"
    );
    assert!(
        s2.harness
            .rt()
            .prompt_sections
            .iter()
            .any(|sec| sec.tag == "ziagent.bot_memories" && sec.text.contains("biome check")),
        "reopened session must restore ziagent.bot_memories section from disk"
    );
    s2.shutdown().unwrap();
}

#[test]
fn contract_return_shapes_and_ptc_25_runtime_introspection() {
    // 1. 契约单真源防漂移断言（F5）
    let verify_shape = crate::capabilities::builtin_return_shape("verify").unwrap();
    assert!(verify_shape.contains("evidence_ref") && verify_shape.contains("checks"));
    let arxiv_shape = crate::capabilities::builtin_return_shape("arxiv_search").unwrap();
    assert!(arxiv_shape.contains("papers") && arxiv_shape.contains("total_results"));
    let fetch_shape = crate::capabilities::builtin_return_shape("web_fetch").unwrap();
    assert!(fetch_shape.contains("has_more") && fetch_shape.contains("blocked_reason"));
    let evolve_shape = crate::capabilities::builtin_return_shape("evolve").unwrap();
    assert!(evolve_shape.contains("runtime_context") && evolve_shape.contains("drafts"));

    // 2. PTC 2.5：Object.keys(skills) 自省、tools.readArtifactText、报错源码片段 + evolve(status).runtime_context（F6/F11）
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    let probe_file = dir.path().join("probe.txt");
    std::fs::write(&probe_file, "hello probe\n").unwrap();
    let model = MockCompletionModel::from_stream_turns([
        tool_turn(
            "c-ev",
            "tool_search",
            json!({"action": "call", "name": "evolve", "arguments": {"action": "status"}}),
        ),
        tool_turn(
            "c-ptc-ok",
            "ptc",
            json!({"code": "const keys = Object.keys(skills); return { is_array: Array.isArray(keys), has_read_text: typeof tools.readArtifactText === 'function' };"}),
        ),
        tool_turn(
            "c-ptc-err",
            "ptc",
            json!({"code": "const a = 1;\nconst b = null;\nreturn b.explode();\n"}),
        ),
        text_turn("done"),
    ]);
    let mut s = open_live(dir.path(), model.clone());
    s.submit("inspect runtime and ptc").unwrap();
    finish_live(&mut s);
    let reqs = model.requests();
    let hist = serde_json::to_string(&reqs.last().unwrap().chat_history).unwrap();
    assert!(
        hist.contains("runtime_context") && hist.contains("\"mode\""),
        "evolve(status) must expose runtime_context: {hist}"
    );
    assert!(
        !hist.contains("\"context_usage_pct\":") && !hist.contains("\"context_limit\":"),
        "model-visible status must not surface live context length: {hist}"
    );
    assert!(
        hist.contains("\"is_array\":true") && hist.contains("\"has_read_text\":true"),
        "PTC must support Object.keys(skills) and tools.readArtifactText: {hist}"
    );
    assert!(
        hist.contains("Source excerpt:") && hist.contains("b.explode()"),
        "PTC runtime error must include source excerpt: {hist}"
    );
    s.shutdown().unwrap();
}

#[test]
fn desktop_preview_validates_path_omits_inline_echo_and_tracks_ack_state() {
    let dir = tempfile::tempdir().unwrap();
    let html_body = format!("<html><body>{}</body></html>", "SECRET_INLINE_PAYLOAD_".repeat(30));
    let model = MockCompletionModel::from_stream_turns([
        tool_turn(
            "p-missing",
            "desktop_preview",
            json!({"kind": "code", "path": "nonexistent_file.rs"}),
        ),
        tool_turn(
            "p-inline",
            "desktop_preview",
            json!({"kind": "html", "title": "Demo", "content": html_body}),
        ),
        tool_turn(
            "p-state",
            "desktop_preview",
            json!({"action": "state"}),
        ),
        text_turn("preview ok"),
    ]);
    let mut s = open_live(dir.path(), model.clone());
    s.set_entrypoint(EntrypointProfile::desktop(false));
    s.submit("test preview").unwrap();
    finish_live(&mut s);

    // 验证 record_ack / record_interaction 双向状态
    crate::desktop_preview::record_ack(
        s.harness.rt_mut(),
        s.agent,
        1,
        Some("tab-1".into()),
        true,
        None,
        vec![crate::desktop_preview::PreviewTabSummary {
            id: "tab-1".into(),
            kind: "browser".into(),
            title: "Demo".into(),
            pane: Some("preview".into()),
            path: None,
            url: None,
            dirty: false,
            active: true,
            bounds: None,
        }],
    );
    let host = s.harness.rt().store.resource::<crate::desktop_preview::PreviewHost>();
    assert_eq!(host.open_tabs.len(), 1);
    assert_eq!(host.recent_acks.len(), 1);

    let reqs = model.requests();
    let hist = serde_json::to_string(&reqs.last().unwrap().chat_history).unwrap();
    assert!(
        hist.contains("not readable"),
        "missing file path must fail fast: {hist}"
    );
    assert!(
        hist.contains("\"content_bytes\"") && hist.contains("\"accepted\":true"),
        "inline preview must return compact ack with content_bytes: {hist}"
    );
    assert!(
        !hist.contains("\"preview\":{"),
        "inline preview must not echo full directive payload: {hist}"
    );
    assert!(
        hist.contains("\"latest_seq\":1") && hist.contains("\"open_tabs\""),
        "state action must return live preview state: {hist}"
    );
    s.shutdown().unwrap();
}

#[test]
fn rsi_single_track_drafts_cross_lang_memory_and_bot_revoke() {
    // 1. 跨语双语同义词 BM25 召回（纯英文规则被纯中文查询命中）
    let docs = vec![
        "In pi-main workspace, TypeScript code formatting and linting uses biome.json instead of ESLint.".to_owned(),
        "Weather forecast for tomorrow is sunny.".to_owned(),
    ];
    let q_tokens = ziagent_memory::tokenize_bilingual("格式化 静态检查");
    let scores = ziagent_memory::bm25_rank(&docs, &q_tokens);
    assert!(
        scores[0] > 0.0 && scores[0] > scores[1],
        "Chinese query must match English formatting/linting rule via bilingual synonyms: {scores:?}"
    );

    // 2. 端到端验证：Bot 记忆键版本升级与撤销 + evolve 草案治理(list/inspect/bench/promote/reject) + update_self 当轮确认
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    crate::evolution::propose_typed_draft(
        dir.path(),
        "qa-draft-1",
        crate::evolution::EvolutionArtifactKind::HarnessAdapter,
        "QA draft for automated test",
        "qa:pattern:1",
        "# QA Draft\n\nAlways verify cleanly.\n",
    )
    .unwrap();
    crate::evolution::propose_typed_draft(
        dir.path(),
        "qa-draft-2",
        crate::evolution::EvolutionArtifactKind::HarnessAdapter,
        "QA draft to reject",
        "qa:pattern:2",
        "# QA Draft 2\n\nWill be rejected.\n",
    )
    .unwrap();

    let model = MockCompletionModel::from_stream_turns([
        tool_turn(
            "m-save-1",
            "tool_search",
            json!({
                "action": "call",
                "name": "memory",
                "arguments": {
                    "action": "save",
                    "scope": "bot",
                    "key": "lint_rule",
                    "source": "audit",
                    "value": "Use biome check for TypeScript linting and formatting.",
                    "tags": ["biome", "ts"]
                }
            }),
        ),
        tool_turn(
            "m-save-2",
            "tool_search",
            json!({
                "action": "call",
                "name": "memory",
                "arguments": {
                    "action": "update",
                    "scope": "bot",
                    "key": "lint_rule",
                    "value": "Use npx biome check for TypeScript linting and formatting."
                }
            }),
        ),
        tool_turn(
            "m-recall-zh",
            "tool_search",
            json!({
                "action": "call",
                "name": "memory",
                "arguments": {"action": "recall", "scope": "bot", "query": "格式化 静态检查"}
            }),
        ),
        tool_turn(
            "m-revoke",
            "tool_search",
            json!({
                "action": "call",
                "name": "memory",
                "arguments": {"action": "revoke", "scope": "bot", "key": "lint_rule"}
            }),
        ),
        tool_turn(
            "e-list",
            "tool_search",
            json!({"action": "call", "name": "evolve", "arguments": {"action": "list_drafts"}}),
        ),
        tool_turn(
            "e-bench",
            "tool_search",
            json!({"action": "call", "name": "evolve", "arguments": {"action": "bench", "id": "qa-draft-1"}}),
        ),
        tool_turn(
            "e-promote",
            "tool_search",
            json!({"action": "call", "name": "evolve", "arguments": {"action": "promote_draft", "id": "qa-draft-1"}}),
        ),
        tool_turn(
            "e-reject",
            "tool_search",
            json!({"action": "call", "name": "evolve", "arguments": {"action": "reject_draft", "id": "qa-draft-2", "reason": "obsolete"}}),
        ),
        tool_turn(
            "e-self",
            "tool_search",
            json!({"action": "call", "name": "evolve", "arguments": {"action": "update_self", "role_prompt": "Concise verified engineer."}}),
        ),
        text_turn("rsi ok"),
    ]);
    let mut s = open_live(dir.path(), model.clone());
    // 绑定临时 project Bot，确保测试完全隔离于 tempdir，绝不触碰用户全局 ~/.ziagent/bots/default
    let bot_dir = crate::agents::bot_folder_for_workspace(dir.path(), "project", "qa_rsi_bot").unwrap();
    std::fs::create_dir_all(&bot_dir).unwrap();
    let bot = crate::agents::upsert_bot_on_disk(
        dir.path(),
        crate::agents::BotUpsertRequest {
            scope: "project".into(),
            name: "qa_rsi_bot".into(),
            display_name: Some("QA RSI Bot".into()),
            ..Default::default()
        },
    )
    .unwrap();
    s.configure_bot(&bot, &bot_dir).unwrap();
    s.submit("exercise rsi loop").unwrap();
    finish_live(&mut s);

    let reqs = model.requests();
    let hist = serde_json::to_string(&reqs.last().unwrap().chat_history).unwrap();
    assert!(
        hist.contains("\"key\":\"lint_rule\"") && hist.contains("\"version\":2"),
        "bot memory upsert must preserve key and increment version: {hist}"
    );
    assert!(
        hist.contains("npx biome check"),
        "pure Chinese recall must hit English bot memory: {hist}"
    );
    assert!(
        hist.contains("\"revoked\":true"),
        "bot memory revoke must succeed: {hist}"
    );
    assert!(
        hist.contains("qa-draft-1") && hist.contains("\"promoted\":true") && hist.contains("\"tombstoned\":true"),
        "evolve draft governance actions must succeed: {hist}"
    );
    assert!(
        s.harness
            .rt()
            .prompt_sections
            .iter()
            .any(|sec| sec.tag == "ziagent.self_update_ack" && sec.text.contains("role_prompt")),
        "update_self must emit immediate dynamic self_update_ack"
    );
    s.shutdown().unwrap();
}

#[test]
fn builtin_deferred_tools_are_all_catalogued() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    let model = MockCompletionModel::from_stream_turns([vec![
        MockStreamEvent::final_response_with_default_usage(),
    ]]);
    let mut s = open_live(dir.path(), model);
    let rt = s.harness.rt();
    let catalogued = rt
        .store
        .resource::<crate::capabilities::Capabilities>()
        .catalog_tool_names();
    assert!(!catalogued.is_empty(), "capability catalog must not be empty");
    let missing: Vec<String> = rt
        .tools
        .all_enabled()
        .filter(|tool| tool.deferred.is_some())
        .filter(|tool| tool.metadata.source.starts_with("ziagent."))
        .map(|tool| tool.def.name.as_str().to_owned())
        .filter(|name| !catalogued.contains(name))
        .collect();
    assert!(
        missing.is_empty(),
        "built-in deferred tools missing from capability catalog: {missing:?}"
    );
    for sentinel in ["research_update", "desktop_screenshot", "desktop_preview", "ask_user_question", "artifact", "memory", "evolve"] {
        assert!(catalogued.contains(sentinel), "catalog must contain {sentinel}");
    }
    s.shutdown().unwrap();
}
