use base64::Engine;

/// 按 UTF-16 码元小端序列化（PowerShell `-EncodedCommand` 要求的编码）。
fn utf16le_bytes(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

/// 包成 `powershell -NoProfile -NonInteractive -EncodedCommand <base64(utf16le)>`。
///
/// 脚本走 base64 而不是直接写进命令行：引号、空格与 `$` 都不用再经过远端 shell 的解析，
/// `-NonInteractive` 保证不会停在提示符上。
pub(super) fn powershell(script: &str) -> String {
    format!(
        "powershell -NoProfile -NonInteractive -EncodedCommand {}",
        base64::engine::general_purpose::STANDARD.encode(utf16le_bytes(script))
    )
}

/// POSIX 单引号引用：内部的 `'` 写成 `'\''`（关闭引号、转义引号、重新打开），其余字符
/// （包括 `$`、反引号与换行）在单引号内都是字面量。本文件拼接的 POSIX 脚本与路径都经它包裹
/// （固定的 `POSIX_PROBE` 字面量除外）。
pub(super) fn quote_posix(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// PowerShell 单引号引用：内部的 `'` 写成 `''`。PowerShell 的单引号字符串不做变量展开，
/// 因此路径里的 `$` 不会被解释。
pub(super) fn quote_powershell(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}
