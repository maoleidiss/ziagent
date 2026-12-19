//! 网页检索（Tavily / Exa / DuckDuckGo / 自定义端点）与 arXiv Atom 检索。
use super::*;

// ============================================================================
// web_search
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SearchHit {
    pub title: String,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published: Option<String>,
}

pub(super) fn is_official_url(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    [
        "docs.rs",
        "rust-lang.org",
        "github.com",
        "biomejs.dev",
        "developer.mozilla.org",
        "arxiv.org",
        "wikipedia.org",
    ]
    .iter()
    .any(|d| domain_matches(host, d))
}

pub(super) fn domain_matches(host: &str, rule: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    let r = rule
        .trim()
        .trim_start_matches("*.")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    !r.is_empty() && (h == r || h.ends_with(&format!(".{r}")))
}

pub(super) fn filter_hits(
    hits: Vec<SearchHit>,
    allowed: &[String],
    blocked: &[String],
    block_private_ips: bool,
    max_results: usize,
) -> Vec<SearchHit> {
    let mut out = Vec::new();
    let mut seen_urls: std::collections::HashSet<String> = std::collections::HashSet::new();
    for hit in hits {
        let Ok(parsed) = Url::parse(&hit.url) else {
            continue;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            continue;
        }
        let Some(host) = parsed.host_str() else {
            continue;
        };
        if block_private_ips {
            if is_blocked_hostname(host) {
                continue;
            }
            if let Ok(ip) = host.parse::<IpAddr>()
                && is_blocked_ip(ip)
            {
                continue;
            }
        }
        if !allowed.is_empty() && !allowed.iter().any(|d| domain_matches(host, d)) {
            continue;
        }
        if blocked.iter().any(|d| domain_matches(host, d)) {
            continue;
        }
        let canonical = format!(
            "{}://{}{}{}",
            parsed.scheme(),
            host,
            parsed.path(),
            parsed.query().map(|q| format!("?{q}")).unwrap_or_default()
        );
        if !seen_urls.insert(canonical) {
            continue;
        }
        out.push(hit);
        if out.len() >= max_results {
            break;
        }
    }
    out
}

pub(crate) fn apply_domain_operators(
    query: &str,
    allowed: &[String],
    blocked: &[String],
) -> String {
    let mut parts = vec![query.to_owned()];
    let lower = query.to_ascii_lowercase();
    if !allowed.is_empty() && !lower.contains("site:") {
        let sites: Vec<String> = allowed
            .iter()
            .filter_map(|d| {
                let clean = d.trim().trim_start_matches("*.").trim_end_matches('.');
                (!clean.is_empty()).then(|| format!("site:{clean}"))
            })
            .take(5)
            .collect();
        if sites.len() == 1 {
            parts.push(sites[0].clone());
        } else if sites.len() > 1 {
            parts.push(format!("({})", sites.join(" OR ")));
        }
    }
    for d in blocked.iter().take(5) {
        let clean = d.trim().trim_start_matches("*.").trim_end_matches('.');
        if !clean.is_empty() {
            parts.push(format!("-site:{clean}"));
        }
    }
    parts.join(" ")
}

