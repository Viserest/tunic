//! The configuration model and `torrc` rendering.

use std::path::Path;

use database::{Record, Uuid};

/// What this node does for the Tor network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Only a client: SOCKS proxy for local use.
    Client,
    /// Non-exit relay (`ORPort`, `ExitRelay 0`).
    Relay,
    /// Exit relay (`ExitRelay 1`, with the exit policy).
    Exit,
    /// Bridge relay (`BridgeRelay 1`).
    Bridge,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "client" => Mode::Client,
            "relay" => Mode::Relay,
            "exit" => Mode::Exit,
            "bridge" => Mode::Bridge,
            _ => return None,
        })
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Mode::Client => "client",
            Mode::Relay => "relay",
            Mode::Exit => "exit",
            Mode::Bridge => "bridge",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Record)]
pub struct TorConfig {
    pub id: Uuid,
    /// `client`, `relay`, `exit` or `bridge`.
    pub mode: String,
    #[record(default)]
    pub nickname: String,
    #[record(default)]
    pub contact_info: String,
    pub socks_port: u64,
    pub control_port: u64,
    /// 0 = no relay port.
    #[record(default)]
    pub or_port: u64,
    #[record(default)]
    pub dir_port: u64,
    /// KiB/s, 0 = unlimited.
    #[record(default)]
    pub bandwidth_rate_kb: u64,
    #[record(default)]
    pub bandwidth_burst_kb: u64,
    /// Exit policy lines (`accept *:443`, `reject *:*`). Empty = reject everything.
    pub exit_policy: Vec<String>,
    /// Bridge transport lines (`obfs4 exec /usr/bin/obfs4proxy`), `ServerTransportPlugin`.
    pub transports: Vec<String>,
    /// Extra raw torrc lines, appended as they are.
    pub extra: Vec<String>,
}

impl TorConfig {
    pub fn default_client() -> TorConfig {
        TorConfig {
            id: Uuid::new_v4(),
            mode: "client".into(),
            nickname: String::new(),
            contact_info: String::new(),
            socks_port: 9050,
            control_port: 9051,
            or_port: 0,
            dir_port: 0,
            bandwidth_rate_kb: 0,
            bandwidth_burst_kb: 0,
            exit_policy: vec![],
            transports: vec![],
            extra: vec![],
        }
    }

    pub fn mode(&self) -> Mode {
        Mode::parse(&self.mode).unwrap_or(Mode::Client)
    }

    /// Check values that would make `tor` refuse to start or be unsafe.
    pub fn validate(&self) -> Result<(), String> {
        if Mode::parse(&self.mode).is_none() {
            return Err(format!("unknown mode `{}` (client, relay, exit, bridge)", self.mode));
        }
        for (n, p) in [("socks_port", self.socks_port), ("control_port", self.control_port), ("or_port", self.or_port), ("dir_port", self.dir_port)] {
            if p > 65535 {
                return Err(format!("{n} must be 0-65535"));
            }
        }
        if self.mode() != Mode::Client && self.or_port == 0 {
            return Err("relay, exit and bridge modes need an or_port".into());
        }
        if !self.nickname.is_empty() && !(self.nickname.len() <= 19 && self.nickname.bytes().all(|b| b.is_ascii_alphanumeric())) {
            return Err("nickname must be 1-19 letters and digits".into());
        }
        let line = |s: &String| s.contains(['\n', '\r']);
        if self.contact_info.contains(['\n', '\r']) || self.exit_policy.iter().any(line) || self.transports.iter().any(line) {
            return Err("values cannot contain line breaks".into());
        }
        for p in &self.exit_policy {
            let w = p.split_whitespace().next().unwrap_or("");
            if !matches!(w, "accept" | "reject" | "accept6" | "reject6") {
                return Err(format!("exit policy line must start with accept or reject: `{p}`"));
            }
        }
        if self.bandwidth_burst_kb != 0 && self.bandwidth_burst_kb < self.bandwidth_rate_kb {
            return Err("burst cannot be smaller than the rate".into());
        }
        Ok(())
    }
}

