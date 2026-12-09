// ---------------------------------------------------------------------------
// 流式 UTF-8 解码（`new TextDecoder()`）
// ---------------------------------------------------------------------------

/// `TextDecoder` 的流式形态：跨 chunk 拆分的多字节序列要保留到下一个 chunk。
///
/// `new TextDecoder()` 的默认参数是 `{ fatal: false, ignoreBOM: false }`：非法字节替换为
/// U+FFFD，**流首**的 U+FEFF 被当作 BOM 丢掉。
///
/// 这里复刻的是 Node 的实际实现（`internal/encoding` 的 UTF-8 fast path +
/// `encoding_binding::DecodeUTF8`），不是"教科书式"的增量解码，因为两者在 BOM 上不同：
/// Node 在**每个已产出输出的 decode 调用之后**就置 `bomSeen`（`if (stream) this[kBOMSeen] = true`），
/// 而 `DecodeUTF8` 只在**它自己收到的字节**以 BOM 开头时才剥。于是有一个可观测的差异：
/// 当一个未完成的多字节序列在 chunk 边界处补齐、同一 chunk 的后续字节恰好以 BOM 开头时，
/// Node 把这个 BOM **丢掉**（`[[0xC3], [0xA9, BOM]]` → `"é"`），而"只在流首剥一个 BOM"的
/// 朴素实现会留下它（→ `"é\u{feff}"`）。BOM 会进入解析器的 `buffered`，因此会改变
/// `Buffer.byteLength(buffered) > maxEventBytes` 的判定，必须在字节数上完全一致。
///
/// 复刻的结构与 Node 一一对应：
/// - `pending` 字段 ↔ `kChunk`（上一调用留下的未完成字节）；
/// - [`Self::bom_seen`] ↔ `kBOMSeen`（流首已过）；`ignoreBOM` 恒为 `false`（默认参数）；
/// - 每次 `decode` 先用 [`merge_prefix_utf8`] 把 `chunk` 与本次输入的前几个字节拼成一个
///   完整前缀单独解码，再解码剩下的部分（第二部分总按 `ignoreBom = bom_seen || false` 解码。
///   **注意** Node 源码写的是 `decodeUTF8(u, ignoreBom || prefix, …)`，而 binding 用
///   `args[1]->IsTrue()` 取值——`prefix` 是 `Uint8Array`，`IsTrue()` 为 `false`，因此
///   BOM 处理只由 `ignoreBom` 决定；用 `--expose-internals` 直接调 binding 已核实）。
/// - `decode()`（EOF、无 `stream`）会先清 `bom_seen`，然后只解码残留字节。
///
/// 随机对拍（`tests/fixtures/utf8_vectors.json` 之外，另用 8,000 组随机 chunk 拆分 +
/// 全部 BOM/多字节组合在 node 26 上与 `new TextDecoder()` 逐字符比对）已通过。
pub(super) struct Utf8Decoder {
    /// 上一 chunk 末尾未完成的多字节序列（Node 的 `kChunk`）。
    pending: Vec<u8>,
    /// 流首是否已经过去（Node 的 `kBOMSeen`）：一旦为真，后续 BOM 一律保留。
    bom_seen: bool,
}

impl Utf8Decoder {
    pub(super) fn new() -> Self {
        Utf8Decoder {
            pending: Vec::new(),
            bom_seen: false,
        }
    }

    /// `decoder.decode(chunk, { stream: true })`。
    pub(super) fn decode(&mut self, chunk: &[u8]) -> String {
        self.decode_impl(chunk, true)
    }

    /// `decoder.decode()`（EOF）。
    #[cfg(test)]
    pub(super) fn finish(&mut self) -> String {
        self.decode_impl(&[], false)
    }

    /// Node `TextDecoder#decode` 的 UTF-8 fast path，逐行对应（`kIgnoreBOM` 恒为 `false`）。
    fn decode_impl(&mut self, input: &[u8], stream: bool) -> String {
        // `const ignoreBom = this[kIgnoreBOM] || this[kBOMSeen];` —— 在重置**之前**取值。
        let ignore_bom = self.bom_seen;
        if !stream {
            // `this[kBOMSeen] = false; if (!chunk) return decodeUTF8(input, ignoreBom, …)`
            self.bom_seen = false;
            if self.pending.is_empty() {
                return maybe_strip_bom(utf8_lossy(input), ignore_bom);
            }
        }
        let mut u = input.to_vec();
        if u.is_empty() && stream {
            // `if (u.length === 0 && stream) return ''; // no state change`
            return String::new();
        }
        let mut prefix: Option<Vec<u8>> = None;
        if !self.pending.is_empty() {
            let merged = merge_prefix_utf8(&u, &self.pending);
            if u.len() < 3 {
                // `u = merged; // Might be unfinished, but fully consumed old u`
                u = merged;
            } else {
                let add = merged.len() - self.pending.len();
                prefix = Some(merged);
                if add > 0 {
                    u.drain(..add);
                }
            }
            self.pending.clear();
        }
        if stream {
            let trail = unfinished_bytes_utf8(&u);
            if trail > 0 {
                self.pending = u[u.len() - trail..].to_vec();
                if prefix.is_none() && trail == u.len() {
                    // `if (!prefix && trail === u.length) return ''; // No further state change`
                    return String::new();
                }
                u.truncate(u.len() - trail);
            }
        }
        let mut out = String::new();
        if let Some(prefix) = &prefix {
            out.push_str(&maybe_strip_bom(utf8_lossy(prefix), ignore_bom));
        }
        out.push_str(&maybe_strip_bom(utf8_lossy(&u), ignore_bom));
        if stream {
            self.bom_seen = true;
        }
        out
    }
}

