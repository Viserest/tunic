//! # I2P router
//!
//! Supervises the system `i2pd` (C++ I2P router) and gives it a dashboard. Tunic does **not**
//! implement I2P: it renders `i2pd.conf`, starts and stops the process, tails its log and reads
//! basic status from i2pd's web console (`/` of the HTTP console is scraped for the network status
//! line only when `i2p.console-port` is reachable).
//!
//! * [`I2pConfig`] -> [`render_conf`] (ini)
//! * UI `/i2p`, API `/i2p/...` (administrators only).
//!
//! The Java I2P router is not supported.

mod feature;

pub use feature::{I2pFeature, I2pState};

/// Settings written to `i2pd.conf`.
#[derive(Clone, Debug, PartialEq)]
pub struct I2pConfig {
    /// Router (NTCP2/SSU2) port; 0 = random.
    pub port: u16,
    /// `L` .. `X` bandwidth class letter or a number in KB/s.
    pub bandwidth: String,
    pub floodfill: bool,
    pub http_proxy_port: u16,
    pub socks_proxy_port: u16,
    /// Web console port, 0 = off.
    pub console_port: u16,
    pub ipv6: bool,
    pub extra: Vec<String>,
}

impl Default for I2pConfig {
    fn default() -> Self {
        I2pConfig { port: 0, bandwidth: "L".into(), floodfill: false, http_proxy_port: 4444, socks_proxy_port: 4447, console_port: 7070, ipv6: false, extra: vec![] }
    }
}

impl I2pConfig {
    pub fn validate(&self) -> Result<(), String> {
        let ok_letter = matches!(self.bandwidth.as_str(), "L" | "M" | "N" | "O" | "P" | "X");
        let ok_num = self.bandwidth.parse::<u32>().is_ok_and(|n| n > 0);
        if !ok_letter && !ok_num {
            return Err("bandwidth is L, M, N, O, P, X or a number in KB/s".into());
        }
        let ports = [self.http_proxy_port, self.socks_proxy_port, self.console_port];
        let used: Vec<u16> = ports.iter().copied().filter(|p| *p != 0).collect();
        for (i, p) in used.iter().enumerate() {
            if used[i + 1..].contains(p) {
                return Err(format!("port {p} is used twice"));
            }
        }
        if self.extra.iter().any(|l| l.contains('\n')) {
            return Err("extra lines cannot contain line breaks".into());
        }
        Ok(())
    }
}

/// `i2pd.conf` text.
pub fn render_conf(c: &I2pConfig, data_dir: &std::path::Path) -> String {
    let b = |v: bool| if v { "true" } else { "false" };
    let mut o = String::new();
    o += &format!("datadir = {}\n", data_dir.display());
    o += &format!("log = stdout\nloglevel = warn\n");
    if c.port != 0 {
        o += &format!("port = {}\n", c.port);
    }
    o += &format!("bandwidth = {}\nfloodfill = {}\nipv6 = {}\nipv4 = true\n", c.bandwidth, b(c.floodfill), b(c.ipv6));
    o += &format!("\n[http]\nenabled = {}\naddress = 127.0.0.1\nport = {}\n", b(c.console_port != 0), c.console_port);
    o += &format!("\n[httpproxy]\nenabled = {}\naddress = 127.0.0.1\nport = {}\n", b(c.http_proxy_port != 0), c.http_proxy_port);
    o += &format!("\n[socksproxy]\nenabled = {}\naddress = 127.0.0.1\nport = {}\n", b(c.socks_proxy_port != 0), c.socks_proxy_port);
    o += "\n[sam]\nenabled = false\n\n[bob]\nenabled = false\n\n[i2cp]\nenabled = false\n\n[i2pcontrol]\nenabled = false\n";
    for l in &c.extra {
        o += l;
        o.push('\n');
    }
    o
}

/// Pull the network status out of the i2pd web console HTML (`Network status: OK`).
pub fn parse_console_status(html: &str) -> Option<String> {
    let i = html.find("Network status:")?;
    let rest = &html[i + "Network status:".len()..];
    let end = rest.find(['<', '\n'])?;
    let text = rest[..end].trim();
    // the value sits in a following tag when the label ends the line: take plain text only
    (!text.is_empty()).then(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_rendering_and_validation() {
        let c = I2pConfig { port: 12345, floodfill: true, bandwidth: "X".into(), ..Default::default() };
        c.validate().unwrap();
        let t = render_conf(&c, std::path::Path::new("/var/i2p"));
        assert!(t.contains("datadir = /var/i2p") && t.contains("port = 12345") && t.contains("floodfill = true"));
        assert!(t.contains("[httpproxy]\nenabled = true\naddress = 127.0.0.1\nport = 4444"));
        let off = render_conf(&I2pConfig { console_port: 0, ..Default::default() }, std::path::Path::new("/d"));
        assert!(off.contains("[http]\nenabled = false"));
        assert!(I2pConfig { bandwidth: "Z".into(), ..Default::default() }.validate().is_err());
        assert!(I2pConfig { bandwidth: "256".into(), ..Default::default() }.validate().is_ok());
        assert!(I2pConfig { socks_proxy_port: 4444, ..Default::default() }.validate().is_err());
        assert!(I2pConfig { extra: vec!["a\nb".into()], ..Default::default() }.validate().is_err());
    }

    #[test]
    fn console_status() {
        assert_eq!(parse_console_status("Network status: Firewalled\n").as_deref(), Some("Firewalled"));
        assert_eq!(parse_console_status("nothing"), None);
    }
}
