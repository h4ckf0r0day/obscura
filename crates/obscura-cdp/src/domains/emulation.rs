use serde_json::{json, Value};

use crate::dispatch::CdpContext;

const MAX_DEVICE_METRIC_DIMENSION: i64 = 10_000_000;

fn metric_dimension(params: &Value, name: &str) -> Result<u32, String> {
    let value = params
        .get(name)
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("Emulation.setDeviceMetricsOverride requires integer {name}"))?;
    if !(0..=MAX_DEVICE_METRIC_DIMENSION).contains(&value) {
        return Err(format!(
            "Emulation.setDeviceMetricsOverride {name} must be between 0 and {MAX_DEVICE_METRIC_DIMENSION}"
        ));
    }
    Ok(value as u32)
}

fn optional_metric_dimension(params: &Value, name: &str) -> Result<Option<u32>, String> {
    params
        .get(name)
        .map(|_| metric_dimension(params, name))
        .transpose()
}

fn default_background_color(params: &Value) -> Result<Option<[u8; 4]>, String> {
    let Some(color) = params.get("color") else {
        return Ok(None);
    };
    let color = color.as_object().ok_or(
        "Emulation.setDefaultBackgroundColorOverride color must be an RGBA object",
    )?;
    let channel = |name: &str| -> Result<u8, String> {
        let value = color.get(name).and_then(Value::as_i64).ok_or_else(|| {
            format!(
                "Emulation.setDefaultBackgroundColorOverride requires integer color.{name}"
            )
        })?;
        Ok(value.clamp(0, 255) as u8)
    };
    let alpha = match color.get("a") {
        Some(value) => value.as_f64().ok_or(
            "Emulation.setDefaultBackgroundColorOverride color.a must be a number",
        )?,
        None => 1.0,
    };
    if !alpha.is_finite() {
        return Err(
            "Emulation.setDefaultBackgroundColorOverride color.a must be finite".to_string(),
        );
    }
    Ok(Some([
        channel("r")?,
        channel("g")?,
        channel("b")?,
        ((alpha as f32).clamp(0.0, 1.0) * 255.0).round() as u8,
    ]))
}

