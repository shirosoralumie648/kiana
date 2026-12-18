//! Pin eligible upstream locations at launch. These registrations only
//! authorize version checks and never make a project an execution target.
use super::*;
use kiana_session::personal_home::portfolio::{ProjectLink, project_link};

pub(super) struct Locations(BTreeMap<String, (PathBuf, ProjectLink)>);

impl Locations {
    pub(super) fn new(root: &Path, dirs: &[String]) -> Result<Self, String> {
        let mut sources = Self(BTreeMap::new());
        for dir in dirs {
            sources.register(root, Path::new(dir), false)?;
        }
        Ok(sources)
    }

    pub(super) fn register(&mut self, root: &Path, dir: &Path, repeat: bool) -> Result<(), String> {
        let path = dir.canonicalize().map_err(|_| "项目目录不可用。")?;
        let link = project_link(root, &path)?;
        if let Some((prior, original)) = self.0.get(&link.alias) {
            if repeat && prior == &path && original == &link {
                return Ok(());
            }
            return Err("同一上游目录只需指定一次。".into());
        }
        self.0.insert(link.alias.clone(), (path, link));
        Ok(())
    }

    pub(super) fn select(&self, root: &Path, aliases: &[String]) -> Result<Vec<PathBuf>, String> {
        aliases
            .iter()
            .map(|alias| {
                let Some((path, original)) = self.0.get(alias) else {
                    return Err(format!(
                        "缺少上游项目 {alias}。请用 --source-dir 指定已登记的目录。"
                    ));
                };
                if &project_link(root, path)? != original {
                    return Err("上游登记已变化，请重新核对。".into());
                }
                Ok(path.clone())
            })
            .collect()
    }
}
