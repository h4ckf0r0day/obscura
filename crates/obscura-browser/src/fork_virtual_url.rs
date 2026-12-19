//! Fork-only: adopt a URL the page routed to itself.
//!
//! A single page app answers a click by calling `history.pushState` and
//! rendering the next view in place. `bootstrap.js` tracks that in
//! `__virtualUrl` so `location.href` reads correctly, but nothing on the Rust
//! side ever looked at it, so the page had moved on while `page.url()` still
//! reported the old document. To a CDP client that is a click that did nothing,
//! and `tools/ab/clicklocal.mjs` reports it as `spa route: FAILED`.
//!
//! Ported from fork commit `d7dca7a`. Kept out of `page.rs` so an upstream
//! rewrite of that file does not touch it; Rust allows an inherent impl in any
//! module of the defining crate, so the call site still reads
//! `self.sync_virtual_url()`.

use url::Url;
use obscura_js::runtime::HistoryUpdate;

use crate::page::Page;

/// HTML Living Standard "can have its URL rewritten":
/// https://html.spec.whatwg.org/multipage/nav-history-apis.html#can-have-its-url-rewritten
pub(crate) fn can_rewrite_document_url(current: &Url, target: &Url) -> bool {
    if current.scheme() != target.scheme()
        || current.username() != target.username()
        || current.password() != target.password()
        || current.host() != target.host()
        || current.port_or_known_default() != target.port_or_known_default()
    {
        return false;
    }
    match target.scheme() {
        "http" | "https" => true,
        "file" => current.path() == target.path(),
        _ => current.path() == target.path() && current.query() == target.query(),
    }
}

impl Page {
    /// Adopt a URL the page routed to itself, without fetching anything.
    ///
    /// Returns whether the URL changed.
    pub fn sync_virtual_url(&mut self) -> bool {
        let Some(js) = self.js.as_mut() else {
            return false;
        };
        let Ok(value) = js.take_history_update() else {
            return false;
        };
        self.adopt_virtual_url(value)
    }

    /// Flush history mutations before replacing a document, without adopting
    /// a Location setter's uncommitted navigation preview.
    pub fn sync_history_updates(&mut self) -> bool {
        let Some(js) = self.js.as_mut() else { return false; };
        let Ok(value) = js.take_history_update() else { return false; };
        if !matches!(&value, HistoryUpdate::Entries { .. }) { return false; }
        self.adopt_virtual_url(value)
    }

    fn adopt_virtual_url(&mut self, value: HistoryUpdate) -> bool {
        let virtual_url = match &value {
            HistoryUpdate::Url(url) | HistoryUpdate::Entries { url, .. } => url,
        };
        if virtual_url.is_empty() {
            return false;
        };
        let Ok(parsed) = Url::parse(virtual_url) else {
            return false;
        };
        let Some(current) = self.url.as_ref() else {
            return false;
        };
        // Enforce HTML "can have its URL rewritten" so opaque-origin documents
        // (data:, about:blank, file:) or cross-scheme URLs (blob: -> https:)
        // cannot escalate Page.url or ObscuraState.url into another origin.
        if !can_rewrite_document_url(current, &parsed) {
            return false;
        }
        let changed = current != &parsed;
        if matches!(&value, HistoryUpdate::Entries { .. }) {
            if !self.apply_history_update(value) {
                return false;
            }
            self.url = Some(parsed);
            let url = self.url_string();
            if let Some(js) = &self.js {
                js.set_url(&url);
            }
            self.sync_js_session_history();
        } else if changed {
            self.url = Some(parsed);
            let url = self.url_string();
            if let Some(js) = &self.js {
                js.set_url(&url);
            }
            self.push_same_document_history(url);
        }
        changed
    }
}
