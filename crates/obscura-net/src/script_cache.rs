//! A private, opt-in snapshot for one browser profile. Entries contain script
//! bytes, MIME types, digests and deadlines only. Never replay a redirect or Set-Cookie.
use crate::client::{
    response_cache_lifetime, RequestCredentials, RequestMode, ResourceRequest, ResourceType,
    Response,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use reqwest::header::{HeaderMap, ACCEPT_LANGUAGE, COOKIE, USER_AGENT};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;
use url::Url;

const NAME: &str = "classic-scripts-v1.json";
const MAX_ENTRIES: usize = 40;
const MAX_BODY: usize = 384 * 1024;
const MAX_FILE: u64 = (MAX_ENTRIES * (MAX_BODY / 3 * 4 + 512)) as u64;

/// Freshness ceilings for cacheable scripts. A shorter origin lifetime wins.
#[derive(Clone, Debug)]
pub struct ScriptCacheConfig {
    pub max_age: Duration,
    pub versioned_max_age: Duration,
    /// Optional URL path prefixes. An empty list accepts any same-origin .js path.
    pub path_prefixes: Vec<String>,
}

impl Default for ScriptCacheConfig {
    fn default() -> Self {
        Self {
            max_age: Duration::from_secs(3600),
            versioned_max_age: Duration::from_secs(48 * 3600),
            path_prefixes: Vec::new(),
        }
    }
}

fn now_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

fn is_hash(s: &str) -> bool {
    (8..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) struct ScriptKey {
    digest: String,
    versioned: bool,
}

impl ScriptKey {
    pub(crate) fn for_request(url: &Url, request: &ResourceRequest) -> Option<Self> {
        if !matches!(url.scheme(), "https" | "http")
            || request.resource_type != ResourceType::Script
            || request.mode != RequestMode::NoCors
            || request.credentials != RequestCredentials::Include
            || request.initiator.as_ref()?.origin() != url.origin()
            || request
                .referrer
                .as_ref()
                .is_some_and(|r| r.origin() != url.origin())
            || !url.username().is_empty()
            || url.password().is_some()
            || !url.path().ends_with(".js")
            || url.as_str().len() > 2048
        {
            return None;
        }
        // Never put arbitrary query strings (for instance access tokens) in the cache.
        let mut versioned = url.path().split(['/', '.', '-']).any(is_hash);
        if let Some(query) = url.query() {
            let version = match query.split_once('=') {
                Some(("v" | "ver" | "rev" | "version", value)) => value,
                Some(("ts" | "_", value)) if value.bytes().all(|b| b.is_ascii_digit()) => value,
                None if is_hash(query) || query.bytes().all(|b| b.is_ascii_digit()) => query,
                _ => return None,
            };
            if version.is_empty()
                || version.len() > 64
                || !version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            {
                return None;
            }
            versioned = true;
        }
        let mut normalized = url.clone();
        normalized.set_fragment(None);
        Some(Self {
            digest: format!("{:x}", Sha256::digest(normalized.as_str().as_bytes())),
            versioned,
        })
    }

    pub(crate) fn with_context(mut self, headers: &mut HeaderMap, proxy: Option<&str>) -> Self {
        // CookieJar uses hash maps. Keep the key and outgoing pairs stable
        // after restart without reordering two values of the same name.
        if let Some(value) = headers.get_mut(COOKIE) {
            let mut pairs: Vec<_> = value
                .as_bytes()
                .split(|b| *b == b';')
                .map(<[u8]>::trim_ascii_start)
                .collect();
            if pairs.len() > 1 {
                pairs.sort_by_key(|pair| pair.split(|b| *b == b'=').next());
                if let Ok(mut sorted) =
                    reqwest::header::HeaderValue::from_bytes(&pairs.join(&b"; "[..]))
                {
                    sorted.set_sensitive(value.is_sensitive());
                    *value = sorted;
                }
            }
        }
        // Use the effective headers after cookie selection. A separate jar
        // lookup could race another response changing the session. Referer
        // can differ across pages, so reject responses varying on it.
        let mut digest = Sha256::new();
        for field in [
            self.digest.as_bytes(),
            proxy.unwrap_or_default().as_bytes(),
            headers.get(COOKIE).map_or(&[][..], |v| v.as_bytes()),
            headers.get(USER_AGENT).map_or(&[][..], |v| v.as_bytes()),
            headers
                .get(ACCEPT_LANGUAGE)
                .map_or(&[][..], |v| v.as_bytes()),
        ] {
            digest.update((field.len() as u64).to_le_bytes());
            digest.update(field);
        }
        self.digest = format!("{:x}", digest.finalize());
        self
    }

    fn max_age(&self, config: &ScriptCacheConfig) -> Duration {
        if self.versioned {
            config.versioned_max_age
        } else {
            config.max_age
        }
    }
}

fn lifetime(response: &Response, now: u64, delay: Duration) -> Option<Duration> {
    if response.status != 200
        || !response.redirected_from.is_empty()
        || response.body.is_empty()
        || response.body.len() > MAX_BODY
        || response.header("content-range").is_some()
        || response.header("vary").is_some_and(|v| {
            v.split(',')
                .any(|h| !h.trim().eq_ignore_ascii_case("accept-encoding"))
        })
        || response
            .header("pragma")
            .is_some_and(|v| v.to_ascii_lowercase().contains("no-cache"))
    {
        return None;
    }
    let content_type = response.content_type()?;
    if content_type.len() > 96 {
        return None;
    }
    let mut parts = content_type.split(';').map(str::trim);
    if !matches!(
        parts.next()?.to_ascii_lowercase().as_str(),
        "application/javascript" | "text/javascript" | "application/x-javascript"
    ) || parts.any(|p| {
        !matches!(
            p.to_ascii_lowercase().replace([' ', '"'], "").as_str(),
            "" | "charset=utf-8" | "charset=utf8"
        )
    }) || std::str::from_utf8(&response.body).is_err()
    {
        return None;
    }
    // Only opt into explicitly public responses with an explicit lifetime.
    // Reuse the normal loader's rejection of no-store, no-cache, Set-Cookie,
    // ambiguous max-age values and redirects. Never infer freshness here.
    let mut public = false;
    let mut explicit = false;
    for directive in response.header("cache-control")?.split(',').map(str::trim) {
        let name = directive.split('=').next()?.trim();
        // A quoted extension may contain commas and directive-like text.
        // Leave quoted numeric max-age validation to the ordinary parser.
        if name.eq_ignore_ascii_case("private")
            || (directive.contains('"') && !name.eq_ignore_ascii_case("max-age"))
        {
            return None;
        }
        public |= directive.eq_ignore_ascii_case("public");
        explicit |= name.eq_ignore_ascii_case("max-age");
    }
    if !public || !explicit {
        return None;
    }
    let ttl = response_cache_lifetime(response, delay)?;
    let date = match response.header("date") {
        Some(d) => crate::cookies::parse_http_date(d).ok()?,
        None => now,
    };
    let age = response.header("age").unwrap_or("0").parse::<u64>().ok()?;
    let elapsed = Duration::from_secs(age)
        .checked_add(delay)?
        .max(Duration::from_secs(now.saturating_sub(date)));
    ttl.checked_sub(elapsed).filter(|d| !d.is_zero())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    start: u64,
    end: u64,
    content_type: String,
    #[serde(serialize_with = "encode", deserialize_with = "decode")]
    body: Vec<u8>,
    checksum: String,
}

fn encode<S: serde::Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&STANDARD.encode(bytes))
}

