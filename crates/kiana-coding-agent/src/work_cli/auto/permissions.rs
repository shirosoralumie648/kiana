//! The permission boundary declared before dispatch: `--allow-cmd`,
//! `--write-scope`, `--network`, or the same three in a JSON file. The
//! boundary is written into the brief and turned into CLI rules for the
//! dispatcher. It only reuses the rule text parser from the policy crate —
//! the #340 unattended mode will share the same declarations through
//! `network_grants` below.

use super::*;
use kiana_policy::{RuleDecision, RuleSeverity, normalize_domain_host, parse_rule_spec};

const KNOWN_PREFIXES: [&str; 8] = [
    "path", "command", "tool", "exact", "wildcard", "argv", "glob", "domain",
];

#[derive(Clone, Debug, Default)]
pub(super) struct Boundary {
    pub allow: Vec<String>,
    pub add_dirs: Vec<PathBuf>,
    pub network_domains: Vec<String>,
    pub text: String,
}

impl Boundary {
    pub(super) fn from_options(options: &args::Options) -> Result<Boundary, String> {
        let mut allow_cmd = options.allow_cmd.clone();
        let mut write_scope = options.write_scope.clone();
        let mut network = options.network.clone();
        if let Some(path) = &options.permissions {
            let text =
                std::fs::read_to_string(path).map_err(|error| format!("--permissions: {error}"))?;
            let value =
                kiana_json::parse(&text).map_err(|error| format!("--permissions: {error}"))?;
            allow_cmd.extend(strings(&value, &["allowCmd", "allow_cmd"])?);
            for raw in strings(&value, &["writeScope", "write_scope"])? {
                let path = PathBuf::from(raw);
                let path = if path.is_absolute() {
                    path
                } else {
                    options.project.join(path)
                };
                write_scope.push(path.canonicalize().map_err(|error| error.to_string())?);
            }
            network.extend(strings(&value, &["network"])?);
        }

        let mut allow = Vec::new();
        for raw in &allow_cmd {
            let spec = normalize_allow(raw)?;
            push_unique(&mut allow, spec);
        }
        let mut add_dirs = Vec::new();
        for dir in &write_scope {
            let dir = dir.canonicalize().map_err(|error| error.to_string())?;
            if !dir.is_dir() {
                return Err(format!("write scope is not a directory: {}", dir.display()));
            }
            push_unique(&mut add_dirs, dir.clone());
            push_unique(&mut allow, format!("path:actions=write:{}", dir.display()));
        }
        let mut network_domains = Vec::new();
        for host in &network {
            let host = host.trim();
            if host.is_empty() || host.eq_ignore_ascii_case("none") {
                continue;
            }
            let host = normalize_domain_host(host)
                .map_err(|error| format!("--network {host}: {}", error.message()))?;
            push_unique(&mut network_domains, host.clone());
            push_unique(&mut allow, format!("domain:{host}"));
        }
        for spec in &allow {
            let outcome = parse_rule_spec(spec, RuleDecision::Allow);
            let errors: Vec<String> = outcome
                .diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.severity == RuleSeverity::Error)
                .map(|diagnostic| diagnostic.summary())
                .collect();
            if outcome.rule.is_none() || !errors.is_empty() {
                return Err(format!(
                    "invalid permission declaration {spec}: {}",
                    if errors.is_empty() {
                        "no usable rule".to_owned()
                    } else {
                        errors.join("; ")
                    }
                ));
            }
        }
        let text = boundary_text(&add_dirs, &allow_cmd, &network_domains);
        Ok(Boundary {
            allow,
            add_dirs,
            network_domains,
            text,
        })
    }

    pub(super) fn permission_args(&self) -> Vec<String> {
        let mut args = vec!["--permission-mode".to_owned(), "default".to_owned()];
        for spec in &self.allow {
            args.push("--allow".to_owned());
            args.push(spec.clone());
        }
        for dir in &self.add_dirs {
            args.push("--add-dir".to_owned());
            args.push(dir.to_string_lossy().into_owned());
        }
        args
    }
}

/// The boundary text pinned into the brief before dispatch. Kept under the
/// 1024-byte note limit so `apply_boundary` does not cut it mid-sentence.
fn boundary_text(add_dirs: &[PathBuf], allow_cmd: &[String], network: &[String]) -> String {
    let dirs = if add_dirs.is_empty() {
        "无".to_owned()
    } else {
        add_dirs
            .iter()
            .map(|dir| dir.display().to_string())
            .collect::<Vec<_>>()
            .join("、")
    };
    let cmds = if allow_cmd.is_empty() {
        "无".to_owned()
    } else {
        allow_cmd.join("；")
    };
    let hosts = if network.is_empty() {
        "无".to_owned()
    } else {
        network.join("、")
    };
    let text = format!(
        "权限边界（派工前声明）：写范围={dirs}；允许命令={cmds}；网络={hosts}。\
         未声明的命令和路径不会执行，记为没做。"
    );
    truncate_chars(&text, 900)
}

fn truncate_chars(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

fn push_unique<T: PartialEq>(list: &mut Vec<T>, value: T) {
    if !list.contains(&value) {
        list.push(value);
    }
}

fn strings(value: &serde_json::Value, keys: &[&str]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for key in keys {
        let Some(field) = value.get(*key) else {
            continue;
        };
        match field {
            serde_json::Value::String(text) => out.push(text.clone()),
            serde_json::Value::Array(items) => {
                for item in items {
                    let text = item
                        .as_str()
                        .ok_or_else(|| format!("--permissions: {key} must be strings"))?;
                    out.push(text.to_owned());
                }
            }
            _ => return Err(format!("--permissions: {key} must be a string or a list")),
        }
    }
    Ok(out)
}

fn normalize_allow(raw: &str) -> Result<String, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("--allow-cmd needs a non-empty value".into());
    }
    let prefix = text
        .split_once([':', '='])
        .map(|(name, _)| name.to_ascii_lowercase())
        .filter(|name| KNOWN_PREFIXES.contains(&name.as_str()));
    let Some(prefix) = prefix else {
        return Ok(format!("command:{text}"));
    };
    if prefix == "path" {
        let value = &text[text.find([':', '=']).unwrap() + 1..];
        let value = value.trim();
        let prefix_path = match value.strip_prefix("actions=") {
            Some(rest) => rest.split_once(':').map(|(_, path)| path.trim()),
            None => Some(value),
        };
        if !prefix_path.is_some_and(|path| Path::new(path).is_absolute()) {
            return Err(format!(
                "--allow-cmd path rules need an absolute prefix: {text} (use --write-scope for directories)"
            ));
        }
    }
    Ok(text.to_owned())
}

/// Hook for #340: when unattended mode gets a shared network grant list,
/// `network_domains` is the place to plug the extra grants into the boundary.
#[allow(dead_code)]
pub(super) fn network_grants(boundary: &Boundary) -> Vec<String> {
    boundary.network_domains.clone()
}
