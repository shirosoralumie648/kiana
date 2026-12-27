use super::*;
use kiana_ai::providers::faux::faux_provider;
use kiana_ai::types::ModelInputModality;
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_config::settings::SettingsManager;
use kiana_core::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use tokio::task::LocalSet;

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

fn attached() -> Attached {
    Attached::text_only(String::new())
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
fn line_reference_tokens_are_not_scanned_as_file_mentions() {
    let reference = Reference::new("src/main.rs", 9, 19, "x");
    assert_eq!(
        mention_paths("看 @src/main.rs:10-20 和 @src/lib.rs", &[reference]),
        vec!["src/lib.rs"]
    );
}

#[test]
fn small_text_is_attached_with_content_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let full = write_file(&root, "note.txt", b"hello\nworld\n");
    let mut attached = attached();
    assert_eq!(attach_file(&root, "note.txt", &full, &mut attached), Ok(()));
    assert!(attached.text.contains("content-bytes=\"12\""));
    assert!(attached.text.ends_with("\n</file>"));
    assert!(attached.images.is_empty());
}

#[test]
fn an_empty_file_is_skipped_silently() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let full = write_file(&root, "empty.txt", b"");
    let mut attached = attached();
    assert_eq!(
        attach_file(&root, "empty.txt", &full, &mut attached),
        Ok(())
    );
    assert!(attached.text.is_empty());
    assert!(attached.images.is_empty());
}

#[test]
fn large_text_shows_total_lines_and_a_read_hint() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut body = String::new();
    for i in 0..2500 {
        body.push_str(&format!("line {i}\n"));
    }
    let full = write_file(&root, "big.txt", body.as_bytes());
    let mut attached = attached();
    assert_eq!(attach_file(&root, "big.txt", &full, &mut attached), Ok(()));
    assert!(attached.text.contains("total-lines=\"2501\""));
    assert!(attached.text.contains("total-bytes=\""));
    assert!(
        attached
            .text
            .contains("文件共 2501 行，这里只附前 2000 行，用 read 工具按行继续读。")
    );
    assert!(attached.text.contains("line 1999"));
    assert!(!attached.text.contains("line 2000"));
    assert!(!attached.text.contains("line 2499"));
}

#[test]
fn extensionless_files_are_attached() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let full = write_file(&root, "Makefile", b"all:\n\techo hi\n");
    let mut attached = attached();
    assert_eq!(attach_file(&root, "Makefile", &full, &mut attached), Ok(()));
    assert!(attached.text.contains("Makefile"));
}

#[test]
fn a_single_long_line_is_truncated_instead_of_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let full = write_file(&root, "long.txt", &vec![b'x'; 300_000]);
    let mut attached = attached();
    assert_eq!(attach_file(&root, "long.txt", &full, &mut attached), Ok(()));
    assert!(attached.text.contains("content-bytes=\"262144\""));
    assert!(attached.text.contains("文件共 1 行"));
    assert!(attached.text.contains("这里只附了第 1 行的前 262144 字节"));
    assert!(!attached.text.contains("这里只附前 1 行"));
}

#[test]
fn a_large_file_with_bom_strips_it_before_counting() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let plain: String = (0..2500).map(|i| format!("line {i}\n")).collect();
    let content = format!("\u{feff}{plain}");
    let full = write_file(&root, "bom_big.txt", content.as_bytes());
    let mut attached = attached();
    assert_eq!(
        attach_file(&root, "bom_big.txt", &full, &mut attached),
        Ok(())
    );
    assert!(!attached.text.contains('\u{feff}'));
    let body = plain.lines().take(2000).collect::<Vec<_>>().join("\n");
    assert!(
        attached
            .text
            .contains(&format!("content-bytes=\"{}\"", body.len()))
    );
}

#[test]
fn a_nul_after_the_truncation_point_is_still_reported_as_not_text() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut bytes = vec![b'a'; 300_000];
    bytes[source::BYTES as usize] = 0;
    let full = write_file(&root, "late_nul.bin", &bytes);
    let mut attached = attached();
    assert_eq!(
        attach_file(&root, "late_nul.bin", &full, &mut attached),
        Err("不是文本文件")
    );
    assert!(attached.text.is_empty());
}