pub(super) async fn run_web_search(
    client: &WebClient,
    args: WebSearchArgs,
) -> Result<Value, ToolExecutionError> {
    let query = args.query.trim().to_owned();
    if query.is_empty() {
        return Err(ToolExecutionError::invalid_args("query cannot be empty"));
    }
    let max_results = args.max_results.unwrap_or(8).clamp(1, 20);
    let timeout = Duration::from_secs(args.timeout_secs.unwrap_or(25).clamp(1, 60));
    let effective_query =
        apply_domain_operators(&query, &args.allowed_domains, &args.blocked_domains);

    let (provider, raw_hits, raw_images) =
        if let Some(custom_url) = client.config.web_search_url.as_deref() {
            (
                "custom",
                search_custom_endpoint(client, custom_url, &effective_query, timeout).await?,
                Vec::new(),
            )
        } else if let Ok(key) = std::env::var("TAVILY_API_KEY")
            && !key.trim().is_empty()
        {
            let (hits, imgs) = search_tavily(
                client,
                &query,
                max_results,
                Some(key.trim()),
                &args.allowed_domains,
                &args.blocked_domains,
                timeout,
            )
            .await?;
            ("tavily", hits, imgs)
        } else if let Ok(key) = std::env::var("EXA_API_KEY")
            && !key.trim().is_empty()
        {
            (
                "exa",
                search_exa(
                    client,
                    &query,
                    max_results,
                    key.trim(),
                    &args.allowed_domains,
                    &args.blocked_domains,
                    timeout,
                )
                .await?,
                Vec::new(),
            )
        } else {
            let (ddg_res, mojeek_res) = tokio::join!(
                search_duckduckgo(client, &effective_query, timeout),
                search_mojeek(client, &effective_query, timeout),
            );
            let mojeek_err = mojeek_res
                .as_ref()
                .err()
                .map(|e| e.to_string())
                .unwrap_or_default();
            let merged = merge_search_hits(
                ddg_res.as_ref().map(|v| v.as_slice()).unwrap_or(&[]),
                mojeek_res.as_ref().map(|v| v.as_slice()).unwrap_or(&[]),
            );
            if !merged.is_empty() {
                let provider = match (&ddg_res, &mojeek_res) {
                    (Ok(d), Ok(m)) if !d.is_empty() && !m.is_empty() => "duckduckgo+mojeek",
                    (Ok(_), _) => "duckduckgo",
                    _ => "mojeek",
                };
                (provider, merged, Vec::new())
            } else {
                match search_tavily(
                    client,
                    &query,
                    max_results,
                    None,
                    &args.allowed_domains,
                    &args.blocked_domains,
                    timeout,
                )
                .await
                {
                    Ok((hits, imgs)) => ("tavily_keyless", hits, imgs),
                    Err(tavily_err) => match ddg_res {
                        Ok(empty) => ("duckduckgo", empty, Vec::new()),
                        Err(ddg_err) => {
                            return Err(ToolExecutionError::other(format!(
                                "web search failed (DuckDuckGo: {ddg_err}; Mojeek: {mojeek_err}; Tavily: {tavily_err})"
                            )));
                        }
                    },
                }
            }
        };

    let results = filter_hits(
        raw_hits,
        &args.allowed_domains,
        &args.blocked_domains,
        client.config.block_private_ips,
        max_results,
    );
    let count = results.len();
    // v16: 官方域角标——docs.rs/github 等官方页标 official=true，避免与营销页混排不可辨。
    let results: Vec<Value> = results
        .into_iter()
        .map(|hit| {
            let mut v = serde_json::to_value(&hit).unwrap_or(Value::Null);
            if is_official_url(&hit.url)
                && let Some(obj) = v.as_object_mut()
            {
                obj.insert("official".into(), json!(true));
            }
            v
        })
        .collect();
    let mut out = json!({
        "query": query,
        "provider": provider,
        "count": count,
        "results": results,
    });
    if !raw_images.is_empty()
        && let Some(obj) = out.as_object_mut()
    {
        obj.insert("image_count".into(), json!(raw_images.len()));
    }
    if provider.contains("duckduckgo")
        && let Some(obj) = out.as_object_mut()
    {
        obj.insert(
            "fallback_note".into(),
            json!("Using DuckDuckGo+Mojeek keyless fallback (set TAVILY_API_KEY or EXA_API_KEY for stronger multilingual and technical search coverage)."),
        );
    }
    Ok(out)
}

pub(super) async fn fetch_search_bytes(
    req: reqwest::RequestBuilder,
    timeout: Duration,
    label: &str,
) -> Result<(Vec<u8>, String), ToolExecutionError> {
    let resp = tokio::time::timeout(timeout, req.send())
        .await
        .map_err(|_| ToolExecutionError::other(format!("{label} timed out")))?
        .map_err(|e| ToolExecutionError::other(format!("{label} failed: {e}")))?;
    if !resp.status().is_success() {
        return Err(ToolExecutionError::other(format!(
            "{label} failed: HTTP {}",
            resp.status().as_u16()
        )));
    }
    let (bytes, ct, _, _) = collect_bounded_body(resp, MAX_SEARCH_BYTES).await?;
    Ok((bytes, ct))
}

