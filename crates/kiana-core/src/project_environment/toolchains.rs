//! Locate declared runtimes in user-managed toolchain installations.

mod node;
mod other;
pub(super) mod python;

use std::fs;
use std::path::{Path, PathBuf};

use super::declarations;
use super::{EnvironmentChoice, ProjectEnvironment, Selection, ToolchainEnvironment};

#[derive(Clone, Debug, Default)]
pub(super) struct InstallRoots {
    pub node_roots: Vec<(String, PathBuf)>,
    pub python_roots: Vec<(String, PathBuf)>,
    pub conda_env_dirs: Vec<PathBuf>,
    pub conda_current: Option<PathBuf>,
    pub poetry_env_dirs: Vec<PathBuf>,
    pub rust_roots: Vec<(String, PathBuf)>,
    pub go_roots: Vec<(String, PathBuf)>,
    pub go_current: Vec<PathBuf>,
    pub java_roots: Vec<(String, PathBuf)>,
    pub java_current: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
pub(super) struct Candidate {
    pub choice: EnvironmentChoice,
    pub env: Vec<(String, String)>,
}

impl InstallRoots {
    #[cfg(test)]
    pub fn with_nvm(nvm: Option<&Path>) -> Self {
        Self {
            node_roots: nvm
                .map(|path| vec![("nvm".to_owned(), path.to_path_buf())])
                .unwrap_or_default(),
            ..Self::default()
        }
    }

