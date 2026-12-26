//! Rust, Go and Java toolchain discovery for declared project versions.

use std::fs;
use std::path::{Path, PathBuf};

use super::super::declarations::{self, Version};
use super::super::{EnvironmentChoice, Runtime, ToolchainEnvironment};
use super::{Candidate, InstallRoots, choose, toolchain_environment};

pub(super) struct RustFound {
    pub channel: String,
    pub source: String,
    pub invalid: bool,
}

pub(super) struct GoFound {
    pub version: String,
    pub source: String,
    pub invalid: bool,
}

pub(super) struct JavaFound {
    pub requested: String,
    pub source: String,
    pub invalid: bool,
}

pub(super) struct ResolvedOther {
    pub value: Option<ToolchainEnvironment>,
    pub problem: Option<String>,
    pub choices: Vec<EnvironmentChoice>,
    pub selection_required: bool,
}

impl ResolvedOther {
    fn empty() -> Self {
        Self {
            value: None,
            problem: None,
            choices: Vec::new(),
            selection_required: false,
        }
    }
}

pub(super) fn rust_declaration(workspace: &Path, directory: &Path) -> Option<RustFound> {
    if let Some(declaration) = declarations::rust_declaration(workspace, directory) {
        return Some(RustFound {
            channel: declaration.channel,
            source: declaration.source,
            invalid: declaration.invalid,
        });
    }
    declarations::tool_version(workspace, directory, &["rust", "rustup"]).map(
        |(channel, source)| RustFound {
            invalid: !declarations::valid_token(&channel),
            channel,
            source,
        },
    )
}

pub(super) fn go_declaration(workspace: &Path, directory: &Path) -> Option<GoFound> {
    if let Some(declaration) = declarations::go_declaration(workspace, directory) {
        return Some(GoFound {
            version: declaration.version,
            source: declaration.source,
            invalid: declaration.invalid,
        });
    }
    declarations::tool_version(workspace, directory, &["go", "golang"]).map(|(version, source)| {
        GoFound {
            invalid: !declarations::valid_token(&version)
                || declarations::numeric_version(&version).is_none(),
            version,
            source,
        }
    })
}

pub(super) fn java_declaration(workspace: &Path, directory: &Path) -> Option<JavaFound> {
    if let Some(declaration) = declarations::java_declaration(workspace, directory) {
        return Some(JavaFound {
            requested: declaration.requested,
            source: declaration.source,
            invalid: declaration.invalid,
        });
    }
    declarations::tool_version(
        workspace,
        directory,
        &["java", "temurin", "openjdk", "zulu"],
    )
    .map(|(requested, source)| JavaFound {
        invalid: !declarations::valid_token(&requested),
        requested,
        source,
    })
}

fn version_text(version: Version, fields: usize) -> String {
    match fields {
        0 => String::new(),
        1 => format!("{}", version[0]),
        2 => format!("{}.{}", version[0], version[1]),
        _ => format!("{}.{}.{}", version[0], version[1], version[2]),
    }
}

fn read_version_file(root: &Path, name: &str) -> Option<(Version, usize)> {
    let bytes = fs::read(root.join(name)).ok()?;
    if bytes.len() > 4096 {
        return None;
    }
    let text = std::str::from_utf8(&bytes).ok()?;
    declarations::find_version(text)
}

fn executable_in(root: &Path, bin_name: &str) -> Option<(PathBuf, PathBuf)> {
    let root = root.canonicalize().ok()?;
    let bin = root.join("bin").canonicalize().ok()?;
    let executable = bin.join(bin_name).canonicalize().ok()?;
    if !bin.starts_with(&root) || !executable.starts_with(&bin) || !executable.is_file() {
        return None;
    }
    Some((root, bin))
}

fn rust_entry_matches(name: &str, channel: &str) -> bool {
    if name == channel {
        return true;
    }
    let Some(rest) = name.strip_prefix(channel) else {
        return false;
    };
    rest.starts_with('-')
        || (channel.bytes().next().is_some_and(|b| b.is_ascii_digit()) && rest.starts_with('.'))
}

fn rust_candidates(roots: &InstallRoots, channel: &str) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for (manager, root) in &roots.rust_roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !rust_entry_matches(&name, channel) {
                continue;
            }
            let executable = if cfg!(windows) { "rustc.exe" } else { "rustc" };
            let Some((root, bin)) = executable_in(&entry.path(), executable) else {
                continue;
            };
            candidates.push(Candidate {
                choice: EnvironmentChoice {
                    runtime: Runtime::Rust,
                    id: format!("{manager}:{name}"),
                    label: format!("Rust {name}"),
                    source: manager.clone(),
                    root,
                    bin,
                    version: Some(name.clone()),
                },
                env: vec![("RUSTUP_TOOLCHAIN".into(), name)],
            });
        }
    }
    candidates.sort_by(|a, b| {
        let numeric = |candidate: &Candidate| {
            candidate
                .choice
                .version
                .as_deref()
                .and_then(declarations::find_version)
        };
        numeric(b)
            .cmp(&numeric(a))
            .then_with(|| a.choice.id.cmp(&b.choice.id))
    });
    candidates
}

