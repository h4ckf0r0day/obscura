//! Native half of the page `WebSocket`.
//!
//! Each socket is one background task that owns the connection. Page script
//! talks to it through a resource: commands go in over a channel, and the
//! task's events come back through `op_websocket_next_event`, which the shim in
//! `bootstrap.js` awaits in a loop. Closing the resource (explicitly, or when
//! the runtime that owns it is dropped on navigation) ends the task.
//!
//! The resource table belongs to the page's runtime and is shared by every
//! frame realm in it, so it cannot say when one frame's document goes away.
//! Each socket therefore also registers an abort signal with the realm that
//! created it, and discarding that frame fires it.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use deno_core::{op2, AsyncRefCell, CancelFuture, CancelHandle, OpState, RcRef, Resource, ToJsBuffer};
use futures_util::{SinkExt, StreamExt};
use obscura_net::websocket::{WebSocketConnection, WebSocketFailure, WebSocketFrame};
use obscura_net::{ObscuraHttpClient, ObscuraNetError};
use tokio::sync::{mpsc, Notify};

use crate::ops::{frame_state, glob_match, ObscuraState};

/// The client a page's requests go through. A stealth page keeps its sockets
/// on the stealth transport, as it does its fetches.
#[derive(Clone)]
enum Transport {
    Plain(Arc<ObscuraHttpClient>),
    #[cfg(feature = "stealth")]
    Stealth(Arc<obscura_net::StealthHttpClient>),
}

impl Transport {
    fn of(state: &ObscuraState) -> Option<Self> {
        #[cfg(feature = "stealth")]
        if let Some(client) = &state.stealth_client {
            return Some(Self::Stealth(client.clone()));
        }
        state.http_client.clone().map(Self::Plain)
    }

    async fn connect(
        &self,
        url: &url::Url,
        origin: Option<&str>,
        user_agent: Option<&str>,
        protocols: &[String],
    ) -> Result<WebSocketConnection, ObscuraNetError> {
        match self {
            Self::Plain(client) => client.connect_websocket(url, origin, user_agent, protocols).await,
            #[cfg(feature = "stealth")]
            Self::Stealth(client) => client.connect_websocket(url, origin, user_agent, protocols).await,
        }
    }
}

impl ObscuraState {
    /// Close every socket this realm opened. Called when its document is
    /// discarded: a removed or navigated frame must not keep talking.
    pub(crate) fn abort_websockets(&mut self) {
        for abort in self.websocket_aborts.drain(..) {
            if let Some(abort) = abort.upgrade() {
                abort.notify_one();
            }
        }
    }
}

/// How long a closing handshake may wait for the server's Close frame before
/// the connection is dropped and reported as unclean.
const CLOSE_HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

enum Command {
    Text(String),
    Binary(Vec<u8>),
    Close { code: Option<u16>, reason: String },
}

/// One thing that happened to the socket, in the order it happened.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSocketEvent {
    /// `open`, `text`, `binary`, `error` or `close`. `close` is always last.
    kind: &'static str,
    text: Option<String>,
    data: Option<ToJsBuffer>,
    protocol: Option<String>,
    extensions: Option<String>,
    code: u16,
    reason: String,
    was_clean: bool,
}

impl WebSocketEvent {
    fn new(kind: &'static str) -> Self {
        Self { kind, text: None, data: None, protocol: None, extensions: None, code: 0, reason: String::new(), was_clean: false }
    }

    fn close(code: u16, reason: String, was_clean: bool) -> Self {
        Self { code, reason, was_clean, ..Self::new("close") }
    }

    fn error(message: String) -> Self {
        Self { text: Some(message), ..Self::new("error") }
    }
}

struct WebSocketResource {
    commands: mpsc::UnboundedSender<Command>,
    events: AsyncRefCell<mpsc::UnboundedReceiver<WebSocketEvent>>,
    /// Bytes handed to `send()` that the task has not written yet.
    buffered: Arc<AtomicUsize>,
    cancel: CancelHandle,
}