pub(super) fn parse_json_search_hits(arr: &Value) -> Vec<SearchHit> {
    arr.as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| {
            let url = item["url"].as_str()?.trim().to_owned();
            let title = item["title"].as_str().unwrap_or(&url).trim().to_owned();
            let snippet = item["content"]
                .as_str()
                .or_else(|| item["snippet"].as_str())
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            let published = item["publishedDate"]
                .as_str()
                .or_else(|| item["published"].as_str())
                .map(str::to_owned);
            Some(SearchHit { title, url, snippet, published })
        })
        .collect()
}

pub(super) async fn search_custom_endpoint(
    client: &WebClient,
    endpoint: &str,
    query: &str,
    timeout: Duration,
) -> Result<Vec<SearchHit>, ToolExecutionError> {
    let mut url = Url::parse(endpoint.trim())
        .map_err(|e| ToolExecutionError::invalid_args(format!("invalid search endpoint URL: {e}")))?;
    url.query_pairs_mut()
        .append_pair("q", query)
        .append_pair("format", "json");
    let (bytes, ct) = fetch_search_bytes(
        client
            .http
            .get(url)
            .header(USER_AGENT, DEFAULT_UA)
            .header(ACCEPT, "application/json, text/html"),
        timeout,
        "search request",
    )
    .await?;
    if ct.to_ascii_lowercase().contains("json") || bytes.first().is_some_and(|b| *b == b'{') {
        let parsed: Value = serde_json::from_slice(&bytes)
            .map_err(|e| ToolExecutionError::other(format!("failed to parse search JSON: {e}")))?;
        return Ok(parse_json_search_hits(&parsed["results"]));
    }
    let html = String::from_utf8_lossy(&bytes);
    Ok(parse_duckduckgo_html(&html))
}

pub(super) async fn fetch_search_json(
    req: reqwest::RequestBuilder,
    timeout: Duration,
    label: &str,
) -> Result<Value, ToolExecutionError> {
    let (bytes, _) = fetch_search_bytes(req, timeout, label).await?;
    serde_json::from_slice(&bytes)
        .map_err(|e| ToolExecutionError::other(format!("failed to parse {label} response: {e}")))
}

pub(super) async fn search_tavily(
    client: &WebClient,
    query: &str,
    max_results: usize,
    api_key: Option<&str>,
    allowed: &[String],
    blocked: &[String],
    timeout: Duration,
) -> Result<(Vec<SearchHit>, Vec<Value>), ToolExecutionError> {
    let mut payload = json!({
        "query": query,
        "search_depth": "basic",
        "chunks_per_source": 3,
        "max_results": max_results,
        "include_images": true,
        "include_image_descriptions": true,
    });
    if !allowed.is_empty() {
        payload["include_domains"] = json!(allowed);
    }
    if !blocked.is_empty() {
        payload["exclude_domains"] = json!(blocked);
    }
    let mut req = client
        .http
        .post("https://api.tavily.com/search")
        .header(USER_AGENT, DEFAULT_UA)
        .header("X-Client-Name", "ziagent")
        .json(&payload);
    req = match api_key {
        Some(key) => req.bearer_auth(key),
        None => req.header("X-Tavily-Access-Mode", "keyless"),
    };
    let body = fetch_search_json(req, timeout, "Tavily search").await?;
    let hits = parse_json_search_hits(&body["results"]);
    let images = body["images"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| {
            let (raw_url, desc) = if let Some(s) = item.as_str() {
                (s.trim().to_owned(), None)
            } else {
                let u = item["url"].as_str()?.trim().to_owned();
                let d = item["description"]
                    .as_str()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                (u, d)
            };
            let parsed = Url::parse(&raw_url).ok()?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return None;
            }
            let host = parsed.host_str()?;
            if client.config.block_private_ips
                && (is_blocked_hostname(host)
                    || host.parse::<IpAddr>().ok().is_some_and(is_blocked_ip))
            {
                return None;
            }
            let mut obj = json!({ "url": raw_url });
            if let Some(d) = desc {
                obj["alt"] = Value::String(d);
            }
            Some(obj)
        })
        .take(6)
        .collect();
    Ok((hits, images))
}

