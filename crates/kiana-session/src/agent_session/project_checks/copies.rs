//! Compare only caller-selected, already discovered files. A session snapshot
//! is a reference for textual changes. It conveys no update or merge rights.
use super::*;
use kiana_core::diagnostics::ResourceType;
use kiana_memory::content_digest;
use kiana_tools::edit_diff::generate_diff_string;
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
struct CopyInfo {
    name: String,
    path: PathBuf,
    source: String,
}

impl CopyInfo {
    fn key(&self) -> String {
        content_digest(
            format!("{}\0{}\0{}", self.name, self.path.display(), self.source).as_bytes(),
        )[..16]
            .to_string()
    }

    fn describe(&self) -> String {
        printable(&format!(
            "{} · {} · {} · {}",
            self.key(),
            self.name,
            self.source,
            self.path.display()
        ))
    }

    fn load(&self, allowed: &impl Fn(&Path) -> bool) -> Result<(PathBuf, String), String> {
        if !allowed(&self.path) {
            return Err("当前没有读取技能副本的权限。".into());
        }
        let physical = self
            .path
            .canonicalize()
            .map_err(|_| "技能副本路径无法核实。")?;
        if !allowed(&physical) || !physical.is_file() {
            return Err("无法核实技能副本的读取权限。".into());
        }
        let content = bounded_read(&physical)?;
        if content.len() > 64 * 1024 || content.lines().count() > 1500 {
            return Err("技能文件超过本地比较上限。".into());
        }
        Ok((physical, content))
    }
}

#[derive(Clone)]
pub(in crate::agent_session) struct Baseline {
    keys: [String; 2],
    paths: [PathBuf; 2],
    content: String,
}

fn show_delta(a: &str, b: &str) -> String {
    if a == b {
        return "内容相同".to_string();
    }
    // Keep final-newline, CRLF and literal backslash differences visible.
    // Escape each line separately so terminal controls never reach the UI.
    let literal = |s: &str| {
        s.split_inclusive('\n')
            .map(|line| format!("{line:?}\n"))
            .collect::<String>()
    };
    let diff = generate_diff_string(&literal(a), &literal(b)).diff;
    format!("内容不同 · 逐行转义\n{diff}")
}

fn compare(
    pair: [CopyInfo; 2],
    allowed: &impl Fn(&Path) -> bool,
    baseline: Option<&Baseline>,
    save: bool,
) -> Result<(String, Option<Baseline>), String> {
    let [(a, left), (b, right)] = [pair[0].load(allowed)?, pair[1].load(allowed)?];
    let keys = [pair[0].key(), pair[1].key()];
    let paths = [a, b];
    let header = format!("甲 {}\n乙 {}", pair[0].describe(), pair[1].describe());
    if same_file::is_same_file(&paths[0], &paths[1]).map_err(|_| "无法确定是否为独立副本。")?
    {
        return Ok((
            format!("{header}\n指向同一文件，未建立独立副本关系。"),
            None,
        ));
    }
    if save {
        if left != right {
            return Err("当前内容不同，不能建立共同基线。".into());
        }
        return Ok((
            format!(
                "{header}\n已确认共同内容基线 {}，仅保留在本会话中。",
                &content_digest(left.as_bytes())[..12]
            ),
            Some(Baseline {
                keys,
                paths,
                content: left,
            }),
        ));
    }
    let mut result = format!("{header}\n甲 → 乙 · {}", show_delta(&left, &right));
    if let Some(base) = baseline.filter(|base| base.keys == keys && base.paths == paths) {
        result.push_str(&format!(
            "\n相对已确认内容基线 {}\n甲侧 · {}\n乙侧 · {}",
            &content_digest(base.content.as_bytes())[..12],
            show_delta(&base.content, &left),
            show_delta(&base.content, &right)
        ));
    } else {
        result.push_str("\n没有匹配的已确认基线，无法判断哪一侧修改过。");
    }
    result.push_str("\n复制关系与 Git 谱系未知。来源仅表示发现位置。未安装、更新或合并文件。");
    Ok((result, None))
}

impl AgentSession {
    /// List or compare discovered skills without invoking a package manager.
    pub async fn compare_skill_copies(&self, args: &str) -> Result<String, String> {
        let allowed = self.check_local_reader()?;
        let loaded = self.resource_loader().get_skills();
        let mut choices = BTreeMap::new();
        for skill in loaded.skills {
            let entry = CopyInfo {
                name: skill.name,
                path: skill.file_path.into(),
                source: format!(
                    "{} / {:?}",
                    skill.source_info.source, skill.source_info.scope
                ),
            };
            choices.insert(entry.key(), entry);
        }
        for collision in loaded
            .diagnostics
            .into_iter()
            .filter_map(|d| d.collision)
            .filter(|c| c.resource_type == ResourceType::Skill)
        {
            let entry = CopyInfo {
                name: collision.name,
                path: collision.loser_path.into(),
                source: collision
                    .loser_source
                    .unwrap_or_else(|| "同名未加载，来源未记录".into()),
            };
            choices.insert(entry.key(), entry);
        }
        let words: Vec<_> = args.split_whitespace().collect();
        if let ["copies", rest @ ..] = words.as_slice() {
            let entries = choices
                .values()
                .filter(|c| rest.is_empty() || rest == [c.name.as_str()])
                .map(CopyInfo::describe)
                .collect::<Vec<_>>()
                .join("\n");
            return Ok(format!(
                "选择两项 · /skills compare <甲编号> <乙编号>\n{entries}"
            ));
        }
        let [mode @ ("compare" | "baseline"), first, second] = words.as_slice() else {
            return Err(
                "用 /skills copies 查看编号，再用 /skills compare <甲编号> <乙编号>。".into(),
            );
        };
        let find = |key: &str| choices.get(key).cloned().ok_or("所选技能副本当前不可用。");
        let pair = [find(first)?, find(second)?];
        let baseline = lock(&self.core.skill_comparison).clone();
        let save = *mode == "baseline";
        let (result, update) =
            tokio::task::spawn_blocking(move || compare(pair, &allowed, baseline.as_ref(), save))
                .await
                .map_err(|_| "技能比较未完成。")??;
        if let Some(base) = update {
            *lock(&self.core.skill_comparison) = Some(base);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