#[test]
fn a_path_with_a_quote_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let full = write_file(&root, "a\"b.txt", b"hi\n");
    let mut attached = attached();
    assert_eq!(
        attach_file(&root, "a\"b.txt", &full, &mut attached),
        Err("路径含引号")
    );
    assert!(attached.text.is_empty());
}

#[test]
fn binary_content_is_reported_as_not_text() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let full = write_file(&root, "bin.dat", b"a\0b");
    let mut attached = attached();
    assert_eq!(
        attach_file(&root, "bin.dat", &full, &mut attached),
        Err("不是文本文件")
    );
    assert!(attached.text.is_empty());
}

#[test]
fn a_leading_bom_is_stripped_and_not_counted() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let full = write_file(&root, "bom.txt", "\u{feff}hello".as_bytes());
    let mut attached = attached();
    assert_eq!(attach_file(&root, "bom.txt", &full, &mut attached), Ok(()));
    assert!(attached.text.contains("content-bytes=\"5\""));
    assert!(attached.text.contains("\nhello\n</file>"));
}

#[test]
fn image_goes_to_images_without_text_base64() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let full = write_file(&root, "pic.png", PNG_1X1);
    let mut attached = attached();
    assert_eq!(attach_file(&root, "pic.png", &full, &mut attached), Ok(()));
    assert_eq!(attached.images.len(), 1);
    assert_eq!(attached.images[0]["type"], "image");
    assert!(attached.text.is_empty());
    assert!(!attached.text.contains("iVBOR"));
}

#[test]
fn check_images_combines_existing_and_expanded_images() {
    assert!(check_images(false, 1, 0, false).is_err());
    assert!(check_images(false, 0, 1, false).is_err());
    assert!(check_images(false, 0, 0, false).is_ok());
    assert!(check_images(false, 1, 0, true).is_ok());
    assert!(check_images(true, 1, 0, false).is_ok());
}

async fn expand_session(
    root: &std::path::Path,
    input: Option<Vec<ModelInputModality>>,
) -> AgentSession {
    std::fs::create_dir_all(root).unwrap();
    let agent_dir = root.join("agent");
    std::fs::create_dir_all(&agent_dir).unwrap();
    let cwd = root.to_string_lossy().into_owned();
    let settings = SettingsManager::in_memory(Default::default());
    settings.set_project_trusted(true);
    let faux = faux_provider();
    let mut runtime_options = CreateModelRuntimeOptions::with_credentials(std::sync::Arc::new(
        AuthStorage::in_memory(Default::default()),
    ));
    runtime_options.refresh_on_create = Some(false);
    let model_runtime = ModelRuntime::create(runtime_options).await.unwrap();
    model_runtime
        .register_native_provider(faux.provider.clone())
        .unwrap();
    let skip = input.is_none();
    let model = input.map(|input| {
        let mut model = faux.get_model(None).unwrap().clone();
        model.input = input;
        model
    });
    create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.clone()),
        agent_dir: Some(agent_dir.to_string_lossy().into_owned()),
        model,
        model_runtime: Some(model_runtime),
        session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
        settings_manager: Some(settings),
        no_tools: Some(NoTools::All),
        memory_enabled_override: Some(false),
        skip_default_model_discovery: skip,
        ..Default::default()
    })
    .await
    .unwrap()
    .session
}

