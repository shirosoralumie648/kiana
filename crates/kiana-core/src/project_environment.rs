//! Resolve installed project runtimes from bounded, declarative metadata.
//! Callers must provide the same workspace trust they use for execution.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

mod declarations;
mod toolchains;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runtime {
    Python,
    Node,
    Rust,
    Go,
    Java,
}

impl Runtime {
    pub fn id(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::Node => "node",
            Self::Rust => "rust",
            Self::Go => "go",
            Self::Java => "java",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Python => "Python",
            Self::Node => "Node",
            Self::Rust => "Rust",
            Self::Go => "Go",
            Self::Java => "Java",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "python" => Some(Self::Python),
            "node" => Some(Self::Node),
            "rust" => Some(Self::Rust),
            "go" => Some(Self::Go),
            "java" => Some(Self::Java),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvironmentChoice {
    pub runtime: Runtime,
    pub id: String,
    pub label: String,
    pub source: String,
    pub root: PathBuf,
    pub bin: PathBuf,
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PythonEnvironment {
    pub root: PathBuf,
    pub bin: PathBuf,
    pub source: String,
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolchainEnvironment {
    pub version: String,
    pub root: PathBuf,
    pub bin: PathBuf,
    pub source: String,
    pub env: Vec<(String, String)>,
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
                "Node {requested} is requested but not installed. Install that version before running Node."
            )),
            Self::UnsupportedDeclaration => Some(
                "The Node version declaration is unsupported. Use an installed numeric version such as 22 or v22.15.0."
                    .into(),
            ),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectEnvironment {
    pub python: Option<PythonEnvironment>,
    pub python_problem: Option<String>,
    pub python_source: Option<String>,
    pub node: Option<NodeEnvironment>,
    pub node_problem: Option<String>,
    pub node_source: Option<String>,
    pub rust: Option<ToolchainEnvironment>,
    pub rust_problem: Option<String>,
    pub go: Option<ToolchainEnvironment>,
    pub go_problem: Option<String>,
    pub java: Option<ToolchainEnvironment>,
    pub java_problem: Option<String>,
    pub envrc_present: bool,
    pub choices: Vec<EnvironmentChoice>,
    pub selection_required: bool,
}

#[derive(Clone, Debug, Default)]
struct Selection {
    python: Option<String>,
    node: Option<String>,
    rust: Option<String>,
    go: Option<String>,
    java: Option<String>,
}

impl Selection {
    fn get(&self, runtime: Runtime) -> Option<&str> {
        match runtime {
            Runtime::Python => self.python.as_deref(),
            Runtime::Node => self.node.as_deref(),
            Runtime::Rust => self.rust.as_deref(),
            Runtime::Go => self.go.as_deref(),
            Runtime::Java => self.java.as_deref(),
        }
    }

    fn set(&mut self, runtime: Runtime, choice: Option<&str>) {
        let slot = match runtime {
            Runtime::Python => &mut self.python,
            Runtime::Node => &mut self.node,
            Runtime::Rust => &mut self.rust,
            Runtime::Go => &mut self.go,
            Runtime::Java => &mut self.java,
        };
        *slot = choice.map(str::to_owned);
    }
}

impl ProjectEnvironment {
    /// Search from the execution directory up to the workspace root. A child
    /// declaration takes precedence independently for each runtime.
    pub fn resolve(workspace: &Path, cwd: &Path, trusted: bool) -> Self {
        if !trusted {
            return Self::default();
        }
        let (Ok(workspace), Ok(cwd)) = (workspace.canonicalize(), cwd.canonicalize()) else {
            return Self::default();
        };
        let selection = read_selection(&workspace);
        toolchains::resolve_with(
            &workspace,
            &cwd,
            &toolchains::InstallRoots::from_environment(),
            &selection,
        )
    }

    #[cfg(test)]
    fn from_paths(workspace: &Path, cwd: &Path, nvm: Option<&Path>) -> Self {
        let (Ok(workspace), Ok(cwd)) = (workspace.canonicalize(), cwd.canonicalize()) else {
            return Self::default();
        };
        toolchains::resolve_with(
            &workspace,
            &cwd,
            &toolchains::InstallRoots::with_nvm(nvm),
            &Selection::default(),
        )
    }

    pub fn path(&self, inherited: Option<&OsStr>) -> Result<OsString, std::env::JoinPathsError> {
        let dirs = self
            .python
            .iter()
            .map(|python| python.bin.clone())
            .chain(self.node.iter().filter_map(|node| match node {
                NodeEnvironment::Installed { bin, .. } => Some(bin.clone()),
                _ => None,
            }))
            .chain(self.rust.iter().map(|toolchain| toolchain.bin.clone()))
            .chain(self.go.iter().map(|toolchain| toolchain.bin.clone()))
            .chain(self.java.iter().map(|toolchain| toolchain.bin.clone()));
        let inherited = inherited.into_iter().flat_map(std::env::split_paths);
        std::env::join_paths(dirs.chain(inherited))
    }

    pub fn env_overrides(&self) -> Vec<(String, String)> {
        self.python
            .iter()
            .flat_map(|python| python.env.clone())
            .chain(self.rust.iter().flat_map(|toolchain| toolchain.env.clone()))
            .chain(self.go.iter().flat_map(|toolchain| toolchain.env.clone()))
            .chain(self.java.iter().flat_map(|toolchain| toolchain.env.clone()))
            .collect()
    }

    pub fn removed_env(&self) -> Vec<&'static str> {
        let mut keys = Vec::new();
        if self.python.is_some() {
            keys.extend([
                "VIRTUAL_ENV",
                "PYTHONHOME",
                "CONDA_PREFIX",
                "CONDA_DEFAULT_ENV",
            ]);
        }
        if self.rust.is_some() {
            keys.push("RUSTUP_TOOLCHAIN");
        }
        if self.go.is_some() {
            keys.push("GOROOT");
        }
        if self.java.is_some() {
            keys.push("JAVA_HOME");
        }
        keys
    }

    pub fn has_runtime(&self) -> bool {
        self.python.is_some()
            || self
                .node
                .as_ref()
                .is_some_and(|node| matches!(node, NodeEnvironment::Installed { .. }))
            || self.rust.is_some()
            || self.go.is_some()
            || self.java.is_some()
    }

    pub fn node_warning(&self) -> Option<String> {
        self.node_problem
            .clone()
            .or_else(|| self.node.as_ref().and_then(NodeEnvironment::problem))
    }

    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(python) = &self.python {
            lines.push(format!("Python · {}", python.source));
        }
        if let Some(NodeEnvironment::Installed { version, .. }) = &self.node {
            lines.push(format!("Node · {version}"));
        }
        if let Some(rust) = &self.rust {
            lines.push(format!("Rust · {}", rust.version));
        }
        if let Some(go) = &self.go {
            lines.push(format!("Go · {}", go.version));
        }
        if let Some(java) = &self.java {
            lines.push(format!("Java · {}", java.version));
        }
        let node_warning = self.node_warning();
        for warning in self
            .python_problem
            .iter()
            .chain(node_warning.iter())
            .chain(self.rust_problem.iter())
            .chain(self.go_problem.iter())
            .chain(self.java_problem.iter())
        {
            lines.push(format!("Runtime warning · {warning}"));
        }
        if self.selection_required {
            lines.push(
                "Runtime choice · multiple versions match; choose one in the IDE status bar."
                    .into(),
            );
        }
        if self.envrc_present {
            lines.push(
                "Runtime notice · .envrc found and not executed; review it before using direnv."
                    .into(),
            );
        }
        lines
    }

    /// Safe, bounded description for the model. Never includes `.env` values
    /// or the contents of `.envrc`.
    pub fn prompt_section(&self) -> Option<String> {
        let mut lines = Vec::new();
        if let Some(python) = &self.python {
            lines.push(format!(
                "- Python: {} at {} (root {})",
                python.source,
                python.bin.display(),
                python.root.display()
            ));
        } else if let Some(problem) = &self.python_problem {
            lines.push(format!("- Python: {problem}"));
        }
        match &self.node {
            Some(NodeEnvironment::Installed { version, bin }) => {
                lines.push(format!("- Node: {version} at {}", bin.display()));
            }
            Some(NodeEnvironment::Unavailable { requested }) => {
                lines.push(format!(
                    "- Node: requested {requested}, but it is not installed. {}",
                    self.node_warning().unwrap_or_default()
                ));
            }
            Some(NodeEnvironment::UnsupportedDeclaration) => {
                lines.push(format!(
                    "- Node: unsupported declaration. {}",
                    self.node_warning().unwrap_or_default()
                ));
            }
            None => {
                if let Some(problem) = &self.node_problem {
                    lines.push(format!("- Node: {problem}"));
                }
            }
        }
        for (name, toolchain, problem) in [
            ("Rust", self.rust.as_ref(), self.rust_problem.as_ref()),
            ("Go", self.go.as_ref(), self.go_problem.as_ref()),
            ("Java", self.java.as_ref(), self.java_problem.as_ref()),
        ] {
            if let Some(toolchain) = toolchain {
                lines.push(format!(
                    "- {name}: {} ({}) at {}",
                    toolchain.version,
                    toolchain.source,
                    toolchain.bin.display()
                ));
            } else if let Some(problem) = problem {
                lines.push(format!("- {name}: {problem}"));
            }
        }
        if self.selection_required {
            lines.push(
                "- Multiple matching runtimes are installed; Kiana currently uses the default listed above. The user can change it in the IDE status bar."
                    .into(),
            );
        }
        if self.envrc_present {
            lines.push(
                "- .envrc exists in this project and was not executed. Ask the user before running or sourcing it."
                    .into(),
            );
        }
        if lines.is_empty() {
            return None;
        }
        let mut section =
            String::from("Project runtime environment (already applied to project commands here):");
        for line in lines {
            section.push('\n');
            section.push_str(&line);
        }
        Some(section)
    }
}

fn read_selection(workspace: &Path) -> Selection {
    let mut selection = Selection::default();
    let kiana = workspace.join(".kiana");
    if !fs::symlink_metadata(&kiana).is_ok_and(|metadata| metadata.is_dir()) {
        return selection;
    }
    let path = kiana.join("project-environment.json");
    let Some(text) = declarations::read_limited(workspace, &path, declarations::TEXT_LIMIT) else {
        return selection;
    };
    let Ok(value) = kiana_json::parse(&text) else {
        return selection;
    };
    for runtime in [
        Runtime::Python,
        Runtime::Node,
        Runtime::Rust,
        Runtime::Go,
        Runtime::Java,
    ] {
        let choice = value
            .get(runtime.id())
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|choice| !choice.is_empty() && choice.len() <= 256);
        selection.set(runtime, choice);
    }
    selection
}

