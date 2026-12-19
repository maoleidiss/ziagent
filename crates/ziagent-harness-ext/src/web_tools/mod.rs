//! 纯 Rust 原生网页检索、网页抓取（含 SSRF 防护与 HTML→Markdown）及 arXiv Atom API 检索工具。
use crate::html_markdown::{convert_html_to_markdown, decode_entities, extract_text_from_html};
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, CONTENT_TYPE, LOCATION, USER_AGENT};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::Arc,
    time::Duration,
};
use url::{Host, Url};
use ziagent_core::{
    completion::ToolAnnotations,
    message::ToolName,
    tool::{DynamicTool, ToolExecutionError, ToolOutput, args_schema},
};

const MAX_REDIRECTS: usize = 10;
const MAX_META_REFRESH_HOPS: usize = 2;
const MAX_FETCH_BYTES: usize = 5 * 1024 * 1024;
const MAX_PDF_FETCH_BYTES: usize = 15 * 1024 * 1024;
const MAX_SEARCH_BYTES: usize = 2 * 1024 * 1024;
const DEFAULT_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Clone)]
pub struct WebToolsConfig {
    pub block_private_ips: bool,
    pub web_search_url: Option<String>,
    pub arxiv_url: Option<String>,
}

impl Default for WebToolsConfig {
    fn default() -> Self {
        Self {
            block_private_ips: true,
            web_search_url: std::env::var("ZIAGENT_WEB_SEARCH_URL")
                .ok()
                .filter(|s| !s.trim().is_empty()),
            arxiv_url: std::env::var("ZIAGENT_ARXIV_API_URL")
                .ok()
                .filter(|s| !s.trim().is_empty()),
        }
    }
}

#[derive(Clone)]
pub struct WebClient {
    http: reqwest::Client,
    config: WebToolsConfig,
}

