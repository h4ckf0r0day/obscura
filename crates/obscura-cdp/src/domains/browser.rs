use serde_json::{json, Value};

pub(crate) fn user_agent(context: &obscura_browser::BrowserContext) -> &str {
    #[cfg(feature = "stealth")]
    if context.stealth && context.user_agent_override.is_none() {
        return obscura_net::STEALTH_USER_AGENT;
    }
    &context.user_agent
}

pub(crate) fn product(user_agent: &str) -> &str {
    user_agent.split_whitespace()
        .find(|part| part.starts_with("Chrome/"))
        .unwrap_or("Chrome/145.0.0.0")
}

pub(crate) fn version(user_agent: &str) -> Value {
    json!({
        "protocolVersion": "1.3",
        "product": product(user_agent),
        "revision": "@0000000000000000000000000000000000000000",
        "userAgent": user_agent,
        "jsVersion": "14.5.0.0",
    })
}

pub async fn handle(method: &str, _params: &Value, user_agent: &str) -> Result<Value, String> {
    match method {
        "getVersion" => Ok(version(user_agent)),
        "close" => {
            Ok(json!({}))
        }
        "getWindowForTarget" => Ok(json!({
            "windowId": 1,
            "bounds": {
                "left": 0,
                "top": 0,
                "width": 1280,
                "height": 720,
                "windowState": "normal",
            }
        })),
        "setDownloadBehavior" => Ok(json!({})),
        "getWindowBounds" => Ok(json!({
            "bounds": { "left": 0, "top": 0, "width": 1280, "height": 720, "windowState": "normal" }
        })),
        // No-op acks for window-management methods Playwright sends during
        // page setup. We don't model real OS windows, but answering with {}
        // lets the client's setup sequence complete instead of tearing down
        // the page on an unknown-method error.
        "setWindowBounds" => Ok(json!({})),
        // Playwright grants permissions (geolocation, notifications, ...) per
        // browser context during setup. obscura does not gate any API on a
        // permission grant today, so the honest answer is to accept and
        // remember nothing; an unknown-method error would abort the client's
        // whole context initialization.
        "grantPermissions" | "resetPermissions" => Ok(json!({})),
        _ => Err(format!("Unknown Browser method: {}", method)),
    }
}

#[cfg(all(test, feature = "stealth"))]
mod tests {
    #[test]
    fn default_stealth_identity_matches_the_page_user_agent() {
        let context = obscura_browser::BrowserContext::with_full_options(
            "default".into(), None, true, None,
        );
        assert_eq!(super::user_agent(&context), obscura_net::STEALTH_USER_AGENT);
        assert_eq!(super::version(super::user_agent(&context))["userAgent"],
            obscura_net::STEALTH_USER_AGENT);
    }
}
