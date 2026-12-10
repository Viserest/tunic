//! # VPN (WireGuard)
//!
//! An abstraction on top of the kernel's WireGuard. Tunic keeps the *records* (interface, peers,
//! network settings); the `wg` and `ip` programs apply them. Nothing is applied unless an
//! administrator asks (`POST /vpn/apply`) or `vpn.autoapply` is on.
//!
//! * [`Interface`], [`Peer`], [`Network`]: the config model of the TODO.
//! * [`render_conf`]: `wg-quick` text. The private key is only written to the config file on disk
//!   (mode 0600) and never appears in dashboard or api output.
//! * [`parse_dump`]: `wg show <if> dump` into read-only [`PeerStatus`] (handshake, bytes, endpoint).
//! * UI `/vpn`, API `/vpn/...` (administrators only).
//!
//! Disabled peers keep their record but are left out of the rendered configuration.

mod feature;

use database::{Record, Uuid};

pub use feature::{VpnFeature, VpnState};

/// Server side interface settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Interface {
    /// `wg0`.
    pub name: String,
    /// `10.8.0.1/24`.
    pub addresses: Vec<String>,
    pub listen_port: u16,
    /// Base64 private key; never shown.
    pub private_key: String,
    /// Optional firewall mark.
    pub fwmark: Option<u32>,
}

/// Separate network settings for a routing server.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Network {
    pub ip_forwarding: bool,
    /// Outgoing interface to masquerade behind, e.g. `eth0` (empty = no NAT).
    pub masquerade_via: String,
    /// iptables-style `FORWARD` rules, one per line (`-i %i -o eth1 -j ACCEPT`).
    pub firewall_rules: Vec<String>,
    /// Routes to networks reachable through the VPN (`192.168.5.0/24`).
    pub routes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Peer {
    pub id: Uuid,
    /// Display name (tunic metadata; WireGuard doesn't use it).
    pub name: String,
    pub public_key: String,
    #[record(default)]
    pub preshared_key: String,
    pub allowed_ips: Vec<String>,
    #[record(default)]
    pub endpoint: String,
    #[record(default)]
    pub persistent_keepalive: u64,
    pub enabled: bool,
}

/// Live state of a peer from `wg show dump`.
#[derive(Clone, Debug, PartialEq)]
pub struct PeerStatus {
    pub public_key: String,
    pub endpoint: String,
    pub allowed_ips: Vec<String>,
    /// Unix seconds, 0 = never.
    pub latest_handshake: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

/// Check a WireGuard key: 32 bytes in base64 (44 characters ending in `=`).
pub fn valid_key(k: &str) -> bool {
    let k = k.trim();
    k.len() == 44
        && k.ends_with('=')
        && k[..43].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

/// Check `a.b.c.d/len` or an IPv6 `addr/len`.
pub fn valid_cidr(s: &str) -> bool {
    let Some((ip, len)) = s.trim().split_once('/') else { return false };
    let Ok(len) = len.parse::<u8>() else { return false };
    match ip.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(_)) => len <= 32,
        Ok(std::net::IpAddr::V6(_)) => len <= 128,
        Err(_) => false,
    }
}

impl Peer {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("a peer needs a name".into());
        }
        if !valid_key(&self.public_key) {
            return Err("public key must be a 44 character base64 WireGuard key".into());
        }
        if !self.preshared_key.is_empty() && !valid_key(&self.preshared_key) {
            return Err("preshared key must be a 44 character base64 WireGuard key".into());
        }
        if self.allowed_ips.is_empty() {
            return Err("a peer needs at least one allowed ip".into());
        }
        if let Some(bad) = self.allowed_ips.iter().find(|c| !valid_cidr(c)) {
            return Err(format!("`{bad}` is not an address/prefix"));
        }
        if !self.endpoint.is_empty() && !self.endpoint.contains(':') {
            return Err("endpoint must be host:port".into());
        }
        Ok(())
    }
}

impl Interface {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.is_empty() || self.name.len() > 15 || !self.name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return Err("interface name must be 1-15 letters, digits, _ or -".into());
        }
        if self.addresses.is_empty() {
            return Err("the interface needs an address such as 10.8.0.1/24".into());
        }
        if let Some(bad) = self.addresses.iter().find(|c| !valid_cidr(c)) {
            return Err(format!("`{bad}` is not an address/prefix"));
        }
        if self.listen_port == 0 {
            return Err("listen port must be 1-65535".into());
        }
        Ok(())
    }
}

