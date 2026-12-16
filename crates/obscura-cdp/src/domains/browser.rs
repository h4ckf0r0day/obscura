use serde_json::{json, Value};

use crate::dispatch::CdpContext;

pub(crate) fn user_agent(context: &obscura_browser::BrowserContext) -> &str {
    #[cfg(feature = "stealth")]
    if context.stealth && context.user_agent_override.is_none() {
        return context.stealth_platform.user_agent();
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

/// Apply `Browser.setDownloadBehavior` (and its deprecated `Page` alias).
/// The behavior is validated here so a client typo fails on the wire like it
/// does in Chrome instead of silently disabling downloads.
pub(crate) fn configure_download_behavior(ctx: &mut CdpContext, params: &Value) -> Result<(), String> {
    let behavior = params
        .get("behavior")
        .and_then(Value::as_str)
        .ok_or("behavior required")?;
    if !matches!(behavior, "deny" | "allow" | "allowAndName") {
        return Err(format!("Invalid download behavior: {behavior}"));
    }
    if let Some(path) = params.get("downloadPath") {
        if !path.is_string() && !path.is_null() {
            return Err("downloadPath must be a string".to_string());
        }
    }
    if let Some(events) = params.get("eventsEnabled") {
        events.as_bool().ok_or("eventsEnabled must be a boolean")?;
    }
    ctx.download_behavior = crate::dispatch::DownloadBehavior {
        behavior: behavior.to_string(),
        download_path: params
            .get("downloadPath")
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty())
            .map(std::path::PathBuf::from),
        events_enabled: params
            .get("eventsEnabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    };
    Ok(())
}

pub async fn handle(method: &str, params: &Value, ctx: &mut CdpContext, user_agent: &str) -> Result<Value, String> {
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
        "setDownloadBehavior" => {
            configure_download_behavior(ctx, params)?;
            Ok(json!({}))
        }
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
    use obscura_net::StealthPlatform;

    #[test]
    fn default_stealth_identity_matches_the_page_user_agent() {
        for platform in [StealthPlatform::Windows, StealthPlatform::MacOS, StealthPlatform::Linux] {
            let mut context = obscura_browser::BrowserContext::with_full_options(
                "default".into(), None, true, None,
            );
            context.stealth_platform = platform;
            assert_eq!(super::user_agent(&context), platform.user_agent());
            assert_eq!(super::version(super::user_agent(&context))["userAgent"],
                platform.user_agent());
        }
    }

    #[test]
    fn user_agent_override_wins_over_the_stealth_platform() {
        let mut context = obscura_browser::BrowserContext::with_full_options(
            "default".into(), None, true, Some("Custom/1".into()),
        );
        context.stealth_platform = StealthPlatform::Linux;
        assert_eq!(super::user_agent(&context), "Custom/1");
    }
}
