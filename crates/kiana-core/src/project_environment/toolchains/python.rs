//! Resolve Python virtual environments, Conda envs and version managers.

use std::fs;
use std::path::{Path, PathBuf};

use super::super::declarations::{self, Version};
use super::super::{EnvironmentChoice, PythonEnvironment, Runtime};
use super::{Candidate, InstallRoots, PythonDecl, choose};

pub(super) fn workspace_python_environment(
    workspace: &Path,
    venv: &Path,
) -> Option<(PathBuf, PathBuf)> {
    let root = venv.canonicalize().ok()?;
    if !root.starts_with(workspace)
        || !declarations::regular_file_within(&root, &root.join("pyvenv.cfg"))
    {
        return None;
    }
    let bin = root
        .join(if cfg!(windows) { "Scripts" } else { "bin" })
        .canonicalize()
        .ok()?;
    let python = bin.join(if cfg!(windows) {
        "python.exe"
    } else {
        "python"
    });
    if !bin.starts_with(&root) || !python.is_file() {
        return None;
    }
    Some((root, bin))
}

fn managed_python_environment(root: &Path, require_pyvenv: bool) -> Option<(PathBuf, PathBuf)> {
    let root = root.canonicalize().ok()?;
    if require_pyvenv && !declarations::regular_file_within(&root, &root.join("pyvenv.cfg")) {
        return None;
    }
    let bin = root
        .join(if cfg!(windows) { "Scripts" } else { "bin" })
        .canonicalize()
        .ok()?;
    if !bin.starts_with(&root) || python_bin_exists(&bin).is_none() {
        return None;
    }
    Some((root, bin))
}

fn python_bin_exists(bin: &Path) -> Option<()> {
    let python = bin.join(if cfg!(windows) {
        "python.exe"
    } else {
        "python"
    });
    if python.is_file() {
        return Some(());
    }
    if cfg!(windows) {
        return None;
    }
    let entries = fs::read_dir(bin).ok()?;
    entries.filter_map(Result::ok).find_map(|entry| {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let candidate = name == "python3"
            || (name.starts_with("python3.") && !name.contains('-') && !name.contains('m'));
        (candidate && entry.path().is_file()).then_some(())
    })
}

fn find_conda_env(roots: &InstallRoots, name: &str) -> Option<(PathBuf, PathBuf)> {
    for parent in &roots.conda_env_dirs {
        if let Some((root, bin)) = managed_python_environment(&parent.join(name), false)
            && root.join("conda-meta").is_dir()
        {
            return Some((root, bin));
        }
    }
    if let Some(current) = &roots.conda_current {
        let matches_name = current
            .file_name()
            .and_then(|value| value.to_str())
            .is_some_and(|value| {
                value == name || (name == "base" && current.join("conda-meta").is_dir())
            });
        if matches_name && let Some((root, bin)) = managed_python_environment(current, false) {
            return Some((root, bin));
        }
    }
    None
}

fn python_version_candidates(
    roots: &InstallRoots,
    requested: &str,
    managers: Option<&[&str]>,
) -> Vec<Candidate> {
    let Some((wanted, fields)) = version_request(requested) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for (manager, root) in &roots.python_roots {
        if managers.is_some_and(|allowed| !allowed.contains(&manager.as_str())) {
            continue;
        }
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some((installed, _)) = declarations::find_version(&name) else {
                continue;
            };
            if !declarations::prefix_matches(installed, wanted, fields) {
                continue;
            }
            let Some(bin) = python_install_bin(&entry.path()) else {
                continue;
            };
            let root = entry.path().canonicalize().unwrap_or_else(|_| entry.path());
            let id = format!("{manager}:{name}");
            let label = format!("{manager} {name}");
            candidates.push(Candidate {
                choice: EnvironmentChoice {
                    runtime: Runtime::Python,
                    id,
                    label,
                    source: format!("{requested} ({manager})"),
                    root: root.clone(),
                    bin: bin.clone(),
                    version: Some(name),
                },
                env: Vec::new(),
            });
        }
    }
    sort_python_candidates(&mut candidates);
    candidates
}

fn version_request(requested: &str) -> Option<(Version, usize)> {
    declarations::numeric_version(requested).or_else(|| declarations::find_version(requested))
}

fn sort_python_candidates(candidates: &mut [Candidate]) {
    let priority = |candidate: &Candidate| {
        let manager = candidate.choice.id.split(':').next().unwrap_or_default();
        match manager {
            "pyenv" => 0,
            "asdf" => 1,
            "mise" => 2,
            "uv" => 3,
            _ => 4,
        }
    };
    candidates.sort_by(|a, b| {
        let version = |candidate: &Candidate| {
            declarations::find_version(&candidate.choice.version.clone().unwrap_or_default())
        };
        priority(a)
            .cmp(&priority(b))
            .then_with(|| version(b).cmp(&version(a)))
    });
}

