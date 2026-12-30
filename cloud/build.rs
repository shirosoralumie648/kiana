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
        write!(out, "{byte:02x}").expect("formatting a digest byte into a String cannot fail");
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
    let manifest: Value = serde_json::from_slice(
        &fs::read(dir.join(".manifest.json"))
            .expect("reference catalog .manifest.json must be readable"),
    )
    .expect("reference catalog .manifest.json must contain valid JSON");
    assert_eq!(manifest["schemaVersion"], 6);
    let generated = DateTime::parse_from_rfc3339(
        manifest["generatedAt"]
            .as_str()
            .expect("reference manifest generatedAt must be a string"),
    )
    .expect("reference manifest generatedAt must be an RFC 3339 timestamp");
    println!(
        "cargo:rustc-env=REFERENCE_MS={}",
        generated.timestamp_millis()
    );
    let stamp = generated
        .with_timezone(&Utc)
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string();
    println!("cargo:rustc-env=REFERENCE_DATE={stamp}");

    let out = PathBuf::from(
        env::var_os("OUT_DIR").expect("Cargo must set OUT_DIR for reference catalog generation"),
    );
    let mut lookup = String::from("match provider {\n");
    for (file, hash) in manifest["files"]
        .as_object()
        .expect("reference manifest files must map filenames to SHA-256 digests")
    {
        let name = file
            .strip_suffix(".json")
            .expect("reference catalog filenames must end in .json");
        assert!(
            name.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        let data = fs::read_to_string(dir.join(file))
            .expect("each listed reference catalog must be readable as UTF-8")
            .replace("\r\n", "\n");
        assert_eq!(
            sha256_hex(data.as_bytes()),
            hash.as_str()
                .expect("each reference manifest SHA-256 digest must be a string"),
            "{file}"
        );
        let groups: Value =
            serde_json::from_str(&data).expect("each reference catalog must contain valid JSON");
        let mut models = Vec::new();
        for group in groups
            .as_object()
            .expect("each reference catalog must be an object of model groups")
            .values()
        {
            for row in group
                .as_object()
                .expect("each reference catalog group must be an object of models")
                .values()
            {
                let mut item = row.clone();
                let entry = item
                    .as_object_mut()
                    .expect("each reference model must be an object before removing headers");
                entry.remove("headers");
                assert_eq!(entry["provider"], name);
                models.push(item);
            }
        }
        fs::write(
            out.join(file),
            kiana_json::js_object::stringify(&Value::Array(models)),
        )
        .expect("OUT_DIR must be writable for each generated reference catalog");
        lookup.push_str(&format!(
            "{name:?} => Some(include_str!(concat!(env!(\"OUT_DIR\"), \"/{file}\"))),\n"
        ));
    }
    lookup.push_str("_ => None,\n}\n");
    fs::write(out.join("references.rs"), lookup)
        .expect("OUT_DIR must be writable for the generated references.rs lookup");
}
