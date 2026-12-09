use super::{basename, command_segments, wrappers::strip_wrappers};

/// The URL and normalized host of each explicit fetch target. An empty host
/// signals an unresolved destination so a domain restriction can fail closed.
pub(crate) fn network_targets(words: &[String]) -> Vec<(String, String)> {
    let Some(program) = words.first() else {
        return Vec::new();
    };
    let program = super::normalized_program(program);
    let powershell = matches!(
        program.as_str(),
        "invoke-webrequest" | "invoke-restmethod" | "iwr" | "irm"
    );
    let mut targets = Vec::new();
    let mut words = words[1..].iter();
    let mut options = true;
    while let Some(word) = words.next() {
        if options && word == "--" {
            options = false;
            continue;
        }
        let (flag, value) = word.split_once('=').unwrap_or((word, ""));
        let normalized_flag = flag.to_ascii_lowercase();
        let target = if options && word.starts_with('-') {
            if matches!((program.as_str(), flag), ("curl", "--url"))
                || (powershell && normalized_flag == "-uri")
            {
                if word.contains('=') {
                    value
                } else {
                    words.next().map_or("", String::as_str)
                }
            } else if powershell && normalized_flag.starts_with("-uri:") {
                &word[5..]
            } else if !powershell && fetch_option_reads_config(&program, flag) {
                targets.push((String::new(), String::new()));
                continue;
            } else {
                if !word.contains('=') && fetch_option_takes_value(&program, &normalized_flag, flag)
                {
                    words.next();
                }
                continue;
            }
        } else {
            word
        };
        targets.push((target.to_owned(), fetch_host(target).unwrap_or_default()));
    }
    if powershell && targets.is_empty() {
        targets.push((String::new(), String::new()));
    }
    targets
}

fn fetch_option_reads_config(program: &str, flag: &str) -> bool {
    match program {
        "curl" => flag == "--config" || flag.starts_with("-K"),
        "wget" => {
            matches!(flag, "--config" | "--input-file" | "--execute")
                || flag.starts_with("-i")
                || flag.starts_with("-e")
        }
        _ => false,
    }
}

fn fetch_option_takes_value(program: &str, normalized: &str, flag: &str) -> bool {
    match program {
        "curl" => matches!(
            flag,
            "-A" | "-b"
                | "-c"
                | "-d"
                | "-e"
                | "-F"
                | "-H"
                | "-o"
                | "-T"
                | "-u"
                | "-X"
                | "--user-agent"
                | "--cookie"
                | "--cookie-jar"
                | "--data"
                | "--data-raw"
                | "--data-binary"
                | "--data-urlencode"
                | "--referer"
                | "--form"
                | "--header"
                | "--output"
                | "--upload-file"
                | "--user"
                | "--request"
                | "--max-time"
                | "--connect-timeout"
        ),
        "wget" => matches!(
            flag,
            "-O" | "-o"
                | "-P"
                | "-T"
                | "-U"
                | "--output-document"
                | "--output-file"
                | "--directory-prefix"
                | "--header"
                | "--user-agent"
                | "--timeout"
        ),
        _ => matches!(
            normalized,
            "-method"
                | "-body"
                | "-headers"
                | "-contenttype"
                | "-outfile"
                | "-infile"
                | "-timeoutsec"
        ),
    }
}

fn fetch_host(target: &str) -> Option<String> {
    if target.is_empty()
        || target.contains(['$', '`', '{', '}'])
        || target.chars().any(char::is_whitespace)
    {
        return None;
    }
    let url = if target.contains("://") {
        url::Url::parse(target).ok()?
    } else {
        url::Url::parse(&format!(
            "http://{}",
            target.strip_prefix("//").unwrap_or(target)
        ))
        .ok()?
    };
    crate::normalize_domain_host(url.host_str()?).ok()
}

/// 命令是否看起来会触达网络（用于提示/规则展示，不参与模式默认）。
pub(crate) fn looks_like_network(command: &str) -> bool {
    for segment in command_segments(command) {
        let words = strip_wrappers(&segment);
        let Some(first) = words.first().map(|word| basename(word)) else {
            continue;
        };
        if matches!(
            first,
            "curl"
                | "wget"
                | "ssh"
                | "scp"
                | "sftp"
                | "nc"
                | "ncat"
                | "telnet"
                | "ping"
                | "dig"
                | "nslookup"
                | "ftp"
        ) {
            return true;
        }
        let subcommand = words.get(1).map(String::as_str);
        let network = match first {
            "git" => matches!(
                subcommand,
                Some("push" | "pull" | "fetch" | "clone" | "remote" | "ls-remote" | "submodule")
            ),
            "npm" | "pnpm" | "yarn" | "bun" => matches!(
                subcommand,
                Some("install" | "add" | "update" | "upgrade" | "publish" | "create")
            ),
            "pip" | "pip3" => matches!(
                subcommand,
                Some("install" | "download" | "wheel" | "uninstall")
            ),
            "cargo" => matches!(
                subcommand,
                Some("install" | "update" | "search" | "publish")
            ),
            "go" => matches!(subcommand, Some("get" | "install" | "mod")),
            "docker" | "podman" => matches!(
                subcommand,
                Some("pull" | "push" | "login" | "search" | "run" | "build")
            ),
            "apt" | "apt-get" | "dnf" | "yum" | "apk" | "brew" | "pacman" => true,
            _ => false,
        };
        if network {
            return true;
        }
    }
    false
}
