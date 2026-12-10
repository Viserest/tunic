//! # SSH
//!
//! Run commands on a remote computer through the system's OpenSSH client.
//!
//! * [`Host`] records (address, port, user, identity file, command allow-list).
//! * [`build_args`] builds the `ssh` argument vector. The command is the *last single argument*, so
//!   tunic never builds shell strings for the local side; the remote shell still interprets it, which
//!   is why every command must match the host's allow-list ([`Host::allows`]: exact command or a
//!   `prefix *` pattern, and never anything containing shell metacharacters unless the pattern is
//!   exactly that command).
//! * Every run (allowed or refused) is written to the audit table ([`Audit`]).
//! * If the node has no `ssh` client / `sshd`, the dashboard reports it; the container fallback
//!   (an sshd container through `containers`) is **not** implemented.
//!
//! UI `/ssh`, API `/ssh/...` (administrators only).

mod feature;

use database::{Record, Uuid};

pub use feature::{SshFeature, SshState};

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Host {
    pub id: Uuid,
    pub name: String,
    pub address: String,
    pub port: u64,
    pub user: String,
    /// Path of the private key file (never its contents).
    #[record(default)]
    pub identity_file: String,
    /// Allowed commands: `uptime`, `systemctl status *`.
    pub allowed: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Audit {
    pub id: Uuid,
    pub at: u64,
    pub who: String,
    pub host: String,
    pub command: String,
    pub allowed: bool,
    /// Exit code (-1 when refused or not started).
    pub exit: i64,
}

fn word_ok(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':' | b'@'))
}

impl Host {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("a host needs a name".into());
        }
        if !word_ok(&self.address) {
            return Err("address must be a hostname or ip address".into());
        }
        if !word_ok(&self.user) {
            return Err("invalid user name".into());
        }
        if self.port == 0 || self.port > 65535 {
            return Err("port must be 1-65535".into());
        }
        Ok(())
    }

    /// Whether `command` may run on this host.
    pub fn allows(&self, command: &str) -> bool {
        let command = command.trim();
        if command.is_empty() {
            return false;
        }
        self.allowed.iter().any(|p| {
            if let Some(prefix) = p.strip_suffix(" *") {
                // the wildcard part must not smuggle in a second command
                command.starts_with(&format!("{prefix} "))
                    && !command[prefix.len()..].contains([';', '&', '|', '`', '$', '\n', '>', '<', '(', ')'])
            } else {
                command == p
            }
        })
    }
}

/// Arguments for `ssh` (without the program name).
pub fn build_args(h: &Host, command: &str, known_hosts: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "ConnectTimeout=10".into(),
        "-o".into(),
        "StrictHostKeyChecking=accept-new".into(),
        "-p".into(),
        h.port.to_string(),
    ];
    if let Some(k) = known_hosts {
        a.push("-o".into());
        a.push(format!("UserKnownHostsFile={k}"));
    }
    if !h.identity_file.is_empty() {
        a.push("-i".into());
        a.push(h.identity_file.clone());
        a.push("-o".into());
        a.push("IdentitiesOnly=yes".into());
    }
    a.push(format!("{}@{}", h.user, h.address));
    a.push("--".into());
    a.push(command.to_string());
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host() -> Host {
        Host {
            id: Uuid::new_v4(),
            name: "web".into(),
            address: "10.0.0.5".into(),
            port: 22,
            user: "deploy".into(),
            identity_file: "/keys/id".into(),
            allowed: vec!["uptime".into(), "systemctl status *".into()],
        }
    }

    #[test]
    fn allow_list() {
        let h = host();
        assert!(h.allows("uptime") && h.allows("systemctl status nginx"));
        assert!(!h.allows("uptime; rm -rf /") && !h.allows("rm -rf /") && !h.allows(""));
        assert!(!h.allows("systemctl status nginx; reboot") && !h.allows("systemctl status $(reboot)") && !h.allows("systemctl statusx"));
    }

    #[test]
    fn validation_and_args() {
        assert!(host().validate().is_ok());
        assert!(Host { address: "-oProxyCommand=x".into(), ..host() }.validate().is_err());
        assert!(Host { user: "a b".into(), ..host() }.validate().is_err());
        assert!(Host { port: 0, ..host() }.validate().is_err());
        let a = build_args(&host(), "uptime", None);
        assert_eq!(a.last().unwrap(), "uptime");
        assert_eq!(a[a.len() - 2], "--");
        assert!(a.contains(&"deploy@10.0.0.5".to_string()) && a.contains(&"BatchMode=yes".to_string()));
    }
}
