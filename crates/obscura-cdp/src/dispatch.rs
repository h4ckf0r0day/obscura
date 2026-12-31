use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use obscura_browser::{BrowserContext, Page};
use obscura_js::ops::InterceptedRequest;
use serde_json::json;

use crate::domains;
use crate::domains::fetch::FetchInterceptState;
use crate::types::{CdpEvent, CdpRequest, CdpResponse};

pub(crate) const LIFECYCLE_PHASES: [&str; 5] = [
    "commit", "DOMContentLoaded", "load", "networkAlmostIdle", "networkIdle",
];

#[cfg(feature = "render")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ScreencastFormat {
    Png,
    Jpeg,
}

#[cfg(feature = "render")]
#[derive(Clone, Debug)]
pub(crate) struct ScreencastState {
    pub format: ScreencastFormat,
    pub quality: u8,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    pub every_nth_frame: u32,
    pub command_frame_counter: u64,
    pub session_id: i64,
    pub frames_in_flight: u8,
    /// Last connected-document generation observed by the frame producer.
    /// The autonomous pump uses this as a cheap compositor-damage signal, so
    /// an idle screencast does not continuously rasterize identical frames.
    pub observed_activity_generation: u64,
    /// A changed generation remains pending across sampling skips and
    /// acknowledgement backpressure. Once capacity returns, the newest page
    /// state is captured instead of losing the change.
    pub autonomous_frame_pending: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct ExecutionContextRecord {
    pub id: i64,
    pub unique_id: String,
    pub page_id: String,
    pub frame_id: String,
    pub origin: String,
    pub world_name: String,
    pub is_default: bool,
}

pub(crate) type InterruptRoutes = Arc<std::sync::Mutex<HashMap<String, String>>>;

#[derive(Clone, Debug)]
pub(crate) struct AutoAttachEntry {
    pub target_type: Option<String>,
    pub exclude: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct AutoAttachSubscription {
    pub filter: Option<Vec<AutoAttachEntry>>,
    pub attached_pages: HashMap<String, String>,
}

impl AutoAttachSubscription {
    pub(crate) fn matches(&self, target_type: &str) -> bool {
        let Some(entries) = &self.filter else {
            return true;
        };
        for entry in entries {
            if entry.target_type.as_deref().is_none_or(|t| t == target_type) {
                return !entry.exclude;
            }
        }
        false
    }

    /// Obscura models tabs directly as `page` targets with no separate `tab`
    /// target layer. Clients such as Puppeteer subscribe at browser level with
    /// `filter: [{type: "page", exclude: true}, {}]` expecting `tab` targets
    /// to carry pages, so admit a page whenever the filter admits `page` or
    /// `tab`.
    pub(crate) fn matches_page(&self) -> bool {
        self.matches("page") || self.matches("tab")
    }
}

/// A live connection owns thread-local pages. During a navigation handoff,
/// the same protocol state can instead carry transfer-safe page seeds.
pub struct CdpContext<P = Page> {
    pub pages: Vec<P>,
    pub sessions: HashMap<String, String>, // session_id -> page_id
    pub(crate) auto_attach: HashMap<Option<String>, AutoAttachSubscription>,
    pub(crate) interrupt_routes: InterruptRoutes,
    /// Current document loader per page. Navigation events and later
    /// script-initiated Network events must share this id; inventing a loader
    /// for each fetch breaks DevTools request grouping.
    pub current_loader_ids: HashMap<String, String>,
    /// Pages whose initial navigation event sequence has been emitted. A page
    /// is created already loaded (about:blank), but Chrome emits that load's
    /// events when the client attaches; Page.enable emits them once per page
    /// so clients waiting on the initial load (chromiumoxide, #833) unblock.
    pub nav_events_emitted: std::collections::HashSet<String>,
    /// Child frame ids already reported to the client, per page, so each frame
    /// is announced once and a frame that goes away can be retracted.
    pub announced_frames: HashMap<String, Vec<String>>,
    pub pending_events: Vec<CdpEvent>,
    pub(crate) dom_sessions: HashMap<Option<String>, domains::dom::DomSession>,
    pub(crate) dom_documents: HashMap<Option<String>, domains::dom::DomDocument>,
    pub(crate) pressed_mouse_frames: HashMap<String, u32>,
    pub(crate) hovered_mouse_frames: HashMap<String, Vec<u32>>,
    pub(crate) pending_beforeunload_close: HashMap<String, Option<String>>,
    #[cfg(feature = "render")]
    pub(crate) screencasts: HashMap<String, ScreencastState>,
    #[cfg(feature = "render")]
    next_screencast_session_id: i64,
    pub default_context: Arc<BrowserContext>,
    pub browser_contexts: HashMap<String, Arc<BrowserContext>>,
    page_counter: u32,
    browser_context_counter: u32,
    target_session_counter: u64,
    pub preload_scripts: Vec<(String, String)>, // (identifier, source)
    pub(crate) preload_script_pages: HashMap<String, String>,
    pub preload_counter: u32,
    // Which sessions asked for each `Runtime.addBinding` name. A binding is a
    // session-scoped subscription in CDP, and a client discards any event whose
    // sessionId is not one it holds, so the call has to go back to the session
    // that registered the name rather than to whichever session of the page
    // happens to come first out of a HashMap.
    pub binding_sessions: HashMap<String, Vec<String>>, // binding name -> session ids
    /// Sessions that called Runtime.enable. Console and exception events are
    /// page-scoped but only delivered to these subscribers.
    pub runtime_enabled_sessions: HashSet<String>,
    /// Page.setLifecycleEventsEnabled subscriptions, independent of Runtime.
    pub(crate) lifecycle_enabled_sessions: HashSet<String>,
    /// Reached phases of the current main-frame document, retained for late
    /// subscribers even when no session was listening at completion time.
    pub(crate) lifecycle_timestamps: HashMap<String, [Option<f64>; 5]>,
    pub(crate) pending_load_sessions: HashMap<String, Option<String>>,
    // Legacy direct-embedder configuration. Protocol-created worlds live only
    // in `page_isolated_worlds`, so this vector does not grow with page churn.
    pub isolated_worlds: Vec<String>,
    // Set of allocated executionContextIds. An id is routable for an attached
    // session only when `execution_contexts` also records the owning page.
    //
    // Runtime.evaluate / Runtime.callFunctionOn consult this set to reject
    // requests targeting an unknown context — matching real Chrome's
    // "Cannot find context with specified id" CDP error and unblocking the
    // Playwright locator path described in issue #51.
    pub valid_context_ids: HashSet<i64>,
    // Monotonic counter for isolated-world execution context ids. Issue #192:
    // both `Page.createIsolatedWorld` and `do_navigate` used to hardcode id
    // 100, so re-creating a context (e.g. Playwright opening a second page or
    // re-navigating) silently emitted the same id twice and the client's
    // bookkeeping diverged from the server's. Each fresh isolated context now
    // claims and increments from this counter so the ids real Chrome would
    // emit (incrementing, never reused) are mirrored.
    pub next_isolated_context_id: i64,
    next_default_context_id: i64,
    execution_contexts: HashMap<i64, ExecutionContextRecord>,
    page_contexts: HashMap<String, Vec<i64>>,
    page_isolated_worlds: HashMap<String, Vec<String>>,
    pub fetch_intercept: FetchInterceptState,
    pub intercept_tx: Option<tokio::sync::mpsc::UnboundedSender<InterceptedRequest>>,
    // Open IO streams for Fetch.takeResponseBodyAsStream. Each holds a response
    // body taken out of the page cache so a large download is streamed
    // chunk-by-chunk via IO.read and freed on IO.close (issue #360). The store
    // caps how many bodies (and how many bytes) can be held at once, evicting
    // the oldest, so an abandoned or disconnected stream cannot leak unbounded.
    pub io_streams: crate::domains::io::IoStreamStore,
    /// Serializes V8 work within THIS connection. With the thread-per-connection
    /// server (#430) each connection runs on its own OS thread, so isolates never
    /// collide across connections; this per-connection lock keeps a connection's
    /// own nav task and command dispatch from interleaving two of its pages'
    /// isolates on that one thread. It is deliberately per-connection, not a
    /// process-wide lock, so connections run in parallel (measured ~2x at
    /// concurrency 2, ~3x at 4) instead of serializing all V8 on one mutex.
    pub v8_lock: Arc<tokio::sync::Mutex<()>>,
}

impl<P> CdpContext<P> {
    /// Change only the page representation. Preserve session routing, pending
    /// events, document identifiers and counters across owner changes.
    pub(crate) fn map_pages<Q>(self, mut f: impl FnMut(P) -> Q) -> CdpContext<Q> {
        CdpContext {
            pages: self.pages.into_iter().map(&mut f).collect(),
            sessions: self.sessions,
            auto_attach: self.auto_attach,
            interrupt_routes: self.interrupt_routes,
            current_loader_ids: self.current_loader_ids,
            nav_events_emitted: self.nav_events_emitted,
            announced_frames: self.announced_frames,
            pending_events: self.pending_events,
            dom_sessions: self.dom_sessions,
            dom_documents: self.dom_documents,
            pressed_mouse_frames: self.pressed_mouse_frames,
            hovered_mouse_frames: self.hovered_mouse_frames,
            pending_beforeunload_close: self.pending_beforeunload_close,
            #[cfg(feature = "render")]
            screencasts: self.screencasts,
            #[cfg(feature = "render")]
            next_screencast_session_id: self.next_screencast_session_id,
            default_context: self.default_context,
            browser_contexts: self.browser_contexts,
            page_counter: self.page_counter,
            browser_context_counter: self.browser_context_counter,
            target_session_counter: self.target_session_counter,
            preload_scripts: self.preload_scripts,
            preload_script_pages: self.preload_script_pages,
            preload_counter: self.preload_counter,
            binding_sessions: self.binding_sessions,
            runtime_enabled_sessions: self.runtime_enabled_sessions,
            lifecycle_enabled_sessions: self.lifecycle_enabled_sessions,
            lifecycle_timestamps: self.lifecycle_timestamps,
            pending_load_sessions: self.pending_load_sessions,
            isolated_worlds: self.isolated_worlds,
            valid_context_ids: self.valid_context_ids,
            next_isolated_context_id: self.next_isolated_context_id,
            next_default_context_id: self.next_default_context_id,
            execution_contexts: self.execution_contexts,
            page_contexts: self.page_contexts,
            page_isolated_worlds: self.page_isolated_worlds,
            fetch_intercept: self.fetch_intercept,
            intercept_tx: self.intercept_tx,
            io_streams: self.io_streams,
            v8_lock: self.v8_lock,
        }
    }
}

impl CdpContext {
    pub fn new() -> Self {
        Self::new_with_options(None, false)
    }

