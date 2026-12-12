use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Cloudflare substitutes this address on subrequests between different zones.
const WORKER_ADDRESS: Ipv6Addr = Ipv6Addr::new(0x2a06, 0x98c0, 0x3600, 0, 0, 0, 0, 0x103);

/// Only the overwrite mode pairs a Class E address with the original IPv6 address.
/// A native IPv4 request must never switch identities based on a secondary header.
pub(crate) fn visitor(primary: &str, original_v6: Option<&str>) -> Option<IpAddr> {
    let parsed = primary.parse::<IpAddr>().ok()?;
    match parsed {
        IpAddr::V4(v4) if v4.octets()[0] >= 240 && !v4.is_broadcast() => {
            public_v6(original_v6?.parse().ok()?)
        }
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => public_v6(v6),
    }
}

fn public_v4(ip: Ipv4Addr) -> Option<IpAddr> {
    let [first, second, ..] = ip.octets();
    let private_peer = ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || first == 0
        || first >= 224
        || (first == 100 && (64..=127).contains(&second));
    (!private_peer).then_some(IpAddr::V4(ip))
}

fn public_v6(ip: Ipv6Addr) -> Option<IpAddr> {
    // The public route only accepts global unicast prefixes, never a mapped IPv4 peer.
    (ip.segments()[0] >> 13 == 0b001 && ip != WORKER_ADDRESS).then_some(IpAddr::V6(ip))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_addresses_ignore_unrelated_secondary_values() {
        for (input, expected) in [
            ("192.0.2.4", "192.0.2.4"),
            ("2001:0db8:0:0::7", "2001:db8::7"),
        ] {
            let address = visitor(input, Some("2001:db8::ff")).unwrap();
            assert_eq!(address.to_string(), expected);
        }
    }

    #[test]
    fn reconstructs_only_the_overwritten_family() {
        for ip in ["240.0.0.0", "250.22.8.16", "255.255.255.254"] {
            assert_eq!(
                visitor(ip, Some("2001:db8::3")),
                Some("2001:db8::3".parse().unwrap())
            );
            assert_eq!(visitor(ip, None), None);
            for other in [
                "",
                "192.0.2.1",
                "2001:db8::a, ::1",
                "::ffff:192.0.2.1",
                "::1",
                "fe80::1",
                "fc00::1",
                "2a06:98c0:3600::103",
            ] {
                assert_eq!(visitor(ip, Some(other)), None);
            }
        }
    }

    #[test]
    fn rejects_ambiguous_or_non_visitor_values() {
        for ip in [
            "",
            " 192.0.2.1",
            "192.0.2.1:1234",
            "[2001:db8::5]:22",
            "0.0.0.0",
            "127.0.0.1",
            "10.0.0.1",
            "100.64.0.1",
            "169.254.1.1",
            "224.0.0.1",
            "192.0.2.1,192.0.2.2",
            "::",
            "::ffff:192.0.2.1",
            "::1",
            "fe80::3%lo",
            "2a06:98c0:3600::103",
            "255.255.255.255",
        ] {
            assert_eq!(visitor(ip, Some("2001:db8::1")), None, "{ip}");
        }
    }
}