impl WebClient {
    pub fn new(config: WebToolsConfig) -> Result<Self, String> {
        ziagent_provider::ensure_tls_provider();
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| format!("无法初始化 HTTP 客户端：{e}"))?;
        Ok(Self { http, config })
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FetchFormat {
    #[default]
    Markdown,
    Text,
    Html,
}

impl FetchFormat {
    fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Text => "text",
            Self::Html => "html",
        }
    }

    fn accept_header(self) -> &'static str {
        match self {
            Self::Markdown => {
                "text/markdown;q=1.0, text/x-markdown;q=0.9, text/plain;q=0.8, text/html;q=0.7, */*;q=0.1"
            }
            Self::Text => "text/plain;q=1.0, text/markdown;q=0.9, text/html;q=0.8, */*;q=0.1",
            Self::Html => {
                "text/html;q=1.0, application/xhtml+xml;q=0.9, text/plain;q=0.8, text/markdown;q=0.7, */*;q=0.1"
            }
        }
    }
}

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WebFetchArgs {
    /// Public HTTP or HTTPS URL to fetch.
    pub url: String,
    /// Output format: markdown (default), text, or html.
    #[serde(default)]
    pub format: FetchFormat,
    /// Request timeout in seconds (1–120, default 30).
    #[schemars(range(min = 1, max = 120))]
    pub timeout_secs: Option<u64>,
    /// Pagination start character offset (default 0).
    pub offset_chars: Option<usize>,
    /// Max characters per page (1–200000, default 64000).
    #[schemars(range(min = 1, max = 200_000))]
    pub max_chars: Option<usize>,
    /// When the first ~2500 chars are navigation menus, skip to the first heading after them (default true; only applies at offset 0). Set false to page from the very start.
    #[serde(default)]
    pub skip_nav: Option<bool>,
}

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WebSearchArgs {
    /// Search query keywords.
    pub query: String,
    /// Max results to return (1–20, default 8).
    #[schemars(range(min = 1, max = 20))]
    pub max_results: Option<usize>,
    /// Keep only results from these domains/subdomains.
    #[serde(default)]
    pub allowed_domains: Vec<String>,
    /// Exclude results from these domains/subdomains.
    #[serde(default)]
    pub blocked_domains: Vec<String>,
    /// Request timeout in seconds (1–60, default 25).
    #[schemars(range(min = 1, max = 60))]
    pub timeout_secs: Option<u64>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ArxivSortBy {
    Relevance,
    LastUpdatedDate,
    SubmittedDate,
}

impl ArxivSortBy {
    fn as_str(self) -> &'static str {
        match self {
            Self::Relevance => "relevance",
            Self::LastUpdatedDate => "lastUpdatedDate",
            Self::SubmittedDate => "submittedDate",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArxivSortOrder {
    Ascending,
    Descending,
}

impl ArxivSortOrder {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ascending => "ascending",
            Self::Descending => "descending",
        }
    }
}

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArxivSearchArgs {
    /// arXiv query or keywords (supports ti:/au:/abs:/cat:/all: prefixes).
    pub query: Option<String>,
    /// Specific arXiv paper IDs (e.g., ["1706.03762", "2301.07041"]).
    #[serde(default)]
    pub id_list: Vec<String>,
    /// 0-based start offset (default 0).
    pub start: Option<usize>,
    /// Max papers to return (1–50, default 10).
    #[schemars(range(min = 1, max = 50))]
    pub max_results: Option<usize>,
    /// Sort field: relevance / lastUpdatedDate / submittedDate.
    pub sort_by: Option<ArxivSortBy>,
    /// Sort direction: ascending / descending.
    pub sort_order: Option<ArxivSortOrder>,
    /// Request timeout in seconds (1–60, default 30).
    #[schemars(range(min = 1, max = 60))]
    pub timeout_secs: Option<u64>,
}

pub fn build_web_search_tool(client: Arc<WebClient>) -> DynamicTool {
    DynamicTool::new(
        ToolName::new("web_search").expect("static tool name"),
        "Search the public web returning titles, URLs, and snippets; supports allowed_domains and blocked_domains.",
        args_schema::<WebSearchArgs>(),
        move |value| {
            let client = client.clone();
            Box::pin(async move {
                let args: WebSearchArgs = serde_json::from_value(value)
                    .map_err(|e| ToolExecutionError::invalid_args(e.to_string()))?;
                let out = run_web_search(&client, args).await?;
                Ok(ToolOutput::json(out))
            })
        },
    )
    .with_annotations(ToolAnnotations::default().with_read_only(true))
}

pub fn build_web_fetch_tool(client: Arc<WebClient>) -> DynamicTool {
    DynamicTool::new(
        ToolName::new("web_fetch").expect("static tool name"),
        "Fetch public HTTP/HTTPS pages or text as Markdown (default), text, or HTML. Supports offset_chars/max_chars pagination; blocks private/loopback/metadata IPs.",
        args_schema::<WebFetchArgs>(),
        move |value| {
            let client = client.clone();
            Box::pin(async move {
                let args: WebFetchArgs = serde_json::from_value(value)
                    .map_err(|e| ToolExecutionError::invalid_args(e.to_string()))?;
                let out = run_web_fetch(&client, args).await?;
                Ok(ToolOutput::json(out))
            })
        },
    )
    .with_annotations(ToolAnnotations::default().with_read_only(true))
}

pub fn build_arxiv_search_tool(client: Arc<WebClient>) -> DynamicTool {
    DynamicTool::new(
        ToolName::new("arxiv_search").expect("static tool name"),
        "Search the official arXiv Atom API (keywords, ti:/au:/abs:/cat: prefixes, id_list, sorting, pagination) returning titles, authors, dates, categories, abstracts, and PDF links.",
        args_schema::<ArxivSearchArgs>(),
        move |value| {
            let client = client.clone();
            Box::pin(async move {
                let args: ArxivSearchArgs = serde_json::from_value(value)
                    .map_err(|e| ToolExecutionError::invalid_args(e.to_string()))?;
                let out = run_arxiv_search(&client, args).await?;
                Ok(ToolOutput::json(out))
            })
        },
    )
    .with_annotations(ToolAnnotations::default().with_read_only(true))
}

// ============================================================================
// SSRF 防护与有界 HTTP 抓取
// ============================================================================

pub fn is_blocked_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || a == 0
        || (a == 100 && (b & 0b1100_0000) == 64) // 100.64.0.0/10 CGNAT
        || (a == 192 && b == 0 && c == 0) // 192.0.0.0/24
        || (a == 198 && (b == 18 || b == 19)) // 198.18.0.0/15 benchmarking
        || a >= 240 // 240.0.0.0/4 reserved
}

pub fn is_blocked_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_blocked_ipv4(v4);
    }
    let seg = ip.segments();
    ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || (seg[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local
        || (seg[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
        || (seg[0] == 0x2001 && seg[1] == 0x0db8) // 2001:db8::/32 documentation
        || (seg[0] == 0x0100 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0) // 100::/64 discard
}

pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_ipv4(v4),
        IpAddr::V6(v6) => is_blocked_ipv6(v6),
    }
}

fn is_blocked_hostname(host: &str) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    lower.is_empty()
        || lower == "localhost"
        || lower == "ip6-localhost"
        || lower == "metadata"
        || lower == "metadata.google.internal"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
}

fn has_proxy_env() -> bool {
    ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"]
        .iter()
        .any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()))
}