impl Resource for WebSocketResource {
    fn name(&self) -> std::borrow::Cow<'_, str> {
        "webSocket".into()
    }

    // Dropping `commands` with the resource is what stops the task.
    fn close(self: Rc<Self>) {
        self.cancel.cancel();
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_socket(
    client: Option<Transport>,
    url: url::Url,
    origin: Option<String>,
    user_agent: Option<String>,
    protocols: Vec<String>,
    refusal: Option<String>,
    mut commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::UnboundedSender<WebSocketEvent>,
    buffered: Arc<AtomicUsize>,
    abort: Arc<Notify>,
) {
    // A failed connection is reported as `error` then an unclean `close` with
    // code 1006, and nothing about why reaches the page: that is the spec's
    // guard against using a socket to probe the network.
    let fail = |message: String| {
        let _ = events.send(WebSocketEvent::error(message));
        let _ = events.send(WebSocketEvent::close(1006, String::new(), false));
    };
    if let Some(refusal) = refusal {
        return fail(refusal);
    }
    let Some(client) = client else {
        return fail("No network client is attached to this page".into());
    };

    let connecting = client.connect(&url, origin.as_deref(), user_agent.as_deref(), &protocols);
    tokio::pin!(connecting);
    let connection = loop {
        tokio::select! {
            connection = &mut connecting => break connection,
            () = abort.notified() => {
                return fail("The document that opened this WebSocket was discarded".into());
            }
            command = commands.recv() => match command {
                // `send()` before `open` throws in the page, so only a close
                // or a dropped socket can arrive while connecting.
                Some(Command::Close { .. }) | None => {
                    return fail("WebSocket is closed before the connection is established".into());
                }
                Some(_) => {}
            },
        }
    };
    let connection = match connection {
        Ok(connection) => connection,
        Err(error) => return fail(error.to_string()),
    };
    let _ = events.send(WebSocketEvent {
        protocol: Some(connection.protocol),
        extensions: Some(connection.extensions),
        ..WebSocketEvent::new("open")
    });

    let (mut sink, mut stream) = (connection.sink, connection.source);
    let mut close_deadline: Option<tokio::time::Instant> = None;
    loop {
        let close_timeout = async {
            match close_deadline {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            command = commands.recv(), if close_deadline.is_none() => {
                let sent = match command {
                    Some(Command::Text(text)) => {
                        let bytes = text.len();
                        let sent = sink.send(WebSocketFrame::Text(text)).await;
                        if sent.is_ok() {
                            buffered.fetch_sub(bytes, Ordering::Relaxed);
                        }
                        sent
                    }
                    Some(Command::Binary(data)) => {
                        let bytes = data.len();
                        let sent = sink.send(WebSocketFrame::Binary(data)).await;
                        if sent.is_ok() {
                            buffered.fetch_sub(bytes, Ordering::Relaxed);
                        }
                        sent
                    }
                    Some(Command::Close { code, reason }) => {
                        close_deadline = Some(tokio::time::Instant::now() + CLOSE_HANDSHAKE_TIMEOUT);
                        sink.send(WebSocketFrame::Close(code.map(|code| (code, reason)))).await
                    }
                    // The page dropped the socket (navigation or teardown).
                    None => {
                        let _ = sink.send(WebSocketFrame::Close(None)).await;
                        return;
                    }
                };
                // A write that fails leaves its bytes counted in
                // `bufferedAmount`: they were never transmitted.
                match sent {
                    Ok(()) => {}
                    Err(WebSocketFailure::Disconnected) => {
                        let _ = events.send(WebSocketEvent::close(1006, String::new(), false));
                        return;
                    }
                    Err(WebSocketFailure::Failed(message)) => return fail(message),
                }
            }
            // The frame that owns this socket went away. 1001 is "going away",
            // which is what a browser sends when a document is unloaded.
            () = abort.notified() => {
                let _ = sink.send(WebSocketFrame::Close(Some((1001, String::new())))).await;
                let _ = events.send(WebSocketEvent::close(1001, String::new(), false));
                return;
            }
            message = stream.next() => match message {
                Some(Ok(WebSocketFrame::Text(text))) => {
                    let _ = events.send(WebSocketEvent { text: Some(text), ..WebSocketEvent::new("text") });
                }
                Some(Ok(WebSocketFrame::Binary(data))) => {
                    let _ = events.send(WebSocketEvent { data: Some(data.into()), ..WebSocketEvent::new("binary") });
                }
                Some(Ok(WebSocketFrame::Close(frame))) => {
                    // The library has queued the Close reply; flushing sends it.
                    let _ = sink.flush().await;
                    // 1005: the peer's Close frame carried no status code.
                    let (code, reason) = frame.unwrap_or((1005, String::new()));
                    let _ = events.send(WebSocketEvent::close(code, reason, true));
                    return;
                }
                // The transport went away without a closing handshake. That is
                // an unclean close, not a protocol failure, so no `error` fires.
                Some(Err(WebSocketFailure::Disconnected)) => {
                    let _ = events.send(WebSocketEvent::close(1006, String::new(), false));
                    return;
                }
                Some(Err(WebSocketFailure::Failed(message))) => return fail(message),
                None => {
                    let _ = events.send(WebSocketEvent::close(1006, String::new(), false));
                    return;
                }
            },
            () = close_timeout => {
                let _ = events.send(WebSocketEvent::close(1006, String::new(), false));
                return;
            }
        }
    }
}

/// Start connecting and return the socket's resource id. The outcome arrives
/// as the first event: `open`, or `error` followed by `close`.
#[op2]
#[smi]
pub fn op_websocket_create(
    state: &mut OpState,
    #[string] url: String,
    #[string] origin: String,
    #[string] user_agent: String,
    #[serde] protocols: Vec<String>,
    #[smi] frame_id: u32,
) -> Result<u32, deno_error::JsErrorBox> {
    let parsed = url::Url::parse(&url).map_err(|error| deno_error::JsErrorBox::generic(error.to_string()))?;
    // The realm whose `WebSocket` this is, not the page and not whoever
    // called the constructor: a frame's socket belongs to the frame, and has
    // to end with it.
    let realm = frame_state(state, frame_id);
    let abort = Arc::new(Notify::new());
    let (client, refusal) = {
        let mut realm = realm.borrow_mut();
        let blocked = realm
            .blocked_urls
            .iter()
            .any(|pattern| pattern == "*" || url.contains(pattern.as_str()) || glob_match(pattern, &url));
        realm.websocket_aborts.retain(|abort| abort.strong_count() > 0);
        realm.websocket_aborts.push(Arc::downgrade(&abort));
        (Transport::of(&realm), blocked.then(|| format!("{url} is blocked")))
    };
    let (commands, command_receiver) = mpsc::unbounded_channel();
    let (event_sender, events) = mpsc::unbounded_channel();
    let buffered = Arc::new(AtomicUsize::new(0));
    // An opaque origin is sent as the literal `null`, as browsers do.
    let origin = (!origin.is_empty()).then_some(origin);
    let user_agent = (!user_agent.is_empty()).then_some(user_agent);
    let task = run_socket(client, parsed, origin, user_agent, protocols, refusal, command_receiver, event_sender.clone(), buffered.clone(), abort);
    match tokio::runtime::Handle::try_current() {
        Ok(runtime) => {
            runtime.spawn(task);
        }
        // Without a runtime nothing can drive the connection: fail it the way
        // an unreachable server would.
        Err(_) => {
            drop(task);
            let _ = event_sender.send(WebSocketEvent::error("No async runtime is available".into()));
            let _ = event_sender.send(WebSocketEvent::close(1006, String::new(), false));
        }
    }
    Ok(state.resource_table.add(WebSocketResource {
        commands,
        events: AsyncRefCell::new(events),
        buffered,
        cancel: CancelHandle::new(),
    }))
}

/// The socket's next event, or `None` once it has closed or been destroyed.
#[op2]
#[serde]
pub async fn op_websocket_next_event(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: u32,
) -> Option<WebSocketEvent> {
    let resource = state.borrow().resource_table.get::<WebSocketResource>(rid).ok()?;
    let cancel = RcRef::map(&resource, |resource| &resource.cancel);
    let mut events = RcRef::map(&resource, |resource| &resource.events).borrow_mut().await;
    events.recv().or_cancel(cancel).await.ok().flatten()
}

/// Queue a message. `false` means the connection task has already ended and
/// took nothing: the caller still owes the page those bytes in
/// `bufferedAmount`.
fn send(state: &mut OpState, rid: u32, bytes: usize, command: Command) -> bool {
    let Ok(resource) = state.resource_table.get::<WebSocketResource>(rid) else { return false };
    resource.buffered.fetch_add(bytes, Ordering::Relaxed);
    if resource.commands.send(command).is_err() {
        resource.buffered.fetch_sub(bytes, Ordering::Relaxed);
        return false;
    }
    true
}

#[op2(fast)]
pub fn op_websocket_send_text(state: &mut OpState, #[smi] rid: u32, #[string] text: String) -> bool {
    send(state, rid, text.len(), Command::Text(text))
}

#[op2(fast)]
pub fn op_websocket_send_binary(state: &mut OpState, #[smi] rid: u32, #[buffer] data: &[u8]) -> bool {
    send(state, rid, data.len(), Command::Binary(data.to_vec()))
}

#[op2(fast)]
#[smi]
pub fn op_websocket_buffered_amount(state: &mut OpState, #[smi] rid: u32) -> u32 {
    state
        .resource_table
        .get::<WebSocketResource>(rid)
        .map(|resource| resource.buffered.load(Ordering::Relaxed).min(u32::MAX as usize) as u32)
        .unwrap_or(0)
}

/// Begin the closing handshake. `code` is negative when the page gave none.
#[op2(fast)]
pub fn op_websocket_close(state: &mut OpState, #[smi] rid: u32, code: i32, #[string] reason: String) {
    if let Ok(resource) = state.resource_table.get::<WebSocketResource>(rid) {
        let _ = resource.commands.send(Command::Close { code: u16::try_from(code).ok(), reason });
    }
}

/// Release the socket once its `close` event has been delivered.
#[op2(fast)]
pub fn op_websocket_destroy(state: &mut OpState, #[smi] rid: u32) {
    if let Ok(resource) = state.resource_table.take_any(rid) {
        resource.close();
    }
}