fn python_install_bin(entry: &Path) -> Option<PathBuf> {
    let root = entry.canonicalize().ok()?;
    let bin = root
        .join(if cfg!(windows) { "Scripts" } else { "bin" })
        .canonicalize()
        .ok()?;
    if !bin.starts_with(&root) || python_bin_exists(&bin).is_none() {
        return None;
    }
    Some(bin)
}

pub(super) struct ResolvedPython {
    pub(super) environment: Option<PythonEnvironment>,
    pub(super) problem: Option<String>,
    pub(super) source: Option<String>,
    pub(super) choices: Vec<EnvironmentChoice>,
    pub(super) selection_required: bool,
}

pub(super) fn resolve_python(
    workspace: &Path,
    declaration: Option<&PythonDecl>,
    roots: &InstallRoots,
    selected: Option<&str>,
) -> ResolvedPython {
    let mut resolved = ResolvedPython {
        environment: None,
        problem: None,
        source: None,
        choices: Vec::new(),
        selection_required: false,
    };
    let Some(declaration) = declaration else {
        return resolved;
    };
    let mut candidates = Vec::new();
    match declaration {
        PythonDecl::InvalidVenv => {
            resolved.problem = Some(
                ".venv exists but is incomplete or outside the project. Fix it before running Python commands.".into(),
            );
            resolved.source = Some(".venv".into());
            return resolved;
        }
        PythonDecl::Venv { root, bin, source } => {
            resolved.source = Some(source.clone());
            candidates.push(venv_candidate(workspace, root, bin, source));
        }
        PythonDecl::Conda { name } => {
            resolved.source = Some("environment.yml".into());
            match find_conda_env(roots, name) {
                Some((root, bin)) => candidates.push(conda_candidate(name, root, bin)),
                None => {
                    resolved.problem = Some(format!(
                        "environment.yml requests Conda environment \"{name}\", but it is not installed."
                    ));
                }
            }
        }
        PythonDecl::Version { requested, source } => {
            resolved.source = Some(source.clone());
            resolve_python_version(&mut resolved, roots, requested, source, &mut candidates);
        }
        PythonDecl::Poetry { env_prefix } => {
            resolved.source = Some("Poetry".into());
            if let Some(prefix) = env_prefix {
                candidates = poetry_candidates(roots, prefix);
            }
            if candidates.is_empty() {
                resolved.problem = Some(
                    "Poetry project has no installed virtualenv. Run poetry install before running Python commands.".into(),
                );
            }
        }
        PythonDecl::Uv { requested } => {
            resolved.source = Some("uv".into());
            resolve_uv(&mut resolved, roots, requested.as_deref(), &mut candidates);
        }
    }
    apply_python_selection(&mut resolved, candidates, selected);
    resolved
}

fn venv_candidate(workspace: &Path, root: &Path, bin: &Path, source: &str) -> Candidate {
    let version = declarations::venv_python_version(root);
    let label = match &version {
        Some(version) => format!(".venv (Python {version})"),
        None => ".venv".into(),
    };
    let relative = root
        .strip_prefix(workspace)
        .ok()
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|| ".venv".into());
    Candidate {
        choice: EnvironmentChoice {
            runtime: Runtime::Python,
            id: format!("venv:{relative}"),
            label,
            source: source.into(),
            root: root.to_path_buf(),
            bin: bin.to_path_buf(),
            version,
        },
        env: vec![("VIRTUAL_ENV".into(), root.to_string_lossy().into_owned())],
    }
}

fn conda_candidate(name: &str, root: PathBuf, bin: PathBuf) -> Candidate {
    Candidate {
        choice: EnvironmentChoice {
            runtime: Runtime::Python,
            id: format!("conda:{name}"),
            label: format!("conda {name}"),
            source: "Conda environment.yml".into(),
            root: root.clone(),
            bin,
            version: None,
        },
        env: vec![
            ("CONDA_PREFIX".into(), root.to_string_lossy().into_owned()),
            ("CONDA_DEFAULT_ENV".into(), name.into()),
        ],
    }
}

