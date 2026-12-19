use super::*;
use axum::body::Body;
use serde_json::Value;
use tower_service::Service as _;

struct TestApi {
    router: Router,
    token: String,
    host: String,
}

impl TestApi {
    fn new(mgr: Arc<SessionManager>, default_sid: String, pairing: Arc<crate::pairing::PairingGate>) -> Self {
        let (router, token) = build_router_with_token(mgr, default_sid, pairing, None);
        Self { router, token, host: "ziagent-iroh.local".into() }
    }

    async fn send(&self, method: &str, uri: &str, bearer: Option<&str>, extra_headers: &[(&str, &str)], body: Option<Vec<u8>>, content_type: Option<&str>) -> (StatusCode, Value) {
        let mut builder = axum::http::Request::builder().method(method).uri(uri).header(header::HOST, &self.host);
        if let Some(tok) = bearer { builder = builder.header(header::AUTHORIZATION, format!("Bearer {tok}")); }
        if let Some(ct) = content_type { builder = builder.header(header::CONTENT_TYPE, ct); }
        for (k, v) in extra_headers { builder = builder.header(*k, *v); }
        let req = builder.body(Body::from(body.unwrap_or_default())).unwrap();
        let resp = self.router.clone().call(req).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 16 * 1024 * 1024).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn get(&self, uri: &str, bearer: Option<&str>) -> (StatusCode, Value) {
        self.send("GET", uri, bearer, &[], None, None).await
    }

    async fn delete(&self, uri: &str, bearer: Option<&str>) -> (StatusCode, Value) {
        self.send("DELETE", uri, bearer, &[], None, None).await
    }

    async fn post_json(&self, uri: &str, bearer: Option<&str>, payload: &Value) -> (StatusCode, Value) {
        self.send("POST", uri, bearer, &[], Some(serde_json::to_vec(payload).unwrap()), Some("application/json")).await
    }
}

