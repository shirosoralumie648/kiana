//! Local routing hints for one-card terminal launches. A saved location
//! cannot authorize a claim. Never expose these paths in portfolio views,
//! prompts, sync data, or the browser's list of launch permissions.
use super::*;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Locations {
    version: u32,
    profile: String,
    paths: BTreeMap<String, PathBuf>,
}

impl Locations {
    fn read(root: &Path, state: &Portfolio) -> Result<Self> {
        let path = directory(root).join("project-paths.json");
        let bytes = match private_bytes(&path, MAX_BYTES) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(Self {
                    version: 1,
                    profile: state.profile.clone(),
                    paths: BTreeMap::new(),
                });
            }
            Err(e) => return Err(error(e)),
        };
        let mut data: Self = serde_json::from_slice(&bytes).map_err(error)?;
        if data.version != 1 || data.profile != state.profile || data.paths.len() > MAX_PROJECTS {
            return Err("项目目录索引与当前个人档案不匹配。".into());
        }
        data.paths
            .retain(|alias, path| state.projects.contains_key(alias) && path.is_absolute());
        Ok(data)
    }
}

/// Called with portfolio.lock held. A crash between writes can leave a
/// missing or obsolete hint, never a different valid directory binding.
pub(super) fn remember(
    root: &Path,
    state: &Portfolio,
    alias: &str,
    project: Option<&Path>,
) -> Result<()> {
    let mut locations = Locations::read(root, state)?;
    if let Some(project) = project {
        let path = project.canonicalize().map_err(error)?;
        if state.projects.get(alias) != Some(&binding(&path)?) {
            return Err("项目目录已改变，请重新登记。".into());
        }
        locations.paths.insert(alias.into(), path);
    } else {
        locations.paths.remove(alias);
    }
    let bytes = private_json(&locations).map_err(error)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("项目目录索引过大。".into());
    }
    write_atomic(
        &directory(root).join("project-paths.json"),
        &bytes,
        AtomicWriteMode::Private,
    )
    .map_err(error)
}

/// The native terminal can offer an explicit, single-ticket confirmation.
/// Absent hints (including older registrations) require link or --project-dir.
pub fn terminal_location(root: &Path, alias: &str) -> Result<PathBuf> {
    let state = projection::snapshot(root)?;
    let path = Locations::read(root, &state)?
        .paths
        .remove(alias)
        .ok_or("没有当前项目的本机目录记录。")?;
    if path.canonicalize().map_err(error)? != path
        || state.projects.get(alias) != Some(&binding(&path)?)
    {
        return Err("项目目录已变化，请重新登记。".into());
    }
    Ok(path)
}
