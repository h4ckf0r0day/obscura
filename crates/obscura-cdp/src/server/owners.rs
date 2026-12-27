//! One connection, one protocol receiver, and at most one pristine spare.
//! Only Rust metadata travels. Each owner drives its own current-thread
//! Tokio runtime even while awaiting a transfer, servicing pooled sockets.
use super::*;
use obscura_browser::{NavigationSeed, Page, ParkedDocument};
use obscura_js::runtime::WaitingJsRuntime;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::thread::{self, ThreadId};

pub(super) type Route = Arc<Mutex<ThreadId>>;
static PAIRS: AtomicUsize = AtomicUsize::new(0);

pub(super) struct Permit;
impl Permit {
    #[allow(deprecated)] // fetch_update also works on older toolchains
    pub(super) fn acquire() -> Option<Self> {
        let limit = std::env::var("OBSCURA_PARALLEL_RUNTIME")
            .ok()?
            .parse::<usize>()
            .ok()?
            .min(16);
        PAIRS
            .fetch_update(Ordering::AcqRel, Ordering::Relaxed, |n| {
                (n < limit).then_some(n + 1)
            })
            .ok()
            .map(|_| Self)
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        PAIRS.fetch_sub(1, Ordering::Release);
    }
}

pub(super) struct Session<P = Page> {
    pub(super) ctx: CdpContext<P>,
    pub(super) rx: mpsc::UnboundedReceiver<ServerMessage>,
    pub(super) intercept_rx: Option<mpsc::UnboundedReceiver<obscura_js::ops::InterceptedRequest>>,
    pub(super) intercepted_paused: HashMap<String, PausedIntercept>,
    pub(super) deferred: VecDeque<ServerMessage>,
    pub(super) connection_reply_tx: Option<mpsc::UnboundedSender<String>>,
}
impl<P> Session<P> {
    fn map<Q>(self, f: impl FnMut(P) -> Q) -> Session<Q> {
        Session {
            ctx: self.ctx.map_pages(f),
            rx: self.rx,
            intercept_rx: self.intercept_rx,
            intercepted_paused: self.intercepted_paused,
            deferred: self.deferred,
            connection_reply_tx: self.connection_reply_tx,
        }
    }
}
pub(super) enum Transfer {
    Prepare,
    Navigate(Box<Session<NavigationSeed>>, CdpMessage),
    Commit,
    Restore {
        session: Box<Session<NavigationSeed>>,
        stopped: bool,
    },
}

pub(super) struct Owner {
    peer: mpsc::UnboundedSender<Transfer>,
    inbox: mpsc::UnboundedReceiver<Transfer>,
    route: Route,
    started: bool,
    early_prepare: bool,
}

impl Owner {
    pub(super) fn should_switch(&mut self, page: &Page, request: &CdpRequest) -> bool {
        if request.method != "Page.navigate" || page.intercept_enabled {
            return false;
        }
        let Some(url) = request
            .params
            .get("url")
            .and_then(|s| s.as_str())
            .and_then(|s| url::Url::parse(s).ok())
        else {
            return false;
        };
        if !matches!(url.scheme(), "http" | "https")
            || page.url.as_ref().is_some_and(|old| {
                old[..url::Position::AfterQuery] == url[..url::Position::AfterQuery]
                    && old.fragment() != url.fragment()
            })
        {
            return false;
        }
        // The first request uses the ordinary path. Build the first spare
        // concurrently with that request, never ahead of client demand.
        if !self.started {
            self.started = self.peer.send(Transfer::Prepare).is_ok();
            return false;
        }
        !self.peer.is_closed()
            && page.http_client.active_requests() == 0
            && page.js.as_ref().is_some_and(|js| js.can_park_for_navigation())
    }

    fn activate(&self) {
        *self.route.lock().unwrap() = thread::current().id();
    }

    fn prepare_spare(&self) -> Option<WaitingJsRuntime> {
        if self.early_prepare {
            WaitingJsRuntime::try_prepare()
        } else {
            Some(WaitingJsRuntime::prepare())
        }
    }

