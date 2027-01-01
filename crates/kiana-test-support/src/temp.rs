//! 临时用户目录和项目：一个临时根下带 `home/`、`agent/`、`project/` 三个子目录。

use std::path::{Component, Path, PathBuf};

/// 临时用户目录和项目。
///
/// 布局：`root()` 是临时根；`home_dir()` 给 `$HOME` 用；`agent_dir()` 给
/// `KIANA_CODING_AGENT_DIR` 用；`project_dir()` 给 cwd 用；`scratch_dir()` 是懒创建的空目录。
/// 前三个子目录在创建时就建好，Drop 时整个临时根被删掉。
pub struct TempProject {
    root: tempfile::TempDir,
    home: PathBuf,
    agent: PathBuf,
    project: PathBuf,
    scratch: PathBuf,
}

impl TempProject {
    /// 建一个临时根和 `home/`、`agent/`、`project/` 三个子目录。
    pub fn new() -> Self {
        Self::from_tempdir(tempfile::tempdir().expect("创建临时目录"))
    }

    /// 建一个带 `prefix` 的临时根（方便在 `/tmp` 里认出来），其余同 [`new`](Self::new)。
    pub fn with_prefix(prefix: &str) -> Self {
        let root = tempfile::Builder::new()
            .prefix(prefix)
            .tempdir()
            .expect("创建临时目录");
        Self::from_tempdir(root)
    }

    fn from_tempdir(root: tempfile::TempDir) -> Self {
        let home = root.path().join("home");
        let agent = root.path().join("agent");
        let project = root.path().join("project");
        let scratch = root.path().join("scratch");
        for dir in [&home, &agent, &project] {
            std::fs::create_dir_all(dir).expect("创建临时子目录");
        }
        Self {
            root,
            home,
            agent,
            project,
            scratch,
        }
    }

    /// 临时根目录。
    pub fn root(&self) -> &Path {
        self.root.path()
    }

    /// `tempfile::TempDir::path()` 的别名，方便从旧的 `TempDir` 字段换过来。
    pub fn path(&self) -> &Path {
        self.root.path()
    }

    /// `root()` 的字符串形式（给要 `String` 路径的旧夹具用）。
    pub fn path_str(&self) -> String {
        self.root.path().to_string_lossy().into_owned()
    }

    /// `root()` 下 `name` 的路径，字符串形式。
    pub fn join_str(&self, name: &str) -> String {
        self.root.path().join(name).to_string_lossy().into_owned()
    }

    /// 在 `root()` 下建一个目录（`name` 可以带子目录）。
    pub fn mkdir(&self, name: &str) {
        std::fs::create_dir_all(self.root.path().join(name)).expect("创建目录");
    }

    /// 懒创建的空目录 `root()/scratch`：给需要「空目录」做列举/计数断言的测试用。
    ///
    /// `root()` 下固定有 `home/`、`agent/`、`project/`，不能当空目录。第一次调用时才建出
    /// 这个子目录（之后 `read_dir` 为空），Drop 时随临时根一起删掉。
    pub fn scratch_dir(&self) -> &Path {
        std::fs::create_dir_all(&self.scratch).expect("创建 scratch 目录");
        &self.scratch
    }

    /// `$HOME` 用的目录。
    pub fn home_dir(&self) -> &Path {
        &self.home
    }

    /// `KIANA_CODING_AGENT_DIR` 用的目录。
    pub fn agent_dir(&self) -> &Path {
        &self.agent
    }

    /// cwd 用的目录。
    pub fn project_dir(&self) -> &Path {
        &self.project
    }

