use super::*;

fn from_hex(text: &str) -> [u8; 32] {
    let bytes = hex::decode(text).unwrap();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    out
}

#[test]
fn rfc7748_vectors() {
    assert_eq!(
        x25519(
            &from_hex("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4"),
            &from_hex("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c"),
        ),
        from_hex("c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552")
    );
    assert_eq!(
        x25519(
            &from_hex("4b66e9d4d1b4673c5ad22691957d6af5c11b6421e0ea01d42ca4169e7918ba0d"),
            &from_hex("e5210f12786811d3f4b7959d0538ae2c31dbe7106fc03c3efc4cd549c715a493"),
        ),
        from_hex("95cbde9476e8907d7aade45cb4b873f88b595a68799fa152e6f8f7647aac7957")
    );
}

#[test]
fn seal_and_open_round_trip() {
    let (_, alice_public) = generate().unwrap();
    let pairing = PairingKey::for_test([6; 32]);
    let direction = Direction::DesktopToPhone;
    let (bob_secret, bob_public) = generate().unwrap();
    let envelope = seal(&pairing, &bob_public, direction, "pair-1", 7, b"hello").unwrap();
    let plain = open(
        &bob_secret,
        &bob_public,
        &pairing,
        direction,
        "pair-1",
        7,
        &envelope,
    )
    .unwrap();
    assert_eq!(plain, b"hello");
    assert!(
        open(
            &bob_secret,
            &bob_public,
            &pairing,
            direction,
            "pair-2",
            7,
            &envelope
        )
        .is_err()
    );
    assert!(
        open(
            &bob_secret,
            &bob_public,
            &pairing,
            direction,
            "pair-1",
            8,
            &envelope
        )
        .is_err()
    );
    assert!(
        open(
            &bob_secret,
            &bob_public,
            &pairing,
            direction,
            "pair-1",
            7,
            &envelope
        )
        .is_ok()
    );
    let mut tampered = envelope.clone();
    tampered.ciphertext_b64 = b64url_encode(b"not-the-ciphertext");
    assert!(
        open(
            &bob_secret,
            &bob_public,
            &pairing,
            direction,
            "pair-1",
            7,
            &tampered
        )
        .is_err()
    );
    let other = seal(&pairing, &alice_public, direction, "pair-1", 7, b"hello").unwrap();
    assert!(
        open(
            &bob_secret,
            &bob_public,
            &pairing,
            direction,
            "pair-1",
            7,
            &other
        )
        .is_err()
    );
}

#[test]
fn b64url_round_trip() {
    for length in [0usize, 1, 2, 3, 4, 5, 31, 32, 33] {
        let bytes: Vec<u8> = (0..length).map(|i| (i * 37 + 5) as u8).collect();
        let text = b64url_encode(&bytes);
        assert!(!text.contains('='));
        assert_eq!(b64url_decode(&text).unwrap(), bytes);
    }
}

#[test]
fn b64url_decode_rejects_padding_and_non_canonical_bits() {
    assert_eq!(b64url_decode("_w").unwrap(), vec![0xff]);
    assert!(b64url_decode("_w=").is_none());
    assert!(b64url_decode("_w==").is_none());
    assert!(b64url_decode("_x").is_none());
    assert!(b64url_decode("AA==").is_none());
}

#[test]
fn derive_key_matches_js_cross_vector() {
    let pairing = PairingKey::for_test([6; 32]);
    let key = derive_key(
        &pairing,
        &[3; 32],
        &[4; 32],
        &[5; 32],
        Direction::DesktopToPhone,
        "pair-xyz",
    )
    .unwrap();
    assert_eq!(
        hex::encode(key.as_slice()),
        "727295ee7d68c7cc435189e71a8df090b34648937c6637c1b2f28abebc40ac7c"
    );
}

#[test]
fn paired_message_and_approval_match_browser_frames() {
    let alice = SecretKey(from_hex(
        "77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a",
    ));
    let bob = SecretKey(from_hex(
        "5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb",
    ));
    let cases = [
        (
            Direction::DesktopToPhone,
            &bob,
            "hSDwCYkwp1R0i33ctD73Wg2_Og0mOBr066SpjqqbTmo",
            "AQEBAQEBAQEBAQEB",
            "cn5LhuwaSwiWHX6IVC4jLJ_Zx7icnAr5VyshAyuqKHpCfcnL8d5hSqiVTTAuAWPDjTVs2tiypt0z3aPfVt7J0EfrrrymRZfRXQs55zOIhcmQLIsQ8QygX2-8eqIfPQNbUJgADtS5GfTfrFrblLY",
            r#"{"type":"snapshot","messages":[{"role":"assistant","text":"hello"}],"approvals":[{"id":"a1"}]}"#,
        ),
        (
            Direction::PhoneToDesktop,
            &alice,
            "3p7bfXt9wbTTW2HC7OQ1Nz-DQ8hbeGdNrfx-FG-IK08",
            "AgICAgICAgICAgIC",
            "4JBjIgE0VMjlIyTu_4alWCyVKgY4VaNcHyJ1_6vEZmMPFtRTiAieSVvv-4kStym8KYA1ao_C-mCSadJiqMza1Q4LqJRRcPrhfesSArI",
            r#"{"type":"approve","approval_id":"a1","decision":"allow_once"}"#,
        ),
    ];
    let pairing = PairingKey::for_test([6; 32]);
    for (index, (direction, secret, eph, nonce, ciphertext, payload)) in
        cases.into_iter().enumerate()
    {
        let seq = index as u64 + 1;
        let own = PublicKey(x25519(&secret.0, &BASE_POINT));
        let envelope = Envelope {
            algorithm: ALGORITHM.into(),
            ephemeral_pub_b64: eph.into(),
            nonce_b64: nonce.into(),
            ciphertext_b64: ciphertext.into(),
            aad_seq: seq,
        };
        let plain = open(
            secret,
            &own,
            &pairing,
            direction,
            "pair-fixed",
            seq,
            &envelope,
        )
        .unwrap();
        assert_eq!(plain, payload.as_bytes());
    }
}

#[test]
fn aead_matches_js_cross_vector() {
    let key: [u8; 32] =
        hex::decode("93d49470a0aebfabbfd437c1d544ab9bb5a3ffe63b8ff34b7a5fb8077eea8d13")
            .unwrap()
            .try_into()
            .unwrap();
    let mut data = "你好，手机".as_bytes().to_vec();
    let key =
        aead::LessSafeKey::new(aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &key).unwrap());
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key([7u8; 12]),
        aead::Aad::from(b"pair-1:3".as_slice()),
        &mut data,
    )
    .unwrap();
    assert_eq!(
        hex::encode(&data),
        "a2831cf7729d7db05c7a82e8482bdd9bb81cef614d3889683479b5143b8fa7"
    );
}
