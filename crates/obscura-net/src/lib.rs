pub mod client;
mod document_progress;
pub use document_progress::{DocumentInterruption, DocumentProgress, DocumentRequest, DocumentResponse, InterruptedDocument};
pub mod cookies;
pub mod encoding;
pub mod interceptor;
pub mod robots;
pub mod blocklist;
pub mod spki;
pub mod stealth_platform;
#[cfg(feature = "stealth")]
pub mod wreq_client;

pub use client::{
    env_allows_private_network, is_forbidden_ip, reqwest_proxy, validate_proxy_url,
    CallbackRegistry, ObscuraHttpClient, ObscuraNetError, RequestCallback, RequestCredentials,
    RequestInfo, RequestMode, ResourceRequest, ResourceType, Response, ResponseCallback,
    SsrfGuardResolver,
};
pub use cookies::{
    canonical_domain, default_cookie_path, same_site, CookieInfo, CookieJar, SameSiteContext,
};
pub use encoding::{
    decode_non_html, decode_response, decode_response_with_name, decode_with_label, label_name,
    url_encode_query,
};
pub use robots::RobotsCache;
pub use blocklist::is_blocked as is_tracker_blocked;
pub use spki::{
    apply_spki_allow_list_to_reqwest_builder, spki_der_from_cert_der, spki_hash_from_cert_der,
    SpkiAllowList, SpkiListError, IGNORE_CERTIFICATE_ERRORS_SPKI_LIST_ENV,
};
pub use stealth_platform::StealthPlatform;
#[cfg(feature = "stealth")]
pub use wreq_client::{
    StealthHttpClient, STEALTH_NAVIGATOR_PLATFORM, STEALTH_UA_PLATFORM,
    STEALTH_UA_PLATFORM_VERSION, STEALTH_USER_AGENT,
};

mod operator_hint;
pub use operator_hint::private_network_error_hint;
