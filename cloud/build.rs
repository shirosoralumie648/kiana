//! Generate a fixed lookup table for the checked-in reference catalogs.
//! A request cannot name a file. Local credentials, custom model data
//! directories and the operator's inference configuration are never inputs.
use chrono::{DateTime, Utc};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::{env, fs, path::PathBuf};

fn sha256_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(out, "{byte:02x}").unwrap();
    }
    out
}

#[expect(
    clippy::disallowed_methods,
    reason = "构建脚本把生成的模型目录查表写进 cargo 的 OUT_DIR，不是用户数据"
)]
fn main() {
    let dir = PathBuf::from("../crates/kiana-ai/data");
    println!("cargo:rerun-if-changed={}", dir.display());
    let manifest: Value =
        serde_json::from_slice(&fs::read(dir.join(".manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["schemaVersion"], 6);
    let generated =
        DateTime::parse_from_rfc3339(manifest["generatedAt"].as_str().unwrap()).unwrap();
    println!(
        "cargo:rustc-env=REFERENCE_MS={}",
        generated.timestamp_millis()
    );
    let stamp = generated
        .with_timezone(&Utc)
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string();
    println!("cargo:rustc-env=REFERENCE_DATE={stamp}");

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut lookup = String::from("match provider {\n");
    for (file, hash) in manifest["files"].as_object().unwrap() {
        let name = file.strip_suffix(".json").unwrap();
        assert!(
            name.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        let data = fs::read_to_string(dir.join(file))
            .unwrap()
            .replace("\r\n", "\n");
        assert_eq!(
            sha256_hex(data.as_bytes()),
            hash.as_str().unwrap(),
            "{file}"
        );
        let groups: Value = serde_json::from_str(&data).unwrap();
        let mut models = Vec::new();
        for group in groups.as_object().unwrap().values() {
            for row in group.as_object().unwrap().values() {
                let mut item = row.clone();
                let entry = item.as_object_mut().unwrap();
                entry.remove("headers");
                assert_eq!(entry["provider"], name);
                models.push(item);
            }
        }
        fs::write(
            out.join(file),
            kiana_json::js_object::stringify(&Value::Array(models)),
        )
        .unwrap();
        lookup.push_str(&format!(
            "{name:?} => Some(include_str!(concat!(env!(\"OUT_DIR\"), \"/{file}\"))),\n"
        ));
    }
    lookup.push_str("_ => None,\n}\n");
    fs::write(out.join("references.rs"), lookup).unwrap();
}
