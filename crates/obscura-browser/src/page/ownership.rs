//! Transfer the target's Rust metadata while the old document stays on its
//! original thread until the provisional navigation commits or rolls back.

use super::{
    DomTree, FrameRealm, ObscuraJsRuntime, OriginStorage, Page, PendingFrameWork, WaitingJsRuntime,
};
use std::collections::VecDeque;
use std::mem::take;
use std::sync::Arc;

/// A single-use page shell. The compiler checks that every capture can cross
/// threads even though the Page constructed at the destination cannot.
pub struct NavigationSeed(Box<dyn FnOnce() -> Page + Send>);

/// Held by the previous owner. Drop on commit or restore on precommit failure.
/// As in Page, frame handles must be dropped before their isolate.
pub struct ParkedDocument {
    frames: Vec<FrameRealm>,
    js: Option<ObscuraJsRuntime>,
    dom: Option<DomTree>,
    pending_frame_work: VecDeque<PendingFrameWork>,
    suspended_started_script_ids: Vec<u32>,
    suspended_cdp_object_state: obscura_js::runtime::CdpObjectState,
    session_storage: Arc<OriginStorage>,
}

impl Page {
    /// Offer the pristine startup isolate to this navigation. Its final URL,
    /// proxy, timing and client are installed by the ordinary response path.
    #[doc(hidden)]
    pub fn offer_startup_runtime(&mut self, standby: &mut Option<Box<WaitingJsRuntime>>) -> bool {
        if self.navigation_standby.is_some() || self.intercept_enabled
            || self.http_client.active_requests() != 0
            || !self.url.as_ref().is_some_and(|url| url.as_str() == "about:blank")
            || self.with_dom(|_| ()).is_none()
            || self.js.as_ref().is_some_and(|js| !js.can_park_for_navigation())
        {
            return false;
        }
        self.navigation_standby = standby.take();
        self.navigation_standby.is_some()
    }

    /// A failed or cancelled navigation must not leave an unbound isolate
    /// available to a later command that did not pass the startup checks.
    #[doc(hidden)]
    pub fn discard_startup_runtime(&mut self) {
        self.navigation_standby = None;
    }

    /// Only call for a validated cross-document navigation. No page script or
    /// timer is run on the destination until the response has been accepted.
    pub fn park_for_navigation(mut self) -> (NavigationSeed, ParkedDocument) {
        self.sync_history_updates();
        self.retire_render_resources();
        let parked = ParkedDocument {
            frames: take(&mut self.frames),
            js: self.js.take(),
            dom: self.dom.take(),
            pending_frame_work: take(&mut self.pending_frame_work),
            suspended_started_script_ids: take(&mut self.suspended_started_script_ids),
            suspended_cdp_object_state: take(&mut self.suspended_cdp_object_state),
            session_storage: self.session_storage.clone(),
        };
        (self.into_navigation_seed(), parked)
    }

    /// Construct on the incoming owner. A standby, if supplied, was prepared
    /// on this same thread and has never been exposed to page code.
    pub fn from_navigation_seed(seed: NavigationSeed, standby: Option<WaitingJsRuntime>) -> Self {
        let mut page = (seed.0)();
        page.navigation_standby = standby.map(Box::new);
        page
    }

    /// Undo the transfer on failure before document replacement. An unbound
    /// runtime is destroyed here on its preparing thread, never sent back.
    pub fn return_uncommitted(self) -> NavigationSeed {
        assert!(
            self.js.is_none() && self.dom.is_none() && self.frames.is_empty(),
            "cannot return a page after installing a document"
        );
        self.into_navigation_seed()
    }

    /// Restore the exact old realm, including frame and object identities.
    pub fn restore_parked(seed: NavigationSeed, parked: ParkedDocument) -> Self {
        let mut page = (seed.0)();
        assert!(
            Arc::ptr_eq(&page.session_storage, &parked.session_storage),
            "cannot restore a document onto another target"
        );
        page.dom = parked.dom;
        page.frames = parked.frames;
        page.js = parked.js;
        page.pending_frame_work = parked.pending_frame_work;
        page.suspended_started_script_ids = parked.suspended_started_script_ids;
        page.suspended_cdp_object_state = parked.suspended_cdp_object_state;
        page
    }

