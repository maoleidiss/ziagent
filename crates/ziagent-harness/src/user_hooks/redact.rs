//! 确定性敏感凭据扫描与写入前脱敏引擎（保留可关联短指纹，零阻断、零误伤）。
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomSecretRule {
    pub kind: String,
    pub pattern: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretMatch {
    pub kind: String,
    pub fingerprint: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RedactResult {
    pub text: String,
    pub matches: Vec<SecretMatch>,
    pub changed: bool,
}

struct BuiltinRule {
    kind: &'static str,
    regex: Regex,
    /// 若为 true，仅替换第 1 个捕获组（例如保留 URL scheme 与主机名，仅脱敏密码段）。
    group_only: bool,
}

fn builtin_rules() -> &'static [BuiltinRule] {
    static RULES: OnceLock<Vec<BuiltinRule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let specs: &[(&str, &str, bool)] = &[
            (
                "pem_private_key",
                r"-----BEGIN (?:RSA |EC |DSA |OPENSSH |PGP )?PRIVATE KEY-----[\s\S]{16,8192}?-----END [A-Z ]+PRIVATE KEY-----",
                false,
            ),
            (
                "anthropic_key",
                r"\bsk-ant-(?:api\d{2}-)?[A-Za-z0-9_\-]{20,200}\b",
                false,
            ),
            (
                "openai_key",
                r"\bsk-(?:proj|svcacct|live|test)-[A-Za-z0-9_\-]{20,200}\b",
                false,
            ),
            (
                "aws_access_key",
                r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b",
                false,
            ),
            (
                "alibaba_access_key",
                r"\bLTAI[A-Za-z0-9]{12,24}\b",
                false,
            ),
            (
                "github_pat",
                r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{30,255}\b|\bgithub_pat_[A-Za-z0-9_]{22,255}\b",
                false,
            ),
            (
                "gitlab_pat",
                r"\bglpat-[A-Za-z0-9_\-]{20,128}\b",
                false,
            ),
            (
                "google_api_key",
                r"\bAIza[0-9A-Za-z_\-]{35}\b",
                false,
            ),
            (
                "slack_token",
                r"\bxox[baprs]-[0-9A-Za-z\-]{10,128}\b",
                false,
            ),
            (
                "stripe_live_key",
                r"\b(?:sk|rk)_live_[0-9A-Za-z]{24,128}\b",
                false,
            ),
            (
                "bearer_jwt",
                r"\bBearer\s+(eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,})\b",
                true,
            ),
            (
                "url_password",
                r"(?i)(?:postgres(?:ql)?|mysql|mongodb(?:\+srv)?|redis|amqp|https?)://[^/\s:@]{1,64}:([^/\s@]{6,128})@",
                true,
            ),
        ];
        specs
            .iter()
            .filter_map(|&(kind, pat, group_only)| {
                Regex::new(pat).ok().map(|regex| BuiltinRule {
                    kind,
                    regex,
                    group_only,
                })
            })
            .collect()
    })
}

pub fn secret_fingerprint(secret: &str) -> String {
    let digest = Sha256::digest(secret.as_bytes());
    let mut out = String::with_capacity(8);
    for b in &digest[..4] {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn mask_token(kind: &str, raw_secret: &str) -> (String, SecretMatch) {
    let fp = secret_fingerprint(raw_secret);
    let token = format!("[SECRET_MASKED:{kind}:{fp}]");
    (
        token,
        SecretMatch {
            kind: kind.to_owned(),
            fingerprint: fp,
        },
    )
}

fn apply_regex(
    input: &str,
    kind: &str,
    regex: &Regex,
    group_only: bool,
    matches: &mut Vec<SecretMatch>,
) -> (String, bool) {
    let mut changed = false;
    let mut out = String::with_capacity(input.len());
    let mut last = 0usize;
    for caps in regex.captures_iter(input) {
        let Some(target) = (if group_only { caps.get(1) } else { caps.get(0) }) else {
            continue;
        };
        let raw = target.as_str();
        if raw.starts_with("[SECRET_MASKED:") {
            continue;
        }
        out.push_str(&input[last..target.start()]);
        let (masked, m) = mask_token(kind, raw);
        out.push_str(&masked);
        matches.push(m);
        last = target.end();
        changed = true;
    }
    if !changed {
        return (input.to_owned(), false);
    }
    out.push_str(&input[last..]);
    (out, true)
}

pub fn redact_text_default(input: &str) -> RedactResult {
    redact_text(input, &[])
}

pub fn redact_text(input: &str, custom: &[CustomSecretRule]) -> RedactResult {
    if input.is_empty() {
        return RedactResult {
            text: String::new(),
            matches: Vec::new(),
            changed: false,
        };
    }
    let mut current = input.to_owned();
    let mut matches = Vec::new();
    let mut changed = false;

    for rule in builtin_rules() {
        let (next, hit) = apply_regex(&current, rule.kind, &rule.regex, rule.group_only, &mut matches);
        if hit {
            current = next;
            changed = true;
        }
    }
    for rule in custom {
        let kind = rule.kind.trim();
        let pat = rule.pattern.trim();
        if kind.is_empty() || pat.is_empty() {
            continue;
        }
        if let Ok(regex) = Regex::new(pat) {
            let (next, hit) = apply_regex(&current, kind, &regex, false, &mut matches);
            if hit {
                current = next;
                changed = true;
            }
        }
    }
    RedactResult {
        text: current,
        matches,
        changed,
    }
}

pub fn redact_json_value(value: &Value, custom: &[CustomSecretRule]) -> (Value, Vec<SecretMatch>) {
    let mut all_matches = Vec::new();
    let redacted = redact_value_inner(value, custom, &mut all_matches);
    (redacted, all_matches)
}

fn redact_value_inner(
    value: &Value,
    custom: &[CustomSecretRule],
    matches: &mut Vec<SecretMatch>,
) -> Value {
    match value {
        Value::String(s) => {
            let res = redact_text(s, custom);
            if res.changed {
                matches.extend(res.matches);
                Value::String(res.text)
            } else {
                Value::String(s.clone())
            }
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| redact_value_inner(v, custom, matches))
                .collect(),
        ),
        Value::Object(map) => {
            let mut next = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                next.insert(k.clone(), redact_value_inner(v, custom, matches));
            }
            Value::Object(next)
        }
        other => other.clone(),
    }
}

/// 识别常见凭据/密钥文件路径（供只读组合外发风险观测使用，绝不拦截读取）。
pub fn is_sensitive_path(raw_path: &str) -> bool {
    let norm = raw_path.replace('\\', "/").to_ascii_lowercase();
    let file_name = norm.rsplit('/').next().unwrap_or(&norm);
    file_name == ".env"
        || file_name.starts_with(".env.")
        || matches!(
            file_name,
            "id_rsa"
                | "id_ed25519"
                | "id_ecdsa"
                | ".netrc"
                | ".npmrc"
                | ".pypirc"
                | "credentials"
                | "credentials.json"
                | "secrets.json"
                | "secrets.yaml"
                | "secrets.yml"
        )
        || file_name.ends_with(".pem")
        || file_name.ends_with(".key")
        || file_name.ends_with(".p12")
        || file_name.ends_with(".pfx")
        || norm.contains("/.aws/credentials")
        || norm.contains("/.kube/config")
        || norm.contains("/.ssh/")
}