pub(super) async fn search_exa(
    client: &WebClient,
    query: &str,
    max_results: usize,
    api_key: &str,
    allowed: &[String],
    blocked: &[String],
    timeout: Duration,
) -> Result<Vec<SearchHit>, ToolExecutionError> {
    let mut payload = json!({
        "query": query,
        "numResults": max_results,
        "contents": { "highlights": true },
    });
    if !allowed.is_empty() {
        payload["includeDomains"] = json!(allowed);
    }
    if !blocked.is_empty() {
        payload["excludeDomains"] = json!(blocked);
    }
    let body = fetch_search_json(
        client
            .http
            .post("https://api.exa.ai/search")
            .header(USER_AGENT, DEFAULT_UA)
            .header("x-api-key", api_key)
            .json(&payload),
        timeout,
        "Exa search",
    )
    .await?;
    Ok(body["results"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| {
            let url = item["url"].as_str()?.trim().to_owned();
            let title = item["title"].as_str().unwrap_or(&url).trim().to_owned();
            let snippet = item["highlights"]
                .as_array()
                .and_then(|arr| {
                    let joined: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
                    (!joined.is_empty()).then(|| joined.join(" ... "))
                })
                .or_else(|| {
                    item["text"]
                        .as_str()
                        .map(|s| s.chars().take(400).collect::<String>())
                });
            let published = item["publishedDate"].as_str().map(str::to_owned);
            Some(SearchHit {
                title,
                url,
                snippet,
                published,
            })
        })
        .collect())
}

pub(super) async fn search_duckduckgo(
    client: &WebClient,
    query: &str,
    timeout: Duration,
) -> Result<Vec<SearchHit>, ToolExecutionError> {
    let mut url = Url::parse("https://html.duckduckgo.com/html/").expect("static url");
    url.query_pairs_mut().append_pair("q", query);
    let (bytes, _) = fetch_search_bytes(
        client
            .http
            .get(url)
            .header(USER_AGENT, DEFAULT_UA)
            .header(ACCEPT, "text/html")
            .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en-US;q=0.8,en;q=0.7"),
        timeout,
        "DuckDuckGo search",
    )
    .await?;
    let html = String::from_utf8_lossy(&bytes);
    Ok(parse_duckduckgo_html(&html))
}

pub(super) async fn search_mojeek(
    client: &WebClient,
    query: &str,
    timeout: Duration,
) -> Result<Vec<SearchHit>, ToolExecutionError> {
    let mut url = Url::parse("https://www.mojeek.com/search").expect("static url");
    url.query_pairs_mut().append_pair("q", query);
    let (bytes, _) = fetch_search_bytes(
        client
            .http
            .get(url)
            .header(USER_AGENT, DEFAULT_UA)
            .header(ACCEPT, "text/html")
            .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en-US;q=0.8,en;q=0.7"),
        timeout,
        "Mojeek search",
    )
    .await?;
    let html = String::from_utf8_lossy(&bytes);
    Ok(parse_mojeek_html(&html))
}

