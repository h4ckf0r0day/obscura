//! Client transport for a page's `WebSocket`.
//!
//! The handshake goes through the same policy as an HTTP request made by the
//! page: the private-network guard is applied to the addresses actually
//! dialled, the tracker blocklist and the context proxy are honoured, and the
//! context cookie jar supplies and receives cookies. Only the framing after the
//! upgrade is specific to WebSockets.
//!
//! There are two transports, as there are for HTTP. `ObscuraHttpClient` dials
//! with rustls. `StealthHttpClient` sends the upgrade through its `wreq`
//! client, so a secure socket presents the same TLS fingerprint, proxy and
//! resolver as every other request that client makes. Both hand back the same
//! `WebSocketConnection`, so nothing above this module knows which one ran.

use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

use futures_util::future::{ready, select_ok, BoxFuture};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{header, HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use url::Url;

use crate::client::{
    configured_root_paths, env_allows_private_network, is_forbidden_ip, validate_url,
    ObscuraHttpClient, ObscuraNetError,
};

/// Any connected byte stream: plain TCP, TLS, or either of those inside a
/// proxy tunnel.
pub trait WebSocketIo: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> WebSocketIo for T {}

type TungsteniteStream = tokio_tungstenite::WebSocketStream<Box<dyn WebSocketIo>>;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::Error as TungsteniteError;
use tokio_tungstenite::tungstenite::Message;

/// A message as the page sees it. Pings and pongs never leave this module.
#[derive(Debug, PartialEq, Eq)]
pub enum WebSocketFrame {
    Text(String),
    Binary(Vec<u8>),
    /// A Close frame, with its status code and reason when it carries one.
    Close(Option<(u16, String)>),
}

/// Why a read or a write on an open connection did not succeed.
#[derive(Debug, PartialEq, Eq)]
pub enum WebSocketFailure {
    /// The transport went away without a closing handshake.
    Disconnected,
    /// The peer broke the protocol, or a message was over the size limit.
    Failed(String),
}

pub type WebSocketSink = Pin<Box<dyn Sink<WebSocketFrame, Error = WebSocketFailure> + Send>>;
pub type WebSocketSource = Pin<Box<dyn Stream<Item = Result<WebSocketFrame, WebSocketFailure>> + Send>>;

/// An established connection and what the server selected during the upgrade.
pub struct WebSocketConnection {
    pub sink: WebSocketSink,
    pub source: WebSocketSource,
    /// The subprotocol the server chose, or empty.
    pub protocol: String,
    /// The `Sec-WebSocket-Extensions` the server accepted, or empty.
    pub extensions: String,
}

fn tungstenite_halves(stream: TungsteniteStream) -> (WebSocketSink, WebSocketSource) {
    let failure = |error: TungsteniteError| match error {
        TungsteniteError::ConnectionClosed
        | TungsteniteError::AlreadyClosed
        | TungsteniteError::Io(_)
        | TungsteniteError::Protocol(
            tokio_tungstenite::tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
        ) => WebSocketFailure::Disconnected,
        other => WebSocketFailure::Failed(other.to_string()),
    };
    let (sink, source) = stream.split();
    let sink = sink.sink_map_err(failure).with(|frame: WebSocketFrame| {
        ready(Ok::<_, WebSocketFailure>(match frame {
            WebSocketFrame::Text(text) => Message::text(text),
            WebSocketFrame::Binary(data) => Message::binary(data),
            WebSocketFrame::Close(frame) => Message::Close(
                frame.map(|(code, reason)| CloseFrame { code: CloseCode::from(code), reason: reason.into() }),
            ),
        }))
    });
    let source = source.filter_map(move |message| {
        ready(match message {
            Ok(Message::Text(text)) => Some(Ok(WebSocketFrame::Text(text.as_str().to_owned()))),
            Ok(Message::Binary(data)) => Some(Ok(WebSocketFrame::Binary(data.to_vec()))),
            Ok(Message::Close(frame)) => Some(Ok(WebSocketFrame::Close(
                frame.map(|frame| (u16::from(frame.code), frame.reason.as_str().to_owned())),
            ))),
            // The library answers a ping on the next read or write.
            Ok(_) => None,
            Err(error) => Some(Err(failure(error))),
        })
    });
    (Box::pin(sink), Box::pin(source))
}

/// Largest message a page may receive. Matches the response-body cap scripted
/// fetches use, so a socket cannot be a way around it.
const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

impl ObscuraHttpClient {
    /// Open a WebSocket for a document whose serialized origin is `origin`.
    ///
    /// `user_agent` is the page's own `navigator.userAgent`. The upgrade must
    /// carry that exact string so the socket cannot disagree with the identity
    /// the page presents; without one, the client's configured agent is used.
    pub async fn connect_websocket(
        &self,
        url: &Url,
        origin: Option<&str>,
        user_agent: Option<&str>,
        protocols: &[String],
    ) -> Result<WebSocketConnection, ObscuraNetError> {
        let secure = match url.scheme() {
            "ws" => false,
            "wss" => true,
            other => {
                return Err(ObscuraNetError::Network(format!(
                    "Forbidden URL scheme '{other}' - a WebSocket needs ws or wss"
                )))
            }
        };
        let host = url
            .host_str()
            .ok_or_else(|| ObscuraNetError::Network("WebSocket URL has no host".into()))?
            .to_string();
        let port = url.port().unwrap_or(if secure { 443 } else { 80 });

        // Cookies, the literal-host SSRF check and the blocklist are all keyed
        // on the HTTP form of the URL, exactly as the upgrade request is.
        let mut policy_url = url.clone();
        policy_url
            .set_scheme(if secure { "https" } else { "http" })
            .map_err(|_| ObscuraNetError::Network("Invalid WebSocket URL".into()))?;
        validate_url(&policy_url, self.allow_private_network)?;
        if self.block_trackers && crate::blocklist::is_blocked(&host) {
            return Err(ObscuraNetError::Blocked(format!("tracker blocklist: {host}")));
        }

        let mut request = url
            .as_str()
            .into_client_request()
            .map_err(|error| ObscuraNetError::Network(format!("Invalid WebSocket request: {error}")))?;
        {
            let headers = request.headers_mut();
            let mut set = |name: HeaderName, value: &str| {
                if let Ok(value) = HeaderValue::from_str(value) {
                    headers.insert(name, value);
                }
            };
            for (name, value) in self.extra_headers.read().await.iter() {
                if let Ok(name) = HeaderName::from_bytes(name.as_bytes()) {
                    // The upgrade owns these; a configured extra header must
                    // not be able to break or redirect the handshake.
                    if !is_handshake_header(&name) {
                        set(name, value);
                    }
                }
            }
            match user_agent {
                Some(user_agent) => set(header::USER_AGENT, user_agent),
                None => set(header::USER_AGENT, &self.user_agent.read().await),
            }
            let accept_language = self.accept_language.read().await;
            if !accept_language.is_empty() {
                set(header::ACCEPT_LANGUAGE, &accept_language);
            }
            if let Some(origin) = origin {
                set(header::ORIGIN, origin);
            }
            let cookies = self.cookie_jar.get_cookie_header(&policy_url);
            if !cookies.is_empty() {
                set(header::COOKIE, &cookies);
            }
            if !protocols.is_empty() {
                set(header::SEC_WEBSOCKET_PROTOCOL, &protocols.join(", "));
            }
        }

        let connect = async {
            let tcp = match self.proxy_url() {
                Some(proxy) => connect_through_proxy(proxy, &host, port, tls_config()).await?,
                None => {
                    let allow_private = self.allow_private_network || env_allows_private_network();
                    Box::new(connect_direct(&host, port, allow_private).await?) as Box<dyn WebSocketIo>
                }
            };
            let io: Box<dyn WebSocketIo> = if secure {
                let name = rustls::pki_types::ServerName::try_from(host.clone())
                    .map_err(|_| ObscuraNetError::Network(format!("Invalid TLS server name '{host}'")))?;
                let tls = tokio_rustls::TlsConnector::from(tls_config())
                    .connect(name, tcp)
                    .await
                    .map_err(|error| ObscuraNetError::Network(format!("TLS handshake with {host} failed: {error}")))?;
                Box::new(tls)
            } else {
                tcp
            };
            let config = WebSocketConfig::default()
                .max_message_size(Some(MAX_MESSAGE_BYTES))
                .max_frame_size(Some(MAX_MESSAGE_BYTES));
            tokio_tungstenite::client_async_with_config(request, io, Some(config))
                .await
                .map_err(|error| ObscuraNetError::Network(format!("WebSocket handshake with {host} failed: {error}")))
        };
        let (stream, response) = tokio::time::timeout(self.timeout, connect)
            .await
            .map_err(|_| ObscuraNetError::Network(format!("WebSocket connection to {host} timed out")))??;

        for value in response.headers().get_all(header::SET_COOKIE) {
            if let Ok(value) = value.to_str() {
                self.cookie_jar.set_cookie(value, &policy_url);
            }
        }
        let text = |name: HeaderName| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string()
        };
        let protocol = text(header::SEC_WEBSOCKET_PROTOCOL);
        let extensions = text(header::SEC_WEBSOCKET_EXTENSIONS);
        let (sink, source) = tungstenite_halves(stream);
        Ok(WebSocketConnection { sink, source, protocol, extensions })
    }
}

