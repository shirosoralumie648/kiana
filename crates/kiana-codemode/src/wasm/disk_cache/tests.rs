use std::os::unix::fs::symlink;
use std::process::Command;
use std::sync::Mutex;
use std::time::Instant;

use super::*;
use crate::wasm::{
    CodemodeWasmLoadProgress, EMBEDDED_WASM_SHA256, QUICKJS_WASM_BYTES, inline_engine,
    shared_engine, warm_quickjs_wasm,
};

const TINY_WASM: &[u8] = b"\0asm\x01\0\0\0";

struct TempCache(PathBuf);

impl TempCache {
    fn new() -> Self {
        let suffix = hex(&random_bytes::<16>().unwrap());
        let path = std::env::temp_dir().join(format!("kiana-codemode-{suffix}"));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempCache {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn cache_fingerprint_covers_the_locked_cranelift_version() {
    let lock = include_str!("../../../../../Cargo.lock");
    assert!(lock.contains(&format!(
        "\nname = \"cranelift-codegen\"\nversion = \"{CRANELIFT_VERSION}\"\n"
    )));
}

#[test]
fn authenticates_the_entry_and_keys_both_profiles_and_source_bytes() {
    if sha256(&[TINY_WASM]).is_err() {
        return; // Kernels with AF_ALG disabled use the normal Cranelift fallback.
    }
    assert_eq!(
        hex(&sha256(&[QUICKJS_WASM_BYTES]).unwrap()),
        EMBEDDED_WASM_SHA256
    );
    let dir = TempCache::new();
    let root = dir.0.join("v1");
    let keys = dir.0.join("keys");
    let engine = shared_engine();
    let cache = DiskCache::at(root.clone(), keys.clone(), engine, "default", TINY_WASM).unwrap();
    let changed = DiskCache::at(root.clone(), keys.clone(), engine, "default", b"changed").unwrap();
    let inline = DiskCache::at(root, keys.clone(), inline_engine(), "inline", TINY_WASM).unwrap();
    assert_ne!(cache.key, changed.key);
    assert_ne!(cache.key, inline.key);

    let module = Module::from_binary(engine, TINY_WASM).unwrap();
    let fill = cache.lock().unwrap();
    cache.publish(&module).unwrap();
    assert!(!cache.path.join("key").exists());
    assert!(!cache.path.join(SECRET_FILE).exists());
    assert_eq!(fs::metadata(keys.join(SECRET_FILE)).unwrap().len(), 32);
    assert!(cache.load(engine).is_some());
    assert!(changed.load(engine).is_none());
    assert!(inline.load(inline_engine()).is_none());

    let file = cache.entry_path();
    let mut record = fs::read(&file).unwrap();
    let offset = record.len() - 33;
    record[offset] ^= 1;
    fs::write(&file, record).unwrap();
    assert!(cache.load(engine).is_none());
    cache.publish(&module).unwrap();
    assert!(cache.load(engine).is_some());

    fs::rename(&file, changed.entry_path()).unwrap();
    symlink(changed.entry_path(), &file).unwrap();
    assert!(cache.load(engine).is_none());
    assert!(changed.load(engine).is_none());
    drop(fill);
}

#[test]
fn unmapped_overflow_uid_is_not_a_trusted_owner() {
    assert!(!trusted_owner(65_534, 1000));
    assert!(trusted_owner(0, 1000));
    assert!(trusted_owner(1000, 1000));
}

#[test]
fn rejects_oversized_metadata_and_replaces_a_truncated_key() {
    if sha256(&[TINY_WASM]).is_err() {
        return;
    }
    let dir = TempCache::new();
    let path = dir.0.join("v1");
    let keys = dir.0.join("keys");
    let engine = shared_engine();
    let module = Module::from_binary(engine, TINY_WASM).unwrap();
    let oversized = DiskCache::at(
        path.clone(),
        keys.clone(),
        engine,
        &"x".repeat(MAX_METADATA),
        TINY_WASM,
    )
    .unwrap();
    let _fill = oversized.lock().unwrap();
    assert_eq!(
        oversized.publish(&module).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(!oversized.entry_path().exists());

    let cache = DiskCache::at(path, keys.clone(), engine, "default", TINY_WASM).unwrap();
    cache.publish(&module).unwrap();
    fs::write(keys.join(SECRET_FILE), b"short").unwrap();
    assert!(cache.load(engine).is_none());
    cache.publish(&module).unwrap();
    assert_eq!(cache.read_secret().unwrap().len(), 32);
    assert!(cache.load(engine).is_some());
}

#[test]
fn open_ignores_xdg_cache_home() {
    const PROBE: &str = "KIANA_TEST_CODEMODE_HOME_PROBE";
    if let Some(home) = std::env::var_os(PROBE) {
        if sha256(&[TINY_WASM]).is_err() {
            return;
        }
        let home = PathBuf::from(home);
        let cache = DiskCache::open(shared_engine(), "default", TINY_WASM).unwrap();
        assert_eq!(cache.path, home.join(".cache/kiana/codemode/v1"));
        assert_eq!(cache.key_dir, home.join(".kiana/keys"));
        assert!(!home.join("redirected").exists());
        return;
    }
    let dir = TempCache::new();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "wasm::disk_cache::tests::open_ignores_xdg_cache_home",
        ])
        .env("HOME", &dir.0)
        .env("XDG_CACHE_HOME", dir.0.join("redirected"))
        .env(PROBE, &dir.0)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn rejects_non_sticky_world_writable_parent_directory() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempCache::new();
    let unsafe_parent = dir.0.join("shared");
    fs::create_dir(&unsafe_parent).unwrap();
    fs::set_permissions(&unsafe_parent, fs::Permissions::from_mode(0o777)).unwrap();
    let root = unsafe_parent.join("v1");
    // SAFETY: geteuid has no pointer arguments or preconditions.
    let uid = unsafe { libc::geteuid() };
    assert_eq!(
        prepare_private_directory(&root, uid).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

/// Uses a private cache and a new process for every sample, so no in-memory module can be reused.
#[test]
#[ignore = "measures native disk-cache latency on the current host"]
fn measures_embedded_quickjs_disk_cache() {
    const PROBE: &str = "KIANA_CODEMODE_WARM_CACHE_PROBE";
    if let Some(mode) = std::env::var_os(PROBE) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let stages = Mutex::new(Vec::new());
        let start = Instant::now();
        runtime
            .block_on(warm_quickjs_wasm(
                None,
                Some(&|stage| stages.lock().unwrap().push(stage)),
            ))
            .unwrap();
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        let stages = stages.into_inner().unwrap();
        assert_eq!(
            stages.first(),
            Some(&CodemodeWasmLoadProgress::CheckingCache)
        );
        assert_eq!(stages.last(), Some(&CodemodeWasmLoadProgress::Ready));
        assert_eq!(
            stages.contains(&CodemodeWasmLoadProgress::Compiling),
            mode == "cold",
            "{stages:?}"
        );
        if mode == "warm" {
            assert!(elapsed_ms < 50.0, "warm cache took {elapsed_ms:.3} ms");
        }
        println!("{mode:?} QuickJS cache preparation took {elapsed_ms:.3} ms");
        return;
    }

    let dir = TempCache::new();
    let binary = std::env::current_exe().unwrap();
    for mode in ["cold", "warm", "warm", "warm", "warm", "warm"] {
        let output = Command::new(&binary)
            .args([
                "--ignored",
                "--exact",
                "wasm::disk_cache::tests::measures_embedded_quickjs_disk_cache",
                "--nocapture",
            ])
            .env("HOME", &dir.0)
            .env(PROBE, mode)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stdout}\n{stderr}");
        for line in stdout.lines().filter(|line| line.contains(" ms")) {
            println!("{line}");
        }
    }
}
