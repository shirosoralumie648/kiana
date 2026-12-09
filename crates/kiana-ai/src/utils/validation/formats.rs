//! TypeBox 内置的 `format` 校验。

use unicode_normalization::UnicodeNormalization;

use super::hostnames::{is_hostname_format, is_idn_hostname_format};
use super::js_regex;
use super::patterns::regex_is_match;

fn regex_from(source: &str) -> fancy_regex::Regex {
    fancy_regex::Regex::new(source).expect("内置正则必须可编译")
}

/// `IsDate`（RFC 3339 的 `YYYY-MM-DD`，含闰年与每月天数）。
fn is_date_format(text: &str) -> bool {
    const DAYS: [u32; 13] = [0, 31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    static DATE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let date = DATE.get_or_init(|| regex::Regex::new(r"^(\d\d\d\d)-(\d\d)-(\d\d)$").expect("date"));
    let Some(captures) = date.captures(text) else {
        return false;
    };
    let parse = |index: usize| -> u32 { captures[index].parse().unwrap_or(0) };
    let year = parse(1);
    let month = parse(2);
    let day = parse(3);
    let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let max_day = if month == 2 && is_leap {
        29
    } else {
        DAYS.get(month as usize).copied().unwrap_or(0)
    };
    (1..=12).contains(&month) && day >= 1 && day <= max_day
}

/// `IsTime`（`strictTimeZone = true`）。
fn is_time_format(text: &str) -> bool {
    static TIME: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let time = TIME.get_or_init(|| {
        regex::Regex::new(r"^(\d\d):(\d\d):(\d\d)(?:\.\d+)?(?:([Zz])|([+-])(\d\d):(\d\d))?$")
            .expect("time")
    });
    let Some(captures) = time.captures(text) else {
        return false;
    };
    // 严格时区：必须带 `Z`/`z` 或偏移。
    if captures.get(4).is_none() && captures.get(5).is_none() {
        return false;
    }
    let parse = |index: usize| -> i64 {
        captures
            .get(index)
            .map_or(0, |m| m.as_str().parse().unwrap_or(0))
    };
    let (hour, minute, second) = (parse(1), parse(2), parse(3));
    if hour > 23 || minute > 59 || second > 60 {
        return false;
    }
    let tz_hour = parse(6);
    let tz_minute = parse(7);
    if tz_hour > 23 || tz_minute > 59 {
        return false;
    }
    if second < 60 {
        return true;
    }
    // 闰秒：必须落在 23:59:60 UTC。
    let sign = if captures.get(5).is_some_and(|m| m.as_str() == "-") {
        -1
    } else {
        1
    };
    let total = hour * 60 + minute - sign * (tz_hour * 60 + tz_minute);
    ((total % 1440) + 1440) % 1440 == 1439
}

/// `IsDateTime`：按 `T`/`t` 切成两段，分别过 `IsDate` 与 `IsTime`。
fn is_date_time_format(text: &str) -> bool {
    let mut parts = text.split(['T', 't']);
    let (Some(date), Some(time)) = (parts.next(), parts.next()) else {
        return false;
    };
    // `split` 后的第三段（多出来的 `T`）让 `dateTime.length === 2` 失败。
    if parts.next().is_some() {
        return false;
    }
    is_date_format(date) && is_time_format(time)
}

/// `IsIPv4`。
fn is_ipv4_format(text: &str) -> bool {
    static IPV4: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    IPV4.get_or_init(|| {
        regex::Regex::new(
            r"^(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)$",
        )
        .expect("ipv4")
    })
    .is_match(text)
}

/// `IsIPv6`。
fn is_ipv6_format(text: &str) -> bool {
    static IPV6: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    IPV6.get_or_init(|| {
        regex::Regex::new(
            r"(?i)^(?:(?:(?:[0-9a-f]{1,4}:){6}|::(?:[0-9a-f]{1,4}:){5}|(?:[0-9a-f]{1,4})?::(?:[0-9a-f]{1,4}:){4}|(?:(?:[0-9a-f]{1,4}:)?[0-9a-f]{1,4})?::(?:[0-9a-f]{1,4}:){3}|(?:(?:[0-9a-f]{1,4}:){0,2}[0-9a-f]{1,4})?::(?:[0-9a-f]{1,4}:){2}|(?:(?:[0-9a-f]{1,4}:){0,3}[0-9a-f]{1,4})?::[0-9a-f]{1,4}:|(?:(?:[0-9a-f]{1,4}:){0,4}[0-9a-f]{1,4})?::)(?:[0-9a-f]{1,4}:[0-9a-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:(?:[0-9a-f]{1,4}:){0,5}[0-9a-f]{1,4})?::[0-9a-f]{1,4}|(?:(?:[0-9a-f]{1,4}:){0,6}[0-9a-f]{1,4})?::)$",
        )
        .expect("ipv6")
    })
    .is_match(text)
}

/// `IsEmail`。
fn is_email_format(text: &str) -> bool {
    static EMAIL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    EMAIL
        .get_or_init(|| {
            regex::Regex::new(
                r#"(?i)^(?:[a-z0-9!#$%&'*+/=?^_`{|}~-]+(?:\.[a-z0-9!#$%&'*+/=?^_`{|}~-]+)*|"(?:[^"\\]|\\[\x20-\x7e])*")@(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)*|\[(?:IPv6:[a-f0-9:]+|(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3})\])$"#,
            )
            .expect("email")
        })
        .is_match(text)
}

/// `IsUuid`。
fn is_uuid_format(text: &str) -> bool {
    static UUID: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    UUID.get_or_init(|| {
        regex::Regex::new(r"(?i)^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$").expect("uuid")
    })
    .is_match(text)
}

/// `IsDuration`。
fn is_duration_format(text: &str) -> bool {
    static DURATION: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    DURATION
        .get_or_init(|| {
            regex::Regex::new(
                r"^P((\d+Y(\d+M(\d+D)?)?|\d+M(\d+D)?|\d+D)(T(\d+H(\d+M(\d+S)?)?|\d+M(\d+S)?|\d+S))?|T(\d+H(\d+M(\d+S)?)?|\d+M(\d+S)?|\d+S)|\d+W)$",
            )
            .expect("duration")
        })
        .is_match(text)
}

/// `IsJsonPointer`。
fn is_json_pointer_format(text: &str) -> bool {
    static POINTER: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    POINTER
        .get_or_init(|| regex::Regex::new(r"^(?:/(?:[^~/]|~0|~1)*)*$").expect("pointer"))
        .is_match(text)
}

/// `IsRelativeJsonPointer`。
fn is_relative_json_pointer_format(text: &str) -> bool {
    static POINTER: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    POINTER
        .get_or_init(|| {
            regex::Regex::new(r"^(?:0|[1-9][0-9]*)(?:#|(?:/(?:[^~/]|~0|~1)*)*)$").expect("rel")
        })
        .is_match(text)
}

/// `IsJsonPointerUriFragment`。
fn is_json_pointer_uri_fragment_format(text: &str) -> bool {
    static POINTER: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    POINTER
        .get_or_init(|| {
            regex::Regex::new(r"(?i)^#(?:/(?:[a-z0-9_\-.!$&'()*+,;:=@]|%[0-9a-f]{2}|~0|~1)*)*$")
                .expect("frag")
        })
        .is_match(text)
}

/// `IsUri`（TypeBox `format/uri.mjs` 的 RFC 3986 正则）。
fn is_uri_format(text: &str) -> bool {
    static URI: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    URI.get_or_init(|| compile_js_ascii_regex(URI_PATTERN))
        .is_match(text)
}

/// 编译 TypeBox 的正则字面量（JS 无 `u` 标志：大小写折叠与 `\d` 都只认 ASCII，
/// Rust 侧用 `(?i-u)` 复刻）。
fn compile_js_ascii_regex(source: &str) -> regex::Regex {
    regex::Regex::new(&format!("(?i-u){source}")).expect("内置正则必须可编译")
}

/// `uri` 的正文（TypeBox 1.3.27 `format/uri.mjs` 的 RFC 3986 正则，逐字）。
const URI_PATTERN: &str = r"^[a-z][a-z0-9+\-.]*:(?:\/\/(?:(?:[-a-z0-9._~!$&'()*+,;=:]|%[0-9a-f]{2})*@)?(?:\[(?:(?:(?:[\da-f]{1,4}:){6}(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|::(?:[\da-f]{1,4}:){5}(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:[\da-f]{1,4})?::(?:[\da-f]{1,4}:){4}(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:(?:[\da-f]{1,4}:){0,1}[\da-f]{1,4})?::(?:[\da-f]{1,4}:){3}(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:(?:[\da-f]{1,4}:){0,2}[\da-f]{1,4})?::(?:[\da-f]{1,4}:){2}(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:(?:[\da-f]{1,4}:){0,3}[\da-f]{1,4})?::[\da-f]{1,4}:(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:(?:[\da-f]{1,4}:){0,4}[\da-f]{1,4})?::(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:(?:[\da-f]{1,4}:){0,5}[\da-f]{1,4})?::[\da-f]{1,4}|(?:(?:[\da-f]{1,4}:){0,6}[\da-f]{1,4})?::)|v[0-9a-f]+\.[-a-z0-9._~!$&'()*+,;=:]+)\]|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)|(?:[-a-z0-9._~!$&'()*+,;=]|%[0-9a-f]{2})*)(?::\d*)?(?:\/(?:[-a-z0-9._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*|\/(?:(?:[-a-z0-9._~!$&'()*+,;=:@]|%[0-9a-f]{2})+(?:\/(?:[-a-z0-9._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*)?|(?:[-a-z0-9._~!$&'()*+,;=:@]|%[0-9a-f]{2})+(?:\/(?:[-a-z0-9._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*)?(?:\?(?:[-a-z0-9._~!$&'()*+,;=:@/?]|%[0-9a-f]{2})*)?(?:#(?:[-a-z0-9._~!$&'()*+,;=:@/?]|%[0-9a-f]{2})*)?$";

/// `IsUriReference`：与 `uri` 的区别是 scheme 段整体可选。
fn is_uri_reference_format(text: &str) -> bool {
    static URI_REFERENCE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    URI_REFERENCE
        .get_or_init(|| compile_js_ascii_regex(URI_REFERENCE_PATTERN))
        .is_match(text)
}

/// `uri-reference` 的正文（scheme 可选）。
const URI_REFERENCE_PATTERN: &str = r"^(?:[a-z][a-z0-9+\-.]*:(?:\/\/(?:(?:[-a-z0-9._~!$&'()*+,;=:]|%[0-9a-f]{2})*@)?(?:\[(?:(?:(?:[\da-f]{1,4}:){6}(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|::(?:[\da-f]{1,4}:){5}(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:[\da-f]{1,4})?::(?:[\da-f]{1,4}:){4}(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:(?:[\da-f]{1,4}:){0,1}[\da-f]{1,4})?::(?:[\da-f]{1,4}:){3}(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:(?:[\da-f]{1,4}:){0,2}[\da-f]{1,4})?::(?:[\da-f]{1,4}:){2}(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:(?:[\da-f]{1,4}:){0,3}[\da-f]{1,4})?::[\da-f]{1,4}:(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:(?:[\da-f]{1,4}:){0,4}[\da-f]{1,4})?::(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:(?:[\da-f]{1,4}:){0,5}[\da-f]{1,4})?::[\da-f]{1,4}|(?:(?:[\da-f]{1,4}:){0,6}[\da-f]{1,4})?::)|v[0-9a-f]+\.[-a-z0-9._~!$&'()*+,;=:]+)\]|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)|(?:[-a-z0-9._~!$&'()*+,;=]|%[0-9a-f]{2})*)(?::\d*)?(?:\/(?:[-a-z0-9._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*|\/(?:(?:[-a-z0-9._~!$&'()*+,;=:@]|%[0-9a-f]{2})+(?:\/(?:[-a-z0-9._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*)?|(?:[-a-z0-9._~!$&'()*+,;=:@]|%[0-9a-f]{2})+(?:\/(?:[-a-z0-9._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*)?|(?:\/\/(?:(?:[-a-z0-9._~!$&'()*+,;=:]|%[0-9a-f]{2})*@)?(?:\[(?:(?:(?:[\da-f]{1,4}:){6}(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|::(?:[\da-f]{1,4}:){5}(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:[\da-f]{1,4})?::(?:[\da-f]{1,4}:){4}(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:(?:[\da-f]{1,4}:){0,1}[\da-f]{1,4})?::(?:[\da-f]{1,4}:){3}(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:(?:[\da-f]{1,4}:){0,2}[\da-f]{1,4})?::(?:[\da-f]{1,4}:){2}(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:(?:[\da-f]{1,4}:){0,3}[\da-f]{1,4})?::[\da-f]{1,4}:(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:(?:[\da-f]{1,4}:){0,4}[\da-f]{1,4})?::(?:[\da-f]{1,4}:[\da-f]{1,4}|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d))|(?:(?:[\da-f]{1,4}:){0,5}[\da-f]{1,4})?::[\da-f]{1,4}|(?:(?:[\da-f]{1,4}:){0,6}[\da-f]{1,4})?::)|v[0-9a-f]+\.[-a-z0-9._~!$&'()*+,;=:]+)\]|(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)|(?:[-a-z0-9._~!$&'()*+,;=]|%[0-9a-f]{2})*)(?::\d*)?(?:\/(?:[-a-z0-9._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*|\/(?:(?:[-a-z0-9._~!$&'()*+,;=:@]|%[0-9a-f]{2})+(?:\/(?:[-a-z0-9._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*)?|(?:[-a-z0-9._~!$&'()*+,;=@]|%[0-9a-f]{2})+(?:\/(?:[-a-z0-9._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*)?)(?:\?(?:[-a-z0-9._~!$&'()*+,;=:@/?]|%[0-9a-f]{2})*)?(?:#(?:[-a-z0-9._~!$&'()*+,;=:@/?]|%[0-9a-f]{2})*)?$";

type OnceLockRegex = std::sync::OnceLock<fancy_regex::Regex>;

/// `IsUriTemplate`。
fn is_uri_template_format(text: &str) -> bool {
    static TEMPLATE: OnceLockRegex = std::sync::OnceLock::new();
    TEMPLATE
        .get_or_init(|| regex_from(r#"(?i)^(?:(?:[^\x00-\x20"<>%\\^`{|}\x7f]|%[0-9a-f]{2})|\{[+#./;?&=,!@|]?(?:[a-z0-9_]|%[0-9a-f]{2})+(?:\.(?:[a-z0-9_]|%[0-9a-f]{2})+)*(?::[1-9]\d{0,3}|\*)?(?:,(?:[a-z0-9_]|%[0-9a-f]{2})+(?:\.(?:[a-z0-9_]|%[0-9a-f]{2})+)*(?::[1-9]\d{0,3}|\*)?)*\})*$"#))
        .is_match(text)
        .unwrap_or(false)
}

/// `IsRegex`：`new RegExp(value, 'u')` 不抛错（TypeBox `format/regex.mjs`）。
///
/// V8 的 `u` 模式语法与 Rust `regex` 语法不同（`{`/`}`/`]` 的孤立括号、受限的 identity
/// escape、字符类范围端点、`\k<name>`/数字反向引用等），因此这里用一个显式的
/// ECMAScript `Pattern[u]` 语法校验器，而不是借用 Rust 正则编译器。
fn is_regex_format(text: &str) -> bool {
    js_regex::is_valid_u_pattern(text)
}

/// `IsIri`：拒绝非法字符与畸形百分号编码，其余交给 URL 解析器（Rust 侧用 `url` 近似）。
fn is_iri_format(text: &str) -> bool {
    // 前瞻 `(?![0-9a-fA-F]{2})` 是 TS 原型的写法；`regex` crate 不支持前瞻，因此用
    // `fancy_regex`（本 crate 已依赖，见 `utils/overflow.rs`）。
    static INVALID: std::sync::OnceLock<fancy_regex::Regex> = std::sync::OnceLock::new();
    static IPV_FUTURE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let invalid = INVALID.get_or_init(|| {
        fancy_regex::Regex::new(r"[\x00-\x20<>\^`{|}\\]|%(?![0-9a-fA-F]{2})").expect("iri")
    });
    !regex_is_match(invalid, text) && url_can_parse(&narrow_ipv_future(text, &IPV_FUTURE))
}

/// TypeBox `format/iri.mjs` 的 `NarrowIpvFuture`：WHATWG URL 解析器拒绝 RFC 3987 允许的
/// IPvFuture 字面量（如 `http://[v1.fe]/`），TypeBox 在解析前把它替换成 `[::1]`（仅当输入
/// 短于 2048 个 UTF-16 码元，避免在大字符串上做替换）。
fn narrow_ipv_future(text: &str, pattern: &std::sync::OnceLock<regex::Regex>) -> String {
    if text.encode_utf16().count() >= 2048 {
        return text.to_string();
    }
    let pattern = pattern
        .get_or_init(|| regex::Regex::new(r"\[[vV][0-9a-fA-F]+\.[^\]]+\]").expect("ipvfuture"));
    match pattern.find(text) {
        Some(found) => {
            let mut narrowed = String::with_capacity(text.len() - found.as_str().len() + 5);
            narrowed.push_str(&text[..found.start()]);
            narrowed.push_str("[::1]");
            narrowed.push_str(&text[found.end()..]);
            narrowed
        }
        None => text.to_string(),
    }
}

/// `IsUrl`（`URL.canParse(value)`）。
fn is_url_format(text: &str) -> bool {
    url_can_parse(text)
}

/// `IsIriReference`：非法字符 + 畸形 scheme + 相对解析。
fn is_iri_reference_format(text: &str) -> bool {
    static INVALID: std::sync::OnceLock<fancy_regex::Regex> = std::sync::OnceLock::new();
    static MALFORMED: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let invalid = INVALID.get_or_init(|| {
        fancy_regex::Regex::new(r"[\x00-\x20\x7F\\]|%(?![0-9a-fA-F]{2})").expect("iri-ref")
    });
    let malformed = MALFORMED
        .get_or_init(|| regex::Regex::new(r"^[a-zA-Z][a-zA-Z0-9+\-.]*//").expect("scheme"));
    !regex_is_match(invalid, text) && !malformed.is_match(text) && url_can_parse_relative(text)
}

/// `URL.canParse(value)`。
fn url_can_parse(text: &str) -> bool {
    url::Url::parse(text).is_ok()
}

/// `URL.canParse(value, 'http://example.com')`：相对解析。
fn url_can_parse_relative(text: &str) -> bool {
    url::Url::options()
        .base_url(Some(&url::Url::parse("http://example.com").expect("base")))
        .parse(text)
        .is_ok()
}

/// `IsIdnEmail`（先 `normalize("NFC")`，再用 TypeBox 的 `u` 模式正则）。
fn is_idn_email_format(text: &str) -> bool {
    static IDN_EMAIL: std::sync::OnceLock<fancy_regex::Regex> = std::sync::OnceLock::new();
    let pattern = IDN_EMAIL.get_or_init(|| {
        fancy_regex::Regex::new(
            r#"(?iu)^(?:[A-Za-z0-9!#$%&'*+/=?^_`{|}~\u{0080}-\u{10FFFF}-]+(?:\.[A-Za-z0-9!#$%&'*+/=?^_`{|}~\u{0080}-\u{10FFFF}-]+)*|"(?:[^"\\]|\\.)*")@[\p{L}\p{N}](?:[\p{L}\p{N}-]{0,62})(?<!-)(?:\.[\p{L}\p{N}](?:[\p{L}\p{N}-]{0,62})(?<!-))*$"#,
        )
        .expect("idn-email")
    });
    // TS: `value.normalize("NFC")`。JS 的 `u` 正则量词按码点计数，Rust 同样按字符。
    let normalized: String = text.nfc().collect();
    regex_is_match(pattern, &normalized)
}

/// `Format.Test(format, value)`：未注册的格式一律通过。
pub(super) fn format_test(name: &str, text: &str) -> bool {
    match name {
        "date-time" => is_date_time_format(text),
        "date" => is_date_format(text),
        "duration" => is_duration_format(text),
        "email" => is_email_format(text),
        "hostname" => is_hostname_format(text),
        "idn-email" => is_idn_email_format(text),
        "idn-hostname" => is_idn_hostname_format(text),
        "ipv4" => is_ipv4_format(text),
        "ipv6" => is_ipv6_format(text),
        "iri-reference" => is_iri_reference_format(text),
        "iri" => is_iri_format(text),
        "json-pointer-uri-fragment" => is_json_pointer_uri_fragment_format(text),
        "json-pointer" => is_json_pointer_format(text),
        "regex" => is_regex_format(text),
        "relative-json-pointer" => is_relative_json_pointer_format(text),
        "time" => is_time_format(text),
        "uri-reference" => is_uri_reference_format(text),
        "uri-template" => is_uri_template_format(text),
        "uri" => is_uri_format(text),
        "url" => is_url_format(text),
        "uuid" => is_uuid_format(text),
        _ => true,
    }
}
