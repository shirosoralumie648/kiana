use std::process::Command;

/// Truecolor fixtures need a stable terminal environment even when nextest captures output.
pub fn run_in_truecolor(test: &str) -> bool {
    const TEST_CHILD: &str = "KIANA_EXTENSIONS_TRUECOLOR_TEST_CHILD";
    if std::env::var(TEST_CHILD).as_deref() == Ok(test) {
        return true;
    }

    let output = Command::new(std::env::current_exe().expect("current test binary"))
        .args(["--exact", test, "--nocapture"])
        .env(TEST_CHILD, test)
        .env("TERM", "xterm-256color")
        .env("COLORTERM", "truecolor")
        .env("KIANA_TRUE_COLOR", "1")
        .env("FORCE_COLOR", "3")
        .env_remove("NO_COLOR")
        .output()
        .expect("run test with truecolor");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "truecolor test {test} failed: {stdout}\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
    false
}
