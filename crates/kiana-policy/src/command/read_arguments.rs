use super::normalized_program;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SearchOption {
    Switch,
    Value,
    Pattern,
    Path,
    PatternFile,
}

pub(crate) struct SearchArguments<'a> {
    pub(crate) safe: bool,
    pub(crate) paths: Vec<&'a str>,
}

/// Recognize complete switches and their arity so a search expression is never
/// mistaken for a file operand. An unrecognized option invalidates read-only use.
pub(crate) fn search_arguments<'a>(program: &str, args: &'a [String]) -> SearchArguments<'a> {
    let mut safe = true;
    let mut paths = Vec::new();
    let mut positionals = Vec::new();
    let mut options = true;
    let mut named_pattern = false;
    let mut implicit_root = program == "rg";
    let mut arguments = args.iter().map(String::as_str);
    while let Some(arg) = arguments.next() {
        if options && arg == "--" {
            options = false;
            continue;
        }
        if !options || !arg.starts_with('-') || arg == "-" {
            positionals.push(arg);
            continue;
        }
        if program == "rg" && arg == "--files" {
            named_pattern = true;
        }
        if program == "grep"
            && (matches!(arg, "--recursive" | "--dereference-recursive")
                || (!arg.starts_with("--") && arg[1..].starts_with(['r', 'R'])))
        {
            implicit_root = true;
        }
        if program == "grep" && matches!(arg, "--color" | "--colour") {
            continue;
        }
        let (option, attached, known) = if arg.starts_with("--") {
            let (flag, attached) = arg
                .split_once('=')
                .map_or((arg, None), |(flag, value)| (flag, Some(value)));
            let kind = long_search_option(program, flag);
            let abbreviated_file = program == "grep"
                && flag.starts_with("--exclude-f")
                && "--exclude-from".starts_with(flag);
            (
                kind.or(abbreviated_file.then_some(SearchOption::Path)),
                attached,
                kind.is_some(),
            )
        } else {
            short_search_options(program, &arg[1..])
        };
        safe &= known;
        let Some(option) = option else { continue };
        if option == SearchOption::Switch {
            safe &= attached.is_none();
            continue;
        }
        let Some(value) = attached.or_else(|| arguments.next()) else {
            safe = false;
            break;
        };
        named_pattern |= matches!(option, SearchOption::Pattern | SearchOption::PatternFile);
        if matches!(option, SearchOption::Path | SearchOption::PatternFile) {
            paths.push(value);
        }
    }
    let mut files = positionals
        .into_iter()
        .skip(usize::from(!named_pattern))
        .peekable();
    if implicit_root && files.peek().is_none() {
        paths.push(".");
    }
    paths.extend(files);
    SearchArguments { safe, paths }
}

fn short_search_options<'a>(
    program: &str,
    group: &'a str,
) -> (Option<SearchOption>, Option<&'a str>, bool) {
    use SearchOption::*;
    let switches = if program == "rg" {
        "0abcFhHiIlLnoPqSsuvwxUAN"
    } else {
        "abchHiIlLnqrsuvVwxoEFRPGUZz"
    };
    let mut known = true;
    for (index, flag) in group.char_indices() {
        let option = match flag {
            'e' => Pattern,
            'f' => PatternFile,
            'A' | 'B' | 'C' | 'm' => Value,
            'g' | 'M' | 't' | 'T' | 'j' if program == "rg" => Value,
            flag => {
                known &= switches.contains(flag);
                continue;
            }
        };
        let attached = &group[index + flag.len_utf8()..];
        return (
            Some(option),
            (!attached.is_empty()).then_some(attached),
            known,
        );
    }
    (Some(Switch), None, known)
}

