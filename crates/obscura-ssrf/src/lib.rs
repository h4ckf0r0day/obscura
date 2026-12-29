//! The SSRF policy every Obscura transport shares: which IP addresses an
//! outbound request may never reach, the process-wide env opt-in that lifts
//! the restriction for local testing, and the scoped allowlist
//! (`--allow-network` / `OBSCURA_ALLOW_NETWORK`) that opens single CIDR
//! ranges without opening every private network.
//!
//! This crate has no dependencies on purpose. `obscura-net` (reqwest and wreq
//! transports) and `obscura-render` (the synchronous compatibility loader for
//! images and fonts) both enforce the same deny-set from here, so the checks
//! can never disagree.

use std::net::{IpAddr, Ipv4Addr};

/// Process-wide opt-in via env var. Older flow that issue #4 introduced. The
/// new `--allow-private-network` CLI flag (issue #33) sets a per-client field
/// that is OR'd with this so existing scripts and Docker setups that pin the
/// env var keep working unchanged.
pub fn env_allows_private_network() -> bool {
    matches!(
        std::env::var("OBSCURA_ALLOW_PRIVATE_NETWORK")
            .ok()
            .as_deref()
            .map(str::trim)
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("1") | Some("true") | Some("yes") | Some("on")
    )
}

/// One CIDR range an operator explicitly allowed through
/// `--allow-network <CIDR>` (mirrored into `OBSCURA_ALLOW_NETWORK`).
///
/// The scoped escape hatch exists for setups that legitimately route a
/// range the default deny-set covers - Clash fake-ip answers inside
/// 198.18.0.0/15, a WSL2 NAT segment - without opening every private
/// address (and with it cloud metadata) the way
/// `--allow-private-network` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllowedNetwork {
    base: IpAddr,
    prefix: u8,
}

impl AllowedNetwork {
    /// Parse `addr/prefix` (or a bare address, which means a full-length
    /// prefix). Invalid input returns `None` so a typo cannot widen access.
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        let (addr, prefix) = match value.split_once('/') {
            Some((addr, prefix)) => (addr, Some(prefix.trim().parse::<u8>().ok()?)),
            None => (value, None),
        };
        let base: IpAddr = addr.trim().parse().ok()?;
        let max = if base.is_ipv4() { 32 } else { 128 };
        let prefix = prefix.unwrap_or(max);
        if prefix > max {
            return None;
        }
        Some(Self { base, prefix })
    }

    /// Whether `ip` falls inside this range. An IPv4 range also matches the
    /// IPv4-mapped IPv6 spelling of its addresses, because that is how the
    /// same host appears on a dual-stack socket.
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.base, ip) {
            (IpAddr::V4(base), IpAddr::V4(ip)) => {
                let mask = prefix_mask_v4(self.prefix);
                (u32::from(base) & mask) == (u32::from(ip) & mask)
            }
            (IpAddr::V6(base), IpAddr::V6(ip)) => {
                let mask = prefix_mask_v6(self.prefix);
                (u128::from(base) & mask) == (u128::from(ip) & mask)
            }
            (IpAddr::V4(_), IpAddr::V6(ip)) => ip
                .to_ipv4_mapped()
                .is_some_and(|v4| self.contains(IpAddr::V4(v4))),
            (IpAddr::V6(_), IpAddr::V4(_)) => false,
        }
    }
}

fn prefix_mask_v4(prefix: u8) -> u32 {
    if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - u32::from(prefix.min(32)))
    }
}

fn prefix_mask_v6(prefix: u8) -> u128 {
    if prefix == 0 {
        0
    } else {
        u128::MAX << (128 - u32::from(prefix.min(128)))
    }
}

/// Parse a comma- or newline-separated list of CIDR ranges, dropping
/// entries that do not parse.
pub fn parse_allowed_networks(value: &str) -> Vec<AllowedNetwork> {
    value
        .split([',', '\t', '\n'])
        .filter_map(AllowedNetwork::parse)
        .collect()
}

/// The scoped allowlist configured for this process, if any.
pub fn env_allowed_networks() -> Vec<AllowedNetwork> {
    std::env::var("OBSCURA_ALLOW_NETWORK")
        .ok()
        .map(|value| parse_allowed_networks(&value))
        .unwrap_or_default()
}

