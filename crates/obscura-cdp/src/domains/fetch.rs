use std::collections::HashMap;

use serde_json::{json, Value};

use crate::dispatch::CdpContext;

pub struct PausedRequest {
    pub request_id: String,
    pub url: String,
    pub method: String,
    pub headers: HashMap<String, String>,
    pub resource_type: String,
    pub resolver: tokio::sync::oneshot::Sender<FetchResolution>,
}

pub enum FetchResolution {
    Continue {
        url: Option<String>,
        method: Option<String>,
        headers: Option<HashMap<String, String>>,
        post_data: Option<Vec<u8>>,
    },
    Fulfill {
        status: u16,
        headers: Vec<(String, String)>,
        body: String,
    },
    Fail {
        reason: String,
    },
}

#[derive(Clone)]
struct FetchSubscription {
    page_id: String,
    session_id: Option<String>,
    patterns: Vec<(String, Option<String>)>,
}

pub(crate) struct FetchSubscriptionSnapshot {
    subscriptions: Vec<FetchSubscription>,
    configured: bool,
}

fn matching_subscribers(subscriptions: &[FetchSubscription], configured: bool,
    page_id: &str, url: &str, resource_type: &str) -> Option<Vec<Option<String>>> {
    if !configured { return None; }
    Some(subscriptions.iter().rev().filter(|subscription|
        subscription.page_id == page_id && subscription.patterns.iter().any(|(pattern, kind)|
            kind.as_deref().is_none_or(|kind| kind == resource_type)
                && obscura_browser::url_matches_cdp_pattern(pattern, url)))
        .map(|subscription| subscription.session_id.clone()).collect())
}

impl FetchSubscriptionSnapshot {
    pub(crate) fn subscribers(&self, page_id: &str, url: &str, resource_type: &str) -> Option<Vec<Option<String>>> {
        matching_subscribers(&self.subscriptions, self.configured, page_id, url, resource_type)
    }

    pub(crate) fn remove_session(&mut self, session_id: &Option<String>) {
        self.subscriptions.retain(|subscription| &subscription.session_id != session_id);
    }
}

pub struct FetchInterceptState {
    pub enabled: bool,
    pub patterns: Vec<String>,
    pub paused: HashMap<String, PausedRequest>,
    request_counter: u64,
    subscriptions: Vec<FetchSubscription>,
    configured: bool,
}

impl FetchInterceptState {
    pub fn new() -> Self {
        FetchInterceptState {
            enabled: false,
            patterns: Vec::new(),
            paused: HashMap::new(),
            request_counter: 0,
            subscriptions: Vec::new(),
            configured: false,
        }
    }

    pub(crate) fn subscribers(&self, page_id: &str, url: &str, resource_type: &str) -> Option<Vec<Option<String>>> {
        matching_subscribers(&self.subscriptions, self.configured, page_id, url, resource_type)
    }

    pub(crate) fn subscription_snapshot(&self) -> FetchSubscriptionSnapshot {
        FetchSubscriptionSnapshot { subscriptions: self.subscriptions.clone(), configured: self.configured }
    }

    pub(crate) fn remove_session(&mut self, session_id: &Option<String>) {
        self.subscriptions.retain(|subscription| &subscription.session_id != session_id);
        self.enabled = !self.subscriptions.is_empty();
        self.patterns = self.subscriptions.iter().flat_map(|subscription|
            subscription.patterns.iter().map(|(pattern, _)| pattern.clone())).collect();
    }

    pub(crate) fn sync_page(&self, page: &mut obscura_browser::Page) {
        if !self.configured { return; }
        page.intercept_block_patterns = self.subscriptions.iter()
            .filter(|subscription| subscription.page_id == page.id)
            .flat_map(|subscription| subscription.patterns.iter().map(|(pattern, _)| pattern.clone())).collect();
        page.enable_intercept(!page.intercept_block_patterns.is_empty());
    }

    pub fn next_request_id(&mut self) -> String {
        self.request_counter += 1;
        format!("interception-{}", self.request_counter)
    }
}