fn long_search_option(program: &str, option: &str) -> Option<SearchOption> {
    use SearchOption::*;
    Some(match option {
        "--regexp" => Pattern,
        "--file" => PatternFile,
        "--ignore-file" if program == "rg" => Path,
        "--exclude-from" if program == "grep" => Path,
        "--after-context" | "--before-context" | "--context" | "--max-count" | "--color"
        | "--colour" | "--exclude" | "--exclude-dir" | "--include" => Value,
        "--glob" | "--iglob" | "--type" | "--type-not" | "--max-depth" | "--max-filesize"
        | "--encoding" | "--threads" | "--sort" | "--sortr"
            if program == "rg" =>
        {
            Value
        }
        "--line-number"
        | "--with-filename"
        | "--no-filename"
        | "--ignore-case"
        | "--invert-match"
        | "--fixed-strings"
        | "--word-regexp"
        | "--line-regexp"
        | "--only-matching"
        | "--count"
        | "--files-with-matches"
        | "--files-without-match"
        | "--quiet"
        | "--text"
        | "--null"
        | "--no-messages"
        | "--help"
        | "--version" => Switch,
        "--recursive"
        | "--dereference-recursive"
        | "--extended-regexp"
        | "--basic-regexp"
        | "--perl-regexp"
        | "--null-data"
            if program == "grep" =>
        {
            Switch
        }
        "--files" | "--hidden" | "--no-ignore" | "--no-config" | "--smart-case"
        | "--case-sensitive" | "--no-heading" | "--heading" | "--column" | "--follow"
        | "--multiline" | "--crlf" | "--pcre2" | "--count-matches"
            if program == "rg" =>
        {
            Switch
        }
        _ => return None,
    })
}

pub(crate) fn read_operands(words: &[String]) -> Vec<&str> {
    let Some((program, args)) = words.split_first() else {
        return Vec::new();
    };
    let program = normalized_program(program);
    match program.as_str() {
        "rg" | "grep" => search_arguments(&program, args).paths,
        "find" => find_operands(args),
        "sed" => sed_operands(args),
        program => file_operands(program, args),
    }
}

fn find_operands(args: &[String]) -> Vec<&str> {
    let mut args = args.iter().map(String::as_str).peekable();
    while let Some(arg) = args.peek().copied() {
        match arg {
            "-H" | "-L" | "-P" => {
                args.next();
            }
            "-D" => {
                args.next();
                args.next();
            }
            _ if arg.starts_with("-D") || arg.starts_with("-O") => {
                args.next();
            }
            "--" => {
                args.next();
                break;
            }
            _ => break,
        }
    }
    let mut roots = Vec::new();
    while args
        .peek()
        .is_some_and(|arg| !arg.starts_with(['-', '!', '(', ')', ',']))
    {
        roots.extend(args.next());
    }
    if roots.is_empty() && !args.peek().is_some_and(|arg| *arg == "-files0-from") {
        roots.push(".");
    }
    while let Some(option) = args.next() {
        if find_path_option(option) {
            roots.extend(args.next());
        }
    }
    roots
}

pub(crate) fn find_is_read_only(args: &[String]) -> bool {
    let mut args = args.iter().map(String::as_str);
    for word in args.by_ref() {
        if !matches!(word, "-H" | "-L" | "-P") && word.starts_with(['-', '!', '(', ')']) {
            return find_expression_is_read_only(word, args);
        }
    }
    true
}

fn find_expression_is_read_only<'a>(first: &'a str, args: impl Iterator<Item = &'a str>) -> bool {
    let mut args = std::iter::once(first).chain(args);
    while let Some(arg) = args.next() {
        if arg == "-files0-from" {
            return false;
        }
        if find_path_option(arg)
            || matches!(
                arg,
                "-name"
                    | "-iname"
                    | "-path"
                    | "-ipath"
                    | "-regex"
                    | "-iregex"
                    | "-type"
                    | "-xtype"
                    | "-maxdepth"
                    | "-mindepth"
                    | "-size"
                    | "-mtime"
                    | "-mmin"
                    | "-atime"
                    | "-amin"
                    | "-ctime"
                    | "-cmin"
                    | "-user"
                    | "-group"
                    | "-perm"
                    | "-links"
                    | "-inum"
                    | "-printf"
            )
        {
            if args.next().is_none() {
                return false;
            }
        } else if !matches!(
            arg,
            "!" | "("
                | ")"
                | "-and"
                | "-or"
                | "-not"
                | "-a"
                | "-o"
                | "-print"
                | "-print0"
                | "-ls"
                | "-empty"
                | "-prune"
                | "-quit"
                | "-depth"
                | "-xdev"
                | "-mount"
                | "-true"
                | "-false"
                | "-readable"
                | "-writable"
                | "-executable"
                | "-nouser"
                | "-nogroup"
        ) {
            return false;
        }
    }
    true
}

