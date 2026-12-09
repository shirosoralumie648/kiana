//! Discovers installed language servers for workspace file types and supplies install hints.

use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::config::{DiscoveryPolicy, matches_file_type};
use crate::{LspConfig, LspServerConfig};

const TYPESCRIPT_EXTENSIONS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];
const TYPESCRIPT_MARKERS: &[&str] = &["tsconfig.json", "jsconfig.json", "package.json"];
const PYTHON_EXTENSIONS: &[&str] = &["py", "pyi", "pyw"];
const PYTHON_MARKERS: &[&str] = &[
    "pyrightconfig.json",
    "pyproject.toml",
    "setup.py",
    "setup.cfg",
    "requirements.txt",
];
const RUBY_EXTENSIONS: &[&str] = &["rb", "rake", "gemspec", "Gemfile", "Rakefile"];
const RUBY_MARKERS: &[&str] = &["Gemfile", ".ruby-version", ".solargraph.yml", "Rakefile"];
const CSHARP_MARKERS: &[&str] = &[
    "global.json",
    "Directory.Build.props",
    "omnisharp.json",
    ".git",
];
const NODE_BIN: &[&str] = &["node_modules/.bin"];
const PYTHON_BIN: &[&str] = &[".venv/bin", "venv/bin"];
const RUBY_BIN: &[&str] = &["vendor/bundle/bin"];

const PRESETS: &[Preset] = &[
    Preset {
        name: "rust-analyzer",
        install: "rustup component add rust-analyzer",
        args: &[],
        extensions: &["rs"],
        root_markers: &["Cargo.toml", "rust-project.json"],
        local_dirs: &[],
    },
    Preset {
        name: "typescript-language-server",
        install: "npm install -g typescript-language-server typescript",
        args: &["--stdio"],
        extensions: TYPESCRIPT_EXTENSIONS,
        root_markers: TYPESCRIPT_MARKERS,
        local_dirs: NODE_BIN,
    },
    Preset {
        name: "pyright-langserver",
        install: "pip install pyright",
        args: &["--stdio"],
        extensions: PYTHON_EXTENSIONS,
        root_markers: PYTHON_MARKERS,
        local_dirs: PYTHON_BIN,
    },
    Preset {
        name: "basedpyright-langserver",
        install: "pip install basedpyright",
        args: &["--stdio"],
        extensions: PYTHON_EXTENSIONS,
        root_markers: PYTHON_MARKERS,
        local_dirs: PYTHON_BIN,
    },
    Preset {
        name: "gopls",
        install: "go install golang.org/x/tools/gopls@latest",
        args: &[],
        extensions: &["go"],
        root_markers: &["go.mod", "go.work"],
        local_dirs: &[],
    },
    Preset {
        name: "clangd",
        install: "sudo apt install clangd",
        args: &["--background-index"],
        extensions: &[
            "c", "cc", "cpp", "cxx", "c++", "h", "hh", "hpp", "hxx", "h++", "inl", "ipp", "tpp",
            "cppm", "ixx", "cu", "cuh", "m", "mm",
        ],
        root_markers: &[
            "compile_commands.json",
            "compile_flags.txt",
            ".clangd",
            "CMakeLists.txt",
            "Makefile",
        ],
        local_dirs: &[],
    },
    Preset {
        name: "jdtls",
        install: "brew install jdtls",
        args: &[],
        extensions: &["java"],
        root_markers: &[
            "pom.xml",
            "build.gradle",
            "build.gradle.kts",
            "settings.gradle",
            ".project",
        ],
        local_dirs: &[],
    },
    Preset {
        name: "ruby-lsp",
        install: "gem install ruby-lsp",
        args: &[],
        extensions: RUBY_EXTENSIONS,
        root_markers: RUBY_MARKERS,
        local_dirs: RUBY_BIN,
    },
    Preset {
        name: "solargraph",
        install: "gem install solargraph",
        args: &["stdio"],
        extensions: RUBY_EXTENSIONS,
        root_markers: RUBY_MARKERS,
        local_dirs: RUBY_BIN,
    },
    Preset {
        name: "csharp-ls",
        install: "dotnet tool install --global csharp-ls",
        args: &[],
        extensions: &["cs", "csx"],
        root_markers: CSHARP_MARKERS,
        local_dirs: &[],
    },
    Preset {
        name: "omnisharp",
        install: "nix profile install nixpkgs#omnisharp-roslyn",
        args: &["--languageserver", "--encoding", "utf-8"],
        extensions: &["cs", "csx"],
        root_markers: CSHARP_MARKERS,
        local_dirs: &[],
    },
    Preset {
        name: "zls",
        install: "brew install zls",
        args: &[],
        extensions: &["zig"],
        root_markers: &["build.zig", "build.zig.zon", "zls.json"],
        local_dirs: &[],
    },
    Preset {
        name: "lua-language-server",
        install: "brew install lua-language-server",
        args: &[],
        extensions: &["lua"],
        root_markers: &[".luarc.json", ".luarc.jsonc", ".luacheckrc", "stylua.toml"],
        local_dirs: &[],
    },
    Preset {
        name: "kotlin-lsp",
        install: "brew install --cask kotlin-lsp",
        args: &["--stdio"],
        extensions: &["kt", "kts"],
        root_markers: &[
            "build.gradle",
            "build.gradle.kts",
            "settings.gradle",
            "settings.gradle.kts",
            "pom.xml",
        ],
        local_dirs: &[],
    },
    Preset {
        name: "intelephense",
        install: "npm install -g intelephense",
        args: &["--stdio"],
        extensions: &["php", "phtml"],
        root_markers: &["composer.json", "composer.lock"],
        local_dirs: NODE_BIN,
    },
    Preset {
        name: "sourcekit-lsp",
        install: "xcode-select --install",
        args: &[],
        extensions: &["swift"],
        root_markers: &["Package.swift", "compile_commands.json"],
        local_dirs: &[],
    },
    Preset {
        name: "bash-language-server",
        install: "npm install -g bash-language-server",
        args: &["start"],
        extensions: &["sh", "bash", "zsh", ".bashrc", ".bash_profile", ".zshrc"],
        root_markers: &[".git"],
        local_dirs: NODE_BIN,
    },
    Preset {
        name: "yaml-language-server",
        install: "npm install -g yaml-language-server",
        args: &["--stdio"],
        extensions: &["yaml", "yml"],
        root_markers: &[".git"],
        local_dirs: NODE_BIN,
    },
    Preset {
        name: "svelteserver",
        install: "npm install -g svelte-language-server",
        args: &["--stdio"],
        extensions: &["svelte"],
        root_markers: &["svelte.config.js", "svelte.config.mjs", "package.json"],
        local_dirs: NODE_BIN,
    },
    Preset {
        name: "ruff",
        install: "pip install ruff",
        args: &["server"],
        extensions: PYTHON_EXTENSIONS,
        root_markers: &["ruff.toml", ".ruff.toml", "pyproject.toml"],
        local_dirs: PYTHON_BIN,
    },
    Preset {
        name: "biome",
        install: "npm install -g @biomejs/biome",
        args: &["lsp-proxy"],
        extensions: TYPESCRIPT_EXTENSIONS,
        root_markers: &["biome.json", "biome.jsonc", "package.json"],
        local_dirs: NODE_BIN,
    },
];

