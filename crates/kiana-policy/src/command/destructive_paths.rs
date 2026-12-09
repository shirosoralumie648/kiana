/// 目标词是否指向文件系统根 / home 根（允许尾随 `/`、`/.`、`/*`、`/..` 等等价写法）。
///
/// 用词法深度判断：`/`、`//`、`/./*`、`/../*` 都归一到根；`~`/`$HOME` 视为
/// `/home/<user>`（深度 2），因此 `$HOME/..` 是 `/home` 而不是根，
/// `$HOME/../..` 才是根。`..` 与 glob 组件参与归一：`~/x/../*`、`~/.*` 同样是
/// home 根（删除的是 home 下的全部条目）。
pub(super) fn is_root_like(word: &str) -> bool {
    let word = word.trim().trim_matches('"').trim_matches('\'');
    if word.is_empty() {
        return false;
    }
    let word = normalize_home_expansions(word);
    let mut absolute = word.starts_with('/');
    let mut home = false;
    let mut depth: i32 = 0;
    for (position, part) in word.split('/').enumerate() {
        match part {
            "" | "." => {}
            ".." => depth -= 1,
            // shell 只展开**开头**的 `~`/`$HOME`；`x/~` 里的 `~` 是字面量目录名。
            _ if position == 0 && is_home_token(part) => {
                absolute = true;
                home = true;
                depth = 2;
            }
            // glob/花括号展开出的条目本身不算层级（`/*`、`~/.*`、`/?`、`/{bin,etc}`）。
            _ if is_glob_component(part) => {}
            _ => depth += 1,
        }
        if depth < 0 {
            depth = 0;
        }
    }
    absolute && (depth == 0 || (home && depth == 2))
}

