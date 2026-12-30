use super::super::{Result, USAGE, remote::Candidate};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub(in crate::backup) struct Destination {
    pub(in crate::backup) stream: String,
    pub(in crate::backup) project: String,
    pub(in crate::backup) directory: PathBuf,
    pub(in crate::backup) saved: Option<PathBuf>,
}

pub(super) fn destinations(candidates: &[Candidate], cwd: &Path) -> Vec<Destination> {
    candidates
        .iter()
        .filter(|c| c.kind == Some("session"))
        .map(|c| Destination {
            stream: c.stream.clone(),
            project: c.project.clone().unwrap_or_else(|| "未知".into()),
            directory: cwd.to_owned(),
            saved: None,
        })
        .collect()
}

pub(super) fn add_map(
    maps: &mut std::collections::BTreeMap<String, PathBuf>,
    arg: &str,
) -> Result<()> {
    let (stream, path) = arg[6..].split_once('=').ok_or(USAGE)?;
    let path = Path::new(path);
    if stream.is_empty() || !path.is_absolute() || maps.contains_key(stream) {
        return Err(USAGE.into());
    }
    let path = std::fs::canonicalize(path).map_err(|_| "指定的项目目录不存在。")?;
    if !path.is_dir() {
        return Err("指定的项目目录不可用。".into());
    }
    maps.insert(stream.to_owned(), path);
    Ok(())
}

pub(super) fn apply_maps(
    plan: &mut [Destination],
    maps: &std::collections::BTreeMap<String, PathBuf>,
) -> Result<()> {
    if !maps.is_empty() {
        if maps.len() != plan.len() || plan.iter().any(|row| !maps.contains_key(&row.stream)) {
            return Err(
                "请为每个会话备份 ID 指定一次 --map=<备份ID>=<绝对项目目录>；未写入。".into(),
            );
        }
        for row in plan {
            row.directory = maps[&row.stream].clone();
        }
    }
    Ok(())
}

pub(super) fn display_plan(plan: &[Destination]) -> String {
    plan.iter()
        .map(|row| {
            format!(
                "来源 {}（备份 {}） → {} → 1 个会话",
                row.project.replace(char::is_control, " "),
                row.stream,
                row.directory
                    .to_string_lossy()
                    .replace(char::is_control, " ")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) struct RestoreContext<'a> {
    pub(super) dir: &'a Path,
    pub(super) cwd: &'a Path,
    pub(super) reader: &'a dyn super::Reader,
    pub(super) keys: &'a super::Keys,
    pub(super) policy: super::Conflict,
    pub(super) output: &'a crate::Output,
}

impl RestoreContext<'_> {
    pub(super) async fn restore_one(
        &self,
        head: &kiana_protocol::mesh_sync::backup::Head,
        candidate: &Candidate,
        plan: &[Destination],
    ) -> Result<Option<PathBuf>> {
        let first = self.reader.first(head, self.keys).await?;
        let (item, _) = super::Item::decode(&first.1)?;
        let kind = match &item {
            super::Item::Session { .. } => "session",
            super::Item::Artifact { .. } => "artifact",
        };
        if candidate.kind != Some(kind)
            || candidate.project.as_deref() != Some(item.project())
            || candidate.label.as_deref() != Some(item.label())
            || self.keys.name(&format!("project/{}", item.project())) != head.project
        {
            return Err("备份计划已变化，未继续恢复。".into());
        }
        let data = self.reader.rest(head, self.keys, first).await?;
        let target = plan
            .iter()
            .find(|row| row.stream == candidate.stream)
            .map(|row| row.directory.as_path())
            .unwrap_or(self.cwd);
        super::save(
            self.dir,
            &data,
            self.policy,
            self.output,
            target,
            &candidate.stream,
        )
        .await
    }
}