/// True when `ip` must never be the target of an outbound request from the
/// engine: loopback, RFC1918 private, link-local (incl. the 169.254.169.254
/// cloud-metadata endpoint), broadcast, documentation, the unspecified address
/// (0.0.0.0 / ::, which the OS routes to localhost), IPv6 unique-local
/// (fc00::/7), and any IPv4-mapped/compatible IPv6 form of the above.
/// Centralizes the SSRF deny-set so the literal-host check and the
/// DNS-resolution check (`SsrfGuardResolver`) can never disagree.
pub fn is_forbidden_ip(ip: IpAddr) -> bool {
    is_forbidden_ip_allowing(ip, &[])
}

/// Like [`is_forbidden_ip`], but a range in `allowed` takes precedence over
/// the deny-set. The allowlist is applied to embedded IPv4 destinations too
/// (IPv4-mapped, NAT64, 6to4), since that is the address the request reaches.
///
/// Teredo is deliberately exempt: its client field is XOR-obfuscated, so a
/// value that matches an allowed range does not name the actual destination.
/// The whole form must clear the plain deny-set, which keeps the obfuscation
/// from turning an allowlist into an SSRF hole.
pub fn is_forbidden_ip_allowing(ip: IpAddr, allowed: &[AllowedNetwork]) -> bool {
    if allowed.iter().any(|network| network.contains(ip)) {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || o[0] == 0
                // std's is_private() covers only RFC1918, so add the IANA
                // special-purpose ranges that also host internal services and
                // are common SSRF targets:
                //   100.64.0.0/10  CGNAT / RFC6598 — cloud metadata (e.g.
                //                  Alibaba 100.100.100.200) lives here.
                //   198.18.0.0/15  benchmarking / RFC2544.
                //   192.88.99.0/24 6to4 relay anycast / RFC7526.
                || (o[0] == 100 && (64..=127).contains(&o[1]))
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
                || (o[0] == 192 && o[1] == 88 && o[2] == 99)
                // Most of 192.0.0.0/24 is special-purpose and not globally
                // reachable. Keep the two globally reachable PCP anycast
                // assignments usable rather than blocking the entire /24.
                || (o[0] == 192
                    && o[1] == 0
                    && o[2] == 0
                    && o[3] != 9
                    && o[3] != 10)
                // 240.0.0.0/4 is reserved (255.255.255.255 was already
                // covered by is_broadcast()).
                || o[0] >= 240
        }
        IpAddr::V6(v6) => {
            if v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
                || v6.is_multicast()
            {
                return true;
            }
            // Unwrap IPv4-mapped (::ffff:a.b.c.d) and IPv4-compatible (::a.b.c.d)
            // forms and re-check the embedded v4 so e.g. [::ffff:127.0.0.1] or
            // [::ffff:169.254.169.254] cannot slip past the v6 arm.
            if let Some(v4) = v6.to_ipv4_mapped().or_else(|| v6.to_ipv4()) {
                return is_forbidden_ip_allowing(IpAddr::V4(v4), allowed);
            }

            let s = v6.segments();
            // IPv4/IPv6 translation prefix (RFC 6052). Only /96 has a fixed
            // embedded-address position; the local-use /48 is therefore
            // blocked outright below.
            if s[0] == 0x64
                && s[1] == 0xff9b
                && s[2] == 0
                && s[3] == 0
                && s[4] == 0
                && s[5] == 0
            {
                return is_forbidden_ip_allowing(
                    IpAddr::V4(Ipv4Addr::new(
                        (s[6] >> 8) as u8,
                        s[6] as u8,
                        (s[7] >> 8) as u8,
                        s[7] as u8,
                    )),
                    allowed,
                );
            }
            // 6to4 carries its IPv4 endpoint in bits 16..48.
            if s[0] == 0x2002 {
                return is_forbidden_ip_allowing(
                    IpAddr::V4(Ipv4Addr::new(
                        (s[1] >> 8) as u8,
                        s[1] as u8,
                        (s[2] >> 8) as u8,
                        s[2] as u8,
                    )),
                    allowed,
                );
            }
            // Teredo (RFC 4380, 2001:0::/32) carries the server's IPv4 in
            // bits 32..64 and the client's public IPv4, bit-inverted, in the
            // last 32 bits. Either one embedding a forbidden address is
            // refused, like the other IPv4-in-IPv6 forms above.
            if s[0] == 0x2001 && s[1] == 0 {
                let server = Ipv4Addr::new(
                    (s[2] >> 8) as u8,
                    s[2] as u8,
                    (s[3] >> 8) as u8,
                    s[3] as u8,
                );
                let client = Ipv4Addr::new(
                    !(s[6] >> 8) as u8,
                    !s[6] as u8,
                    !(s[7] >> 8) as u8,
                    !s[7] as u8,
                );
                return is_forbidden_ip(IpAddr::V4(server)) || is_forbidden_ip(IpAddr::V4(client));
            }

            // Discard-only, local-use NAT64, and documentation prefixes.
            (s[0] == 0x100 && s[1] == 0 && s[2] == 0 && s[3] == 0)
                || (s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1)
                || (s[0] == 0x2001 && s[1] == 0x0db8)
                || (s[0] == 0x3fff && s[1] & 0xf000 == 0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(value: &str) -> IpAddr {
        value.parse().unwrap()
    }

    #[test]
    fn cidr_parsing_rejects_widening_typos() {
        assert_eq!(
            AllowedNetwork::parse("198.18.0.0/15"),
            Some(AllowedNetwork { base: ip("198.18.0.0"), prefix: 15 })
        );
        // A bare address is a single host, not a wildcard.
        assert_eq!(
            AllowedNetwork::parse(" 10.0.0.1 "),
            Some(AllowedNetwork { base: ip("10.0.0.1"), prefix: 32 })
        );
        assert!(AllowedNetwork::parse("198.18.0.0/33").is_none());
        assert!(AllowedNetwork::parse("::1/129").is_none());
        assert!(AllowedNetwork::parse("not-an-ip/8").is_none());
        assert!(AllowedNetwork::parse("").is_none());
        assert_eq!(
            parse_allowed_networks("198.18.0.0/15, bogus, 2001:db8::/32").len(),
            2
        );
    }

    #[test]
    fn scoped_allowlist_opens_only_the_listed_range() {
        let allowed = parse_allowed_networks("198.18.0.0/15");
        assert!(is_forbidden_ip(ip("198.18.1.206")));
        assert!(!is_forbidden_ip_allowing(ip("198.18.1.206"), &allowed));
        assert!(!is_forbidden_ip_allowing(ip("198.19.255.255"), &allowed));
        // Metadata and RFC1918 stay closed: that is the point of scoping.
        assert!(is_forbidden_ip_allowing(ip("169.254.169.254"), &allowed));
        assert!(is_forbidden_ip_allowing(ip("127.0.0.1"), &allowed));
        assert!(is_forbidden_ip_allowing(ip("10.0.0.1"), &allowed));
    }

    #[test]
    fn allowlist_punches_through_embedded_ipv4_forms() {
        let allowed = parse_allowed_networks("198.18.0.0/15");
        for text in [
            "::ffff:198.18.1.206",
            "64:ff9b::198.18.1.206",
            "2002:c612:1ce::",
        ] {
            assert!(is_forbidden_ip(ip(text)), "{text} should be forbidden by default");
            assert!(!is_forbidden_ip_allowing(ip(text), &allowed), "{text} should be allowed");
        }
        // A 6to4 wrapper around metadata is still blocked.
        assert!(is_forbidden_ip_allowing(ip("2002:a9fe:a9fe::"), &allowed));
    }

    #[test]
    fn teredo_keeps_the_plain_deny_set() {
        // Server 65.54.227.120 is public; the XOR-obfuscated client field
        // decodes to 127.1.1.1. The allowlist must not open the obfuscated form.
        let teredo = ip("2001:0:4136:e378:8000:63bf:80fe:fefe");
        assert!(is_forbidden_ip(teredo));
        assert!(is_forbidden_ip_allowing(teredo, &parse_allowed_networks("127.0.0.0/8")));
    }

    #[test]
    fn ipv6_allowlist_matches_only_v6_ranges() {
        let allowed = parse_allowed_networks("::ffff:198.18.0.0/113");
        assert!(!is_forbidden_ip_allowing(ip("::ffff:198.18.1.206"), &allowed));
        assert!(is_forbidden_ip_allowing(ip("198.18.1.206"), &allowed));
    }
}