struct Preset {
    name: &'static str,
    install: &'static str,
    args: &'static [&'static str],
    extensions: &'static [&'static str],
    root_markers: &'static [&'static str],
    local_dirs: &'static [&'static str],
}

impl Preset {
    fn supports_path(&self, path: &Path) -> bool {
        self.extensions
            .iter()
            .any(|candidate| matches_file_type(candidate, path))
    }

    async fn resolve(&self, search: &SearchPath, file: Option<&Path>) -> Option<LspServerConfig> {
        let mut config = LspServerConfig::new(self.name);
        config.args = self.args.iter().map(ToString::to_string).collect();
        config.file_extensions = self.extensions.iter().map(ToString::to_string).collect();
        config.root_markers = self.root_markers.iter().map(ToString::to_string).collect();
        config.command = search.executable(self, &config, file).await?;
        Some(config)
    }
}

pub(crate) fn extensions_for_name(name: &str) -> Option<&'static [&'static str]> {
    PRESETS
        .iter()
        .find(|preset| preset.name == name)
        .map(|preset| preset.extensions)
}

pub(crate) fn install_for_path(path: &Path) -> Option<(&'static str, &'static str)> {
    PRESETS
        .iter()
        .find(|preset| preset.supports_path(path))
        .map(|preset| (preset.name, preset.install))
}

pub(crate) fn command_matches_name(command: &str, name: &str) -> bool {
    let path = Path::new(command);
    let extension = path.extension().and_then(OsStr::to_str);
    let basename = match extension.map(str::to_ascii_lowercase).as_deref() {
        Some("exe" | "cmd" | "bat") => path.file_stem(),
        _ => path.file_name(),
    };
    basename
        .and_then(OsStr::to_str)
        .is_some_and(|file| file.eq_ignore_ascii_case(name))
}

pub(crate) fn install_for_command(command: &str) -> Option<&'static str> {
    PRESETS
        .iter()
        .find(|preset| command_matches_name(command, preset.name))
        .map(|preset| preset.install)
}