    pub fn from_environment() -> Self {
        let home = dirs::home_dir();
        Self {
            node_roots: node_roots(home.as_deref()),
            python_roots: python_roots(home.as_deref()),
            conda_env_dirs: conda_env_dirs(home.as_deref()),
            conda_current: env_dir("CONDA_PREFIX").filter(|path| path.join("conda-meta").is_dir()),
            poetry_env_dirs: poetry_env_dirs(home.as_deref()),
            rust_roots: rust_roots(home.as_deref()),
            go_roots: go_roots(home.as_deref()),
            go_current: go_current(home.as_deref()),
            java_roots: java_roots(home.as_deref()),
            java_current: java_current(),
        }
    }
}

fn env_dir(key: &str) -> Option<PathBuf> {
    let value = std::env::var_os(key)?;
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

fn existing_dir(path: PathBuf) -> Option<PathBuf> {
    path.is_dir().then(|| path.canonicalize().unwrap_or(path))
}

fn home_dir(home: Option<&Path>, parts: &[&str]) -> Option<PathBuf> {
    let mut path = home?.to_path_buf();
    for part in parts {
        path.push(part);
    }
    Some(path)
}

fn push_root(roots: &mut Vec<(String, PathBuf)>, manager: &str, path: Option<PathBuf>) {
    if let Some(path) = path.and_then(existing_dir) {
        roots.push((manager.to_owned(), path));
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
    existing_dir(folder)
}

fn node_roots(home: Option<&Path>) -> Vec<(String, PathBuf)> {
    let mut roots = Vec::new();
    if let Some(nvm) = nvm_installation() {
        roots.push(("nvm".into(), nvm));
    }
    let fnm = env_dir("FNM_DIR")
        .map(|path| path.join("node-versions"))
        .or_else(|| home_dir(home, &[".local", "share", "fnm", "node-versions"]));
    push_root(&mut roots, "fnm", fnm);
    push_root(
        &mut roots,
        "asdf",
        home_dir(home, &[".asdf", "installs", "nodejs"]),
    );
    let mise = env_dir("MISE_DATA_DIR")
        .map(|path| path.join("installs/node"))
        .or_else(|| home_dir(home, &[".local", "share", "mise", "installs", "node"]));
    push_root(&mut roots, "mise", mise);
    let volta = env_dir("VOLTA_HOME")
        .map(|path| path.join("tools/image/node"))
        .or_else(|| home_dir(home, &[".volta", "tools", "image", "node"]));
    push_root(&mut roots, "volta", volta);
    roots
}

fn python_roots(home: Option<&Path>) -> Vec<(String, PathBuf)> {
    let mut roots = Vec::new();
    let pyenv = env_dir("PYENV_ROOT")
        .map(|path| path.join("versions"))
        .or_else(|| home_dir(home, &[".pyenv", "versions"]));
    push_root(&mut roots, "pyenv", pyenv);
    push_root(
        &mut roots,
        "asdf",
        home_dir(home, &[".asdf", "installs", "python"]),
    );
    let mise = env_dir("MISE_DATA_DIR")
        .map(|path| path.join("installs/python"))
        .or_else(|| home_dir(home, &[".local", "share", "mise", "installs", "python"]));
    push_root(&mut roots, "mise", mise);
    let uv = env_dir("UV_PYTHON_INSTALL_DIR")
        .or_else(|| env_dir("XDG_DATA_HOME").map(|path| path.join("uv/python")))
        .or_else(|| home_dir(home, &[".local", "share", "uv", "python"]));
    push_root(&mut roots, "uv", uv);
    roots
}

fn split_env_dirs(key: &str) -> Vec<PathBuf> {
    std::env::var_os(key)
        .map(|value| {
            std::env::split_paths(&value)
                .filter(|path| path.is_absolute())
                .collect()
        })
        .unwrap_or_default()
}

fn conda_env_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = split_env_dirs("CONDA_ENVS_PATH");
    for parts in [
        &[".conda", "envs"][..],
        &["miniconda3", "envs"][..],
        &["anaconda3", "envs"][..],
        &["miniforge3", "envs"][..],
        &["mambaforge", "envs"][..],
    ] {
        if let Some(path) = home_dir(home, parts).and_then(existing_dir) {
            dirs.push(path);
        }
    }
    for path in [
        "/opt/conda/envs",
        "/opt/miniconda3/envs",
        "/usr/local/miniconda3/envs",
    ] {
        if let Some(path) = existing_dir(PathBuf::from(path)) {
            dirs.push(path);
        }
    }
    dirs
}

fn poetry_env_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = split_env_dirs("POETRY_VIRTUALENVS_PATH");
    for parts in [
        &[".cache", "pypoetry", "virtualenvs"][..],
        &["Library", "Caches", "pypoetry", "virtualenvs"][..],
    ] {
        if let Some(path) = home_dir(home, parts).and_then(existing_dir) {
            dirs.push(path);
        }
    }
    dirs
}

fn rust_roots(home: Option<&Path>) -> Vec<(String, PathBuf)> {
    let mut roots = Vec::new();
    let rustup = env_dir("RUSTUP_HOME")
        .map(|path| path.join("toolchains"))
        .or_else(|| home_dir(home, &[".rustup", "toolchains"]));
    push_root(&mut roots, "rustup", rustup);
    push_root(
        &mut roots,
        "asdf",
        home_dir(home, &[".asdf", "installs", "rust"]),
    );
    let mise = env_dir("MISE_DATA_DIR")
        .map(|path| path.join("installs/rust"))
        .or_else(|| home_dir(home, &[".local", "share", "mise", "installs", "rust"]));
    push_root(&mut roots, "mise", mise);
    roots
}

fn go_roots(home: Option<&Path>) -> Vec<(String, PathBuf)> {
    let mut roots = Vec::new();
    push_root(&mut roots, "sdk", home_dir(home, &["sdk"]));
    push_root(
        &mut roots,
        "asdf",
        home_dir(home, &[".asdf", "installs", "golang"]),
    );
    let mise = env_dir("MISE_DATA_DIR")
        .map(|path| path.join("installs/go"))
        .or_else(|| home_dir(home, &[".local", "share", "mise", "installs", "go"]));
    push_root(&mut roots, "mise", mise);
    roots
}

fn go_current(home: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(path) = env_dir("GOROOT").and_then(existing_dir) {
        roots.push(path);
    }
    if let Some(path) = existing_dir(PathBuf::from("/usr/local/go"))
        && !roots.contains(&path)
    {
        roots.push(path);
    }
    let _ = home;
    roots
}

fn java_roots(home: Option<&Path>) -> Vec<(String, PathBuf)> {
    let mut roots = Vec::new();
    let sdkman = env_dir("SDKMAN_DIR")
        .map(|path| path.join("candidates/java"))
        .or_else(|| home_dir(home, &[".sdkman", "candidates", "java"]));
    push_root(&mut roots, "sdkman", sdkman);
    push_root(
        &mut roots,
        "asdf",
        home_dir(home, &[".asdf", "installs", "java"]),
    );
    let mise = env_dir("MISE_DATA_DIR")
        .map(|path| path.join("installs/java"))
        .or_else(|| home_dir(home, &[".local", "share", "mise", "installs", "java"]));
    push_root(&mut roots, "mise", mise);
    push_root(
        &mut roots,
        "jvm",
        existing_dir(PathBuf::from("/usr/lib/jvm")),
    );
    roots
}

fn java_current() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(path) = env_dir("JAVA_HOME").and_then(existing_dir) {
        roots.push(path);
    }
    roots
}

