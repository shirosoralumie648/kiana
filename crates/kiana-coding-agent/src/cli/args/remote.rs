//! 将 URL 或 SCP 风格的远端位置分解为连接参数和工作目录，保留主机校验所需的别名。

use url::Url;

pub(crate) fn availability_error(args: &super::Args) -> Option<&'static str> {
    args.remote.as_ref()?;
    if args.ephemeral {
        Some("--remote is unavailable with --ephemeral")
    } else if args.offline || kiana_core::config::is_offline_mode_enabled() {
        Some("--remote is unavailable in offline mode")
    } else {
        None
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RemoteLocation {
    pub(crate) user: String,
    pub(crate) host: String,
    pub(crate) port: Option<u16>,
    pub(crate) cwd: Option<String>,
}

const LOCATION_ERROR: &str = "--remote requires ssh://user@host[:port][/path] or user@host:/path";

impl RemoteLocation {
    pub(crate) fn parse(value: &str) -> Result<Self, &'static str> {
        let location = if value.starts_with("ssh://") {
            Self::parse_url(value)?
        } else {
            Self::parse_scp(value)?
        };
        let invalid_endpoint = |value: &str| {
            value.is_empty()
                || value.starts_with('-')
                || value.chars().any(|character| {
                    !(character.is_ascii_alphanumeric() || ".:_-".contains(character))
                })
        };
        if invalid_endpoint(&location.user)
            || invalid_endpoint(&location.host)
            || location.port == Some(0)
            || location.cwd.as_deref().is_some_and(invalid_cwd)
        {
            return Err(LOCATION_ERROR);
        }
        Ok(location)
    }

    fn parse_url(value: &str) -> Result<Self, &'static str> {
        let address = Url::parse(value).map_err(|_| LOCATION_ERROR)?;
        if address.password().is_some() || address.query().is_some() || address.fragment().is_some()
        {
            return Err(LOCATION_ERROR);
        }
        let cwd = if address.path().is_empty() {
            None
        } else {
            Some(decode_remote_path(address.path())?)
        };
        Ok(Self {
            user: address.username().to_owned(),
            host: address
                .host_str()
                .ok_or(LOCATION_ERROR)?
                .trim_matches(['[', ']'])
                .to_owned(),
            port: address.port(),
            cwd,
        })
    }

    fn parse_scp(value: &str) -> Result<Self, &'static str> {
        let (user, remainder) = value.split_once('@').ok_or(LOCATION_ERROR)?;
        let (host, path) = if let Some(remainder) = remainder.strip_prefix('[') {
            remainder.split_once("]:").ok_or(LOCATION_ERROR)?
        } else {
            remainder.split_once(':').ok_or(LOCATION_ERROR)?
        };
        if path.is_empty() {
            return Err(LOCATION_ERROR);
        }
        Ok(Self {
            user: user.to_owned(),
            host: host.to_owned(),
            port: None,
            cwd: Some(path.to_owned()),
        })
    }

    pub(crate) fn host_key_alias(&self) -> String {
        match self.port {
            Some(port) if port != 22 => format!("[{}]:{port}", self.host),
            _ => self.host.clone(),
        }
    }
}

// SSH URLs use POSIX paths regardless of the local client's platform.
fn decode_remote_path(path: &str) -> Result<String, &'static str> {
    let mut decoded = Vec::with_capacity(path.len());
    let mut bytes = path.as_bytes();
    while let [first, rest @ ..] = bytes {
        if let [b'%', high, low, tail @ ..] = bytes {
            let mut escaped = [0];
            if hex::decode_to_slice([*high, *low], &mut escaped).is_ok() {
                decoded.push(escaped[0]);
                bytes = tail;
                continue;
            }
        }
        decoded.push(*first);
        bytes = rest;
    }
    String::from_utf8(decoded).map_err(|_| LOCATION_ERROR)
}

pub(crate) fn invalid_cwd(path: &str) -> bool {
    path.is_empty() || path.chars().any(char::is_control)
}

pub(super) fn parse_flag(
    arg: &str,
    args: &[String],
    index: &mut usize,
    result: &mut super::Args,
) -> bool {
    let (flag, inline) = arg
        .split_once('=')
        .map_or((arg, None), |(flag, value)| (flag, Some(value)));
    if !matches!(flag, "--remote" | "--remote-cwd") {
        return false;
    }
    let value = super::option_value(inline, args, index);
    match (flag, value) {
        ("--remote", Some(value)) => match RemoteLocation::parse(value) {
            Ok(_) => result.remote = Some(value.to_owned()),
            Err(error) => super::push_error(result, error),
        },
        ("--remote", None) => super::push_error(result, "--remote requires an SSH endpoint"),
        (_, Some(value)) if !invalid_cwd(value) => result.remote_cwd = Some(value.to_owned()),
        _ => super::push_error(result, "--remote-cwd requires a directory"),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_url_and_scp_locations() {
        for (input, user, host, port, cwd) in [
            (
                "ssh://alice@example.test",
                "alice",
                "example.test",
                None,
                None,
            ),
            (
                "ssh://alice@example.test:23/work/a%20b",
                "alice",
                "example.test",
                Some(23),
                Some("/work/a b"),
            ),
            (
                "ssh://alice@example.test/",
                "alice",
                "example.test",
                None,
                Some("/"),
            ),
            (
                "alice@example.test:~/repo",
                "alice",
                "example.test",
                None,
                Some("~/repo"),
            ),
            (
                "ssh://alice@example.test//work/part%2F%E2%98%83+a",
                "alice",
                "example.test",
                None,
                Some("//work/part/☃+a"),
            ),
            ("alice@[::1]:/work", "alice", "::1", None, Some("/work")),
        ] {
            assert_eq!(
                RemoteLocation::parse(input),
                Ok(RemoteLocation {
                    user: user.to_owned(),
                    host: host.to_owned(),
                    port,
                    cwd: cwd.map(str::to_owned),
                })
            );
        }
    }

    #[test]
    fn rejects_ambiguous_or_invalid_endpoints() {
        for input in [
            "https://alice@example.test/",
            "ssh://example.test",
            "ssh://alice:password@example.test",
            "ssh://alice@example.test:0",
            "ssh://alice@example.test/?key=value",
            "ssh://alice@example.test/a%00",
            "ssh://alice@example.test/a%FF",
            "alice@-host:/repo",
            "alice@example.test:",
        ] {
            assert!(RemoteLocation::parse(input).is_err(), "{input}");
        }
    }
}
