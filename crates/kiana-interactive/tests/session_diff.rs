//! `/diff` 的集成测试（Kiana 原生命令）。
//!
//! 这些用例在真实临时 git 仓库上驱动 `InteractiveMode::test_dispatch_submit("/diff")`，
//! 只断言聊天区最终渲染出的文本与编辑器状态，不依赖终端交互：
//!
//! - 会话累计改动（已暂存 + 未暂存 + untracked）是否出现在 `Session Changes` 下；
//! - `/diff <path>` 的路径过滤；
//! - 非 git 工作区与干净仓库的降级提示；
//! - 命令是只读的（不产生待发消息、不清空会话）。
//!
//! 数据收集与解析的细节（状态、行号、截断、二进制）由 `commands/diff.rs` 的单元测试
//! 直接覆盖，此处不重复。

#![allow(
    clippy::await_holding_lock,
    reason = "主题初始化是进程级状态：同文件的用例必须串行（TS 的 beforeAll(initTheme) 等价）"
)]

mod common;

use std::path::Path;
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

use kiana_config::settings::TuiMode;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};

static THEME_LOCK: Mutex<()> = Mutex::new(());

fn theme() -> MutexGuard<'static, ()> {
    let guard = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    kiana_tui::theme::init_theme(Some("dark"), false);
    guard
}

/// 一次性 git 仓库：`/diff` 的所有输入都来自磁盘上的真实仓库。
struct TestRepo {
    dir: tempfile::TempDir,
}

impl TestRepo {
    fn new() -> Self {
        let repo = TestRepo {
            dir: tempfile::tempdir().expect("temp dir"),
        };
        repo.git(&["init", "-q"]);
        repo.git(&["config", "user.name", "Kiana Test"]);
        repo.git(&["config", "user.email", "kiana@example.com"]);
        repo
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn path_string(&self) -> String {
        self.path().to_string_lossy().into_owned()
    }

    fn git(&self, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(self.path())
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn write(&self, relative: &str, contents: &str) {
        let path = self.path().join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(path, contents).expect("write file");
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
    }
}

/// 等待 `/diff` 的异步收集完成并返回聊天区文本。
///
/// `/diff` 通过 `spawn_local` 启动，Git 收集在 blocking 线程上执行；单次 `yield_now`
/// 只能把任务推进到“等待 blocking 线程”，结果尚未写回 chat。这里按短间隔轮询，
/// 直到出现第一段 diff 输出（成功、空仓提示与错误提示都会追加内容）。
async fn wait_for_diff_text(mode: &InteractiveMode) -> String {
    for _ in 0..500 {
        let text = mode.chat_render_text();
        if !text.is_empty() {
            return text;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("`/diff` output did not appear within 5 seconds");
}

/// 以 `cwd` 为工作目录装配一个交互模式实例。
///
/// 与 `interactive_mode_panels.rs` 的夹具相同，把 runtime 依赖泄露到进程结束：
/// `InteractiveMode` 持有 `!Send` 会话状态，测试进程很快退出，泄露是测试专用手法。
async fn fixture(cwd: Option<String>) -> InteractiveMode {
    unsafe { std::env::set_var("KIANA_OFFLINE", "1") };
    let host = common::runtime_host(common::RuntimeHostOptions {
        cwd,
        ..common::RuntimeHostOptions::new()
    })
    .await;
    let common::RuntimeHost {
        runtime,
        faux,
        temp_dir,
        cwd,
        engine,
        ..
    } = host;
    std::mem::forget(faux);
    std::mem::forget(temp_dir);
    std::mem::forget(engine);
    std::mem::forget(cwd);
    InteractiveMode::new(
        runtime,
        InteractiveModeOptions {
            terminal: Some(Box::new(common::TestTerminal::new())),
            tui_mode: Some(TuiMode::Regular),
            ..Default::default()
        },
    )
}

#[tokio::test(flavor = "current_thread")]
async fn diff_command_renders_the_accumulated_session_changes() {
    let _theme = theme();
    let repo = TestRepo::new();
    repo.write("tracked.txt", "one\ntwo\n");
    repo.commit("initial");
    repo.write("tracked.txt", "one\nTWO\n");
    repo.write("untracked.txt", "hello\n");
    let cwd = repo.path_string();

    common::run_local(async move {
        let mut mode = fixture(Some(cwd)).await;
        mode.test_set_editor_text("/diff");
        mode.test_dispatch_submit("/diff");
        let text = wait_for_diff_text(&mode).await;

        assert_eq!(mode.test_editor_text(), "");
        assert_eq!(mode.test_pending_user_input_count(), 0);

        assert!(text.contains("Session Changes"), "chat was:\n{text}");
        assert!(text.contains("Baseline: HEAD"), "chat was:\n{text}");
        assert!(
            text.contains("2 file(s) changed, +2 -1"),
            "chat was:\n{text}"
        );
        assert!(
            text.contains("modified  tracked.txt  +1 -1"),
            "chat was:\n{text}"
        );
        assert!(
            text.contains("untracked  untracked.txt  +1 -0"),
            "chat was:\n{text}"
        );
        // 逐文件 patch：删除行与新增行都在。
        assert!(text.contains("-2 two"), "chat was:\n{text}");
        assert!(text.contains("+2 TWO"), "chat was:\n{text}");
        assert!(text.contains("+1 hello"), "chat was:\n{text}");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn diff_command_accepts_a_path_filter() {
    let _theme = theme();
    let repo = TestRepo::new();
    repo.write("src/main.rs", "fn main() {}\n");
    repo.write("top.txt", "top\n");
    repo.commit("initial");
    repo.write("src/main.rs", "fn main() {\n    run();\n}\n");
    repo.write("top.txt", "changed\n");
    let cwd = repo.path_string();

    common::run_local(async move {
        let mut mode = fixture(Some(cwd)).await;
        mode.test_dispatch_submit("/diff src");
        let text = wait_for_diff_text(&mode).await;

        assert!(text.contains("1 file(s) changed"), "chat was:\n{text}");
        assert!(text.contains("src/main.rs"), "chat was:\n{text}");
        assert!(!text.contains("top.txt"), "chat was:\n{text}");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn diff_command_reports_non_git_workspaces() {
    let _theme = theme();
    // 默认夹具的 cwd 是临时目录，不是 git 仓库。
    common::run_local(async {
        let mut mode = fixture(None).await;
        mode.test_dispatch_submit("/diff");
        let text = wait_for_diff_text(&mode).await;

        assert!(
            text.contains("only available inside a git worktree"),
            "chat was:\n{text}"
        );
        assert_eq!(mode.test_editor_text(), "");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn diff_command_reports_clean_repositories() {
    let _theme = theme();
    let repo = TestRepo::new();
    repo.write("clean.txt", "nothing to see\n");
    repo.commit("initial");
    let cwd = repo.path_string();

    common::run_local(async move {
        let mut mode = fixture(Some(cwd)).await;
        mode.test_dispatch_submit("/diff");
        let text = wait_for_diff_text(&mode).await;

        assert!(
            text.contains("No uncommitted changes."),
            "chat was:\n{text}"
        );
        assert!(!text.contains("Session Changes"), "chat was:\n{text}");
    })
    .await;
}