#[derive(Default)]
struct FoundDeclarations {
    python: Option<PythonDecl>,
    node: Option<NodeDecl>,
    rust: Option<other::RustFound>,
    go: Option<other::GoFound>,
    java: Option<other::JavaFound>,
    envrc_present: bool,
}

enum PythonDecl {
    Venv {
        root: PathBuf,
        bin: PathBuf,
        source: String,
    },
    InvalidVenv,
    Conda {
        name: String,
    },
    Version {
        requested: String,
        source: String,
    },
    /// 这个目录的 Poetry 环境名前缀；同名的别的项目前缀不同。
    Poetry {
        env_prefix: Option<String>,
    },
    Uv {
        requested: Option<String>,
    },
}

enum NodeDecl {
    Nvmrc { requested: String },
    Unsupported { source: String },
    Range { range: String, source: String },
}

fn scan_directory(workspace: &Path, directory: &Path, found: &mut FoundDeclarations) {
    if found.python.is_none() {
        found.python = python_declaration(workspace, directory);
    }
    if found.node.is_none() {
        found.node = node_declaration(workspace, directory);
    }
    if found.rust.is_none() {
        found.rust = other::rust_declaration(workspace, directory);
    }
    if found.go.is_none() {
        found.go = other::go_declaration(workspace, directory);
    }
    if found.java.is_none() {
        found.java = other::java_declaration(workspace, directory);
    }
    if !found.envrc_present && declarations::envrc_present(workspace, directory) {
        found.envrc_present = true;
    }
}

fn python_declaration(workspace: &Path, directory: &Path) -> Option<PythonDecl> {
    let venv = directory.join(".venv");
    if fs::symlink_metadata(&venv).is_ok() {
        let project = declarations::python_project(workspace, directory);
        let source = if project.poetry {
            "Poetry .venv".into()
        } else if project.uv {
            "uv .venv".into()
        } else {
            ".venv".into()
        };
        return Some(
            match python::workspace_python_environment(workspace, &venv) {
                Some((root, bin)) => PythonDecl::Venv { root, bin, source },
                None => PythonDecl::InvalidVenv,
            },
        );
    }
    if let Some(name) = declarations::conda_environment_name(workspace, directory) {
        return Some(PythonDecl::Conda { name });
    }
    let project = declarations::python_project(workspace, directory);
    let version_file = directory.join(".python-version");
    let has_version_file = fs::symlink_metadata(&version_file).is_ok();
    let version_request = if has_version_file {
        Some(declarations::read_first_line(workspace, &version_file, 1024).unwrap_or_default())
    } else {
        None
    };
    if project.poetry {
        let project_name = project.poetry_name.or_else(|| {
            directory
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
        });
        return Some(PythonDecl::Poetry {
            env_prefix: project_name.map(|name| python::poetry_env_prefix(&name, directory)),
        });
    }
    if project.uv {
        return Some(PythonDecl::Uv {
            requested: version_request.filter(|version| !version.is_empty()),
        });
    }
    if has_version_file {
        return Some(PythonDecl::Version {
            requested: version_request.unwrap_or_default(),
            source: ".python-version".into(),
        });
    }
    declarations::tool_version(workspace, directory, &["python", "python3"])
        .map(|(requested, source)| PythonDecl::Version { requested, source })
}

