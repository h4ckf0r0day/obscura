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
            let orientation = if let Some(value) = params.get("screenOrientation") {
                let kind = match value["type"].as_str() {
                    Some("portraitPrimary") => "portrait-primary",
                    Some("portraitSecondary") => "portrait-secondary",
                    Some("landscapePrimary") => "landscape-primary",
                    Some("landscapeSecondary") => "landscape-secondary",
                    _ => return Err("Invalid screen orientation type".into()),
                };
                let angle = value["angle"].as_u64().filter(|n| *n < 360)
                    .ok_or("Invalid screen orientation angle")?;
                Some((kind, angle as u16))
            } else { None };
            let screen_size = match (screen_width, screen_height) {
                (Some(screen_width), Some(screen_height))
                    if screen_width > 0 && screen_height > 0 =>
                {
                    Some((screen_width as f32, screen_height as f32))
                }
                _ => None,
            };
            // A blank target stores metrics on Page until init_js applies
            // them. A live document still receives each update immediately.
            let page = ctx
                .get_session_page_mut_without_js(session_id)
                .ok_or("No page for session")?;
            if !page.has_js() && !page.url.as_ref().is_some_and(|url| url.as_str() == "about:blank") {
                page.resume_js();
            }
            page.apply_device_metrics_override(
                (width > 0).then_some(width as f32),
                (height > 0).then_some(height as f32),
                (device_scale_factor > 0.0).then_some(device_scale_factor as f32),
                screen_size,
                mobile,
            );
            page.set_screen_orientation(orientation);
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
        "setUserAgentOverride" => {
            let user_agent = params
                .get("userAgent")
                .and_then(Value::as_str)
                .ok_or("Emulation.setUserAgentOverride requires userAgent")?;
            let accept_language = params.get("acceptLanguage").and_then(Value::as_str);
            let http_client = ctx
                .get_session_page(session_id)
                .ok_or("No page for session")?
                .http_client
                .clone();
            if !user_agent.is_empty() {
                http_client.set_user_agent(user_agent).await;
                if let Some(js) = ctx
                    .get_session_page_mut(session_id)
                    .and_then(|page| page.js.as_mut())
                {
                    js.set_user_agent(user_agent);
                }
            }
            if let Some(accept_language) = accept_language {
                http_client.set_accept_language(accept_language).await;
            }
            Ok(json!({}))
        }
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
        "setTimezoneOverride" => {
            let timezone = params
                .get("timezoneId")
                .and_then(Value::as_str)
                .ok_or("Emulation.setTimezoneOverride requires timezoneId")?;
            let page = ctx
                .get_session_page_mut(session_id)
                .ok_or("No page for session")?;
            page.set_timezone_override((!timezone.is_empty()).then(|| timezone.to_string()))?;
            Ok(json!({}))
        }
        "setTouchEmulationEnabled" => {
            let enabled = params["enabled"].as_bool().ok_or("Expected boolean enabled")?;
            let points = match params.get("maxTouchPoints") {
                None => 1,
                Some(n) => n.as_u64().filter(|v| (1..=16).contains(v))
                    .ok_or("maxTouchPoints must be between 1 and 16")? as u8,
            };
            ctx.get_session_page_mut_without_js(session_id).ok_or("No page for session")?
                .set_touch_points(if enabled { points } else { 0 });
            Ok(json!({}))
        }
        _ => Ok(json!({})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn touch_emulation_survives_navigation_and_updates_live_media_queries() {
        let mut ctx = CdpContext::new();
        let id = ctx.create_page();
        let session = Some(format!("{id}-session"));
        ctx.sessions.insert(session.clone().unwrap(), id);
        let touch = "setTouchEmulationEnabled";
        handle(touch, &json!({"enabled":true}), &mut ctx, &session).await.unwrap();
        assert!(!ctx.get_session_page(&session).unwrap().has_js());
        for invalid in [json!({}), json!({"enabled":true, "maxTouchPoints":0})] {
            assert!(handle(touch, &invalid, &mut ctx, &session).await.is_err());
        }
        let page = ctx.get_session_page_mut(&session).unwrap();
        page.navigate("data:text/html,<style>div{width:16px}@media(pointer:fine){div{width:20px}}@media(pointer:coarse) and (hover:none){div{width:32px}}</style><div></div>").await.unwrap();
        let query = "return [navigator.maxTouchPoints,matchMedia('(pointer:coarse) and (any-hover:none)').matches];";
        assert_eq!(page.evaluate(query), json!([1,true]));
        assert_eq!(page.evaluate("return 'ontouchstart' in window && 'ontouchend' in document.body;"), json!(true));
        #[cfg(feature = "render")]
        assert_eq!(page.evaluate("return document.querySelector('div').offsetWidth;").as_f64(), Some(32.0));
        page.evaluate_script("window.q=matchMedia('(hover:hover)'); q.onchange=e=>window.changed=e.matches; void 0").unwrap();
        handle(touch, &json!({"enabled":false}), &mut ctx, &session).await.unwrap();
        let page = ctx.get_session_page_mut(&session).unwrap();
        page.js.as_mut().unwrap().run_event_loop_bounded(30).await.unwrap();
        assert_eq!(page.evaluate(query), json!([0,false]));
        assert_eq!(page.evaluate("return window.changed;"), json!(true));
        #[cfg(feature = "render")]
        assert_eq!(page.evaluate("return document.querySelector('div').offsetWidth;").as_f64(), Some(20.0));
    }

    #[tokio::test]
    async fn screen_rotation_and_resolution_reach_css_and_existing_frames() {
        let mut ctx = CdpContext::new();
        let id = ctx.create_page();
        let session = Some(format!("{id}-session"));
        ctx.sessions.insert(session.clone().unwrap(), id);
        let page = ctx.get_session_page_mut(&session).unwrap();
        page.navigate("data:text/html,<style>div{height:10px}@media(min-resolution:192dpi){div{height:25px}}</style><div></div>").await.unwrap();
        page.evaluate("window.child=document.body.appendChild(document.createElement('iframe')).contentWindow");
        let query = "return [window,child].map(w=>[w.screen.orientation.angle,w.matchMedia('(min-resolution:2dppx)').matches]);";
        let metrics = json!({"width":839,"height":412,"mobile":true,"deviceScaleFactor":2.625,
            "screenOrientation":{"type":"landscapePrimary","angle":90}});
        handle("setDeviceMetricsOverride", &metrics, &mut ctx, &session).await.unwrap();
        let page = ctx.get_session_page_mut(&session).unwrap();
        assert_eq!(page.evaluate(query), json!([[90,true],[90,true]]));
        #[cfg(feature = "render")]
        assert_eq!(page.evaluate("return document.querySelector('div').offsetHeight;").as_f64(), Some(25.0));
        handle("clearDeviceMetricsOverride", &json!({}), &mut ctx, &session).await.unwrap();
        let page = ctx.get_session_page_mut(&session).unwrap();
        assert_eq!(page.evaluate(query), json!([[0,false],[0,false]]));
        #[cfg(feature = "render")]
        assert_eq!(page.evaluate("return document.querySelector('div').offsetHeight;").as_f64(), Some(10.0));
    }

    #[tokio::test]
    async fn device_metrics_on_blank_target_apply_on_first_script() {
        let mut ctx = CdpContext::new();
        let id = ctx.create_page();
        let session = Some("metrics-session".to_string());
        ctx.sessions.insert(session.clone().unwrap(), id);
        let metrics = json!({"width":727,"height":466,"mobile":false,"deviceScaleFactor":2,
            "screenWidth":1000,"screenHeight":900,
            "screenOrientation":{"type":"landscapePrimary","angle":90}});
        handle("setDeviceMetricsOverride", &metrics, &mut ctx, &session).await.unwrap();
        assert!(!ctx.get_session_page(&session).unwrap().has_js());
        let page = ctx.get_session_page_mut(&session).unwrap();
        assert_eq!(page.evaluate("return [innerWidth,innerHeight,devicePixelRatio,screen.width,screen.orientation.angle];"),
            json!([727,466,2,1000,90]));
    }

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
            json!(["de-DE", ["de-DE", "de"]])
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
            json!(["de-DE", ["de-DE", "de"]])
        );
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

    #[tokio::test]
    async fn set_timezone_override_is_per_target_dst_aware_and_clearable() {
        let mut ctx = CdpContext::new();
        let p1 = ctx.create_page();
        let s1 = Some(format!("{p1}-session"));
        ctx.sessions.insert(s1.clone().unwrap(), p1);

        let p2 = ctx.create_page();
        let s2 = Some(format!("{p2}-session"));
        ctx.sessions.insert(s2.clone().unwrap(), p2);

        let probe = "(() => ({
            tz: Intl.DateTimeFormat().resolvedOptions().timeZone,
            winterOff: new Date('2026-01-15T12:00:00Z').getTimezoneOffset(),
            summerOff: new Date('2026-07-15T12:00:00Z').getTimezoneOffset(),
            winterHour: new Date('2026-01-15T12:00:00Z').getHours(),
            summerHour: new Date('2026-07-15T12:00:00Z').getHours(),
            constructedIso: new Date(2026, 0, 15, 7, 0, 0).toISOString(),
            str: new Date('2026-01-15T12:00:00Z').toString(),
            invalidStr: new Date(NaN).toString(),
            invalidOff: Number.isNaN(new Date(NaN).getTimezoneOffset()),
        }))()";

        let default_zone = ctx.get_session_page_mut(&s2).unwrap().evaluate("Intl.DateTimeFormat().resolvedOptions().timeZone");

        handle("setTimezoneOverride", &json!({"timezoneId": "America/New_York"}), &mut ctx, &s1)
            .await
            .unwrap();
        let v1 = ctx.get_session_page_mut(&s1).unwrap().evaluate(probe);
        assert_eq!(v1["tz"], json!("America/New_York"));
        assert_eq!(v1["winterOff"], json!(300));
        assert_eq!(v1["summerOff"], json!(240));
        assert_eq!(v1["winterHour"], json!(7));
        assert_eq!(v1["summerHour"], json!(8));
        assert_eq!(v1["constructedIso"], json!("2026-01-15T12:00:00.000Z"));
        assert!(v1["str"].as_str().unwrap().contains("GMT-0500"), "{v1}");
        assert_eq!(v1["invalidStr"], json!("Invalid Date"));
        assert_eq!(v1["invalidOff"], json!(true));

        // Second target must remain unaffected (per-target override).
        let v2 = ctx.get_session_page_mut(&s2).unwrap().evaluate("Intl.DateTimeFormat().resolvedOptions().timeZone");
        assert_eq!(v2, default_zone);

        // Invalid timezone returns an error and preserves the existing override.
        assert!(handle("setTimezoneOverride", &json!({"timezoneId": "Not/A_Real_Zone"}), &mut ctx, &s1).await.is_err());
        assert_eq!(
            ctx.get_session_page_mut(&s1).unwrap().evaluate("Intl.DateTimeFormat().resolvedOptions().timeZone"),
            json!("America/New_York")
        );

        // Missing timezoneId returns an error.
        assert!(handle("setTimezoneOverride", &json!({}), &mut ctx, &s1).await.is_err());

        // Switching to Asia/Tokyo updates both Intl and Date.
        handle("setTimezoneOverride", &json!({"timezoneId": "Asia/Tokyo"}), &mut ctx, &s1)
            .await
            .unwrap();
        let tokyo = ctx.get_session_page_mut(&s1).unwrap().evaluate(probe);
        assert_eq!(tokyo["tz"], json!("Asia/Tokyo"));
        assert_eq!(tokyo["winterOff"], json!(-540));
        assert_eq!(tokyo["winterHour"], json!(21));

        // Empty string clears the override back to the default zone.
        handle("setTimezoneOverride", &json!({"timezoneId": ""}), &mut ctx, &s1)
            .await
            .unwrap();
        assert_eq!(
            ctx.get_session_page_mut(&s1).unwrap().evaluate("Intl.DateTimeFormat().resolvedOptions().timeZone"),
            default_zone
        );
        let restored = ctx.get_session_page_mut(&s1).unwrap().evaluate("(() => ({
            dateCtor: new Date().constructor === Date,
            dtfCtor: Intl.DateTimeFormat.prototype.constructor === Intl.DateTimeFormat,
        }))()");
        assert_eq!(restored["dateCtor"], json!(true));
        assert_eq!(restored["dtfCtor"], json!(true));
    }

    #[tokio::test]
    async fn set_timezone_override_strings_subclasses_native_meta_frames_and_navigation() {
        let mut ctx = CdpContext::new();
        let p1 = ctx.create_page();
        let s1 = Some(format!("{p1}-session"));
        ctx.sessions.insert(s1.clone().unwrap(), p1);

        // Pre-existing iframe should also receive updates when override changes later.
        let _ = ctx.get_session_page_mut(&s1).unwrap().evaluate(
            "(() => { const f = document.createElement('iframe'); f.id = 'pre'; document.body.appendChild(f); return !!f.contentWindow; })()"
        );

        handle("setTimezoneOverride", &json!({"timezoneId": "America/New_York"}), &mut ctx, &s1)
            .await
            .unwrap();

        let checks = ctx.get_session_page_mut(&s1).unwrap().evaluate("(() => {
            class MyDate extends Date { hello() { return 'ok'; } }
            const md = new MyDate('2026-01-15T07:00:00');
            const rc = Reflect.construct(Date, [2026, 0, 15, 7, 0, 0], MyDate);
            const y50 = new Date('0050-01-15T07:00:00');
            const bce = new Date('-000044-03-15T12:00:00Z');
            const cacheCheck = new Date('2026-01-15T12:00:00Z');
            const beforeHours = cacheCheck.getHours();
            cacheCheck.setHours(9);
            const afterHours = cacheCheck.getHours();
            const post = document.createElement('iframe');
            post.id = 'post';
            document.body.appendChild(post);
            const preWin = document.getElementById('pre').contentWindow;
            const postWin = post.contentWindow;
            const dtfCtorTz = new (Intl.DateTimeFormat.prototype.constructor)().resolvedOptions().timeZone;
            const dateCtorIso = new (new Date().constructor)(2026, 0, 15, 7, 0, 0).toISOString();
            const dObj = { toString() { return '2026-01-15T07:00:00'; } };
            return {
                isoLocal: new Date('2026-01-15T07:00:00').toISOString(),
                legacyLocal: new Date('Jan 15, 2026 07:00:00').toISOString(),
                dateParseLocal: new Date(Date.parse('2026-01-15T07:00:00')).toISOString(),
                berlinGapLocal: new Date('2026-03-29T02:30:00').toISOString(),
                isoDateOnly: new Date('2026-01-15').toISOString(),
                isoZoned: new Date('2026-01-15T07:00:00Z').toISOString(),
                isoOffset: new Date('2026-01-15T07:00:00+02:00').toISOString(),
                objLocal: new Date(dObj).toISOString(),
                subclassInstance: md instanceof MyDate && md instanceof Date,
                subclassMethod: md.hello(),
                subclassIso: md.toISOString(),
                reflectInstance: rc instanceof MyDate,
                reflectIso: rc.toISOString(),
                dateCtorEq: new Date().constructor === Date,
                dateCtorIso,
                dtfCtorEq: Intl.DateTimeFormat.prototype.constructor === Intl.DateTimeFormat,
                dtfCtorTz,
                dateName: Date.name,
                dateLen: Date.length,
                dateToStr: Function.prototype.toString.call(Date),
                getHoursToStr: Function.prototype.toString.call(Date.prototype.getHours),
                setHoursLen: Date.prototype.setHours.length,
                setFullYearLen: Date.prototype.setFullYear.length,
                toLocaleLen: Date.prototype.toLocaleString.length,
                parseName: Date.parse.name,
                parseLen: Date.parse.length,
                parseToStr: Function.prototype.toString.call(Date.parse),
                dtfName: Intl.DateTimeFormat.name,
                dtfLen: Intl.DateTimeFormat.length,
                dtfToStr: Function.prototype.toString.call(Intl.DateTimeFormat),
                suppName: Intl.DateTimeFormat.supportedLocalesOf.name,
                suppLen: Intl.DateTimeFormat.supportedLocalesOf.length,
                hookType: typeof globalThis.__obscuraSetTimezoneOverride,
                hookInGlobal: '__obscuraSetTimezoneOverride' in globalThis,
                y50Year: y50.getUTCFullYear(),
                y50LocalYear: y50.getFullYear(),
                y50LocalHour: y50.getHours(),
                bceYear: bce.getFullYear(),
                bceMonth: bce.getMonth(),
                bceDay: bce.getDate(),
                bceHour: bce.getHours(),
                cacheCheck: [beforeHours, afterHours],
                preFrameTz: preWin.Intl.DateTimeFormat().resolvedOptions().timeZone,
                preFrameHour: new preWin.Date('2026-01-15T12:00:00Z').getHours(),
                postFrameTz: postWin.Intl.DateTimeFormat().resolvedOptions().timeZone,
                postFrameIso: new postWin.Date('2026-01-15T07:00:00').toISOString(),
            };
        })()");

        assert_eq!(checks["isoLocal"], json!("2026-01-15T12:00:00.000Z"));
        assert_eq!(checks["legacyLocal"], json!("2026-01-15T12:00:00.000Z"));
        assert_eq!(checks["dateParseLocal"], json!("2026-01-15T12:00:00.000Z"));
        assert_eq!(checks["berlinGapLocal"], json!("2026-03-29T06:30:00.000Z"));
        assert_eq!(checks["isoDateOnly"], json!("2026-01-15T00:00:00.000Z"));
        assert_eq!(checks["isoZoned"], json!("2026-01-15T07:00:00.000Z"));
        assert_eq!(checks["isoOffset"], json!("2026-01-15T05:00:00.000Z"));
        assert_eq!(checks["objLocal"], json!("2026-01-15T12:00:00.000Z"));
        assert_eq!(checks["subclassInstance"], json!(true));
        assert_eq!(checks["subclassMethod"], json!("ok"));
        assert_eq!(checks["subclassIso"], json!("2026-01-15T12:00:00.000Z"));
        assert_eq!(checks["reflectInstance"], json!(true));
        assert_eq!(checks["reflectIso"], json!("2026-01-15T12:00:00.000Z"));
        assert_eq!(checks["dateCtorEq"], json!(true));
        assert_eq!(checks["dateCtorIso"], json!("2026-01-15T12:00:00.000Z"));
        assert_eq!(checks["dtfCtorEq"], json!(true));
        assert_eq!(checks["dtfCtorTz"], json!("America/New_York"));
        assert_eq!(checks["dateName"], json!("Date"));
        assert_eq!(checks["dateLen"], json!(7));
        assert_eq!(checks["dateToStr"], json!("function Date() { [native code] }"));
        assert_eq!(checks["getHoursToStr"], json!("function getHours() { [native code] }"));
        assert_eq!(checks["setHoursLen"], json!(4));
        assert_eq!(checks["setFullYearLen"], json!(3));
        assert_eq!(checks["toLocaleLen"], json!(0));
        assert_eq!(checks["parseName"], json!("parse"));
        assert_eq!(checks["parseLen"], json!(1));
        assert_eq!(checks["parseToStr"], json!("function parse() { [native code] }"));
        assert_eq!(checks["dtfName"], json!("DateTimeFormat"));
        assert_eq!(checks["dtfLen"], json!(0));
        assert_eq!(checks["dtfToStr"], json!("function DateTimeFormat() { [native code] }"));
        assert_eq!(checks["suppName"], json!("supportedLocalesOf"));
        assert_eq!(checks["suppLen"], json!(1));
        assert_eq!(checks["hookType"], json!("undefined"));
        assert_eq!(checks["hookInGlobal"], json!(false));
        assert_eq!(checks["y50Year"], json!(50));
        assert_eq!(checks["y50LocalYear"], json!(50));
        assert_eq!(checks["y50LocalHour"], json!(7));
        assert_eq!(checks["bceYear"], json!(-44));
        assert_eq!(checks["bceMonth"], json!(2));
        assert_eq!(checks["bceDay"], json!(15));
        assert_eq!(checks["bceHour"], json!(7));
        assert_eq!(checks["cacheCheck"], json!([7, 9]));
        assert_eq!(checks["preFrameTz"], json!("America/New_York"));
        assert_eq!(checks["preFrameHour"], json!(7));
        assert_eq!(checks["postFrameTz"], json!("America/New_York"));
        assert_eq!(checks["postFrameIso"], json!("2026-01-15T12:00:00.000Z"));

        // Override must persist across navigation.
        ctx.get_session_page_mut(&s1)
            .unwrap()
            .navigate("data:text/html,<!doctype html><body>navigated</body>")
            .await
            .unwrap();
        let after_nav = ctx.get_session_page_mut(&s1).unwrap().evaluate("(() => ({
            tz: Intl.DateTimeFormat().resolvedOptions().timeZone,
            isoLocal: new Date('2026-01-15T07:00:00').toISOString(),
            dateCtorEq: new Date().constructor === Date,
            hookType: typeof globalThis.__obscuraSetTimezoneOverride,
        }))()");
        assert_eq!(after_nav["tz"], json!("America/New_York"));
        assert_eq!(after_nav["isoLocal"], json!("2026-01-15T12:00:00.000Z"));
        assert_eq!(after_nav["dateCtorEq"], json!(true));
        assert_eq!(after_nav["hookType"], json!("undefined"));
    }

    #[tokio::test]
    async fn set_timezone_override_rejects_without_js_runtime() {
        let context = std::sync::Arc::new(obscura_browser::BrowserContext::with_storage_and_network(
            "tz-no-js".into(),
            None,
            false,
            None,
            None,
            true,
        ));
        let mut page = obscura_browser::Page::new("tz-no-js".into(), context);
        assert!(page.set_timezone_override(Some("Not/A_Real_Zone".into())).is_err());
        assert!(page.set_timezone_override(Some("America/New_York".into())).is_err());
        assert!(page.set_timezone_override(Some("".into())).is_ok());
        assert!(page.set_timezone_override(None).is_ok());
    }
}
