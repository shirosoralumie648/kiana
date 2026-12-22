//! Only the gateway claims a threshold once per account window. Never echo
//! arbitrary HTTP text into a terminal, or infer quota from provider output.
use kiana_ai::types::ProviderResponse;

pub(super) fn labels(provider: &str, response: &ProviderResponse) -> Vec<&'static str> {
    if provider != kiana_config::cloud::CLOUD_PROVIDER || !(200..300).contains(&response.status) {
        return vec![];
    }
    let mut headers = response
        .headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case("X-Kiana-Quota-Notice"));
    let Some((_, values)) = headers.next() else {
        return vec![];
    };
    if headers.next().is_some() || values.len() > 128 {
        return vec![];
    }
    let mut labels = vec![];
    for value in values.split(',') {
        let label = match value.trim() {
            "five_hour-75" => "5 小时 75%",
            "five_hour-90" => "5 小时 90%",
            "weekly-75" => "本周 75%",
            "weekly-90" => "本周 90%",
            "monthly-75" => "本月 75%",
            "monthly-90" => "本月 90%",
            _ => continue,
        };
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    labels
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_known_hosted_crossings_reach_the_ui() {
        let mut reply = ProviderResponse {
            status: 200,
            headers: [(
                "x-kiana-quota-notice".into(),
                "five_hour-75, weekly-90, weekly-90, monthly-75, other, message-90".into(),
            )]
            .into(),
        };
        assert_eq!(
            labels("kiana", &reply),
            ["5 小时 75%", "本周 90%", "本月 75%"]
        );
        assert!(labels("other", &reply).is_empty());
        reply.status = 429;
        assert!(labels("kiana", &reply).is_empty());
        reply.status = 200;
        reply
            .headers
            .insert("X-Kiana-Quota-Notice".into(), "weekly-75".into());
        assert!(labels("kiana", &reply).is_empty());
    }
}