/// Render the `torrc` for `c`. `data_dir` holds tor's state and the control cookie.
///
/// Authentication is by cookie file (`<data_dir>/control.cookie`) so no password has to be hashed.
/// Both the SOCKS and control ports listen on localhost only.
pub fn render_torrc(c: &TorConfig, data_dir: &Path) -> String {
    let mut o = String::new();
    let mut put = |k: &str, v: String| {
        o.push_str(k);
        o.push(' ');
        o.push_str(&v);
        o.push('\n');
    };
    put("DataDirectory", data_dir.display().to_string());
    put("ClientOnly", if c.mode() == Mode::Client { "1" } else { "0" }.into());
    put("SocksPort", format!("127.0.0.1:{}", c.socks_port));
    put("ControlPort", format!("127.0.0.1:{}", c.control_port));
    put("CookieAuthentication", "1".into());
    put("CookieAuthFile", data_dir.join("control.cookie").display().to_string());
    put("Log", "notice stdout".into());
    if c.mode() != Mode::Client {
        put("ORPort", c.or_port.to_string());
        if c.dir_port != 0 {
            put("DirPort", c.dir_port.to_string());
        }
        if !c.nickname.is_empty() {
            put("Nickname", c.nickname.clone());
        }
        if !c.contact_info.is_empty() {
            put("ContactInfo", c.contact_info.clone());
        }
        match c.mode() {
            Mode::Exit => {
                put("ExitRelay", "1".into());
                if c.exit_policy.is_empty() {
                    put("ExitPolicy", "reject *:*".into());
                }
                for p in &c.exit_policy {
                    put("ExitPolicy", p.clone());
                }
            }
            Mode::Bridge => {
                put("BridgeRelay", "1".into());
                put("ExitRelay", "0".into());
                put("ExitPolicy", "reject *:*".into());
                for t in &c.transports {
                    put("ServerTransportPlugin", t.clone());
                }
            }
            _ => {
                put("ExitRelay", "0".into());
                put("ExitPolicy", "reject *:*".into());
            }
        }
    }
    if c.bandwidth_rate_kb > 0 {
        put("BandwidthRate", format!("{} KBytes", c.bandwidth_rate_kb));
        put("BandwidthBurst", format!("{} KBytes", c.bandwidth_burst_kb.max(c.bandwidth_rate_kb)));
    }
    for e in &c.extra {
        o.push_str(e.trim_end());
        o.push('\n');
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_torrc() {
        let t = render_torrc(&TorConfig::default_client(), Path::new("/var/tor"));
        assert!(t.contains("SocksPort 127.0.0.1:9050\n"));
        assert!(t.contains("ClientOnly 1\n"));
        assert!(t.contains("CookieAuthFile /var/tor/control.cookie\n"));
        assert!(!t.contains("ORPort"));
    }

    #[test]
    fn exit_and_bridge_torrc() {
        let mut c = TorConfig::default_client();
        c.mode = "exit".into();
        c.or_port = 9001;
        c.nickname = "tunicexit".into();
        c.exit_policy = vec!["accept *:443".into(), "reject *:*".into()];
        c.bandwidth_rate_kb = 1000;
        c.validate().unwrap();
        let t = render_torrc(&c, Path::new("/d"));
        assert!(t.contains("ORPort 9001\n") && t.contains("Nickname tunicexit\n") && t.contains("ExitRelay 1\n"));
        assert!(t.contains("ExitPolicy accept *:443\nExitPolicy reject *:*\n"));
        assert!(t.contains("BandwidthRate 1000 KBytes\nBandwidthBurst 1000 KBytes\n"));
        c.mode = "bridge".into();
        c.transports = vec!["obfs4 exec /usr/bin/obfs4proxy".into()];
        let t = render_torrc(&c, Path::new("/d"));
        assert!(t.contains("BridgeRelay 1\n") && t.contains("ServerTransportPlugin obfs4 exec"));
    }

    #[test]
    fn validation() {
        let mut c = TorConfig::default_client();
        c.mode = "relay".into();
        assert!(c.validate().unwrap_err().contains("or_port"));
        c.or_port = 9001;
        c.nickname = "bad name!".into();
        assert!(c.validate().is_err());
        c.nickname = "ok".into();
        c.exit_policy = vec!["allow *:80".into()];
        assert!(c.validate().is_err());
        c.exit_policy = vec![];
        c.contact_info = "a\nExitRelay 1".into();
        assert!(c.validate().is_err(), "newline injection");
        c.contact_info.clear();
        c.socks_port = 70000;
        assert!(c.validate().is_err());
        c.socks_port = 9050;
        c.validate().unwrap();
        assert!(Mode::parse("nope").is_none());
    }
}
