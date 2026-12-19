//! 全工作区会话发现、时间线模型归属与 JSONL 增量扫描。
use super::*;


#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DayModelBucket {
    pub date: String,
    pub model: String,
    #[serde(default)]
    pub catalog_id: String,
    #[serde(default)]
    pub protocol: String,
    pub calls: u64,
    #[serde(default)]
    pub error_calls: u64,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    #[serde(default)]
    pub cache_creation_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    #[serde(default)]
    pub ttft_sum_ms: u64,
    #[serde(default)]
    pub ttft_count: u64,
    #[serde(default)]
    pub latency_sum_ms: u64,
    #[serde(default)]
    pub latency_count: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct CachedSessionUsage {
    pub(super) session_dir: String,
    pub(super) session_id: String,
    pub(super) name: String,
    pub(super) title: String,
    pub(super) workspace: String,
    pub(super) kind: String,
    pub(super) file_len: u64,
    pub(super) modified_ms: u64,
    pub(super) scanned_offset: u64,
    pub(super) last_active_ms: u64,
    pub(super) buckets: Vec<DayModelBucket>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct UsageIndexFile {
    pub(super) version: u32,
    pub(super) sessions: BTreeMap<String, CachedSessionUsage>,
}

#[derive(Deserialize)]
pub(super) struct SlimLine<'a> {
    #[serde(default)]
    pub(super) t: u64,
    #[serde(rename = "type", borrow, default)]
    pub(super) kind: &'a str,
    #[serde(default)]
    pub(super) key: Option<&'a str>,
    #[serde(default)]
    pub(super) value: Option<serde_json::Value>,
    #[serde(default)]
    pub(super) event: Option<SlimEvent>,
}

#[derive(Deserialize)]
pub(super) struct SlimEvent {
    #[serde(default)]
    pub(super) kind: String,
    #[serde(default)]
    pub(super) timestamp_ms: u64,
    #[serde(default)]
    pub(super) session_id: String,
    #[serde(default)]
    pub(super) agent_id: Option<String>,
    #[serde(default)]
    pub(super) payload: serde_json::Value,
}

#[derive(Clone, Debug)]
pub(super) struct DiscoveredSession {
    pub(super) session_dir: PathBuf,
    pub(super) workspace: PathBuf,
    pub(super) name: String,
    pub(super) kind: &'static str,
}

pub(super) fn collect_sessions_under(
    sessions_root: &Path,
    workspace: &Path,
    kind: &'static str,
    seen: &mut HashSet<String>,
    out: &mut Vec<DiscoveredSession>,
) {
    let Ok(entries) = fs::read_dir(sessions_root) else {
        return;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.join("logs/session.jsonl").is_file() {
            continue;
        }
        let canon = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        let key = strip_win_unc(&canon).to_ascii_lowercase();
        if !seen.insert(key) {
            continue;
        }
        let name = dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("session")
            .to_owned();
        out.push(DiscoveredSession {
            session_dir: canon,
            workspace: workspace.to_path_buf(),
            name,
            kind,
        });
    }
}

