//! ZiAgent L2 纯领域扩展引擎（零 Runtime 循环耦合）：
//! - `html_markdown`：HTML → Markdown 清洗与链接/实体提取；
//! - `web_tools`：带 SSRF 防护的 `web_search` / `web_fetch` / `arxiv_search` 工具实现；
//! - `rich_results`：工具输出统一文本与附件投影；
//! - `session_meta`：离线会话元数据（标题/时间戳/ID）与侧车缓存；
//! - `usage`：全工作区模型用量增量索引、单价规则与本地日历辅助；
//! - `trace`：离线会话执行轨迹诊断与格式化；
//! - `evolution`：三层自进化效用账本（UtilityLedger / DoppelVet / Skill++ / REM / CompiledPtcSkill）。
pub mod evolution;
pub mod html_markdown;
pub mod rich_results;
pub mod session_meta;
pub mod trace;
pub mod usage;
pub mod web_tools;

pub use session_meta::{SavedSessionMeta, saved_session_meta, saved_session_modified};