fn decode<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    let encoded = String::deserialize(d)?;
    if encoded.len() > MAX_BODY / 3 * 4 {
        return Err(serde::de::Error::custom("script too large"));
    }
    STANDARD.decode(encoded).map_err(serde::de::Error::custom)
}

impl Entry {
    fn checksum(&self, path: &Path, key: &str) -> String {
        let mut hash = Sha256::new();
        hash.update(path.as_os_str().as_encoded_bytes());
        hash.update(key.as_bytes());
        hash.update(self.start.to_le_bytes());
        hash.update(self.end.to_le_bytes());
        hash.update((self.content_type.len() as u64).to_le_bytes());
        hash.update(self.content_type.as_bytes());
        hash.update(&self.body);
        format!("{:x}", hash.finalize())
    }

    fn fresh(&self, now: u64) -> bool {
        self.start <= now && now < self.end
    }

    fn response(&self, url: &Url) -> Response {
        Response {
            url: url.clone(),
            status: 200,
            body: self.body.clone(),
            headers: [("content-type".into(), self.content_type.clone())].into(),
            redirected_from: Vec::new(),
        }
    }
}

pub(crate) enum ScriptLookup {
    Hit(Response),
    Fetch(watch::Sender<()>),
    Bypass,
}

#[derive(Default)]
pub(crate) struct ProfileScripts {
    file: PathBuf,
    config: ScriptCacheConfig,
    pub(crate) disabled: bool,
    entries: BTreeMap<String, Entry>,
    in_flight: BTreeMap<String, watch::Receiver<()>>,
    dirty: bool,
}

