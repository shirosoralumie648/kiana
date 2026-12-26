//! Resolve Node installations from .nvmrc, package.json and version managers.

use std::fs;
use std::path::{Path, PathBuf};

use super::super::declarations::{self, Version};
use super::super::{EnvironmentChoice, NodeEnvironment, Runtime};
use super::{Candidate, InstallRoots, NodeDecl, choose};

pub(super) struct ResolvedNode {
    pub(super) node: Option<NodeEnvironment>,
    pub(super) problem: Option<String>,
    pub(super) source: Option<String>,
    pub(super) choices: Vec<EnvironmentChoice>,
    pub(super) selection_required: bool,
}

fn node_entry_candidate(root: &Path, entry: &Path, manager: &str) -> Option<(Candidate, Version)> {
    let name = entry.file_name()?.to_str()?.to_owned();
    let stripped = name.strip_prefix('v').unwrap_or(&name);
    let (version, fields) = declarations::numeric_version(stripped)?;
    if fields != 3 {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let bin = node_entry_bin(entry)?;
    if !bin.starts_with(&root) {
        return None;
    }
    let executable = bin
        .join(if cfg!(windows) { "node.exe" } else { "node" })
        .canonicalize()
        .ok()?;
    if !executable.starts_with(&bin) || !executable.is_file() {
        return None;
    }
    let choice = EnvironmentChoice {
        runtime: Runtime::Node,
        id: format!("{manager}:{name}"),
        label: format!("Node {name}"),
        source: manager.to_owned(),
        root: entry.canonicalize().unwrap_or_else(|_| entry.to_path_buf()),
        bin,
        version: Some(name),
    };
    Some((
        Candidate {
            choice,
            env: Vec::new(),
        },
        version,
    ))
}

fn node_entry_bin(entry: &Path) -> Option<PathBuf> {
    let mut layouts = vec![entry.join("bin")];
    layouts.push(entry.join("installation").join("bin"));
    if cfg!(windows) {
        layouts.push(entry.to_path_buf());
    }
    layouts.into_iter().find_map(|path| {
        let bin = path.canonicalize().ok()?;
        let executable = bin
            .join(if cfg!(windows) { "node.exe" } else { "node" })
            .canonicalize()
            .ok()?;
        (executable.starts_with(&bin) && executable.is_file()).then_some(bin)
    })
}

fn node_candidates(
    roots: &InstallRoots,
    matcher: impl Fn(Version, &str) -> bool,
) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for (manager, root) in &roots.node_roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let Some((mut candidate, version)) = node_entry_candidate(root, &entry.path(), manager)
            else {
                continue;
            };
            if matcher(version, &entry.file_name().to_string_lossy()) {
                candidate.choice.source = manager.clone();
                candidates.push(candidate);
            }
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

pub(super) fn resolve_node(
    declaration: Option<&NodeDecl>,
    roots: &InstallRoots,
    selected: Option<&str>,
) -> ResolvedNode {
    let mut resolved = ResolvedNode {
        node: None,
        problem: None,
        source: None,
        choices: Vec::new(),
        selection_required: false,
    };
    let Some(declaration) = declaration else {
        return resolved;
    };
    let (candidates, source) = match declaration {
        NodeDecl::Unsupported { source } => {
            resolved.node = Some(NodeEnvironment::UnsupportedDeclaration);
            resolved.source = Some(source.clone());
            return resolved;
        }
        NodeDecl::Nvmrc { requested } => {
            let (wanted, fields) = match declarations::numeric_version(requested) {
                Some((version, fields)) => (version, fields),
                None => {
                    resolved.node = Some(NodeEnvironment::UnsupportedDeclaration);
                    resolved.source = Some(".nvmrc".into());
                    return resolved;
                }
            };
            let candidates = node_candidates(roots, |installed, _| {
                declarations::prefix_matches(installed, wanted, fields)
            });
            (candidates, ".nvmrc".to_string())
        }
        NodeDecl::Range { range, source } => {
            if !range.chars().any(|c| c.is_ascii_digit()) && range.trim() != "*" {
                resolved.node = Some(NodeEnvironment::UnsupportedDeclaration);
                resolved.problem = Some(format!(
                    "{source} engines.node must contain a Node version range such as >=18."
                ));
                resolved.source = Some(source.clone());
                return resolved;
            }
            let candidates = node_candidates(roots, |installed, _| {
                declarations::range_matches(installed, range)
            });
            (candidates, source.clone())
        }
    };
    resolved.source = Some(source.clone());
    resolved.choices = candidates
        .iter()
        .map(|candidate| candidate.choice.clone())
        .collect();
    if candidates.is_empty() {
        match declaration {
            NodeDecl::Nvmrc { requested } => {
                resolved.node = Some(NodeEnvironment::Unavailable {
                    requested: requested.clone(),
                });
            }
            NodeDecl::Range { range, source } => {
                resolved.node = Some(NodeEnvironment::Unavailable {
                    requested: range.clone(),
                });
                resolved.problem = Some(format!(
                    "{source} requests Node {range}, but no matching version is installed."
                ));
            }
            NodeDecl::Unsupported { .. } => {}
        }
        return resolved;
    }
    let (chosen, required) = choose(candidates, selected);
    resolved.selection_required = required;
    if let Some(candidate) = chosen {
        resolved.source = Some(source);
        let version = candidate.choice.version.unwrap_or_default();
        resolved.node = Some(NodeEnvironment::Installed {
            version,
            bin: candidate.choice.bin,
        });
    }
    resolved
}