pub async fn handle(
    method: &str,
    params: &Value,
    ctx: &mut CdpContext,
    session_id: &Option<String>,
) -> Result<Value, String> {
    match method {
        "enable" => {
            let page_id = session_id.as_ref().and_then(|session| ctx.sessions.get(session))
                .cloned().ok_or("No page")?;
            let patterns = params.get("patterns").and_then(Value::as_array)
                .filter(|patterns| !patterns.is_empty())
                .map(|patterns| patterns.iter().map(|pattern| (
                    pattern.get("urlPattern").and_then(Value::as_str).unwrap_or("*").to_string(),
                    pattern.get("resourceType").and_then(Value::as_str).map(str::to_string),
                )).collect()).unwrap_or_else(|| vec![("*".to_string(), None)]);
            ctx.fetch_intercept.configured = true;
            ctx.fetch_intercept.remove_session(session_id);
            ctx.fetch_intercept.subscriptions.push(FetchSubscription { page_id: page_id.clone(), session_id: session_id.clone(), patterns });
            ctx.fetch_intercept.enabled = true;
            ctx.fetch_intercept.patterns = ctx.fetch_intercept.subscriptions.iter().flat_map(|subscription|
                subscription.patterns.iter().map(|(pattern, _)| pattern.clone())).collect();
            if let Some(page) = ctx.pages.iter_mut().find(|page| page.id == page_id) {
                if let Some(tx) = &ctx.intercept_tx { page.set_intercept_tx(tx.clone()); }
                ctx.fetch_intercept.sync_page(page);
            }
            Ok(json!({}))
        }
        "disable" => {
            ctx.fetch_intercept.remove_session(session_id);
            if let Some(page_id) = session_id.as_ref().and_then(|session| ctx.sessions.get(session)) {
                if let Some(page) = ctx.pages.iter_mut().find(|page| &page.id == page_id) {
                    ctx.fetch_intercept.sync_page(page);
                }
            }
            let paused: Vec<_> = ctx.fetch_intercept.paused.drain().collect();
            for (_, req) in paused {
                let _ = req.resolver.send(FetchResolution::Continue {
                    url: None, method: None, headers: None, post_data: None,
                });
            }
            Ok(json!({}))
        }
        "continueRequest" => {
            let request_id = params
                .get("requestId")
                .and_then(|v| v.as_str())
                .ok_or("requestId required")?;

            let post_data = crate::server::decode_optional_binary(
                params, "postData", "continueRequest postData",
            )?;

            if let Some(paused) = ctx.fetch_intercept.paused.remove(request_id) {
                let _ = paused.resolver.send(FetchResolution::Continue {
                    url: params
                        .get("url")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string()),
                    method: params
                        .get("method")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string()),
                    // Honor client header overrides (route.continue({ headers }))
                    // — parity with server.rs handle_fetch_resolution (#919).
                    headers: crate::server::parse_cdp_headers(params),
                    post_data,
                });
            }
            Ok(json!({}))
        }
        "fulfillRequest" => {
            let request_id = params
                .get("requestId")
                .and_then(|v| v.as_str())
                .ok_or("requestId required")?;

            let status = params
                .get("responseCode")
                .and_then(|v| v.as_u64())
                .unwrap_or(200) as u16;
            let headers: HashMap<String, String> = params
                .get("responseHeaders")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|h| {
                            let name = h.get("name")?.as_str()?.to_string();
                            let value = h.get("value")?.as_str()?.to_string();
                            Some((name, value))
                        })
                        .collect()
                })
                .unwrap_or_default();
            // The CDP fulfillRequest body is base64-encoded; decode it — parity
            // with server.rs handle_fetch_resolution (#919). (Binary-safe body
            // transport across the JS boundary remains tracked in #912.)
            let body =
                crate::server::decode_base64(params.get("body").and_then(|v| v.as_str()).unwrap_or(""));

            if let Some(paused) = ctx.fetch_intercept.paused.remove(request_id) {
                let _ = paused.resolver.send(FetchResolution::Fulfill {
                    status,
                    headers: headers.into_iter().collect(),
                    body,
                });
            }
            Ok(json!({}))
        }
        "failRequest" => {
            let request_id = params
                .get("requestId")
                .and_then(|v| v.as_str())
                .ok_or("requestId required")?;

            let reason = params
                .get("errorReason")
                .and_then(|v| v.as_str())
                .unwrap_or("Failed")
                .to_string();

            if let Some(paused) = ctx.fetch_intercept.paused.remove(request_id) {
                let _ = paused.resolver.send(FetchResolution::Fail { reason });
            }
            Ok(json!({}))
        }
        "getResponseBody" => {
            let request_id = params
                .get("requestId")
                .and_then(|v| v.as_str())
                .ok_or("Fetch.getResponseBody requires requestId")?;

            let body = if let Some(page) = ctx.get_session_page(session_id) {
                page.get_response_body_for_cdp(request_id)
            } else {
                ctx.pages.iter().find_map(|page| page.get_response_body_for_cdp(request_id))
            };

            match body {
                Some(body) => Ok(json!({
                    "body": body.body,
                    "base64Encoded": body.base64_encoded,
                })),
                None => Err(format!("Fetch.getResponseBody: no cached body for {request_id}")),
            }
        }
        "takeResponseBodyAsStream" => {
            // Hand the client a streaming handle for a large response body so it
            // can pull it in chunks via IO.read and free it with IO.close,
            // instead of receiving one giant base64 blob (issue #360). The body
            // is moved out of the page cache into the stream, so it is held once
            // and released on close. Requires the body to have been cached
            // (raise OBSCURA_NETWORK_BODY_BUFFER_BYTES for large downloads).
            let request_id = params
                .get("requestId")
                .and_then(|v| v.as_str())
                .ok_or("Fetch.takeResponseBodyAsStream requires requestId")?;

            let bytes = {
                let page = ctx.get_session_page_mut(session_id).ok_or("No page")?;
                page.take_response_body_raw(request_id)
            }
            .or_else(|| {
                ctx.pages
                    .iter_mut()
                    .find_map(|p| p.take_response_body_raw(request_id))
            })
            .ok_or_else(|| {
                format!("Fetch.takeResponseBodyAsStream: no cached body for {request_id}")
            })?;

            let handle = ctx
                .io_streams
                .insert(bytes)
                .map_err(|error| format!("Fetch.takeResponseBodyAsStream: {error}"))?;
            Ok(json!({ "stream": handle }))
        }
        _ => Err(format!("Unknown Fetch method: {}", method)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::CdpContext;
    use serde_json::json;
    use std::collections::HashMap;

    fn pause(ctx: &mut CdpContext, id: &str) -> tokio::sync::oneshot::Receiver<FetchResolution> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        ctx.fetch_intercept.paused.insert(
            id.to_string(),
            PausedRequest {
                request_id: id.to_string(),
                url: "https://example.test/".to_string(),
                method: "GET".to_string(),
                headers: HashMap::new(),
                resource_type: "Fetch".to_string(),
                resolver: tx,
            },
        );
        rx
    }

    // Parity with server.rs handle_fetch_resolution: continueRequest must
    // forward the client's header overrides (route.continue({ headers })), not
    // drop them. See #919.
    #[tokio::test]
    async fn continue_request_forwards_header_overrides() {
        let mut ctx = CdpContext::new();
        let rx = pause(&mut ctx, "req-1");
        handle(
            "continueRequest",
            &json!({ "requestId": "req-1", "headers": [{ "name": "X-Test", "value": "42" }] }),
            &mut ctx,
            &None,
        )
        .await
        .expect("continueRequest should succeed");

        match rx.await.expect("resolver should fire") {
            FetchResolution::Continue { headers, .. } => {
                let mut expected = HashMap::new();
                expected.insert("X-Test".to_string(), "42".to_string());
                assert_eq!(headers, Some(expected), "continue must forward header overrides");
            }
            _ => panic!("expected FetchResolution::Continue"),
        }
    }

    #[tokio::test]
    async fn continue_request_decodes_binary_post_data_and_preserves_invalid_pause() {
        let mut ctx = CdpContext::new();
        let mut rx = pause(&mut ctx, "binary");
        assert!(handle("continueRequest", &json!({"requestId": "binary", "postData": 42}),
            &mut ctx, &None).await.is_err());
        assert!(matches!(rx.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Empty)));
        handle("continueRequest", &json!({"requestId": "binary", "postData": "AID/EMMo"}),
            &mut ctx, &None).await.unwrap();
        match rx.await.unwrap() {
            FetchResolution::Continue { post_data: Some(body), .. } => {
                assert_eq!(serde_json::to_value(body).unwrap(), json!([0, 128, 255, 16, 195, 40]));
            }
            _ => panic!("expected binary Continue"),
        }
    }

    // Parity with server.rs: the fulfillRequest body is base64-encoded per CDP
    // and must be decoded, not passed through as raw base64 text. See #919/#912.
    #[tokio::test]
    async fn fulfill_request_base64_decodes_body() {
        let mut ctx = CdpContext::new();
        let rx = pause(&mut ctx, "req-2");
        handle(
            "fulfillRequest",
            &json!({ "requestId": "req-2", "responseCode": 200, "body": "SGVsbG8=" }),
            &mut ctx,
            &None,
        )
        .await
        .expect("fulfillRequest should succeed");

        match rx.await.expect("resolver should fire") {
            FetchResolution::Fulfill { body, .. } => {
                assert_eq!(body, "Hello", "fulfill body must be base64-decoded");
            }
            _ => panic!("expected FetchResolution::Fulfill"),
        }
    }
}
