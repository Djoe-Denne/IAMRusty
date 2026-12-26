//! Outbound HTTP only through operator-admitted named connectors, guarded against
//! connect-time DNS rebinding (STORY-040.05 E2 / ADR 0511 Pillar 3.2).

use apparatus_contracts::MAX_PAYLOAD_BYTES;
use async_trait::async_trait;
use futures::StreamExt;
use lazaret_domain::{ConnectorError, ConnectorProxy, ConnectorRegistry};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::Client;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

/// Return `true` when `ip` targets a forbidden internal or metadata CIDR.
///
/// Blocks loopback, RFC 1918 private networks, link-local / cloud IMDS
/// (`169.254.169.254`), CGNAT (`100.64.0.0/10`), IPv6 ULA (`fc00::/7`),
/// multicast, unspecified, broadcast, and reserved ranges.
#[must_use]
pub const fn is_forbidden_egress_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_ipv4(v4),
        IpAddr::V6(v6) => is_forbidden_ipv6(v6),
    }
}

const fn is_forbidden_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_unspecified()
        || (a == 0)
        || (a == 100 && (b & 0b1100_0000) == 64) // CGNAT 100.64.0.0/10
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 240
}

const fn is_forbidden_ipv6(ip: Ipv6Addr) -> bool {
    let [seg0, seg1, seg2, seg3, seg4, seg5, _, _] = ip.segments();
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_forbidden_ipv4(mapped);
    }
    let ipv4_compatible =
        seg0 == 0 && seg1 == 0 && seg2 == 0 && seg3 == 0 && seg4 == 0 && seg5 == 0;
    let nat64_well_known =
        seg0 == 0x0064 && seg1 == 0xff9b && seg2 == 0 && seg3 == 0 && seg4 == 0 && seg5 == 0;
    let nat64_local = seg0 == 0x0064 && seg1 == 0xff9b && seg2 == 0x0001;
    let discard_only = seg0 == 0x0100 && seg1 == 0 && seg2 == 0 && seg3 == 0;
    let teredo = seg0 == 0x2001 && seg1 == 0x0000;
    let benchmarking = seg0 == 0x2001 && seg1 == 0x0002 && seg2 == 0x0000;
    let six_to_four = seg0 == 0x2002;
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ipv4_compatible
        || nat64_well_known
        || nat64_local
        || discard_only
        || teredo
        || benchmarking
        || six_to_four
        || (seg0 & 0xfe00) == 0xfc00 // ULA fc00::/7
        || (seg0 & 0xffc0) == 0xfe80 // Link-local fe80::/10
        || (seg0 & 0xffc0) == 0xfec0 // Deprecated site-local
        || (seg0 == 0x2001 && seg1 == 0x0db8) // Documentation
}

/// Filter a batch of resolved socket addresses, failing closed if empty or if any
/// resolved address targets a forbidden internal/metadata CIDR.
///
/// # Errors
/// Returns `io::ErrorKind::PermissionDenied` when any address is disallowed or empty.
pub fn validate_resolved_addrs(addrs: Vec<SocketAddr>) -> io::Result<Vec<SocketAddr>> {
    if addrs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "egress DNS lookup returned no addresses",
        ));
    }
    for addr in &addrs {
        if is_forbidden_egress_ip(addr.ip()) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "egress target resolved to a forbidden internal or metadata IP",
            ));
        }
    }
    Ok(addrs)
}

type LookupFn = Arc<dyn Fn(String) -> Resolving + Send + Sync>;

/// Connect-time `reqwest::dns::Resolve` implementation that enforces IP validation
/// immediately before socket dial so `TTL=0` DNS rebinding cannot pivot to IMDS/RFC1918.
#[derive(Clone)]
pub struct AntiRebindingResolver {
    lookup: LookupFn,
}

impl AntiRebindingResolver {
    /// Production resolver backed by `tokio::net::lookup_host`.
    #[must_use]
    pub fn system() -> Self {
        Self {
            lookup: Arc::new(|host: String| {
                Box::pin(async move {
                    let resolved = tokio::net::lookup_host((host.as_str(), 0))
                        .await
                        .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
                    let validated = validate_resolved_addrs(resolved.collect())
                        .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
                    Ok(Box::new(validated.into_iter()) as Addrs)
                })
            }),
        }
    }

