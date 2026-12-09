//! Project agent templates. The caller supplies the current workspace trust decision.

use std::collections::{BTreeMap, btree_map::Entry};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use kiana_core::frontmatter::{FrontmatterError, parse_frontmatter};
use serde_json::{Map, Value};

use crate::diagnostics::{DiagnosticKind, ResourceDiagnostic};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentTemplateSource {
    Kiana,
    Claude,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTemplate {
    pub id: String,
    pub source: AgentTemplateSource,
    pub path: PathBuf,
    /// Configuration metadata. The host independently decides and enforces agent authority.
    pub frontmatter: Map<String, Value>,
    pub body: String,
}

#[derive(Debug, thiserror::Error)]
pub enum AgentTemplateParseError {
    #[error("expected a `---` frontmatter block")]
    MissingFrontmatter,
    #[error("missing closing `---` delimiter")]
    UnterminatedFrontmatter,
    #[error(transparent)]
    InvalidYaml(#[from] FrontmatterError),
    #[error(
        "`{field}` must be an agent identifier made of ASCII letters, digits, hyphens, or underscores"
    )]
    InvalidId { field: &'static str },
    #[error("agent instructions are empty")]
    EmptyBody,
}

#[derive(Debug, Default)]
pub struct AgentTemplateCatalog {
    templates: BTreeMap<String, AgentTemplate>,
    pub diagnostics: Vec<ResourceDiagnostic>,
}

impl AgentTemplateCatalog {
    pub fn get(&self, id: &str) -> Option<&AgentTemplate> {
        self.templates.get(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &AgentTemplate> {
        self.templates.values()
    }

    fn warn(&mut self, path: &Path, message: impl ToString) {
        self.diagnostics.push(ResourceDiagnostic {
            kind: DiagnosticKind::Warning,
            message: message.to_string(),
            path: Some(path.to_string_lossy().into_owned()),
            collision: None,
        });
    }

    fn insert(&mut self, template: AgentTemplate) {
        match self.templates.entry(template.id.clone()) {
            Entry::Vacant(entry) => {
                entry.insert(template);
            }
            Entry::Occupied(entry) if entry.get().source == template.source => {
                let message = format!(
                    "Duplicate agent `{}` already loaded from {}",
                    template.id,
                    entry.get().path.display()
                );
                self.warn(&template.path, message);
            }
            // Native templates are loaded first and take precedence over compatibility imports.
            Entry::Occupied(_) => {}
        }
    }
}

/// Parse native `id` or Claude `name` metadata and retain the YAML fields and Markdown body.
pub fn parse_agent_template(
    source: AgentTemplateSource,
    path: &Path,
    markdown: &str,
) -> Result<AgentTemplate, AgentTemplateParseError> {
    let markdown = markdown.strip_prefix('\u{feff}').unwrap_or(markdown);
    let mut lines = markdown.split(['\r', '\n']);
    if lines.next().map(str::trim_end) != Some("---") {
        return Err(AgentTemplateParseError::MissingFrontmatter);
    }
    // The shared parser treats the first line beginning with `---` as the closing marker.
    if lines
        .find(|line| line.starts_with("---"))
        .map(str::trim_end)
        != Some("---")
    {
        return Err(AgentTemplateParseError::UnterminatedFrontmatter);
    }

    let parsed = parse_frontmatter(markdown)?;
    let field = match source {
        AgentTemplateSource::Kiana => "id",
        AgentTemplateSource::Claude => "name",
    };
    let id = parsed
        .frontmatter
        .get(field)
        .and_then(Value::as_str)
        .filter(|id| {
            id.starts_with(|ch: char| ch.is_ascii_alphanumeric())
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        })
        .ok_or(AgentTemplateParseError::InvalidId { field })?
        .to_owned();
    if parsed.body.is_empty() {
        return Err(AgentTemplateParseError::EmptyBody);
    }

    Ok(AgentTemplate {
        id,
        source,
        path: path.to_owned(),
        frontmatter: parsed.frontmatter,
        body: parsed.body,
    })
}

/// Load a fresh snapshot. Subsequent calls see edits, additions, removals, and trust changes.
pub fn load_agent_templates(workspace: &Path, workspace_trusted: bool) -> AgentTemplateCatalog {
    let mut catalog = AgentTemplateCatalog::default();
    if !workspace_trusted {
        return catalog;
    }
    let root = match workspace.canonicalize() {
        Ok(root) => root,
        Err(error) => {
            catalog.warn(workspace, error);
            return catalog;
        }
    };
    for (source, relative) in [
        (AgentTemplateSource::Kiana, ".kiana/agents"),
        (AgentTemplateSource::Claude, ".claude/agents"),
    ] {
        load_directory(&mut catalog, &root, source, &root.join(relative));
    }
    catalog
}

fn load_directory(
    catalog: &mut AgentTemplateCatalog,
    root: &Path,
    source: AgentTemplateSource,
    directory: &Path,
) {
    let directory = match resolve_inside(directory, root) {
        Ok(directory) => directory,
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => {
            catalog.warn(directory, error);
            return;
        }
    };
    let entries = match directory.read_dir() {
        Ok(entries) => entries,
        Err(error) => {
            catalog.warn(&directory, error);
            return;
        }
    };
    let mut paths = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) if entry.path().extension() == Some(OsStr::new("md")) => {
                paths.push(entry.path());
            }
            Ok(_) => {}
            Err(error) => catalog.warn(&directory, error),
        }
    }
    paths.sort_unstable();
    for path in paths {
        match read_template(&path, &directory, source) {
            Ok(Some(template)) => catalog.insert(template),
            Ok(None) => {}
            Err(error) => catalog.warn(&path, error),
        }
    }
}

fn resolve_inside(path: &Path, boundary: &Path) -> io::Result<PathBuf> {
    let resolved = path.canonicalize()?;
    if !resolved.starts_with(boundary) {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "agent template path points outside its authorized directory",
        ));
    }
    Ok(resolved)
}

fn read_template(
    path: &Path,
    directory: &Path,
    source: AgentTemplateSource,
) -> Result<Option<AgentTemplate>, Box<dyn std::error::Error>> {
    let resolved = resolve_inside(path, directory)?;
    if !resolved.metadata()?.is_file() {
        return Ok(None);
    }
    let markdown = fs::read_to_string(resolved)?;
    Ok(Some(parse_agent_template(source, path, &markdown)?))
}