#[tokio::test(flavor = "current_thread")]
async fn accepts_images_checks_the_selected_model_input() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let text = expand_session(
                &dir.path().join("text"),
                Some(vec![ModelInputModality::Text]),
            )
            .await;
            assert!(!accepts_images(&text));
            let image = expand_session(
                &dir.path().join("image"),
                Some(vec![ModelInputModality::Text, ModelInputModality::Image]),
            )
            .await;
            assert!(accepts_images(&image));
            let none = expand_session(&dir.path().join("none"), None).await;
            assert!(!accepts_images(&none));
            text.dispose();
            image.dispose();
            none.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn expand_keeps_the_prompt_and_missing_and_skipped_mentions_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(outside.path().join("out.txt"), "outside\n").unwrap();
    std::fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
    std::fs::write(root.join("ignored.txt"), "ignored\n").unwrap();
    std::fs::write(root.join("a.txt"), "alpha\nbeta\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path().join("out.txt"), root.join("link")).unwrap();
    LocalSet::new()
        .run_until(async {
            let session = expand_session(&root, None).await;
            let cwd = root.to_string_lossy().into_owned();
            let text = if cfg!(unix) {
                "看 @ignored.txt @../out.txt @link @a.txt".to_owned()
            } else {
                "看 @ignored.txt @../out.txt @a.txt".to_owned()
            };
            let attached = expand(&session, &cwd, Vec::new(), text.clone()).unwrap();
            assert!(attached.text.starts_with(&text));
            assert!(attached.text.contains("content-bytes=\"11\""));
            assert!(attached.text.contains("alpha\nbeta\n"));
            assert_eq!(attached.missing, vec!["@../out.txt".to_owned()]);
            let mut skipped = vec!["@ignored.txt（文件已被忽略、位于项目外或不可用）".to_owned()];
            if cfg!(unix) {
                skipped.push("@link（文件已被忽略、位于项目外或不可用）".to_owned());
            }
            assert_eq!(attached.skipped, skipped);
            assert!(attached.images.is_empty());
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_line_reference_attaches_only_the_selected_lines() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("a.txt"), "标题\n第1行\n第2行\n").unwrap();
    LocalSet::new()
        .run_until(async {
            let session = expand_session(&root, None).await;
            let cwd = root.to_string_lossy().into_owned();
            let reference = Reference::new("a.txt", 1, 2, "第1行\n第2行");
            let text = "看 @a.txt:2-3".to_owned();
            let attached = expand(&session, &cwd, vec![reference], text.clone()).unwrap();
            assert!(attached.text.starts_with(&text));
            assert!(
                attached
                    .text
                    .contains("\n\n--- @a.txt:2-3 ---\n第1行\n第2行\n--- 引用结束 ---")
            );
            assert!(!attached.text.contains("标题"));
            assert!(attached.missing.is_empty());
            assert!(attached.skipped.is_empty());
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn source_expand_rejects_a_changed_selection_and_an_oversized_total() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
    let first = "a".repeat(20_000);
    let second = "b".repeat(20_000);
    std::fs::write(root.join("wide.txt"), format!("{first}\n{second}\n")).unwrap();
    LocalSet::new()
        .run_until(async {
            let session = expand_session(&root, None).await;
            let cwd = root.to_string_lossy().into_owned();
            let changed = Reference::new("a.txt", 0, 0, "one");
            std::fs::write(root.join("a.txt"), "ONE\ntwo\n").unwrap();
            assert_eq!(
                source::expand(&session, &cwd, vec![changed], "看".into()).unwrap_err(),
                "a.txt 所选内容已变化，请重新核对后引用。"
            );
            let refs = vec![
                Reference::new("wide.txt", 0, 0, &first),
                Reference::new("wide.txt", 1, 1, &second),
            ];
            assert_eq!(
                source::expand(&session, &cwd, refs, "看".into()).unwrap_err(),
                "本条消息最多附带 32 KiB 代码。"
            );
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn expand_puts_images_into_images_and_skips_an_oversized_one() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("pic.png"), PNG_1X1).unwrap();
    let big = root.join("big.png");
    std::fs::write(&big, PNG_1X1).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&big)
        .unwrap()
        .set_len(32 * 1024 * 1024 + 1)
        .unwrap();
    LocalSet::new()
        .run_until(async {
            let session = expand_session(&root, None).await;
            let cwd = root.to_string_lossy().into_owned();
            let attached = expand(&session, &cwd, Vec::new(), "看 @pic.png".to_owned()).unwrap();
            assert_eq!(attached.images.len(), 1);
            assert_eq!(attached.images[0]["type"], "image");
            assert!(attached.text.contains("@pic.png"));
            assert!(!attached.text.contains("iVBOR"));
            let big_attached =
                expand(&session, &cwd, Vec::new(), "看 @big.png".to_owned()).unwrap();
            assert!(big_attached.images.is_empty());
            assert_eq!(
                big_attached.skipped,
                vec!["@big.png（图片超过 32 MiB）".to_owned()]
            );
            session.dispose();
        })
        .await;
}
