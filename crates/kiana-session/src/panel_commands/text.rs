//! 面板输出用的自由文本清洗：去 ANSI/控制字符、折叠空白。

/// 去掉 ANSI 转义与 C0/C1 控制字符，把换行/制表折叠成单个空格。
///
/// 任务描述、工具名与输出路径都来自进程/用户输入，直接拼进终端会允许注入转义序列。
/// 与 `/tasks` 面板的 `sanitize_task_text` 语义一致（面板版本在 interactive crate，
/// 这里不能反向依赖它）。
pub fn sanitize_status_text(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut pending_space = false;
    while let Some(character) = chars.next() {
        if character == '\x1b' {
            match chars.peek() {
                // CSI：ESC [ ... 终止字节（@..~）。
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                // OSC/APC/PM：ESC ] | _ | ^ ... BEL 或 ST。
                Some(']') | Some('_') | Some('^') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\x07' {
                            break;
                        }
                        if next == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        if character.is_control() {
            if matches!(character, '\n' | '\r' | '\t' | '\u{000b}' | '\u{000c}')
                || character.is_whitespace()
            {
                pending_space = !output.is_empty();
            }
            continue;
        }
        if character.is_whitespace() {
            pending_space = !output.is_empty();
            continue;
        }
        if pending_space {
            output.push(' ');
            pending_space = false;
        }
        output.push(character);
    }
    output.trim().to_string()
}
