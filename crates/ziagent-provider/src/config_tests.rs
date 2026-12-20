use super::*;
use crate::params::{Effort, ParamResolver};

#[test]
fn fresh_policy_has_no_models_or_credentials() {
    for cfg in [
        ModelConfig::empty_unconfigured(None),
        serde_json::from_str("{}").unwrap(),
        serde_json::from_str(include_str!("../../../config.example.json")).unwrap(),
    ] {
        assert!(cfg.is_unconfigured() && cfg.providers.is_empty() && cfg.base_url.is_empty());
        assert!(cfg.env_api_key.is_none() && cfg.provider_api_key.is_none());
        assert_eq!(cfg.context_window, Some(400_000));
        assert_eq!(cfg.compaction_thresholds(), (95, 8));
        assert_eq!(cfg.global_effort.as_deref(), Some("max"));
        cfg.validate_global_policy().unwrap();
    }
    assert!(parse_dotenv(include_str!("../../../.env.example")).is_empty());
}

#[test]
fn legacy_policy_preserves_overrides_and_caps_summary() {
    let mut cfg: ModelConfig = serde_json::from_str(
        r#"{
        "context_window":700000, "global_effort":"low",
        "compaction_summary_percent":120, "compaction_keep_percent":5
    }"#,
    )
    .unwrap();
    assert_eq!(cfg.context_window, Some(700_000));
    assert_eq!(cfg.global_effort.as_deref(), Some("low"));
    assert_eq!(cfg.compaction_thresholds(), (100, 5));
    for p in [59, 60, 90, 95, 100, 101] {
        cfg.compaction_summary_percent = Some(p);
        assert_eq!(
            cfg.validate_global_policy().is_ok(),
            (60..=100).contains(&p)
        );
    }
}

#[test]
fn global_default_is_last_and_explicit_clear_survives_roundtrip() {
    let mut cfg = ModelConfig::empty_unconfigured(None);
    let global = cfg.global_effort.as_deref();
    let resolve = |layers| ParamResolver::resolve(layers, &cfg.reasoning).unwrap();
    assert_eq!(
        resolve([None, None, None, global]).value,
        Some(Effort::Max.into())
    );
    assert_eq!(
        resolve([None, Some("default"), Some("low"), global]).source,
        "model_provider"
    );
    assert_eq!(
        resolve([None, Some("unset"), Some("low"), global]).value,
        None
    );
    assert_eq!(
        resolve([Some("high"), Some("unset"), Some("low"), global]).source,
        "request"
    );
    cfg.global_effort = None;
    let serialized = serde_json::to_value(&cfg).unwrap();
    assert!(serialized.get("global_effort").unwrap().is_null());
    let reopened: ModelConfig = serde_json::from_value(serialized).unwrap();
    let layers = [None, None, None, reopened.global_effort.as_deref()];
    assert_eq!(
        ParamResolver::resolve(layers, &reopened.reasoning)
            .unwrap()
            .source,
        "omitted"
    );
}
