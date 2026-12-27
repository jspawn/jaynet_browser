//! The same network grants apply at startup and in the worker.
use anyhow::{Result, ensure};
// Address classification adapted from H5i v0.5.7 (Apache-2.0).
use url::Url;
#[derive(Clone)]
pub struct Policy {
    public_only: bool,
    origins: Vec<(Url, bool)>,
}

pub struct Verdict(Option<String>);
impl Verdict {
    pub fn is_allowed(&self) -> bool {
        self.0.is_none()
    }
    pub fn reason(&self) -> Option<&str> {
        self.0.as_deref()
    }
}
impl Policy {
    pub fn check(&self, url: &Url) -> Verdict {
        let Some(host) = url.host_str() else {
            return Verdict(Some("missing host".into()));
        };
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Verdict(Some("expected HTTP(S) without credentials".into()));
        }
        let local = is_loopback(host.trim_end_matches('.'));
        if (self.public_only || !local)
            && (local
                || host
                    .trim_matches(['[', ']'])
                    .parse()
                    .is_ok_and(is_internal_address))
        {
            return Verdict(Some("internal addresses are disabled".into()));
        }
        if self.origins.iter().any(|(grant, wildcard)| {
            let base = grant.host_str().unwrap_or_default();
            url.scheme() == grant.scheme()
                && url.port() == grant.port()
                && (host == base
                    || (*wildcard
                        && host
                            .strip_suffix(base)
                            .is_some_and(|prefix| prefix.ends_with('.'))))
        }) {
            return Verdict(None);
        }
        Verdict(Some(format!(
            "origin {} is not in the allowlist",
            url.origin().ascii_serialization()
        )))
    }
}

pub fn build(allow: &[String], target: &str, public_only: bool) -> Result<Policy> {
    let target = crate::web_url(target)?;
    let mut policy = Policy {
        public_only,
        origins: vec![(Url::parse(&target)?, false)],
    };
    for grant in allow {
        let (scheme, authority) = grant.split_once("://").unwrap_or(("https", grant));
        let host = authority.strip_prefix("*.").unwrap_or(authority);
        ensure!(
            !host.is_empty()
                && !host.starts_with('.')
                && !host.contains(['/', '@', '?', '#', '*', '\\'])
                && !host.contains(char::is_whitespace),
            "expected an origin or domain grant"
        );
        let origin = crate::web_url(&format!("{scheme}://{host}"))?;
        policy
            .origins
            .push((Url::parse(&origin)?, authority.starts_with("*.")));
    }
    Ok(policy)
}

// Filter the actual socket candidates so there is no second DNS lookup
// between the policy decision and the connection.
#[derive(Clone)]
pub struct Resolver(pub bool);
use hyper_util::client::legacy::connect::dns::Name;
use std::{
    future::Future,
    io,
    net::SocketAddr,
    pin::Pin,
    task::{Context, Poll},
};

fn checked(
    addresses: Vec<SocketAddr>,
    public_only: bool,
) -> io::Result<std::vec::IntoIter<SocketAddr>> {
    if public_only && addresses.iter().any(|a| is_internal_address(a.ip())) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "internal DNS address",
        ));
    }
    Ok(addresses.into_iter())
}

impl tower_service::Service<Name> for Resolver {
    type Response = std::vec::IntoIter<SocketAddr>;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = io::Result<Self::Response>> + Send>>;
    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn call(&mut self, name: Name) -> Self::Future {
        let public_only = self.0;
        Box::pin(async move {
            let addresses = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                tokio::net::lookup_host((name.as_str(), 0)),
            )
            .await??
            .collect();
            if !public_only && is_loopback(name.as_str().trim_end_matches('.')) {
                let addresses: Vec<std::net::SocketAddr> = addresses;
                if addresses.iter().any(|a| !a.ip().is_loopback()) {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "non-loopback address",
                    ));
                }
                return checked(addresses, false);
            }
            checked(addresses, true)
        })
    }
}

pub fn is_internal_address(addr: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match addr {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            a == 0 || a >= 224 || v4.is_documentation() ||
            matches!((a,b,c),(192,0,0|2)|(192,88,99)|(198,18..=19,_)) ||
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                // 100.64.0.0/10, carrier-grade NAT, which `std` does not name.
                || (v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1]))
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_internal_address(IpAddr::V4(mapped));
            }
            let [first, second, ..] = v6.segments();
            // Only global unicast, excluding special use and transition networks.
            !(0x2000..=0x3fff).contains(&first)
                || (first == 0x2001 && (second <= 0x1ff || second == 0xdb8))
                || first == 0x2002
                || (0x3fff == first && second <= 0xfff)
        }
    }
}

pub(crate) fn is_loopback(host: &str) -> bool {
    // `localhost` and its subdomains resolve to loopback by convention.
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }

    // Everything else must be an *address*, parsed, not string-matched. A
    // literal `127.` prefix looks like the 127.0.0.0/8 loopback block but also
    // matches the perfectly public DNS name `127.evil.com`, which would hand an
    // allowlist bypass to any page that references it. And IPv6 loopback
    // arrives from `host_str` as `[::1]` *with* the brackets, so a bare `::1`
    // comparison never fires. Parsing settles both.
    let literal = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    match literal.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => v4.octets()[0] == 127, // 127.0.0.0/8
        Ok(std::net::IpAddr::V6(v6)) => v6.is_loopback(),      // ::1
        Err(_) => false,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grants_respect_origin_and_internal_boundaries() {
        let policy = build(
            &["*.example.org".into(), "127.0.0.1".into()],
            "https://docs.example.com/page",
            true,
        )
        .unwrap();
        for url in ["https://docs.example.com/other", "https://cdn.example.org"] {
            assert!(policy.check(&url.parse().unwrap()).is_allowed());
        }
        for url in [
            "http://docs.example.com",
            "https://cdn.example.org:444",
            "https://other.example.com",
            "https://127.0.0.1",
            "https://[::1]",
            "https://169.254.169.254",
        ] {
            assert!(!policy.check(&url.parse().unwrap()).is_allowed());
        }
        for bad in [
            "*",
            "file:///tmp",
            "https://name:secret@example.org",
            "example.org/path",
        ] {
            assert!(build(&[bad.into()], "https://example.com", true).is_err());
        }
    }

    #[test]
    fn explicitly_granted_loopback_only() {
        let p = build(&[], "http://localhost:9001/", false).unwrap();
        let private = "http://192.168.0.1/";
        assert!(
            !build(&[], private, false)
                .unwrap()
                .check(&private.parse().unwrap())
                .is_allowed()
        );
        assert!(
            !p.check(&"http://localhost:9002/".parse().unwrap())
                .is_allowed()
        );
        for s in [
            "0.1.2.3",
            "192.0.2.3",
            "198.18.0.1",
            "224.0.0.2",
            "64:ff9b::1",
            "2001:db8::1",
            "ff02::1",
        ] {
            assert!(is_internal_address(s.parse().unwrap()));
        }
    }
    #[test]
    fn reject_mixed_dns_answers() {
        let addresses = vec![
            "8.8.8.8:443".parse().unwrap(),
            "[::ffff:10.0.0.1]:443".parse().unwrap(),
        ];
        assert!(checked(addresses.clone(), true).is_err());
        assert_eq!(checked(addresses, false).unwrap().count(), 2);
    }
}