pub(super) fn discover_all_sessions(
    home: Option<&Path>,
    extra_workspaces: &[PathBuf],
    scan_known: bool,
) -> Vec<DiscoveredSession> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let workspaces = if scan_known {
        let mut list = load_known_workspaces(extra_workspaces);
        if let Some(h) = home {
            let personal = h.join("personal");
            if personal.is_dir() && !list.iter().any(|w| w == &personal) {
                list.push(personal);
            }
        }
        list
    } else if let Some(h) = home {
        let mut list = extra_workspaces.to_vec();
        let personal = h.join("personal");
        if personal.is_dir() {
            list.push(personal);
        }
        list
    } else {
        load_known_workspaces(extra_workspaces)
    };

    if let Some(home) = home {
        collect_sessions_under(&home.join("sessions"), home, "chat", &mut seen, &mut out);
        let bots_dir = home.join("bots");
        if let Ok(bots) = fs::read_dir(&bots_dir) {
            for b in bots.flatten() {
                let sroot = b.path().join("sessions");
                if sroot.is_dir() {
                    collect_sessions_under(&sroot, &home.join("bot-workspace"), "bot", &mut seen, &mut out);
                }
            }
        }
        let sched_sessions = home.join("schedules/sessions");
        if let Ok(jobs) = fs::read_dir(&sched_sessions) {
            for job_dir in jobs.flatten() {
                if job_dir.path().is_dir() {
                    collect_sessions_under(&job_dir.path(), home, "schedule", &mut seen, &mut out);
                }
            }
        }
    }

    for ws in &workspaces {
        let kind = if ws
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n == "personal")
        {
            "muse"
        } else {
            "chat"
        };
        collect_sessions_under(&ws.join(".ziagent/sessions"), ws, kind, &mut seen, &mut out);
        let proj_bots = ws.join(".ziagent/bots");
        if let Ok(bots) = fs::read_dir(&proj_bots) {
            for b in bots.flatten() {
                let sroot = b.path().join("sessions");
                if sroot.is_dir() {
                    collect_sessions_under(&sroot, ws, "bot", &mut seen, &mut out);
                }
            }
        }
    }
    out
}

pub(super) fn resolve_agent_model_timeline(
    logs_dir: &Path,
    agent_id: &str,
) -> Vec<(u64, String, String, String)> {
    // Returns sorted (t_ms, model_name, catalog_id, protocol)
    let path = logs_dir.join(format!("{agent_id}.jsonl"));
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    let finder_model = Finder::new(b"\"ziagent::model\"");
    let finder_origin = Finder::new(b"\"origin\"");
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut points = Vec::new();
    let mut current_catalog = String::new();
    while reader.read_until(b'\n', &mut line).unwrap_or(0) > 0 {
        let has_model = finder_model.find(&line).is_some();
        let has_origin = finder_origin.find(&line).is_some();
        if has_model || has_origin {
            if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&line) {
                let t = val["t"].as_u64().unwrap_or(0);
                if has_model
                    && val["type"].as_str() == Some("state")
                    && val["key"].as_str() == Some("ziagent::model")
                    && let Some(raw) = val["value"].as_str()
                {
                    let cid = raw.strip_prefix("configured/").unwrap_or(raw).to_owned();
                    current_catalog = cid.clone();
                    points.push((t, cid.clone(), cid, String::new()));
                } else if has_origin
                    && val["type"].as_str() == Some("push")
                    && let Some(entries) = val["entries"].as_array()
                {
                    for entry in entries {
                        let origin = &entry["message"]["origin"];
                        if let Some(m) = origin["model"].as_str().filter(|s| !s.is_empty()) {
                            let api = origin["api"].as_str().unwrap_or("").to_owned();
                            let prov = origin["provider"].as_str().unwrap_or("").to_owned();
                            let cid = if !prov.is_empty() && prov != "configured" {
                                prov
                            } else if !current_catalog.is_empty() {
                                current_catalog.clone()
                            } else {
                                m.to_owned()
                            };
                            points.push((t, m.to_owned(), cid, api));
                        }
                    }
                }
            }
        }
        line.clear();
    }
    points.sort_by_key(|p| p.0);
    points
}

pub(super) fn lookup_timeline_model(
    timeline: &[(u64, String, String, String)],
    t: u64,
) -> (String, String, String) {
    if timeline.is_empty() {
        return ("unknown".into(), String::new(), String::new());
    }
    let idx = timeline.partition_point(|p| p.0 <= t);
    let picked = if idx > 0 {
        &timeline[idx - 1]
    } else {
        &timeline[0]
    };
    (picked.1.clone(), picked.2.clone(), picked.3.clone())
}