    /// Custom resolver wrapper (for deterministic DNS-rebinding simulation tests).
    #[must_use]
    pub fn with_lookup<F>(lookup: F) -> Self
    where
        F: Fn(&str) -> io::Result<Vec<SocketAddr>> + Send + Sync + 'static,
    {
        let lookup = Arc::new(lookup);
        Self {
            lookup: Arc::new(move |host: String| {
                let lookup = Arc::clone(&lookup);
                Box::pin(async move {
                    let raw = lookup(&host)
                        .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
                    let validated = validate_resolved_addrs(raw)
                        .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
                    Ok(Box::new(validated.into_iter()) as Addrs)
                })
            }),
        }
    }
}

impl Resolve for AntiRebindingResolver {
    fn resolve(&self, name: Name) -> Resolving {
        (self.lookup)(name.as_str().to_owned())
    }
}

/// Proxy: name in, bytes out. No plugin-chosen URL and connect-time anti-rebinding DNS.
#[derive(Clone)]
pub struct NamedConnectorProxy {
    registry: ConnectorRegistry,
    client: Client,
}

impl NamedConnectorProxy {
    /// Wire an admitted registry with system connect-time anti-rebinding DNS validation.
    ///
    /// # Errors
    ///
    /// Returns [`ConnectorError::FetchFailed`] if the HTTP client cannot be built.
    pub fn new(registry: ConnectorRegistry) -> Result<Self, ConnectorError> {
        Self::with_resolver(registry, AntiRebindingResolver::system())
    }

    /// Wire an admitted registry with an explicit connect-time [`AntiRebindingResolver`].
    ///
    /// # Errors
    ///
    /// Returns [`ConnectorError::FetchFailed`] if the HTTP client cannot be built.
    pub fn with_resolver(
        registry: ConnectorRegistry,
        resolver: AntiRebindingResolver,
    ) -> Result<Self, ConnectorError> {
        let client = Client::builder()
            .no_proxy()
            .dns_resolver(Arc::new(resolver))
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| ConnectorError::FetchFailed)?;
        Ok(Self { registry, client })
    }

    /// GET an admitted connector + relative path. Optional secret is injected as Bearer.
    ///
    /// # Errors
    ///
    /// Returns [`ConnectorError`] on name/path rejection or transport failure.
    pub async fn fetch(
        &self,
        name: &str,
        path: &str,
        injected_bearer: Option<&[u8]>,
    ) -> Result<Vec<u8>, ConnectorError> {
        let url = self.registry.join_url(name, path)?;
        if let Some(host) = url.host_str() {
            if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
                if is_forbidden_egress_ip(ip) {
                    return Err(ConnectorError::FetchFailed);
                }
            }
        }
        let bearer_token = if let Some(secret) = injected_bearer {
            let is_loopback_host = url.host_str().is_some_and(|host| {
                host.eq_ignore_ascii_case("localhost")
                    || host
                        .trim_matches(['[', ']'])
                        .parse::<IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback())
            });
            if url.scheme() != "https" && !is_loopback_host {
                return Err(ConnectorError::Rejected);
            }
            let token = std::str::from_utf8(secret).map_err(|_| ConnectorError::Rejected)?;
            if token.is_empty() || token.bytes().any(|b| b.is_ascii_control()) {
                return Err(ConnectorError::Rejected);
            }
            Some(token)
        } else {
            None
        };
        let mut request = self.client.get(url);
        if let Some(token) = bearer_token {
            request = request.bearer_auth(token);
        }
        let response = request
            .send()
            .await
            .map_err(|_| ConnectorError::FetchFailed)?;
        if !response.status().is_success() {
            return Err(ConnectorError::FetchFailed);
        }
        let mut body = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| ConnectorError::FetchFailed)?;
            body.extend_from_slice(&chunk);
            if body.len() > MAX_PAYLOAD_BYTES {
                return Err(ConnectorError::PayloadTooLarge);
            }
        }
        Ok(body)
    }

    /// Expose registry for tests.
    #[must_use]
    pub const fn registry(&self) -> &ConnectorRegistry {
        &self.registry
    }
}

#[async_trait]
impl ConnectorProxy for NamedConnectorProxy {
    async fn fetch(
        &self,
        name: &str,
        path: &str,
        injected_bearer: Option<&[u8]>,
    ) -> Result<Vec<u8>, ConnectorError> {
        Self::fetch(self, name, path, injected_bearer).await
    }

    fn authorize_secret(
        &self,
        name: &str,
        binding_id: &str,
        secret_path: &str,
    ) -> Result<(), ConnectorError> {
        self.registry
            .authorize_secret(name, binding_id, secret_path)
    }
}

