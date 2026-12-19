use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use ziagent_core::tool::{ContextValue, KeptEnd, OutputCut, ToolExecutionError};

use crate::fs::{shown, unread};
use crate::workspace::{Listing, Workspace};
use crate::{DEFAULT_LINES, MAX_BYTES, MAX_LINES};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesListed {
    pub root: String,

    pub entries: Vec<String>,
}

impl ContextValue for FilesListed {
    const KEY: &'static str = "files_listed";
}

pub(crate) fn list(
    workspace: &dyn Workspace,
    root: &Path,
    args: &crate::ReadArgs,
) -> Result<(String, FilesListed, Option<OutputCut>), ToolExecutionError> {
    let depth = args.depth.unwrap_or(1);
    if !(1..=64).contains(&depth) {
        return Err(ToolExecutionError::invalid_args(
            "depth must be at least 1 and at most 64",
        ));
    }
    let listed = workspace
        .entries(
            root,
            depth,
            args.glob.as_deref(),
            Listing::from_options(args.hidden, args.glob.as_deref()),
        )
        .map_err(|e| crate::fs::io_error(&root.to_string_lossy(), e))?;
    let entries: BTreeSet<String> = listed
        .files
        .iter()
        .filter_map(|file| {
            let below = file.strip_prefix(root).ok()?;
            let parts: Vec<_> = below.iter().collect();
            Some(match parts.get(..depth) {
                Some(kept) if kept.len() < parts.len() => {
                    format!("{}/", shown(&kept.iter().collect::<PathBuf>()).display())
                }
                _ if below.as_os_str().is_empty() => {
                    crate::clean_path_str(&file.to_string_lossy()).to_owned()
                }
                _ => {
                    let value = shown(below).to_string_lossy().into_owned();
                    if matches!(workspace.stat(file), Ok(crate::workspace::Stat::Dir)) {
                        format!("{value}/")
                    } else {
                        value
                    }
                }
            })
        })
        .collect();
    let sorted: Vec<String> = entries.into_iter().collect();
    let total = sorted.len();
    let first = args.offset.unwrap_or(1).max(1);
    let limit = args.limit.unwrap_or(DEFAULT_LINES).min(MAX_LINES);
    let start_idx = first.saturating_sub(1);
    let mut text = String::new();
    let mut kept = Vec::new();
    if start_idx < total {
        for entry in sorted.iter().skip(start_idx).take(limit) {
            if text.len() + entry.len() + 1 > MAX_BYTES {
                break;
            }
            text.push_str(entry);
            text.push('\n');
            kept.push(entry.clone());
        }
    } else if total > 0 {
        text.push_str(&format!(
            "[offset {first} is past the end: directory has {total} entries]\n"
        ));
    }
    let shown_end = start_idx + kept.len();
    let cut = (shown_end < total || listed.limited).then(|| {
        let remaining = total.saturating_sub(shown_end);
        text.push_str(&format!(
            "[at least {remaining} more entries (showing {}–{shown_end} of {total}); pass offset={} to continue, or narrow with path, depth or glob, or use search(files=true, glob=...)]\n",
            start_idx + 1,
            shown_end + 1,
        ));
        OutputCut {
            kept: KeptEnd::Start,
            kept_lines: kept.len(),
            total_lines: total,
            spill: None,
        }
    });
    if !listed.failed.is_empty() {
        let failed = listed.failed.iter().map(|(path, error)| {
            let below = path.strip_prefix(root).ok();
            let below = below
                .filter(|below| !below.as_os_str().is_empty())
                .unwrap_or(path);
            (shown(below).display().to_string(), error.to_string())
        });
        if total == 0 {
            text.push_str("No files in the directories read.\n");
        }
        text.push_str(&unread(
            failed,
            [
                "what is in it is not listed",
                "what is in them is not listed",
            ],
        ));
        text.push('\n');
    } else if total == 0 {
        text.push_str("No files.\n");
    }
    let listed = FilesListed {
        root: crate::clean_path_str(&root.to_string_lossy()).to_owned(),
        entries: kept,
    };
    Ok((text, listed, cut))
}