fn valid_choice_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && !id.contains("..")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':' | b'/'))
}

/// Persist a user's runtime choice for this workspace. Untrusted projects are
/// rejected before reading declarations or writing anything.
pub fn select_environment(
    workspace: &Path,
    cwd: &Path,
    runtime: Runtime,
    choice_id: Option<&str>,
    trusted: bool,
) -> Result<(), String> {
    if !trusted {
        return Err("Project must be trusted before changing its environment.".into());
    }
    let workspace = workspace
        .canonicalize()
        .map_err(|_| "Workspace path is unavailable.".to_owned())?;
    let cwd = cwd
        .canonicalize()
        .map_err(|_| "Environment directory is unavailable.".to_owned())?;
    if !cwd.starts_with(&workspace) {
        return Err("Environment directory must stay inside the workspace.".into());
    }
    if let Some(id) = choice_id {
        if !valid_choice_id(id) {
            return Err("Invalid environment choice id.".into());
        }
        let current = ProjectEnvironment::resolve(&workspace, &cwd, true);
        if !current.choices.is_empty()
            && !current
                .choices
                .iter()
                .any(|choice| choice.runtime == runtime && choice.id == id)
        {
            return Err(format!(
                "Unknown {} environment choice: {id}",
                runtime.label()
            ));
        }
    }
    let mut selection = read_selection(&workspace);
    selection.set(runtime, choice_id);
    let kiana = workspace.join(".kiana");
    match fs::symlink_metadata(&kiana) {
        Ok(metadata) if metadata.is_dir() => {
            let canonical = kiana
                .canonicalize()
                .map_err(|_| "Workspace settings directory is unavailable.".to_owned())?;
            if !canonical.starts_with(&workspace) {
                return Err("Workspace settings directory is outside the project.".into());
            }
        }
        Ok(_) => return Err(".kiana must be a regular directory inside the project.".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(&kiana).map_err(|error| error.to_string())?;
        }
        Err(error) => return Err(error.to_string()),
    }
    let path = kiana.join("project-environment.json");
    if fs::symlink_metadata(&path).is_ok_and(|metadata| !metadata.is_file()) {
        return Err("Project environment selection must be a regular file.".into());
    }
    let mut map = serde_json::Map::new();
    for runtime in [
        Runtime::Python,
        Runtime::Node,
        Runtime::Rust,
        Runtime::Go,
        Runtime::Java,
    ] {
        if let Some(choice) = selection.get(runtime) {
            map.insert(
                runtime.id().to_owned(),
                serde_json::Value::String(choice.to_owned()),
            );
        }
    }
    let text = kiana_json::stringify_pretty(&serde_json::Value::Object(map), 2);
    let temporary = kiana.join(format!(
        ".project-environment.json.{}.tmp",
        std::process::id()
    ));
    let _ = fs::remove_file(&temporary);
    fs::write(&temporary, text.as_bytes()).map_err(|error| error.to_string())?;
    if cfg!(windows) {
        let _ = fs::remove_file(&path);
    }
    fs::rename(&temporary, &path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        error.to_string()
    })
}

/// Read the nearest `.envrc` for display after explicit user confirmation.
/// The script is never executed or evaluated here.
pub fn envrc_preview(workspace: &Path, cwd: &Path) -> Option<String> {
    let (Ok(workspace), Ok(cwd)) = (workspace.canonicalize(), cwd.canonicalize()) else {
        return None;
    };
    if !cwd.starts_with(&workspace) {
        return None;
    }
    for directory in cwd.ancestors() {
        let path = directory.join(".envrc");
        if fs::symlink_metadata(&path).is_ok() {
            let text = declarations::read_limited(&workspace, &path, 16 * 1024)?;
            let relative = directory
                .strip_prefix(&workspace)
                .ok()
                .map(|path| path.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let display = if relative.is_empty() {
                ".envrc".to_owned()
            } else {
                format!("{relative}/.envrc")
            };
            return Some(format!("# {display}\n{text}"));
        }
        if directory == workspace {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests;