pub async fn handle(
    method: &str,
    params: &Value,
    ctx: &mut CdpContext,
    session_id: &Option<String>,
) -> Result<Value, String> {
    match method {
        "setEmulatedMedia" => {
            let features = match params.get("features") {
                Some(features) => features.as_array().ok_or("Emulation.setEmulatedMedia features must be an array")?.as_slice(),
                None => &[],
            };
            let mut reduce = false;
            let mut dark = false;
            for feature in features {
                let name = feature.get("name").and_then(Value::as_str)
                    .ok_or("Media feature requires a string name")?;
                let value = feature.get("value").and_then(Value::as_str)
                    .ok_or("Media feature requires a string value")?;
                match name {
                    "prefers-reduced-motion" => {
                        if !matches!(value, "" | "reduce" | "no-preference") {
                            return Err("Invalid prefers-reduced-motion value".into());
                        }
                        reduce = value == "reduce";
                    }
                    "prefers-color-scheme" => {
                        if !matches!(value, "" | "dark" | "light" | "no-preference") {
                            return Err("Invalid prefers-color-scheme value".into());
                        }
                        dark = value == "dark";
                    }
                    _ => {}
                }
            }
            // Stored on the page and applied by `init_js`; a brand-new tab
            // must not build a runtime here only to discard it on navigation.
            ctx.get_session_page_mut_without_js(session_id).ok_or("No page for session")?
                .set_media_preferences(reduce, dark);
            Ok(json!({}))
        }
        "setDeviceMetricsOverride" => {
            let width = metric_dimension(params, "width")?;
            let height = metric_dimension(params, "height")?;
            let device_scale_factor = params
                .get("deviceScaleFactor")
                .and_then(Value::as_f64)
                .ok_or("Emulation.setDeviceMetricsOverride requires deviceScaleFactor")?;
            if !device_scale_factor.is_finite() || device_scale_factor < 0.0 {
                return Err(
                    "Emulation.setDeviceMetricsOverride requires a non-negative finite deviceScaleFactor"
                        .to_string(),
                );
            }
            let mobile = params
                .get("mobile")
                .and_then(Value::as_bool)
                .ok_or("Emulation.setDeviceMetricsOverride requires boolean mobile")?;
            // Parse optional dimensions independently. Even an incomplete
            // screen-size pair must reject a malformed or out-of-range member.
            let screen_width = optional_metric_dimension(params, "screenWidth")?;
            let screen_height = optional_metric_dimension(params, "screenHeight")?;
            let screen_size = match (screen_width, screen_height) {
                (Some(screen_width), Some(screen_height))
                    if screen_width > 0 && screen_height > 0 =>
                {
                    Some((screen_width as f32, screen_height as f32))
                }
                _ => None,
            };
            let page = ctx
                .get_session_page_mut(session_id)
                .ok_or("No page for session")?;
            page.apply_device_metrics_override(
                (width > 0).then_some(width as f32),
                (height > 0).then_some(height as f32),
                (device_scale_factor > 0.0).then_some(device_scale_factor as f32),
                screen_size,
                mobile,
            );
            Ok(json!({}))
        }
        "clearDeviceMetricsOverride" => {
            let page = ctx
                .get_session_page_mut(session_id)
                .ok_or("No page for session")?;
            page.clear_device_metrics_override();
            Ok(json!({}))
        }
        "setDefaultBackgroundColorOverride" => {
            let color = default_background_color(params)?;
            let page = ctx
                .get_session_page_mut(session_id)
                .ok_or("No page for session")?;
            page.set_default_background_color_override(color);
            Ok(json!({}))
        }
        "setUserAgentOverride" => set_user_agent_override(params, ctx, session_id).await,
        "setLocaleOverride" => {
            let locale = params
                .get("locale")
                .and_then(Value::as_str)
                .ok_or("Emulation.setLocaleOverride requires locale")?;
            let page = ctx
                .get_session_page_mut(session_id)
                .ok_or("No page for session")?;
            page.set_locale_override((!locale.is_empty()).then(|| locale.to_string()));
            Ok(json!({}))
        }
        // Touch emulation does not affect layout yet, but acknowledging it is
        // compatible with clients that pair it with a metrics override.
        "setTouchEmulationEnabled" => Ok(json!({})),
        _ => Ok(json!({})),
    }
}