pub(crate) fn parse_mojeek_html(html: &str) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let mut rest = html;
    while let Some(pos) = rest.find("class=\"title\"") {
        let tag_start = rest[..pos].rfind('<').unwrap_or(pos);
        let after = &rest[tag_start..];
        let Some(tag_end) = after.find('>') else { break };
        let href = html_attr_value(&after[..tag_end + 1], "href")
            .map(|h| decode_entities(h.trim()));
        let inner = &after[tag_end + 1..];
        let close = inner.find("</a>").unwrap_or(inner.len());
        let title = strip_tags(&inner[..close]).trim().to_owned();
        let block_end = inner
            .find("class=\"title\"")
            .map(|p| tag_end + 1 + p)
            .unwrap_or(after.len());
        let block = &after[tag_end + 1..block_end];
        let snippet = block.find("class=\"s\"").and_then(|sp| {
            let t = &block[sp..];
            let e = t.find('>')?;
            let body = &t[e + 1..];
            let c = body.find("</p>").unwrap_or(body.len());
            let clean = strip_tags(&body[..c]).trim().to_owned();
            (!clean.is_empty()).then_some(clean)
        });
        if let Some(url) = href.filter(|u| u.starts_with("http"))
            && !title.is_empty()
        {
            hits.push(SearchHit {
                title,
                url,
                snippet,
                published: None,
            });
        }
        if block_end >= after.len() {
            break;
        }
        rest = &after[block_end..];
    }
    hits
}

pub(super) fn merge_search_hits(primary: &[SearchHit], secondary: &[SearchHit]) -> Vec<SearchHit> {
    fn norm(url: &str) -> String {
        url.trim().trim_end_matches('/').to_ascii_lowercase()
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let secondary_norms: Vec<String> = secondary.iter().map(|h| norm(&h.url)).collect();
    for h in primary {
        if secondary_norms.contains(&norm(&h.url)) && seen.insert(norm(&h.url)) {
            out.push(h.clone());
        }
    }
    let (mut i, mut j) = (0usize, 0usize);
    while i < primary.len() || j < secondary.len() {
        if i < primary.len() {
            let h = &primary[i];
            i += 1;
            if seen.insert(norm(&h.url)) {
                out.push(h.clone());
            }
        }
        if j < secondary.len() {
            let h = &secondary[j];
            j += 1;
            if seen.insert(norm(&h.url)) {
                out.push(h.clone());
            }
        }
    }
    out
}

pub(super) fn decode_ddg_href(raw: &str) -> Option<String> {
    let decoded = decode_entities(raw.trim());
    let full = if decoded.starts_with("//") {
        format!("https:{decoded}")
    } else if decoded.starts_with('/') {
        format!("https://duckduckgo.com{decoded}")
    } else {
        decoded
    };
    let parsed = Url::parse(&full).ok()?;
    if parsed.host_str().is_some_and(|h| h.ends_with("duckduckgo.com"))
        && let Some((_, uddg)) = parsed.query_pairs().find(|(k, _)| k == "uddg")
    {
        return Some(uddg.into_owned());
    }
    Some(full)
}

pub(crate) fn parse_duckduckgo_html(html: &str) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let mut rest = html;
    while let Some(pos) = rest.find("result__a") {
        let tag_start = rest[..pos].rfind('<').unwrap_or(pos);
        let after_start = &rest[tag_start..];
        let Some(tag_end) = after_start.find('>') else {
            break;
        };
        let open_tag = &after_start[..tag_end + 1];
        let href = html_attr_value(open_tag, "href").and_then(|h| decode_ddg_href(&h));
        let inner = &after_start[tag_end + 1..];
        let close_pos = inner.find("</a>").unwrap_or(inner.len());
        let title = strip_tags(&inner[..close_pos]).trim().to_owned();
        let next_start = after_start[tag_end + 1..]
            .find("result__a")
            .map(|p| tag_end + 1 + p)
            .unwrap_or(after_start.len());
        let block = &after_start[tag_end + 1..next_start];
        let snippet = block.find("result__snippet").and_then(|sp| {
            let s_tag = &block[sp..];
            let end = s_tag.find('>')?;
            let body = &s_tag[end + 1..];
            let close = body
                .find("</a>")
                .or_else(|| body.find("</div>"))
                .unwrap_or(body.len());
            let clean = strip_tags(&body[..close]).trim().to_owned();
            (!clean.is_empty()).then_some(clean)
        });
        if let Some(url) = href
            && !title.is_empty()
        {
            hits.push(SearchHit {
                title,
                url,
                snippet,
                published: None,
            });
        }
        rest = &after_start[next_start..];
    }
    hits
}