    /// 在 `root()` 下写一个文件（自动建父目录），返回写入的路径。
    ///
    /// 只接受 `root()` 内的相对路径：绝对路径和 `..` 会被拒绝。
    #[expect(
        clippy::disallowed_methods,
        reason = "测试工具箱：临时目录里的文件写入不需要原子写"
    )]
    pub fn write_file(&self, relative: impl AsRef<Path>, content: impl AsRef<[u8]>) -> PathBuf {
        let relative = relative.as_ref();
        assert!(
            relative.components().all(|component| !matches!(
                component,
                Component::RootDir | Component::Prefix(_) | Component::ParentDir
            )),
            "write_file 只接受 root 内的相对路径：{}",
            relative.display()
        );
        let path = self.root.path().join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("创建父目录");
        }
        std::fs::write(&path, content).expect("写文件");
        path
    }

    /// 在 `project_dir()` 下写一个文件（自动建父目录），返回写入的路径。
    pub fn write_project_file(
        &self,
        relative: impl AsRef<Path>,
        content: impl AsRef<[u8]>,
    ) -> PathBuf {
        self.write_file(Path::new("project").join(relative), content)
    }

    /// 给 `EnvGuard::set_many` 用的两对：`HOME` → `home_dir()`，`KIANA_CODING_AGENT_DIR` → `agent_dir()`。
    pub fn env(&self) -> [(&'static str, &Path); 2] {
        [
            ("HOME", self.home_dir()),
            ("KIANA_CODING_AGENT_DIR", self.agent_dir()),
        ]
    }

    /// 拿出里面的 `tempfile::TempDir`（给还收 `TempDir` 的旧夹具用）。
    pub fn into_tempdir(self) -> tempfile::TempDir {
        self.root
    }
}

impl Default for TempProject {
    fn default() -> Self {
        Self::new()
    }
}

/// `TempProject` 的别名：旧测试里的 `TestDir` 名字。
pub type TestDir = TempProject;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_dirs_exist() {
        let project = TempProject::new();
        assert!(project.root().is_dir());
        assert!(project.home_dir().is_dir());
        assert!(project.agent_dir().is_dir());
        assert!(project.project_dir().is_dir());
    }

    #[test]
    fn scratch_dir_is_created_lazily_and_empty() {
        let project = TempProject::new();
        assert!(!project.root().join("scratch").exists());
        let scratch = project.scratch_dir();
        assert!(scratch.is_dir());
        assert_eq!(
            std::fs::read_dir(scratch)
                .expect("新建的 scratch 目录应可读")
                .count(),
            0
        );
        assert_eq!(project.scratch_dir(), scratch);
    }

    #[test]
    fn write_file_creates_parents_and_returns_path() {
        let project = TempProject::new();
        let path = project.write_file("nested/file.txt", "hello");
        assert_eq!(
            std::fs::read_to_string(&path).expect("刚写入的 nested/file.txt 应能按 UTF-8 读取"),
            "hello"
        );
        assert!(path.starts_with(project.root()));
    }

    #[test]
    fn write_project_file_writes_under_project_dir() {
        let project = TempProject::new();
        let path = project.write_project_file("notes.txt", "hi");
        assert!(path.starts_with(project.project_dir()));
    }

    #[test]
    #[should_panic(expected = "write_file 只接受 root 内的相对路径")]
    fn write_file_rejects_parent_dir() {
        let project = TempProject::new();
        project.write_file("../escape.txt", "no");
    }

    #[test]
    #[should_panic(expected = "write_file 只接受 root 内的相对路径")]
    fn write_file_rejects_absolute_path() {
        let project = TempProject::new();
        project.write_file("/tmp/escape.txt", "no");
    }

    #[test]
    fn with_prefix_and_path_helpers() {
        let project = TempProject::with_prefix("kiana-test-support-");
        assert!(project.path_str().contains("kiana-test-support-"));
        assert_eq!(
            project.join_str("x"),
            project
                .root()
                .join("x")
                .to_str()
                .expect("测试中的临时路径应为有效的 UTF-8")
        );
        project.mkdir("sub");
        assert!(project.root().join("sub").is_dir());
    }

    #[test]
    fn env_points_home_and_agent() {
        let project = TempProject::new();
        let env = project.env();
        assert_eq!(env[0].0, "HOME");
        assert_eq!(env[0].1, project.home_dir());
        assert_eq!(env[1].0, "KIANA_CODING_AGENT_DIR");
        assert_eq!(env[1].1, project.agent_dir());
    }

    #[test]
    fn into_tempdir_keeps_directory() {
        let project = TempProject::new();
        let path = project.root().to_path_buf();
        let tempdir = project.into_tempdir();
        assert_eq!(tempdir.path(), path.as_path());
    }
}
