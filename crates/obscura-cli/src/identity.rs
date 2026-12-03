//! Named identities: a saved proxy, browser profile, timezone, geolocation,
//! User-Agent, and cookie/localStorage directory, selected per run with
//! `--identity <name>`.
//!
//! Each identity is a directory under the identities root:
//!
//! ```text
//! <root>/<name>/identity.json   settings
//! <root>/<name>/storage/        default --storage-dir
//! ```

use std::path::{Path, PathBuf};

use anyhow::{bail, Context};
use serde::{Deserialize, Serialize};

pub const CONFIG_FILE: &str = "identity.json";
const STORAGE_SUBDIR: &str = "storage";

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    /// Proxy URL. `${VAR}` is replaced with the environment variable at load
    /// time, so credentials can stay out of the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
    /// Index into the built-in browser profile pool (`OBSCURA_PROFILE`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<usize>,
    /// IANA zone (`OBSCURA_TIMEZONE`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    /// `lat,lon` (`OBSCURA_GEOLOCATION`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geolocation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stealth: bool,
    /// Overrides `<root>/<name>/storage`. Relative paths resolve against the
    /// identity directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_dir: Option<PathBuf>,
}

/// An identity with environment references expanded and paths made absolute,
/// ready to apply to a run.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub proxy: Option<String>,
    pub profile: Option<usize>,
    pub timezone: Option<String>,
    pub geolocation: Option<String>,
    pub user_agent: Option<String>,
    pub stealth: bool,
    pub storage_dir: PathBuf,
}

/// `OBSCURA_IDENTITIES_DIR`, else the platform config directory.
pub fn root_dir() -> anyhow::Result<PathBuf> {
    let env = |key: &str| std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = env("OBSCURA_IDENTITIES_DIR") {
        return Ok(dir);
    }
    let config = if cfg!(windows) {
        env("APPDATA")
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))
    };
    match config {
        Some(dir) => Ok(dir.join("obscura").join("identities")),
        None => bail!("Cannot locate a config directory; set OBSCURA_IDENTITIES_DIR"),
    }
}

pub fn validate_name(name: &str) -> anyhow::Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !ok {
        bail!(
            "Invalid identity name {name:?}: use 1-64 letters, digits, '-', '_' or '.', not starting with '.'"
        );
    }
    Ok(())
}

impl Identity {
    pub fn validate(&self) -> anyhow::Result<()> {
        if let Some(index) = self.profile {
            let count = obscura_browser::profiles::PROFILES.len();
            if index >= count {
                bail!("profile {index} is out of range (0-{})", count - 1);
            }
        }
        if let Some(ref geo) = self.geolocation {
            parse_geolocation(geo)?;
        }
        if let Some(ref tz) = self.timezone {
            if tz.trim().is_empty() {
                bail!("timezone is empty");
            }
        }
        Ok(())
    }

    pub fn resolve(&self, identity_dir: &Path) -> anyhow::Result<Resolved> {
        self.validate()?;
        let proxy = match self.proxy {
            Some(ref p) => Some(expand_env(p, |k| std::env::var(k).ok()).context("proxy")?),
            None => None,
        };
        let storage_dir = self.storage_dir_in(identity_dir);
        Ok(Resolved {
            proxy,
            profile: self.profile,
            timezone: self.timezone.clone(),
            geolocation: self.geolocation.clone(),
            user_agent: self.user_agent.clone(),
            stealth: self.stealth,
            storage_dir,
        })
    }

    pub fn storage_dir_in(&self, identity_dir: &Path) -> PathBuf {
        match self.storage_dir {
            Some(ref dir) if dir.is_absolute() => dir.clone(),
            Some(ref dir) => identity_dir.join(dir),
            None => identity_dir.join(STORAGE_SUBDIR),
        }
    }
}

fn parse_geolocation(raw: &str) -> anyhow::Result<(f64, f64)> {
    let parsed = raw.split_once(',').and_then(|(lat, lon)| {
        Some((lat.trim().parse::<f64>().ok()?, lon.trim().parse::<f64>().ok()?))
    });
    match parsed {
        Some((lat, lon)) if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) => {
            Ok((lat, lon))
        }
        _ => bail!("geolocation {raw:?} must be \"lat,lon\" in degrees"),
    }
}