fn regular(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    meta.file_type().is_file()
}

impl ProfileScripts {
    pub(crate) fn load(dir: &Path, config: ScriptCacheConfig) -> io::Result<Self> {
        // Bind entries to the resolved profile even if two processes both
        // use --storage-dir . from different working directories.
        let file = std::path::absolute(dir)?.join(NAME);
        let mut cache = Self {
            file,
            config,
            ..Self::default()
        };
        cache.restore();
        Ok(cache)
    }

    fn restore(&mut self) {
        let file = &self.file;
        let Some(now) = now_ms() else { return };
        let Ok(meta) = file.symlink_metadata() else {
            return;
        };
        if !regular(&meta) || meta.len() > MAX_FILE {
            return;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o077 != 0 {
                return;
            }
        }
        let Ok(source) = fs::File::open(file) else {
            return;
        };
        let mut data = Vec::new();
        if source.take(MAX_FILE + 1).read_to_end(&mut data).is_err() || data.len() as u64 > MAX_FILE
        {
            return;
        }
        let Ok(entries) = serde_json::from_slice::<BTreeMap<String, Entry>>(&data) else {
            return;
        };
        if entries.len() > MAX_ENTRIES {
            return;
        }
        for (key, entry) in entries {
            if key.len() == 64
                && entry.fresh(now)
                && entry.content_type.len() <= 96
                && !entry.body.is_empty()
                && entry.body.len() <= MAX_BODY
                && entry.checksum(file, &key) == entry.checksum
            {
                self.entries.insert(key, entry);
            } else {
                self.dirty = true;
            }
        }
    }

    pub(crate) fn matches_path(&self, url: &Url) -> bool {
        self.config.path_prefixes.is_empty()
            || self
                .config
                .path_prefixes
                .iter()
                .any(|prefix| url.path().starts_with(prefix))
    }

