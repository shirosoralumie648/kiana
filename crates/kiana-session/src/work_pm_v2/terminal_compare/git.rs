//! Seal a candidate's complete tree (including new files) in a private
//! temporary index. The checkout's own index, refs and files are untouched
//! during review. Adoption only fast-forwards the already reviewed branch.
use crate::integrations::git::{GitRunner, SystemGitRunner};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, PartialEq)]
pub struct Base {
    pub root: PathBuf,
    pub branch: String,
    pub head: String,
}

#[derive(Clone, Debug)]
pub struct Change {
    pub directory: PathBuf,
    pub summary: String,
    pub files: Vec<String>,
    tree: String,
}

fn runner() -> SystemGitRunner {
    SystemGitRunner::default().with_timeout(Duration::from_secs(45))
}

async fn git(at: &Path, runner: &SystemGitRunner, args: &[&str]) -> Result<String, String> {
    let mut command = vec![
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "commit.gpgSign=false",
        "-c",
        "log.showSignature=false",
        "-c",
        "submodule.recurse=false",
        "-c",
        "core.quotePath=false",
    ];
    command.extend_from_slice(args);
    let out = runner
        .run(at, &command, 2 * 1024 * 1024, &CancellationToken::new())
        .await
        .map_err(|e| format!("Git 无法执行 · {e}"))?;
    if !out.success() {
        let reason = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "Git 检查未通过 · {}",
            kiana_core::redact::redact(&reason, &[])
                .trim()
                .chars()
                .take(600)
                .collect::<String>()
        ));
    }
    if out.truncated {
        return Err("候选改动过多，无法完整核对。".into());
    }
    String::from_utf8(out.stdout)
        .map(|s| s.trim_end_matches(['\r', '\n']).to_string())
        .map_err(|_| "Git 返回了不能安全显示的路径。".into())
}

impl Base {
    pub async fn at(cwd: &Path) -> Result<Self, String> {
        let g = runner();
        let root = git(cwd, &g, &["rev-parse", "--show-toplevel"])
            .await
            .map_err(|_| "Ultra-Work 需要本地 Git 项目。请先进入已提交过的仓库。")?;
        let root = Path::new(&root).canonicalize().map_err(|e| e.to_string())?;
        let head = git(&root, &g, &["rev-parse", "--verify", "HEAD^{commit}"])
            .await
            .map_err(|_| "项目还没有提交，无法创建独立工作树。")?;
        let branch = git(&root, &g, &["symbolic-ref", "--quiet", "--short", "HEAD"])
            .await
            .map_err(|_| "请先切到要接收改动的本地分支。")?;
        Ok(Self { root, head, branch })
    }

    pub async fn check(&self) -> Result<(), String> {
        if Self::at(&self.root).await? != *self {
            return Err("分支或 HEAD 已变化。请保留工作树，重新核对后再合并。".into());
        }
        Ok(())
    }

    /// The path is taken exclusively from the Fleet snapshot. Require the
    /// checkout to use the same object database before creating an index.
    pub(super) async fn capture(&self, at: &Path) -> Result<Change, String> {
        let g = runner();
        let dir = git(at, &g, &["rev-parse", "--show-toplevel"]).await?;
        let dir = Path::new(&dir).canonicalize().map_err(|e| e.to_string())?;
        let common = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
        if dir == self.root || git(&dir, &g, &common).await? != git(&self.root, &g, &common).await?
        {
            return Err("候选工作树的仓库身份不匹配。".into());
        }
        let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let scratch = runner().with_index(temp.path().join("candidate"));
        git(&dir, &scratch, &["read-tree", &self.head]).await?;
        git(&dir, &scratch, &["add", "-A", "--", "."]).await?;
        let tree = git(&dir, &scratch, &["write-tree"]).await?;
        let raw = git(
            &dir,
            &g,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--name-only",
                "-z",
                &self.head,
                &tree,
                "--",
            ],
        )
        .await?;
        let files: Vec<String> = raw.split_terminator('\0').map(str::to_owned).collect();
        if files.iter().any(|p| {
            p.chars().any(char::is_control)
                || p.split('/')
                    .any(|part| matches!(part, ".." | ".git" | ".kiana" | ".gitmodules"))
        }) {
            return Err("候选包含项目管理文件或无法安全显示的路径，停止自动合并。".into());
        }
        let summary = git(
            &dir,
            &g,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--shortstat",
                &self.head,
                &tree,
                "--",
            ],
        )
        .await?;
        Ok(Change {
            directory: dir,
            summary: summary.trim().into(),
            files,
            tree,
        })
    }

    pub(super) async fn adopt(&self, change: &Change) -> Result<String, String> {
        if change.files.is_empty() {
            return Err("该候选没有文件改动。".into());
        }
        self.check().await?;
        let fresh = self.capture(&change.directory).await?;
        if fresh.tree != change.tree {
            return Err("候选在评审后发生变化。已停止合并，保留工作树。".into());
        }
        let g = runner();
        git(&self.root, &g, &["diff", "--cached", "--quiet", "--"])
            .await
            .map_err(|_| "当前分支有已暂存的改动。请先处理后再采用候选。")?;
        let id = git(
            &self.root,
            &g,
            &[
                "-c",
                "user.name=Kiana",
                "-c",
                "user.email=kiana@localhost",
                "commit-tree",
                &change.tree,
                "-p",
                &self.head,
                "-m",
                "Apply the selected Ultra-Work candidate",
            ],
        )
        .await?;
        self.check().await?;
        let result = git(
            &self.root,
            &g,
            &[
                "merge",
                "--ff-only",
                "--no-autostash",
                "--no-overwrite-ignore",
                "--no-edit",
                &id,
            ],
        )
        .await;
        if let Err(error) = result {
            return Err(format!(
                "合并冲突或工作区不允许快进，已停止。工作树保留。{error}"
            ));
        }
        let current = Self::at(&self.root).await?;
        if current.head != id || current.branch != self.branch {
            return Err("分支再次变化，请核对 Git 状态。".into());
        }
        Ok(id)
    }
}
impl Change {
    pub(super) fn same(&self, other: &Self) -> bool {
        self.tree == other.tree && self.directory == other.directory
    }
}

#[cfg(test)]
mod tests;
