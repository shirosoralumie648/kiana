//! Scope is a user preference, never an instruction in the project being
//! uploaded. Resolve project aliases against the local Work registry.
use super::{
    Result, files, portable,
    snapshot::{self, Item},
};
use kiana_config::settings::schema::{BackupContent, BackupScope};
use kiana_protocol::mesh_sync::backup::MAX_STREAM;
use kiana_session::{personal_home::portfolio, workspace_home};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

const READ: &str = "无法安全读取备份来源，请检查文件和目录权限。";
const INVALID: &str = "请检查全局 backup 设置、项目别名和产物相对路径。";

#[derive(Default, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Policy {
    pub enabled: bool,
    pub scope: BackupScope,
    pub content: BackupContent,
    pub include_thinking: bool,
    projects: Vec<String>,
    artifacts: Vec<String>,
}
impl Policy {
    pub fn load(dir: &Path) -> Result<Self> {
        let data = match files::read(&dir.join("settings.json"), 4 * 1024 * 1024, false) {
            Ok(v) => v,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(_) => return Err(INVALID.into()),
        };
        let mut settings: Value = serde_json::from_slice(&data).map_err(|_| INVALID)?;
        if settings.get("backup").is_none() {
            return Ok(Self::default());
        }
        serde_json::from_value(settings["backup"].take()).map_err(|_| INVALID.into())
    }
    pub fn require(&self, dir: &Path) -> Result<()> {
        if self.enabled && &Self::load(dir)? == self {
            return Ok(());
        }
        Err(
            "备份已关闭或范围已变更，已停止上传。可用 kiana config set backup.enabled true 开启。"
                .into(),
        )
    }
    pub fn sources(&self, dir: &Path) -> Result<Vec<Source>> {
        self.require(dir)?;
        let registry = workspace_home::root(dir, None);
        let selected = self.scope == BackupScope::Projects;
        let names = if selected {
            if self.projects.is_empty() {
                return Err("请先在 backup.projects 填写已登记的项目别名。".into());
            }
            self.projects.clone()
        } else {
            portfolio::inspect(&registry)
                .ok()
                .and_then(|v| serde_json::from_value(v["projects"].clone()).ok())
                .unwrap_or_default()
        };
        let mut roots = BTreeMap::<String, PathBuf>::new();
        for alias in names {
            match portfolio::terminal_location(&registry, &alias) {
                Ok(root) => {
                    roots.insert(alias, root);
                }
                Err(_) if selected => return Err(INVALID.into()),
                Err(_) => {}
            }
        }
        if !selected {
            roots.insert("@personal".to_owned(), registry.join("personal-workspace"));
        }
        let mut sources = Vec::new();
        let sessions = dir.join("sessions");
        for folder in files::entries(&sessions).map_err(|_| READ)? {
            if !folder.is_dir() {
                continue;
            }
            for path in files::entries(&folder).map_err(|_| READ)? {
                if path.extension().is_some_and(|ext| ext == "jsonl") && path.is_file() {
                    sources.push(Source::Session {
                        path,
                        roots: roots.clone(),
                        selected,
                    });
                }
            }
        }
        for folder in files::entries(&registry).map_err(|_| READ)? {
            if folder
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(kiana_protocol::mesh_sync::backup::opaque)
            {
                let path = folder.join("session.jsonl");
                if path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                    sources.push(Source::Session {
                        path,
                        roots: roots.clone(),
                        selected,
                    });
                }
            }
        }
        if self.scope != BackupScope::Sessions {
            if !selected {
                roots.insert("@personal".into(), registry.join("personal-pm"));
            }
            for (alias, base) in &roots {
                for path in files::entries(&base.join("deliverables")).map_err(|_| READ)? {
                    if !path.is_file() {
                        continue;
                    }
                    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    let name = format!("deliverables/{name}");
                    if valid_file(&name) {
                        sources.push(Source::artifact(alias, base, &name));
                    }
                }
            }
            for raw in &self.artifacts {
                let (alias, name) = raw.split_once(':').ok_or(INVALID)?;
                let base = roots.get(alias).ok_or(INVALID)?;
                if !valid_file(name) {
                    return Err(INVALID.into());
                }
                if !name.starts_with("deliverables/") || name.matches('/').count() > 1 {
                    sources.push(Source::artifact(alias, base, name));
                }
            }
        }
        Ok(sources)
    }
}