pub(super) fn resolve_rust(
    declaration: Option<&RustFound>,
    roots: &InstallRoots,
    selected: Option<&str>,
) -> ResolvedOther {
    let mut resolved = ResolvedOther::empty();
    let Some(declaration) = declaration else {
        return resolved;
    };
    if declaration.invalid || declaration.channel.is_empty() {
        resolved.problem = Some(format!(
            "{} must contain an installed Rust toolchain channel such as stable or 1.80.0.",
            declaration.source
        ));
        return resolved;
    }
    let candidates = rust_candidates(roots, &declaration.channel);
    resolved.choices = candidates
        .iter()
        .map(|candidate| candidate.choice.clone())
        .collect();
    if candidates.is_empty() {
        resolved.problem = Some(format!(
            "{} requests Rust {}, but that toolchain is not installed.",
            declaration.source, declaration.channel
        ));
        return resolved;
    }
    let (chosen, required) = choose(candidates, selected);
    resolved.selection_required = required;
    resolved.value = chosen.map(toolchain_environment);
    resolved
}

fn go_entry_root(entry: &Path) -> Option<(PathBuf, PathBuf)> {
    let root = entry.canonicalize().ok()?;
    let go = if cfg!(windows) { "go.exe" } else { "go" };
    if let Some(found) = executable_in(&root, go) {
        return Some(found);
    }
    let nested = root.join("go");
    executable_in(&nested, go)
}

fn go_candidate(
    manager: &str,
    entry: &Path,
    root: PathBuf,
    bin: PathBuf,
    version: Option<(Version, usize)>,
) -> Option<Candidate> {
    let name = entry.file_name()?.to_str()?.to_owned();
    let (version, fields) = version.or_else(|| declarations::find_version(&name))?;
    let display = version_text(version, fields);
    let root_text = root.to_string_lossy().into_owned();
    Some(Candidate {
        choice: EnvironmentChoice {
            runtime: Runtime::Go,
            id: format!("go:{manager}:{name}"),
            label: format!("Go {display}"),
            source: manager.to_owned(),
            root,
            bin,
            version: Some(display),
        },
        env: vec![("GOROOT".into(), root_text)],
    })
}

fn go_candidates(roots: &InstallRoots) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for (manager, root) in &roots.go_roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let Some((home, bin)) = go_entry_root(&entry.path()) else {
                continue;
            };
            let version = read_version_file(&home, "VERSION");
            if let Some(candidate) = go_candidate(manager, &entry.path(), home, bin, version) {
                candidates.push(candidate);
            }
        }
    }
    let go = if cfg!(windows) { "go.exe" } else { "go" };
    for root in &roots.go_current {
        let Some((home, bin)) = executable_in(root, go) else {
            continue;
        };
        let version = read_version_file(&home, "VERSION");
        if let Some(candidate) = go_candidate("goroot", &home.clone(), home, bin, version) {
            candidates.push(candidate);
        }
    }
    candidates.sort_by(|a, b| {
        let numeric = |candidate: &Candidate| {
            candidate
                .choice
                .version
                .as_deref()
                .and_then(declarations::numeric_version)
        };
        numeric(b)
            .cmp(&numeric(a))
            .then_with(|| b.choice.version.cmp(&a.choice.version))
    });
    candidates
}

pub(super) fn resolve_go(
    declaration: Option<&GoFound>,
    roots: &InstallRoots,
    selected: Option<&str>,
) -> ResolvedOther {
    let mut resolved = ResolvedOther::empty();
    let Some(declaration) = declaration else {
        return resolved;
    };
    let Some((wanted, fields)) = declarations::numeric_version(&declaration.version) else {
        resolved.problem = Some(format!(
            "{} must declare a valid Go version such as go 1.22 or toolchain go1.22.3.",
            declaration.source
        ));
        return resolved;
    };
    if declaration.invalid {
        resolved.problem = Some(format!(
            "{} must declare a valid Go version such as go 1.22 or toolchain go1.22.3.",
            declaration.source
        ));
        return resolved;
    }
    let mut candidates: Vec<Candidate> = go_candidates(roots)
        .into_iter()
        .filter(|candidate| {
            candidate
                .choice
                .version
                .as_deref()
                .and_then(declarations::find_version)
                .is_some_and(|(installed, _)| {
                    declarations::prefix_matches(installed, wanted, fields)
                })
        })
        .collect();
    candidates.sort_by(|a, b| {
        let numeric = |candidate: &Candidate| {
            candidate
                .choice
                .version
                .as_deref()
                .and_then(declarations::numeric_version)
        };
        numeric(b)
            .cmp(&numeric(a))
            .then_with(|| b.choice.version.cmp(&a.choice.version))
    });
    resolved.choices = candidates
        .iter()
        .map(|candidate| candidate.choice.clone())
        .collect();
    if candidates.is_empty() {
        resolved.problem = Some(format!(
            "{} requests Go {}, but that version is not installed.",
            declaration.source, declaration.version
        ));
        return resolved;
    }
    let (chosen, required) = choose(candidates, selected);
    resolved.selection_required = required;
    resolved.value = chosen.map(toolchain_environment);
    resolved
}