    // Page has a Drop impl, so move owned buffers out with take. Only cheap
    // handles, settings and counters are cloned or copied. The exhaustive Page
    // literal forces a transfer decision for every future field.
    fn into_navigation_seed(mut self) -> NavigationSeed {
        let id = take(&mut self.id);
        let frame_id = take(&mut self.frame_id);
        let url = self.url.take();
        let lifecycle = self.lifecycle;
        let http_client = self.http_client.clone();
        let context = self.context.clone();
        let session_storage = self.session_storage.clone();
        let title = take(&mut self.title);
        let referrer = take(&mut self.referrer);
        let viewport = self.viewport;
        let screen_size_override = self.screen_size_override;
        let screen_metrics_emulated = self.screen_metrics_emulated;
        let locale_override = self.locale_override.take();
        let device_metrics_baseline = self.device_metrics_baseline;
        let device = self.device;
        let mobile_layout = self.mobile_layout;
        let wide_document = self.wide_document;
        let device_scale_factor = self.device_scale_factor;
        let default_background_color_override = self.default_background_color_override;
        let encoding = take(&mut self.encoding);
        let content_type = take(&mut self.content_type);
        let document_timeline_origin = self.document_timeline_origin;
        let navigation_timing = self.navigation_timing.clone();
        let pending_load_deadline = self.pending_load_deadline;
        let navigation_blocked = self.navigation_blocked;
        let navigation_timeout = self.navigation_timeout;
        let navigation_chain_limit = self.navigation_chain_limit;
        let history = take(&mut self.history);
        let history_index = self.history_index;
        let document_history_start = self.document_history_start;
        let pending_history_traversal = take(&mut self.pending_history_traversal);
        let network_events = take(&mut self.network_events);
        let response_bodies = take(&mut self.response_bodies);
        let response_body_order = take(&mut self.response_body_order);
        let network_event_counter = self.network_event_counter;
        let intercept_enabled = self.intercept_enabled;
        let intercept_block_patterns = take(&mut self.intercept_block_patterns);
        let blocked_url_patterns = take(&mut self.blocked_url_patterns);
        let intercept_tx = self.intercept_tx.take();
        let preload_scripts = take(&mut self.preload_scripts);
        let runtime_events_enabled = self.runtime_events_enabled.clone();
        let console_messages_enabled = self.console_messages_enabled.clone();
        let suspended_console_messages = take(&mut self.suspended_console_messages);
        let callbacks = self.callbacks.clone();
        let navigation_commit_notifier = self.navigation_commit_notifier.take();
        let perf_overlay = {
            let state = self
                .perf_overlay
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut next = crate::perf_overlay::PerfOverlayState::new(state.enabled, state.position);
            next.interactive_refs = state.interactive_refs;
            std::sync::Mutex::new(next)
        };
        #[cfg(feature = "stealth")]
        let stealth_client = self.stealth_client.take();

        NavigationSeed(Box::new(move || Page {
            id,
            frame_id,
            url,
            lifecycle,
            http_client,
            context,
            session_storage,
            title,
            referrer,
            viewport,
            screen_size_override,
            screen_metrics_emulated,
            locale_override,
            device_metrics_baseline,
            device,
            mobile_layout,
            wide_document,
            device_scale_factor,
            default_background_color_override,
            encoding,
            content_type,
            document_timeline_origin,
            navigation_timing,
            pending_load_deadline,
            navigation_blocked,
            navigation_timeout,
            navigation_chain_limit,
            history,
            history_index,
            document_history_start,
            pending_history_traversal,
            network_events,
            response_bodies,
            response_body_order,
            network_event_counter,
            intercept_enabled,
            intercept_block_patterns,
            blocked_url_patterns,
            intercept_tx,
            preload_scripts,
            runtime_events_enabled,
            console_messages_enabled,
            suspended_console_messages,
            callbacks,
            navigation_commit_notifier,
            perf_overlay,
            #[cfg(feature = "stealth")]
            stealth_client,
            dom: None,
            frames: Vec::new(),
            js: None,
            navigation_standby: None,
            pending_frame_work: VecDeque::new(),
            suspended_started_script_ids: Vec::new(),
            suspended_cdp_object_state: Default::default(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserContext;
    use serde_json::json;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn document(url: &str) -> Page {
        let context = BrowserContext::with_storage_and_network(
            "handoff".into(),
            None,
            false,
            None,
            None,
            true,
        );
        let mut page = Page::new("tab".into(), Arc::new(context));
        page.url = Some(url.parse().unwrap());
        page.dom = Some(obscura_dom::parse_html("<!doctype html><body>old</body>"));
        page.set_history(vec![url.into()], 0);
        page.set_viewport((834.0, 615.0));
        page.set_navigation_timeout(Duration::from_secs(8));
        page.init_js();
        page.evaluate_script(
            r#"
            globalThis.previous = document.body;
            Object.prototype.earlier = 7;
            sessionStorage.setItem('carry', 'same tab');
            history.pushState({saved: true}, '', '#saved');
        "#,
        )
        .unwrap();
        page
    }

    #[tokio::test(flavor = "current_thread")]
    async fn navigation_seed_failure_restores_live_objects_and_history() {
        let page = document("https://example.test/start");
        let generation = page
            .with_dom(DomTree::form_cache_generation_handle)
            .unwrap();
        let (seed, parked) = page.park_for_navigation();
        let seed = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let mut provisional =
                    Page::from_navigation_seed(seed, Some(WaitingJsRuntime::prepare()));
                assert!(provisional.with_dom(|_| ()).is_none());
                assert!(provisional.navigate("http://[").await.is_err());
                assert!(provisional.navigation_standby.is_some());
                provisional.return_uncommitted()
            })
        })
        .join()
        .unwrap();

        let mut page = Page::restore_parked(seed, parked);
        assert!(page.navigation_standby.is_none());
        assert!(Arc::ptr_eq(
            &generation,
            &page
                .with_dom(DomTree::form_cache_generation_handle)
                .unwrap()
        ));
        assert_eq!(page.url_string(), "https://example.test/start#saved");
        assert_eq!(page.history_index, 1);
        assert_eq!(
            page.evaluate("[previous === document.body, ({}).earlier, history.state.saved]"),
            json!([true, 7, true])
        );
    }

    async fn serve(listener: std::net::TcpListener) {
        let listener = tokio::net::TcpListener::from_std(listener).unwrap();
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = Vec::new();
            let mut chunk = [0; 1024];
            while !request.windows(4).any(|b| b == b"\r\n\r\n") && request.len() < 65536 {
                let n = stream.read(&mut chunk).await.unwrap();
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..n]);
            }
            let text = String::from_utf8_lossy(&request);
            let (status, content_type, body) = match text.split_whitespace().nth(1) {
                Some("/go") => ("302 Found\r\nLocation: /final/index.html", "text/html", ""),
                Some("/final/index.html") => ("200 OK", "text/html", "<!doctype html><script src='app.js'></script><body>new</body>"),
                Some("/final/app.js") => ("200 OK", "application/javascript",
                    "globalThis.result=[typeof previous,typeof ({}).earlier,carried,location.pathname,innerWidth];"),
                _ => ("404 Not Found", "text/plain", ""),
            };
            let response = format!("HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn navigation_seed_new_owner_binds_redirected_document_and_preloads() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let mut page = document(&format!("{origin}/old"));
        page.set_preload_scripts(vec![
            "globalThis.carried=sessionStorage.getItem('carry');".into()
        ]);
        let (seed, parked) = page.park_for_navigation();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(tokio::task::LocalSet::new().run_until(async move {
                let server = tokio::spawn(serve(listener));
                let mut page = Page::from_navigation_seed(seed, Some(WaitingJsRuntime::prepare()));
                page.navigate(&format!("{origin}/go")).await.unwrap();
                assert!(page.navigation_standby.is_none());
                assert_eq!(page.url_string(), format!("{origin}/final/index.html"));
                assert_eq!(
                    page.evaluate("result"),
                    json!([
                        "undefined",
                        "undefined",
                        "same tab",
                        "/final/index.html",
                        834
                    ])
                );
                assert_eq!(page.history.len(), 3);
                assert_eq!(page.history[1], format!("{origin}/old#saved"));
                assert_eq!(page.history_index, 2);
                assert_eq!(page.navigation_timeout(), Duration::from_secs(8));
                server.abort();
            }));
        })
        .join()
        .unwrap();
        drop(parked);
    }
}
