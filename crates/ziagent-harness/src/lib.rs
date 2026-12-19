use std::path::{Path, PathBuf};
use std::sync::Arc;

use ziagent_core::catalog::Connector;
use ziagent_core::conversation::{RequestId, StopCause};
use ziagent_memory::{DirStore, Session, SessionError};
use ziagent_runtime::prelude::*;
use ziagent_runtime::session_log::SessionLog;

pub mod activity;
pub mod agent_comms;
pub mod agents;
mod bot_evolve;
mod builtin_capabilities;
pub mod capabilities;
mod checkpoints;
mod code_nav;
pub mod command_service;
pub mod compaction;
mod desktop_preview;
mod desktop_screenshot;
pub mod entrypoint;
mod evidence;
pub mod evolution;
mod evolution_bench;
mod evolution_observer;
mod extensions;
pub mod group_collab;
mod image_gen;
pub mod live;
mod native_tools;
pub mod im_tool;
pub mod peer_mesh_tool;
pub mod personal_companion;
mod probe;
pub mod plan;
mod project_memory;
pub mod prompts;
pub mod quality;
pub mod questions;
mod script_directives;
mod script_engine;
pub mod scripts;
pub mod self_wake;
mod session;
pub mod strategies;
pub mod todo;
pub mod user_hooks;
mod vcs_tool;
mod web_tools;

pub use desktop_preview::PreviewDirective;
pub use project_memory::{list_active_project_memory, list_global_user_memory};
pub use ziagent_memory::{dedupe_blob_dir, gc_session_dir};
pub use session::{SavedSessionMeta, fork_session_to_dir, saved_session_meta, saved_session_modified};
pub use ziagent_core::execution;
pub use ziagent_core::telemetry::diagnostic;
pub use ziagent_harness_ext::{html_markdown, rich_results, trace, usage};
pub use web_tools::clear_web_fetch_cache;
pub use ziagent_tools::JobView;
pub use ziagent_tools::shell::{ShellEnvironment, ShellKind, ShellSpec};