    async fn run(mut self, mut active: Option<Session>, shutdown: Arc<Notify>) {
        // deno_unsync expects every task spawned by a page to stay on this thread.
        assert_eq!(
            tokio::runtime::Handle::current().runtime_flavor(),
            tokio::runtime::RuntimeFlavor::CurrentThread
        );
        let mut parked: Option<ParkedDocument> = None;
        let mut spare = None;
        loop {
            if let Some(session) = active.take() {
                let Some((session, command)) = Box::pin(super::drive_session(
                    session,
                    shutdown.clone(),
                    Some(&mut self),
                ))
                .await
                else {
                    return;
                };
                let packet = session.map(|page| {
                    let (seed, previous) = page.park_for_navigation();
                    parked = Some(previous);
                    seed
                });
                if self
                    .peer
                    .send(Transfer::Navigate(Box::new(packet), command))
                    .is_err()
                {
                    return;
                }
                // The incoming owner is now requesting the next document.
                // Overlap its pre-commit work with a single pristine restore.
                // The old document remains intact until Commit or Restore.
                if self.early_prepare {
                    debug_assert!(spare.is_none());
                    spare = WaitingJsRuntime::try_prepare();
                    tracing::debug!(
                        prepared = spare.is_some(),
                        "parallel runtime early preparation"
                    );
                }
            }

            match self.inbox.recv().await {
                None => return,
                Some(Transfer::Prepare | Transfer::Commit) => {
                    // Commit can arrive while the other owner is still loading
                    // scripts. No retired V8 handle ever leaves this thread.
                    drop(parked.take());
                    if spare.is_none() {
                        spare = self.prepare_spare();
                    }
                }
                Some(Transfer::Restore {
                    session: packet,
                    stopped,
                }) => {
                    self.activate();
                    // A failed navigation leaves the other owner responsible
                    // for the next standby. Discard this unbound speculation.
                    drop(spare.take());
                    active = Some(packet.map(|seed| {
                        let mut page =
                            Page::restore_parked(seed, parked.take().expect("one parked document"));
                        if stopped {
                            page.stop_loading();
                        }
                        page
                    }));
                    tracing::debug!("parallel runtime restored provisional navigation");
                }
                Some(Transfer::Navigate(packet, command)) => {
                    self.activate();
                    // At capacity, Page::init_js constructs on demand after
                    // receiving the response, without delaying the request.
                    let standby = spare.is_some();
                    debug_assert!(parked.is_none() && (standby || self.early_prepare));
                    let mut session =
                        packet.map(|seed| Page::from_navigation_seed(seed, spare.take()));
                    let stopped = super::process_navigation(
                        &command.text,
                        &mut session.ctx,
                        &command.reply_tx,
                        &mut session.rx,
                        &mut session.intercept_rx,
                        &mut session.intercepted_paused,
                        &mut session.deferred,
                        true,
                        Some(self.peer.clone()),
                    )
                    .await;
                    let page = &session.ctx.pages[0];
                    if page.with_dom(|_| ()).is_none() {
                        // A rejected response or pre-commit cancellation has
                        // no replacement DOM. Resume the original live realm.
                        let packet = session.map(Page::return_uncommitted);
                        if self
                            .peer
                            .send(Transfer::Restore {
                                session: Box::new(packet),
                                stopped,
                            })
                            .is_err()
                        {
                            return;
                        }
                        spare = self.prepare_spare();
                    } else {
                        tracing::debug!(standby = standby, "parallel runtime accepted navigation");
                        active = Some(session);
                    }
                }
            }
        }
    }
}

