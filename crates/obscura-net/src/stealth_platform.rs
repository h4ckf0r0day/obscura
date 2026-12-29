/// The OS family the stealth identity claims. The default is Windows, the
/// identity `--stealth` has always used, so upgrading changes nothing.
/// `host` (see [`StealthPlatform::host`]) matches the OS family of the
/// kernel the traffic exits from instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StealthPlatform {
    #[default]
    Windows,
    MacOS,
    Linux,
    Android,
}

impl StealthPlatform {
    /// The OS family this binary was built for.
    pub const fn host() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOS
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "android") {
            Self::Android
        } else {
            Self::Linux
        }
    }

    /// The platform for a User-Agent override, falling back to Linux.
    pub fn from_user_agent(ua: &str) -> Self {
        if ua.contains("Windows NT") {
            Self::Windows
        } else if ua.contains("Macintosh") {
            Self::MacOS
        } else if ua.contains("Android") {
            Self::Android
        } else {
            Self::Linux
        }
    }

    /// Android tablet User-Agents omit the Mobile token.
    pub fn is_phone(self, ua: &str) -> bool {
        self == Self::Android && ua.split_ascii_whitespace().any(|s| s == "Mobile")
    }

    /// CLI/env name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::MacOS => "macos",
            Self::Linux => "linux",
            Self::Android => "android",
        }
    }

    /// The User-Agent header of the identity. Pinned to Chrome 145 to match
    /// the wreq emulation profile (`Profile::Chrome145`); keep in lockstep
    /// when that profile bumps.
    pub const fn user_agent(self) -> &'static str {
        match self {
            Self::Windows => {
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
                 Chrome/145.0.0.0 Safari/537.36"
            }
            Self::MacOS => {
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) \
                 Chrome/145.0.0.0 Safari/537.36"
            }
            Self::Linux => {
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) \
                 Chrome/145.0.0.0 Safari/537.36"
            }
            Self::Android => {
                "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) \
                 Chrome/145.0.0.0 Mobile Safari/537.36"
            }
        }
    }

    /// `navigator.platform` value of the identity.
    pub const fn navigator_platform(self) -> &'static str {
        match self {
            Self::Windows => "Win32",
            Self::MacOS => "MacIntel",
            Self::Linux => "Linux x86_64",
            // Chromium's reduced platform ends in the digit 1.
            Self::Android => "Linux armv81",
        }
    }

    /// `sec-ch-ua-platform` value of the identity (unquoted; the client adds
    /// the quotes on the wire).
    pub const fn ua_platform(self) -> &'static str {
        match self {
            Self::Windows => "Windows",
            Self::MacOS => "macOS",
            Self::Linux => "Linux",
            Self::Android => "Android",
        }
    }

    /// `navigator.userAgentData.getHighEntropyValues(['platformVersion'])`
    /// value of the identity, and what `sec-ch-ua-platform-version` would
    /// carry. That header is a high-entropy hint Chrome sends only after an
    /// `Accept-CH` opt-in, which obscura does not honour, so no identity sends
    /// it on the wire. On Linux Chrome reports the kernel version.
    pub const fn ua_platform_version(self) -> &'static str {
        match self {
            Self::Windows => "15.0.0",
            Self::MacOS => "14.5.0",
            Self::Linux => "6.8.0",
            Self::Android => "15.0.0",
        }
    }

    /// Map onto the wreq emulation builder. Stealth builds only.
    #[cfg(feature = "stealth")]
    pub fn wreq(self) -> wreq_util::Platform {
        match self {
            Self::Windows => wreq_util::Platform::Windows,
            Self::MacOS => wreq_util::Platform::MacOS,
            Self::Linux => wreq_util::Platform::Linux,
            Self::Android => wreq_util::Platform::Android,
        }
    }
}

impl std::str::FromStr for StealthPlatform {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "windows" => Ok(Self::Windows),
            "macos" => Ok(Self::MacOS),
            "linux" => Ok(Self::Linux),
            "android" => Ok(Self::Android),
            "host" => Ok(Self::host()),
            other => Err(format!(
                "unknown platform {other:?}; expected windows, macos, linux, android, or host"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_the_historical_windows_identity() {
        assert_eq!(StealthPlatform::default(), StealthPlatform::Windows);
    }

    #[test]
    fn host_parses_to_the_build_target_os_family() {
        assert_eq!("host".parse::<StealthPlatform>(), Ok(StealthPlatform::host()));
        assert_eq!(" HOST ".parse::<StealthPlatform>(), Ok(StealthPlatform::host()));
    }

    #[test]
    fn host_is_a_valid_platform() {
        let host = StealthPlatform::host();
        assert!(matches!(
            host,
            StealthPlatform::Windows | StealthPlatform::MacOS | StealthPlatform::Linux | StealthPlatform::Android
        ));
    }

    #[test]
    fn from_str_round_trips_through_name() {
        for platform in [
            StealthPlatform::Windows,
            StealthPlatform::MacOS,
            StealthPlatform::Linux,
            StealthPlatform::Android,
        ] {
            let parsed = platform.name().parse::<StealthPlatform>().unwrap();
            assert_eq!(parsed, platform);
        }
    }

    #[test]
    fn from_str_is_case_and_whitespace_insensitive() {
        assert_eq!("WINDOWS ".parse::<StealthPlatform>(), Ok(StealthPlatform::Windows));
        assert_eq!(" macOS".parse::<StealthPlatform>(), Ok(StealthPlatform::MacOS));
        assert_eq!("LINUX".parse::<StealthPlatform>(), Ok(StealthPlatform::Linux));
    }

    #[test]
    fn from_user_agent_matches_each_identity_user_agent() {
        for platform in [
            StealthPlatform::Windows,
            StealthPlatform::MacOS,
            StealthPlatform::Linux,
            StealthPlatform::Android,
        ] {
            assert_eq!(StealthPlatform::from_user_agent(platform.user_agent()), platform);
        }
    }

    #[test]
    fn every_identity_has_a_platform_version() {
        assert_eq!(StealthPlatform::Windows.ua_platform_version(), "15.0.0");
        assert_eq!(StealthPlatform::MacOS.ua_platform_version(), "14.5.0");
        assert_eq!(StealthPlatform::Linux.ua_platform_version(), "6.8.0");
        assert_eq!(StealthPlatform::Android.ua_platform_version(), "15.0.0");
    }

    #[test]
    fn from_str_rejects_unknown_names() {
        let err = "freebsd".parse::<StealthPlatform>().unwrap_err();
        assert!(err.contains("freebsd"), "error should name the input: {err}");
    }
}