    /// The sender lives only as long as the leading network transfer. A
    /// cancelled load wakes all waiters. They retry the network unless a
    /// complete, reusable response actually made it into the store.
    pub(crate) async fn lookup(
        cache: &Mutex<Self>,
        key: &ScriptKey,
        url: &Url,
        limit: usize,
    ) -> ScriptLookup {
        let mut waiter = {
            let mut store = cache.lock().unwrap_or_else(|e| e.into_inner());
            if store.disabled {
                return ScriptLookup::Bypass;
            }
            if let Some(hit) = store.get(key, url, limit) {
                return ScriptLookup::Hit(hit);
            }
            store.in_flight.retain(|_, rx| rx.has_changed().is_ok());
            if let Some(rx) = store.in_flight.get(&key.digest) {
                rx.clone()
            } else {
                let (tx, rx) = watch::channel(());
                if store.in_flight.len() < MAX_ENTRIES {
                    store.in_flight.insert(key.digest.clone(), rx);
                }
                return ScriptLookup::Fetch(tx);
            }
        };
        let _ = waiter.changed().await;
        cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key, url, limit)
            .map_or(ScriptLookup::Bypass, ScriptLookup::Hit)
    }

    fn get(&mut self, key: &ScriptKey, url: &Url, limit: usize) -> Option<Response> {
        if self.disabled {
            return None;
        }
        let now = now_ms()?;
        let entry = self.entries.get(&key.digest)?;
        if !entry.fresh(now)
            || u128::from(now - entry.start) >= key.max_age(&self.config).as_millis()
        {
            self.entries.remove(&key.digest);
            self.dirty = true;
            return None;
        }
        (entry.body.len() <= limit).then(|| entry.response(url))
    }

    pub(crate) fn insert(
        &mut self,
        key: &ScriptKey,
        response: &Response,
        delay: Duration,
    ) -> Option<()> {
        if self.disabled {
            return None;
        }
        let file = &self.file;
        let now = now_ms()?;
        let ttl = lifetime(response, now / 1000, delay)?.min(key.max_age(&self.config));
        let end = now.checked_add(ttl.as_millis().try_into().ok()?)?;
        if end <= now {
            return None;
        }
        let mut entry = Entry {
            start: now,
            end,
            content_type: response.content_type()?.to_owned(),
            body: response.body.clone(),
            checksum: String::new(),
        };
        entry.checksum = entry.checksum(file, &key.digest);
        self.entries.retain(|_, e| e.fresh(now));
        if self.entries.len() >= MAX_ENTRIES && !self.entries.contains_key(&key.digest) {
            let evict = self.entries.iter().min_by_key(|(_, e)| e.end)?.0.clone();
            self.entries.remove(&evict);
        }
        self.entries.insert(key.digest.clone(), entry);
        self.dirty = true;
        Some(())
    }

    pub(crate) fn save(&mut self) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let path = &self.file;
        if let Ok(meta) = path.symlink_metadata() {
            if !regular(&meta) {
                return Err(io::Error::other("unsafe script cache file"));
            }
        }
        let dir = path
            .parent()
            .ok_or_else(|| io::Error::other("missing profile directory"))?;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        {
            let mut writer = io::BufWriter::new(tmp.as_file_mut());
            serde_json::to_writer(&mut writer, &self.entries)?;
            writer.flush()?;
        }
        tmp.as_file().sync_all()?;
        tmp.persist(path).map_err(|e| e.error)?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn sample(path: &str) -> (ScriptKey, Response) {
        let page = Url::parse("https://example.test/page").unwrap();
        let url = page.join(path).unwrap();
        let request = ResourceRequest::subresource(ResourceType::Script, &page);
        let key = ScriptKey::for_request(&url, &request).unwrap();
        let response = Response {
            url,
            status: 200,
            body: b"window.example=true".to_vec(),
            headers: HashMap::from([
                (
                    "content-type".into(),
                    "text/javascript; charset=utf-8".into(),
                ),
                ("cache-control".into(), "public, max-age=604800".into()),
            ]),
            redirected_from: vec![],
        };
        (key, response)
    }

    #[test]
    fn session_key_ignores_map_order_but_preserves_duplicate_cookie_order() {
        let key = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(COOKIE, value.parse().unwrap());
            sample("/app.js").0.with_context(&mut headers, None).digest
        };
        assert_eq!(key("id=1; lang=en"), key("lang=en; id=1"));
        assert_ne!(key("id=1; lang=en"), key("id=2; lang=en"));
        assert_ne!(key("id=1; id=2"), key("id=2; id=1"));
    }

    #[test]
    fn ambiguous_query_parameters_do_not_extend_script_lifetime() {
        let page = Url::parse("https://example.test/page").unwrap();
        let req = ResourceRequest::subresource(ResourceType::Script, &page);
        for query in ["debug", "=debug", "v=1&debug", "ts=debug", "_=debug"] {
            let url = page.join(&format!("/js/app.js?{query}")).unwrap();
            assert!(ScriptKey::for_request(&url, &req).is_none(), "{query}");
        }
        for query in [
            "17000000",
            "deadbeef",
            "v=release-1",
            "rev=1.2",
            "ts=1234",
            "_=1234",
        ] {
            let (key, _) = sample(&format!("/js/app.js?{query}"));
            assert_eq!(
                key.max_age(&Default::default()),
                Duration::from_secs(172800),
                "{query}"
            );
        }
    }

    #[test]
    fn a_relative_profile_resolves_to_its_absolute_directory() {
        let root = std::env::current_dir().unwrap();
        let temp = tempfile::tempdir_in(&root).unwrap();
        let relative = temp.path().strip_prefix(&root).unwrap();
        let mut writer = ProfileScripts::load(relative, Default::default()).unwrap();
        let (key, response) = sample("/script.js");
        writer.insert(&key, &response, Duration::ZERO).unwrap();
        writer.save().unwrap();
        let mut reader = ProfileScripts::load(temp.path(), Default::default()).unwrap();
        assert_eq!(
            reader.get(&key, &response.url, MAX_BODY).unwrap().body,
            response.body
        );
    }

    #[tokio::test]
    async fn cancellation_releases_a_waiter_without_sharing_a_response() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Mutex::new(ProfileScripts::load(dir.path(), Default::default()).unwrap());
        let (key, response) = sample("/app.js");
        let lookup = || ProfileScripts::lookup(&cache, &key, &response.url, MAX_BODY);
        let ScriptLookup::Fetch(leader) = lookup().await else {
            panic!("expected leader")
        };
        let (waiter, ()) = tokio::join!(biased; lookup(), async { drop(leader); });
        assert!(matches!(waiter, ScriptLookup::Bypass));
        assert!(matches!(lookup().await, ScriptLookup::Fetch(_)));
    }

    #[test]
    fn original_deadlines_are_capped_by_version_and_server_lifetime() {
        let dir = tempfile::tempdir().unwrap();
        let mut scripts = ProfileScripts::load(dir.path(), Default::default()).unwrap();
        for (path, limit) in [
            ("/app.js", 3600),
            ("/app.js?v=2", 172800),
            ("/static/0123abcd/app.js", 172800),
            ("/store.js?17000000", 172800),
        ] {
            let (key, mut response) = sample(path);
            scripts.insert(&key, &response, Duration::ZERO).unwrap();
            let entry = &scripts.entries[&key.digest];
            assert_eq!(entry.end - entry.start, limit * 1000);
            response
                .headers
                .insert("cache-control".into(), "public, max-age=30".into());
            response.headers.insert("age".into(), "12".into());
            scripts.insert(&key, &response, Duration::ZERO).unwrap();
            let entry = &scripts.entries[&key.digest];
            assert_eq!(entry.end - entry.start, 18000);
            assert!(!entry.fresh(entry.end));
            assert!(!entry.fresh(entry.start - 1));
            let original = entry.end;
            scripts.save().unwrap();
            let restored = ProfileScripts::load(dir.path(), Default::default()).unwrap();
            assert_eq!(restored.entries[&key.digest].end, original);
        }
    }

    #[test]
    fn invalid_bodies_metadata_and_redirects_do_not_enter_a_profile() {
        let dir = tempfile::tempdir().unwrap();
        let mut scripts = ProfileScripts::load(dir.path(), Default::default()).unwrap();
        let (key, mut response) = sample("/app.js");
        let body = response.body.clone();
        response.body = vec![b'a'; MAX_BODY + 1];
        assert!(scripts.insert(&key, &response, Duration::ZERO).is_none());
        response.body = body;
        response.status = 429;
        assert!(scripts.insert(&key, &response, Duration::ZERO).is_none());
        response.status = 200;
        response.redirected_from.push(response.url.clone());
        assert!(scripts.insert(&key, &response, Duration::ZERO).is_none());
        response.redirected_from.clear();
        response
            .headers
            .insert("content-type".into(), "text/html".into());
        assert!(scripts.insert(&key, &response, Duration::ZERO).is_none());
        let page = Url::parse("https://example.test/page").unwrap();
        for path in [
            "/app.js?token=sample",
            "/file.json",
            "https://other.test/library.js",
        ] {
            let req = ResourceRequest::subresource(ResourceType::Script, &page);
            assert!(ScriptKey::for_request(&page.join(path).unwrap(), &req).is_none());
        }
    }

    #[test]
    fn snapshot_is_bounded_and_damage_is_an_individual_miss() {
        let dir = tempfile::tempdir().unwrap();
        let mut cache = ProfileScripts::load(dir.path(), Default::default()).unwrap();
        for n in 0..45 {
            let (key, response) = sample(&format!("/file-{n}.js"));
            cache.insert(&key, &response, Duration::ZERO).unwrap();
        }
        assert_eq!(cache.entries.len(), 40);
        let first = cache.entries.values_mut().next().unwrap();
        first.body[0] = b'!';
        cache.save().unwrap();
        assert_eq!(
            ProfileScripts::load(dir.path(), Default::default())
                .unwrap()
                .entries
                .len(),
            39
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(dir.path().join(NAME))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o077,
                0
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn does_not_read_or_write_through_a_cache_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("unrelated");
        fs::write(&target, "other").unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join(NAME)).unwrap();
        let mut cache = ProfileScripts::load(dir.path(), Default::default()).unwrap();
        let (key, response) = sample("/file.js");
        cache.insert(&key, &response, Duration::ZERO).unwrap();
        assert!(cache.save().is_err());
        assert_eq!(fs::read_to_string(target).unwrap(), "other");
    }
}