#[tokio::test]
async fn http_security_perimeter_pairing_and_secret_isolation() {
    let base = std::env::temp_dir().join(format!("ziagent-http-sec-{}", uuid::Uuid::new_v4()));
    let ws = base.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let mut cfg: ziagent_provider::ModelConfig = serde_json::from_str(
        r#"{"model":"test","providers":{"p0":{"base_url":"http://127.0.0.1:1/v1","protocol":"openai_chat"}},"models":{"test":{"provider":"p0","model":"test"}}}"#,
    ).unwrap();
    cfg.set_provider_api_key("p0", Some("sk-secret-http-test".into()));
    let mgr = Arc::new(SessionManager::new_with_zi_home(cfg, ws.clone(), Some(base.join(".ziagent"))));
    let summary = mgr.open_or_attach(OpenSessionParams {
        workspace: Some(ws),
        client: crate::protocol::ClientProfile { kind: crate::protocol::ClientKind::Desktop, interactive: true, ..Default::default() },
        ..Default::default()
    }).await.unwrap();
    let pairing = Arc::new(crate::pairing::PairingGate::new_dormant(Some(base.join("paired_devices.json"))));
    let api = TestApi::new(mgr.clone(), summary.session_id.clone(), pairing);

    for query in ["window=1", "known_rev=0&window=1", "window=true"] {
        let (status, data) = api.get(&format!("/v1/sessions/{}?{query}", summary.session_id), Some(&api.token)).await;
        assert_eq!(status, StatusCode::OK, "{query}");
        assert_eq!(data.get("session").unwrap_or(&data)["session_id"], summary.session_id);
    }
    // 1. Host check 403, missing auth 401, wrong protocol 400, valid auth 200
    let bad_host = axum::http::Request::builder().method("GET").uri("/health").header(header::HOST, "evil.example:80").body(Body::empty()).unwrap();
    assert_eq!(api.router.clone().call(bad_host).await.unwrap().status(), StatusCode::FORBIDDEN);
    assert_eq!(api.get("/health", None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(api.send("GET", "/health", Some(&api.token), &[("x-ziagent-protocol", "99")], None, None).await.0, StatusCode::BAD_REQUEST);
    let (ok_st, body) = api.get("/health", Some(&api.token)).await;
    assert_eq!((ok_st, body["ready"].as_bool()), (StatusCode::OK, Some(true)));

    // 2. Pairing one-time burn + revocation immediate 401 + API keys never leak into view
    let (st, ticket) = api.post_json("/v1/pair", Some(&api.token), &json!({ "ttl_secs": 120 })).await;
    assert_eq!(st, StatusCode::OK);
    let code = ticket["code"].as_str().unwrap().to_owned();
    let (st, redeemed) = api.post_json(&format!("/v1/auth/connect/{code}"), None, &json!({ "device_name": "Pixel 9" })).await;
    assert_eq!(st, StatusCode::OK);
    let dev_id = redeemed["device_id"].as_str().unwrap().to_owned();
    let dev_tok = redeemed["token"].as_str().unwrap().to_owned();
    assert!(dev_tok.starts_with("zidev_"));
    assert_eq!(api.send("POST", &format!("/v1/auth/connect/{code}"), None, &[], None, None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(api.get("/health", Some(&dev_tok)).await.0, StatusCode::OK);
    assert_eq!(api.delete(&format!("/v1/devices/{dev_id}"), Some(&api.token)).await.0, StatusCode::OK);
    assert_eq!(api.get("/health", Some(&dev_tok)).await.0, StatusCode::UNAUTHORIZED);

    let view = mgr.subscribe(&summary.session_id).await.unwrap().borrow().clone();
    assert!(!serde_json::to_string(&view.session.configured_providers).unwrap().contains("sk-secret-http-test"));

    mgr.shutdown_all().await;
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn mobile_quic_history_roundtrip() {
    use std::io::Read;
    use ziagent_net::{LinkConfig, MobileNetClient};
    let base = std::env::temp_dir().join(format!("za-remote-{}", uuid::Uuid::new_v4()));
    let ws = base.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let mut cfg: ziagent_provider::ModelConfig = serde_json::from_str(r#"{"model":"test","providers":{"p0":{"base_url":"http://127.0.0.1:1/v1","protocol":"openai_chat"}},"models":{"test":{"provider":"p0","model":"test"}}}"#).unwrap();
    cfg.set_provider_api_key("p0", Some("offline-test-only".into()));
    let mgr = Arc::new(SessionManager::new_with_zi_home(cfg, ws.clone(), Some(base.join(".ziagent"))));
    let gate = Arc::new(crate::pairing::PairingGate::new_dormant(Some(base.join("paired.json"))));
    let server = crate::iroh_remote::IrohRemoteServer::start(mgr.clone(), gate.clone(), Some(base.join("endpoint.key"))).await.unwrap();
    let phone = Arc::new(MobileNetClient::new_loopback_for_test());
    let ticket = gate.issue_with_iroh(vec![], Some(server.qr_hint()), 60);
    let pair = tokio::time::timeout(Duration::from_secs(12), phone.pair_with_qr(&ticket.qr_payload, "test")).await.unwrap().unwrap();
    let v6 = std::env::var_os("ZI_TEST_LOOPBACK_V6").is_some();
    assert!(!pair.direct_addrs.is_empty() && pair.direct_addrs.iter().all(|s| s.parse::<SocketAddr>().is_ok_and(|a| a.ip().is_loopback() && a.is_ipv6() == v6)));
    phone.configure_and_start(LinkConfig { peer_endpoint_id: pair.peer_endpoint_id, direct_addrs:pair.direct_addrs,
        relay_url:None, device_token:pair.token, device_id:pair.device_id, host_name:pair.host_name, session_id:None }).await.unwrap();
    // 等推送首个地址刷新 tick，确保覆盖曾经锁死配置的路径。
    let summary = tokio::time::timeout(Duration::from_secs(8), mgr.open_or_attach(OpenSessionParams {workspace:Some(ws.clone()), ..Default::default()})).await.expect("worker").unwrap();
    let sid = summary.session_id;
    tokio::time::sleep(Duration::from_millis(850)).await;
    let get = async |path: &str| {
        let deadline = if path.contains("/mirror") { 24 } else { 5 };
        let resp = tokio::time::timeout(Duration::from_secs(deadline), phone.rpc("GET", path, Default::default(), &[])).await.expect("mobile RPC deadline").unwrap();
        assert_eq!(resp.status, 200, "{path}");
        resp.body
    };
    let data: Value = serde_json::from_slice(&get(&format!("/v1/sessions/{sid}?known_rev=0&window=true")).await).unwrap();
    assert_eq!(data["session"]["session_id"], sid);
    println!("loopback IPv{}; path={}", if v6 { 6 } else { 4 }, phone.telemetry().path_type);
    let payload = serde_json::to_vec(&json!({"request_id":"one-intent","command":{"type":"submit","text":"离线回环测试","images":[],"mode":"steer"}})).unwrap();
    for _ in 0..2 {
        let headers = [("content-type".to_owned(), "application/json".to_owned())].into_iter().collect();
        let reply = tokio::time::timeout(Duration::from_secs(5), phone.rpc("POST", &format!("/v1/sessions/{sid}/commands"), headers, &payload)).await.unwrap().unwrap();
        assert_eq!(reply.status, 200, "{}", String::from_utf8_lossy(&reply.body));
    }
    let data: Value = serde_json::from_slice(&get(&format!("/v1/sessions/{sid}?known_rev=0&window=1")).await).unwrap();
    let messages = data["session"]["items"].as_array().unwrap();
    assert_eq!(messages.iter().filter(|v| v["text"] == "离线回环测试").count(), 1, "{messages:?}");
    let changes = async |known: Value| {
        let headers = [("content-type".to_owned(), "application/json".to_owned())].into_iter().collect();
        let r = tokio::time::timeout(Duration::from_secs(8), phone.rpc("POST", "/v1/history/changes", headers, &serde_json::to_vec(&known).unwrap())).await.unwrap().unwrap();
        assert_eq!(r.status, 200);
        serde_json::from_slice::<Value>(&r.body).unwrap()["changed"].clone()
    };
    assert_eq!(changes(json!({sid.clone():"stale"})).await, json!([sid]));
    if let Some(sample) = std::env::var_os("ZI_HISTORY_TEST_DIR") {
        mgr.index_session_dir("cold", ws, PathBuf::from(sample)).await;
        let route = "/v1/sessions/cold/mirror";
        let t = std::time::Instant::now();
        let meta: Value = serde_json::from_slice(&get(route).await).unwrap();
        let first = t.elapsed();
        let mut count = 0;
        let mut size = 0;
        for page in meta["pages"].as_array().unwrap() {
            let mut zipped = vec![];
            for hash in page[1].as_array().unwrap() {
                let chunk = get(&format!("{route}?part={}", hash.as_str().unwrap())).await;
                assert!(chunk.len() <= 256 * 1024);
                size += chunk.len();
                zipped.extend(chunk);
            }
            let mut buf = vec![];
            flate2::read::GzDecoder::new(&zipped[..]).read_to_end(&mut buf).unwrap();
            let items: Vec<ziagent_harness::live::DisplayItem> = serde_json::from_slice(&buf).unwrap();
            count += items.len();
            assert_eq!(page[0], count);
        }
        assert!(count > 0);
        let again = get(&format!("{route}?known={}", meta["stamp"].as_str().unwrap())).await;
        assert_eq!(serde_json::from_slice::<Value>(&again).unwrap(), json!({"unchanged":true}));
        assert_eq!(changes(json!({"cold":meta["stamp"], "missing":"stale"})).await,json!(["missing"]));
        assert!(!mgr.sessions.read().await.contains_key("cold"));
        println!("history: manifest={first:?} total={:?} items={count} pages={} wire={size} unchanged={}", t.elapsed(), meta["pages"].as_array().unwrap().len(), again.len());
    }
    tokio::time::timeout(Duration::from_secs(5),phone.disconnect()).await.expect("disconnect");
    server.stop().await;
    tokio::time::timeout(Duration::from_secs(5),mgr.shutdown_all()).await.expect("shutdown");
    let _ = std::fs::remove_dir_all(base);
}

#[tokio::test]
async fn concurrent_open_same_session_attaches_single_worker() {
    // 多窗口/多分屏并发打开同一会话：只应建一个 Worker，后到者挂接同一 session_id，绝不报 SessionInUse。
    let base = std::env::temp_dir().join(format!("ziagent-open-attach-{}", uuid::Uuid::new_v4()));
    let ws = base.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let mut cfg: ziagent_provider::ModelConfig = serde_json::from_str(
        r#"{"model":"test","providers":{"p0":{"base_url":"http://127.0.0.1:1/v1","protocol":"openai_chat"}},"models":{"test":{"provider":"p0","model":"test"}}}"#,
    ).unwrap();
    cfg.set_provider_api_key("p0", Some("sk-open-attach-test".into()));
    let mgr = Arc::new(SessionManager::new_with_zi_home(cfg, ws.clone(), Some(base.join(".ziagent"))));
    let first = mgr.open_or_attach(OpenSessionParams {
        workspace: Some(ws.clone()),
        client: crate::protocol::ClientProfile { kind: crate::protocol::ClientKind::Desktop, interactive: true, ..Default::default() },
        ..Default::default()
    }).await.unwrap();
    let session_dir = ws.join(".ziagent/sessions").join(&first.name);
    assert!(session_dir.join("logs/session.jsonl").is_file(), "session dir resolved from summary name: {}", session_dir.display());

    // 并发两次按同一目录打开（模拟双窗口同时点开同一历史会话）。
    let m1 = mgr.clone();
    let m2 = mgr.clone();
    let d1 = session_dir.clone();
    let d2 = session_dir.clone();
    let w1 = ws.clone();
    let w2 = ws.clone();
    let open1 = async move {
        m1.open_or_attach(OpenSessionParams {
            workspace: Some(w1),
            session_dir: Some(d1),
            client: crate::protocol::ClientProfile { kind: crate::protocol::ClientKind::Desktop, interactive: true, ..Default::default() },
            ..Default::default()
        }).await
    };
    let open2 = async move {
        m2.open_or_attach(OpenSessionParams {
            workspace: Some(w2),
            session_dir: Some(d2),
            client: crate::protocol::ClientProfile { kind: crate::protocol::ClientKind::Desktop, interactive: true, ..Default::default() },
            ..Default::default()
        }).await
    };
    let (r1, r2) = tokio::join!(open1, open2);
    let s1 = r1.expect("concurrent open #1 must attach, not SessionInUse");
    let s2 = r2.expect("concurrent open #2 must attach, not SessionInUse");
    assert_eq!(s1.session_id, first.session_id);
    assert_eq!(s2.session_id, first.session_id);

    // 工作区路径不存在（被移动/删除）时按显式会话目录打开仍应成功挂接，不报「无法打开工作区」。
    let gone_ws = base.join("moved-away").join("ws");
    let s3 = mgr.open_or_attach(OpenSessionParams {
        workspace: Some(gone_ws),
        session_dir: Some(session_dir.clone()),
        client: crate::protocol::ClientProfile { kind: crate::protocol::ClientKind::Desktop, interactive: true, ..Default::default() },
        ..Default::default()
    }).await.expect("explicit session dir must open even when workspace path is gone");
    assert_eq!(s3.session_id, first.session_id);

    let rename = async |title:&str| {
        let req = CommandRequest { request_id: None, command: Command::RenameSession { title: title.into() } };
        match mgr.dispatch(&first.session_id,req).await.unwrap().unwrap() {
            Reply::Data(v) => assert_eq!(v["session_title"],title), _ => panic!("rename reply"),
        }
    };
    rename("正在打开的会话").await;
    mgr.close_session(&first.session_id).await.unwrap();
    rename("冷会话改名").await;
    assert!(!mgr.sessions.read().await.contains_key(&first.session_id));
    assert_eq!(ziagent_harness::saved_session_meta(&session_dir).unwrap().title,"冷会话改名");
    let reopened = mgr.open_or_attach(OpenSessionParams { workspace: Some(ws), session_dir:Some(session_dir), ..Default::default() }).await.unwrap();
    assert_eq!(reopened.session_id,first.session_id);
    assert_eq!(mgr.subscribe(&first.session_id).await.unwrap().borrow().session.session_title,"冷会话改名");

    mgr.shutdown_all().await;
    let _ = std::fs::remove_dir_all(&base);
}