pub(super) fn scan_session_incremental(
    disc: &DiscoveredSession,
    cached: Option<CachedSessionUsage>,
) -> Option<CachedSessionUsage> {
    let session_jsonl = disc.session_dir.join("logs/session.jsonl");
    let meta = fs::metadata(&session_jsonl).ok()?;
    let file_len = meta.len();
    let modified_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let mut entry = cached.unwrap_or_else(|| CachedSessionUsage {
        session_dir: strip_win_unc(&disc.session_dir),
        session_id: String::new(),
        name: disc.name.clone(),
        title: String::new(),
        workspace: strip_win_unc(&disc.workspace),
        kind: disc.kind.to_owned(),
        file_len: 0,
        modified_ms: 0,
        scanned_offset: 0,
        last_active_ms: 0,
        buckets: Vec::new(),
    });
    entry.name = disc.name.clone();
    entry.workspace = strip_win_unc(&disc.workspace);
    entry.kind = disc.kind.to_owned();

    if entry.file_len == file_len
        && entry.modified_ms == modified_ms
        && entry.scanned_offset == file_len
        && !entry.session_id.is_empty()
    {
        return Some(entry);
    }

    if file_len < entry.scanned_offset {
        entry.scanned_offset = 0;
        entry.buckets.clear();
        entry.last_active_ms = 0;
        entry.title.clear();
    }

    let mut file = File::open(&session_jsonl).ok()?;
    if entry.scanned_offset > 0 && file.seek(SeekFrom::Start(entry.scanned_offset)).is_err() {
        entry.scanned_offset = 0;
        entry.buckets.clear();
        let _ = file.seek(SeekFrom::Start(0));
    }

    let finder_settled = Finder::new(b"\"operation.settled\"");
    let finder_identity = Finder::new(b"\"ziagent.session_identity\"");
    let finder_run_started = Finder::new(b"\"run.started\"");

    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut pos = entry.scanned_offset;
    let mut bucket_map: HashMap<(String, String, String, String), DayModelBucket> = entry
        .buckets
        .drain(..)
        .map(|b| {
            let k = (
                b.date.clone(),
                b.model.clone(),
                b.catalog_id.clone(),
                b.protocol.clone(),
            );
            (k, b)
        })
        .collect();
    let mut agent_timelines: HashMap<String, Vec<(u64, String, String, String)>> = HashMap::new();
    let logs_dir = disc.session_dir.join("logs");

    while let Ok(n) = reader.read_until(b'\n', &mut line) {
        if n == 0 || line.last() != Some(&b'\n') {
            break;
        }
        pos = pos.saturating_add(n as u64);
        let interesting = finder_settled.find(&line).is_some()
            || (entry.session_id.is_empty() && finder_identity.find(&line).is_some())
            || (entry.title.is_empty() && finder_run_started.find(&line).is_some());
        if interesting && let Ok(parsed) = serde_json::from_slice::<SlimLine<'_>>(&line) {
            if parsed.kind == "state"
                && parsed.key == Some("ziagent.session_identity")
                && let Some(id) = parsed.value.as_ref().and_then(|v| v["id"].as_str())
            {
                entry.session_id = id.to_owned();
            } else if parsed.kind == "event"
                && let Some(ev) = parsed.event
            {
                if entry.session_id.is_empty() && !ev.session_id.is_empty() {
                    entry.session_id = ev.session_id.clone();
                }
                if ev.kind == "run.started"
                    && entry.title.is_empty()
                    && let Some(t) = ev.payload["title"].as_str()
                {
                    let trimmed = t.trim();
                    if !trimmed.is_empty() {
                        entry.title = trimmed.to_owned();
                    }
                } else if ev.kind == "operation.settled"
                    && ev.payload["family"].as_str() == Some("completion")
                {
                    let ts = ev.payload["finished_ms"]
                        .as_u64()
                        .or(Some(ev.timestamp_ms))
                        .unwrap_or(parsed.t);
                    entry.last_active_ms = entry.last_active_ms.max(ts);
                    let date = local_parts_from_ms(ts).ymd();

                    let raw_model = ev.payload["model"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let raw_catalog = ev.payload["catalog_id"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let raw_proto = ev.payload["protocol"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);

                    let (model, catalog_id, protocol) = match raw_model {
                        Some(m) => (
                            m.clone(),
                            raw_catalog.unwrap_or_else(|| m.clone()),
                            raw_proto.unwrap_or_default(),
                        ),
                        None => {
                            let aid = ev.agent_id.as_deref().unwrap_or("");
                            if !aid.is_empty() {
                                let tl = agent_timelines
                                    .entry(aid.to_owned())
                                    .or_insert_with(|| resolve_agent_model_timeline(&logs_dir, aid));
                                lookup_timeline_model(tl, ts)
                            } else {
                                ("unknown".into(), String::new(), String::new())
                            }
                        }
                    };

                    let status = ev.payload["status"].as_str().unwrap_or("succeeded");
                    let is_err = status == "failed";
                    let u = &ev.payload["usage"];
                    let inp = u["input_tokens"].as_u64().unwrap_or(0);
                    let cached_in = u["cached_input_tokens"].as_u64().unwrap_or(0);
                    let cache_create = u["cache_creation_input_tokens"].as_u64().unwrap_or(0);
                    let outp = u["output_tokens"].as_u64().unwrap_or(0);
                    let reason = u["reasoning_tokens"].as_u64().unwrap_or(0);
                    let total = u["total_tokens"]
                        .as_u64()
                        .unwrap_or_else(|| inp.saturating_add(outp));

                    let started = ev.payload["started_ms"].as_u64();
                    let finished = ev.payload["finished_ms"].as_u64();
                    let first_item = ev.payload["first_item_ms"].as_u64();
                    let ttft = started.zip(first_item).map(|(s, f)| f.saturating_sub(s));
                    let lat = started.zip(finished).map(|(s, f)| f.saturating_sub(s));

                    let bkey = (date.clone(), model.clone(), catalog_id.clone(), protocol.clone());
                    let b = bucket_map.entry(bkey).or_insert_with(|| DayModelBucket {
                        date,
                        model,
                        catalog_id,
                        protocol,
                        ..Default::default()
                    });
                    b.calls = b.calls.saturating_add(1);
                    if is_err {
                        b.error_calls = b.error_calls.saturating_add(1);
                    }
                    b.input_tokens = b.input_tokens.saturating_add(inp);
                    b.cached_tokens = b.cached_tokens.saturating_add(cached_in);
                    b.cache_creation_tokens = b.cache_creation_tokens.saturating_add(cache_create);
                    b.output_tokens = b.output_tokens.saturating_add(outp);
                    b.reasoning_tokens = b.reasoning_tokens.saturating_add(reason);
                    b.total_tokens = b.total_tokens.saturating_add(total);
                    if let Some(ms) = ttft {
                        b.ttft_sum_ms = b.ttft_sum_ms.saturating_add(ms);
                        b.ttft_count = b.ttft_count.saturating_add(1);
                    }
                    if let Some(ms) = lat {
                        b.latency_sum_ms = b.latency_sum_ms.saturating_add(ms);
                        b.latency_count = b.latency_count.saturating_add(1);
                    }
                }
            }
        }
        line.clear();
    }

    if entry.session_id.is_empty() {
        entry.session_id = disc.name.clone();
    }
    if (entry.title.is_empty() || entry.last_active_ms == 0)
        && let Some(meta_info) = crate::saved_session_meta(&disc.session_dir)
    {
        if !meta_info.title.is_empty() {
            entry.title = meta_info.title;
        }
        if entry.last_active_ms == 0 {
            entry.last_active_ms = meta_info.updated_ms;
        }
    }
    if entry.last_active_ms == 0 {
        entry.last_active_ms = modified_ms;
    }

    entry.buckets = bucket_map.into_values().collect();
    entry.file_len = file_len;
    entry.modified_ms = modified_ms;
    entry.scanned_offset = pos;
    Some(entry)
}

// ---------- 对外查询与报表 DTO ----------
