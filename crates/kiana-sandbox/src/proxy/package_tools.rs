/// 命令里每一段调用的包管理器和代码托管工具，它们常要联网。
pub fn package_tools(command: &str) -> Vec<String> {
    let mut tools = Vec::new();
    for segment in command.split([';', '\n', '|', '&']) {
        let mut words = segment.split_whitespace().peekable();
        while let Some(word) = words.next() {
            if word == "env" || (word.contains('=') && !word.starts_with('-')) {
                continue;
            }
            if word == "-m"
                && let Some(module) = words.peek()
            {
                let module = (*module).to_string();
                tools.push(module);
                break;
            }
            let base = word
                .rsplit('/')
                .next()
                .unwrap_or(word)
                .trim_end_matches(".cmd")
                .to_ascii_lowercase();
            if matches!(
                base.as_str(),
                "npm" | "pnpm" | "yarn" | "bun" | "pip" | "pip3" | "uv" | "cargo" | "git" | "gh"
            ) {
                tools.push(base);
            }
            break;
        }
    }
    tools
}