/// Replace each `${NAME}` with `lookup(NAME)`. An unset variable is an error
/// rather than an empty string, so a missing password fails loudly instead of
/// sending an unauthenticated proxy request.
pub fn expand_env(
    input: &str,
    lookup: impl Fn(&str) -> Option<String>,
) -> anyhow::Result<String> {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after
            .find('}')
            .with_context(|| format!("unterminated ${{ in {input:?}"))?;
        let name = &after[..end];
        if name.is_empty()
            || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            bail!("invalid variable name {name:?}");
        }
        match lookup(name) {
            Some(value) => out.push_str(&value),
            None => bail!("environment variable {name} is not set"),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// True when the proxy URL carries a literal password (not a `${VAR}`).
pub fn has_literal_password(proxy: &str) -> bool {
    let rest = proxy.split_once("://").map_or(proxy, |(_, r)| r);
    let Some(at) = rest.rfind('@') else {
        return false;
    };
    match rest[..at].split_once(':') {
        Some((_, pass)) => !pass.is_empty() && !(pass.starts_with("${") && pass.ends_with('}')),
        None => false,
    }
}

/// The proxy URL for display: the username (which often carries provider
/// targeting such as country and session) is kept, a literal password is
/// masked, and a `${VAR}` reference is shown as written.
pub fn display_proxy(proxy: &str) -> String {
    if !has_literal_password(proxy) {
        return proxy.to_string();
    }
    let (scheme, rest) = match proxy.split_once("://") {
        Some((scheme, rest)) => (format!("{scheme}://"), rest),
        None => (String::new(), proxy),
    };
    let at = rest.rfind('@').expect("has_literal_password checked for '@'");
    let user = rest[..at].split_once(':').map_or(&rest[..at], |(u, _)| u);
    format!("{scheme}{user}:***@{}", &rest[at + 1..])
}

pub fn identity_dir(root: &Path, name: &str) -> anyhow::Result<PathBuf> {
    validate_name(name)?;
    Ok(root.join(name))
}

pub fn load(root: &Path, name: &str) -> anyhow::Result<(Identity, PathBuf)> {
    let dir = identity_dir(root, name)?;
    let path = dir.join(CONFIG_FILE);
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!(
            "No identity named {name:?} (looked for {}). Create it with `obscura identity add {name}`.",
            path.display()
        ),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let identity: Identity =
        serde_json::from_str(&raw).with_context(|| format!("parsing {}", path.display()))?;
    Ok((identity, dir))
}

pub fn load_resolved(root: &Path, name: &str) -> anyhow::Result<Resolved> {
    let (identity, dir) = load(root, name)?;
    identity
        .resolve(&dir)
        .with_context(|| format!("identity {name:?}"))
}

/// Write `<root>/<name>/identity.json`. The directory and file are owner-only
/// on unix because the proxy URL and the storage directory hold credentials.
pub fn save(root: &Path, name: &str, identity: &Identity, overwrite: bool) -> anyhow::Result<PathBuf> {
    identity.validate()?;
    let dir = identity_dir(root, name)?;
    let path = dir.join(CONFIG_FILE);
    if path.exists() && !overwrite {
        bail!("Identity {name:?} already exists; pass --force to replace its settings");
    }
    create_private_dir(&dir)?;
    let mut json = serde_json::to_string_pretty(identity)?;
    json.push('\n');
    write_private_file(&path, json.as_bytes())?;
    Ok(path)
}

pub fn list(root: &Path) -> anyhow::Result<Vec<String>> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", root.display())),
    };
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.path().join(CONFIG_FILE).is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| validate_name(n).is_ok())
        .collect();
    names.sort();
    Ok(names)
}

/// Delete the identity directory, including its default storage directory.
/// A custom `storage_dir` outside the identity directory is left in place and
/// returned so the caller can report it.
pub fn remove(root: &Path, name: &str) -> anyhow::Result<Option<PathBuf>> {
    let (identity, dir) = load(root, name)?;
    let storage = identity.storage_dir_in(&dir);
    let external = (!storage.starts_with(&dir)).then_some(storage);
    std::fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display()))?;
    Ok(external)
}

fn create_private_dir(dir: &Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .with_context(|| format!("creating {}", dir.display()))
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))
    }
}