fn node_declaration(workspace: &Path, directory: &Path) -> Option<NodeDecl> {
    let nvmrc = directory.join(".nvmrc");
    if fs::symlink_metadata(&nvmrc).is_ok() {
        let text = declarations::read_limited(workspace, &nvmrc, 1024)
            .map(|text| text.split('#').next().unwrap_or("").trim().to_owned());
        return Some(match text {
            Some(requested) if declarations::numeric_version(&requested).is_some() => {
                NodeDecl::Nvmrc { requested }
            }
            _ => NodeDecl::Unsupported {
                source: ".nvmrc".into(),
            },
        });
    }
    if let Some(range) = declarations::node_package_range(workspace, directory) {
        return Some(NodeDecl::Range {
            range,
            source: "package.json".into(),
        });
    }
    declarations::tool_version(workspace, directory, &["node", "nodejs"])
        .map(|(range, source)| NodeDecl::Range { range, source })
}

fn choose(candidates: Vec<Candidate>, selected: Option<&str>) -> (Option<Candidate>, bool) {
    let multiple = candidates.len() > 1;
    let chosen = selected
        .and_then(|id| {
            candidates
                .iter()
                .find(|candidate| candidate.choice.id == id)
                .cloned()
        })
        .or_else(|| candidates.first().cloned());
    let required = multiple
        && chosen
            .as_ref()
            .is_some_and(|candidate| selected != Some(candidate.choice.id.as_str()));
    (chosen, required)
}

pub(super) fn resolve_with(
    workspace: &Path,
    cwd: &Path,
    roots: &InstallRoots,
    selection: &Selection,
) -> ProjectEnvironment {
    let (Ok(workspace), Ok(cwd)) = (workspace.canonicalize(), cwd.canonicalize()) else {
        return ProjectEnvironment::default();
    };
    if !cwd.starts_with(&workspace) {
        return ProjectEnvironment::default();
    }
    let mut found = FoundDeclarations::default();
    for directory in cwd.ancestors() {
        scan_directory(&workspace, directory, &mut found);
        if directory == workspace {
            break;
        }
    }
    let mut environment = ProjectEnvironment {
        envrc_present: found.envrc_present,
        ..ProjectEnvironment::default()
    };
    let python = python::resolve_python(
        &workspace,
        found.python.as_ref(),
        roots,
        selection.python.as_deref(),
    );
    environment.python = python.environment;
    environment.python_problem = python.problem;
    environment.python_source = python.source;
    environment.selection_required |= python.selection_required;
    environment.choices.extend(python.choices);

    let node = node::resolve_node(found.node.as_ref(), roots, selection.node.as_deref());
    environment.node = node.node;
    environment.node_problem = node.problem;
    environment.node_source = node.source;
    environment.selection_required |= node.selection_required;
    environment.choices.extend(node.choices);

    let rust = other::resolve_rust(found.rust.as_ref(), roots, selection.rust.as_deref());
    environment.rust = rust.value;
    environment.rust_problem = rust.problem;
    environment.selection_required |= rust.selection_required;
    environment.choices.extend(rust.choices);

    let go = other::resolve_go(found.go.as_ref(), roots, selection.go.as_deref());
    environment.go = go.value;
    environment.go_problem = go.problem;
    environment.selection_required |= go.selection_required;
    environment.choices.extend(go.choices);

    let java = other::resolve_java(found.java.as_ref(), roots, selection.java.as_deref());
    environment.java = java.value;
    environment.java_problem = java.problem;
    environment.selection_required |= java.selection_required;
    environment.choices.extend(java.choices);
    environment
}

pub(super) fn toolchain_environment(candidate: Candidate) -> ToolchainEnvironment {
    ToolchainEnvironment {
        version: candidate.choice.version.unwrap_or(candidate.choice.label),
        root: candidate.choice.root,
        bin: candidate.choice.bin,
        source: candidate.choice.source,
        env: candidate.env,
    }
}
