use kiana_telemetry::otel::{AnyValue, OtlpSignal, resource};

#[test]
fn resource_keys_matrix() {
    let mut matrix = Vec::new();
    for signal in OtlpSignal::ALL {
        for include_hostname in [false, true] {
            let resource = resource(
                "kiana",
                env!("CARGO_PKG_VERSION"),
                Some("staging"),
                signal,
                include_hostname,
            );
            let keys: Vec<_> = resource
                .attributes
                .iter()
                .map(|attribute| attribute.key.as_str())
                .collect();
            let mut expected = vec![
                "service.name",
                "service.version",
                "telemetry.sdk.name",
                "telemetry.sdk.language",
                "deployment.environment",
            ];
            if signal == OtlpSignal::Logs && include_hostname {
                expected.push("host.name");
            }
            assert_eq!(keys, expected);
            assert_eq!(
                resource.attributes[1].value,
                AnyValue::StringValue(env!("CARGO_PKG_VERSION").into())
            );
            matrix.push(format!(
                "{} hostname={include_hostname} {}",
                signal.as_str(),
                keys.join(", ")
            ));
        }
    }
    insta::assert_snapshot!("matrix", matrix.join("\n"));
}

#[test]
fn no_cwd_or_user_in_resource() {
    let cwd = std::env::current_dir().unwrap().display().to_string();
    for signal in OtlpSignal::ALL {
        let value =
            serde_json::to_value(resource("wp19-test", "1.0.0", None, signal, false)).unwrap();
        let text = kiana_json::js_object::stringify(&value);
        assert!(!text.contains(&cwd));
        assert!(!text.contains("deployment.environment"));
        for key in ["USER", "HOME"] {
            if let Ok(value) = std::env::var(key)
                && !value.is_empty()
            {
                assert!(
                    !text.contains(&kiana_json::js_object::stringify(
                        &serde_json::Value::String(value)
                    )),
                    "resource contains the value of {key}",
                );
            }
        }
    }
}