#[derive(Clone, Debug)]
pub struct HarnessConfig {
    pub workspace: PathBuf,
    pub session_dir: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum HarnessError {
    #[error("无法打开工作目录：{0}")]
    Workspace(#[from] std::io::Error),
    #[error("无法读取会话：{0}")]
    Session(#[from] SessionError),
    #[error("会话保存失败，已停止运行：{0}")]
    Persistence(String),
    #[error("{0}")]
    Agent(String),
    #[error("请先为此 Agent 选择已接入的模型")]
    NoModel,
    #[error("消息不能为空")]
    EmptyMessage,
    #[error("Harness 已关闭")]
    Closed,
    #[error("上一轮仍在执行；请等待结束或取消后再发送")]
    Busy,
    #[error("模型接入失败：{0}")]
    Model(String),
    #[error("执行请求失败：{0}")]
    Execution(#[from] ziagent_core::error::ErrorReport),
}

impl HarnessError {
    pub fn failure(&self) -> ziagent_core::execution::Failure {
        use ziagent_core::error::{ErrorKind, ErrorReport};
        let report = match self {
            Self::Execution(report) => report.clone(),
            Self::Persistence(why) => {
                ErrorReport::new(ErrorKind::Internal, why).with_code("persistence_failed")
            }
            Self::Busy => {
                ErrorReport::new(ErrorKind::Divergence, self.to_string())
            }
            Self::Workspace(error) if error.kind() == std::io::ErrorKind::NotFound => {
                ErrorReport::new(
                    ErrorKind::Tool(ziagent_core::tool::ToolErrorKind::NotFound),
                    self.to_string(),
                )
            }
            Self::Workspace(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                ErrorReport::new(ErrorKind::Denied, self.to_string())
            }
            Self::NoModel | Self::Agent(_) | Self::EmptyMessage | Self::Closed => {
                ErrorReport::new(ErrorKind::Request, self.to_string())
            }
            Self::Model(_) => ErrorReport::new(ErrorKind::Provider, self.to_string()),
            _ => ErrorReport::new(ErrorKind::Internal, self.to_string()),
        };
        ziagent_core::execution::Failure::from_report(&report, None)
    }
}

/// 唯一产品执行外壳：直接拥有纯异步 `Runtime`（完全 `Send`）。
pub struct Harness {
    rt: Runtime,
    workspace: PathBuf,
    closed: bool,
}

/// 默认产品是纯异步 Runtime + 一组显式扩展安装函数。
pub struct HarnessBuilder {
    rt: Runtime,
    config: HarnessConfig,
}

impl HarnessBuilder {
    pub fn new(mut config: HarnessConfig, connector: Connector) -> Result<Self, HarnessError> {
        config.workspace = std::fs::canonicalize(&config.workspace)?;
        if !config.workspace.is_dir() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotADirectory, "需要目录").into());
        }
        // 会话目录不再取独占租约：同一会话允许在多窗口/多分屏乃至跨进程同时打开，
        // 仅保证目录存在并规范化为绝对路径供后续存储使用。
        std::fs::create_dir_all(&config.session_dir)?;
        config.session_dir = std::fs::canonicalize(&config.session_dir)?;

        let mut rt = Runtime::new();
        #[cfg(test)]
        if tokio::runtime::Handle::try_current().is_err() {
            rt.set_tokio_handle(crate::test_utils::test_tokio_handle());
        }
        rt.store.register_saved_component::<live::ModelPreferences>(
            "ziagent_harness::live::ModelPreferences",
            ForkRule::Copy,
        );
        rt.store
            .register_saved_component::<live::ProjectContextSnapshot>(
                "ziagent_harness::live::ProjectContextSnapshot",
                ForkRule::Copy,
            );
        rt.store.register_saved_component::<live::SessionTitle>(
            "ziagent_harness::live::SessionTitle",
            ForkRule::Copy,
        );
        rt.store.register_saved_component::<live::SessionUsageTotals>(
            "ziagent_harness::live::SessionUsageTotals",
            ForkRule::Reset,
        );
        live::install_session_title(&mut rt);
        rt.hooks.on_review_outcome(live::track_generation_rate);
        rt.hooks.on_review_outcome(live::track_session_usage);
        rt.set_models(connector);
        rt.set_work_probe(strategies::work_probe);
        rt.store.insert_resource(extensions::RuntimePaths {
            workspace: config.workspace.clone(),
            session_dir: config.session_dir.clone(),
        });
        rt.store.init_resource::<extensions::RuntimeExtensions>();
        rt.store.init_resource::<entrypoint::EntrypointHost>();

        let dir_name = config
            .session_dir
            .file_name()
            .and_then(|s| s.to_str())
            .map(str::to_owned);
        let store = DirStore::open(&config.session_dir)?;
        open_session_with_id(&mut rt.store, Arc::new(store), dir_name.as_deref())?;
        Ok(Self { rt, config })
    }

    pub fn configure(mut self, install: impl FnOnce(&mut Runtime)) -> Self {
        install(&mut self.rt);
        self
    }

    pub fn default_extensions(self) -> Result<Self, HarnessError> {
        let capabilities = capabilities::Capabilities::open(&self.config.workspace)
            .map_err(HarnessError::Model)?;
        self.with_capabilities(capabilities)
    }

    fn with_capabilities(
        mut self,
        capabilities: capabilities::Capabilities,
    ) -> Result<Self, HarnessError> {
        let paths = self.rt.store.resource::<extensions::RuntimePaths>().clone();
        extensions::install_coding_tools(&mut self.rt, &paths)?;
        self.rt.store.insert_resource(capabilities);
        extensions::install_capabilities(&mut self.rt);
        extensions::install_agent_coordination(&mut self.rt);
        todo::install(&mut self.rt);
        scripts::install(&mut self.rt);
        questions::install(&mut self.rt);
        desktop_preview::install(&mut self.rt);
        compaction::install(&mut self.rt);
        strategies::install(&mut self.rt);
        quality::install(&mut self.rt);
        user_hooks::install(&mut self.rt);
        checkpoints::install(&mut self.rt);
        native_tools::install(&mut self.rt);
        evolution::install(&mut self.rt);
        Ok(self)
    }

    pub(crate) fn open_deferred(mut self) -> Result<Harness, HarnessError> {
        self.rt.finish_startup()?;
        if self.rt.live_agents().is_empty() {
            let sid = self.rt.store.resource::<SessionIdentity>().id.clone();
            let root = self
                .rt
                .spawn_agent(
                    Origin::Root,
                    AgentSpec {
                        id: Some(AgentId(sid.clone())),
                        ..AgentSpec::default()
                    },
                )
                .map_err(|e| HarnessError::Agent(e.to_string()))?;
            self.rt.store.insert(root, CacheKey(sid));
        }
        let mut harness = Harness {
            rt: self.rt,
            workspace: self.config.workspace,
            closed: false,
        };
        harness.check_persistence()?;
        Ok(harness)
    }

    pub fn open(self) -> Result<Harness, HarnessError> {
        let mut harness = self.open_deferred()?;
        harness.tick()?;
        Ok(harness)
    }
}

impl Harness {
    pub fn open(config: HarnessConfig, connector: Connector) -> Result<Self, HarnessError> {
        HarnessBuilder::new(config, connector)?
            .default_extensions()?
            .open()
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    pub fn agents(&self) -> Vec<(Entity, AgentId)> {
        let mut agents: Vec<_> = self
            .rt
            .live_agents()
            .iter()
            .filter_map(|&e| Some((e, self.rt.store.get::<AgentId>(e)?.clone())))
            .collect();
        agents.sort_by_key(|(entity, _)| self.rt.store.get::<SpawnedBy>(*entity).is_some());
        agents
    }

    pub fn rt(&self) -> &Runtime {
        &self.rt
    }

    pub fn rt_mut(&mut self) -> &mut Runtime {
        &mut self.rt
    }

    pub fn submit(&mut self, agent: Entity, text: &str) -> Result<(), HarnessError> {
        self.submit_parts(agent, vec![MessagePart::Text(text.into())])
    }

    pub fn submit_parts(
        &mut self,
        agent: Entity,
        parts: Vec<MessagePart>,
    ) -> Result<(), HarnessError> {
        self.deliver_parts(agent, parts, DeliveryMode::Queue, None, false)
    }

    pub(crate) fn deliver_parts(
        &mut self,
        agent: Entity,
        parts: Vec<MessagePart>,
        mode: DeliveryMode,
        delivery_id: Option<String>,
        allow_busy: bool,
    ) -> Result<(), HarnessError> {
        self.deliver_parts_with_modes(agent, parts, mode, delivery_id, allow_busy, Vec::new())
    }

    pub(crate) fn deliver_parts_with_modes(
        &mut self,
        agent: Entity,
        parts: Vec<MessagePart>,
        mode: DeliveryMode,
        delivery_id: Option<String>,
        allow_busy: bool,
        modes: Vec<String>,
    ) -> Result<(), HarnessError> {
        self.ensure_open()?;
        self.ensure_agent(agent)?;
        self.check_persistence()?;
        if parts
            .iter()
            .all(|part| matches!(part, MessagePart::Text(text) if text.trim().is_empty()))
        {
            return Err(HarnessError::EmptyMessage);
        }
        if self.rt.store.get::<Connection>(agent).is_none() {
            return Err(HarnessError::NoModel);
        }
        if !allow_busy && agents::busy_for(&self.rt, agent) {
            return Err(HarnessError::Busy);
        }
        if ziagent_runtime::execution::owner(&self.rt.store, agent).is_none() {
            let title = parts
                .iter()
                .rev()
                .find_map(|part| match part {
                    MessagePart::Text(text) => Some(text.as_str()),
                    _ => None,
                })
                .unwrap_or("附件任务");
            ziagent_runtime::execution::begin(&mut self.rt, agent, title)?;
        }
        let mut message = Incoming::new("", mode).literal();
        message.parts = parts;
        message.author.modes = modes;
        if let Some(id) = delivery_id {
            message.author.request = Some(RequestId(id.clone()));
            message.delivery_id = Some(id);
        }
        self.rt
            .deliver(agent, message)
            .map_err(HarnessError::Agent)?;
        self.tick()
    }

    pub fn cancel(&mut self, agent: Entity) -> Result<(), HarnessError> {
        self.ensure_open()?;
        self.ensure_agent(agent)?;
        self.rt.stop_agent(agent, StopCause::User, true);
        self.tick()
    }

    pub fn set_run_budget(
        &mut self,
        agent: Entity,
        budget: ziagent_core::execution::RunBudget,
    ) -> Result<(), HarnessError> {
        self.ensure_open()?;
        self.ensure_agent(agent)?;
        budget.validate()?;
        if agents::busy_for(&self.rt, agent) {
            return Err(HarnessError::Busy);
        }
        self.rt
            .store
            .insert(agent, ziagent_runtime::execution::RunPolicy(budget));
        self.tick()
    }

    /// 已持久化的公共事件；after 为独占游标，允许序号空隙。
    pub fn events(
        &self,
        after: Option<u64>,
        limit: usize,
    ) -> Result<ziagent_core::execution::EventPage, HarnessError> {
        let log = self.rt.store.resource::<SessionLog>();
        Ok(log.read_events(
            &self.rt.store.resource::<SessionIdentity>().id,
            after,
            limit,
        )?)
    }

    pub fn artifact(
        &self,
        reference: &ziagent_core::execution::ArtifactRef,
    ) -> Result<Vec<u8>, HarnessError> {
        let store = self
            .rt
            .store
            .resource::<ziagent_runtime::session_log::SessionStore>();
        Ok(ziagent_memory::read_artifact(&*store.0, reference)?)
    }

    pub fn tick(&mut self) -> Result<(), HarnessError> {
        self.ensure_open()?;
        self.rt.step()?;
        self.check_persistence()
    }

    /// 纯事件驱动等待下一个异步事件并推进一步（供 `ziagent-server` 零轮询使用）。
    pub async fn wait_and_tick(&mut self) -> Result<(), HarnessError> {
        self.ensure_open()?;
        self.rt.wait_and_step().await?;
        self.check_persistence()
    }

    pub fn flush(&mut self) -> Result<(), HarnessError> {
        self.ensure_open()?;
        ziagent_runtime::session_log::flush_session(&mut self.rt.store)?;
        self.check_persistence()
    }

    pub fn shutdown(&mut self) -> Result<(), HarnessError> {
        if self.closed {
            return Ok(());
        }
        let _ = self.rt.shutdown();
        self.closed = true;
        let result = self.check_persistence();
        result
    }

    pub fn shutdown_for_restart(&mut self) -> Result<(), HarnessError> {
        if self.closed {
            return Ok(());
        }
        let _ = self.rt.shutdown_for_restart();
        self.closed = true;
        let result = self.check_persistence();
        result
    }

    fn check_persistence(&mut self) -> Result<(), HarnessError> {
        let failure = self.rt.store.resource::<SessionLog>().failure();
        if let Some(failure) = failure {
            let _ = self.rt.shutdown();
            self.closed = true;
            return Err(HarnessError::Persistence(failure));
        }
        Ok(())
    }

    fn ensure_open(&self) -> Result<(), HarnessError> {
        if self.closed {
            Err(HarnessError::Closed)
        } else {
            Ok(())
        }
    }

    fn ensure_agent(&self, agent: Entity) -> Result<(), HarnessError> {
        if self.rt.store.has::<Agent>(agent) {
            Ok(())
        } else {
            Err(HarnessError::Agent(format!("找不到 Agent：{agent:?}")))
        }
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

pub fn read_session(dir: impl Into<PathBuf>) -> Result<Session, SessionError> {
    Session::read(&DirStore::open(dir)?)
}

#[cfg(test)]
mod prefix_contract_tests;
#[cfg(test)]
pub(crate) mod test_utils;