fn java_entry_root(entry: &Path) -> Option<(PathBuf, PathBuf)> {
    let root = entry.canonicalize().ok()?;
    let java = if cfg!(windows) { "java.exe" } else { "java" };
    if let Some(found) = executable_in(&root, java) {
        return Some(found);
    }
    let nested = root.join("Contents").join("Home");
    executable_in(&nested, java)
}

fn java_version(root: &Path, entry_name: &str) -> Option<(Version, usize)> {
    read_version_file(root, "release").or_else(|| declarations::find_version(entry_name))
}

fn java_matches(
    entry_name: &str,
    label: &str,
    installed: (Version, usize),
    requested: &str,
) -> bool {
    let Some((wanted, fields)) = declarations::find_version(requested) else {
        return false;
    };
    let (version, _) = installed;
    let version_match = declarations::prefix_matches(version, wanted, fields)
        || (wanted[0] == 1
            && fields >= 2
            && wanted[1] >= 8
            && version[0] == wanted[1]
            && (fields < 3 || version[1] == wanted[2]))
        || (fields == 1 && wanted[0] >= 8 && version[0] == 1 && version[1] == wanted[0]);
    if !version_match {
        return false;
    }
    let haystack = format!(
        "{} {}",
        entry_name.to_ascii_lowercase(),
        label.to_ascii_lowercase()
    );
    let requested = requested.to_ascii_lowercase();
    let tokens: Vec<&str> = requested
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty() && token.chars().any(|c| c.is_ascii_alphabetic()))
        .collect();
    tokens.is_empty() || tokens.iter().all(|token| haystack.contains(*token))
}

fn java_candidates(roots: &InstallRoots) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for (manager, root) in &roots.java_roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let Some((home, bin)) = java_entry_root(&entry.path()) else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(version) = java_version(&home, &name) else {
                continue;
            };
            let display = version_text(version.0, version.1);
            candidates.push(Candidate {
                choice: EnvironmentChoice {
                    runtime: Runtime::Java,
                    id: format!("java:{manager}:{name}"),
                    label: format!("Java {display} ({name})"),
                    source: manager.clone(),
                    root: home.clone(),
                    bin,
                    version: Some(display),
                },
                env: vec![("JAVA_HOME".into(), home.to_string_lossy().into_owned())],
            });
        }
    }
    for root in &roots.java_current {
        let Some((home, bin)) = java_entry_root(root) else {
            continue;
        };
        let name = home
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some(version) = java_version(&home, &name) else {
            continue;
        };
        let display = version_text(version.0, version.1);
        candidates.push(Candidate {
            choice: EnvironmentChoice {
                runtime: Runtime::Java,
                id: format!("java:current:{name}"),
                label: format!("Java {display} (current)"),
                source: "JAVA_HOME".into(),
                root: home.clone(),
                bin,
                version: Some(display),
            },
            env: vec![("JAVA_HOME".into(), home.to_string_lossy().into_owned())],
        });
    }
    candidates
}

pub(super) fn resolve_java(
    declaration: Option<&JavaFound>,
    roots: &InstallRoots,
    selected: Option<&str>,
) -> ResolvedOther {
    let mut resolved = ResolvedOther::empty();
    let Some(declaration) = declaration else {
        return resolved;
    };
    if declaration.invalid || declarations::find_version(&declaration.requested).is_none() {
        resolved.problem = Some(format!(
            "{} must declare a valid Java version such as 17 or 17.0.9.",
            declaration.source
        ));
        return resolved;
    }
    let mut candidates: Vec<Candidate> = java_candidates(roots)
        .into_iter()
        .filter(|candidate| {
            let name = candidate
                .choice
                .root
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            let installed =
                declarations::find_version(candidate.choice.version.as_deref().unwrap_or_default());
            installed.is_some_and(|version| {
                java_matches(
                    &name,
                    &candidate.choice.label,
                    version,
                    &declaration.requested,
                )
            })
        })
        .collect();
    candidates.sort_by(|a, b| {
        let preferred = |candidate: &Candidate| {
            candidate
                .choice
                .label
                .to_ascii_lowercase()
                .contains(declaration.requested.to_ascii_lowercase().as_str())
        };
        let numeric = |candidate: &Candidate| {
            candidate
                .choice
                .version
                .as_deref()
                .and_then(declarations::find_version)
        };
        preferred(b)
            .cmp(&preferred(a))
            .then_with(|| numeric(b).cmp(&numeric(a)))
            .then_with(|| b.choice.version.cmp(&a.choice.version))
    });
    resolved.choices = candidates
        .iter()
        .map(|candidate| candidate.choice.clone())
        .collect();
    if candidates.is_empty() {
        resolved.problem = Some(format!(
            "{} requests Java {}, but that version is not installed.",
            declaration.source, declaration.requested
        ));
        return resolved;
    }
    let (chosen, required) = choose(candidates, selected);
    resolved.selection_required = required;
    resolved.value = chosen.map(toolchain_environment);
    resolved
}