pub(crate) async fn discover(workspace_root: &Path, policy: DiscoveryPolicy) -> LspConfig {
    let mut config = LspConfig::default();
    let path = env::var_os("PATH").unwrap_or_default();
    if let Some(search) = SearchPath::new(workspace_root, &path, policy).await {
        for preset in PRESETS {
            if let Some(server) = preset.resolve(&search, None).await {
                config.servers.insert(preset.name.to_owned(), server);
            }
        }
    }
    config
}

pub(crate) async fn discover_for_file(
    path: &Path,
    workspace_root: &Path,
    policy: DiscoveryPolicy,
    excluded: impl Fn(&str) -> bool + Send,
) -> Option<(&'static str, LspServerConfig)> {
    discover_all_for_file(path, workspace_root, policy, excluded)
        .await
        .into_iter()
        .next()
}

pub(crate) async fn discover_all_for_file(
    path: &Path,
    workspace_root: &Path,
    policy: DiscoveryPolicy,
    excluded: impl Fn(&str) -> bool + Send,
) -> Vec<(&'static str, LspServerConfig)> {
    discover_for_file_on_path(
        path,
        workspace_root,
        &env::var_os("PATH").unwrap_or_default(),
        policy,
        excluded,
    )
    .await
}

async fn discover_for_file_on_path(
    path: &Path,
    workspace_root: &Path,
    search_path: &OsStr,
    policy: DiscoveryPolicy,
    excluded: impl Fn(&str) -> bool + Send,
) -> Vec<(&'static str, LspServerConfig)> {
    let presets: Vec<_> = PRESETS
        .iter()
        .filter(|preset| !excluded(preset.name) && preset.supports_path(path))
        .collect();
    if presets.is_empty() {
        return Vec::new();
    }
    let Some(search) = SearchPath::new(workspace_root, search_path, policy).await else {
        return Vec::new();
    };
    let mut discovered = Vec::new();
    for preset in presets {
        if let Some(config) = preset.resolve(&search, Some(path)).await {
            discovered.push((preset.name, config));
        }
    }
    discovered.sort_by_key(|(name, config)| {
        (
            matches!(*name, "ruff" | "biome"),
            !Path::new(&config.command).starts_with(&search.workspace),
        )
    });
    discovered
}

struct SearchPath {
    workspace_root: PathBuf,
    workspace: PathBuf,
    directories: Vec<PathBuf>,
    #[cfg(unix)]
    allow_local: bool,
}

impl SearchPath {
    async fn new(workspace_root: &Path, path: &OsStr, policy: DiscoveryPolicy) -> Option<Self> {
        #[cfg(not(unix))]
        let _ = policy;
        let workspace_root = std::path::absolute(workspace_root).ok()?;
        let workspace = tokio::fs::canonicalize(&workspace_root).await.ok()?;
        let mut directories = Vec::new();
        for directory in env::split_paths(path) {
            if !directory.is_absolute()
                || directory.starts_with(&workspace_root)
                || directory.starts_with(&workspace)
            {
                continue;
            }
            if let Ok(resolved) = tokio::fs::canonicalize(&directory).await
                && !resolved.starts_with(&workspace)
                && !directories.contains(&resolved)
                && (resolved == directory || !through_workspace(&directory, &workspace).await)
            {
                directories.push(resolved);
            }
        }
        Some(Self {
            workspace_root,
            #[cfg(unix)]
            allow_local: policy == DiscoveryPolicy::TrustedWorkspace
                && safe_workspace_ancestry(&workspace).await,
            workspace,
            directories,
        })
    }

    async fn executable(
        &self,
        preset: &Preset,
        config: &LspServerConfig,
        file: Option<&Path>,
    ) -> Option<String> {
        #[cfg(unix)]
        if self.allow_local
            && !preset.local_dirs.is_empty()
            && let Some(local) = self.local_executable(preset, config, file).await
        {
            return Some(local);
        }
        #[cfg(not(unix))]
        let _ = (config, file, preset.local_dirs, &self.workspace_root);

        self.system_executable(preset.name).await
    }

    async fn system_executable(&self, name: &str) -> Option<String> {
        #[cfg(windows)]
        const SUFFIXES: &[&str] = &[".exe", ".cmd", ".bat"];
        #[cfg(not(windows))]
        const SUFFIXES: &[&str] = &[""];

        let names: &[&str] = if name == "omnisharp" {
            &["omnisharp", "OmniSharp"]
        } else {
            std::slice::from_ref(&name)
        };
        for directory in &self.directories {
            for name in names {
                for suffix in SUFFIXES {
                    let path = directory.join(format!("{name}{suffix}"));
                    let Ok(target) = tokio::fs::canonicalize(&path).await else {
                        continue;
                    };
                    if !target.starts_with(&self.workspace)
                        && let Ok(metadata) = tokio::fs::metadata(target).await
                        && is_executable(&metadata)
                        && let Ok(command) = path.into_os_string().into_string()
                    {
                        // Keep the executable's name for multicall binaries such as rustup.
                        return Some(command);
                    }
                }
            }
        }
        None
    }

