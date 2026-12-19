//! 读取安装器生成的版本目录并在缺失或过期时按需运行时探测本机组件与 desktop CLI；不在模型请求中安装依赖或修改用户配置。
use crate::capabilities::{
    Capabilities, CapabilityDescriptor, CapabilityPackage, CapabilityProvider,
};
use futures::future::{BoxFuture, join_all};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, SystemTime},
};
use tokio::process::Command;

#[derive(Deserialize)]
struct Catalog {
    schema_version: u32,
    #[serde(default)]
    methods: BTreeMap<String, Method>,
    #[serde(default)]
    components: Value,
}

#[derive(Deserialize)]
struct Method {
    description: String,
    source: String,
    version: String,
    content: Value,
}

struct MethodProvider {
    content: Value,
    error: Option<String>,
}

impl CapabilityProvider for MethodProvider {
    fn unavailable_reason(&self) -> Option<String> {
        self.error.clone()
    }
    fn load(&self) -> BoxFuture<'static, Result<CapabilityPackage, String>> {
        let (content, error) = (self.content.clone(), self.error.clone());
        Box::pin(async move {
            if let Some(error) = error {
                return Err(error);
            }
            Ok(CapabilityPackage {
                tools: vec![],
                content: Some(content),
                session: None,
            })
        })
    }
}

struct ComponentsProvider {
    active_json: PathBuf,
}

impl CapabilityProvider for ComponentsProvider {
    fn load(&self) -> BoxFuture<'static, Result<CapabilityPackage, String>> {
        let active_json = self.active_json.clone();
        Box::pin(async move {
            let mut components = BTreeMap::<String, Value>::new();
            let mut from_catalog = false;
            if active_json.is_file()
                && let Ok(bytes) = tokio::fs::read(&active_json).await
                && let Ok(catalog) = serde_json::from_slice::<Catalog>(&bytes)
                && catalog.schema_version == 1
                && let Some(map) = catalog.components.as_object()
            {
                from_catalog = true;
                for (name, val) in map {
                    let recorded_ok = val["available"] == true
                        && val["path"].as_str().is_some_and(|p| Path::new(p).is_file());
                    if recorded_ok {
                        components.insert(name.clone(), val.clone());
                    }
                }
            }

            let probe_specs: [(&str, &[&str]); 10] = [
                ("git", &["--version"]),
                ("rg", &["--version"]),
                ("ast-grep", &["--version"]),
                ("python", &["--version"]),
                ("ffmpeg", &["-version"]),
                ("ffprobe", &["-version"]),
                ("7z", &["i"]),
                ("pwsh", &["--version"]),
                ("soffice", &["--version"]),
                ("agent-desktop", &["--version"]),
            ];
            let missing: Vec<(&str, &[&str])> = probe_specs
                .into_iter()
                .filter(|(name, _)| !components.contains_key(*name))
                .collect();
            let probed = join_all(
                missing
                    .into_iter()
                    .map(|(name, args)| probe_component(name, args)),
            )
            .await;
            for (name, record) in probed {
                components.insert(name, record);
            }

            Ok(CapabilityPackage {
                tools: vec![],
                content: Some(json!({
                    "version": "1",
                    "method": {
                        "source": if from_catalog { "active_json_and_runtime_probe" } else { "runtime_probe" },
                        "components": components,
                        "instructions": "Invoke available=true paths via `bash`. When active.json is absent, runtime probes PATH directly; report unavailable tools honestly without fabricating paths."
                    }
                })),
                session: None,
            })
        })
    }
}

struct DesktopSkillProvider {
    instructions: Value,
}

impl CapabilityProvider for DesktopSkillProvider {
    fn load(&self) -> BoxFuture<'static, Result<CapabilityPackage, String>> {
        let instructions = self.instructions.clone();
        Box::pin(async move {
            let (path, version) = resolve_agent_desktop().await?;
            Ok(CapabilityPackage {
                tools: vec![],
                content: Some(json!({
                    "version": "1",
                    "available": true,
                    "executable": path,
                    "cli_version": version,
                    "instructions": instructions,
                })),
                session: None,
            })
        })
    }
}

async fn resolve_agent_desktop() -> Result<(PathBuf, String), String> {
    let explicit = std::env::var_os("ZIAGENT_AGENT_DESKTOP").map(PathBuf::from);
    resolve_agent_desktop_from(explicit.as_deref()).await
}

pub(crate) async fn resolve_agent_desktop_from(
    explicit: Option<&Path>,
) -> Result<(PathBuf, String), String> {
    if let Some(path) = explicit {
        if path.is_file()
            && let Some(ver) = probe_version(path, &["--version"]).await
        {
            return Ok((path.to_path_buf(), ver));
        }
        return Err("ZIAGENT_AGENT_DESKTOP must point to an executable agent-desktop responding to --version".into());
    }
    if let Some(path) = find_on_path("agent-desktop")
        && let Some(ver) = probe_version(&path, &["--version"]).await
    {
        return Ok((path, ver));
    }
    Err("agent-desktop CLI not found on PATH; install agent-desktop or set ZIAGENT_AGENT_DESKTOP".into())
}