fn find_path_option(word: &str) -> bool {
    matches!(
        word,
        "-newer" | "-anewer" | "-cnewer" | "-samefile" | "-files0-from"
    )
}

fn sed_operands(args: &[String]) -> Vec<&str> {
    if let [flag, script, rest @ ..] = args
        && flag == "-n"
        && !script.starts_with('-')
    {
        return file_operands("sed", rest);
    }
    file_operands("sed", args)
}

fn file_operands<'a>(program: &str, args: &'a [String]) -> Vec<&'a str> {
    let mut args = args.iter().map(String::as_str);
    let mut options = true;
    let mut paths = Vec::new();
    while let Some(arg) = args.next() {
        if options && arg == "--" {
            options = false;
            continue;
        }
        if options && arg.starts_with('-') {
            if let Some(attached) = path_option(program, arg) {
                paths.extend(attached.or_else(|| args.next()));
            }
            continue;
        }
        if matches!(
            program,
            "cat" | "head" | "tail" | "ls" | "wc" | "stat" | "file" | "sed"
        ) || (program != "date" && path_like(arg))
        {
            paths.push(arg);
        }
    }
    paths
}

/// `Some(None)` consumes the following argument, while `Some(Some(path))`
/// represents a path attached to the option.
fn path_option<'a>(program: &str, word: &'a str) -> Option<Option<&'a str>> {
    if word.starts_with("--") {
        let (flag, value) = word
            .split_once('=')
            .map_or((word, None), |(flag, value)| (flag, Some(value)));
        let path_flags = ["--file", "--files-from", "--files0-from", "--ignore-file"];
        if path_flags.contains(&flag)
            || (matches!(program, "date" | "file" | "wc")
                && flag.len() > 2
                && path_flags.iter().any(|name| name.starts_with(flag)))
            || (program == "date" && flag == "--reference")
            || (program == "file" && flag == "--magic-file")
        {
            return Some(value);
        }
        return None;
    }
    let (with_value, path_values) = match program {
        "date" => ("dfrIs", "fr"),
        "file" => ("efmP", "fm"),
        "git" if word.starts_with("-O") => ("O", "O"),
        "sed" => ("efil", "f"),
        _ => return None,
    };
    let rest = word.strip_prefix('-')?;
    let (index, flag) = rest
        .char_indices()
        .find(|&(_, flag)| with_value.contains(flag))?;
    if !path_values.contains(flag) {
        return None;
    }
    let attached = &rest[index + 1..];
    Some((!attached.is_empty()).then_some(attached))
}

pub(crate) fn reads_file_list(words: &[String]) -> bool {
    let Some((program, args)) = words.split_first() else {
        return false;
    };
    let program = normalized_program(program);
    args.iter()
        .take_while(|arg| arg.as_str() != "--")
        .any(|arg| {
            let flag = arg.split('=').next().unwrap_or_default();
            match program.as_str() {
                "file" => {
                    (flag.starts_with("--files") && "--files-from".starts_with(flag))
                        || flag.strip_prefix('-').is_some_and(|short| {
                            !short.starts_with('-')
                                && short.chars().find(|&flag| "efmP".contains(flag)) == Some('f')
                        })
                }
                "wc" => flag.starts_with("--files") && "--files0-from".starts_with(flag),
                "find" => flag == "-files0-from",
                _ => false,
            }
        })
}

fn path_like(word: &str) -> bool {
    word.starts_with(['~', '.', '$']) || word.contains(['/', '\\'])
}