fn write_private_file(path: &Path, contents: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .with_context(|| format!("writing {}", path.display()))?;
    file.write_all(contents)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "obscura-identity-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn names_are_restricted_to_safe_path_components() {
        for ok in ["bob", "us-1", "a_b.c", "X9"] {
            assert!(validate_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", ".", "..", ".hidden", "a/b", "a\\b", "with space", &"x".repeat(65)] {
            assert!(validate_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn expand_env_substitutes_and_rejects_unset() {
        let lookup = |k: &str| (k == "PASS").then(|| "s3cret".to_string());
        assert_eq!(
            expand_env("http://u:${PASS}@h:1", lookup).unwrap(),
            "http://u:s3cret@h:1"
        );
        assert_eq!(expand_env("http://h:1", lookup).unwrap(), "http://h:1");
        assert!(expand_env("http://u:${MISSING}@h:1", lookup).is_err());
        assert!(expand_env("http://u:${PASS@h:1", lookup).is_err());
        assert!(expand_env("http://u:${}@h:1", lookup).is_err());
    }

    #[test]
    fn literal_password_detection() {
        assert!(has_literal_password("http://user:pw@h:1"));
        assert!(!has_literal_password("http://user:${PW}@h:1"));
        assert!(!has_literal_password("http://user@h:1"));
        assert!(!has_literal_password("socks5://h:1080"));
    }

    #[test]
    fn display_proxy_masks_only_literal_passwords() {
        assert_eq!(
            display_proxy("http://user-country-us:pw@h:1"),
            "http://user-country-us:***@h:1"
        );
        assert_eq!(display_proxy("http://u:${PW}@h:1"), "http://u:${PW}@h:1");
        assert_eq!(display_proxy("socks5://h:1080"), "socks5://h:1080");
    }

    #[test]
    fn validate_checks_profile_and_geolocation() {
        let count = obscura_browser::profiles::PROFILES.len();
        assert!(Identity { profile: Some(count - 1), ..Default::default() }.validate().is_ok());
        assert!(Identity { profile: Some(count), ..Default::default() }.validate().is_err());
        assert!(Identity { geolocation: Some("40.7,-74.0".into()), ..Default::default() }.validate().is_ok());
        assert!(Identity { geolocation: Some("40.7".into()), ..Default::default() }.validate().is_err());
        assert!(Identity { geolocation: Some("91,0".into()), ..Default::default() }.validate().is_err());
    }

    #[test]
    fn unknown_fields_are_rejected() {
        assert!(serde_json::from_str::<Identity>(r#"{"proxi":"http://h:1"}"#).is_err());
    }

    #[test]
    fn save_load_list_remove_round_trip() {
        let root = temp_root("roundtrip");
        let identity = Identity {
            proxy: Some("http://u:${OBSCURA_TEST_UNUSED}@h:1".into()),
            profile: Some(1),
            timezone: Some("America/New_York".into()),
            stealth: true,
            ..Default::default()
        };
        save(&root, "bob", &identity, false).unwrap();
        assert!(save(&root, "bob", &identity, false).is_err());
        save(&root, "alice", &Identity::default(), false).unwrap();
        assert_eq!(list(&root).unwrap(), vec!["alice", "bob"]);

        let (loaded, dir) = load(&root, "bob").unwrap();
        assert_eq!(loaded, identity);
        assert_eq!(dir, root.join("bob"));

        let resolved = Identity::default().resolve(&dir).unwrap();
        assert_eq!(resolved.storage_dir, root.join("bob").join("storage"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir), 0o700);
            assert_eq!(mode(&dir.join(CONFIG_FILE)), 0o600);
        }

        assert_eq!(remove(&root, "bob").unwrap(), None);
        assert_eq!(list(&root).unwrap(), vec!["alice"]);
        assert!(load(&root, "bob").is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn storage_dir_resolution() {
        let dir = Path::new("/ids/bob");
        let rel = Identity { storage_dir: Some("data".into()), ..Default::default() };
        assert_eq!(rel.resolve(dir).unwrap().storage_dir, dir.join("data"));
        let abs = Identity { storage_dir: Some("/elsewhere".into()), ..Default::default() };
        assert_eq!(abs.resolve(dir).unwrap().storage_dir, PathBuf::from("/elsewhere"));
    }

    #[test]
    fn list_of_missing_root_is_empty() {
        let root = std::env::temp_dir().join("obscura-identity-does-not-exist-xyz");
        assert!(list(&root).unwrap().is_empty());
    }
}