#[cfg(test)]
mod tests {
    use super::{is_forbidden_egress_ip, validate_resolved_addrs, AntiRebindingResolver};
    use reqwest::dns::Resolve;
    use std::net::{IpAddr, SocketAddr};
    use std::str::FromStr;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn blocks_loopback_rfc1918_imds_cgnat_ula_and_mapped_ipv6_while_allowing_public_ips() {
        for blocked in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.10",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "::1",
            "::",
            "fe80::1",
            "fc00::1",
            "fd12:3456::1",
            "::ffff:169.254.169.254",
            "::ffff:127.0.0.1",
            "::169.254.169.254",
            "64:ff9b::169.254.169.254",
            "64:ff9b:1::10.0.0.1",
            "2002:a9fe:a9fe::1",
            "2001::1",
            "2001:2::1",
            "100::1",
        ] {
            let ip: IpAddr = blocked.parse().expect("valid ip");
            assert!(is_forbidden_egress_ip(ip), "{blocked} must be blocked");
        }
        for allowed in [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "2606:2800:220:1:248:1893:25c8:1946",
        ] {
            let ip: IpAddr = allowed.parse().expect("valid ip");
            assert!(!is_forbidden_egress_ip(ip), "{allowed} must be allowed");
        }
    }

    #[tokio::test]
    async fn ttl_zero_dns_rebinding_flip_to_imds_is_blocked_at_connect_time() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = Arc::clone(&calls);
        let resolver = AntiRebindingResolver::with_lookup(move |_host| {
            let n = calls_ref.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                Ok(vec![SocketAddr::from(([93, 184, 216, 34], 443))])
            } else {
                // Simulated TTL=0 DNS rebind pivoting to AWS/GCP/Azure cloud IMDS.
                Ok(vec![SocketAddr::from(([169, 254, 169, 254], 80))])
            }
        });
        let first = resolver
            .resolve(reqwest::dns::Name::from_str("rebind.example.test").expect("name"))
            .await;
        assert!(first.is_ok(), "initial public resolution must pass");
        let rebound = resolver
            .resolve(reqwest::dns::Name::from_str("rebind.example.test").expect("name"))
            .await;
        assert!(rebound.is_err(), "rebound IMDS resolution must be blocked");
        assert!(validate_resolved_addrs(vec![]).is_err());
    }

    #[tokio::test]
    async fn system_resolver_blocks_localhost_and_proxy_blocks_literal_imds() {
        use super::NamedConnectorProxy;
        use lazaret_domain::ConnectorRegistry;
        let system = AntiRebindingResolver::system();
        let res = system
            .resolve(reqwest::dns::Name::from_str("localhost").expect("localhost"))
            .await;
        assert!(
            res.is_err(),
            "localhost loopback must be blocked by system resolver"
        );
        let reg =
            ConnectorRegistry::from_entries(&[("imds".into(), "http://169.254.169.254".into())]);
        let proxy = NamedConnectorProxy::new(reg).expect("proxy");
        assert!(proxy
            .fetch("imds", "/latest/meta-data", None)
            .await
            .is_err());

        // Plaintext HTTP bearer injection to non-loopback host and control-char secrets are refused.
        let http_reg = ConnectorRegistry::from_entries(&[
            ("plain".into(), "http://api.example.com".into()),
            ("tls".into(), "https://api.example.com".into()),
        ]);
        let http_proxy = NamedConnectorProxy::new(http_reg).expect("proxy");
        assert_eq!(
            http_proxy
                .fetch("plain", "/items", Some(b"secret-bearer-token"))
                .await
                .unwrap_err(),
            lazaret_domain::ConnectorError::Rejected
        );
        assert_eq!(
            http_proxy
                .fetch("tls", "/items", Some(b"bad\r\nheader"))
                .await
                .unwrap_err(),
            lazaret_domain::ConnectorError::Rejected
        );
        assert!(lazaret_domain::ConnectorProxy::authorize_secret(
            &http_proxy,
            "tls",
            "bind-1",
            "bindings/bind-1/connectors/tls/token",
        )
        .is_ok());
        assert_eq!(
            lazaret_domain::ConnectorProxy::authorize_secret(
                &http_proxy,
                "tls",
                "bind-1",
                "bindings/bind-1/connectors/plain/token",
            ),
            Err(lazaret_domain::ConnectorError::Rejected)
        );
        assert_eq!(
            lazaret_domain::ConnectorProxy::authorize_secret(
                &http_proxy,
                "tls",
                "bind-1",
                "other/token",
            ),
            Err(lazaret_domain::ConnectorError::Rejected)
        );
    }
}