pub async fn validate_public_url(
    raw: &str,
    block_private_ips: bool,
) -> Result<Url, ToolExecutionError> {
    let mut url = Url::parse(raw.trim())
        .map_err(|e| ToolExecutionError::invalid_args(format!("invalid URL: {e}")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(ToolExecutionError::invalid_args(
            "URL must use http:// or https://",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(ToolExecutionError::invalid_args(
            "URL must not contain embedded credentials",
        ));
    }
    url.set_fragment(None);
    if !block_private_ips {
        return Ok(url);
    }
    match url.host() {
        None => {
            return Err(ToolExecutionError::invalid_args("URL missing valid host"));
        }
        Some(Host::Ipv4(v4)) => {
            if is_blocked_ipv4(v4) {
                return Err(ToolExecutionError::invalid_args(format!(
                    "blocked private/loopback/reserved IPv4 address: {v4} (web_fetch only handles public URLs; use bash curl for local services)"
                )));
            }
        }
        Some(Host::Ipv6(v6)) => {
            if is_blocked_ipv6(v6) {
                return Err(ToolExecutionError::invalid_args(format!(
                    "blocked private/loopback/reserved IPv6 address: {v6} (web_fetch only handles public URLs; use bash curl for local services)"
                )));
            }
        }
        Some(Host::Domain(domain)) => {
            if is_blocked_hostname(domain) {
                return Err(ToolExecutionError::invalid_args(format!(
                    "blocked local/internal hostname: {domain}"
                )));
            }
            if let Ok(ip) = domain.parse::<IpAddr>() {
                if is_blocked_ip(ip) {
                    return Err(ToolExecutionError::invalid_args(format!(
                        "blocked private/loopback/reserved IP address: {ip} (web_fetch only handles public URLs; use bash curl for local services)"
                    )));
                }
            } else {
                let port = url.port_or_known_default().unwrap_or(80);
                match tokio::net::lookup_host((domain, port)).await {
                    Ok(addrs) => {
                        let mut any = false;
                        for addr in addrs {
                            any = true;
                            if is_blocked_ip(addr.ip()) {
                                return Err(ToolExecutionError::invalid_args(format!(
                                    "domain {domain} resolved to blocked private/reserved IP {}",
                                    addr.ip()
                                )));
                            }
                        }
                        if !any && !has_proxy_env() {
                            return Err(ToolExecutionError::other(format!(
                                "could not resolve host: {domain}"
                            )));
                        }
                    }
                    Err(e) => {
                        if !has_proxy_env() {
                            return Err(ToolExecutionError::other(format!(
                                "DNS lookup failed ({domain}): {e}"
                            )));
                        }
                    }
                }
            }
        }
    }
    Ok(url)
}

/// 面向声明式 HTTP Hook 的 SSRF 保护 JSON POST 工具（有界响应体 + 超时控制）。
pub async fn post_hook_json(
    raw_url: &str,
    headers: &[(String, String)],
    payload: &Value,
    timeout: Duration,
    block_private_ips: bool,
) -> Result<(u16, String), String> {
    let url = validate_public_url(raw_url, block_private_ips)
        .await
        .map_err(|e| e.message().to_owned())?;
    ziagent_provider::ensure_tls_provider();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(timeout.min(Duration::from_secs(10)))
        .build()
        .map_err(|e| format!("HTTP Hook 客户端初始化失败：{e}"))?;
    let mut req = client
        .post(url)
        .header(USER_AGENT, "ZiAgent-Hook/1.0")
        .header(ACCEPT, "application/json, text/plain")
        .json(payload);
    for (k, v) in headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let response = tokio::time::timeout(timeout, req.send())
        .await
        .map_err(|_| "HTTP Hook 请求超时".to_owned())?
        .map_err(|e| format!("HTTP Hook 请求失败：{e}"))?;
    let (bytes, _, status, _) = collect_bounded_body(response, 256 * 1024)
        .await
        .map_err(|e| e.message().to_owned())?;
    Ok((status, String::from_utf8_lossy(&bytes).into_owned()))
}

async fn collect_bounded_body(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<(Vec<u8>, String, u16, String), ToolExecutionError> {
    let status = response.status().as_u16();
    let final_url = response.url().to_string();
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    if let Some(len) = response.content_length()
        && len as usize > max_bytes
    {
        return Err(ToolExecutionError::other(format!(
            "response body exceeds limit ({len} > {max_bytes} bytes)"
        )));
    }
    let mut buf = Vec::with_capacity(
        response
            .content_length()
            .map(|n| (n as usize).min(max_bytes))
            .unwrap_or(16 * 1024),
    );
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| ToolExecutionError::other(format!("failed reading response stream: {e}")))?
    {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(ToolExecutionError::other(format!(
                "response body exceeds limit ({max_bytes} bytes)"
            )));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok((buf, content_type, status, final_url))
}

fn classify_reqwest_error(e: &reqwest::Error) -> String {
    let proxy_active = ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY", "https_proxy", "http_proxy", "all_proxy"]
        .iter()
        .any(|k| std::env::var(k).ok().is_some_and(|v| !v.trim().is_empty()));
    let proxy_note = if proxy_active { " (proxy env active)" } else { "" };
    let msg = format!("{e:?}").to_ascii_lowercase();
    let kind = if e.is_timeout() || msg.contains("timed out") {
        "timeout"
    } else if msg.contains("dns") || msg.contains("failed to lookup") || msg.contains("no such host") {
        "dns_failed"
    } else if msg.contains("tls") || msg.contains("ssl") || msg.contains("certificate") || msg.contains("handshake") {
        "tls_error"
    } else if msg.contains("proxy") || (proxy_active && e.is_connect()) {
        "proxy_connect_failed"
    } else if msg.contains("connection reset") || msg.contains("unexpected eof") {
        "connection_reset"
    } else if e.is_connect() {
        "connect_failed"
    } else {
        "request_error"
    };
    format!("HTTP {kind}{proxy_note}: {e}")
}

async fn get_following_safe_redirects(
    client: &WebClient,
    initial_url: Url,
    accept: &str,
    user_agent: &str,
    timeout: Duration,
) -> Result<reqwest::Response, ToolExecutionError> {
    let mut current = initial_url;
    for hops in 0..=MAX_REDIRECTS {
        let response = tokio::time::timeout(
            timeout,
            client
                .http
                .get(current.clone())
                .header(USER_AGENT, user_agent)
                .header(ACCEPT, accept)
                .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en-US;q=0.8,en;q=0.7")
                .send(),
        )
        .await
        .map_err(|_| ToolExecutionError::other("HTTP timeout: request exceeded timeout_secs"))?
        .map_err(|e| ToolExecutionError::other(classify_reqwest_error(&e)))?;

        let status = response.status();
        if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
            && let Some(loc) = response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
        {
            if hops >= MAX_REDIRECTS {
                return Err(ToolExecutionError::other(format!(
                    "too many redirects (>{MAX_REDIRECTS})"
                )));
            }
            let joined = current
                .join(loc.trim())
                .map_err(|e| ToolExecutionError::other(format!("invalid redirect target: {e}")))?;
            current = validate_public_url(joined.as_str(), client.config.block_private_ips).await?;
            continue;
        }
        return Ok(response);
    }
    Err(ToolExecutionError::other("redirect limit exceeded"))
}

// ============================================================================
// web_fetch
// ============================================================================

fn mime_of(content_type: &str) -> &str {
    content_type.split(';').next().unwrap_or("").trim()
}

fn is_pdf_mime(mime: &str) -> bool {
    mime.eq_ignore_ascii_case("application/pdf")
}

fn is_supported_textual_mime(mime: &str) -> bool {
    if mime.is_empty() || is_pdf_mime(mime) {
        return true;
    }
    let lower = mime.to_ascii_lowercase();
    lower.starts_with("text/")
        || matches!(
            lower.as_str(),
            "application/json"
                | "application/xml"
                | "application/xhtml+xml"
                | "application/atom+xml"
                | "application/rss+xml"
                | "application/javascript"
                | "application/x-javascript"
                | "application/ld+json"
                | "image/svg+xml"
        )
        || lower.ends_with("+json")
        || lower.ends_with("+xml")
}

struct CachedFetch {
    at: std::time::Instant,
    final_url: String,
    status: u16,
    content_type: String,
    converted: String,
    images: Vec<Value>,
}

/// 内存修剪时清空网页抓取缓存（下次抓取重新请求，无功能损失）。
pub fn clear_web_fetch_cache() {
    if let Ok(mut guard) = fetch_cache().try_lock() {
        guard.clear();
        guard.shrink_to_fit();
    }
}

fn fetch_cache() -> &'static std::sync::Mutex<std::collections::VecDeque<(String, CachedFetch)>> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::VecDeque<(String, CachedFetch)>>,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn slice_chars_single_pass(s: &str, offset: usize, max_chars: usize) -> (usize, usize, String, usize) {
    let mut total = 0usize;
    let mut start_byte = s.len();
    let mut end_byte = s.len();
    let mut returned = 0usize;
    for (byte_idx, _) in s.char_indices() {
        if total == offset {
            start_byte = byte_idx;
        }
        if total >= offset && returned < max_chars {
            returned += 1;
        } else if total == offset + max_chars {
            end_byte = byte_idx;
        }
        total += 1;
    }
    let clamped_offset = offset.min(total);
    if start_byte >= end_byte || clamped_offset >= total {
        return (total, clamped_offset, String::new(), 0);
    }
    // 若后方仍有更多内容且窗口足够宽，在末尾 200 字符内回退到自然段落/行/句子边界，避免劈词或劈断 Markdown 链接
    if clamped_offset + returned < total && returned >= 400 {
        let raw_slice = &s[start_byte..end_byte];
        let back_chars = 200usize.min(returned / 4);
        let search_from = raw_slice
            .char_indices()
            .rev()
            .nth(back_chars)
            .map(|(i, _)| i)
            .unwrap_or(0);
        let tail = &raw_slice[search_from..];
        let cut_rel = tail
            .rfind("\n\n")
            .map(|i| i + 2)
            .or_else(|| tail.rfind('\n').map(|i| i + 1))
            .or_else(|| {
                tail.rfind(". ")
                    .map(|i| i + 2)
                    .or_else(|| tail.rfind('。').map(|i| i + '。'.len_utf8()))
            })
            .or_else(|| tail.rfind(' ').map(|i| i + 1));
        if let Some(rel) = cut_rel
            && search_from + rel > 0
        {
            let snapped = &raw_slice[..search_from + rel];
            let snapped_chars = snapped.chars().count();
            if snapped_chars > 0 {
                return (total, clamped_offset, snapped.to_owned(), snapped_chars);
            }
        }
    }
    (total, clamped_offset, s[start_byte..end_byte].to_owned(), returned)
}

fn extract_meta_refresh_url(html: &str, base: &Url) -> Option<Url> {
    let lower = html.to_ascii_lowercase();
    let mut cursor = 0usize;
    while cursor < lower.len() {
        let rel = lower[cursor..].find("<meta")?;
        let start = cursor + rel;
        let end_rel = lower[start..].find('>')?;
        let tag = &html[start..=start + end_rel];
        let http_equiv = html_attr_value(tag, "http-equiv")
            .map(|v| v.trim().to_ascii_lowercase());
        if http_equiv.as_deref() == Some("refresh")
            && let Some(content) = html_attr_value(tag, "content")
        {
            let clow = content.to_ascii_lowercase();
            if let Some(idx) = clow.find("url=") {
                let raw_target = content[idx + 4..]
                    .trim()
                    .trim_matches(|c| c == '\'' || c == '"' || c == ';');
                if !raw_target.is_empty()
                    && let Ok(joined) = base.join(raw_target)
                    && matches!(joined.scheme(), "http" | "https")
                    && joined.host_str() == base.host_str()
                    && joined.as_str() != base.as_str()
                {
                    return Some(joined);
                }
            }
        }
        cursor = start + end_rel + 1;
    }
    None
}

fn detect_soft_block(final_url: &str, converted: &str) -> Option<(&'static str, &'static str)> {
    let url_low = final_url.to_ascii_lowercase();
    let body_trim = converted.trim();
    let body_low = body_trim.to_ascii_lowercase();
    let short_body = body_trim.chars().count() < 1200;

    let is_x_shell = (url_low.contains("x.com/") || url_low.contains("twitter.com/"))
        && short_body
        && (body_low.contains("onboarding/web?mode=login")
            || body_low.contains("mode=login")
            || (body_low.contains("登录") && body_low.contains("注册"))
            || (body_low.contains("log in") && body_low.contains("sign up")));
    if is_x_shell
        || url_low.contains("/login")
        || url_low.contains("/signin")
        || url_low.contains("passport.")
        || (short_body
            && (body_low.contains("请先登录")
                || body_low.contains("扫码登录")
                || body_low.contains("sign in to continue")
                || body_low.contains("log in to view")))
    {
        return Some((
            "login_wall",
            "Page redirected to or requires login (or returned an X/Twitter login-wall shell); retry via `web_search` for public summaries or an official API/oEmbed endpoint.",
        ));
    }
    if url_low.contains("error_code=")
        || url_low.contains("/404")
        || url_low.contains("sec_")
        || url_low.contains("challenge")
        || (short_body
            && (body_low.contains("javascript is not available")
                || body_low.contains("enable javascript")
                || body_low.contains("安全验证")
                || body_low.contains("访问受限")
                || body_low.contains("access denied")
                || body_low.contains("captcha")
                || body_low.contains("just a moment...")))
    {
        return Some((
            "anti_bot_or_js_shell",
            "Target site served an anti-bot challenge, soft-404, or JS-only shell; retry via `web_search` or an official API/RSS/mirror endpoint.",
        ));
    }
    if body_trim.is_empty() {
        return Some((
            "empty_shell",
            "Fetched HTML produced empty readable text (likely SPA/JS-rendered shell); retry via `web_search` or inspect format=\"html\".",
        ));
    }
    None
}

async fn run_web_fetch(
    client: &WebClient,
    args: WebFetchArgs,
) -> Result<Value, ToolExecutionError> {
    let url = validate_public_url(&args.url, client.config.block_private_ips).await?;
    let cache_key = format!("{}|{}", args.format.as_str(), url.as_str());
    let cached_hit = if args.offset_chars.unwrap_or(0) > 0 {
        let mut guard = fetch_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|(_, entry)| entry.at.elapsed() < Duration::from_secs(60));
        guard
            .iter()
            .find(|(k, _)| k == &cache_key)
            .map(|(_, e)| {
                (
                    e.final_url.clone(),
                    e.status,
                    e.content_type.clone(),
                    e.converted.clone(),
                    e.images.clone(),
                )
            })
    } else {
        None
    };

    let (final_url, status, content_type, converted, images) = if let Some(hit) = cached_hit {
        hit
    } else {
        let timeout = Duration::from_secs(args.timeout_secs.unwrap_or(30).clamp(1, 120));
        let mut fetch_url = url.clone();
        let mut meta_hops = 0usize;
        let (bytes, content_type, status, final_url) = loop {
            let mut response = get_following_safe_redirects(
                client,
                fetch_url.clone(),
                args.format.accept_header(),
                DEFAULT_UA,
                timeout,
            )
            .await?;

            if response.status().as_u16() == 403
                && response
                    .headers()
                    .get("cf-mitigated")
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v.eq_ignore_ascii_case("challenge"))
            {
                response = get_following_safe_redirects(
                    client,
                    fetch_url.clone(),
                    args.format.accept_header(),
                    "ziagent/1.0",
                    timeout,
                )
                .await?;
            }

            if !response.status().is_success() {
                return Err(ToolExecutionError::other(format!(
                    "fetch failed: HTTP {}",
                    response.status().as_u16()
                )));
            }
            let mime = response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(mime_of)
                .unwrap_or("");
            if !is_supported_textual_mime(mime) {
                return Err(ToolExecutionError::other(format!(
                    "unsupported binary or media content type: {mime}"
                )));
            }
            let byte_cap = if is_pdf_mime(mime) {
                MAX_PDF_FETCH_BYTES
            } else {
                MAX_FETCH_BYTES
            };
            let collected = collect_bounded_body(response, byte_cap).await?;
            let ct_low = collected.1.to_ascii_lowercase();
            let is_html_page =
                ct_low.contains("text/html") || ct_low.contains("application/xhtml+xml");
            if is_html_page
                && meta_hops < MAX_META_REFRESH_HOPS
                && let Ok(parsed_cur) = Url::parse(&collected.3)
            {
                let html_probe = String::from_utf8_lossy(&collected.0);
                if let Some(next_url) = extract_meta_refresh_url(&html_probe, &parsed_cur) {
                    fetch_url =
                        validate_public_url(next_url.as_str(), client.config.block_private_ips)
                            .await?;
                    meta_hops += 1;
                    continue;
                }
            }
            break collected;
        };

        let lower_ct = content_type.to_ascii_lowercase();
        let is_pdf = is_pdf_mime(mime_of(&lower_ct));
        let is_html = lower_ct.contains("text/html") || lower_ct.contains("application/xhtml+xml");

        let (converted, images) = if is_pdf {
            let pdf_text = tokio::task::spawn_blocking(move || {
                ziagent_tools::extract_pdf_text_bytes(&bytes)
            })
            .await
            .map_err(|e| ToolExecutionError::other(format!("PDF extraction worker failed: {e}")))?
            .map_err(ToolExecutionError::other)?;
            (pdf_text, Vec::new())
        } else {
            let raw_text = String::from_utf8_lossy(&bytes).into_owned();
            let parsed_final = Url::parse(&final_url).ok();
            let imgs = if is_html {
                extract_html_images(
                    &raw_text,
                    parsed_final.as_ref(),
                    client.config.block_private_ips,
                    8,
                )
            } else {
                Vec::new()
            };
            let conv = if is_html {
                match args.format {
                    FetchFormat::Markdown => convert_html_to_markdown(&raw_text, parsed_final.as_ref()),
                    FetchFormat::Text => extract_text_from_html(&raw_text),
                    FetchFormat::Html => raw_text,
                }
            } else {
                raw_text
            };
            (conv, imgs)
        };

        if converted.len() <= 2 * 1024 * 1024 {
            let mut guard = fetch_cache()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.retain(|(k, e)| k != &cache_key && e.at.elapsed() < Duration::from_secs(60));
            while guard.len() >= 8 {
                guard.pop_front();
            }
            guard.push_back((
                cache_key,
                CachedFetch {
                    at: std::time::Instant::now(),
                    final_url: final_url.clone(),
                    status,
                    content_type: content_type.clone(),
                    converted: converted.clone(),
                    images: images.clone(),
                },
            ));
        }

        (final_url, status, content_type, converted, images)
    };

    let max_chars = args.max_chars.unwrap_or(64_000).clamp(1, 200_000);
    // v16 skip_nav: 第一页若是导航菜单(前2500字符链接≥20)，直接从其后首个一级标题开始分页；
    // offset_chars/next_offset 仍是全文坐标，分页连续性不变。
    let requested_offset = args.offset_chars.unwrap_or(0);
    let mut skipped_nav_chars: Option<usize> = None;
    let effective_offset = if requested_offset == 0 && args.skip_nav.unwrap_or(true) {
        let head: String = converted.chars().take(2500).collect();
        if head.matches("](").count() >= 20 {
            let probe_byte = converted
                .char_indices()
                .nth(2500)
                .map(|(i, _)| i)
                .unwrap_or(converted.len());
            converted[probe_byte..]
                .find("\n# ")
                .map(|rel| converted[..probe_byte + rel].chars().count())
        } else {
            None
        }
    } else {
        None
    };
    if let Some(sub) = effective_offset {
        skipped_nav_chars = Some(sub);
    }
    let (total_chars, offset, page, returned_chars) =
        slice_chars_single_pass(&converted, effective_offset.unwrap_or(requested_offset), max_chars);
    let next_offset = offset + returned_chars;
    let has_more = next_offset < total_chars;

    let mut out = json!({
        "url": final_url,
        "status": status,
        "content_type": content_type,
        "format": args.format.as_str(),
        "total_chars": total_chars,
        "offset_chars": offset,
        "returned_chars": returned_chars,
        "has_more": has_more,
        "next_offset": has_more.then_some(next_offset),
        "content": page,
    });
    {
        let head: String = converted.chars().take(2500).collect();
        let link_markers = head.matches("](").count();
        if link_markers >= 20
            && let Some(obj) = out.as_object_mut()
        {
            // v16: 直接给出实质内容起点(2500 字符后首个一级标题)，模型一次分页到位，
            // 不必再盲目试 offset——导航页是 fetch 的最大信噪比黑洞。
            let probe_byte = converted
                .char_indices()
                .nth(2500)
                .map(|(i, _)| i)
                .unwrap_or(converted.len());
            let substantive = converted[probe_byte..]
                .find("\n# ")
                .map(|rel| converted[..probe_byte + rel].chars().count());
            obj.insert(
                "navigation_note".into(),
                json!(format!("first ~2500 chars look like navigation menus ({link_markers} links); substantive content starts later — paginate with offset_chars")),
            );
            if let Some(sub) = substantive {
                obj.insert("substantive_offset_chars".into(), json!(sub));
            }
            if let Some(skipped) = skipped_nav_chars {
                obj.insert("skipped_nav_chars".into(), json!(skipped));
            }
        }
    }
    if !images.is_empty()
        && let Some(obj) = out.as_object_mut()
    {
        obj.insert("images".into(), Value::Array(images));
    }
    let pdf_empty = is_pdf_mime(mime_of(&content_type.to_ascii_lowercase()))
        && !converted.contains("--- Page ");
    if pdf_empty
        && let Some(obj) = out.as_object_mut()
    {
        obj.insert("blocked_reason".into(), json!("pdf_text_empty"));
        obj.insert(
            "suggested_fallback".into(),
            json!("PDF contained no extractable text (may be scanned images or custom glyph encoding); download and inspect via local OCR/PyMuPDF or fetch the HTML/arXiv abstract page."),
        );
    } else if let Some((reason, fallback)) = detect_soft_block(&final_url, &converted)
        && let Some(obj) = out.as_object_mut()
    {
        obj.insert("blocked_reason".into(), json!(reason));
        obj.insert("suggested_fallback".into(), json!(fallback));
    }
    Ok(out)
}

pub fn extract_html_images(
    html: &str,
    base: Option<&Url>,
    block_private_ips: bool,
    max_images: usize,
) -> Vec<Value> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let push_url = |out: &mut Vec<Value>, seen: &mut std::collections::HashSet<String>, raw: &str, alt: &str| {
        if out.len() >= max_images {
            return;
        }
        let cleaned = decode_entities(raw.trim());
        if cleaned.is_empty()
            || cleaned.starts_with("data:")
            || cleaned.starts_with("javascript:")
        {
            return;
        }
        let resolved = Url::parse(&cleaned)
            .ok()
            .or_else(|| base.and_then(|b| b.join(&cleaned).ok()));
        let Some(u) = resolved else { return };
        if !matches!(u.scheme(), "http" | "https") {
            return;
        }
        let Some(host) = u.host_str() else { return };
        if block_private_ips {
            if is_blocked_hostname(host) {
                return;
            }
            if let Ok(ip) = host.parse::<IpAddr>()
                && is_blocked_ip(ip)
            {
                return;
            }
        }
        let path_low = u.path().to_ascii_lowercase();
        if path_low.ends_with(".svg")
            || path_low.ends_with(".ico")
            || path_low.contains("pixel")
            || path_low.contains("spacer")
            || path_low.contains("favicon")
        {
            return;
        }
        let s = u.to_string();
        if seen.insert(s.clone()) {
            let clean_alt = decode_entities(alt.trim());
            let mut obj = json!({ "url": s });
            if !clean_alt.is_empty() {
                obj["alt"] = Value::String(clean_alt);
            }
            out.push(obj);
        }
    };

    let lower = html.to_ascii_lowercase();
    let mut cursor = 0usize;
    while out.len() < max_images && cursor < lower.len() {
        let Some(rel) = lower[cursor..].find("<meta") else {
            break;
        };
        let start = cursor + rel;
        let Some(end_rel) = lower[start..].find('>') else {
            break;
        };
        let tag = &html[start..=start + end_rel];
        let meta_key = html_attr_value(tag, "property")
            .or_else(|| html_attr_value(tag, "name"))
            .map(|v| v.trim().to_ascii_lowercase());
        if matches!(
            meta_key.as_deref(),
            Some("og:image" | "og:image:url" | "og:image:secure_url" | "twitter:image" | "twitter:image:src")
        ) {
            if let Some(content) = html_attr_value(tag, "content") {
                push_url(&mut out, &mut seen, &content, "cover");
            }
        }
        cursor = start + end_rel + 1;
    }

    cursor = 0;
    while out.len() < max_images && cursor < lower.len() {
        let Some(rel) = lower[cursor..].find("<img") else {
            break;
        };
        let start = cursor + rel;
        let Some(end_rel) = lower[start..].find('>') else {
            break;
        };
        let tag = &html[start..=start + end_rel];
        let src = html_attr_value(tag, "src").or_else(|| html_attr_value(tag, "data-src"));
        let alt = html_attr_value(tag, "alt").unwrap_or_default();
        if let Some(s) = src {
            push_url(&mut out, &mut seen, &s, &alt);
        }
        cursor = start + end_rel + 1;
    }
    out
}

