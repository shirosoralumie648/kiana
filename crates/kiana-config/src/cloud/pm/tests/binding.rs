use super::client_for;

#[test]
fn desk_binding_follows_account_origin_and_receiver() {
    let mut client = client_for("first", None, "device", "account");
    let cloud = client.desk_binding();
    assert_eq!(cloud.len(), 64);
    client.account_id = "other".into();
    assert_ne!(cloud, client.desk_binding());
    client.account_id = "account".into();
    client.receiver = Some("first-receiver".into());
    let first = client.desk_binding();
    client.receiver = Some("replacement".into());
    assert_ne!(first, client.desk_binding());
    client.receiver = Some("first-receiver".into());
    client.device_id = "new-device".into();
    assert_ne!(first, client.desk_binding());
    client.device_id = "device".into();
    client.enrollment = "new-enrollment".into();
    assert_ne!(first, client.desk_binding());
    client.enrollment = "first".into();
    client.origin = "another".into();
    assert_ne!(first, client.desk_binding());
}