pub(super) struct PeerGuard {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Drop for PeerGuard {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(super) async fn run_pair(session: Session, shutdown: Arc<Notify>, route: Route) {
    let early = std::env::var("OBSCURA_EARLY_PREPARE").as_deref() == Ok("1");
    run_pair_with_policy(session, shutdown, route, early).await;
}

async fn run_pair_with_policy(
    session: Session,
    shutdown: Arc<Notify>,
    route: Route,
    early_prepare: bool,
) {
    let (to_peer, peer_inbox) = mpsc::unbounded_channel();
    let (to_main, main_inbox) = mpsc::unbounded_channel();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let peer = Owner {
        peer: to_main,
        inbox: peer_inbox,
        route: route.clone(),
        started: true,
        early_prepare,
    };
    let peer_shutdown = shutdown.clone();
    let (ready, started) = tokio::sync::oneshot::channel::<()>();
    let thread = thread::Builder::new()
        .name("obscura-cdp-spare".into())
        .stack_size(CDP_CONN_STACK_BYTES)
        .spawn(move || {
            // The op driver requires a dedicated current-thread executor.
            // Handle::block_on of the other owner would still spawn there.
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(error) => {
                    tracing::error!("spare runtime build failed: {error}");
                    return;
                }
            };
            let local = tokio::task::LocalSet::new();
            if ready.send(()).is_err() {
                return;
            }
            local.block_on(&rt, async move {
                tokio::select! {
                    _ = stopped => {}
                    _ = peer.run(None, peer_shutdown) => {}
                }
            });
        });
    let Ok(thread) = thread else {
        super::drive_session(session, shutdown, None).await;
        return;
    };
    let _guard = PeerGuard {
        stop: Some(stop),
        thread: Some(thread),
    };
    if started.await.is_err() {
        super::drive_session(session, shutdown, None).await;
        return;
    }
    let main = Owner {
        peer: to_peer,
        inbox: main_inbox,
        route,
        started: false,
        early_prepare,
    };
    tokio::select! {
        _ = shutdown.notified() => {}
        _ = main.run(Some(session), shutdown.clone()) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test(flavor = "current_thread")]
    async fn parallel_owner_handoff_restores_failed_request_and_keeps_session() {
        check_handoff(false).await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn parallel_owner_early_prepare_preserves_rollback_and_session() {
        check_handoff(true).await;
    }

    async fn check_handoff(early_prepare: bool) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let http = tokio::spawn(async move {
            for _ in 0..8 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    let mut buf = [0; 512];
                    let n = socket.read(&mut buf).await.unwrap();
                    assert!(n > 0);
                    request.extend_from_slice(&buf[..n]);
                }
                let (status, body) = if request.starts_with(b"GET /fail ") {
                    ("404 Not Found", "")
                } else if request.starts_with(b"GET /payload ") {
                    ("200 OK", "ready")
                } else {
                    ("200 OK", "<body><script>globalThis.counter=(globalThis.counter||0)+1;sessionStorage.n=Number(sessionStorage.n||0)+1;</script></body>")
                };
                let response = format!("HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let local = tokio::task::LocalSet::new();
        local.run_until(async move {
            let context = obscura_browser::BrowserContext::with_storage_and_network(
                "parallel-test".into(), None, false, None, None, true,
            );
            let (tx, rx) = mpsc::unbounded_channel();
            let (reply_tx, mut replies) = mpsc::unbounded_channel();
            let mut session = new_session(rx, Arc::new(context), Default::default());
            let target = session.ctx.create_page();
            session.ctx.attach_session("driver".into(), target);
            let initial = thread::current().id();
            let route = Arc::new(Mutex::new(initial));
            let task = tokio::task::spawn_local(run_pair_with_policy(
                session, Arc::new(Notify::new()), route.clone(), early_prepare,
            ));
            tx.send(ServerMessage::NewConnection { reply_tx: reply_tx.clone() }).unwrap();
            replies.recv().await.unwrap();
            let send = |id, method: &str, params: Value| {
                let text = json!({"sessionId":"driver","id":id,"method":method,"params":params}).to_string();
                tx.send(ServerMessage::Cdp(CdpMessage {text, reply_tx:reply_tx.clone()})).unwrap();
            };
            for (i, path) in ["one", "two", "fail", "three"].into_iter().enumerate() {
                let id = 10 + 2 * i;
                send(id, "Page.navigate", json!({"url":format!("{origin}/{path}")}));
                let mut next = async |expected: usize| {
                    loop {
                        let reply = tokio::time::timeout(Duration::from_secs(5), replies.recv())
                            .await.unwrap().unwrap();
                        let reply: Value = serde_json::from_str(&reply).unwrap();
                        if reply["id"] == expected { break reply; }
                    }
                };
                let response = next(id).await;
                assert_eq!(response.get("error").is_some(), path == "fail", "{response}");
                // Force the Deno async op driver to poll fetch and a timer on both owners.
                send(id+1, "Runtime.evaluate", json!({
                    "expression": "fetch('/payload').then(r=>r.text()).then(body=>new Promise(resolve=>setTimeout(()=>resolve(body==='ready' && [location.pathname,counter++,sessionStorage.n].join(',')), 1)))",
                    "awaitPromise": true, "returnByValue": true
                }));
                let state = next(id+1).await;
                assert_eq!(state["result"]["result"]["value"],
                    ["/one,1,1", "/two,1,2", "/two,2,2", "/three,1,3"][i], "{state}");
                assert_eq!(*route.lock().unwrap() == initial, i == 0 || i == 3);
            }
            drop(tx);
            tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap();
            http.await.unwrap();
        }).await;
    }
}