fn resolve_python_version(
    resolved: &mut ResolvedPython,
    roots: &InstallRoots,
    requested: &str,
    source: &str,
    candidates: &mut Vec<Candidate>,
) {
    if version_request(requested).is_none() {
        resolved.problem = Some(format!(
            "{source} must contain an installed Python version such as 3.12 or 3.12.1."
        ));
        return;
    }
    *candidates = python_version_candidates(roots, requested, None);
    if candidates.is_empty() {
        resolved.problem = Some(format!(
            "{source} requests Python {requested}, but that version is not installed."
        ));
    }
}

/// Poetry 给环境起的名字：`<项目名>-<项目目录的哈希>-py3.x`。只比项目名会认错：
/// 同名的另一份代码、或名字以它开头的别的项目都会对上。算法同 Poetry 的 `generate_env_name`。
pub(in crate::project_environment) fn poetry_env_prefix(name: &str, directory: &Path) -> String {
    use base64::Engine as _;
    use sha2::{Digest as _, Sha256};
    let name: String = name
        .to_lowercase()
        .chars()
        .map(|c| {
            if " $`!*@\"\\\r\n\t".contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(42)
        .collect();
    let directory = fs::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf());
    let mut directory = directory.to_string_lossy().into_owned();
    if cfg!(windows) {
        directory = directory.trim_start_matches(r"\\?\").to_lowercase();
    }
    let hash = base64::engine::general_purpose::URL_SAFE.encode(Sha256::digest(directory));
    format!("{name}-{}-", &hash[..8])
}

fn poetry_candidates(roots: &InstallRoots, prefix: &str) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for directory in &roots.poetry_env_dirs {
        let Ok(entries) = fs::read_dir(directory) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(prefix) {
                continue;
            }
            let Some((root, bin)) = managed_python_environment(&entry.path(), true) else {
                continue;
            };
            let version = declarations::venv_python_version(&root);
            let label = match &version {
                Some(version) => format!("Poetry {name} (Python {version})"),
                None => format!("Poetry {name}"),
            };
            candidates.push(Candidate {
                choice: EnvironmentChoice {
                    runtime: Runtime::Python,
                    id: format!("poetry:{name}"),
                    label,
                    source: "Poetry".into(),
                    root: root.clone(),
                    bin,
                    version,
                },
                env: vec![("VIRTUAL_ENV".into(), root.to_string_lossy().into_owned())],
            });
        }
    }
    candidates
}

fn resolve_uv(
    resolved: &mut ResolvedPython,
    roots: &InstallRoots,
    requested: Option<&str>,
    candidates: &mut Vec<Candidate>,
) {
    match requested {
        Some(requested) if version_request(requested).is_some() => {
            *candidates = python_version_candidates(roots, requested, Some(&["uv"]));
            if candidates.is_empty() {
                *candidates = python_version_candidates(roots, requested, None);
            }
            if candidates.is_empty() {
                resolved.problem = Some(format!(
                    "uv project requests Python {requested}, but that version is not installed."
                ));
            }
        }
        Some(requested) => {
            resolved.problem = Some(format!(
                ".python-version must contain an installed Python version such as 3.12 or 3.12.1 (found {requested})."
            ));
        }
        None => {
            *candidates = python_uv_latest(roots);
            if candidates.is_empty() {
                resolved.problem = Some(
                    "uv project has no .venv. Run uv sync before running Python commands.".into(),
                );
            }
        }
    }
}

fn python_uv_latest(roots: &InstallRoots) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for (manager, root) in &roots.python_roots {
        if manager != "uv" {
            continue;
        }
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(bin) = python_install_bin(&entry.path()) else {
                continue;
            };
            candidates.push(Candidate {
                choice: EnvironmentChoice {
                    runtime: Runtime::Python,
                    id: format!("uv:{name}"),
                    label: format!("uv {name}"),
                    source: "uv".into(),
                    root: entry.path().canonicalize().unwrap_or_else(|_| entry.path()),
                    bin,
                    version: Some(name),
                },
                env: Vec::new(),
            });
        }
    }
    sort_python_candidates(&mut candidates);
    candidates
}

fn apply_python_selection(
    resolved: &mut ResolvedPython,
    candidates: Vec<Candidate>,
    selected: Option<&str>,
) {
    resolved.choices = candidates
        .iter()
        .map(|candidate| candidate.choice.clone())
        .collect();
    if candidates.is_empty() {
        return;
    }
    let (chosen, required) = choose(candidates, selected);
    resolved.selection_required = required;
    if let Some(candidate) = chosen {
        resolved.source = Some(candidate.choice.source.clone());
        resolved.environment = Some(PythonEnvironment {
            root: candidate.choice.root,
            bin: candidate.choice.bin,
            source: candidate.choice.source,
            env: candidate.env,
        });
    }
}
