use std::io::ErrorKind;
use std::path::Path;

use schemars::JsonSchema;
use serde::Deserialize;
use ziagent_core::completion::ToolAnnotations;
use ziagent_core::tool::{
    ChangeKind, FileChange, FilesChanged, Scope, Tool, ToolContext, ToolExecutionError, Touches,
    args_schema,
};

use crate::fs::{Previous, io_error};
use crate::images::is_image_path;
use crate::workspace::Root;
use crate::workspace::{Contents, Workspace};
use crate::{MAX_FILE_BYTES, Seen, blocking, dispatch_scope};

#[derive(Clone, Debug, Default)]
pub struct Write {
    pub root: Root,

    pub seen: Seen,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WriteArgs {
    pub path: String,

    pub content: String,
}

impl WriteArgs {
    pub fn new(path: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            content: content.into(),
        }
    }
}

impl Tool for Write {
    const NAME: &'static str = "write";
    type Args = WriteArgs;
    type Output = String;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Create or overwrite a file (auto-creates parent directories). Example: {path:'src/new.rs', content:'...'} returns 'Created/Replaced <path> (N lines, B B, sha256:8hex)'. Read existing files first — overwriting a file you have not read (or that changed since) is rejected with instructions; use edit for partial changes. Safe to batch writes to different files in the same turn.".to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<WriteArgs>()
    }

    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default()
            .with_destructive(true)
            .with_idempotent(true)
            .with_open_world(false)
    }

    fn footprint(&self, args: &WriteArgs) -> Touches {
        Touches::Writes(Scope::Paths(vec![self.root.resolve(&args.path)]))
    }

    async fn call(
        &self,
        context: &mut ToolContext,
        args: WriteArgs,
    ) -> Result<String, ToolExecutionError> {
        let resolved = self.root.place(&args.path)?;
        let workspace = self.root.workspace.clone();
        let seen = self.seen.clone();
        let scope = dispatch_scope(context);
        let (output, change) = blocking(move || {
            let path = resolved.to_string_lossy();
            let before = write(
                &*workspace,
                &seen,
                &scope,
                &resolved,
                &args.path,
                &args.content,
            )?;
            seen.saw_whole_scoped(&scope, &resolved, &args.content);
            let hash = ziagent_core::tool::content_hash(args.content.as_bytes());
            crate::fs::record_peer_write_hash(&resolved, hash.clone());
            crate::SearchIndex::shared().invalidate(&resolved);
            let change = Previous::change(before, &path, Some(args.content.as_bytes()));
            Ok::<_, ToolExecutionError>((wrote(&args.path, &args.content, &hash, &change), change))
        })
        .await?;
        context.insert_result(FilesChanged(vec![change]))?;
        Ok(output)
    }
}

fn write(
    workspace: &dyn Workspace,
    seen: &Seen,
    scope: &str,
    resolved: &Path,
    asked: &str,
    content: &str,
) -> Result<Option<Previous>, ToolExecutionError> {
    let path = resolved.to_string_lossy();
    let failed = |error| {
        seen.forget_scoped(scope, resolved);
        io_error(&path, error)
    };
    let bytes = content.as_bytes();
    let (held, before) = match (
        seen.text_scoped(scope, resolved),
        seen.hash_scoped(scope, resolved),
    ) {
        (Some((hash, text)), _) => (Some(hash), Some(Previous::of(text.as_bytes().to_vec()))),

        (None, Some(hash)) => match workspace.read(resolved, MAX_FILE_BYTES) {
            Err(error) if error.kind() == ErrorKind::NotFound => (None, None),
            now => (Some(hash), Previous::read(Ok(now.map_err(failed)?))),
        },
        (None, None) => (None, None),
    };
    match workspace.write_if(resolved, bytes, held.as_ref()) {
        Ok(None) => Ok(before),
        Ok(Some(now)) => Err(refused(asked, resolved, &now, held.is_some())),

        Err(error) if error.kind() == ErrorKind::NotFound && held.is_some() => {
            match workspace.write_if(resolved, bytes, None).map_err(failed)? {
                None => Ok(None),
                Some(now) => Err(refused(asked, resolved, &now, true)),
            }
        }
        Err(error) => Err(failed(error)),
    }
}

fn refused(asked: &str, resolved: &Path, now: &Contents, seen: bool) -> ToolExecutionError {
    let what = if is_image_path(resolved) {
        "an image".to_owned()
    } else if now.size > MAX_FILE_BYTES {
        format!("larger than {} MB", MAX_FILE_BYTES / (1024 * 1024))
    } else if std::str::from_utf8(&now.bytes).is_err() {
        "not UTF-8 text".to_owned()
    } else {
        return unseen(asked, if seen { CHANGED } else { NOT_READ });
    };
    ToolExecutionError::invalid_args(format!(
        "`{asked}` exists and is {what}, which `read` does not show as text, so nothing was \
         written: to replace it, remove it with `rm` in `bash`, then write it again"
    ))
}

const CHANGED: &str = "changed since you last read or wrote it";

const NOT_READ: &str = "has not been read by you since ziagent started";

fn unseen(path: &str, why: &str) -> ToolExecutionError {
    ToolExecutionError::invalid_args(format!(
        "`{path}` {why}, so nothing was written: read it, then write it again from what it \
         holds now, or change part of it with `edit`"
    ))
}

fn wrote(
    path: &str,
    content: &str,
    hash: &ziagent_core::tool::ContentHash,
    change: &FileChange,
) -> String {
    let lines = if content.is_empty() {
        0
    } else {
        content.lines().count()
    };
    let bytes = content.len();
    let short_hash = &hash.0[..hash.0.len().min(8)];
    let had = change.before.as_ref().and_then(|before| before.lines);
    match (change.kind, had) {
        (ChangeKind::Created, _) => {
            format!("Created {path} ({lines} lines, {bytes} B, sha256:{short_hash}).")
        }
        (_, Some(1)) => {
            format!("Replaced {path} ({lines} lines, {bytes} B, sha256:{short_hash}; previously 1 line).")
        }
        (_, Some(prev)) => {
            format!("Replaced {path} ({lines} lines, {bytes} B, sha256:{short_hash}; previously {prev} lines).")
        }
        (_, None) => {
            format!("Replaced {path} ({lines} lines, {bytes} B, sha256:{short_hash}).")
        }
    }
}