/// Header names in the order and spelling Chrome writes them on an upgrade.
#[cfg(feature = "stealth")]
const CHROME_UPGRADE_HEADERS: [&str; 14] = [
    "Host",
    "Connection",
    "Pragma",
    "Cache-Control",
    "User-Agent",
    "Upgrade",
    "Origin",
    "Sec-WebSocket-Version",
    "Accept-Encoding",
    "Accept-Language",
    "Cookie",
    "Sec-WebSocket-Key",
    "Sec-WebSocket-Extensions",
    "Sec-WebSocket-Protocol",
];

#[cfg(feature = "stealth")]
impl crate::StealthHttpClient {
    /// Open a WebSocket for a document whose serialized origin is `origin`,
    /// through the stealth transport.
    ///
    /// The upgrade is an ordinary request of the `wreq` client, so the TLS
    /// handshake carries the emulated browser's fingerprint, and the client's
    /// proxy and private-network resolver apply exactly as they do to HTTP.
    /// The request is HTTP/1.1, which is what Chrome uses for an upgrade unless
    /// a server has advertised extended CONNECT.
    pub async fn connect_websocket(
        &self,
        url: &Url,
        origin: Option<&str>,
        user_agent: Option<&str>,
        protocols: &[String],
    ) -> Result<WebSocketConnection, ObscuraNetError> {
        let secure = match url.scheme() {
            "ws" => false,
            "wss" => true,
            other => {
                return Err(ObscuraNetError::Network(format!(
                    "Forbidden URL scheme '{other}' - a WebSocket needs ws or wss"
                )))
            }
        };
        let host = url
            .host_str()
            .ok_or_else(|| ObscuraNetError::Network("WebSocket URL has no host".into()))?
            .to_string();
        let mut policy_url = url.clone();
        policy_url
            .set_scheme(if secure { "https" } else { "http" })
            .map_err(|_| ObscuraNetError::Network("Invalid WebSocket URL".into()))?;
        validate_url(&policy_url, self.allows_private_network())?;
        if self.block_trackers && crate::blocklist::is_blocked(&host) {
            return Err(ObscuraNetError::Blocked(format!("tracker blocklist: {host}")));
        }

        let mut order = wreq::header::OrigHeaderMap::with_capacity(CHROME_UPGRADE_HEADERS.len());
        for name in CHROME_UPGRADE_HEADERS {
            order.insert(name);
        }
        // Only the headers Chrome sends on an upgrade: the client's defaults
        // describe a navigation (client hints, fetch metadata, `Accept`).
        // Later inserts replace earlier ones, so a configured extra header
        // overrides a default and the page's own values override both.
        let mut headers = wreq::header::HeaderMap::new();
        let mut set = |name: &str, value: &str| {
            if let (Ok(name), Ok(value)) = (
                wreq::header::HeaderName::from_bytes(name.as_bytes()),
                wreq::header::HeaderValue::from_str(value),
            ) {
                headers.insert(name, value);
            }
        };
        set("pragma", "no-cache");
        set("cache-control", "no-cache");
        set("accept-encoding", "gzip, deflate, br, zstd");
        set("accept-language", "en-US,en;q=0.9");
        for (name, value) in self.extra_headers.read().await.iter() {
            let handshake = HeaderName::from_bytes(name.as_bytes()).is_ok_and(|name| is_handshake_header(&name));
            if !handshake {
                set(name, value);
            }
        }
        match user_agent {
            Some(user_agent) => set("user-agent", user_agent),
            None => set("user-agent", &self.user_agent().await),
        }
        if let Some(origin) = origin {
            set("origin", origin);
        }
        let cookies = self.cookie_jar.get_cookie_header(&policy_url);
        if !cookies.is_empty() {
            set("cookie", &cookies);
        }
        let mut request = self
            .wreq_client()?
            .websocket(url.as_str())
            .default_headers(false)
            .orig_headers(order)
            .max_message_size(MAX_MESSAGE_BYTES)
            .max_frame_size(MAX_MESSAGE_BYTES)
            .headers(headers);
        if !protocols.is_empty() {
            request = request.protocols(protocols.to_vec());
        }

        let failed = |error: wreq::Error| {
            ObscuraNetError::Network(format!(
                "WebSocket handshake with {host} failed: {}",
                crate::client::error_chain(&error)
            ))
        };
        let response = request.send().await.map_err(failed)?;
        for value in response.headers().get_all("set-cookie") {
            if let Ok(value) = value.to_str() {
                self.cookie_jar.set_cookie(value, &policy_url);
            }
        }
        let extensions = response
            .headers()
            .get("sec-websocket-extensions")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let socket = response.into_websocket().await.map_err(failed)?;
        let protocol = socket
            .protocol()
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();

        use wreq::ws::message::Message as WreqMessage;
        // `wreq` reports every socket error as its own opaque type. A broken
        // transport has an I/O error somewhere in the chain; the two library
        // states that mean "already gone" are recognised by their text.
        fn failure(error: wreq::Error) -> WebSocketFailure {
            let mut source: Option<&(dyn std::error::Error + 'static)> = Some(&error);
            while let Some(cause) = source {
                let text = cause.to_string();
                if cause.is::<std::io::Error>()
                    || text.contains("without closing handshake")
                    || text.contains("Connection closed normally")
                    || text.contains("closed connection")
                {
                    return WebSocketFailure::Disconnected;
                }
                source = cause.source();
            }
            WebSocketFailure::Failed(error.to_string())
        }
        let (sink, source) = socket.split();
        let sink = sink.sink_map_err(failure).with(|frame: WebSocketFrame| {
            ready(Ok::<_, WebSocketFailure>(match frame {
                WebSocketFrame::Text(text) => WreqMessage::text(text),
                WebSocketFrame::Binary(data) => WreqMessage::binary(data),
                WebSocketFrame::Close(frame) => WreqMessage::Close(frame.map(|(code, reason)| {
                    wreq::ws::message::CloseFrame { code: code.into(), reason: reason.into() }
                })),
            }))
        });
        let source = source.filter_map(|message| {
            ready(match message {
                Ok(WreqMessage::Text(text)) => Some(Ok(WebSocketFrame::Text(text.as_str().to_owned()))),
                Ok(WreqMessage::Binary(data)) => Some(Ok(WebSocketFrame::Binary(data.to_vec()))),
                Ok(WreqMessage::Close(frame)) => Some(Ok(WebSocketFrame::Close(
                    frame.map(|frame| (u16::from(frame.code), frame.reason.as_str().to_owned())),
                ))),
                Ok(_) => None,
                Err(error) => Some(Err(failure(error))),
            })
        });
        Ok(WebSocketConnection { sink: Box::pin(sink), source: Box::pin(source), protocol, extensions })
    }
}

fn is_handshake_header(name: &HeaderName) -> bool {
    name == header::HOST
        || name == header::CONNECTION
        || name == header::UPGRADE
        || name == header::ORIGIN
        || name == header::COOKIE
        || name.as_str().starts_with("sec-websocket-")
}

/// Resolve and dial `host`, refusing private or loopback targets unless they
/// are allowed. Like `SsrfGuardResolver`, one forbidden address fails the whole
/// name, so a public record cannot hide a private one behind it.
async fn connect_direct(host: &str, port: u16, allow_private: bool) -> Result<TcpStream, ObscuraNetError> {
    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|error| ObscuraNetError::Network(format!("Could not resolve {host}: {error}")))?
        .collect();
    if !allow_private {
        if let Some(bad) = addresses.iter().find(|address| is_forbidden_ip(address.ip())) {
            return Err(ObscuraNetError::Blocked(format!(
                "SSRF blocked: '{host}' resolves to forbidden address {}",
                bad.ip()
            )));
        }
    }
    if addresses.is_empty() {
        return Err(ObscuraNetError::Network(format!("{host} did not resolve to an address")));
    }
    let attempts: Vec<BoxFuture<'_, std::io::Result<TcpStream>>> = addresses
        .into_iter()
        .map(|address| Box::pin(TcpStream::connect(address)) as BoxFuture<'_, _>)
        .collect();
    let (stream, _) = select_ok(attempts)
        .await
        .map_err(|error| ObscuraNetError::Network(format!("Could not connect to {host}:{port}: {error}")))?;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

/// Tunnel to `host:port` through the context proxy. The proxy resolves the
/// target, as it does for HTTP requests, so the socket never bypasses it.
/// Every scheme the HTTP client accepts for a proxy is accepted here.
async fn connect_through_proxy(
    proxy: &str,
    host: &str,
    port: u16,
    proxy_tls: Arc<rustls::ClientConfig>,
) -> Result<Box<dyn WebSocketIo>, ObscuraNetError> {
    let failed = |what: String| ObscuraNetError::Network(format!("WebSocket proxy: {what}"));
    let proxy = Url::parse(proxy).map_err(|error| failed(format!("invalid proxy URL: {error}")))?;
    let proxy_host = proxy.host_str().ok_or_else(|| failed("proxy URL has no host".into()))?;
    let username = percent_decode(proxy.username());
    let password = percent_decode(proxy.password().unwrap_or_default());
    let socks = |error: tokio_socks::Error| failed(format!("SOCKS connection failed: {error}"));
    match proxy.scheme() {
        scheme @ ("http" | "https") => {
            let proxy_port = proxy.port().unwrap_or(if scheme == "https" { 443 } else { 80 });
            let tcp = TcpStream::connect((proxy_host, proxy_port))
                .await
                .map_err(|error| failed(format!("could not reach {proxy_host}:{proxy_port}: {error}")))?;
            let mut stream: Box<dyn WebSocketIo> = if scheme == "https" {
                let name = rustls::pki_types::ServerName::try_from(proxy_host.to_owned())
                    .map_err(|_| failed(format!("invalid TLS server name '{proxy_host}'")))?;
                let tls = tokio_rustls::TlsConnector::from(proxy_tls)
                    .connect(name, tcp)
                    .await
                    .map_err(|error| failed(format!("TLS handshake with {proxy_host} failed: {error}")))?;
                Box::new(tls)
            } else {
                Box::new(tcp)
            };
            let mut connect = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n");
            if !username.is_empty() {
                let credentials = base64(format!("{username}:{password}").as_bytes());
                connect.push_str(&format!("Proxy-Authorization: Basic {credentials}\r\n"));
            }
            connect.push_str("\r\n");
            stream
                .write_all(connect.as_bytes())
                .await
                .map_err(|error| failed(format!("CONNECT failed: {error}")))?;
            stream.flush().await.map_err(|error| failed(format!("CONNECT failed: {error}")))?;
            // Read the reply one byte at a time: anything after the blank line
            // already belongs to the tunnelled connection.
            let mut reply = Vec::new();
            while !reply.ends_with(b"\r\n\r\n") {
                if reply.len() > 16 * 1024 {
                    return Err(failed("CONNECT reply is too large".into()));
                }
                let byte = stream
                    .read_u8()
                    .await
                    .map_err(|error| failed(format!("CONNECT reply was cut short: {error}")))?;
                reply.push(byte);
            }
            let status = String::from_utf8_lossy(&reply);
            let status = status.lines().next().unwrap_or_default();
            if status.split_whitespace().nth(1) != Some("200") {
                return Err(failed(format!("CONNECT was refused: {status}")));
            }
            Ok(stream)
        }
        "socks5" | "socks5h" => {
            let target = (host, port);
            let address = (proxy_host, proxy.port().unwrap_or(1080));
            let stream = if username.is_empty() {
                tokio_socks::tcp::Socks5Stream::connect(address, target).await
            } else {
                tokio_socks::tcp::Socks5Stream::connect_with_password(address, target, &username, &password).await
            }
            .map_err(socks)?;
            Ok(Box::new(stream))
        }
        "socks4" | "socks4a" => {
            let target = (host, port);
            let address = (proxy_host, proxy.port().unwrap_or(1080));
            let stream = if username.is_empty() {
                tokio_socks::tcp::Socks4Stream::connect(address, target).await
            } else {
                tokio_socks::tcp::Socks4Stream::connect_with_userid(address, target, &username).await
            }
            .map_err(socks)?;
            Ok(Box::new(stream))
        }
        // Dialling directly would leak the address the proxy is there to hide.
        other => Err(failed(format!("'{other}' proxies cannot carry WebSocket connections"))),
    }
}

/// The trust store HTTP requests use: the bundled web roots, plus any
/// operator-supplied CA from `SSL_CERT_FILE` / `SSL_CERT_DIR`.
fn tls_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            use rustls::pki_types::pem::PemObject;
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            for path in configured_root_paths() {
                let Ok(bytes) = std::fs::read(&path) else { continue };
                let pem: Vec<_> = rustls::pki_types::CertificateDer::pem_slice_iter(&bytes)
                    .filter_map(Result::ok)
                    .collect();
                if pem.is_empty() {
                    let _ = roots.add(rustls::pki_types::CertificateDer::from(bytes));
                } else {
                    roots.add_parsable_certificates(pem);
                }
            }
            // The ring provider is named explicitly: reqwest uses it too, and a
            // process may hold only one default provider.
            let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .expect("ring supports the default TLS versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let hex = (bytes[index] == b'%')
            .then(|| input.get(index + 1..index + 3))
            .flatten()
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match hex {
            Some(byte) => {
                out.push(byte);
                index += 3;
            }
            None => {
                out.push(bytes[index]);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn base64(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let triple = u32::from(chunk[0]) << 16
            | u32::from(chunk.get(1).copied().unwrap_or(0)) << 8
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        for position in 0..4 {
            if position <= chunk.len() {
                out.push(ALPHABET[(triple >> (18 - 6 * position) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{base64, connect_through_proxy, percent_decode, WebSocketFrame};
    use crate::{CookieJar, ObscuraHttpClient};
    use futures_util::{SinkExt, StreamExt};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message;

    /// Accepts one WebSocket and echoes its first message.
    async fn echo_once() -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            if let Some(Ok(message)) = socket.next().await {
                let _ = socket.send(message).await;
            }
        });
        address
    }

    /// A CONNECT proxy for one tunnel. Resolves to the request head it saw.
    async fn connect_proxy(reply: &'static str) -> (std::net::SocketAddr, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let seen = tokio::spawn(async move {
            let (mut client, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(client.read_u8().await.unwrap());
            }
            let head = String::from_utf8(head).unwrap();
            client.write_all(reply.as_bytes()).await.unwrap();
            if reply.contains(" 200 ") {
                let target = head.split_whitespace().nth(1).unwrap().to_owned();
                let mut upstream = tokio::net::TcpStream::connect(target).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            }
            head
        });
        (address, seen)
    }

    fn client(proxy: Option<&str>) -> ObscuraHttpClient {
        ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), proxy, true)
    }

    #[tokio::test]
    async fn tunnels_through_an_http_proxy_with_decoded_credentials() {
        let target = echo_once().await;
        let (proxy, seen) = connect_proxy("HTTP/1.1 200 Connection Established\r\n\r\n").await;
        let client = client(Some(&format!("http://user:p%40ss@{proxy}")));
        let url = url::Url::parse(&format!("ws://{target}/")).unwrap();
        let mut connection = client.connect_websocket(&url, Some("http://page.test"), None, &[]).await.unwrap();
        connection.sink.send(WebSocketFrame::Text("through the tunnel".into())).await.unwrap();
        let echoed = connection.source.next().await.unwrap().unwrap();
        assert_eq!(echoed, WebSocketFrame::Text("through the tunnel".into()));
        drop(connection);
        let head = seen.await.unwrap();
        assert!(head.starts_with(&format!("CONNECT {target} HTTP/1.1\r\n")), "{head}");
        // base64("user:p@ss")
        assert!(head.contains("Proxy-Authorization: Basic dXNlcjpwQHNz\r\n"), "{head}");
    }

    #[tokio::test]
    async fn a_refusing_proxy_fails_the_connection_instead_of_dialling_direct() {
        let target = echo_once().await;
        let (proxy, _) = connect_proxy("HTTP/1.1 407 Proxy Authentication Required\r\n\r\n").await;
        let client = client(Some(&format!("http://{proxy}")));
        let url = url::Url::parse(&format!("ws://{target}/")).unwrap();
        let error = client.connect_websocket(&url, None, None, &[]).await.err().unwrap().to_string();
        assert!(error.contains("CONNECT was refused"), "{error}");
    }

    #[tokio::test]
    async fn an_unsupported_proxy_scheme_fails_closed() {
        let target = echo_once().await;
        let client = client(Some("ftp://proxy.invalid:8443"));
        let url = url::Url::parse(&format!("ws://{target}/")).unwrap();
        let error = client.connect_websocket(&url, None, None, &[]).await.err().unwrap().to_string();
        assert!(error.contains("cannot carry WebSocket connections"), "{error}");
    }

    // An HTTPS proxy is spoken to over TLS; the CONNECT and everything after
    // it travel inside that session.
    #[tokio::test]
    async fn tunnels_through_an_https_proxy() {
        let target = echo_once().await;
        let certified = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
        let certificate = certified.cert.der().clone();
        let key = rustls::pki_types::PrivateKeyDer::try_from(certified.key_pair.serialize_der()).unwrap();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let server = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate.clone()], key)
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_port = listener.local_addr().unwrap().port();
        let seen = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut client = tokio_rustls::TlsAcceptor::from(Arc::new(server)).accept(tcp).await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(client.read_u8().await.unwrap());
            }
            let head = String::from_utf8(head).unwrap();
            client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").await.unwrap();
            let mut upstream = tokio::net::TcpStream::connect(head.split_whitespace().nth(1).unwrap()).await.unwrap();
            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            head
        });
        let mut roots = rustls::RootCertStore::empty();
        roots.add(certificate).unwrap();
        let trust = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let io = connect_through_proxy(
            &format!("https://localhost:{proxy_port}"), "127.0.0.1", target.port(), Arc::new(trust),
        )
        .await
        .unwrap();
        let (mut socket, _) = tokio_tungstenite::client_async(format!("ws://{target}/"), io).await.unwrap();
        socket.send(Message::text("inside tls")).await.unwrap();
        assert_eq!(socket.next().await.unwrap().unwrap().to_text().unwrap(), "inside tls");
        drop(socket);
        assert!(seen.await.unwrap().starts_with(&format!("CONNECT {target} HTTP/1.1\r\n")));
    }

    #[tokio::test]
    async fn rejects_schemes_other_than_ws_and_wss() {
        let url = url::Url::parse("http://127.0.0.1:1/").unwrap();
        let error = client(None).connect_websocket(&url, None, None, &[]).await.err().unwrap().to_string();
        assert!(error.contains("needs ws or wss"), "{error}");
    }

    #[test]
    fn base64_matches_rfc_4648_vectors() {
        for (input, expected) in [
            ("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), expected);
        }
    }

    #[test]
    fn proxy_credentials_are_percent_decoded() {
        assert_eq!(percent_decode("p%40ss%3Aword"), "p@ss:word");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("plain"), "plain");
    }

    #[cfg(feature = "stealth")]
    mod stealth {
        use super::super::WebSocketFrame;
        use crate::{CookieJar, ObscuraHttpClient, StealthHttpClient};
        use futures_util::{SinkExt, StreamExt};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        fn stealth(jar: Arc<CookieJar>, proxy: Option<&str>) -> StealthHttpClient {
            StealthHttpClient::with_proxy(jar, proxy, true)
        }

        /// Accepts one upgrade, echoes one message. Resolves to the request head.
        async fn echo_and_capture() -> (std::net::SocketAddr, tokio::task::JoinHandle<String>) {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let seen = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                // Peek the head without consuming it, then let the library
                // perform the upgrade on the same stream.
                let mut buffer = vec![0u8; 8192];
                let mut read = 0;
                while !buffer[..read].windows(4).any(|window| window == b"\r\n\r\n") {
                    read = stream.peek(&mut buffer).await.unwrap();
                }
                let head = String::from_utf8_lossy(&buffer[..read]).into_owned();
                let callback = |_: &tokio_tungstenite::tungstenite::handshake::server::Request,
                                mut response: tokio_tungstenite::tungstenite::handshake::server::Response| {
                    response.headers_mut().insert("set-cookie", "from_socket=1; Path=/".parse().unwrap());
                    response.headers_mut().insert("sec-websocket-protocol", "chat.v2".parse().unwrap());
                    Ok(response)
                };
                let mut socket = tokio_tungstenite::accept_hdr_async(&mut stream, callback).await.unwrap();
                if let Some(Ok(message)) = socket.next().await {
                    let _ = socket.send(message).await;
                }
                let _ = socket.close(None).await;
                head
            });
            (address, seen)
        }

        #[tokio::test]
        async fn stealth_socket_sends_the_upgrade_chrome_sends_and_exchanges_messages() {
            let (target, seen) = echo_and_capture().await;
            let jar = Arc::new(CookieJar::new());
            let http = url::Url::parse(&format!("http://{target}/socket")).unwrap();
            jar.set_cookie("session=abc; Path=/", &http);
            let client = stealth(jar.clone(), None);
            // A configured header replaces the default; one that belongs to
            // the handshake is ignored.
            client
                .set_extra_headers(
                    [("Accept-Language".to_string(), "de-DE".to_string()), ("Origin".to_string(), "http://forged.test".to_string())].into(),
                )
                .await;
            let url = url::Url::parse(&format!("ws://{target}/socket")).unwrap();
            let mut connection = client
                .connect_websocket(&url, Some("http://page.test"), Some("Agent/1.0"), &["chat.v1".into(), "chat.v2".into()])
                .await
                .unwrap();
            assert_eq!(connection.protocol, "chat.v2");
            connection.sink.send(WebSocketFrame::Binary(vec![1, 2, 250])).await.unwrap();
            assert_eq!(connection.source.next().await.unwrap().unwrap(), WebSocketFrame::Binary(vec![1, 2, 250]));
            assert_eq!(connection.source.next().await.unwrap().unwrap(), WebSocketFrame::Close(None));
            drop(connection);
            assert!(jar.get_cookie_header(&http).contains("from_socket=1"));

            let head = seen.await.unwrap();
            let names: Vec<&str> = head.lines().skip(1).filter_map(|line| line.split_once(':')).map(|(name, _)| name).collect();
            // Chrome's order and spelling, and none of the navigation-only
            // headers (client hints, fetch metadata, Accept) the client adds
            // to ordinary requests.
            assert_eq!(names, [
                "Host", "Connection", "Pragma", "Cache-Control", "User-Agent", "Upgrade", "Origin",
                "Sec-WebSocket-Version", "Accept-Encoding", "Accept-Language", "Cookie", "Sec-WebSocket-Key",
                "Sec-WebSocket-Protocol",
            ], "{head}");
            assert!(head.starts_with("GET /socket HTTP/1.1\r\n"), "{head}");
            for line in ["User-Agent: Agent/1.0", "Origin: http://page.test", "Cookie: session=abc", "Sec-WebSocket-Protocol: chat.v1, chat.v2", "Accept-Language: de-DE"] {
                assert!(head.contains(&format!("{line}\r\n")), "{line} missing from {head}");
            }
        }

        /// The cipher suites, extension types, groups and signature algorithms
        /// of the first ClientHello a connection to the returned port sends.
        /// GREASE values are random per connection and are left out; so are
        /// padding and the two extensions that depend on the offered ALPN.
        async fn client_hello(connect: impl std::future::Future<Output = ()>, listener: TcpListener) -> (Vec<u16>, Vec<u16>, Vec<u8>, Vec<u8>, Vec<u8>) {
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut header = [0u8; 5];
                stream.read_exact(&mut header).await.unwrap();
                assert_eq!(header[0], 0x16, "expected a TLS handshake record");
                let mut record = vec![0u8; u16::from_be_bytes([header[3], header[4]]) as usize];
                stream.read_exact(&mut record).await.unwrap();
                let _ = stream.shutdown().await;
                record
            });
            connect.await;
            let record = server.await.unwrap();
            let grease = |value: u16| value & 0x0f0f == 0x0a0a && value >> 8 == value & 0xff;
            let u16_at = |at: usize| u16::from_be_bytes([record[at], record[at + 1]]);
            assert_eq!(record[0], 1, "expected a ClientHello");
            let mut at = 4 + 2 + 32;
            at += 1 + record[at] as usize;
            let suites_end = at + 2 + u16_at(at) as usize;
            let suites: Vec<u16> = (at + 2..suites_end).step_by(2).map(u16_at).filter(|suite| !grease(*suite)).collect();
            at = suites_end;
            at += 1 + record[at] as usize;
            let end = at + 2 + u16_at(at) as usize;
            at += 2;
            let (mut types, mut groups, mut signatures, mut alpn) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            while at < end {
                let (kind, length) = (u16_at(at), u16_at(at + 2) as usize);
                let body = record[at + 4..at + 4 + length].to_vec();
                match kind {
                    10 => groups = body.chunks(2).skip(1).filter(|pair| !grease(u16::from_be_bytes([pair[0], pair[1]]))).flatten().copied().collect(),
                    13 => signatures = body,
                    16 => alpn = body,
                    _ => {}
                }
                // 21 padding, 16 ALPN, 17513 and 17613 application settings.
                if !grease(kind) && ![21, 17513, 17613].contains(&kind) {
                    types.push(kind);
                }
                at += 4 + length;
            }
            types.sort_unstable();
            (suites, types, groups, signatures, alpn)
        }

        // The review point this answers: a secure socket in a stealth build
        // must not be recognisable by a TLS handshake different from the one
        // the same client uses for HTTPS.
        #[tokio::test]
        async fn stealth_secure_socket_presents_the_tls_fingerprint_of_the_clients_https_requests() {
            let bind = || async { TcpListener::bind("127.0.0.1:0").await.unwrap() };
            let client = stealth(Arc::new(CookieJar::new()), None);

            let listener = bind().await;
            let https = url::Url::parse(&format!("https://localhost:{}/", listener.local_addr().unwrap().port())).unwrap();
            let fetched = client_hello(async { let _ = client.fetch(&https).await; }, listener).await;

            let listener = bind().await;
            let wss = url::Url::parse(&format!("wss://localhost:{}/", listener.local_addr().unwrap().port())).unwrap();
            let socket = client_hello(async { let _ = client.connect_websocket(&wss, None, None, &[]).await; }, listener).await;

            assert_eq!(socket.0, fetched.0, "cipher suites");
            assert_eq!(socket.1, fetched.1, "extension types");
            assert_eq!(socket.2, fetched.2, "supported groups");
            assert_eq!(socket.3, fetched.3, "signature algorithms");
            // An upgrade is HTTP/1.1, so that is the only protocol offered.
            assert_eq!(socket.4, [0, 9, 8, b'h', b't', b't', b'p', b'/', b'1', b'.', b'1']);

            // And the difference is real: the rustls transport, which this
            // path used before, offers a different set of cipher suites.
            let listener = bind().await;
            let wss = url::Url::parse(&format!("wss://localhost:{}/", listener.local_addr().unwrap().port())).unwrap();
            let plain = ObscuraHttpClient::with_full_options(Arc::new(CookieJar::new()), None, true);
            let rustls = client_hello(async { let _ = plain.connect_websocket(&wss, None, None, &[]).await; }, listener).await;
            assert_ne!(rustls.0, fetched.0);
        }

        // An HTTP proxy is sent the whole request for a plain `ws:` target and
        // a CONNECT for a secure one. This fixture serves both, and resolves
        // to the first line it was sent.
        async fn forward_proxy() -> (std::net::SocketAddr, tokio::task::JoinHandle<String>) {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let seen = tokio::spawn(async move {
                let (mut client, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(client.read_u8().await.unwrap());
                }
                let text = String::from_utf8(head.clone()).unwrap();
                let request_line = text.lines().next().unwrap().to_owned();
                let target = request_line.split_whitespace().nth(1).unwrap();
                let authority = target.strip_prefix("http://").map_or(target, |rest| rest.split('/').next().unwrap());
                let mut upstream = tokio::net::TcpStream::connect(authority).await.unwrap();
                if request_line.starts_with("CONNECT ") {
                    client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").await.unwrap();
                } else {
                    upstream.write_all(&head).await.unwrap();
                }
                let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                request_line
            });
            (address, seen)
        }

        #[tokio::test]
        async fn stealth_socket_goes_through_the_clients_proxy() {
            let (target, _) = echo_and_capture().await;
            let (proxy, seen) = forward_proxy().await;
            let client = stealth(Arc::new(CookieJar::new()), Some(&format!("http://{proxy}")));
            let url = url::Url::parse(&format!("ws://{target}/socket")).unwrap();
            let mut connection = client.connect_websocket(&url, None, None, &["chat.v2".into()]).await.unwrap();
            connection.sink.send(WebSocketFrame::Text("through the proxy".into())).await.unwrap();
            assert_eq!(
                connection.source.next().await.unwrap().unwrap(),
                WebSocketFrame::Text("through the proxy".into())
            );
            drop(connection);
            let request_line = seen.await.unwrap();
            assert!(request_line.contains(&target.to_string()), "the proxy must be asked for the target: {request_line}");
        }

        #[tokio::test]
        async fn stealth_socket_fails_when_its_proxy_refuses_instead_of_dialling_direct() {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let target = listener.local_addr().unwrap();
            let (proxy, _) = super::connect_proxy("HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\n\r\n").await;
            let client = stealth(Arc::new(CookieJar::new()), Some(&format!("http://{proxy}")));
            let url = url::Url::parse(&format!("ws://{target}/socket")).unwrap();
            assert!(client.connect_websocket(&url, None, None, &[]).await.is_err());
            let direct = tokio::time::timeout(std::time::Duration::from_millis(300), listener.accept()).await;
            assert!(direct.is_err(), "the target must not be dialled when the proxy refuses");
        }

        #[tokio::test]
        async fn stealth_socket_refuses_a_private_address_without_the_opt_in() {
            let (target, _) = echo_and_capture().await;
            let client = StealthHttpClient::with_proxy(Arc::new(CookieJar::new()), None, false);
            let url = url::Url::parse(&format!("ws://{target}/socket")).unwrap();
            let error = client.connect_websocket(&url, None, None, &[]).await.err().unwrap().to_string();
            assert!(error.contains("SSRF") || error.to_lowercase().contains("private"), "{error}");
        }
    }
}
