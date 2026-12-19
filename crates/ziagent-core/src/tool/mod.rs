pub mod context;
pub mod contextual;
#[cfg(test)]
pub(crate) mod decode;
#[cfg(not(test))]
mod decode;
mod facts;
pub mod feedback;
mod footprint;
mod output;
mod result;
pub mod schema;
pub mod validate;
pub use context::{
    ContextValue, PublishedContext, ToolContext, ToolContextError, ToolEventEmitter,
    ToolResultContext, YieldSignal,
};
pub use contextual::{DynamicTool, Tool, tool_definition, tool_name};
pub use decode::{decode_args, intent_summary_of, normalize_tool_args_in_place};
pub use facts::{
    ChangeKind, ContentHash, ExitStatus, FileChange, FileRead, FileState, FilesChanged, FilesRead,
    Hunk, HunkLine, KeptEnd, Lines, LinesShown, MachineValue, OutputCut, UiMetadata, content_hash,
};
pub use footprint::{Scope, Touches};
pub use output::{IntoToolOutput, ToolOutput};
pub use result::{ToolErrorKind, ToolExecutionError, ToolResult};
pub use schema::{args_schema, inject_intent_summary_schema, INTENT_SUMMARY_FIELD};
