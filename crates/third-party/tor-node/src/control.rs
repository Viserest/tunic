//! A client for the subset of Tor's control protocol used for status.
//!
//! Replies are lines `250-key=value`, `250+key=` followed by data lines and a `.` line, and a final
//! `250 OK`. Errors are `5xx text`.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

pub struct ControlClient {
    reader: BufReader<TcpStream>,
    out: TcpStream,
}

/// What the dashboard shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TorStatus {
    pub version: String,
    /// 0-100.
    pub bootstrap_percent: u32,
    pub bootstrap_summary: String,
    pub bytes_read: u64,
    pub bytes_written: u64,
    pub circuits_established: bool,
}

impl ControlClient {
    pub fn connect(addr: impl ToSocketAddrs, timeout: Duration) -> Result<ControlClient, String> {
        let a = addr.to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("no address")?;
        let s = TcpStream::connect_timeout(&a, timeout).map_err(|e| format!("control port: {e}"))?;
        s.set_read_timeout(Some(timeout)).map_err(|e| e.to_string())?;
        s.set_write_timeout(Some(timeout)).map_err(|e| e.to_string())?;
        Ok(ControlClient { reader: BufReader::new(s.try_clone().map_err(|e| e.to_string())?), out: s })
    }

    /// Send one command and read the full reply: `(status, lines)` where data lines of `250+` replies
    /// are folded into `key=value\ndata...` entries.
    fn command(&mut self, cmd: &str) -> Result<Vec<String>, String> {
        if cmd.contains(['\r', '\n']) {
            return Err("command contains a line break".into());
        }
        self.out.write_all(format!("{cmd}\r\n").as_bytes()).map_err(|e| e.to_string())?;
        let mut lines = vec![];
        loop {
            let mut l = String::new();
            if self.reader.read_line(&mut l).map_err(|e| e.to_string())? == 0 {
                return Err("control connection closed".into());
            }
            let l = l.trim_end_matches(['\r', '\n']).to_string();
            if l.len() < 4 {
                return Err(format!("malformed reply `{l}`"));
            }
            let (code, sep, rest) = (&l[..3], l.as_bytes()[3], &l[4..]);
            if !code.starts_with('2') {
                return Err(format!("{code} {rest}"));
            }
            match sep {
                b' ' => return Ok(lines),
                b'-' => lines.push(rest.to_string()),
                b'+' => {
                    let mut data = rest.to_string();
                    loop {
                        let mut d = String::new();
                        if self.reader.read_line(&mut d).map_err(|e| e.to_string())? == 0 {
                            return Err("control connection closed".into());
                        }
                        let d = d.trim_end_matches(['\r', '\n']);
                        if d == "." {
                            break;
                        }
                        data.push('\n');
                        data.push_str(d.strip_prefix('.').filter(|_| d.starts_with("..")).unwrap_or(d));
                    }
                    lines.push(data);
                }
                _ => return Err(format!("malformed reply `{l}`")),
            }
        }
    }

    /// `AUTHENTICATE` with the contents of the cookie file (hex encoded on the wire).
    pub fn authenticate(&mut self, cookie: &[u8]) -> Result<(), String> {
        let hex: String = cookie.iter().map(|b| format!("{b:02x}")).collect();
        self.command(&format!("AUTHENTICATE {hex}")).map(|_| ())
    }

    pub fn getinfo(&mut self, key: &str) -> Result<String, String> {
        if key.contains(char::is_whitespace) {
            return Err("bad key".into());
        }
        let lines = self.command(&format!("GETINFO {key}"))?;
        let prefix = format!("{key}=");
        lines
            .iter()
            .find_map(|l| l.strip_prefix(&prefix).map(|v| v.to_string()))
            .ok_or_else(|| format!("no value for {key}"))
    }

