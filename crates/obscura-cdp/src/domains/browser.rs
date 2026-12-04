use serde_json::{json, Value};

use obscura_browser::BrowserContext;
use obscura_net::StealthPlatform;

/// The User-Agent `Browser.getVersion` and `/json/version` report outside
/// stealth mode.
pub const DEFAULT_BROWSER_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/145.0.0.0 Safari/537.36";

/// The User-Agent the browser reports about itself. In stealth mode it is the
/// one the pages use: the `--user-agent` override, else the identity of
/// `platform`. Outside stealth mode it is the fixed default.
pub fn browser_user_agent(
    stealth: bool,
    user_agent_override: Option<&str>,
    platform: StealthPlatform,
) -> String {
    if cfg!(feature = "stealth") && stealth {
        user_agent_override
            .unwrap_or_else(|| platform.user_agent())
            .to_string()
    } else {
        DEFAULT_BROWSER_USER_AGENT.to_string()
    }
}

/// [`browser_user_agent`] for a browser context.
pub fn context_user_agent(ctx: &BrowserContext) -> String {
    browser_user_agent(
        ctx.stealth,
        ctx.user_agent_override.as_deref(),
        ctx.stealth_platform,
    )
}

/// The `Browser.getVersion` result reporting `user_agent`.
pub fn version_result(user_agent: &str) -> Value {
    json!({
        "protocolVersion": "1.3",
        "product": "Chrome/145.0.0.0",
        "revision": "@0000000000000000000000000000000000000000",
        "userAgent": user_agent,
        "jsVersion": "14.5.0.0",
    })
}

pub async fn handle(method: &str, _params: &Value) -> Result<Value, String> {
    match method {
        "getVersion" => Ok(version_result(DEFAULT_BROWSER_USER_AGENT)),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_stealth_reports_the_default_user_agent() {
        for platform in [StealthPlatform::Windows, StealthPlatform::MacOS, StealthPlatform::Linux] {
            assert_eq!(browser_user_agent(false, None, platform), DEFAULT_BROWSER_USER_AGENT);
            assert_eq!(browser_user_agent(false, Some("Custom/1"), platform), DEFAULT_BROWSER_USER_AGENT);
        }
    }

    #[cfg(feature = "stealth")]
    #[test]
    fn stealth_reports_the_identity_or_override_user_agent() {
        for platform in [StealthPlatform::Windows, StealthPlatform::MacOS, StealthPlatform::Linux] {
            assert_eq!(browser_user_agent(true, None, platform), platform.user_agent());
            assert_eq!(browser_user_agent(true, Some("Custom/1"), platform), "Custom/1");
        }
    }
}