/// `StringBytes::Encode(…, UTF8)`：非法序列按 WHATWG 的 replacement 规则替换。
///
/// 直接用 `String::from_utf8_lossy`——两者对非法序列的替换个数一致（每个"最大非法子部分"
/// 一个 U+FFFD；`[0xF0,0x80,0x80]` → 三个 U+FFFD，`[0xE0,0x80]` → 两个）。
fn utf8_lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// `encoding_binding::DecodeUTF8(bytes, ignore_bom, fatal)` 的 BOM 部分。
fn maybe_strip_bom(text: String, ignore_bom: bool) -> String {
    if ignore_bom {
        return text;
    }
    match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    }
}

/// `internal/encoding/util` 的 `unfinishedBytesUtf8(data, len)`：末尾有几个字节可能是
/// 一个未完成的多字节序列（0–3）。
///
/// 逐字移植（`@exodus/bytes`）：先回退最多 2 个续字节找前导字节，再按前导字节的合法
/// 续字节区间判断。注意 `0xC0`/`0xC1`/`0xF5..=0xFF` 都被判为 0（不是前导字节）。
fn unfinished_bytes_utf8(data: &[u8]) -> usize {
    let len = data.len();
    let mut pos = 0usize;
    while pos < 2 && pos < len && (data[len - pos - 1] & 0xc0) == 0x80 {
        pos += 1;
    }
    if pos == len {
        return 0;
    }
    let lead = data[len - pos - 1];
    if !(0xc2..=0xf4).contains(&lead) {
        return 0;
    }
    if pos == 0 {
        return 1;
    }
    if lead < 0xe0 || (lead < 0xf0 && pos >= 2) {
        return 0;
    }
    let lower = match lead {
        0xf0 => 0x90,
        0xe0 => 0xa0,
        _ => 0x80,
    };
    let upper = match lead {
        0xf4 => 0x8f,
        0xed => 0x9f,
        _ => 0xbf,
    };
    let next = data[len - pos];
    usize::from(next >= lower && next <= upper) * (pos + 1)
}

/// `internal/encoding/util` 的 `mergePrefixUtf8(data, chunk)`。
///
/// 调用时 `data` 是本次输入、`chunk` 是上一 chunk 留下的未完成字节。`data` 不足 3 字节时
/// 直接返回 `chunk + data`；否则返回 `chunk` 加上 `data` 里**使合并序列可判定（落在码点
/// 边界）的最短前缀**。`data` 的剩余部分整体留给第二次解码，它不一定是"未完成序列"——可能是
/// 完整文本甚至一个完整 BOM；这些字节在第二次解码里的流首位置决定 BOM 是否被剥掉（见
/// `Utf8Decoder` 的文档）。
///
/// 循环变量 `i` 是试探加入的 `data` 字节数，`unfinished` 是拼出的前缀末尾仍未完成的字节数，
/// 返回长度是 `chunk.len() + (i - unfinished)`。`data.len() >= 3` 时 `i` 至多 3：UTF-8
/// 序列最长 4 字节，而 `chunk` 非空时至少已有 1 字节。
fn merge_prefix_utf8(data: &[u8], chunk: &[u8]) -> Vec<u8> {
    if data.is_empty() {
        return chunk.to_vec();
    }
    if data.len() < 3 {
        let mut merged = Vec::with_capacity(data.len() + chunk.len());
        merged.extend_from_slice(chunk);
        merged.extend_from_slice(data);
        return merged;
    }
    let mut temp = Vec::with_capacity(chunk.len() + 3);
    temp.extend_from_slice(chunk);
    temp.extend_from_slice(&data[..3]);
    for i in 1..=3usize {
        let unfinished = unfinished_bytes_utf8(&temp[..chunk.len() + i]);
        if unfinished <= i {
            let add = i - unfinished;
            return if add > 0 {
                temp[..chunk.len() + add].to_vec()
            } else {
                chunk.to_vec()
            };
        }
    }
    // 与 Node 一样不可达（i = 3 时 unfinished 至多 3）。
    temp
}
