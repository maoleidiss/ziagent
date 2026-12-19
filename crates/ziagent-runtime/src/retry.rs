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
        // 长流已产出数据后被中间层掉断：请求本身有效，换新连接立即重试（不等待网络恢复）。
        if report.code.as_deref() == Some(ErrorReport::STREAM_INTERRUPTED_CODE) {
            if retries >= self.max_retries {
                return Verdict::GaveUp(self.gave_up_message(retries));
            }
            return Verdict::Retry(Duration::from_millis(500));
        }
        if report.is_network_offline() {
            if let Some(asked) = report.retry_after(now)
                && asked <= self.max_asked_wait
            {
                return Verdict::Retry(asked);
            }
            if retries < 2 {
                return Verdict::Retry(self.backoff(retries));
            }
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
        if retries >= self.max_retries {
            return Verdict::GaveUp(self.gave_up_message(retries));
        }
        match report.retry_after(now) {
            Some(asked) if asked > self.max_asked_wait => Verdict::GaveUp(format!(
                "the provider asks to wait {} s before the next call (`[retry] max_wait_secs` \
                 is {})",
                asked.as_secs(),
                self.max_asked_wait.as_secs()
            )),
            Some(asked) if std::time::Instant::now().checked_add(asked).is_none() => {
                Verdict::GaveUp(format!(
                    "the provider asks to wait {} s before the next call, longer than this \
                     machine's clock counts",
                    asked.as_secs()
                ))
            }
            Some(asked) => Verdict::Retry(asked),
            None => Verdict::Retry(self.backoff(retries)),
        }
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
        wait.saturating_sub(wait * fastrand::u32(0..250) / 1000)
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
    fn stream_interrupted_retries_without_backoff_wait() {
        // 已产出数据后被中间层掐断：请求本身有效，换新连接秒级重试，不走指数退避。
        let verdict = RetryPolicy::DEFAULT.verdict(&interrupted_report(), 0, SystemTime::now());
        assert_eq!(verdict, Verdict::Retry(Duration::from_millis(500)));
        let verdict = RetryPolicy::DEFAULT.verdict(&interrupted_report(), 2, SystemTime::now());
        assert_eq!(verdict, Verdict::Retry(Duration::from_millis(500)));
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
        assert_eq!(verdict, Verdict::Retry(Duration::from_millis(500)));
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
