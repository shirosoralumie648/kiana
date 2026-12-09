//! Trusted host configuration for reusable sandbox policies.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::proxy::{ManagedProxyConfig, ProxyError, ProxyPreset};
use crate::{SandboxLaunchConfig, SandboxManager, SandboxPolicy};

mod parser;

use parser::Parser;

const MAX_CONFIG_BYTES: usize = 64 * 1024;
const MAX_INHERITANCE_DEPTH: usize = 32;
const MAX_INHERITANCE_STEPS: usize = 128;

/// An exact program and argv sequence eligible for separate host approval.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxExclude {
    program: PathBuf,
    args: Vec<String>,
}

impl SandboxExclude {
    pub fn matches(&self, program: &Path, args: &[String]) -> bool {
        self.program == program && self.args == args
    }
}

/// Configuration inputs are trusted host policy. Never load an unapproved
/// repository's sandbox.toml into its own launch policy.
#[derive(Debug)]
pub struct SandboxToml {
    policy: SandboxPolicy,
    excluded: Vec<SandboxExclude>,
}

#[derive(Debug, thiserror::Error)]
pub enum SandboxTomlError {
    #[error("cannot read sandbox.toml: {0}")]
    Io(#[from] io::Error),
    #[error("invalid sandbox.toml: {0}")]
    Invalid(String),
    #[error("invalid sandbox.toml proxy rule: {0}")]
    Proxy(#[from] ProxyError),
}

impl SandboxToml {
    /// Load the file named by the host. Relative policy paths are based on cwd.
    pub fn load(path: &Path, cwd: &Path) -> Result<Self, SandboxTomlError> {
        let mut input = String::new();
        std::fs::File::open(path)?
            .take((MAX_CONFIG_BYTES + 1) as u64)
            .read_to_string(&mut input)?;
        Self::parse(&input, cwd)
    }

    /// Parse the root policy and named inheritance tables.
    ///
    /// The root may also be declared as `[sandbox]`. Named policies live in
    /// `[presets.NAME]`. `extends` accepts a name or an ordered array of names.
    /// List rules accumulate. Repeated scalar settings follow the child policy.
    pub fn parse(input: &str, cwd: &Path) -> Result<Self, SandboxTomlError> {
        if input.len() > MAX_CONFIG_BYTES {
            return Err(invalid("configuration exceeds 64 KiB"));
        }
        let tables = Parser::new(input).tables()?;
        let mut config = EffectiveConfig::default();
        let root = tables.get("").cloned().unwrap_or_default();
        config.apply(root, &tables, &mut Vec::new())?;
        config.build(cwd)
    }

    pub fn policy(&self) -> &SandboxPolicy {
        &self.policy
    }

    pub fn excluded(&self) -> &[SandboxExclude] {
        &self.excluded
    }

    /// Construct a manager from host-validated configuration.
    pub fn manager(&self, cwd: PathBuf, launch: SandboxLaunchConfig) -> SandboxManager {
        SandboxManager::from_config(self.policy.clone(), cwd, launch)
    }

    /// Attach the host certificate verifier after loading policy settings.
    pub fn set_proxy_tls_connector(
        &mut self,
        connector: std::sync::Arc<dyn crate::proxy::ProxyTlsConnector>,
    ) {
        if let Some(mut proxy) = self.policy.managed_proxy().cloned() {
            proxy.set_tls_connector(connector);
            self.policy = self.policy.clone().with_managed_proxy(proxy);
        }
    }

    /// Launch one configured exception after the host has approved its exact argv.
    /// Ordinary manager launches always enforce the normal sandbox policy.
    pub fn spawn_approved_exception(
        &self,
        cwd: &Path,
        program: &str,
        args: &[String],
        options: &crate::SpawnOptions,
    ) -> Result<crate::RelayedChild, crate::SandboxError> {
        let path = Path::new(program);
        if !self.excluded.iter().any(|rule| rule.matches(path, args)) {
            return Err(crate::SandboxError::Unavailable {
                policy: self.policy.label(),
                reason: "the exact executable and arguments are absent from sandbox.excluded"
                    .into(),
            });
        }
        let resolved = crate::resolve_real_path(path).map_err(crate::SandboxError::Spawn)?;
        let executable = resolved
            .to_str()
            .ok_or_else(|| crate::SandboxError::NonUtf8Path(resolved.clone()))?;
        if !resolved.is_file()
            || self.policy.writable_roots().iter().any(|root| {
                crate::resolve_real_path(root).map_or(true, |root| {
                    crate::path_is_within(&root, &resolved, crate::case_insensitive_filesystem())
                })
            })
        {
            return Err(crate::SandboxError::Unavailable {
                policy: self.policy.label(),
                reason:
                    "an approved exception requires an executable outside sandbox writable roots"
                        .into(),
            });
        }
        SandboxManager::disabled(
            self.policy.clone().with_network_access(false),
            cwd.to_path_buf(),
        )
        .spawn_relayed(executable, args, options)
    }
}

impl SandboxManager {
    /// Load an explicitly trusted sandbox.toml and select the requested backend.
    pub fn from_toml(
        path: &Path,
        cwd: PathBuf,
        launch: SandboxLaunchConfig,
    ) -> Result<Self, SandboxTomlError> {
        Ok(SandboxToml::load(path, &cwd)?.manager(cwd, launch))
    }
}

#[derive(Clone, Debug)]
enum Value {
    Text(String),
    Bool(bool),
    List(Vec<Value>),
}

impl Value {
    fn text(self) -> Result<String, SandboxTomlError> {
        match self {
            Self::Text(value) => Ok(value),
            _ => Err(invalid("expected a string")),
        }
    }

    fn list(self) -> Result<Vec<Self>, SandboxTomlError> {
        match self {
            Self::List(values) => Ok(values),
            _ => Err(invalid("expected an array")),
        }
    }

    fn strings(self) -> Result<Vec<String>, SandboxTomlError> {
        self.list()?.into_iter().map(Self::text).collect()
    }

    fn boolean(self) -> Result<bool, SandboxTomlError> {
        match self {
            Self::Bool(value) => Ok(value),
            _ => Err(invalid("expected a boolean")),
        }
    }
}

type Table = BTreeMap<String, Value>;
type Tables = BTreeMap<String, Table>;

#[derive(Default)]
struct EffectiveConfig {
    mode: Option<String>,
    proxy_enabled: bool,
    enterprise_proxy: bool,
    worktree_writes: bool,
    proxy: ManagedProxyConfig,
    writable: Vec<String>,
    unreadable: Vec<String>,
    excluded: Vec<SandboxExclude>,
    inheritance_steps: usize,
}

impl EffectiveConfig {
    fn apply(
        &mut self,
        mut table: Table,
        tables: &Tables,
        stack: &mut Vec<String>,
    ) -> Result<(), SandboxTomlError> {
        if let Some(extends) = table.remove("extends") {
            let parents = match extends {
                Value::Text(name) => vec![name],
                list => list.strings()?,
            };
            for parent in parents {
                self.inherit(parent, tables, stack)?;
            }
        }
        for (key, value) in table {
            match key.as_str() {
                "mode" => self.mode = Some(value.text()?),
                "network" => {
                    self.proxy_enabled = match value.text()?.as_str() {
                        "disabled" => false,
                        "proxy-only" => true,
                        _ => return Err(invalid("network must be disabled or proxy-only")),
                    };
                }
                "writableRoots" => self.writable.extend(value.strings()?),
                "denyRead" => self.unreadable.extend(value.strings()?),
                "allowedDomains" => {
                    for domain in value.strings()? {
                        self.proxy.add_allowed_domain(&domain)?;
                    }
                }
                "deniedDomains" => {
                    for domain in value.strings()? {
                        self.proxy.add_denied_domain(&domain)?;
                    }
                }
                "allowHttp" => {
                    for domain in value.strings()? {
                        self.proxy.allow_http(&domain)?;
                    }
                }
                "proxyPresets" => {
                    for name in value.strings()? {
                        let preset = match name.as_str() {
                            "rust-crates" => ProxyPreset::RustCrates,
                            "npm" => ProxyPreset::Npm,
                            "pypi" => ProxyPreset::PyPi,
                            "github" => ProxyPreset::GitHub,
                            "dev-packages" => ProxyPreset::DevPackages,
                            _ => return Err(invalid(format!("unknown proxy preset {name:?}"))),
                        };
                        self.proxy.add_preset(preset);
                    }
                }
                "enterpriseProxy" => self.enterprise_proxy = value.boolean()?,
                "gitWorktreeWrites" => self.worktree_writes = value.boolean()?,
                "excluded" => {
                    for rule in value.list()? {
                        let argv = rule.strings()?;
                        let (program, args) = argv
                            .split_first()
                            .ok_or_else(|| invalid("excluded command cannot be empty"))?;
                        let program = PathBuf::from(program);
                        if !program.is_absolute() {
                            return Err(invalid(
                                "excluded command requires an absolute executable path",
                            ));
                        }
                        let rule = SandboxExclude {
                            program,
                            args: args.to_vec(),
                        };
                        if !self.excluded.contains(&rule) {
                            self.excluded.push(rule);
                        }
                    }
                }
                _ => return Err(invalid(format!("unknown key {key:?}"))),
            }
        }
        Ok(())
    }

    fn inherit(
        &mut self,
        name: String,
        tables: &Tables,
        stack: &mut Vec<String>,
    ) -> Result<(), SandboxTomlError> {
        self.inheritance_steps += 1;
        if stack.contains(&name)
            || stack.len() >= MAX_INHERITANCE_DEPTH
            || self.inheritance_steps > MAX_INHERITANCE_STEPS
        {
            return Err(invalid(format!(
                "cyclic or too deep inheritance at {name:?}"
            )));
        }
        if let Some(table) = tables.get(&name) {
            stack.push(name);
            let result = self.apply(table.clone(), tables, stack);
            stack.pop();
            return result;
        }
        match name.as_str() {
            "strict" | "read-only" => {
                self.mode = Some("read-only".to_owned());
                self.proxy_enabled = false;
                self.worktree_writes = false;
            }
            "offline" | "workspace" => {
                self.mode = Some("workspace-write".to_owned());
                self.proxy_enabled = false;
                self.worktree_writes = name == "offline";
            }
            "dev-packages" => {
                self.mode = Some("workspace-write".to_owned());
                self.proxy_enabled = true;
                self.worktree_writes = true;
                self.proxy.add_preset(ProxyPreset::DevPackages);
            }
            _ => return Err(invalid(format!("unknown preset {name:?}"))),
        }
        Ok(())
    }

    fn build(mut self, cwd: &Path) -> Result<SandboxToml, SandboxTomlError> {
        let cwd = std::path::absolute(cwd)?;
        let mut policy = match self.mode.as_deref().unwrap_or("workspace-write") {
            "read-only" if self.writable.is_empty() => SandboxPolicy::read_only(),
            "read-only" => return Err(invalid("read-only mode cannot have writableRoots")),
            "workspace-write" => {
                let mut roots = vec![cwd.clone()];
                for root in self.writable {
                    let root = cwd.join(root);
                    if !roots.contains(&root) {
                        roots.push(root);
                    }
                }
                SandboxPolicy::workspace_write_with_roots(roots)
            }
            _ => return Err(invalid("mode must be read-only or workspace-write")),
        };
        if self.worktree_writes {
            policy = policy.with_git_worktree_writes();
        }
        policy = policy.with_unreadable_paths(
            self.unreadable
                .into_iter()
                .map(|path| cwd.join(path))
                .collect(),
        );
        if self.proxy_enabled {
            if self.enterprise_proxy {
                self.proxy.use_enterprise_upstreams_from_env()?;
            }
            policy = policy.with_managed_proxy(self.proxy);
        }
        Ok(SandboxToml {
            policy,
            excluded: self.excluded,
        })
    }
}

fn invalid(message: impl Into<String>) -> SandboxTomlError {
    SandboxTomlError::Invalid(message.into())
}
