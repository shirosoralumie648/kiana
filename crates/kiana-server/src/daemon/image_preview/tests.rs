use super::thumbnail_value;

#[tokio::test]
async fn oversized_base64_string_is_too_large_with_reason() {
    let value = thumbnail_value(&"A".repeat(48_000_001)).await;
    assert_eq!(value["status"], "too_large", "{value}");
    assert!(
        value["reason"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty()),
        "{value}"
    );
    assert!(value.get("dataUrl").is_none(), "{value}");
}

#[tokio::test]
async fn oversized_decoded_bytes_are_too_large_with_reason() {
    let data = "////".repeat(32 * 1024 * 1024 / 3 + 16);
    let value = thumbnail_value(&data).await;
    assert_eq!(value["status"], "too_large", "{value}");
    assert!(
        value["reason"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty()),
        "{value}"
    );
}

#[tokio::test]
async fn empty_and_broken_payloads_are_undecodable_without_data_url() {
    for input in ["", "!!!!", "AAECAwQFBgc="] {
        let value = thumbnail_value(input).await;
        assert_eq!(value["status"], "undecodable", "{input}: {value}");
        assert!(value["reason"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(value.get("dataUrl").is_none(), "{value}");
    }
}

#[tokio::test]
async fn svg_and_bmp_are_unsupported_format() {
    // "<svg xmlns=\"http://www.w3.org/2000/svg\"/>" encoded by hand via simple table.
    let svg_raw = br#"<svg xmlns="http://www.w3.org/2000/svg"/>"#;
    let svg = base64_hexless(svg_raw);
    let svg_value = thumbnail_value(&svg).await;
    assert_eq!(svg_value["status"], "unsupported_format", "{svg_value}");
    assert!(svg_value.get("dataUrl").is_none(), "{svg_value}");

    // Minimal BMP header (58 bytes, BM magic, valid header size).
    let mut bmp = vec![0u8; 58];
    bmp[0] = b'B';
    bmp[1] = b'M';
    bmp[2] = 58;
    bmp[14] = 40; // BITMAPINFOHEADER size
    bmp[10] = 54; // pixel data offset
    bmp[26] = 1; // planes
    bmp[28] = 24; // bits per pixel
    let bmp_value = thumbnail_value(&base64_hexless(&bmp)).await;
    assert_eq!(bmp_value["status"], "unsupported_format", "{bmp_value}");
    assert!(bmp_value.get("dataUrl").is_none(), "{bmp_value}");
}

fn base64_hexless(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 3) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 15) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[tokio::test]
async fn tiny_png_produces_thumbnail_data_url() {
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4//8/AAX+Av4N70a4AAAAAElFTkSuQmCC";
    let value = thumbnail_value(png).await;
    assert_eq!(value["status"], "ok", "{value}");
    assert!(
        value["dataUrl"]
            .as_str()
            .is_some_and(|s| s.starts_with("data:image/"))
    );
}
