//! 锁定当前线协议、执行语义和随 crate 保留的发布文档。
//! 有意更新文档时同步字节数、FNV-1a 64 指纹和行数。

/// 路径、内容、字节数、FNV-1a 64 指纹、行数。
const FILES: [(&str, &str, usize, u64, usize); 4] = [
    (
        "docs/wiki/reference/kiana-env/protocol.md",
        include_str!("../../../docs/wiki/reference/kiana-env/protocol.md"),
        17_702,
        0x4430403f10134ce5,
        228,
    ),
    (
        "docs/wiki/reference/kiana-env/semantics.md",
        include_str!("../../../docs/wiki/reference/kiana-env/semantics.md"),
        6_250,
        0x3487f874c2700508,
        78,
    ),
    (
        "README.md",
        include_str!("../../../docs/wiki/reference/kiana-env/README.md"),
        2_426,
        0x0486f2e866936ee1,
        26,
    ),
    (
        "CHANGELOG.md",
        include_str!("../../../docs/wiki/reference/kiana-env/CHANGELOG.md"),
        2_464,
        0x4dc2090f93630ea1,
        30,
    ),
];

/// FNV-1a, 64 bit: the same fingerprint the codemode prelude test uses.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[test]
fn keeps_the_reviewed_document_snapshots() {
    for (name, text, length, hash, _) in FILES {
        assert_eq!(text.len(), length, "{name} changed length");
        assert_eq!(fnv1a(text.as_bytes()), hash, "{name} changed contents");
        assert!(text.ends_with('\n'), "{name} lost its final newline");
    }
}

#[test]
fn keeps_the_documented_line_counts() {
    for (name, text, _, _, lines) in FILES {
        assert_eq!(text.lines().count(), lines, "{name} line count");
    }
    assert_eq!(
        FILES[0].1.lines().next(),
        Some("# kiana-env wire protocol"),
        "protocol.md heading"
    );
    assert_eq!(
        FILES[1].1.lines().next(),
        Some("# Semantics"),
        "semantics.md heading"
    );
    assert_eq!(
        FILES[3].1.lines().next(),
        Some("# Changelog"),
        "CHANGELOG.md heading"
    );
}

#[test]
fn documents_every_operation_the_daemon_dispatches() {
    // The op table in docs/wiki/reference/control-protocol-v3.md is the contract kiana-tools::remote reads; every op it names must appear.
    let protocol = FILES[0].1;
    for op in [
        "hello",
        "lstat",
        "realpath",
        "write",
        "writeChunk",
        "truncate",
        "fsync",
        "rename",
        "mkdir",
        "rm",
        "mkdtemp",
        "open",
        "pread",
        "fstat",
        "scanLines",
        "opendir",
        "readdir",
        "listFiles",
        "close",
        "exec",
        "watch",
        "pty",
        "ptyWrite",
        "ptyResize",
        "ptyForeground",
        "status",
        "resume",
        "signal",
        "execWrite",
        "lstatBatch",
        "copy",
        "ptyReplay",
        "sessionOpen",
        "sessionExec",
        "sessionWrite",
        "sessionInterrupt",
        "sessionClose",
    ] {
        assert!(
            protocol.contains(op),
            "docs/wiki/reference/control-protocol-v3.md does not mention {op}"
        );
    }
}