async fn probe_component(name: &str, args: &[&str]) -> (String, Value) {
    if name.eq_ignore_ascii_case("pwsh")
        && let Ok(spec) = ziagent_tools::shell::resolve_shell(Some("pwsh"))
    {
        let path = PathBuf::from(&spec.program);
        if let Some(version) = probe_version(&path, args).await {
            return (
                name.to_owned(),
                json!({
                    "available": true,
                    "path": path,
                    "version": version,
                    "source": "runtime_probe"
                }),
            );
        }
    }
    let found = find_on_path(name)
        .or_else(|| (name == "ast-grep").then(|| find_on_path("sg")).flatten());
    let Some(path) = found else {
        return (name.to_owned(), json!({"available": false}));
    };
    match probe_version(&path, args).await {
        Some(version) => (
            name.to_owned(),
            json!({
                "available": true,
                "path": path,
                "version": version,
                "source": "runtime_probe"
            }),
        ),
        None => (
            name.to_owned(),
            json!({
                "available": false,
                "path": path,
                "error": "version probe timed out or exited non-zero"
            }),
        ),
    }
}

fn find_on_path(bin: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let candidates: Vec<String> = if cfg!(windows) {
        let lower = bin.to_ascii_lowercase();
        if lower.ends_with(".exe") || lower.ends_with(".cmd") || lower.ends_with(".bat") {
            vec![bin.to_owned()]
        } else {
            vec![
                format!("{bin}.exe"),
                format!("{bin}.cmd"),
                format!("{bin}.bat"),
                bin.to_owned(),
            ]
        }
    } else {
        vec![bin.to_owned()]
    };
    for dir in std::env::split_paths(&path_var) {
        for name in &candidates {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

async fn probe_version(path: &Path, args: &[&str]) -> Option<String> {
    let command = ziagent_tools::process::Launcher::default().command(path);
    let output = tokio::time::timeout(
        Duration::from_secs(3),
        Command::from(command)
            .args(args)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let first = stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("ok");
    Some(first.chars().take(160).collect())
}

pub(crate) fn home() -> PathBuf {
    if let Some(path) = std::env::var_os("ZIAGENT_CAPABILITIES_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(path);
    }
    ziagent_core::paths::ziagent_home_dir()
        .unwrap_or_default()
        .join("capabilities")
}

const DESKTOP_UI_SKILL_SPEC: &str = "# ZiAgent Desktop Rich Visual Components\nRich visual rendering is currently disabled; output structured content using standard Markdown and LaTeX.";

struct BuiltinPkgEntry {
    entry_name: String,
    description: String,
    source: String,
    method: Value,
    provider: Arc<dyn CapabilityProvider>,
}

struct BuiltinManifest {
    packages: Vec<BuiltinPkgEntry>,
    builtin_names: BTreeSet<String>,
    by_short: BTreeMap<String, usize>,
    desktop_ui_provider: Arc<dyn CapabilityProvider>,
}

static BUILTIN_MANIFEST: OnceLock<Result<BuiltinManifest, String>> = OnceLock::new();

fn builtin_manifest() -> Result<&'static BuiltinManifest, String> {
    BUILTIN_MANIFEST
        .get_or_init(|| {
            let manifest: Value =
                serde_json::from_str(include_str!("../../../scripts/capabilities.json"))
                    .map_err(|e| e.to_string())?;
            let pkgs_obj = manifest["packages"]
                .as_object()
                .ok_or("invalid builtin capability manifest")?;
            let mut packages = Vec::with_capacity(pkgs_obj.len());
            let mut builtin_names = BTreeSet::new();
            let mut by_short = BTreeMap::new();
            for (name, spec) in pkgs_obj {
                let entry_name = format!("skill:{name}");
                let is_builtin = spec["builtin"] == true;
                if is_builtin {
                    builtin_names.insert(entry_name.clone());
                }
                let description: String = spec["description"].as_str().unwrap_or_default().into();
                let source: String = spec["source"].as_str().unwrap_or_default().into();
                let method = spec["method"].clone();
                let provider: Arc<dyn CapabilityProvider> = if name == "desktop" {
                    Arc::new(DesktopSkillProvider {
                        instructions: method.clone(),
                    })
                } else {
                    Arc::new(MethodProvider {
                        content: if is_builtin {
                            json!({"instructions": method, "version": "1"})
                        } else {
                            Value::Null
                        },
                        error: if is_builtin {
                            None
                        } else {
                            Some(format!(
                                "Capability not installed; run `python scripts/install-capabilities.py {name}` and restart ZiAgent."
                            ))
                        },
                    })
                };
                let idx = packages.len();
                by_short.insert(name.clone(), idx);
                packages.push(BuiltinPkgEntry {
                    entry_name,
                    description,
                    source,
                    method,
                    provider,
                });
            }
            let desktop_ui_provider: Arc<dyn CapabilityProvider> = Arc::new(MethodProvider {
                content: json!({
                    "version": "1",
                    "instructions": DESKTOP_UI_SKILL_SPEC,
                }),
                error: None,
            });
            Ok(BuiltinManifest {
                packages,
                builtin_names,
                by_short,
                desktop_ui_provider,
            })
        })
        .as_ref()
        .map_err(Clone::clone)
}

#[derive(Clone)]
struct CachedActiveEntry {
    name: String,
    description: String,
    source: String,
    python_path: Option<PathBuf>,
    provider_ok: Arc<MethodProvider>,
}

struct CachedActiveCatalog {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
    entries: Vec<CachedActiveEntry>,
}

static ACTIVE_CATALOG_CACHE: OnceLock<Mutex<Option<CachedActiveCatalog>>> = OnceLock::new();

fn load_active_entries(
    path: &Path,
    manifest: &BuiltinManifest,
) -> Result<Vec<CachedActiveEntry>, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let modified = meta.modified().ok();
    let len = meta.len();
    let cache = ACTIVE_CATALOG_CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = guard.as_ref()
            && hit.path == path
            && hit.modified == modified
            && hit.len == len
        {
            return Ok(hit.entries.clone());
        }
    }

    let catalog: Catalog = serde_json::from_slice(
        &std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?,
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;
    if catalog.schema_version != 1 {
        return Err("incompatible capability catalog schema version; keep original and reinstall".into());
    }
    let mut entries = Vec::with_capacity(catalog.methods.len());
    for (name, mut method) in catalog.methods {
        if name == "skill:components" || manifest.builtin_names.contains(&name) {
            continue;
        }
        if let Some(short) = name.strip_prefix("skill:")
            && let Some(&idx) = manifest.by_short.get(short)
        {
            let pkg = &manifest.packages[idx];
            if !pkg.description.is_empty() {
                method.description = pkg.description.clone();
            }
            if let Some(obj) = method.content.as_object_mut()
                && !pkg.method.is_null()
            {
                obj.insert("instructions".into(), pkg.method.clone());
            }
        }
        let python_path = method
            .content
            .get("python")
            .and_then(Value::as_str)
            .map(PathBuf::from);
        let provider_ok = Arc::new(MethodProvider {
            content: json!({"version": method.version, "method": method.content}),
            error: None,
        });
        entries.push(CachedActiveEntry {
            name,
            description: method.description,
            source: method.source,
            python_path,
            provider_ok,
        });
    }
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(CachedActiveCatalog {
        path: path.to_path_buf(),
        modified,
        len,
        entries: entries.clone(),
    });
    Ok(entries)
}

pub(crate) fn register(caps: &mut Capabilities) -> Result<(), String> {
    let path = home().join("active.json");
    let manifest = builtin_manifest()?;
    for pkg in &manifest.packages {
        caps.register(
            CapabilityDescriptor {
                name: pkg.entry_name.clone(),
                kind: "skill".into(),
                description: pkg.description.clone(),
                source: pkg.source.clone(),
            },
            Arc::clone(&pkg.provider),
        )?;
    }

    let has_active = path.is_file();
    let components_source = if has_active {
        path.display().to_string()
    } else {
        "runtime_probe".into()
    };
    caps.register(
        CapabilityDescriptor {
            name: "skill:components".into(),
            kind: "skill".into(),
            description: "Paths, versions, and availability for local git, rg, ast-grep, python, ffmpeg, agent-desktop, etc. (probes PATH if active.json is absent).".into(),
            source: components_source,
        },
        Arc::new(ComponentsProvider { active_json: path.clone() }),
    )?;

    caps.register(
        CapabilityDescriptor {
            name: "skill:desktop_ui".into(),
            kind: "skill".into(),
            description: "Desktop rich visual component capability placeholder (disabled by default).".into(),
            source: "builtin:desktop_ui".into(),
        },
        Arc::clone(&manifest.desktop_ui_provider),
    )?;

    if !has_active {
        return Ok(());
    }
    for entry in load_active_entries(&path, manifest)? {
        let missing_py = entry
            .python_path
            .as_deref()
            .is_some_and(|p| !p.is_file());
        let provider: Arc<dyn CapabilityProvider> = if missing_py {
            Arc::new(MethodProvider {
                content: entry.provider_ok.content.clone(),
                error: Some(
                    "capability Python interpreter missing; rerun scripts/install-capabilities.py without fabricating paths"
                        .to_owned(),
                ),
            })
        } else {
            entry.provider_ok
        };
        caps.remove_builtin(&entry.name);
        caps.register(
            CapabilityDescriptor {
                name: entry.name,
                kind: "skill".into(),
                description: entry.description,
                source: entry.source,
            },
            provider,
        )?;
    }
    Ok(())
}