/// 命令里是否出现 `needle` 的**会展开**的写法：`~` 只在引号外展开，`$VAR` 在引号外与
/// 双引号内展开，单引号内一律不展开。
///
/// 用于避免把 `rm -rf '$HOME'`（删除字面量目录 `$HOME`）当成 home 根。
pub(super) fn contains_expanding_occurrence(command: &str, needle: &str) -> bool {
    let needle: Vec<char> = needle.chars().collect();
    if needle.is_empty() {
        return false;
    }
    let has_tilde = needle.contains(&'~');
    let has_dollar = needle.contains(&'$');
    if !has_tilde && !has_dollar {
        return true;
    }
    // 构造「去引号视图」并记录每个字符的引号上下文：`~` 只在引号外展开，
    // `$` 在引号外与双引号内展开，单引号内一律不展开。
    let mut visible: Vec<char> = Vec::new();
    let mut unquoted: Vec<bool> = Vec::new();
    let mut dollar_ok: Vec<bool> = Vec::new();
    let mut chars = command.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(character) = chars.next() {
        match quote {
            Some(active) => {
                if character == active {
                    quote = None;
                    continue;
                }
                if active == '"' && character == '\\' {
                    if let Some(next) = chars.next() {
                        // 转义后的字符是字面量（`\$`、`\*`），不参与展开。
                        visible.push(next);
                        unquoted.push(false);
                        dollar_ok.push(false);
                    }
                    continue;
                }
                visible.push(character);
                unquoted.push(false);
                dollar_ok.push(active == '"');
            }
            None => match character {
                '\'' | '"' => quote = Some(character),
                '\\' => {
                    if let Some(next) = chars.next() {
                        // 反斜杠转义的字符不会展开。
                        visible.push(next);
                        unquoted.push(false);
                        dollar_ok.push(false);
                    }
                }
                _ => {
                    visible.push(character);
                    unquoted.push(true);
                    dollar_ok.push(true);
                }
            },
        }
    }
    if visible.len() < needle.len() {
        return false;
    }
    // `${…}` 内的字符是参数展开语法（`${HOME:?}` 里的 `?`、`{`），不是 glob。
    let mut in_parameter_expansion = vec![false; visible.len()];
    let mut position = 0;
    while position < visible.len() {
        if visible[position] != '$' || visible.get(position + 1) != Some(&'{') {
            position += 1;
            continue;
        }
        // 从 `${` 开始成对扫描到匹配的 `}`；开括号只计一次深度。
        in_parameter_expansion[position + 1] = true;
        let mut depth = 1usize;
        let mut cursor = position + 2;
        while cursor < visible.len() && depth > 0 {
            in_parameter_expansion[cursor] = true;
            match visible[cursor] {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            cursor += 1;
        }
        position = cursor;
    }
    for start in 0..=visible.len() - needle.len() {
        if visible[start..start + needle.len()] != needle[..] {
            continue;
        }
        let expands = needle.iter().enumerate().all(|(offset, character)| {
            let position = start + offset;
            if in_parameter_expansion[position] {
                return true;
            }
            match character {
                // `~` 只在引号外展开，且必须后接未加引号的 `/`（`~"/"` 是字面量）。
                '~' => {
                    unquoted[position]
                        && match visible.get(position + 1) {
                            Some('/') => unquoted.get(position + 1).copied().unwrap_or(false),
                            _ => true,
                        }
                }
                // glob / 花括号字符在任何引号内都是字面量。
                '*' | '?' | '[' => unquoted[position],
                // `{` 可能是参数展开 `${…}` 的一部分（引号内也有效），
                // 只有真正的花括号展开才要求处于引号外。
                '{' => {
                    unquoted[position]
                        || (position > 0 && visible[position - 1] == '$' && dollar_ok[position - 1])
                }
                '$' => dollar_ok[position],
                _ => true,
            }
        });
        if expands {
            return true;
        }
    }
    false
}

/// 该路径组件是否为 glob / 花括号展开（展开结果不是一个固定层级）。
fn is_glob_component(part: &str) -> bool {
    part.contains(['*', '?', '[', '{'])
}

/// 开头的参数扩展是否展开为用户 home：`~`、`$HOME`、`${HOME}`、`${HOME:?}`、
/// `${HOME:-/}` 等。
fn is_home_token(part: &str) -> bool {
    if matches!(part, "~" | "$HOME") {
        return true;
    }
    let Some(rest) = part.strip_prefix("${HOME") else {
        return false;
    };
    // `}` 以及 POSIX 的 `:-`/`-`/`:=`/`=`/`:?`/`?`/`:+`/`+` 修饰符都以内置 HOME
    // 为展开目标；`${HOMEDIR}` 不会命中（`rest` 以其它字符开头）。
    rest == "}" || rest.starts_with([':', '-', '=', '?', '+'])
}

/// 把 `${HOME…}` 形式的参数扩展归一成 `$HOME`，让后续按 `/` 拆分时不会被扩展内部的
/// 斜杠（`${HOME:-/}`）打断，也不会漏掉 `:?` / `:-` 等写法。
fn normalize_home_expansions(word: &str) -> String {
    let characters: Vec<char> = word.chars().collect();
    let mut output = String::with_capacity(word.len());
    let mut index = 0;
    while index < characters.len() {
        if characters[index] == '$' && characters.get(index + 1) == Some(&'{') {
            let name: String = characters[index + 2..].iter().take(4).collect::<String>();
            let modifier = characters.get(index + 6).copied();
            if name == "HOME"
                && matches!(
                    modifier,
                    Some('}') | Some(':') | Some('-') | Some('=') | Some('?') | Some('+')
                )
                && let Some(offset) = characters[index + 6..].iter().position(|c| *c == '}')
            {
                output.push_str("$HOME");
                index += 6 + offset + 1;
                continue;
            }
        }
        output.push(characters[index]);
        index += 1;
    }
    output
}

/// `/dev/sd*`、`/dev/nvme*` 这类块设备路径（`/dev/null`、`/dev/zero` 不算）。
pub(super) fn is_block_device_path(path: &str) -> bool {
    // `of=/dev/../dev/sda`、`/dev/./sda`、`/dev//sda` 都指向同一设备。
    let normalized = lexical_normalize(path);
    const BLOCK_PREFIXES: [&str; 10] = [
        "/dev/sd",
        "/dev/hd",
        "/dev/vd",
        "/dev/xvd",
        "/dev/nvme",
        "/dev/mmcblk",
        "/dev/dm-",
        "/dev/mapper/",
        "/dev/disk/",
        "/dev/loop",
    ];
    BLOCK_PREFIXES
        .iter()
        .any(|prefix| normalized.starts_with(prefix))
}

/// 词法归一化：去掉 `.`、重复 `/`，并折叠 `..`（不访问文件系统）。
fn lexical_normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

/// Windows 盘符根：`C:`、`C:\`、`C:\*`、`$env:SystemDrive\`。
pub(super) fn is_windows_root_like(word: &str) -> bool {
    let word = word.trim().trim_matches('"').trim_matches('\'');
    if word.eq_ignore_ascii_case("$env:SystemDrive")
        || word.eq_ignore_ascii_case("$env:SystemDrive\\")
        || word.eq_ignore_ascii_case("%SystemDrive%")
        || word.eq_ignore_ascii_case("%SystemDrive%\\")
    {
        return true;
    }
    let bytes = word.as_bytes();
    if bytes.len() < 2 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return false;
    }
    word[2..]
        .trim_end_matches(['\\', '/'])
        .trim_end_matches('*')
        .trim_end_matches(['\\', '/'])
        .is_empty()
}
