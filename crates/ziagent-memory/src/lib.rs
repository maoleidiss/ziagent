#![cfg_attr(
    test,
    allow(
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic,
        clippy::unwrap_used,
        clippy::unreachable
    )
)]

mod artifacts;
mod blobs;
mod clear_outputs;
mod compaction;
#[cfg(test)]
mod session_store_tests;
#[cfg(feature = "fs")]
mod dir;
mod events;
mod fork;
mod format;
mod listing;
mod meta;
#[cfg(feature = "fs")]
mod project;
#[cfg(feature = "fs")]
mod user_profile;
pub mod recent;
mod rewrite;
mod saved;
mod session;
mod store;
mod tokens;
mod tool_summary;
mod writer;

pub use artifacts::{artifact_ref_for_sha, put_artifact, read_artifact};
pub use blobs::BLOBS;
pub use compaction::{
    AFTER_OVERFLOW, COMPACTED, ClearPlan, ClearToolOutputs, Cleared, CompactReason, Compacted,
    CompactionPolicy, NearWindow, Summarized, Summarizer, SummaryCut, SummaryError, SummaryLimits,
    SummaryPlan, SummaryPrompts, SummaryState, TrackArgument, TrackedSet, Uncompacted, UndoError,
    apply_summary, estimate_tokens, is_output_notes, split_turn_at,
    summarized_in_log, summarized_prefix, summary_author, summary_state, undo_summary,
};
#[cfg(feature = "fs")]
pub use dir::{DirFiles, DirStore, dedupe_blob_dir, gc_session_dir};
pub use events::{command_receipt, read_events};
pub use format::{FORMAT, LogRewrite, Repair, SESSION, SessionError, Stamp};
pub use listing::read_conversation;
pub use meta::{META, SessionMeta, excerpt, title_of};
#[cfg(feature = "fs")]
pub use project::{MemoryDraft, MemoryRecord, ProjectMemory};
#[cfg(feature = "fs")]
pub use user_profile::{
    MemoryBucket, UserMemory, UserMemoryDraft, UserMemoryRecord, bm25_rank, tokenize_bilingual,
};
pub use rewrite::{
    Messages, Place, Rewrite, Rewritten, RewrittenLog, Strings, collect_garbage, map_strings, rewrite,
    rewrite_file,
};
pub use saved::{CURRENT, MODEL, TITLE};
pub use session::{
    LogRecord, SavedAgent, Session, Unreadable, as_of, history, load, load_async, save, save_async,
};
pub use store::{
    AsyncStore, Files, LogWriteError, MAX_NEW_LOG_NAME, MemoryStore, PLUGINS, PluginFiles, Store,
    check_log_name, check_name, check_new_log_name, same_log_name,
};
pub use tokens::{
    ATTACHMENT_TOKENS, Anchor, HeuristicTokenCounter, Prepared, RequestStart, fits,
    next_request_tokens, output_room, request_estimate,
};
pub use tool_summary::{is_recall_self_call, summarize_tool_call, summarize_tool_call_parts};
pub use writer::Writer;