fn valid_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.len() <= 1024
        && lower.split('/').all(files::safe_name)
        && ![
            "credential",
            "auth.json",
            "settings.json",
            "device-session",
            "token",
            "private-key",
            "secret",
            "memory/",
            "keyring",
            "password",
            "id_rsa",
        ]
        .iter()
        .any(|s| lower.contains(s))
        && matches!(
            lower.rsplit('.').next(),
            Some(
                "txt"
                    | "md"
                    | "rst"
                    | "pdf"
                    | "png"
                    | "jpg"
                    | "jpeg"
                    | "webp"
                    | "csv"
                    | "tsv"
                    | "docx"
                    | "pptx"
                    | "xlsx"
                    | "odt"
                    | "ods"
                    | "html"
                    | "svg"
                    | "rs"
                    | "py"
                    | "ts"
                    | "js"
                    | "css"
                    | "go"
                    | "java"
                    | "cpp"
                    | "h"
            )
        )
}

pub(super) enum Source {
    Session {
        path: PathBuf,
        roots: BTreeMap<String, PathBuf>,
        selected: bool,
    },
    Artifact {
        alias: String,
        base: PathBuf,
        name: String,
    },
}
impl Source {
    fn artifact(alias: &str, base: &Path, name: &str) -> Self {
        Self::Artifact {
            alias: alias.into(),
            base: base.into(),
            name: name.into(),
        }
    }
    pub fn read(self, dir: &Path, policy: &Policy) -> Result<Option<(Item, Vec<u8>)>> {
        let data = match self {
            Self::Session {
                path,
                roots,
                selected,
            } => {
                let relative = path.strip_prefix(dir).map_err(|_| READ)?;
                let bytes = files::relative(dir, relative, MAX_STREAM).map_err(|_| READ)?;
                let Some(head) = bytes
                    .split(|b| *b == b'\n')
                    .next()
                    .and_then(|b| serde_json::from_slice::<Value>(b).ok())
                else {
                    return Ok(None);
                };
                let Some(cwd) = head["cwd"].as_str().map(Path::new) else {
                    return Ok(None);
                };
                if !cwd.is_absolute() || snapshot::private(&head) {
                    return Ok(None);
                }
                // Check the physical session bucket as well as its own header.
                // A copied journal from a different project is not eligible.
                let bucket = kiana_session_core::session_manager::get_default_session_dir_path(
                    &cwd.to_string_lossy(),
                    &dir.to_string_lossy(),
                );
                let workspace = workspace_home::directory(&workspace_home::root(dir, None), cwd)
                    .map_err(|_| READ)?;
                if path.parent() != Some(Path::new(&bucket))
                    && path != workspace.join("session.jsonl")
                {
                    return Ok(None);
                }
                let alias = roots
                    .iter()
                    .find(|(_, p)| p == &cwd)
                    .map(|(alias, _)| alias.as_str())
                    .unwrap_or_default();
                if selected && alias.is_empty() {
                    return Ok(None);
                }
                let Some((item, mut payload)) = snapshot::transcript(&bytes, alias, dir, policy)
                else {
                    return Ok(None);
                };
                if policy.content == BackupContent::Full && policy.scope != BackupScope::Sessions {
                    super::archives::append(dir, &path, &head, &bytes, &mut payload)?;
                }
                Some((item, payload))
            }
            Self::Artifact { alias, base, name } => {
                if !valid_file(&name) {
                    return Err(INVALID.into());
                }
                if portable::credential(&alias) || portable::credential(&name) {
                    return Ok(None);
                }
                let raw = files::relative(&base, Path::new(&name), MAX_STREAM).map_err(|_| READ)?;
                // Do not automatically copy exported recovery keys, SSH keys
                // or a cloud login even when accidentally named as a report.
                if [
                    b"KIANA-RECOVERY-V1".as_slice(),
                    b"PRIVATE KEY-----",
                    b"kds1.",
                ]
                .into_iter()
                .any(|s| raw.windows(s.len()).any(|w| w == s))
                    || std::str::from_utf8(&raw).is_ok_and(portable::credential)
                {
                    return Ok(None);
                }
                let item = Item::Artifact {
                    project: alias,
                    name,
                };
                let mut bytes = item.encode();
                bytes.extend(raw);
                Some((item, bytes))
            }
        };
        if data
            .as_ref()
            .is_some_and(|(_, v)| v.len() as u64 > MAX_STREAM)
        {
            return Err("单份备份超出 128 MiB 上限。".into());
        }
        Ok(data)
    }
}