fn html_attr_value(tag: &str, attr: &str) -> Option<String> {
    let low = tag.to_ascii_lowercase();
    let needle = format!("{attr}=");
    let mut pos = 0;
    while let Some(rel) = low[pos..].find(&needle) {
        let at = pos + rel;
        let prev_ok = at == 0 || !low.as_bytes()[at - 1].is_ascii_alphanumeric();
        if !prev_ok {
            pos = at + needle.len();
            continue;
        }
        let rest = tag[at + needle.len()..].trim_start();
        if let Some(q) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') {
            let inner = &rest[1..];
            if let Some(end) = inner.find(q) {
                return Some(inner[..end].to_owned());
            }
        } else {
            let end = rest
                .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                .unwrap_or(rest.len());
            return Some(rest[..end].to_owned());
        }
        break;
    }
    None
}


mod search;

use search::{run_arxiv_search, run_web_search};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_html_images_ignores_og_image_dimension_meta_tags() {
        let html = r#"
            <html><head>
              <meta property="og:image" content="https://arxiv.org/static/logo.png">
              <meta property="og:image:width" content="1200">
              <meta property="og:image:height" content="630">
              <meta property="og:image:alt" content="arXiv logo">
              <meta name="twitter:image" content="https://arxiv.org/static/card.jpg">
            </head><body></body></html>
        "#;
        let base = Url::parse("https://arxiv.org/abs/2501.00001").unwrap();
        let imgs = extract_html_images(html, Some(&base), true, 8);
        let urls: Vec<&str> = imgs
            .iter()
            .filter_map(|v| v.get("url").and_then(Value::as_str))
            .collect();
        assert_eq!(
            urls,
            vec![
                "https://arxiv.org/static/logo.png",
                "https://arxiv.org/static/card.jpg"
            ]
        );
    }

    #[test]
    fn extract_meta_refresh_follows_same_host_only() {
        let base = Url::parse("https://blog.rust-lang.org/2026/post.html").unwrap();
        let same = r#"<meta http-equiv="refresh" content="0; url=/2026/post/">"#;
        assert_eq!(
            extract_meta_refresh_url(same, &base).unwrap().as_str(),
            "https://blog.rust-lang.org/2026/post/"
        );
        let cross = r#"<meta http-equiv="refresh" content="0; url=https://evil.example.com/phish">"#;
        assert!(extract_meta_refresh_url(cross, &base).is_none());
    }

    #[test]
    fn detect_soft_block_flags_login_wall_and_js_shell() {
        let (reason1, _) = detect_soft_block(
            "https://x.com/i/flow/login",
            "JavaScript is not available.",
        )
        .unwrap();
        assert_eq!(reason1, "login_wall");
        let (reason2, _) = detect_soft_block(
            "https://www.xiaohongshu.com/404?error_code=300031",
            "安全验证",
        )
        .unwrap();
        assert_eq!(reason2, "anti_bot_or_js_shell");
        assert!(detect_soft_block("https://example.com/article", &"Normal article text. ".repeat(80)).is_none());
    }

    #[test]
    fn slice_chars_snaps_to_paragraph_boundary_without_splitting_words() {
        let para1 = "alpha ".repeat(70) + "\n\n";
        let para2 = "beta ".repeat(70);
        let full = format!("{para1}{para2}");
        let (_, offset, page, returned) = slice_chars_single_pass(&full, 0, 460);
        assert_eq!(offset, 0);
        assert!(page.ends_with("\n\n"), "should snap cleanly to paragraph break: {page:?}");
        assert_eq!(returned, page.chars().count());
    }

    #[test]
    fn parse_mojeek_html_extracts_title_url_snippet() {
        let html = r#"<ul class="results-standard"><li><a class="title" href="https://example.com/a">Example A</a><p class="s">Snippet alpha</p></li><li><a class="title" href="https://example.com/b">Example B</a><p class="s">Snippet beta</p></li></ul>"#;
        let hits = super::search::parse_mojeek_html(html);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].url, "https://example.com/a");
        assert_eq!(hits[0].title, "Example A");
        assert_eq!(hits[0].snippet.as_deref(), Some("Snippet alpha"));
        assert_eq!(hits[1].url, "https://example.com/b");
    }

    #[test]
    fn merge_search_hits_puts_shared_first_and_dedupes() {
        let mk = |url: &str| super::search::SearchHit { title: url.to_owned(), url: url.to_owned(), snippet: None, published: None };
        let primary = vec![mk("https://a.example/"), mk("https://b.example")];
        let secondary = vec![mk("https://b.example/"), mk("https://c.example")];
        let merged = super::search::merge_search_hits(&primary, &secondary);
        let urls: Vec<&str> = merged.iter().map(|h| h.url.as_str()).collect();
        assert_eq!(urls, vec!["https://b.example", "https://a.example/", "https://c.example"]);
    }
}
