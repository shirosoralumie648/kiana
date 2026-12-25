//! Resolve installed project runtimes from bounded, declarative metadata.
//! Callers must provide the same workspace trust they use for execution.

use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectEnvironment {
    pub python: Option<PythonEnvironment>,
    pub python_problem: Option<String>,
    pub node: Option<NodeEnvironment>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PythonEnvironment {
    pub root: PathBuf,
    pub bin: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeEnvironment {
    Installed { version: String, bin: PathBuf },
    Unavailable { requested: String },
    UnsupportedDeclaration,
}

impl NodeEnvironment {
    pub fn problem(&self) -> Option<String> {
        match self {
            Self::Installed { .. } => None,
            Self::Unavailable { requested } => Some(format!(
                ".nvmrc requests Node {requested}. Install that version in NVM before running Node."
            )),
            Self::UnsupportedDeclaration => Some(
                ".nvmrc must contain an installed numeric Node version such as 22 or v22.15.0."
                    .into(),
            ),
        }
    }
}

impl ProjectEnvironment {
    /// Search from the execution directory up to the workspace root. A child
    /// declaration takes precedence independently for Python and for Node.
    pub fn resolve(workspace: &Path, cwd: &Path, trusted: bool) -> Self {
        if !trusted {
            return Self::default();
        }
        let nvm = nvm_installation();
        Self::from_paths(workspace, cwd, nvm.as_deref())
    }

    fn from_paths(workspace: &Path, cwd: &Path, nvm: Option<&Path>) -> Self {
        let (Ok(workspace), Ok(cwd)) = (workspace.canonicalize(), cwd.canonicalize()) else {
            return Self::default();
        };
        if !cwd.starts_with(&workspace) {
            return Self::default();
        }
        let mut result = Self::default();
        let mut saw_venv = false;
        for directory in cwd.ancestors() {
            if !saw_venv {
                let venv = directory.join(".venv");
                saw_venv = fs::symlink_metadata(&venv).is_ok();
                if saw_venv {
                    result.python = python_environment(&workspace, &venv);
                    if result.python.is_none() {
                        result.python_problem = Some(
                            ".venv exists but is incomplete or outside the project. Fix it before running Python commands.".into(),
                        );
                    }
                }
            }
            if result.node.is_none() {
                result.node = node_environment(&workspace, &directory.join(".nvmrc"), nvm);
            }
            if directory == workspace || (saw_venv && result.node.is_some()) {
                break;
            }
        }
        result
    }

    pub fn path(&self, inherited: Option<&OsStr>) -> Result<OsString, std::env::JoinPathsError> {
        let dirs =
            self.python
                .iter()
                .map(|python| python.bin.clone())
                .chain(self.node.iter().filter_map(|node| match node {
                    NodeEnvironment::Installed { bin, .. } => Some(bin.clone()),
                    _ => None,
                }));
        let inherited = inherited.into_iter().flat_map(std::env::split_paths);
        std::env::join_paths(dirs.chain(inherited))
    }
}

fn nvm_installation() -> Option<PathBuf> {
    #[cfg(windows)]
    let folder = std::env::var_os("NVM_HOME").or_else(|| std::env::var_os("NVM_DIR"));
    #[cfg(not(windows))]
    let folder = std::env::var_os("NVM_DIR")
        .or_else(|| dirs::home_dir().map(|home| home.join(".nvm").into_os_string()));
    let folder = PathBuf::from(folder?);
    if !folder.is_absolute() {
        return None;
    }
    #[cfg(not(windows))]
    let folder = folder.join("versions/node");
    folder.canonicalize().ok()
}

/// Only standard virtualenvs with in-workspace metadata and bin directories
/// participate. The interpreter itself may link to the system Python.
fn python_environment(workspace: &Path, venv: &Path) -> Option<PythonEnvironment> {
    let root = venv.canonicalize().ok()?;
    if !root.starts_with(workspace) || !regular_file_within(&root, &root.join("pyvenv.cfg")) {
        return None;
    }
    let bin = root
        .join(if cfg!(windows) { "Scripts" } else { "bin" })
        .canonicalize()
        .ok()?;
    let python = if cfg!(windows) {
        "python.exe"
    } else {
        "python"
    };
    if !bin.starts_with(&root) || !bin.join(python).is_file() {
        return None;
    }
    Some(PythonEnvironment { root, bin })
}

type Version = [u32; 3];

fn numeric_version(text: &str) -> Option<(Version, usize)> {
    let mut numbers = [0; 3];
    let mut count = 0;
    for part in text.strip_prefix('v').unwrap_or(text).split('.') {
        if count >= 3 || part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        numbers[count] = part.parse().ok()?;
        count += 1;
    }
    Some((numbers, count))
}

fn node_environment(workspace: &Path, path: &Path, nvm: Option<&Path>) -> Option<NodeEnvironment> {
    fs::symlink_metadata(path).ok()?;
    let declaration =
        read_declaration(workspace, path).filter(|text| numeric_version(text).is_some());
    let Some(requested) = declaration else {
        return Some(NodeEnvironment::UnsupportedDeclaration);
    };
    let (version, fields) = numeric_version(&requested)?;
    let selected = nvm.and_then(|root| installed_node(root, version, fields));
    Some(match selected {
        Some((version, bin)) => NodeEnvironment::Installed { version, bin },
        None => NodeEnvironment::Unavailable { requested },
    })
}

fn regular_file_within(root: &Path, path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
        && path.canonicalize().is_ok_and(|path| path.starts_with(root))
}

fn read_declaration(workspace: &Path, path: &Path) -> Option<String> {
    const LIMIT: usize = 1024;
    if !regular_file_within(workspace, path) {
        return None;
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || is_link(&metadata) {
        return None;
    }
    let mut bytes = Vec::new();
    file.take((LIMIT + 1) as u64).read_to_end(&mut bytes).ok()?;
    if bytes.len() > LIMIT {
        return None;
    }
    let text = std::str::from_utf8(&bytes).ok()?;
    Some(text.split('#').next()?.trim().to_owned())
}

#[cfg(windows)]
fn is_link(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_link(metadata: &fs::Metadata) -> bool {
    metadata.is_symlink()
}

fn installed_node(root: &Path, requested: Version, fields: usize) -> Option<(String, PathBuf)> {
    let entries = fs::read_dir(root).ok()?;
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let (version, len) = numeric_version(name.strip_prefix('v')?)?;
            if len != 3 || version[..fields] != requested[..fields] {
                return None;
            }
            let bin = if cfg!(windows) {
                entry.path()
            } else {
                entry.path().join("bin")
            }
            .canonicalize()
            .ok()?;
            let executable = bin
                .join(if cfg!(windows) { "node.exe" } else { "node" })
                .canonicalize()
                .ok()?;
            (bin.starts_with(root) && executable.starts_with(&bin) && executable.is_file())
                .then_some((version, name, bin))
        })
        .max_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)))
        .map(|(_, name, bin)| (name, bin))
}

#[cfg(test)]
mod tests;
