//! Harness 测试最小共享夹具。
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::Value;
use ziagent_core::catalog::{Catalog, Connector, ModelSpec, Transport};
use ziagent_core::operation::Completion;
use ziagent_core::providers::registry::ProviderId;
use ziagent_core::serve::{ErasedHandler, adapters::ModelAdapter};
use ziagent_core::test_utils::{MockCompletionModel, MockStreamEvent};

use crate::HarnessConfig;
use crate::live::LiveSession;

pub(crate) const MODEL: &str = "harness-fixture/agent";

pub(crate) fn test_tokio_handle() -> tokio::runtime::Handle {
    static TEST_RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    TEST_RT
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .max_blocking_threads(16)
                .thread_name("ziagent-harness-test")
                .enable_all()
                .build()
                .expect("harness test tokio runtime")
        })
        .handle()
        .clone()
}

pub(crate) fn connector(model: MockCompletionModel) -> Connector {
    let vendor = ProviderId::declare("harness-fixture").unwrap();
    let mut catalog = Catalog::default();
    catalog.insert(ModelSpec::new(vendor, "agent").with_tools(true));
    let mut conn = Connector::new(catalog);
    conn.provide(vendor, move |spec: &ModelSpec, _: &Catalog, _: &Transport| {
        Ok(ErasedHandler::new(ModelAdapter::<Completion>::new(
            spec.reference(),
            model.clone(),
        )))
    });
    conn
}

pub(crate) fn open_live(dir: &Path, model: MockCompletionModel) -> LiveSession {
    LiveSession::open(
        HarnessConfig {
            workspace: dir.to_path_buf(),
            session_dir: dir.join("session"),
        },
        connector(model),
        MODEL,
    )
    .unwrap()
}

pub(crate) fn finish_live(session: &mut LiveSession) {
    let until = Instant::now() + Duration::from_secs(12);
    loop {
        session.tick().unwrap();
        let v = session.view();
        if !v.busy {
            return;
        }
        assert!(
            Instant::now() < until,
            "LiveSession 执行超时: active={:?}",
            v.active_tools
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub(crate) fn tool_turn(id: &str, name: &str, args: Value) -> Vec<MockStreamEvent> {
    vec![
        MockStreamEvent::tool_call(id, name, args),
        MockStreamEvent::final_response_with_default_usage(),
    ]
}

pub(crate) fn text_turn(text: &str) -> Vec<MockStreamEvent> {
    vec![
        MockStreamEvent::text(text),
        MockStreamEvent::final_response_with_default_usage(),
    ]
}
