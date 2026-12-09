use std::fmt::Write as _;

use super::OAuthCallbackPage;

pub(super) fn render(page: &OAuthCallbackPage) -> String {
    let (class, icon, title, message, details, action) = match page {
        OAuthCallbackPage::Success => (
            "success",
            "✓",
            "Authorization complete",
            "Kiana received the authorization response from your MCP provider.",
            None,
            "You may close this window and return to Kiana.",
        ),
        OAuthCallbackPage::Failure { message, details } => (
            "failure",
            "!",
            "Authorization failed",
            message.as_str(),
            details.as_deref().filter(|text| !text.is_empty()),
            "Close this window, return to Kiana, and start MCP sign-in again.",
        ),
    };

    let mut html = format!(
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} · Kiana</title>
<style>
:root {{ color-scheme: light dark; color: #18263a; background: #ecf1f7;
  --card: #fff; --border: #ccd5e3; --muted: #425268;
  --success: #116044; --success-bg: #dbf5e9; --failure: #9b243b; --failure-bg: #ffe3e8; }}
@media (prefers-color-scheme: dark) {{ :root {{ color: #ecf1f7; background: #101827;
  --card: #172236; --border: #37465c; --muted: #bdcadd;
  --success: #9ce6c5; --success-bg: #194435; --failure: #ffc0cb; --failure-bg: #531f30; }} }}
* {{ box-sizing: border-box; }}
body {{ margin: 0; min-height: 100vh; display: grid; place-items: center; padding: 1.25rem;
  font: 1rem/1.55 system-ui, sans-serif; }}
main {{ width: min(100%, 32rem); padding: clamp(1.25rem, 6vw, 2.5rem);
  background: var(--card); border: 1px solid var(--border); border-radius: 1.25rem; }}
.status {{ display: grid; place-items: center; width: 2.75rem; height: 2.75rem;
  border-radius: 50%; font-size: 1.4rem; font-weight: 700; }}
.success {{ color: var(--success); background: var(--success-bg); }}
.failure {{ color: var(--failure); background: var(--failure-bg); }}
h1 {{ margin: 1rem 0 .5rem; font-size: clamp(1.6rem, 5vw, 2rem); line-height: 1.2; }}
p {{ margin: .75rem 0; overflow-wrap: anywhere; }}
.details {{ white-space: pre-wrap; color: var(--muted); }}
.action {{ margin-bottom: 0; padding-top: .9rem; border-top: 1px solid var(--border); color: var(--muted); }}
</style></head><body><main>
<span class="status {class}" aria-hidden="true">{icon}</span>
<h1>{title}</h1><p>{message}</p>"#,
        message = escape_html(message),
    );
    if let Some(details) = details {
        let _ = write!(html, "<p class=\"details\">{}</p>", escape_html(details));
    }
    let _ = write!(
        html,
        "<p class=\"action\">{action}</p></main></body></html>"
    );
    html
}

fn escape_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        escaped.push_str(match character {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&#39;",
            _ => {
                escaped.push(character);
                continue;
            }
        });
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_page_escapes_provider_text_and_omits_empty_details() {
        let body = render(&OAuthCallbackPage::Failure {
            message: "<message>".to_owned(),
            details: Some("<script>&\"'</script>".to_owned()),
        });
        assert!(body.contains("&lt;message&gt;"));
        assert!(body.contains("&lt;script&gt;&amp;&quot;&#39;&lt;/script&gt;"));
        assert!(!body.contains("<script>"));
        assert!(body.contains("class=\"status failure\""));
        assert!(body.contains("start MCP sign-in again"));

        let empty_details = render(&OAuthCallbackPage::Failure {
            message: "Denied".to_owned(),
            details: Some(String::new()),
        });
        assert!(!empty_details.contains("class=\"details\""));
    }

    #[test]
    fn success_page_names_the_product_and_explains_what_to_do() {
        let body = render(&OAuthCallbackPage::Success);
        assert!(body.contains("<title>Authorization complete · Kiana</title>"));
        assert!(body.contains("class=\"status success\""));
        assert!(body.contains("return to Kiana"));
        assert!(body.contains("prefers-color-scheme: dark"));
    }
}
