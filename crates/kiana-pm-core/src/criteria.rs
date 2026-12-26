//! Rule-based defaults when no planner model runs. Read-only questions get a
//! machine-checkable answer criterion; write or execute requests without
//! explicit criteria stay before dispatch and ask the user for them.
use super::*;
use kiana_protocol::mesh_sync::relay::work::RUN_ANSWERED_CRITERION;

pub(super) fn default_check(text: &str) -> String {
    // A concrete file check is only inferred for an explicit existence request.
    let lower = text.to_lowercase();
    if ["存在", "有没有", "exists", "existence", "is present"]
        .iter()
        .any(|s| lower.contains(s))
    {
        for token in text.split(|c: char| !c.is_ascii_alphanumeric() && !"-._/".contains(c)) {
            if token.len() <= 220
                && !token.starts_with(['.', '/'])
                && token.contains('.')
                && !token.contains("..")
                && !token.ends_with('.')
            {
                return format!("file:{token} exists");
            }
        }
    }
    RUN_ANSWERED_CRITERION.to_owned()
}

pub(super) fn needs_explicit_criteria(access: Access, text: &str) -> bool {
    if access != Access::Read {
        return true;
    }
    let mut cleaned = text.to_lowercase();
    // Asking what or how something is written is a read-only question.
    for question in [
        "写了什么",
        "写什么",
        "写的什么",
        "怎么写",
        "如何写",
        "怎么创建",
        "如何创建",
        "怎么实现",
        "如何实现",
        "怎么修改",
        "如何修改",
        "怎么删除",
        "如何删除",
        "how to write",
        "how do i write",
        "how to create",
    ] {
        cleaned = cleaned.replace(question, " ");
    }
    for phrase in [
        "写入",
        "创建文件",
        "新建文件",
        "修改文件",
        "删除文件",
        "生成文件",
        "创建目录",
        "新建目录",
        "保存为",
        "保存到",
        "写一个",
        "写一份",
        "写个",
        "帮我写",
        "写一篇",
        "编写",
        "实现一个",
        "新增功能",
        "执行命令",
        "运行脚本",
        "运行命令",
        "安装依赖",
    ] {
        if cleaned.contains(phrase) {
            return true;
        }
    }
    let words: Vec<&str> = cleaned
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|s| !s.is_empty())
        .collect();
    words.iter().any(|w| {
        matches!(
            *w,
            "write" | "writes" | "create" | "edit" | "modify" | "delete" | "implement"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_questions_default_to_shared_answer_check() {
        for text in [
            "@gallery 看看 README 写了什么",
            "查一下项目结构",
            "README.md 里怎么实现登录的",
            "docs 目录有哪些文档",
        ] {
            assert!(!needs_explicit_criteria(Access::Read, text), "{text}");
            assert_eq!(default_check(text), RUN_ANSWERED_CRITERION);
        }
        assert_eq!(
            default_check("@gallery 请检查 README.md 是否存在"),
            "file:README.md exists"
        );
    }

    #[test]
    fn write_and_execute_without_explicit_checks_ask_for_criteria() {
        assert!(needs_explicit_criteria(Access::Write, "看看 README"));
        assert!(needs_explicit_criteria(Access::Execute, "跑一下测试"));
        for text in [
            "帮我在 README.md 里写一个安装说明",
            "写入文件 config.toml",
            "修改文件 a.rs 并重命名函数",
            "Create a summary.md file",
            "执行命令生成报告",
        ] {
            assert!(needs_explicit_criteria(Access::Read, text), "{text}");
        }
    }
}