    pub fn status(&mut self) -> Result<TorStatus, String> {
        let mut s = TorStatus { version: self.getinfo("version")?, ..Default::default() };
        let phase = self.getinfo("status/bootstrap-phase")?;
        s.bootstrap_percent = field(&phase, "PROGRESS").and_then(|p| p.parse().ok()).unwrap_or(0);
        s.bootstrap_summary = field(&phase, "SUMMARY").unwrap_or_default();
        s.bytes_read = self.getinfo("traffic/read").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        s.bytes_written = self.getinfo("traffic/written").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        s.circuits_established = self.getinfo("status/circuit-established").map(|v| v.trim() == "1").unwrap_or(false);
        Ok(s)
    }
}

/// `KEY=value` or `KEY="quoted value"` out of a space separated event line.
fn field(line: &str, key: &str) -> Option<String> {
    let at = line.find(&format!("{key}="))?;
    let rest = &line[at + key.len() + 1..];
    if let Some(q) = rest.strip_prefix('"') {
        Some(q.split('"').next()?.to_string())
    } else {
        Some(rest.split_whitespace().next()?.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// A fake control port answering what the client asks.
    fn fake(cookie: Vec<u8>) -> std::net::SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut w = s.try_clone().unwrap();
            let mut r = BufReader::new(s);
            let mut authed = false;
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                let line = line.trim();
                let hex: String = cookie.iter().map(|b| format!("{b:02x}")).collect();
                let reply = if let Some(h) = line.strip_prefix("AUTHENTICATE ") {
                    if h == hex {
                        authed = true;
                        "250 OK\r\n".to_string()
                    } else {
                        "515 Authentication failed: wrong cookie\r\n".to_string()
                    }
                } else if !authed {
                    "514 Authentication required.\r\n".to_string()
                } else {
                    match line {
                        "GETINFO version" => "250-version=0.4.8.10\r\n250 OK\r\n".into(),
                        "GETINFO status/bootstrap-phase" => "250-status/bootstrap-phase=NOTICE BOOTSTRAP PROGRESS=85 TAG=ap_conn SUMMARY=\"Connecting to a relay\"\r\n250 OK\r\n".into(),
                        "GETINFO traffic/read" => "250-traffic/read=12345\r\n250 OK\r\n".into(),
                        "GETINFO traffic/written" => "250-traffic/written=678\r\n250 OK\r\n".into(),
                        "GETINFO status/circuit-established" => "250-status/circuit-established=1\r\n250 OK\r\n".into(),
                        "GETINFO info/names" => "250+info/names=\r\nversion -- x\r\n..dot line\r\n.\r\n250 OK\r\n".into(),
                        _ => "552 Unrecognized key\r\n".into(),
                    }
                };
                w.write_all(reply.as_bytes()).unwrap();
            }
        });
        addr
    }

    #[test]
    fn authenticates_and_reads_status() {
        let cookie = vec![1u8, 2, 254];
        let addr = fake(cookie.clone());
        let mut c = ControlClient::connect(addr, Duration::from_secs(5)).unwrap();
        assert!(c.getinfo("version").unwrap_err().contains("514"), "must authenticate first");
        assert!(c.authenticate(&[9, 9]).unwrap_err().contains("515"));
        c.authenticate(&cookie).unwrap();
        let s = c.status().unwrap();
        assert_eq!(
            s,
            TorStatus {
                version: "0.4.8.10".into(),
                bootstrap_percent: 85,
                bootstrap_summary: "Connecting to a relay".into(),
                bytes_read: 12345,
                bytes_written: 678,
                circuits_established: true
            }
        );
        assert!(c.getinfo("nope").unwrap_err().contains("552"));
        assert_eq!(c.getinfo("info/names").unwrap(), "\nversion -- x\n.dot line");
    }

    #[test]
    fn no_command_injection_and_field_parsing() {
        let addr = fake(vec![1]);
        let mut c = ControlClient::connect(addr, Duration::from_secs(5)).unwrap();
        assert!(c.getinfo("version\r\nSIGNAL SHUTDOWN").is_err());
        assert_eq!(field("A=1 SUMMARY=\"x y\" B=2", "SUMMARY").as_deref(), Some("x y"));
        assert_eq!(field("A=1 B=2", "B").as_deref(), Some("2"));
        assert!(ControlClient::connect("127.0.0.1:1", Duration::from_millis(300)).is_err());
    }
}