    pub fn new_with_proxy(proxy: Option<String>) -> Self {
        Self::new_with_options(proxy, false)
    }

    pub fn new_with_options(proxy: Option<String>, stealth: bool) -> Self {
        Self::new_with_full_options(proxy, stealth, None)
    }

    pub fn new_with_full_options(
        proxy: Option<String>,
        stealth: bool,
        user_agent: Option<String>,
    ) -> Self {
        Self::new_with_security(proxy, stealth, user_agent, false)
    }

    pub fn new_with_storage(
        proxy: Option<String>,
        stealth: bool,
        user_agent: Option<String>,
        storage_dir: Option<std::path::PathBuf>,
    ) -> Self {
        Self::_new_inner(proxy, stealth, user_agent, storage_dir, false, false)
    }

    pub fn new_with_security(
        proxy: Option<String>,
        stealth: bool,
        user_agent: Option<String>,
        allow_file_access: bool,
    ) -> Self {
        Self::_new_inner(proxy, stealth, user_agent, None, allow_file_access, false)
    }

    /// Build a CDP context around an already-constructed default browser
    /// context. The server passes a fresh isolated context per WebSocket; tests
    /// and embedders may construct their own.
    pub fn new_with_shared_context(default_context: Arc<BrowserContext>) -> Self {
        let valid_context_ids = HashSet::new();
        CdpContext {
            pages: Vec::new(),
            sessions: HashMap::new(),
            auto_attach: HashMap::new(),
            interrupt_routes: Default::default(),
            current_loader_ids: HashMap::new(),
            nav_events_emitted: std::collections::HashSet::new(),
            announced_frames: HashMap::new(),
            pending_events: Vec::new(),
            dom_sessions: HashMap::new(),
            dom_documents: HashMap::new(),
            pressed_mouse_frames: HashMap::new(),
            hovered_mouse_frames: HashMap::new(),
            pending_beforeunload_close: HashMap::new(),
            #[cfg(feature = "render")]
            screencasts: HashMap::new(),
            #[cfg(feature = "render")]
            next_screencast_session_id: 0,
            default_context,
            browser_contexts: HashMap::new(),
            page_counter: 0,
            browser_context_counter: 0,
            target_session_counter: 0,
            preload_scripts: Vec::new(),
            preload_script_pages: HashMap::new(),
            binding_sessions: HashMap::new(),
            runtime_enabled_sessions: HashSet::new(),
            lifecycle_enabled_sessions: HashSet::new(),
            lifecycle_timestamps: HashMap::new(),
            pending_load_sessions: HashMap::new(),
            preload_counter: 0,
            fetch_intercept: FetchInterceptState::new(),
            intercept_tx: None,
            isolated_worlds: Vec::new(),
            valid_context_ids,
            next_isolated_context_id: 100,
            next_default_context_id: 1,
            execution_contexts: HashMap::new(),
            page_contexts: HashMap::new(),
            page_isolated_worlds: HashMap::new(),
            io_streams: crate::domains::io::IoStreamStore::default(),
            v8_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    fn _new_inner(
        proxy: Option<String>,
        stealth: bool,
        user_agent: Option<String>,
        storage_dir: Option<std::path::PathBuf>,
        allow_file_access: bool,
        allow_private_network: bool,
    ) -> Self {
        let mut ctx = BrowserContext::with_storage_and_network(
            "default".to_string(),
            proxy,
            stealth,
            user_agent,
            storage_dir,
            allow_private_network,
        );
        ctx.set_allow_file_access(allow_file_access);
        Self::new_with_shared_context(Arc::new(ctx))
    }

    /// Claim the next isolated-world execution context id and register it as
    /// valid for `Runtime.evaluate`/`callFunctionOn`. Issue #192.
    pub fn next_isolated_context(&mut self) -> i64 {
        while self.valid_context_ids.contains(&self.next_isolated_context_id)
            || self.execution_contexts.contains_key(&self.next_isolated_context_id)
        {
            self.next_isolated_context_id = self.next_isolated_context_id.checked_add(1)
                .expect("execution context id space exhausted");
        }
        let id = self.next_isolated_context_id;
        self.next_isolated_context_id = id.checked_add(1)
            .expect("execution context id space exhausted");
        self.valid_context_ids.insert(id);
        id
    }

    pub fn create_page(&mut self) -> String {
        self.create_page_in_context(None)
            .expect("default browser context must exist")
    }

    pub fn create_page_in_context(&mut self, context_id: Option<&str>) -> Result<String, String> {
        let context = match context_id {
            Some(id) => self
                .browser_context(id)
                .cloned()
                .ok_or_else(|| format!("Browser context not found: {}", id))?,
            None => self.default_context.clone(),
        };
        self.page_counter += 1;
        let page_id = format!("page-{}", self.page_counter);
        let mut page = Page::new(page_id.clone(), context);
        page.navigate_blank();
        self.pages.push(page);
        self.current_loader_ids
            .insert(page_id.clone(), format!("loader-blank-{page_id}"));
        self.lifecycle_timestamps.insert(page_id.clone(), [Some(domains::page::timestamp()); 5]);
        Ok(page_id)
    }

    pub fn browser_context(&self, id: &str) -> Option<&Arc<BrowserContext>> {
        if id == self.default_context.id {
            Some(&self.default_context)
        } else {
            self.browser_contexts.get(id)
        }
    }

    pub fn create_browser_context(&mut self) -> String {
        self.browser_context_counter += 1;
        let id = format!("context-{}", self.browser_context_counter);
        let context = Arc::new(self.default_context.isolated_copy(id.clone(), false));
        // Share only the connection's driver. Cookies and HTTP pools stay isolated.
        context.http_client.inherit_transport_driver(&self.default_context.http_client);
        self.browser_contexts.insert(id.clone(), context);
        id
    }

    /// Allocate a distinct CDP session for every explicit target attachment.
    /// A target may have more than one client session at a time (for example,
    /// Playwright's managed page session plus `newCDPSession(page)`). Reusing
    /// the page's auto-attach session id makes the client's session registry
    /// overwrite the original route.
    pub(crate) fn next_target_session(&mut self, target_id: &str) -> String {
        self.target_session_counter = self.target_session_counter.saturating_add(1);
        format!("{target_id}-session-{}", self.target_session_counter)
    }

    pub fn dispose_browser_context(&mut self, id: &str) -> Result<Vec<String>, String> {
        if id == self.default_context.id {
            return Err("The default browser context cannot be disposed".to_string());
        }
        if self.browser_contexts.remove(id).is_none() {
            return Err(format!("Browser context not found: {}", id));
        }

        let page_ids: Vec<String> = self
            .pages
            .iter()
            .filter(|page| page.context.id == id)
            .map(|page| page.id.clone())
            .collect();
        for page_id in &page_ids {
            self.remove_page(page_id);
        }
        Ok(page_ids)
    }

    pub(crate) fn attach_session(&mut self, session_id: String, page_id: String) {
        self.interrupt_routes.lock().unwrap().insert(session_id.clone(), page_id.clone());
        self.sessions.insert(session_id, page_id);
    }

    pub(crate) fn detach_session(&mut self, session_id: &str) -> Option<String> {
        self.interrupt_routes.lock().unwrap().remove(session_id);
        let page_id = self.sessions.remove(session_id);
        self.auto_attach.remove(&Some(session_id.to_string()));
        for sub in self.auto_attach.values_mut() {
            sub.attached_pages.retain(|_, sid| sid != session_id);
        }
        self.fetch_intercept.remove_session(&Some(session_id.to_string()));
        if let Some(page_id) = &page_id {
            if let Some(page) = self.pages.iter_mut().find(|page| &page.id == page_id) {
                self.fetch_intercept.sync_page(page);
            }
        }
        page_id
    }

    pub fn get_page(&self, id: &str) -> Option<&Page> {
        self.pages.iter().find(|p| p.id == id)
    }

    pub fn get_page_mut(&mut self, id: &str) -> Option<&mut Page> {
        self.pages.iter_mut().find(|p| p.id == id)
    }

    pub(crate) fn refresh_runtime_event_collection(&self, page_id: &str) {
        let enabled = self.runtime_enabled_sessions.iter().any(|session_id| {
            self.sessions
                .get(session_id)
                .is_some_and(|owner| owner == page_id)
        });
        if let Some(page) = self.get_page(page_id) {
            page.set_runtime_events_enabled(enabled);
        }
    }

    // Runtime binding shims have no target owner; Page scripts do.
    pub(crate) fn preload_sources_for_page(&self, page_id: &str) -> Vec<String> {
        self.preload_scripts.iter()
            .filter(|(id, _)| self.preload_script_pages.get(id).is_none_or(|owner| owner == page_id))
            .map(|(_, source)| source.clone()).collect()
    }

    pub fn remove_page(&mut self, id: &str) {
        self.preload_scripts.retain(|(script_id, _)|
            self.preload_script_pages.get(script_id).is_none_or(|owner| owner != id));
        self.preload_script_pages.retain(|_, owner| owner != id);
        self.dom_sessions.retain(|_, session| session.page_id != id);
        self.dom_documents.retain(|_, document| document.page_id != id);
        self.pressed_mouse_frames.remove(id);
        self.hovered_mouse_frames.remove(id);
        self.pending_beforeunload_close.remove(id);
        let removed_sessions: Vec<String> = self
            .sessions
            .iter()
            .filter(|(_, page_id)| page_id.as_str() == id)
            .map(|(session_id, _)| session_id.clone())
            .collect();
        self.pages.retain(|p| p.id != id);
        self.current_loader_ids.remove(id);
        self.lifecycle_timestamps.remove(id);
        self.pending_load_sessions.remove(id);
        self.nav_events_emitted.remove(id);
        self.announced_frames.remove(id);
        self.binding_sessions.retain(|_, owners| {
            owners.retain(|owner| !removed_sessions.contains(owner));
            !owners.is_empty()
        });
        #[cfg(feature = "render")]
        {
            for session_id in &removed_sessions {
                self.screencasts.remove(session_id);
            }
        }
        for session_id in &removed_sessions {
            self.fetch_intercept.remove_session(&Some(session_id.clone()));
            self.runtime_enabled_sessions.remove(session_id);
            self.lifecycle_enabled_sessions.remove(session_id);
        }
        if let Some(context_ids) = self.page_contexts.remove(id) {
            for context_id in context_ids {
                self.execution_contexts.remove(&context_id);
                self.valid_context_ids.remove(&context_id);
            }
        }
        self.page_isolated_worlds.remove(id);
        for sub in self.auto_attach.values_mut() {
            sub.attached_pages.remove(id);
        }
        self.sessions.retain(|_, v| v != id);
        self.interrupt_routes.lock().unwrap().retain(|_, page| page != id);
    }

    fn allocate_context(
        &mut self,
        page_id: &str,
        frame_id: &str,
        origin: &str,
        world_name: &str,
        is_default: bool,
    ) -> ExecutionContextRecord {
        while self.valid_context_ids.contains(&self.next_default_context_id)
            || self.execution_contexts.contains_key(&self.next_default_context_id)
        {
            self.next_default_context_id = self.next_default_context_id.checked_add(1)
                .expect("execution context id space exhausted");
        }
        let id = self.next_default_context_id;
        self.next_default_context_id = id.checked_add(1)
            .expect("execution context id space exhausted");
        let context = ExecutionContextRecord {
            id,
            unique_id: format!("obscura-context-{}", uuid::Uuid::new_v4()),
            page_id: page_id.to_string(),
            frame_id: frame_id.to_string(),
            origin: origin.to_string(),
            world_name: world_name.to_string(),
            is_default,
        };
        self.valid_context_ids.insert(id);
        self.execution_contexts.insert(id, context.clone());
        self.page_contexts.entry(page_id.to_string()).or_default().push(id);
        context
    }

    pub(crate) fn ensure_default_context(&mut self, page_id: &str) -> Option<ExecutionContextRecord> {
        let page = self.get_page(page_id)?;
        let frame_id = page.frame_id.clone();
        let origin = page.url_string();
        Some(self.ensure_frame_default_context(page_id, &frame_id, &origin).0)
    }

    fn ensure_frame_default_context(
        &mut self, page_id: &str, frame_id: &str, origin: &str,
    ) -> (ExecutionContextRecord, bool) {
        if let Some(context) = self.contexts_for_page(page_id)
            .find(|context| context.is_default && context.frame_id == frame_id)
        {
            return (context.clone(), false);
        }
        (self.allocate_context(page_id, frame_id, origin, "", true), true)
    }

    /// The single hook for an installed replacement Document.
    pub(crate) fn commit_default_context(
        &mut self,
        page_id: &str,
        frame_id: &str,
        origin: &str,
    ) -> Vec<ExecutionContextRecord> {
        self.announced_frames.remove(page_id);
        self.pressed_mouse_frames.remove(page_id);
        self.hovered_mouse_frames.remove(page_id);
        self.dom_documents.retain(|_, document| document.page_id != page_id);
        // Invalidate the previous document immediately. The navigation
        // emitter announces the new root after publishing its contexts.
        for state in self.dom_sessions.values_mut() {
            if state.page_id == page_id { state.document_replaced(); }
        }
        if let Some(previous) = self.page_contexts.remove(page_id) {
            for id in previous {
                self.execution_contexts.remove(&id);
                self.valid_context_ids.remove(&id);
            }
        }
        let mut contexts = vec![self.allocate_context(page_id, frame_id, origin, "", true)];
        let mut worlds = self.isolated_worlds.clone();
        if let Some(page_worlds) = self.page_isolated_worlds.get(page_id) {
            for world in page_worlds {
                if !worlds.contains(world) {
                    worlds.push(world.clone());
                }
            }
        }
        if worlds.is_empty() {
            worlds.push("__puppeteer_utility_world__24.40.0".to_string());
        }
        for world in worlds {
            contexts.push(self.allocate_context(page_id, frame_id, origin, &world, false));
        }
        contexts
    }

    pub(crate) fn context_by_id(&self, id: i64) -> Option<&ExecutionContextRecord> {
        self.execution_contexts.get(&id)
    }

    pub(crate) fn context_by_unique_id(&self, unique_id: &str) -> Option<&ExecutionContextRecord> {
        self.execution_contexts.values().find(|context| context.unique_id == unique_id)
    }

    pub(crate) fn contexts_for_page(
        &self,
        page_id: &str,
    ) -> impl Iterator<Item = &ExecutionContextRecord> {
        self.page_contexts.get(page_id).into_iter().flatten()
            .filter_map(|id| self.execution_contexts.get(id))
    }

    pub(crate) fn create_isolated_context(
        &mut self,
        page_id: &str,
        frame_id: &str,
        origin: &str,
        world_name: &str,
        persist_across_navigation: bool,
    ) -> (ExecutionContextRecord, bool) {
        if !world_name.is_empty() {
            if let Some(existing) = self.contexts_for_page(page_id).find(|context| {
                !context.is_default && context.frame_id == frame_id && context.world_name == world_name
            }) {
                return (existing.clone(), false);
            }
            if persist_across_navigation {
                let worlds = self.page_isolated_worlds.entry(page_id.to_string()).or_default();
                if !worlds.iter().any(|world| world == world_name) {
                    worlds.push(world_name.to_string());
                }
            }
        }
        (self.allocate_context(page_id, frame_id, origin, world_name, false), true)
    }

    pub(crate) fn default_context_id(&self, page_id: &str) -> Option<i64> {
        let frame_id = &self.get_page(page_id)?.frame_id;
        self.default_context_id_for_frame(page_id, frame_id)
    }

    pub(crate) fn default_context_id_for_frame(&self, page_id: &str, frame_id: &str) -> Option<i64> {
        self.contexts_for_page(page_id)
            .find(|context| context.is_default && context.frame_id == frame_id)
            .map(|context| context.id)
    }

    fn remove_frame_contexts(
        &mut self,
        page_id: &str,
        frame_id: &str,
    ) -> Vec<ExecutionContextRecord> {
        let removed = self.page_contexts.get(page_id).into_iter().flatten()
            .copied()
            .filter(|id| self.execution_contexts.get(id)
                .is_some_and(|context| context.frame_id == frame_id))
            .collect::<Vec<_>>();
        if let Some(contexts) = self.page_contexts.get_mut(page_id) {
            contexts.retain(|id| !removed.contains(id));
        }
        removed.into_iter().filter_map(|id| {
            self.valid_context_ids.remove(&id);
            self.execution_contexts.remove(&id)
        }).collect()
    }

    pub(crate) fn runtime_sessions_for_page(&self, page_id: &str) -> Vec<String> {
        let mut sessions = self.runtime_enabled_sessions.iter()
            .filter(|session| self.sessions.get(*session).is_some_and(|owner| owner == page_id))
            .cloned()
            .collect::<Vec<_>>();
        sessions.sort_unstable();
        sessions
    }

    #[cfg(feature = "render")]
    pub(crate) fn next_screencast_session(&mut self) -> i64 {
        // Never wrap a delayed acknowledgement onto a replacement stream.
        self.next_screencast_session_id = self.next_screencast_session_id.saturating_add(1);
        self.next_screencast_session_id
    }

    pub fn get_session_page(&self, session_id: &Option<String>) -> Option<&Page> {
        let page_id = session_id.as_ref().and_then(|sid| self.sessions.get(sid))?;
        self.get_page(page_id)
    }

    /// Mutable access for handlers that only record page state.
    ///
    /// Unlike [`Self::get_session_page_mut`] this does not bring the page's JS
    /// isolate live. A setter that stores a value on the `Page` and forwards it
    /// to the runtime only when one exists gains nothing from creating a
    /// runtime first: `Page::init_js` applies the stored value to whichever
    /// runtime the page builds next.
    pub fn get_session_page_mut_without_js(&mut self, session_id: &Option<String>) -> Option<&mut Page> {
        let page_id = session_id
            .as_ref()
            .and_then(|sid| self.sessions.get(sid))
            .cloned()?;
        self.get_page_mut(&page_id)
    }

    pub fn get_session_page_mut(&mut self, session_id: &Option<String>) -> Option<&mut Page> {
        // Lazily bring the target page's JS isolate live, but — unlike before —
        // do NOT suspend the other pages. Since #756 made N concurrently-live
        // isolates on one thread safe (every op enters its isolate only
        // transiently, never across an `.await`), routing a command to one page
        // no longer needs to tear down another's isolate. Tearing them down is
        // exactly what silently destroyed a concurrent page's JS heap and
        // object handles (#872); a page resumed here now simply stays live.
        let page_id = session_id
            .as_ref()
            .and_then(|sid| self.sessions.get(sid))
            .cloned()?;
        if let Some(target) = self.pages.iter_mut().find(|p| p.id == page_id) {
            if !target.has_js() {
                target.resume_js();
            }
        }
        self.get_page_mut(&page_id)
    }
}

#[cfg(test)]
mod context_ownership_tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn auto_attach_routes_survive_page_owner_changes_without_phantom_sessions() {
        use crate::domains::{page::network_observer_sessions, target::handle};

        // A client attaches explicitly and enables child auto-attach on that
        // page. It should own a single session, even across an owner change.
        let mut ctx = CdpContext::new();
        let created = handle("createTarget", &json!({"url":"about:blank"}), &mut ctx, &None)
            .await.unwrap();
        let page = created["targetId"].as_str().unwrap();
        let attached = handle("attachToTarget", &json!({"targetId":page,"flatten":true}), &mut ctx, &None)
            .await.unwrap();
        let driver = Some(attached["sessionId"].as_str().unwrap().to_string());
        let params = json!({"autoAttach":true,"flatten":true,"waitForDebuggerOnStart":false});
        handle("setAutoAttach", &params, &mut ctx, &driver).await.unwrap();
        let mut ctx = ctx.map_pages(Some).map_pages(Option::unwrap);
        assert!(network_observer_sessions(&ctx, page, &driver).is_empty());
        ctx.pending_events.clear();
        ctx.pending_load_sessions.insert(page.into(), driver.clone());
        ctx.pending_beforeunload_close.insert(page.into(), driver.clone());
        handle("detachFromTarget", &json!({"sessionId":driver}), &mut ctx, &None).await.unwrap();
        assert!(!ctx.pending_load_sessions.contains_key(page));
        assert!(!ctx.pending_beforeunload_close.contains_key(page));
        handle("closeTarget", &json!({"targetId":page}), &mut ctx, &None).await.unwrap();
        let detached: Vec<_> = ctx.pending_events.iter()
            .filter(|event| event.method == "Target.detachedFromTarget")
            .map(|event| event.params["sessionId"].as_str().unwrap())
            .collect();
        assert_eq!(detached, vec![driver.as_deref().unwrap()]);
        assert!(ctx.sessions.is_empty());

        // A real browser subscriber must retain both its existing page map
        // and its right to receive new pages when ownership moves.
        handle("setAutoAttach", &params, &mut ctx, &None).await.unwrap();
        handle("createTarget", &json!({"url":"about:blank"}), &mut ctx, &None).await.unwrap();
        assert_eq!(ctx.sessions.len(), 1);
        let mut ctx = ctx.map_pages(Some).map_pages(Option::unwrap);
        handle("setAutoAttach", &params, &mut ctx, &None).await.unwrap();
        assert_eq!(ctx.sessions.len(), 1);
        let mut ctx = ctx.map_pages(Some).map_pages(Option::unwrap);
        handle("createTarget", &json!({"url":"about:blank"}), &mut ctx, &None).await.unwrap();
        assert_eq!(ctx.sessions.len(), 2);
    }

    #[test]
    fn repeated_page_teardown_does_not_grow_context_maps() {
        let mut ctx = CdpContext::new();
        for cycle in 0..64 {
            let page_id = ctx.create_page();
            let session_id = format!("session-{cycle}");
            ctx.sessions.insert(session_id.clone(), page_id.clone());
            ctx.ensure_default_context(&page_id).unwrap();
            ctx.create_isolated_context(
                &page_id,
                &page_id,
                "about:blank",
                &format!("world-{cycle}"),
                true,
            );
            ctx.remove_page(&page_id);

            assert!(ctx.execution_contexts.is_empty());
            assert!(ctx.page_contexts.is_empty());
            assert!(ctx.page_isolated_worlds.is_empty());
            assert!(ctx.valid_context_ids.is_empty());
            assert!(ctx.runtime_enabled_sessions.is_empty());
            assert!(ctx.sessions.is_empty());
        }
    }

    #[test]
    fn isolated_compatibility_ids_are_not_claimed_as_default_realm_routes() {
        let mut ctx = CdpContext::new();
        let isolated = ctx.next_isolated_context();

        assert!(ctx.valid_context_ids.contains(&isolated));
        assert!(ctx.context_by_id(isolated).is_none());
    }

    #[test]
    fn default_and_isolated_allocators_do_not_collide_past_one_thousand_ids() {
        let mut ctx = CdpContext::new();
        let mut ids = HashSet::new();
        for index in 0..1_200 {
            let id = if index % 2 == 0 {
                ctx.allocate_context("page", "frame", "about:blank", "", true).id
            } else {
                ctx.next_isolated_context()
            };
            assert!(ids.insert(id), "duplicate execution context id {id}");
        }
        assert_eq!(ids.len(), 1_200);
    }

    #[test]
    fn repeated_document_commits_keep_only_live_page_contexts() {
        let mut ctx = CdpContext::new();
        let first = ctx.create_page();
        let second = ctx.create_page();
        ctx.ensure_default_context(&second).unwrap();
        let sibling_id = ctx.default_context_id(&second).unwrap();

        for generation in 0..64 {
            let contexts = ctx.commit_default_context(
                &first,
                &first,
                &format!("https://example.test/{generation}"),
            );
            assert_eq!(contexts.len(), 2);
            assert_eq!(ctx.page_contexts[&first].len(), 2);
            assert_eq!(ctx.execution_contexts.len(), 3);
            assert_eq!(ctx.default_context_id(&second), Some(sibling_id));
        }
    }

    #[test]
    fn detached_frame_contexts_are_pruned_without_touching_siblings() {
        let mut ctx = CdpContext::new();
        let page = ctx.create_page();
        let main = ctx.ensure_default_context(&page).unwrap();
        let child = ctx.create_isolated_context(
            &page,
            "child-frame",
            "https://example.test/child",
            "utility",
            false,
        ).0;
        let sibling = ctx.create_isolated_context(
            &page,
            "sibling-frame",
            "https://example.test/sibling",
            "utility",
            false,
        ).0;

        let removed = ctx.remove_frame_contexts(&page, "child-frame");

        assert_eq!(removed.iter().map(|context| context.id).collect::<Vec<_>>(), vec![child.id]);
        assert!(ctx.context_by_id(child.id).is_none());
        assert!(ctx.context_by_id(main.id).is_some());
        assert!(ctx.context_by_id(sibling.id).is_some());
    }

}

/// Whether a CDP method can be served WITHOUT acquiring the per-connection V8 lock.
///
/// Methods listed here were audited to confirm they do not transitively
/// call into a `JsRuntime`. They either don't touch any `Page` at all, or
/// use only page accessors plus Rust-side field reads and run no script.
/// (As of #872 `get_session_page_mut` no longer enters V8 — it just returns
/// the session's page — so calling it does not by itself require the lock;
/// only a handler that actually runs JS does.)
fn is_v8_free_method(method: &str) -> bool {
    matches!(
        method,
        "Target.getTargets"
            | "Target.setDiscoverTargets"
            | "Target.attachToTarget"
            | "Target.attachToBrowserTarget"
            | "Target.setAutoAttach"
            | "Target.getBrowserContexts"
            | "Target.createBrowserContext"
            | "Target.disposeBrowserContext"
            | "Target.getTargetInfo"
            | "Target.detachFromTarget"
            | "Target.activateTarget"
            | "Browser.getVersion"
            | "Browser.close"
            | "Browser.getWindowForTarget"
            | "Browser.setDownloadBehavior"
            | "Browser.getWindowBounds"
            | "Browser.setWindowBounds"
            | "Page.enable"
            | "Page.disable"
            | "Page.getFrameTree"
            // These commands inspect the native tree and update only CDP
            // publication and search state. Even frame owner lookup here
            // uses Rust realm metadata. DOM.resolveNode still enters JS.
            | "DOM.getDocument"
            | "DOM.performSearch"
            | "DOM.getSearchResults"
            | "DOM.discardSearchResults"
            | "DOM.getFrameOwner"
            | "Page.setDownloadBehavior"
            | "Page.setLifecycleEventsEnabled"
            | "Page.removeScriptToEvaluateOnNewDocument"
            | "Page.setInterceptFileChooserDialog"
            | "Page.setBypassCSP"
            | "Page.getNavigationHistory"
            | "Page.resetNavigationHistory"
            | "Page.captureSnapshot"
            | "Page.stopScreencast"
            | "Page.screencastFrameAck"
            | "Page.createIsolatedWorld"
            | "Runtime.enable"
            | "Runtime.disable"
            | "Runtime.runIfWaitingForDebugger"
            | "Runtime.getExceptionDetails"
            | "Runtime.discardConsoleEntries"
            | "Network.enable"
            | "Network.disable"
            | "Network.setCacheDisabled"
            | "Network.setRequestInterception"
            | "Network.setBlockedURLs"
            | "Network.setExtraHTTPHeaders"
            | "Network.setUserAgentOverride"
            | "Network.getCookies"
            | "Network.getAllCookies"
            | "Network.setCookie"
            | "Network.setCookies"
            | "Network.deleteCookies"
            | "Network.clearBrowserCookies"
            | "Network.getResponseBody"
            | "Fetch.continueRequest"
            | "Fetch.fulfillRequest"
            | "Fetch.failRequest"
            | "Fetch.getResponseBody"
            | "IO.read"
            | "IO.close"
            | "Storage.getCookies"
            | "Storage.setCookies"
            | "Storage.clearCookies"
            | "Storage.deleteCookies"
    )
}

pub async fn dispatch(req: &CdpRequest, ctx: &mut CdpContext) -> CdpResponse {
    dispatch_with_deferred(req, ctx, None).await
}

pub(crate) async fn dispatch_with_deferred(
    req: &CdpRequest,
    ctx: &mut CdpContext,
    deferred: Option<&mut Option<domains::runtime::DeferredEvaluation>>,
) -> CdpResponse {
    // headless_chrome (and older Puppeteer) wrap every CDP call inside
    // Target.sendMessageToTarget. Unwrap and recurse BEFORE acquiring the
    // per-connection V8 lock — the recursive dispatch will acquire it for the
    // inner call, and tokio Mutex is not reentrant.
    if req.method == "Target.sendMessageToTarget" {
        return dispatch_send_message_to_target(req, ctx).await;
    }

    // Issue #430: keep this connection's V8 work serialized on its own thread.
    //
    // Every CDP handler below may call into a per-Page `JsRuntime` (each owning
    // its own V8 Isolate). With the thread-per-connection server each connection
    // runs on its own OS thread, so isolates never collide across connections.
    // Within one connection, though, a nav task spawned by
    // `process_with_interception` runs while this processor keeps pumping other
    // CDP messages, so two of this connection's pages could still interleave V8
    // work on this one thread and trip
    // `heap->isolate() == Isolate::TryGetCurrent()`. The per-connection lock
    // (`ctx.v8_lock`) keeps each handler contiguous: V8 fully exits one Isolate
    // before the next of this connection's pages is allowed in. It is
    // per-connection, not process-wide, so other connections run in parallel.
    //
    // Optimization: methods that demonstrably never touch V8 bypass the lock
    // (Puppeteer's newPage() setup issues ~8 such calls). Each listed method was
    // audited to confirm it never reaches `JsRuntime::execute_script` or DOM
    // mutation that re-enters V8. (`get_session_page_mut` itself no longer
    // enters V8 as of #872, so calling it is not what gates a method here.)
    let _v8_guard = if is_v8_free_method(&req.method) {
        None
    } else {
        // Per-connection lock (owned guard, so it does not borrow `ctx`): keeps
        // this connection's own V8 work contiguous on its thread without
        // serializing other connections (#430).
        Some(ctx.v8_lock.clone().lock_owned().await)
    };

    // Per-command V8 watchdog. The lock above keeps each handler contiguous on
    // the thread, but it does not bound how long a handler runs: a hung page (a
    // runaway Runtime.evaluate, a synchronous DOM op) would hold this
    // connection's V8 lock and wedge its other sessions forever. The one-shot
    // CLI uses a process-level hard deadline for this; the long-running server
    // cannot force-exit, so we terminate just the offending isolate instead.
    // OBSCURA_CDP_COMMAND_TIMEOUT_MS tunes the bound (0 disables); the default
    // leaves headroom for the slowest legitimate navigation, which already
    // self-bounds via OBSCURA_NAV_TIMEOUT_MS plus the watchdog-bounded settle.
    let cmd_budget_ms: u64 = std::env::var("OBSCURA_CDP_COMMAND_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(60_000);
    let cmd_watchdog = if is_v8_free_method(&req.method) {
        None
    } else {
        ctx.get_session_page(&req.session_id)
            .and_then(|p| p.js.as_ref())
            .map(|js| js.arm_execution_watchdog((cmd_budget_ms != 0)
                .then(|| std::time::Duration::from_millis(cmd_budget_ms))))
            .or_else(|| {
                // Script commands can create their isolate inside the handler.
                // Arm that first call too, without creating a realm for navigation.
                if matches!(req.method.as_str(), "Runtime.evaluate" | "Runtime.callFunctionOn")
                    || (req.method == "Page.addScriptToEvaluateOnNewDocument"
                        && req.params.get("runImmediately").and_then(serde_json::Value::as_bool) == Some(true)
                        && req.params.get("source").and_then(serde_json::Value::as_str).is_some_and(|source| !source.is_empty()))
                {
                    ctx.get_session_page_mut(&req.session_id).and_then(|p| p.js.as_ref())
                        .map(|js| js.arm_execution_watchdog((cmd_budget_ms != 0)
                            .then(|| std::time::Duration::from_millis(cmd_budget_ms))))
                } else { None }
            })
    };

    let (domain, method) = match req.method.split_once('.') {
        Some((d, m)) => (d, m),
        None => {
            return CdpResponse::error(
                req.id,
                -32601,
                format!("Invalid method format: {}", req.method),
                req.session_id.clone(),
            );
        }
    };

    let result = match domain {
        "Target" => domains::target::handle(method, &req.params, ctx, &req.session_id).await,
        "Browser" => domains::browser::handle(method, &req.params,
            domains::browser::user_agent(&ctx.default_context)).await,
        "Page" => domains::page::handle(method, &req.params, ctx, &req.session_id).await,
        "DOM" => domains::dom::handle(method, &req.params, ctx, &req.session_id).await,
        "DOMSnapshot" => {
            domains::domsnapshot::handle(method, &req.params, ctx, &req.session_id).await
        }
        "Runtime" if deferred.is_some() && matches!(method, "evaluate" | "callFunctionOn")
            && req.params.get("awaitPromise").and_then(|value| value.as_bool()) == Some(true) => {
            match domains::runtime::start_awaited_evaluation(method, &req.params, ctx, &req.session_id, cmd_budget_ms).await {
                Ok(Some(evaluation)) if evaluation.ready(ctx) => evaluation.finish(ctx, &req.session_id).await,
                Ok(Some(evaluation)) => {
                    *deferred.unwrap() = Some(evaluation);
                    Ok(json!({}))
                }
                Ok(None) => domains::runtime::handle(method, &req.params, ctx, &req.session_id).await,
                Err(error) => Err(error),
            }
        }
        "Runtime" => domains::runtime::handle(method, &req.params, ctx, &req.session_id).await,
        "Network" => domains::network::handle(method, &req.params, ctx, &req.session_id).await,
        "Fetch" => domains::fetch::handle(method, &req.params, ctx, &req.session_id).await,
        "IO" => domains::io::handle(method, &req.params, ctx).await,
        "Input" => domains::input::handle(method, &req.params, ctx, &req.session_id).await,
        "Emulation" => domains::emulation::handle(method, &req.params, ctx, &req.session_id).await,
        "Storage" => domains::storage::handle(method, &req.params, ctx, &req.session_id).await,
        "LP" => domains::lp::handle(method, &req.params, ctx, &req.session_id).await,
        "Accessibility" => {
            domains::accessibility::handle(method, &req.params, ctx, &req.session_id).await
        }
        "HeapProfiler" if method == "collectGarbage" => {
            match ctx.get_session_page_mut(&req.session_id).and_then(|page| page.js.as_mut()) {
                Some(js) => {
                    js.collect_garbage();
                    Ok(json!({}))
                }
                None => Err("No JavaScript runtime".to_string()),
            }
        }
        // These CDP commands require a `result` array. Obscura has no coverage
        // instrumentation; an empty success breaks clients that read
        // `coverage.result` (Vitest coverage-v8, for example).
        "Profiler" if matches!(method, "takePreciseCoverage" | "getBestEffortCoverage") => {
            Err("JavaScript coverage is not supported by Obscura: no coverage instrumentation".to_string())
        }
        "Profiler" => Ok(json!({})),
        // Accepted but no-op. Puppeteer's FrameManager.initialize calls
        // Audits.enable on connect — refusing it breaks puppeteer.connect()
        // before any user code runs.
        "Log" | "Performance" | "Security" | "CSS" | "ServiceWorker" | "Inspector" | "Debugger"
        | "HeapProfiler" | "Overlay" | "Audits" => Ok(json!({})),
        _ => Err(format!("Unknown domain: {}", domain)),
    };

    #[cfg(feature = "render")]
    if result.is_ok()
        && domains::page::command_can_change_screencast_frame(&req.method)
    {
        domains::page::schedule_screencast_frame(ctx, &req.session_id);
    }

    // Stop the per-command watchdog. If it fired (the handler held V8 past the
    // budget), V8 is left in a terminating state, so clear that flag before the
    // next command runs on this page.
    if let Some(wd) = cmd_watchdog {
        if wd.stop() {
            tracing::warn!(
                "CDP command {} was terminated; clearing the isolate for subsequent commands",
                req.method
            );
            if let Some(page) = ctx.get_session_page_mut(&req.session_id) {
                page.cancel_v8_termination();
            }
        }
    }

    drain_runtime_events(ctx);
    drain_binding_calls(ctx);
    drain_frame_events(ctx);

    match result {
        Ok(value) => CdpResponse::success(req.id, value, req.session_id.clone()),
        Err(msg) => {
            tracing::warn!("CDP error for {}: {}", req.method, msg);
            let code = if req.method == "Target.createTarget" { -32000 } else { -32601 };
            CdpResponse::error(req.id, code, msg, req.session_id.clone())
        }
    }
}

pub(crate) fn drain_runtime_events(ctx: &mut CdpContext) {
    let mut drained = Vec::new();
    for page in &mut ctx.pages {
        let runtime_events = page.take_pending_runtime_events();
        for event in &runtime_events {
            if let obscura_js::ops::RuntimeEvent::DocumentLifecycle { name, timestamp } = event {
                if let Some(timings) = ctx.lifecycle_timestamps.get_mut(&page.id) {
                    if name == "init" {
                        // document.open() retains its loader but starts a new
                        // document; its predecessor's completion is not replayable.
                        timings[1..].fill(None);
                    } else if let Some(index) = LIFECYCLE_PHASES.iter().position(|phase| phase == name) {
                        timings[index] = Some(*timestamp);
                    }
                }
            }
        }
        if !runtime_events.is_empty() {
            drained.push((page.id.clone(), runtime_events));
        }
    }
    if drained.is_empty() {
        return;
    }

    let mut page_to_sessions: HashMap<&str, Vec<&str>> = HashMap::new();
    for session_id in ctx.runtime_enabled_sessions.union(&ctx.lifecycle_enabled_sessions) {
        if let Some(page_id) = ctx.sessions.get(session_id) {
            page_to_sessions
                .entry(page_id.as_str())
                .or_default()
                .push(session_id.as_str());
        }
    }
    for sessions in page_to_sessions.values_mut() {
        sessions.sort_unstable();
    }
    let mut events = Vec::new();
    for (page_id, runtime_events) in drained {
        let Some(sessions) = page_to_sessions.get(page_id.as_str()) else {
            continue;
        };
        let execution_context_id = ctx.default_context_id(&page_id).unwrap_or(1);
        for runtime_event in runtime_events {
            let subscribers = if matches!(&runtime_event, obscura_js::ops::RuntimeEvent::DocumentLifecycle { .. }) {
                &ctx.lifecycle_enabled_sessions
            } else {
                &ctx.runtime_enabled_sessions
            };
            for session_id in sessions {
                if !subscribers.contains(*session_id) {
                    continue;
                }
                let (method, params) = match &runtime_event {
                    obscura_js::ops::RuntimeEvent::DocumentLifecycle { name, timestamp } => (
                        "Page.lifecycleEvent",
                        json!({
                            "frameId": ctx.pages.iter().find(|page| page.id == page_id).map(|page| &page.frame_id),
                            "loaderId": ctx.current_loader_ids.get(&page_id),
                            "name": name,
                            "timestamp": timestamp,
                        }),
                    ),
                    obscura_js::ops::RuntimeEvent::Console(event) => (
                        "Runtime.consoleAPICalled",
                        json!({
                            "type": event.kind,
                            "args": event.args,
                            "executionContextId": execution_context_id,
                            "timestamp": event.timestamp,
                        }),
                    ),
                    obscura_js::ops::RuntimeEvent::Exception(event) => (
                        "Runtime.exceptionThrown",
                        json!({
                            "timestamp": event.timestamp,
                            "exceptionDetails": {
                                "exceptionId": event.exception_id,
                                "text": "Uncaught",
                                "lineNumber": event.line_number,
                                "columnNumber": event.column_number,
                                "scriptId": "",
                                "url": event.url,
                                "stackTrace": { "callFrames": event.stack_trace },
                                "executionContextId": execution_context_id,
                                "exception": {
                                    "type": "object",
                                    "subtype": "error",
                                    "className": event.name,
                                    "description": event.description,
                                },
                            },
                        }),
                    ),
                };
                events.push(CdpEvent {
                    method: method.to_string(),
                    params,
                    session_id: Some((*session_id).to_string()),
                });
            }
        }
    }
    ctx.pending_events.extend(events);
}

// Drain every page's binding-call queue (filled by op_binding_called when
// page JS invokes a `Runtime.addBinding` shim) and turn each entry into a
// Runtime.bindingCalled CDP event that the writer task forwards to the
// connected client. Called after every dispatch — binding calls only land
// in the queue while V8 is running inside a CDP handler, so there is no
// window in which they could pile up without a draining opportunity.
pub(crate) fn drain_binding_calls(ctx: &mut CdpContext) {
    let mut drained = Vec::new();
    for page in &mut ctx.pages {
        let calls = page.take_pending_binding_calls();
        if !calls.is_empty() {
            drained.push((page.id.clone(), calls));
        }
    }
    if drained.is_empty() {
        return;
    }

    // page_id -> every session on that page. A page commonly has more than one:
    // Target.createTarget opens a session and the Target.attachToTarget that
    // follows opens another, so a client that reaches a page the ordinary way
    // holds two and uses the second.
    let mut page_to_sessions: HashMap<&str, Vec<&str>> = HashMap::new();
    for (session_id, page_id) in &ctx.sessions {
        page_to_sessions
            .entry(page_id.as_str())
            .or_default()
            .push(session_id.as_str());
    }
    // ctx.sessions is a HashMap, so fix an order the events can be asserted in.
    for sessions in page_to_sessions.values_mut() {
        sessions.sort_unstable();
    }
    let mut events: Vec<CdpEvent> = Vec::new();
    for (page_id, calls) in drained {
        let Some(page_sessions) = page_to_sessions.get(page_id.as_str()) else {
            // No session attached — drop the calls; there is no client to
            // deliver them to.
            continue;
        };
        let execution_context_id = ctx.default_context_id(&page_id).unwrap_or(1);
        for (name, payload) in calls {
            // The sessions that asked for this binding, narrowed to the page the
            // call came from. Falling back to every session of the page keeps a
            // binding that was installed without a session (a preload, or a
            // direct embedder) deliverable rather than silently dropped.
            let registered = ctx.binding_sessions.get(&name);
            let targets: Vec<&str> = page_sessions
                .iter()
                .copied()
                .filter(|session| {
                    registered.is_none_or(|owners| owners.iter().any(|owner| owner == session))
                })
                .collect();
            let targets = if targets.is_empty() {
                page_sessions.clone()
            } else {
                targets
            };
            for session_id in targets {
                events.push(CdpEvent {
                    method: "Runtime.bindingCalled".into(),
                    params: json!({
                        "name": name,
                        "payload": payload,
                        "executionContextId": execution_context_id,
                    }),
                    session_id: Some(session_id.to_string()),
                });
            }
        }
    }
    ctx.pending_events.extend(events);
}

// Announce child frames the client has not been told about yet, and retract
// the ones that are gone.
//
// A frame is built when the page settles, which is not necessarily during the
// navigation that created it: script can add an iframe at any time, and the
// settle that gives it a realm may belong to a later command. Diffing here,
// after every dispatch, reports a frame whenever it actually appears instead
// of only at navigation, and is the same drain point binding calls use.
pub(crate) fn drain_frame_events(ctx: &mut CdpContext) {
    // Every session on the page, not just one: a client that reaches a page the
    // ordinary way holds two of them, because Target.createTarget opens a
    // session and the Target.attachToTarget that follows opens another. A
    // client drops any event whose sessionId is not the one it attached with,
    // so announcing to an arbitrary session is the same as not announcing.
    let mut page_to_sessions: HashMap<String, Vec<String>> = HashMap::new();
    for (session_id, page_id) in &ctx.sessions {
        page_to_sessions
            .entry(page_id.clone())
            .or_default()
            .push(session_id.clone());
    }
    // ctx.sessions is a HashMap, so fix an order the events can be asserted in.
    for sessions in page_to_sessions.values_mut() {
        sessions.sort();
    }

    let mut events: Vec<CdpEvent> = Vec::new();
    let mut announced: HashMap<String, Vec<String>> = HashMap::new();
    let mut detached = Vec::new();
    let mut frame_contexts = Vec::new();
    for page in &ctx.pages {
        let Some(session_ids) = page_to_sessions.get(&page.id) else {
            continue;
        };
        let live = crate::domains::page::child_frame_values(page);
        let known = ctx.announced_frames.get(&page.id);
        let live_ids: Vec<String> = live
            .iter()
            .map(|frame| frame["id"].as_str().unwrap_or_default().to_string())
            .collect();

        for frame in &live {
            let id = frame["id"].as_str().unwrap_or_default();
            if known.is_some_and(|ids| ids.iter().any(|seen| seen == id)) {
                continue;
            }
            frame_contexts.push((
                page.id.clone(), id.to_string(),
                frame["url"].as_str().unwrap_or_default().to_string(),
            ));
            for session_id in session_ids {
                // Attach before navigate: a client builds its frame from the
                // attach event and treats a navigation of a frame it has never
                // seen as a protocol error.
                events.push(CdpEvent {
                    method: "Page.frameAttached".into(),
                    params: json!({
                        "frameId": id,
                        "parentFrameId": frame["parentId"].as_str().unwrap_or_default(),
                    }),
                    session_id: Some(session_id.clone()),
                });
                events.push(CdpEvent {
                    method: "Page.frameNavigated".into(),
                    params: json!({ "frame": frame, "type": "Navigation" }),
                    session_id: Some(session_id.clone()),
                });
                // The frame's document scripts have already run by the time it
                // is in this list, so it is not still loading.
                events.push(CdpEvent {
                    method: "Page.frameStoppedLoading".into(),
                    params: json!({ "frameId": id }),
                    session_id: Some(session_id.clone()),
                });
            }
        }

        if let Some(known) = known {
            for id in known {
                if !live_ids.contains(id) {
                    detached.push((page.id.clone(), id.clone(), session_ids.clone()));
                }
            }
        }
        announced.insert(page.id.clone(), live_ids);
    }
    for (page_id, frame_id, origin) in frame_contexts {
        let (context, created) = ctx.ensure_frame_default_context(&page_id, &frame_id, &origin);
        if created {
            let mut contexts = vec![context];
            let mut worlds = ctx.isolated_worlds.clone();
            if let Some(page_worlds) = ctx.page_isolated_worlds.get(&page_id) {
                for world in page_worlds {
                    if !worlds.contains(world) { worlds.push(world.clone()); }
                }
            }
            for world in worlds {
                if world.is_empty() { continue; }
                let (context, _) = ctx.create_isolated_context(
                    &page_id, &frame_id, &origin, &world, false,
                );
                contexts.push(context);
            }
            let sessions = ctx.runtime_sessions_for_page(&page_id);
            for context in contexts {
                for session_id in &sessions {
                    events.push(crate::domains::runtime::execution_context_created_event(
                        &context, Some(session_id.clone()),
                    ));
                }
            }
        }
    }
    for (page_id, frame_id, page_sessions) in detached {
        let removed = ctx.remove_frame_contexts(&page_id, &frame_id);
        let runtime_sessions = ctx.runtime_sessions_for_page(&page_id);
        for context in removed {
            for session_id in &runtime_sessions {
                events.push(CdpEvent::with_session(
                    "Runtime.executionContextDestroyed",
                    json!({
                        "executionContextId": context.id,
                        "executionContextUniqueId": context.unique_id,
                    }),
                    session_id.clone(),
                ));
            }
        }
        for session_id in page_sessions {
            events.push(CdpEvent {
                method: "Page.frameDetached".into(),
                params: json!({ "frameId": frame_id, "reason": "remove" }),
                session_id: Some(session_id),
            });
        }
    }
    ctx.announced_frames.extend(announced);
    ctx.pending_events.extend(events);
}

async fn dispatch_send_message_to_target(req: &CdpRequest, ctx: &mut CdpContext) -> CdpResponse {
    let session_id = req
        .params
        .get("sessionId")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let message = match req.params.get("message").and_then(|v| v.as_str()) {
        Some(m) => m,
        None => {
            return CdpResponse::error(
                req.id,
                -32602,
                "sendMessageToTarget requires a message string".into(),
                req.session_id.clone(),
            );
        }
    };

    let inner: CdpRequest = match serde_json::from_str(message) {
        Ok(r) => r,
        Err(e) => {
            return CdpResponse::error(
                req.id,
                -32700,
                format!("sendMessageToTarget message is not a valid CDP request: {e}"),
                req.session_id.clone(),
            );
        }
    };

    // Override the inner session with the one supplied by the wrapper so
    // the inner dispatch routes against the right page. Boxing the future
    // sidesteps the async-fn recursion limit.
    let inner_with_session = CdpRequest {
        id: inner.id,
        method: inner.method.clone(),
        params: inner.params,
        session_id: session_id.clone().or(inner.session_id),
    };
    let inner_response = Box::pin(dispatch(&inner_with_session, ctx)).await;

    // Re-emit the inner response as the legacy event headless_chrome (and
    // older Puppeteer) listen for instead of correlating responses by id.
    let inner_serialized = serde_json::to_string(&inner_response).unwrap_or_else(|_| "{}".into());
    ctx.pending_events.push(CdpEvent {
        method: "Target.receivedMessageFromTarget".to_string(),
        params: json!({
            "sessionId": session_id.clone().unwrap_or_default(),
            "message": inner_serialized,
            "targetId": session_id.clone().unwrap_or_default(),
        }),
        session_id: req.session_id.clone(),
    });

    CdpResponse::success(req.id, json!({}), req.session_id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::CdpRequest;

    fn req(method: &str) -> CdpRequest {
        CdpRequest {
            id: 1,
            method: method.into(),
            params: json!({}),
            session_id: None,
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn native_dom_search_round_trip_does_not_enter_the_execution_lock() {
        use futures_util::FutureExt;

        let mut ctx = CdpContext::new();
        let page = ctx.create_page();
        let session = Some("reader".to_string());
        ctx.sessions.insert(session.clone().unwrap(), page);
        let url = "data:text/html,<main><a href='one'>first</a><a href='two'>second</a></main>";
        domains::page::handle("navigate", &json!({"url":url}), &mut ctx, &session)
            .await.unwrap();
        ctx.pending_events.clear();

        // Hold the same lock used by navigation. Native DOM reads must finish
        // in one poll, whereas a script command must still wait for the lock.
        let _held = ctx.v8_lock.clone().lock_owned().await;
        let command = |method: &str, params| CdpRequest {
            session_id: session.clone(), params, ..req(method)
        };
        let evaluate = command("Runtime.evaluate", json!({"expression":"1"}));
        assert!(dispatch(&evaluate, &mut ctx).now_or_never().is_none());
        let resolve = command("DOM.resolveNode", json!({"nodeId":1}));
        assert!(dispatch(&resolve, &mut ctx).now_or_never().is_none());

        let read = |ctx: &mut CdpContext, method: &str, params| {
            dispatch(&command(method, params), ctx).now_or_never()
                .unwrap_or_else(|| panic!("{method} waited for the execution lock"))
        };
        let doc = read(&mut ctx, "DOM.getDocument", json!({"depth":0})).result.unwrap();
        assert_eq!(doc["root"]["nodeType"], 9);
        let found = read(&mut ctx, "DOM.performSearch", json!({"query":"a[href]"})).result.unwrap();
        assert_eq!(found["resultCount"], 2);
        let range = json!({"searchId":found["searchId"], "fromIndex":0, "toIndex":2});
        let result = read(&mut ctx, "DOM.getSearchResults", range.clone()).result.unwrap();
        assert_eq!(result["nodeIds"].as_array().unwrap().len(), 2);
        assert!(ctx.pending_events.iter().any(|event| event.method == "DOM.setChildNodes"
            && event.session_id == session && event.params["nodes"].as_array().unwrap().iter()
                .any(|node| node["nodeId"] == result["nodeIds"][1]
                    && node["attributes"] == json!(["href","two"]))));
        let discard = json!({"searchId":found["searchId"]});
        assert_eq!(read(&mut ctx, "DOM.discardSearchResults", discard).result, Some(json!({})));
        assert!(read(&mut ctx, "DOM.getSearchResults", range).error.is_some());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn remove_page_releases_per_page_connection_state() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        ctx.sessions.insert("s1".into(), page_id.clone());
        ctx.nav_events_emitted.insert(page_id.clone());
        ctx.binding_sessions.insert("only".into(), vec!["s1".into()]);
        ctx.binding_sessions.insert("shared".into(), vec!["s1".into(), "other".into()]);
        ctx.remove_page(&page_id);
        assert!(ctx.nav_events_emitted.is_empty());
        assert!(ctx.lifecycle_timestamps.is_empty());
        assert!(!ctx.binding_sessions.contains_key("only"));
        assert_eq!(ctx.binding_sessions["shared"], vec!["other".to_string()]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn heap_profiler_collect_garbage_reclaims_unreferenced_objects() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session = Some("heap-gc".to_string());
        ctx.sessions.insert(session.clone().unwrap(), page_id);
        ctx.get_session_page_mut(&session).unwrap().js.as_mut().unwrap().execute_script("gc-allocations",
            "globalThis.garbage = Array.from({length: 200000}, (_, i) => ({i}));",
        ).unwrap();
        let before = domains::runtime::handle("getHeapUsage", &json!({}), &mut ctx, &session)
            .await.unwrap()["usedSize"].as_u64().unwrap();
        ctx.get_session_page_mut(&session).unwrap().evaluate("globalThis.garbage = null");
        let response = dispatch(&CdpRequest {
            session_id: session.clone(),
            ..req("HeapProfiler.collectGarbage")
        }, &mut ctx).await;
        assert!(response.error.is_none(), "GC request failed: {:?}", response.error);
        let after = domains::runtime::handle("getHeapUsage", &json!({}), &mut ctx, &session)
            .await.unwrap()["usedSize"].as_u64().unwrap();
        assert!(after + 2 * 1024 * 1024 < before,
            "explicit GC must reclaim discarded objects: {before} -> {after}");
    }

    #[tokio::test]
    async fn audits_enable_returns_empty_success() {
        let mut ctx = CdpContext::new();
        let resp = dispatch(&req("Audits.enable"), &mut ctx).await;
        assert!(
            resp.error.is_none(),
            "Audits.enable should not error: {:?}",
            resp.error
        );
        assert_eq!(resp.result, Some(json!({})));
    }

    // CDP requires a `result` array on coverage-returning commands. Answering
    // with `{}` made coverage-v8 read `coverage.result` from nothing; report the
    // unsupported capability instead of an invalid success.
    #[tokio::test]
    async fn profiler_coverage_results_report_unsupported_instead_of_empty_object() {
        let mut ctx = CdpContext::new();
        for method in [
            "Profiler.takePreciseCoverage",
            "Profiler.getBestEffortCoverage",
        ] {
            let resp = dispatch(&req(method), &mut ctx).await;
            assert!(
                resp.error.is_some(),
                "{method} must not acknowledge unsupported coverage with {:?}",
                resp.result
            );
            let err = resp.error.unwrap();
            assert_eq!(err.code, -32601);
            assert!(
                err.message.contains("not supported"),
                "{method}: {}",
                err.message
            );
        }

        // These commands have no required result in CDP; clients still rely on
        // the connection-time and start/stop handshake succeeding.
        for method in [
            "Profiler.enable",
            "Profiler.startPreciseCoverage",
            "Profiler.stopPreciseCoverage",
        ] {
            let resp = dispatch(&req(method), &mut ctx).await;
            assert!(resp.error.is_none(), "{method}: {:?}", resp.error);
            assert_eq!(resp.result, Some(json!({})));
        }
    }

    // Playwright sends Page.setBypassCSP for every new page of a context
    // created with `bypassCSP: true`; an unknown-method error there fails
    // page creation outright (changedetection.io always sets it).
    #[tokio::test]
    async fn page_set_bypass_csp_returns_empty_success() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session = Some("bypass-csp".to_string());
        ctx.sessions.insert(session.clone().unwrap(), page_id);
        let resp = dispatch(
            &CdpRequest {
                session_id: session,
                params: json!({"enabled": true}),
                ..req("Page.setBypassCSP")
            },
            &mut ctx,
        )
        .await;
        assert!(
            resp.error.is_none(),
            "Page.setBypassCSP should not error: {:?}",
            resp.error
        );
        assert_eq!(resp.result, Some(json!({})));
    }

    #[tokio::test]
    async fn unknown_domain_still_errors() {
        let mut ctx = CdpContext::new();
        let resp = dispatch(&req("DefinitelyNotADomain.enable"), &mut ctx).await;
        let err = resp.error.expect("unknown domain must surface as error");
        assert_eq!(err.code, -32601);
        assert!(err.message.contains("Unknown domain"));
    }

    #[cfg(feature = "render")]
    #[tokio::test(flavor = "current_thread")]
    async fn read_only_runtime_calls_do_not_force_screencast_frames() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session_id = format!("{page_id}-session");
        ctx.sessions.insert(session_id.clone(), page_id);

        let start = CdpRequest {
            id: 2,
            method: "Page.startScreencast".into(),
            params: json!({}),
            session_id: Some(session_id.clone()),
        };
        let response = dispatch(&start, &mut ctx).await;
        assert!(response.error.is_none(), "start failed: {:?}", response.error);
        ctx.pending_events.clear();

        let evaluate = CdpRequest {
            id: 3,
            method: "Runtime.evaluate".into(),
            params: json!({"expression": "document.title", "returnByValue": true}),
            session_id: Some(session_id),
        };
        let response = dispatch(&evaluate, &mut ctx).await;
        assert!(response.error.is_none(), "evaluate failed: {:?}", response.error);
        assert!(
            ctx.pending_events
                .iter()
                .all(|event| event.method != "Page.screencastFrame"),
            "a read-only runtime call must not synchronously rasterize a frame"
        );
    }

    #[cfg(feature = "render")]
    #[tokio::test(flavor = "current_thread")]
    async fn mutating_commands_schedule_screencast_after_the_command_response() {
        let mut ctx = CdpContext::new();
        let page_id = ctx.create_page();
        let session_id = format!("{page_id}-session");
        ctx.sessions.insert(session_id.clone(), page_id);
        let session = Some(session_id.clone());

        let response = dispatch(
            &CdpRequest {
                id: 2,
                method: "Page.startScreencast".into(),
                params: json!({}),
                session_id: session.clone(),
            },
            &mut ctx,
        )
        .await;
        assert!(response.error.is_none(), "start failed: {:?}", response.error);
        ctx.pending_events.clear();

        let response = dispatch(
            &CdpRequest {
                id: 3,
                method: "Emulation.setDefaultBackgroundColorOverride".into(),
                params: json!({"color": {"r": 20, "g": 40, "b": 60}}),
                session_id: session.clone(),
            },
            &mut ctx,
        )
        .await;
        assert!(response.error.is_none(), "override failed: {:?}", response.error);
        assert!(ctx.pending_events.is_empty(), "frame must not delay the command response");
        assert!(ctx.screencasts[&session_id].autonomous_frame_pending);

        crate::domains::page::pump_screencast_frames(&mut ctx).await;
        assert!(ctx
            .pending_events
            .iter()
            .any(|event| event.method == "Page.screencastFrame"));
    }

    #[tokio::test]
    async fn send_message_to_target_unwraps_inner_call() {
        let mut ctx = CdpContext::new();
        let inner = json!({
            "id": 42,
            "method": "Browser.getVersion",
            "params": {},
        });
        let outer = CdpRequest {
            id: 99,
            method: "Target.sendMessageToTarget".into(),
            params: json!({
                "sessionId": "sess-1",
                "message": inner.to_string(),
            }),
            session_id: None,
        };

        let resp = dispatch(&outer, &mut ctx).await;
        assert!(
            resp.error.is_none(),
            "wrapper must succeed: {:?}",
            resp.error
        );
        assert_eq!(resp.id, 99);
        assert_eq!(resp.result, Some(json!({})));

        // headless_chrome reads the inner response from the
        // receivedMessageFromTarget event, not from the wrapper response.
        let evt = ctx
            .pending_events
            .iter()
            .find(|e| e.method == "Target.receivedMessageFromTarget")
            .expect("receivedMessageFromTarget event must be emitted");
        assert_eq!(evt.params["sessionId"], "sess-1");
        let inner_msg = evt.params["message"].as_str().expect("message is a string");
        let parsed: serde_json::Value = serde_json::from_str(inner_msg).unwrap();
        assert_eq!(parsed["id"], 42);
        // Browser.getVersion returns a populated result object, not an error.
        assert!(
            parsed.get("result").is_some(),
            "inner response carries result"
        );
        assert!(
            parsed.get("error").is_none(),
            "inner response is not an error"
        );
    }

    #[cfg(feature = "stealth")]
    #[tokio::test]
    async fn get_version_reports_the_stealth_platform_user_agent() {
        let mut bctx = BrowserContext::with_options("default".into(), None, true);
        bctx.stealth_platform = obscura_net::StealthPlatform::Windows;
        let mut ctx = CdpContext::new_with_shared_context(Arc::new(bctx));
        let req = CdpRequest {
            id: 1,
            method: "Browser.getVersion".into(),
            params: json!({}),
            session_id: None,
        };
        let resp = dispatch(&req, &mut ctx).await;
        assert_eq!(
            resp.result.unwrap()["userAgent"],
            obscura_net::StealthPlatform::Windows.user_agent()
        );
    }

    #[tokio::test]
    async fn send_message_to_target_rejects_invalid_message() {
        let mut ctx = CdpContext::new();
        let outer = CdpRequest {
            id: 5,
            method: "Target.sendMessageToTarget".into(),
            params: json!({
                "sessionId": "sess-1",
                "message": "{not valid json",
            }),
            session_id: None,
        };
        let resp = dispatch(&outer, &mut ctx).await;
        let err = resp.error.expect("malformed inner messages must error");
        assert_eq!(err.code, -32700);
    }

}