/// `Emulation.setUserAgentOverride` and the deprecated
/// `Network.setUserAgentOverride`, which Chrome treats as one command.
///
/// Each call replaces the previous override whole: an empty or missing
/// `userAgent`, `acceptLanguage` or `platform` goes back to what the browser
/// reported before any override. The user agent and the languages reach both
/// the requests and `navigator`; the platform reaches `navigator.platform`.
///
/// The override belongs to the browser context, as the user agent always
/// has: its pages share one HTTP client. The page that asked is updated at
/// once, the others when they next build a document.
pub(crate) async fn set_user_agent_override(
    params: &Value,
    ctx: &mut CdpContext,
    session_id: &Option<String>,
) -> Result<Value, String> {
    let user_agent = params
        .get("userAgent")
        .and_then(Value::as_str)
        .ok_or("setUserAgentOverride requires userAgent")?;
    let field = |name: &str| params.get(name).and_then(Value::as_str).filter(|value| !value.is_empty());
    let page = ctx.get_session_page(session_id).ok_or("No page for session")?;
    let http_client = page.http_client.clone();
    if page.uses_stealth_transport() {
        // The stealth transport sends one fixed, coherent browser identity,
        // and its page reports the same one. An override is not allowed to
        // pull the two apart, so here it does what it always did: a user
        // agent and an Accept-Language reach the plain client and the live
        // document's user agent, and nothing else changes.
        if !user_agent.is_empty() {
            http_client.set_user_agent(user_agent).await;
            if let Some(js) = ctx.get_session_page_mut(session_id).and_then(|page| page.js.as_mut()) {
                js.set_user_agent(user_agent);
            }
        }
        if let Some(accept_language) = params.get("acceptLanguage").and_then(Value::as_str) {
            http_client.set_accept_language(accept_language).await;
        }
        return Ok(json!({}));
    }
    let user_agent = http_client
        .override_identity((!user_agent.is_empty()).then_some(user_agent), field("acceptLanguage"), field("platform"))
        .await;
    ctx.get_session_page_mut(session_id)
        .ok_or("No page for session")?
        .apply_identity_override(&user_agent);
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn media_emulation_on_a_new_page_does_not_build_a_runtime() {
        let mut ctx = CdpContext::new();
        let id = ctx.create_page();
        let session = Some("media-session".to_string());
        ctx.sessions.insert(session.clone().unwrap(), id);
        assert!(!ctx.get_session_page(&session).unwrap().has_js());
        let dark = json!({"features": [{"name": "prefers-color-scheme", "value": "dark"}]});
        handle("setEmulatedMedia", &dark, &mut ctx, &session).await.unwrap();
        // Navigation replaces the runtime, so one built here would be discarded unused.
        assert!(!ctx.get_session_page(&session).unwrap().has_js());
        let page = ctx.get_session_page_mut(&session).unwrap();
        page.navigate("data:text/html,<body>probe</body>").await.unwrap();
        assert_eq!(page.evaluate("return matchMedia('(prefers-color-scheme:dark)').matches;"), json!(true));
    }

    #[tokio::test]
    async fn color_scheme_override_persists_and_resets_without_partial_invalid_updates() {
        let mut ctx = CdpContext::new();
        let id = ctx.create_page();
        let session = Some("media-session".to_string());
        ctx.sessions.insert(session.clone().unwrap(), id);
        let both = json!({"features": [
            {"name": "prefers-color-scheme", "value": "dark"},
            {"name": "prefers-reduced-motion", "value": "reduce"}
        ]});
        handle("setEmulatedMedia", &both, &mut ctx, &session).await.unwrap();
        let script = "return [matchMedia('(prefers-color-scheme:dark)').matches, matchMedia('(prefers-reduced-motion:reduce)').matches];";
        for _ in 0..2 {
            let page = ctx.get_session_page_mut(&session).unwrap();
            page.navigate("data:text/html,<body>probe</body>").await.unwrap();
            assert_eq!(page.evaluate(script), json!([true, true]));
        }
        for invalid in [
            json!({"features": null}),
            json!({"features": [{"name":"prefers-color-scheme", "value":false}]}),
            json!({"features": [{"name":"prefers-color-scheme", "value":"light"}, {"name":"prefers-reduced-motion", "value":"invalid"}]}),
            json!({"features": [{"name":"prefers-color-scheme", "value":"invalid"}]}),
        ] {
            assert!(handle("setEmulatedMedia", &invalid, &mut ctx, &session).await.is_err());
            assert_eq!(ctx.get_session_page_mut(&session).unwrap().evaluate(script), json!([true, true]));
        }
        handle("setEmulatedMedia", &json!({}), &mut ctx, &session).await.unwrap();
        assert_eq!(ctx.get_session_page_mut(&session).unwrap().evaluate(script), json!([false, false]));
        handle("setEmulatedMedia", &both, &mut ctx, &session).await.unwrap();
        for value in ["light", "no-preference", ""] {
            handle("setEmulatedMedia", &json!({"features":[{"name":"prefers-color-scheme", "value":value}]}), &mut ctx, &session).await.unwrap();
            assert_eq!(ctx.get_session_page_mut(&session).unwrap().evaluate(script), json!([false, false]));
            handle("setEmulatedMedia", &both, &mut ctx, &session).await.unwrap();
        }
        handle("setEmulatedMedia", &json!({"features":[]}), &mut ctx, &session).await.unwrap();
        assert_eq!(ctx.get_session_page_mut(&session).unwrap().evaluate(script), json!([false, false]));
    }


    #[tokio::test]
    async fn device_metrics_override_updates_page_and_window_viewport() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session_id = Some("viewport-session".to_string());
        ctx.sessions.insert(session_id.clone().unwrap(), page_id);

        handle(
            "setDeviceMetricsOverride",
            &json!({
                "width": 1024,
                "height": 768,
                "deviceScaleFactor": 2,
                "mobile": false,
                "screenWidth": 1440,
                "screenHeight": 900
            }),
            &mut ctx,
            &session_id,
        )
        .await
        .expect("metrics override");

        let page = ctx
            .get_session_page_mut(&session_id)
            .expect("page for session");
        assert_eq!(page.viewport, (1024.0, 768.0));
        assert_eq!(page.device_scale_factor, 2.0);
        assert_eq!(
            page.evaluate(
                "return [innerWidth, innerHeight, visualViewport.width,\
                         visualViewport.height, screen.width, screen.height,\
                         screen.availWidth, screen.availHeight, devicePixelRatio];"
            ),
            json!([1024, 768, 1024, 768, 1440, 900, 1440, 900, 2])
        );
    }

    #[tokio::test]
    async fn locale_emulation_reaches_requests_and_survives_navigation() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session_id = Some("locale-session".to_string());
        ctx.sessions.insert(session_id.clone().unwrap(), page_id);

        handle(
            "setUserAgentOverride",
            &json!({"userAgent": "", "acceptLanguage": "de-DE"}),
            &mut ctx,
            &session_id,
        )
        .await
        .expect("accept-language override");
        handle(
            "setLocaleOverride",
            &json!({"locale": "de-DE"}),
            &mut ctx,
            &session_id,
        )
        .await
        .expect("locale override");

        let http_client = ctx
            .get_session_page(&session_id)
            .unwrap()
            .http_client
            .clone();
        assert_eq!(http_client.accept_language.read().await.as_str(), "de-DE");
        assert_eq!(
            ctx.get_session_page_mut(&session_id)
                .unwrap()
                .evaluate("[navigator.language, navigator.languages]"),
            json!(["de-DE", ["de-DE"]])
        );

        crate::domains::page::handle(
            "navigate",
            &json!({"url": "data:text/html,<p>locale</p>", "waitUntil": "load"}),
            &mut ctx,
            &session_id,
        )
        .await
        .expect("navigate");
        assert_eq!(
            ctx.get_session_page_mut(&session_id)
                .unwrap()
                .evaluate("[navigator.language, navigator.languages]"),
            json!(["de-DE", ["de-DE"]])
        );
    }

    async fn load_identity_page(ctx: &mut CdpContext, session_id: &Option<String>) {
        crate::domains::page::handle("navigate",
            &json!({"url": "data:text/html,<p>identity</p>", "waitUntil": "load"}), ctx, session_id)
            .await.expect("navigate");
    }

    async fn override_on(domain: &str, params: Value, ctx: &mut CdpContext, session_id: &Option<String>) {
        if domain == "Emulation" {
            handle("setUserAgentOverride", &params, ctx, session_id).await
        } else {
            crate::domains::network::handle("setUserAgentOverride", &params, ctx, session_id).await
        }.expect("override");
    }

    // What headless Chromium 159 reports for the same calls, on either
    // domain: every call replaces the last one whole, the values reach
    // navigator at once and survive navigation.
    #[tokio::test]
    async fn user_agent_override_matches_chromium_on_both_domains() {
        const READ: &str = "[navigator.userAgent, navigator.appVersion, navigator.language, \
            navigator.languages, navigator.platform]";
        for domain in ["Emulation", "Network"] {
            let mut ctx = CdpContext::new();
            let page_id = ctx.create_page();
            let session_id = Some(format!("{domain}-session"));
            ctx.sessions.insert(session_id.clone().unwrap(), page_id);
            load_identity_page(&mut ctx, &session_id).await;
            let before = ctx.get_session_page_mut(&session_id).unwrap().evaluate(READ);
            let (default_agent, default_platform) = (before[0].clone(), before[4].clone());

            override_on(domain, json!({"userAgent": "TestUA/2.0 (X11)", "acceptLanguage": "de-DE, de_AT,fr",
                "platform": "Linux armv8l"}), &mut ctx, &session_id).await;
            let overridden = json!(["TestUA/2.0 (X11)", "2.0 (X11)", "de-DE", ["de-DE", "de-AT", "fr"], "Linux armv8l"]);
            assert_eq!(ctx.get_session_page_mut(&session_id).unwrap().evaluate(READ), overridden,
                "{domain}, same document");
            load_identity_page(&mut ctx, &session_id).await;
            assert_eq!(ctx.get_session_page_mut(&session_id).unwrap().evaluate(READ), overridden,
                "{domain}, after navigation");
            assert_eq!(ctx.get_session_page_mut(&session_id).unwrap()
                .evaluate("[Object.isFrozen(navigator.languages), Array.isArray(navigator.languages)]"),
                json!([true, true]));
            let client = ctx.get_session_page(&session_id).unwrap().http_client.clone();
            assert_eq!(client.user_agent.read().await.as_str(), "TestUA/2.0 (X11)");
            assert_eq!(client.accept_language.read().await.as_str(), "de-DE,de_AT;q=0.9,fr;q=0.8");

            // Only a user agent: languages and platform go back to the defaults.
            override_on(domain, json!({"userAgent": "OnlyUA/3.0"}), &mut ctx, &session_id).await;
            load_identity_page(&mut ctx, &session_id).await;
            assert_eq!(ctx.get_session_page_mut(&session_id).unwrap().evaluate(READ),
                json!(["OnlyUA/3.0", "3.0", before[2], before[3], default_platform]), "{domain}, user agent only");
            assert_eq!(client.accept_language.read().await.as_str(), "en-US,en;q=0.9");

            // An empty user agent restores the default one. It is not sent empty.
            override_on(domain, json!({"userAgent": "", "acceptLanguage": "fr-FR"}), &mut ctx, &session_id).await;
            load_identity_page(&mut ctx, &session_id).await;
            assert_eq!(ctx.get_session_page_mut(&session_id).unwrap().evaluate(READ),
                json!([default_agent, before[1], "fr-FR", ["fr-FR"], default_platform]), "{domain}, empty user agent");
            assert_eq!(client.user_agent.read().await.as_str(), default_agent.as_str().unwrap());
            assert_eq!(client.accept_language.read().await.as_str(), "fr-FR");
        }
    }

    // The override belongs to the context: its pages share a client, so they
    // must agree on what navigator says too. A frame reports what its page
    // reports, with an array of its own realm.
    #[tokio::test]
    async fn user_agent_override_reaches_frames_and_the_other_pages_of_the_context() {
        let mut ctx = CdpContext::new();
        let first = Some("first-session".to_string());
        let second = Some("second-session".to_string());
        let first_page = ctx.create_page();
        let second_page = ctx.create_page();
        ctx.sessions.insert(first.clone().unwrap(), first_page);
        ctx.sessions.insert(second.clone().unwrap(), second_page);
        load_identity_page(&mut ctx, &second).await;
        override_on("Emulation", json!({"userAgent": "TestUA/2.0", "acceptLanguage": "de-DE,de", "platform": "Linux armv8l"}),
            &mut ctx, &first).await;

        crate::domains::page::handle("navigate",
            &json!({"url": "data:text/html,<iframe srcdoc='<p>child</p>'></iframe>", "waitUntil": "load"}),
            &mut ctx, &first).await.expect("navigate");
        assert_eq!(ctx.get_session_page_mut(&first).unwrap().evaluate(
            "(() => { const child = frames[0]; return [child.navigator.userAgent, child.navigator.language, \
                child.navigator.languages.join('|'), child.navigator.platform, \
                child.navigator.languages instanceof child.Array, navigator.languages instanceof Array, \
                child.navigator.languages !== navigator.languages]; })()"),
            json!(["TestUA/2.0", "de-DE", "de-DE|de", "Linux armv8l", true, true, true]));

        // The other page already sends the new headers; its next document
        // reports the same identity.
        load_identity_page(&mut ctx, &second).await;
        assert_eq!(ctx.get_session_page_mut(&second).unwrap().evaluate(
            "[navigator.userAgent, navigator.languages.join('|'), navigator.platform]"),
            json!(["TestUA/2.0", "de-DE|de", "Linux armv8l"]));

        // A list with no language in it is no override.
        let before = ctx.get_session_page_mut(&second).unwrap().evaluate("navigator.language");
        assert_eq!(before, json!("de-DE"));
        override_on("Emulation", json!({"userAgent": "TestUA/2.0", "acceptLanguage": " , "}), &mut ctx, &first).await;
        assert_eq!(ctx.get_session_page_mut(&first).unwrap().evaluate("[navigator.language, navigator.languages.length > 0]"),
            json!(["en-US", true]));
    }

    #[tokio::test]
    async fn omitted_screen_metrics_clear_only_the_screen_override() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session_id = Some("screen-session".to_string());
        ctx.sessions.insert(session_id.clone().unwrap(), page_id);

        for params in [
            json!({
                "width": 1024,
                "height": 768,
                "deviceScaleFactor": 1,
                "mobile": false,
                "screenWidth": 1111,
                "screenHeight": 777
            }),
            json!({
                "width": 800,
                "height": 600,
                "deviceScaleFactor": 1,
                "mobile": false
            }),
        ] {
            handle("setDeviceMetricsOverride", &params, &mut ctx, &session_id)
                .await
                .unwrap();
        }

        let page = ctx.get_session_page_mut(&session_id).unwrap();
        assert_eq!(page.viewport, (800.0, 600.0));
        assert_eq!(
            page.evaluate(
                "return [innerWidth, innerHeight, screen.width !== 1111,\
                         screen.height !== 777];"
            ),
            json!([800, 600, true, true])
        );
    }

    #[tokio::test]
    async fn device_metrics_override_rejects_fractional_and_out_of_range_dimensions() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session_id = Some("viewport-session".to_string());
        ctx.sessions.insert(session_id.clone().unwrap(), page_id);
        for params in [
            json!({"width": 0.5, "height": 768, "deviceScaleFactor": 1, "mobile": false}),
            json!({"width": 10_000_001, "height": 768, "deviceScaleFactor": 1, "mobile": false}),
            json!({"width": -1, "height": 768, "deviceScaleFactor": 1, "mobile": false}),
        ] {
            assert!(
                handle("setDeviceMetricsOverride", &params, &mut ctx, &session_id)
                    .await
                    .is_err(),
                "must reject {params}"
            );
        }
    }

    #[tokio::test]
    async fn zero_dimensions_disable_size_override() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session_id = Some("zero-size-session".to_string());
        ctx.sessions.insert(session_id.clone().unwrap(), page_id);
        let page = ctx.get_session_page_mut(&session_id).unwrap();
        page.set_viewport((1111.0, 777.0));
        page.set_device_scale_factor(1.5);

        handle(
            "setDeviceMetricsOverride",
            &json!({
                "width": 0,
                "height": 0,
                "deviceScaleFactor": 0,
                "mobile": false
            }),
            &mut ctx,
            &session_id,
        )
        .await
        .expect("zero disables the overrides");

        let page = ctx.get_session_page_mut(&session_id).unwrap();
        assert_eq!(page.viewport, (1111.0, 777.0));
        assert_eq!(page.device_scale_factor, 1.5);
    }

    #[tokio::test]
    async fn repeated_overrides_keep_baseline_and_clear_restores_it() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session_id = Some("scale-session".to_string());
        ctx.sessions.insert(session_id.clone().unwrap(), page_id);
        let page = ctx.get_session_page_mut(&session_id).unwrap();
        page.set_viewport((1111.0, 777.0));
        page.set_device_scale_factor(1.5);
        let baseline_screen = page.evaluate(
            "return [screen.width, screen.height, screen.availWidth, screen.availHeight];",
        );

        handle(
            "setDeviceMetricsOverride",
            &json!({
                "width": 640,
                "height": 480,
                "deviceScaleFactor": 3,
                "mobile": false,
                "screenWidth": 900,
                "screenHeight": 700
            }),
            &mut ctx,
            &session_id,
        )
        .await
        .unwrap();
        assert_eq!(
            ctx.get_session_page(&session_id)
                .unwrap()
                .device_scale_factor,
            3.0
        );

        handle(
            "setDeviceMetricsOverride",
            &json!({
                "width": 0,
                "height": 333,
                "deviceScaleFactor": 0,
                "mobile": false
            }),
            &mut ctx,
            &session_id,
        )
        .await
        .expect("zero restores the corresponding baseline metric");
        let page = ctx.get_session_page(&session_id).unwrap();
        assert_eq!(page.viewport, (1111.0, 333.0));
        assert_eq!(page.device_scale_factor, 1.5);

        handle(
            "clearDeviceMetricsOverride",
            &json!({}),
            &mut ctx,
            &session_id,
        )
        .await
        .unwrap();
        let page = ctx.get_session_page_mut(&session_id).unwrap();
        assert_eq!(page.viewport, (1111.0, 777.0));
        assert_eq!(page.device_scale_factor, 1.5);
        assert_eq!(
            page.evaluate(
                "return [screen.width, screen.height, screen.availWidth, screen.availHeight];"
            ),
            baseline_screen
        );
    }

    #[tokio::test]
    async fn inactive_clear_is_a_no_op() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session_id = Some("inactive-clear-session".to_string());
        ctx.sessions.insert(session_id.clone().unwrap(), page_id);
        let page = ctx.get_session_page_mut(&session_id).unwrap();
        page.set_viewport((901.0, 607.0));
        page.set_device_scale_factor(1.25);

        handle(
            "clearDeviceMetricsOverride",
            &json!({}),
            &mut ctx,
            &session_id,
        )
        .await
        .unwrap();

        let page = ctx.get_session_page(&session_id).unwrap();
        assert_eq!(page.viewport, (901.0, 607.0));
        assert_eq!(page.device_scale_factor, 1.25);
    }

    #[tokio::test]
    async fn mobile_without_complete_screen_size_uses_effective_viewport() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session_id = Some("mobile-screen-session".to_string());
        ctx.sessions.insert(session_id.clone().unwrap(), page_id);

        for params in [
            json!({
                "width": 800,
                "height": 600,
                "deviceScaleFactor": 1,
                "mobile": true
            }),
            json!({
                "width": 700,
                "height": 500,
                "deviceScaleFactor": 1,
                "mobile": true,
                "screenWidth": 1000
            }),
        ] {
            handle("setDeviceMetricsOverride", &params, &mut ctx, &session_id)
                .await
                .unwrap();
        }

        let page = ctx.get_session_page_mut(&session_id).unwrap();
        assert_eq!(
            page.evaluate(
                "return [screen.width, screen.height, screen.availWidth, screen.availHeight];"
            ),
            json!([700, 500, 700, 500])
        );
    }

    #[tokio::test]
    async fn validates_mobile_and_each_optional_screen_dimension() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session_id = Some("validation-session".to_string());
        ctx.sessions.insert(session_id.clone().unwrap(), page_id);

        for params in [
            json!({"width": 800, "height": 600, "deviceScaleFactor": 1}),
            json!({"width": 800, "height": 600, "deviceScaleFactor": 1, "mobile": "false"}),
            json!({"width": 800, "height": 600, "deviceScaleFactor": 1, "mobile": false, "screenWidth": -1}),
            json!({"width": 800, "height": 600, "deviceScaleFactor": 1, "mobile": false, "screenHeight": 0.5}),
            json!({"width": 800, "height": 600, "deviceScaleFactor": 1, "mobile": false, "screenWidth": 10_000_001}),
        ] {
            assert!(
                handle("setDeviceMetricsOverride", &params, &mut ctx, &session_id)
                    .await
                    .is_err(),
                "must reject {params}"
            );
        }
    }

    #[test]
    fn default_background_color_matches_blink_defaults_rounding_and_clamping() {
        assert_eq!(default_background_color(&json!({})), Ok(None));
        assert_eq!(
            default_background_color(&json!({"color": {"r": 1, "g": 2, "b": 3}})),
            Ok(Some([1, 2, 3, 255]))
        );
        assert_eq!(
            default_background_color(&json!({
                "color": {"r": -20, "g": 400, "b": 30, "a": 16.0 / 255.0}
            })),
            Ok(Some([0, 255, 30, 16]))
        );
        assert_eq!(
            default_background_color(&json!({
                "color": {"r": 1, "g": 2, "b": 3, "a": 2}
            })),
            Ok(Some([1, 2, 3, 255]))
        );
        assert_eq!(
            default_background_color(&json!({
                "color": {"r": 1, "g": 2, "b": 3, "a": -1}
            })),
            Ok(Some([1, 2, 3, 0]))
        );
    }

    #[test]
    fn default_background_color_rejects_malformed_rgba() {
        for params in [
            json!({"color": null}),
            json!({"color": {"g": 2, "b": 3}}),
            json!({"color": {"r": 1.5, "g": 2, "b": 3}}),
            json!({"color": {"r": 1, "g": 2, "b": 3, "a": "opaque"}}),
        ] {
            assert!(
                default_background_color(&params).is_err(),
                "must reject {params}"
            );
        }
    }
}