/// `wg-quick` configuration. Disabled peers are omitted. The result contains the private key.
pub fn render_conf(i: &Interface, net: &Network, peers: &[Peer]) -> String {
    let mut o = String::from("[Interface]\n");
    o += &format!("Address = {}\n", i.addresses.join(", "));
    o += &format!("ListenPort = {}\n", i.listen_port);
    o += &format!("PrivateKey = {}\n", i.private_key);
    if let Some(m) = i.fwmark {
        o += &format!("FwMark = {m}\n");
    }
    if net.ip_forwarding {
        o += "PostUp = sysctl -w net.ipv4.ip_forward=1\n";
    }
    if !net.masquerade_via.is_empty() {
        o += &format!("PostUp = iptables -t nat -A POSTROUTING -o {} -j MASQUERADE\n", net.masquerade_via);
        o += &format!("PostDown = iptables -t nat -D POSTROUTING -o {} -j MASQUERADE\n", net.masquerade_via);
    }
    for r in &net.firewall_rules {
        let r = r.replace("%i", &i.name);
        o += &format!("PostUp = iptables -A FORWARD {r}\n");
        o += &format!("PostDown = iptables -D FORWARD {r}\n");
    }
    for r in &net.routes {
        o += &format!("PostUp = ip route add {r} dev {}\n", i.name);
    }
    let mut ps: Vec<&Peer> = peers.iter().filter(|p| p.enabled).collect();
    ps.sort_by(|a, b| a.name.cmp(&b.name));
    for p in ps {
        o += &format!("\n# {}\n[Peer]\nPublicKey = {}\n", p.name.replace('\n', " "), p.public_key);
        if !p.preshared_key.is_empty() {
            o += &format!("PresharedKey = {}\n", p.preshared_key);
        }
        o += &format!("AllowedIPs = {}\n", p.allowed_ips.join(", "));
        if !p.endpoint.is_empty() {
            o += &format!("Endpoint = {}\n", p.endpoint);
        }
        if p.persistent_keepalive > 0 {
            o += &format!("PersistentKeepalive = {}\n", p.persistent_keepalive);
        }
    }
    o
}

/// Parse `wg show <interface> dump`: the first line is the interface (private key, public key,
/// listen port, fwmark), each next line a peer: `public-key preshared-key endpoint allowed-ips
/// latest-handshake rx tx keepalive` separated by tabs.
pub fn parse_dump(dump: &str) -> Vec<PeerStatus> {
    dump.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() < 7 {
                return None;
            }
            Some(PeerStatus {
                public_key: f[0].into(),
                endpoint: if f[2] == "(none)" { String::new() } else { f[2].into() },
                allowed_ips: f[3].split(',').filter(|s| !s.is_empty() && *s != "(none)").map(String::from).collect(),
                latest_handshake: f[4].parse().ok()?,
                rx_bytes: f[5].parse().ok()?,
                tx_bytes: f[6].parse().ok()?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const K1: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
    const K2: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=";

    fn peer(name: &str, enabled: bool) -> Peer {
        Peer {
            id: Uuid::new_v4(),
            name: name.into(),
            public_key: K2.into(),
            preshared_key: String::new(),
            allowed_ips: vec!["10.8.0.2/32".into()],
            endpoint: "203.0.113.5:51820".into(),
            persistent_keepalive: 25,
            enabled,
        }
    }

    #[test]
    fn validation() {
        assert!(valid_key(K1));
        assert!(!valid_key("short"));
        assert!(valid_cidr("10.8.0.1/24") && valid_cidr("fd00::1/64"));
        assert!(!valid_cidr("10.8.0.1") && !valid_cidr("10.8.0.1/33") && !valid_cidr("x/8"));
        assert!(peer("a", true).validate().is_ok());
        let mut p = peer("a", true);
        p.public_key = "nope".into();
        assert!(p.validate().is_err());
        let i = Interface { name: "wg0".into(), addresses: vec!["10.8.0.1/24".into()], listen_port: 51820, private_key: K1.into(), fwmark: None };
        assert!(i.validate().is_ok());
        assert!(Interface { name: "wg0;rm".into(), ..i.clone() }.validate().is_err());
    }

    #[test]
    fn disabled_peers_stay_out_of_the_config() {
        let i = Interface { name: "wg0".into(), addresses: vec!["10.8.0.1/24".into()], listen_port: 51820, private_key: K1.into(), fwmark: Some(51820) };
        let net = Network { ip_forwarding: true, masquerade_via: "eth0".into(), firewall_rules: vec!["-i %i -j ACCEPT".into()], routes: vec![] };
        let c = render_conf(&i, &net, &[peer("laptop", true), peer("old phone", false)]);
        assert!(c.contains("ListenPort = 51820") && c.contains("FwMark = 51820"));
        assert!(c.contains("MASQUERADE") && c.contains("-A FORWARD -i wg0 -j ACCEPT"));
        assert!(c.contains("# laptop") && !c.contains("old phone"));
        assert_eq!(c.matches("[Peer]").count(), 1);
        assert!(c.contains("PersistentKeepalive = 25"));
    }

    #[test]
    fn dump_parsing() {
        let d = format!("{K1}\t{K2}\t51820\toff\n{K2}\t(none)\t203.0.113.5:51820\t10.8.0.2/32\t1700000000\t1234\t5678\t25\n{K1}\t(none)\t(none)\t(none)\t0\t0\t0\toff\n");
        let s = parse_dump(&d);
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].latest_handshake, s[0].rx_bytes, s[0].tx_bytes), (1700000000, 1234, 5678));
        assert_eq!(s[0].allowed_ips, vec!["10.8.0.2/32"]);
        assert!(s[1].endpoint.is_empty() && s[1].allowed_ips.is_empty());
    }
}
