use super::*;
use kiana_core::atomic_file::{AtomicWriteMode, write_atomic};

const PNG_1X1: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4, 0,
    0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15, 0, 1, 5, 1, 1,
    39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    write_atomic(&path, bytes, AtomicWriteMode::ProjectShared).unwrap();
    path
}

#[test]
fn mentions_need_a_word_boundary_and_keep_extensionless_paths() {
    assert_eq!(mentions("看看 @src/main.rs 吧"), vec!["src/main.rs"]);
    assert_eq!(mentions("dev@me"), Vec::<String>::new());
    assert_eq!(mentions("请读 @\"my file.txt\" 吧"), vec!["my file.txt"]);
    assert_eq!(mentions("@types/node 是谁"), vec!["types/node"]);
    assert_eq!(mentions("@nobody"), vec!["nobody"]);
    assert_eq!(mentions("@a.rs。"), vec!["a.rs"]);
    assert_eq!(mentions("@Makefile 看一下"), vec!["Makefile"]);
    assert_eq!(mentions("@\"Makefile\" 看一下"), vec!["Makefile"]);
}

#[test]
fn a_quoted_mention_does_not_rescan_its_span() {
    assert_eq!(mentions("@\"a@b\" @c"), vec!["a@b", "c"]);
}

#[test]
fn small_text_is_attached_with_content_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let small = write_file(dir.path(), "small.txt", b"hello\nworld\n");
    let mut result = InlineReferences::default();
    assert!(attach(&small, &mut result).is_ok());
    assert!(result.text.contains("content-bytes=\"12\""));
    assert!(result.text.contains("hello\nworld\n"));
    assert!(result.text.ends_with("</file>\n"));
}

#[test]
fn large_text_shows_total_lines_and_a_read_hint() {
    let dir = tempfile::tempdir().unwrap();
    let mut body = String::new();
    for i in 0..2500 {
        body.push_str(&format!("line {i}\n"));
    }
    let large = write_file(dir.path(), "large.txt", body.as_bytes());
    let mut result = InlineReferences::default();
    assert!(attach(&large, &mut result).is_ok());
    assert!(result.text.contains("total-lines=\"2501\""));
    assert!(result.text.contains("total-bytes=\""));
    assert!(
        result
            .text
            .contains("文件共 2501 行，这里只附前 2000 行，用 read 工具按行继续读。")
    );
    assert!(result.text.contains("line 1999"));
    assert!(!result.text.contains("line 2000"));
}

#[test]
fn extensionless_files_are_attached() {
    let dir = tempfile::tempdir().unwrap();
    let makefile = write_file(dir.path(), "Makefile", b"all:\n\techo hi\n");
    let mut result = InlineReferences::default();
    assert!(attach(&makefile, &mut result).is_ok());
    assert!(result.text.contains("Makefile"));
}

#[test]
fn a_single_long_line_is_truncated_instead_of_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let long = write_file(dir.path(), "long.txt", &vec![b'x'; 300_000]);
    let mut result = InlineReferences::default();
    assert!(attach(&long, &mut result).is_ok());
    assert!(result.text.contains("content-bytes=\"262144\""));
    assert!(result.text.contains("文件共 1 行"));
    assert!(result.text.contains("这里只附了第 1 行的前 262144 字节"));
    assert!(!result.text.contains("这里只附前 1 行"));
}

#[test]
fn a_large_file_with_bom_strips_it_before_counting() {
    let dir = tempfile::tempdir().unwrap();
    let plain: String = (0..2500).map(|i| format!("line {i}\n")).collect();
    let content = format!("\u{feff}{plain}");
    let large = write_file(dir.path(), "bom_big.txt", content.as_bytes());
    let mut result = InlineReferences::default();
    assert!(attach(&large, &mut result).is_ok());
    assert!(!result.text.contains('\u{feff}'));
    let body = plain.lines().take(2000).collect::<Vec<_>>().join("\n");
    assert!(
        result
            .text
            .contains(&format!("content-bytes=\"{}\"", body.len()))
    );
}

#[test]
fn a_nul_after_the_truncation_point_is_still_reported_as_not_text() {
    let dir = tempfile::tempdir().unwrap();
    let mut bytes = vec![b'a'; 300_000];
    bytes[MAX_BYTES as usize] = 0;
    let binary = write_file(dir.path(), "late_nul.bin", &bytes);
    let mut result = InlineReferences::default();
    assert!(matches!(
        attach(&binary, &mut result),
        Err(AttachError::Skipped("不是文本文件"))
    ));
    assert!(result.text.is_empty());
}

#[test]
fn binary_content_is_reported_as_not_text() {
    let dir = tempfile::tempdir().unwrap();
    let binary = write_file(dir.path(), "bin.dat", b"a\0b");
    let mut result = InlineReferences::default();
    assert!(matches!(
        attach(&binary, &mut result),
        Err(AttachError::Skipped("不是文本文件"))
    ));
    assert!(result.text.is_empty());
}

#[test]
fn a_leading_bom_is_stripped_and_not_counted() {
    let dir = tempfile::tempdir().unwrap();
    let bom = write_file(dir.path(), "bom.txt", "\u{feff}hello".as_bytes());
    let mut result = InlineReferences::default();
    assert!(attach(&bom, &mut result).is_ok());
    assert!(result.text.contains("content-bytes=\"5\""));
    assert!(result.text.contains("\nhello\n</file>"));
}

#[test]
fn image_goes_to_images_with_an_empty_file_tag() {
    let dir = tempfile::tempdir().unwrap();
    let png = write_file(dir.path(), "pic.png", PNG_1X1);
    let mut result = InlineReferences::default();
    assert!(attach(&png, &mut result).is_ok());
    assert_eq!(result.images.len(), 1);
    assert_eq!(result.images[0].mime_type, "image/png");
    assert_eq!(
        result.text,
        format!("<file name=\"{}\"></file>\n", png.display())
    );
}

