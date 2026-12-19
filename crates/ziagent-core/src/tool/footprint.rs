use std::path::{Component, PathBuf};

use serde::{Deserialize, Serialize};

use crate::completion::ToolAnnotations;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Touches {
    Reads(Scope),

    Writes(Scope),

    Independent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Paths(Vec<PathBuf>),

    Anything,
}

impl Scope {
    pub fn overlaps(&self, other: &Scope) -> bool {
        match (self, other) {
            (Self::Paths(ours), Self::Paths(theirs)) => ours.iter().any(|ours| {
                theirs
                    .iter()
                    .any(|theirs| ours.starts_with(theirs) || theirs.starts_with(ours))
            }),
            (Self::Anything, _) | (_, Self::Anything) => true,
        }
    }

    pub fn normalized(self) -> Scope {
        match self {
            Self::Paths(paths) => paths
                .into_iter()
                .map(normal)
                .collect::<Option<Vec<_>>>()
                .map_or(Self::Anything, Self::Paths),
            Self::Anything => Self::Anything,
        }
    }
}

fn normal(path: PathBuf) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let lexical = lexically_normalize(&crate::paths::strip_win_verbatim_path(path));
    let resolved = resolve_real_identity(lexical);
    #[cfg(windows)]
    {
        Some(PathBuf::from(resolved.to_str()?.to_lowercase()))
    }
    #[cfg(not(windows))]
    Some(resolved)
}

fn lexically_normalize(path: &std::path::Path) -> PathBuf {
    let mut normal = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                normal.pop();
            }
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                normal.push(component);
            }
        }
    }
    normal
}

fn resolve_real_identity(path: PathBuf) -> PathBuf {
    let resolved = path
        .ancestors()
        .find_map(|ancestor| {
            let real = std::fs::canonicalize(ancestor).ok()?;
            let tail = path.strip_prefix(ancestor).ok()?;
            Some(if tail.as_os_str().is_empty() {
                real
            } else {
                real.join(tail)
            })
        })
        .unwrap_or(path);
    crate::paths::strip_win_verbatim_path(resolved)
}

impl Default for Touches {
    fn default() -> Self {
        Self::Writes(Scope::Anything)
    }
}

impl Touches {
    pub fn conflicts_with(&self, other: &Touches) -> bool {
        let (ours, we_write) = self.parts();
        let (theirs, they_write) = other.parts();
        (we_write || they_write) && ours.overlaps(theirs)
    }

    pub fn must_wait<'a>(&self, earlier: impl IntoIterator<Item = &'a Touches>) -> bool {
        earlier
            .into_iter()
            .any(|before| self.conflicts_with(before))
    }

    pub fn reads_only(&self) -> bool {
        matches!(self, Self::Reads(_))
    }

    pub fn normalized(self) -> Touches {
        match self {
            Self::Reads(scope) => Self::Reads(scope.normalized()),
            Self::Writes(scope) => Self::Writes(scope.normalized()),
            Self::Independent => Self::Independent,
        }
    }

    pub fn from_annotations(annotations: &ToolAnnotations) -> Self {
        match annotations.read_only() {
            true => Self::Reads(Scope::Anything),
            false => Self::default(),
        }
    }

    pub fn from_hints(annotations: &ToolAnnotations) -> Self {
        match annotations.read_only() {
            true => Self::Independent,
            false => Self::default(),
        }
    }

    fn parts(&self) -> (&Scope, bool) {
        match self {
            Self::Reads(scope) => (scope, false),
            Self::Writes(scope) => (scope, true),
            Self::Independent => (&Scope::Anything, false),
        }
    }
}