pub(super) fn strip_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    decode_entities(&out)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// ============================================================================
// arxiv_search
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ArxivPaper {
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub published: String,
    pub updated: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_category: Option<String>,
    pub categories: Vec<String>,
    pub summary: String,
    pub abs_url: String,
    pub pdf_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doi: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

pub(super) fn normalize_arxiv_query(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if ["ti:", "au:", "abs:", "co:", "jr:", "cat:", "rn:", "id:", "all:"]
        .iter()
        .any(|p| trimmed.contains(p))
    {
        return trimmed.to_owned();
    }
    let terms: Vec<String> = trimmed
        .split_whitespace()
        .map(|w| format!("all:{w}"))
        .collect();
    terms.join(" AND ")
}

pub(super) fn normalize_arxiv_id(raw: &str) -> String {
    let s = raw.trim();
    let s = s
        .strip_prefix("https://arxiv.org/abs/")
        .or_else(|| s.strip_prefix("http://arxiv.org/abs/"))
        .or_else(|| s.strip_prefix("https://arxiv.org/pdf/"))
        .or_else(|| s.strip_prefix("http://arxiv.org/pdf/"))
        .or_else(|| s.strip_prefix("arXiv:"))
        .or_else(|| s.strip_prefix("arxiv:"))
        .unwrap_or(s);
    s.strip_suffix(".pdf").unwrap_or(s).trim().to_owned()
}

pub(super) async fn run_arxiv_search(
    client: &WebClient,
    args: ArxivSearchArgs,
) -> Result<Value, ToolExecutionError> {
    let raw_query = args.query.as_deref().unwrap_or("").trim();
    let ids: Vec<String> = args
        .id_list
        .iter()
        .map(|s| normalize_arxiv_id(s))
        .filter(|s| !s.is_empty())
        .collect();
    if raw_query.is_empty() && ids.is_empty() {
        return Err(ToolExecutionError::invalid_args(
            "arxiv_search requires query or non-empty id_list",
        ));
    }

    let endpoint = client
        .config
        .arxiv_url
        .as_deref()
        .unwrap_or("https://export.arxiv.org/api/query");
    let mut url = Url::parse(endpoint)
        .map_err(|e| ToolExecutionError::invalid_args(format!("invalid arXiv API URL: {e}")))?;
    let start = args.start.unwrap_or(0);
    let max_results = args.max_results.unwrap_or(10).clamp(1, 50);
    {
        let mut qp = url.query_pairs_mut();
        if !raw_query.is_empty() {
            qp.append_pair("search_query", &normalize_arxiv_query(raw_query));
        }
        if !ids.is_empty() {
            qp.append_pair("id_list", &ids.join(","));
        }
        qp.append_pair("start", &start.to_string());
        qp.append_pair("max_results", &max_results.to_string());
        if let Some(sb) = args.sort_by {
            qp.append_pair("sortBy", sb.as_str());
        }
        if let Some(so) = args.sort_order {
            qp.append_pair("sortOrder", so.as_str());
        }
    }
    let validated = validate_public_url(url.as_str(), client.config.block_private_ips).await?;
    let timeout = Duration::from_secs(args.timeout_secs.unwrap_or(30).clamp(1, 60));
    let resp = get_following_safe_redirects(
        client,
        validated,
        "application/atom+xml, application/xml, text/xml",
        DEFAULT_UA,
        timeout,
    )
    .await?;
    if !resp.status().is_success() {
        return Err(ToolExecutionError::other(format!(
            "arXiv API request failed: HTTP {}",
            resp.status().as_u16()
        )));
    }
    let (bytes, _, _, _) = collect_bounded_body(resp, MAX_FETCH_BYTES).await?;
    let xml = String::from_utf8_lossy(&bytes);
    let (total_results, papers) =
        parse_arxiv_atom(&xml).map_err(ToolExecutionError::other)?;
    Ok(json!({
        "query": (!raw_query.is_empty()).then_some(raw_query),
        "id_list": (!ids.is_empty()).then_some(&ids),
        "start": start,
        "max_results": max_results,
        "total_results": total_results,
        "total_results_display": match total_results {
            Some(t) if t > 9_999 => format!("{t}+"),
            Some(t) => t.to_string(),
            None => "unknown".to_owned(),
        },
        "count": papers.len(),
        "papers": papers,
    }))
}

pub(super) fn xml_tag_text(block: &str, tag: &str) -> Option<String> {
    let open_exact = format!("<{tag}>");
    let open_attrs = format!("<{tag} ");
    let close = format!("</{tag}>");
    let start = block
        .find(&open_exact)
        .map(|i| i + open_exact.len())
        .or_else(|| {
            let pos = block.find(&open_attrs)?;
            let gt = block[pos..].find('>')?;
            Some(pos + gt + 1)
        })?;
    let end = block[start..].find(&close)? + start;
    Some(
        decode_entities(block[start..end].trim())
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    )
}

pub(super) fn xml_all_tag_blocks<'a>(block: &'a str, tag: &str) -> Vec<&'a str> {
    let mut items = Vec::new();
    let open_exact = format!("<{tag}>");
    let open_attrs = format!("<{tag} ");
    let close = format!("</{tag}>");
    let mut rest = block;
    while let Some(pos) = rest
        .find(&open_exact)
        .or_else(|| rest.find(&open_attrs))
    {
        let after = &rest[pos..];
        let Some(gt) = after.find('>') else {
            break;
        };
        let body = &after[gt + 1..];
        let Some(end) = body.find(&close) else {
            break;
        };
        items.push(&body[..end]);
        rest = &body[end + close.len()..];
    }
    items
}

