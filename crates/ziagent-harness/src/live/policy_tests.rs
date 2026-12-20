use super::{HarnessConfig, LiveSession};
use ziagent_provider::{ModelConfig, connector};

#[test]
fn first_model_and_hot_reload_respect_session_effort() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let dir = tempfile::tempdir().unwrap();
    let blank = ModelConfig::empty_unconfigured(None);
    let (conn, model) = connector(blank.clone(), runtime.handle().clone()).unwrap();
    let mut session = LiveSession::open(
        HarnessConfig {
            workspace: dir.path().to_owned(),
            session_dir: dir.path().join("session"),
        },
        conn,
        &model,
    )
    .unwrap();
    session.configure_models(blank).unwrap();
    let view = session.view();
    assert!(view.model_catalog.is_empty());
    assert_eq!(
        (
            view.compaction_summary_percent,
            view.compaction_keep_percent
        ),
        (95, 8)
    );

    let mut cfg: ModelConfig = serde_json::from_str(
        r#"{
        "model":"fixture", "providers":{"local":{"base_url":"http://127.0.0.1:1"}},
        "models":{"fixture":{"provider":"local"}}
    }"#,
    )
    .unwrap();
    cfg.set_provider_api_key("local", Some("fixture-only".into()));
    session.reload_models(cfg.clone()).unwrap();
    assert_eq!(session.view().effort.as_deref(), Some("max"));
    assert_eq!(session.view().context_limit, Some(400_000));
    session.set_effort("low").unwrap();
    cfg.global_effort = None;
    session.reload_models(cfg.clone()).unwrap();
    session.sync_global_effort_policy();
    assert_eq!(session.view().effort.as_deref(), Some("low"));
    session.set_effort("default").unwrap();
    assert!(session.view().effort.is_none());
    session.set_effort("unset").unwrap();
    cfg.global_effort = Some("max".into());
    session.reload_models(cfg).unwrap();
    session.sync_global_effort_policy();
    assert!(session.view().effort.is_none());
    session.set_effort("inherit").unwrap();
    assert_eq!(session.view().effort.as_deref(), Some("max"));
    session.shutdown().unwrap();
}
