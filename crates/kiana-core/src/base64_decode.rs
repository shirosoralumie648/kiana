//! Permissive base64 decoding compatible with Node Buffer.

/// `Buffer.from(base64Data, "base64")`：Node 的宽松解码。
///
/// 规则（实测 Node 26）：把字符串按 **UTF-16 code unit** 逐个取**低 8 位**
/// （V8 的 base64 解码器吃的是 `charCodeAt(i)`，非 ASCII 字符按 `& 0xff` 掩码后参与判定，
/// 例如 `"AAéA"` 与 `"AA*A"` 同解；已对 U+0000..U+2FFF 全量对拍 Node 验证）；
/// 跳过非法字符；`-`/`_` 视作 `+`/`/`；遇到掩码后的 `=` **停止**；
/// 剩余不足 4 个字符的尾组里，2/3 个字符各解出 1/2 字节，1 个字符丢弃。
pub fn base64_decode(data: &str) -> Vec<u8> {
    let mut cleaned = String::with_capacity(data.len());
    for unit in data.encode_utf16() {
        let byte = (unit & 0xff) as u8;
        if byte == b'=' {
            break;
        }
        match byte {
            b'-' => cleaned.push('+'),
            b'_' => cleaned.push('/'),
            b if b.is_ascii_alphanumeric() || b == b'+' || b == b'/' => cleaned.push(b as char),
            _ => {}
        }
    }

    // V8 的解码器**不校验**尾组里多余的低位（`QUJ` → `41 42`、`QUJDAB` → `41 42 43 00`），
    // 因此这里手写解码，不能用 `base64` crate 的严格引擎（它会以 `InvalidLastSymbol` 拒绝）。
    let bytes = cleaned.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    let (chunks, remainder) = bytes.as_chunks::<4>();
    for chunk in chunks {
        let (a, b, c, d) = (
            base64_value(chunk[0]),
            base64_value(chunk[1]),
            base64_value(chunk[2]),
            base64_value(chunk[3]),
        );
        out.push((a << 2) | (b >> 4));
        out.push((b << 4) | (c >> 2));
        out.push((c << 6) | d);
    }
    match remainder {
        [a, b] => out.push((base64_value(*a) << 2) | (base64_value(*b) >> 4)),
        [a, b, c] => {
            out.push((base64_value(*a) << 2) | (base64_value(*b) >> 4));
            out.push((base64_value(*b) << 4) | (base64_value(*c) >> 2));
        }
        // 单个残余字符不足一个字节，丢弃（与 Node 一致）。
        _ => {}
    }
    out
}

/// base64 字符 → 6 位值（输入已过滤，只会是字母表内的 ASCII 字符）。
const fn base64_value(byte: u8) -> u8 {
    match byte {
        b'A'..=b'Z' => byte - b'A',
        b'a'..=b'z' => byte - b'a' + 26,
        b'0'..=b'9' => byte - b'0' + 52,
        b'+' => 62,
        _ => 63, // b'/'
    }
}