pub(crate) fn parse_arxiv_atom(xml: &str) -> Result<(Option<u64>, Vec<ArxivPaper>), String> {
    let total_results = xml_tag_text(xml, "opensearch:totalResults")
        .and_then(|s| s.parse::<u64>().ok());
    let mut papers = Vec::new();
    for entry in xml_all_tag_blocks(xml, "entry") {
        let raw_id = xml_tag_text(entry, "id").unwrap_or_default();
        if raw_id.contains("api/errors") {
            let summary = xml_tag_text(entry, "summary").unwrap_or_else(|| "arXiv query error".into());
            return Err(format!("arXiv API error: {summary}"));
        }
        let id = normalize_arxiv_id(&raw_id);
        let title = xml_tag_text(entry, "title").unwrap_or_default();
        let summary = xml_tag_text(entry, "summary").unwrap_or_default();
        let published = xml_tag_text(entry, "published").unwrap_or_default();
        let updated = xml_tag_text(entry, "updated").unwrap_or_default();
        let authors = xml_all_tag_blocks(entry, "author")
            .into_iter()
            .filter_map(|a| xml_tag_text(a, "name"))
            .filter(|n| !n.is_empty())
            .collect();
        let primary_category = entry
            .find("<arxiv:primary_category")
            .and_then(|p| entry[p..].find('>').map(|e| &entry[p..p + e + 1]))
            .and_then(|tag| html_attr_value(tag, "term"));
        let mut categories = Vec::new();
        let mut cat_rest = entry;
        while let Some(p) = cat_rest.find("<category ") {
            let sub = &cat_rest[p..];
            let Some(gt) = sub.find('>') else { break };
            if let Some(term) = html_attr_value(&sub[..=gt], "term")
                && !categories.contains(&term)
            {
                categories.push(term);
            }
            cat_rest = &sub[gt + 1..];
        }
        let doi = xml_tag_text(entry, "arxiv:doi");
        let comment = xml_tag_text(entry, "arxiv:comment");
        let abs_url = format!("https://arxiv.org/abs/{id}");
        let pdf_url = format!("https://arxiv.org/pdf/{id}.pdf");
        if !id.is_empty() && !title.is_empty() {
            papers.push(ArxivPaper {
                id,
                title,
                authors,
                published,
                updated,
                primary_category,
                categories,
                summary,
                abs_url,
                pdf_url,
                doi,
                comment,
            });
        }
    }
    Ok((total_results, papers))
}