#[test]
fn an_image_that_cannot_be_processed_keeps_the_message_in_the_text() {
    let dir = tempfile::tempdir().unwrap();
    let bogus = write_file(dir.path(), "bogus.bmp", b"not an image");
    let bytes = std::fs::read(&bogus).unwrap();
    let total = bytes.len() as u64;
    let file = std::fs::File::open(&bogus).unwrap();
    let mut result = InlineReferences::default();
    assert!(attach_image(file, bytes, total, "image/bmp", &bogus, &mut result).is_ok());
    assert!(result.images.is_empty());
    assert_eq!(
        result.text,
        format!(
            "<file name=\"{}\">[Image omitted: could not be converted to a supported inline image format.]</file>\n",
            bogus.display()
        )
    );
}

#[test]
fn an_empty_file_is_skipped_silently() {
    let dir = tempfile::tempdir().unwrap();
    let empty = write_file(dir.path(), "empty.txt", b"");
    let mut result = InlineReferences::default();
    assert!(attach(&empty, &mut result).is_ok());
    assert!(result.text.is_empty());
    assert!(result.images.is_empty());
}

#[test]
fn a_path_with_a_quote_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let quoted = write_file(dir.path(), "a\"b.txt", b"hi\n");
    let mut result = InlineReferences::default();
    assert!(matches!(
        attach(&quoted, &mut result),
        Err(AttachError::Skipped("路径含引号"))
    ));
}

#[test]
fn a_missing_path_is_missing_and_a_directory_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let mut result = InlineReferences::default();
    assert!(matches!(
        attach(&dir.path().join("nope.txt"), &mut result),
        Err(AttachError::Missing)
    ));
    assert!(matches!(
        attach(dir.path(), &mut result),
        Err(AttachError::Skipped("不是普通文件"))
    ));
}

#[test]
fn expand_in_reports_missing_mentions_and_keeps_the_message_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let messages = vec!["看 @types/node 和 @missing.txt".to_string()];
    let result = expand_in(&messages, dir.path());
    assert_eq!(result.missing, vec!["@types/node", "@missing.txt"]);
    assert!(result.skipped.is_empty());
    assert!(result.text.is_empty());
    assert!(result.images.is_empty());
    assert_eq!(messages, vec!["看 @types/node 和 @missing.txt".to_string()]);
}

#[test]
fn expand_in_attaches_small_and_large_text_and_images() {
    let dir = tempfile::tempdir().unwrap();
    let small = write_file(dir.path(), "small.txt", b"hello\nworld\n");
    let mut body = String::new();
    for i in 0..2500 {
        body.push_str(&format!("line {i}\n"));
    }
    write_file(dir.path(), "big.txt", body.as_bytes());
    write_file(dir.path(), "pic.png", PNG_1X1);

    let messages = vec!["看 @small.txt @big.txt @pic.png".to_string()];
    let result = expand_in(&messages, dir.path());

    assert!(result.text.contains(&format!(
        "<file name=\"{}\" content-bytes=\"12\">\nhello\nworld\n\n</file>",
        small.display()
    )));
    assert!(
        result
            .text
            .contains("文件共 2501 行，这里只附前 2000 行，用 read 工具按行继续读。")
    );
    assert!(result.text.contains("line 1999"));
    assert!(!result.text.contains("line 2000"));
    assert_eq!(result.images.len(), 1);
    assert_eq!(result.images[0].mime_type, "image/png");
    assert!(!result.text.contains("iVBOR"));
    assert!(messages[0].contains("@pic.png"));
    assert!(result.missing.is_empty());
    assert!(result.skipped.is_empty());
}

#[test]
fn expand_in_reports_skipped_mentions_with_reasons_and_skips_empty_files() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("dir")).unwrap();
    write_file(dir.path(), "a\"b.txt", b"hi\n");
    let big = write_file(dir.path(), "big32m.png", PNG_1X1);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&big)
        .unwrap()
        .set_len(MAX_IMAGE_BYTES + 1)
        .unwrap();
    write_file(dir.path(), "empty.txt", b"");

    let messages = vec!["看 @dir @big32m.png @a\"b.txt @empty.txt".to_string()];
    let result = expand_in(&messages, dir.path());
    assert!(result.text.is_empty());
    assert!(result.images.is_empty());
    assert!(result.missing.is_empty());
    assert_eq!(
        result.skipped,
        vec![
            "@dir（不是普通文件）".to_string(),
            "@big32m.png（图片超过 32 MiB）".to_string(),
            "@a\"b.txt（路径含引号）".to_string(),
        ]
    );
}

#[test]
fn a_dot_dot_path_is_resolved_before_attaching() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("dir")).unwrap();
    write_file(dir.path(), "file.txt", b"from file\n");
    let messages = vec!["看 @dir/../file.txt".to_string()];
    let result = expand_in(&messages, dir.path());
    assert!(result.missing.is_empty());
    assert!(result.skipped.is_empty());
    assert!(result.text.contains("from file"));
}

#[test]
fn the_interrupted_continuation_prompts_have_nothing_to_expand() {
    for prompt in [
        "继续回答上一条中断的用户请求，请先核对当前进度。",
        "继续之前中断的任务。先用只读方式核对已有结果。已完成或结果未知的写入和命令不要重做，无法确认时先向我说明。",
    ] {
        let result = expand_in(&[prompt.to_string()], Path::new("."));
        assert!(result.text.is_empty());
        assert!(result.missing.is_empty());
        assert!(result.skipped.is_empty());
        assert!(result.images.is_empty());
    }
}