    #[cfg(unix)]
    async fn local_executable(
        &self,
        preset: &Preset,
        config: &LspServerConfig,
        file: Option<&Path>,
    ) -> Option<String> {
        let project = if let Some(file) = file {
            let file = self.workspace_root.join(file);
            let parent = tokio::fs::canonicalize(file.parent()?).await.ok()?;
            if !parent.starts_with(&self.workspace)
                || tokio::fs::canonicalize(&file)
                    .await
                    .is_ok_and(|path| !path.starts_with(&self.workspace))
            {
                return None;
            }
            config
                .resolve_project_root(&parent.join(file.file_name()?), &self.workspace)
                .await
        } else {
            self.workspace.clone()
        };

        let roots = std::iter::once(project.as_path())
            .chain((project != self.workspace).then_some(self.workspace.as_path()));
        for root in roots {
            for directory in preset.local_dirs {
                let candidate = root.join(directory).join(preset.name);
                if let Some(path) = resolve_local_executable(&self.workspace, &candidate).await
                    && let Ok(command) = path.into_os_string().into_string()
                {
                    return Some(command);
                }
            }
        }
        None
    }
}

/// Outside the workspace, a sticky shared directory such as `/tmp` protects each child entry.
/// Inside the workspace, every directory and the executable itself must reject world writes.
#[cfg(unix)]
async fn safe_workspace_ancestry(workspace: &Path) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    // A sandbox can map the system root owner to a nonzero UID.
    let Ok(system_root) = tokio::fs::symlink_metadata("/").await else {
        return false;
    };
    let mut owner = None;
    for directory in workspace.ancestors() {
        let Ok(metadata) = tokio::fs::symlink_metadata(directory).await else {
            return false;
        };
        let workspace_owner = *owner.get_or_insert(metadata.uid());
        let mode = metadata.permissions().mode();
        let trusted_sticky = directory != workspace
            && mode & 0o1000 != 0
            && [0, system_root.uid(), workspace_owner].contains(&metadata.uid());
        if !metadata.is_dir() || (mode & 0o002 != 0 && !trusted_sticky) {
            return false;
        }
    }
    true
}

/// Validates every component of both the installation path and any symlink target, including
/// npm's relative `.bin` links. Returns a path without symlinks for process startup.
#[cfg(unix)]
async fn resolve_local_executable(workspace: &Path, candidate: &Path) -> Option<PathBuf> {
    use std::collections::VecDeque;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Component;

    let components = |path: &Path| {
        path.components()
            .map(|part| part.as_os_str().to_owned())
            .collect::<VecDeque<_>>()
    };
    let mut remaining = components(candidate.strip_prefix(workspace).ok()?);
    let mut directory = workspace.to_owned();
    let mut symlinks = 0;
    while let Some(part) = remaining.pop_front() {
        match Path::new(&part).components().next()? {
            Component::CurDir => continue,
            Component::ParentDir if directory != workspace => {
                directory.pop();
                continue;
            }
            Component::Normal(_) => {}
            _ => return None,
        }
        let path = directory.join(part);
        let metadata = tokio::fs::symlink_metadata(&path).await.ok()?;
        if metadata.is_symlink() {
            symlinks += 1;
            if symlinks > 40 {
                return None;
            }
            let target = tokio::fs::read_link(&path).await.ok()?;
            let mut target_parts = if target.is_absolute() {
                directory = workspace.to_owned();
                components(target.strip_prefix(workspace).ok()?)
            } else {
                components(&target)
            };
            target_parts.append(&mut remaining);
            remaining = target_parts;
            continue;
        }
        if metadata.permissions().mode() & 0o002 != 0 {
            return None;
        }
        if remaining.is_empty() {
            return (is_executable(&metadata)
                && tokio::fs::canonicalize(candidate).await.ok()? == path)
                .then_some(path);
        }
        if !metadata.is_dir() {
            return None;
        }
        directory = path;
    }
    None
}

async fn through_workspace(directory: &Path, workspace: &Path) -> bool {
    for ancestor in directory.ancestors().skip(1) {
        if tokio::fs::canonicalize(ancestor)
            .await
            .is_ok_and(|resolved| resolved.starts_with(workspace))
        {
            return true;
        }
    }
    false
}

fn is_executable(metadata: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests;
