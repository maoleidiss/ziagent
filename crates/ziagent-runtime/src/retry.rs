use std::time::{Duration, SystemTime};

use ziagent_core::error::{ErrorKind, ErrorReport};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryPolicy {
    pub max_retries: u32,
    pub first_backoff: Duration,
    pub max_backoff: Duration,
    pub max_asked_wait: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl RetryPolicy {
    pub const DEFAULT: Self = Self {
        max_retries: 6,
        first_backoff: Duration::from_secs(2),
        max_backoff: Duration::from_secs(60),
        max_asked_wait: Duration::from_secs(300),
    };

    pub fn verdict(&self, report: &ErrorReport, retries: u32, now: SystemTime) -> Verdict {
        if report.is_context_overflow() {
            return Verdict::Overflow;
        }
        if !report.is_retryable() || report.kind == ErrorKind::Cancelled {
            return Verdict::Final;
        }
        if retries >= self.max_retries {
            return Verdict::GaveUp(self.gave_up_message(retries));
        }
        // 过期的 HTTP 日期或零值不应绕开退避；有效提示同样受等待上限约束。
        let asked = report.retry_after(now).filter(|wait| !wait.is_zero());
        if let Some(wait) = asked
            && wait > self.max_asked_wait
        {
            return Verdict::GaveUp(format!(
                "the provider asks to wait {} s before the next call (`[retry] max_wait_secs` \
                 is {})",
                wait.as_secs(),
                self.max_asked_wait.as_secs()
            ));
        }
        if asked.is_none() && report.is_network_offline() && retries >= 2 {
            let wait = if self.first_backoff >= Duration::from_secs(1) {
                let wait_secs = match retries {
                    2 => 5,
                    3 => 10,
                    _ => 15,
                };
                Duration::from_secs(wait_secs)
            } else {
                self.first_backoff
                    .saturating_mul(2)
                    .min(self.max_backoff)
                    .max(Duration::from_millis(25))
            };
            return Verdict::WaitForNetwork(wait);
        }
        let wait = if report.code.as_deref() == Some(ErrorReport::STREAM_INTERRUPTED_CODE) {
            // 只给首次断流一次快速换连接机会；连续中断改走抖动退避，服务端提示为下限。
            if retries == 0 {
                asked.unwrap_or(Duration::from_millis(500).min(self.max_backoff))
            } else {
                self.backoff(retries - 1).max(asked.unwrap_or_default())
            }
        } else {
            asked.unwrap_or_else(|| self.backoff(retries))
        };
        if std::time::Instant::now().checked_add(wait).is_none() {
            return Verdict::GaveUp(format!(
                "the retry delay of {} s is longer than this machine's clock counts",
                wait.as_secs()
            ));
        }
        Verdict::Retry(wait)
    }

    /// 重试耗尽时的统一说明：区分尝试次数与重试次数，避免计数语义混淆。
    fn gave_up_message(&self, retries: u32) -> String {
        let most = self.max_retries;
        let attempts = retries.saturating_add(1);
        let times = match attempts {
            1 => "once".to_owned(),
            n => format!("{n} times in a row"),
        };
        format!("it failed {times} ({retries} retries; `[retry] max_retries` is {most})")
    }

    pub fn backoff(&self, retries: u32) -> Duration {
        let doubled = self.first_backoff.saturating_mul(1 << retries.min(16));
        let wait = doubled.min(self.max_backoff);
        wait.saturating_sub(wait / 1000 * fastrand::u32(0..250))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Overflow,
    Retry(Duration),
    WaitForNetwork(Duration),
    GaveUp(String),
    Final,
}

/// 判断错误是否为「模型只思考、未输出任何有效文本或工具调用」型空响应。
/// 这类失败原样重发同一请求只会以同样方式结束，因此重试分支在重发前会
/// 向会话注入一句纠偏提示，而不是无条件原样重发。
pub fn is_empty_response(report: &ErrorReport) -> bool {
    report.to_string().contains("模型结束响应但未输出任何有效文本")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report_of(message: &str) -> ErrorReport {
        ErrorReport::new(ErrorKind::Response, message).with_retryable(true)
    }

    #[test]
    fn detects_empty_response_report() {
        let report = report_of("模型结束响应但未输出任何有效文本、图片或工具调用");
        assert!(is_empty_response(&report));
    }

    #[test]
    fn ignores_other_reports() {
        assert!(!is_empty_response(&report_of("网络连接失败")));
        assert!(!is_empty_response(&report_of("模型流意外结束，缺少完整终态")));
    }
}

#[cfg(test)]
mod gaveup_message_tests {
    use super::*;

    fn retryable_report() -> ErrorReport {
        ErrorReport::new(ErrorKind::Response, "503 Service Unavailable").with_retryable(true)
    }

    #[test]
    fn gave_up_message_counts_attempts_and_retries() {
        // 初次尝试 + 6 次重试 = 共 7 次尝试；文案须把两者分开写，避免误读为计数矛盾。
        let verdict = RetryPolicy::DEFAULT.verdict(&retryable_report(), 6, SystemTime::now());
        assert_eq!(
            verdict,
            Verdict::GaveUp(
                "it failed 7 times in a row (6 retries; `[retry] max_retries` is 6)"
                    .to_owned()
            )
        );
        let no_retry_policy = RetryPolicy {
            max_retries: 0,
            ..RetryPolicy::DEFAULT
        };
        let verdict = no_retry_policy.verdict(&retryable_report(), 0, SystemTime::now());
        assert_eq!(
            verdict,
            Verdict::GaveUp("it failed once (0 retries; `[retry] max_retries` is 0)".to_owned())
        );
    }
}

#[cfg(test)]
mod stream_interrupted_tests {
    use super::*;

    fn interrupted_report() -> ErrorReport {
        ErrorReport::new(ErrorKind::Http, "模型请求失败：流被中间层掐断")
            .with_retryable(true)
            .with_code(ErrorReport::STREAM_INTERRUPTED_CODE)
    }

    #[test]
    fn stream_interrupted_recovers_fast_once_then_backs_off_with_jitter() {
        let policy = RetryPolicy { max_backoff: Duration::from_secs(6), ..RetryPolicy::DEFAULT };
        let verdict = |retries| policy.verdict(&interrupted_report(), retries, SystemTime::now());
        assert_eq!(verdict(0), Verdict::Retry(Duration::from_millis(500)));
        for (retry, cap) in [(1, 2), (2, 4), (3, 6), (5, 6)] {
            let cap = Duration::from_secs(cap);
            assert!(matches!(verdict(retry), Verdict::Retry(wait) if (cap * 3 / 4..=cap).contains(&wait)));
        }
    }

    #[test]
    fn provider_hints_respect_limits_even_for_interrupted_and_offline_errors() {
        let policy = RetryPolicy::DEFAULT;
        let now = SystemTime::now();
        for mut report in [interrupted_report(), interrupted_report().with_network_offline()] {
            report.message = "try again in 12s".into();
            for retries in [0, 2] {
                assert_eq!(policy.verdict(&report, retries, now), Verdict::Retry(Duration::from_secs(12)));
            }
            assert!(matches!(policy.verdict(&report, policy.max_retries, now), Verdict::GaveUp(_)));
            report.message = "try again in 301s".into();
            assert!(matches!(policy.verdict(&report, 0, now), Verdict::GaveUp(_)));
        }
        let mut report = interrupted_report();
        for hint in ["try again in 0s", "try again in 1ms"] {
            report.message = hint.into();
            assert!(matches!(policy.verdict(&report, 2, now), Verdict::Retry(wait) if wait >= Duration::from_secs(3)));
        }
        let offline = interrupted_report().with_network_offline();
        assert_eq!(policy.verdict(&offline, 2, now), Verdict::WaitForNetwork(Duration::from_secs(5)));
        assert!(matches!(policy.verdict(&offline, policy.max_retries, now), Verdict::GaveUp(_)));
        let huge = RetryPolicy {
            first_backoff: Duration::MAX,
            max_backoff: Duration::MAX,
            ..policy
        };
        let wait = huge.backoff(u32::MAX);
        assert!(wait >= Duration::MAX / 4 * 3);
    }

    #[test]
    fn stream_interrupted_is_not_network_offline_even_with_offline_words() {
        // 底层文案带“unexpected eof”类关键词也不得被当作断网挂起等待。
        let report = ErrorReport::new(
            ErrorKind::Http,
            "模型请求失败：peer closed connection without sending TLS close_notify: unexpected eof",
        )
        .with_retryable(true)
        .with_code(ErrorReport::STREAM_INTERRUPTED_CODE);
        assert!(!report.is_network_offline());
        let verdict = RetryPolicy::DEFAULT.verdict(&report, 1, SystemTime::now());
        assert!(matches!(verdict, Verdict::Retry(_)));
    }

    #[test]
    fn stream_interrupted_gives_up_after_max_retries() {
        let verdict = RetryPolicy::DEFAULT.verdict(&interrupted_report(), 6, SystemTime::now());
        assert_eq!(
            verdict,
            Verdict::GaveUp(
                "it failed 7 times in a row (6 retries; `[retry] max_retries` is 6)".to_owned()
            )
        );
    }
}
