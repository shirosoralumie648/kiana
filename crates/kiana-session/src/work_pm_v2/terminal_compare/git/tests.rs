use super::*;
use std::fs;
use tempfile::TempDir;

struct Repo {
    _temp: TempDir,
    base: Base,
    candidate: PathBuf,
}
impl Repo {
    async fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        fs::create_dir(&root).unwrap();
        let g = runner();
        git(&root, &g, &["init", "-b", "main"]).await.unwrap();
        fs::write(root.join("tracked"), "old").unwrap();
        fs::write(root.join("obsolete"), "old").unwrap();
        git(&root, &g, &["add", "."]).await.unwrap();
        git(
            &root,
            &g,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.com",
                "commit",
                "-m",
                "seed",
            ],
        )
        .await
        .unwrap();
        let base = Base::at(&root).await.unwrap();
        let candidate = temp.path().join("candidate");
        git(
            &root,
            &g,
            &[
                "worktree",
                "add",
                "--detach",
                candidate.to_str().unwrap(),
                "HEAD",
            ],
        )
        .await
        .unwrap();
        fs::write(candidate.join("tracked"), "new").unwrap();
        Self {
            _temp: temp,
            base,
            candidate,
        }
    }
    async fn seal(&self) -> Change {
        self.base.capture(&self.candidate).await.unwrap()
    }
}

#[tokio::test]
async fn reviewed_snapshot_includes_deletes_and_binary_adds_but_preserves_user_files_and_index() {
    let repo = Repo::new().await;
    let base = &repo.base;
    fs::remove_file(repo.candidate.join("obsolete")).unwrap();
    fs::write(repo.candidate.join("new.bin"), [0, 255]).unwrap();
    fs::write(base.root.join("other"), "local").unwrap();
    let change = repo.seal().await;
    assert_eq!(change.files, ["new.bin", "obsolete", "tracked"]);
    git(&repo.candidate, &runner(), &["diff", "--cached", "--quiet"])
        .await
        .unwrap();
    assert_eq!(fs::read(base.root.join("tracked")).unwrap(), b"old");
    let id = base.adopt(&change).await.unwrap();
    assert_eq!(id, Base::at(&base.root).await.unwrap().head);
    assert_eq!(fs::read(base.root.join("other")).unwrap(), b"local");
    assert_eq!(fs::read(base.root.join("tracked")).unwrap(), b"new");
    assert!(!base.root.join("obsolete").exists());
    assert_eq!(fs::read(base.root.join("new.bin")).unwrap(), [0, 255]);
    assert_eq!(
        git(&base.root, &runner(), &["rev-parse", "HEAD^"])
            .await
            .unwrap(),
        base.head
    );
}
#[tokio::test]
async fn edited_candidate_staged_files_and_branch_changes_block_adoption() {
    let repo = Repo::new().await;
    let base = &repo.base;
    let change = repo.seal().await;
    fs::write(repo.candidate.join("new"), "late").unwrap();
    assert!(base.adopt(&change).await.unwrap_err().contains("评审后"));
    let change = repo.seal().await;
    fs::write(base.root.join("other"), "staged").unwrap();
    git(&base.root, &runner(), &["add", "other"]).await.unwrap();
    assert!(base.adopt(&change).await.unwrap_err().contains("暂存"));
    git(&base.root, &runner(), &["branch", "-m", "after"])
        .await
        .unwrap();
    assert!(base.adopt(&change).await.unwrap_err().contains("分支"));
    assert_eq!(fs::read(base.root.join("tracked")).unwrap(), b"old");
}
#[tokio::test]
async fn conflicts_leave_both_checkouts_intact() {
    let repo = Repo::new().await;
    let change = repo.seal().await;
    fs::write(repo.base.root.join("tracked"), "mine").unwrap();
    assert!(repo.base.adopt(&change).await.unwrap_err().contains("冲突"));
    repo.base.check().await.unwrap();
    assert_eq!(fs::read(repo.base.root.join("tracked")).unwrap(), b"mine");
    assert_eq!(fs::read(repo.candidate.join("tracked")).unwrap(), b"new");
}
#[tokio::test]
async fn refuse_management_paths_and_unrelated_checkout() {
    let repo = Repo::new().await;
    let other = Repo::new().await;
    assert!(repo.base.capture(&other.candidate).await.is_err());
    fs::create_dir(repo.candidate.join(".kiana")).unwrap();
    fs::write(repo.candidate.join(".kiana/config"), "ignore").unwrap();
    assert!(repo.base.capture(&repo.candidate).await.is_err());
}
