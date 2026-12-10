//! # Containers
//!
//! A Proxmox-style management layer on top of Docker. Containers and VMs are **not** implemented
//! here: Docker does the work. This crate speaks the Docker Engine API over the unix socket
//! (default `/var/run/docker.sock`) and can send the same API calls to another node through a node
//! tunnel ([`NodeTransport`]), so one dashboard manages every node that has docker.
//!
//! * hosts: this node and other nodes (`host` records)
//! * access control: per user permissions (`acl` records) and firewall rules for requests
//!   arriving from other nodes (`firewall` records)
//! * subnets: named groups of node ids, created as docker networks (`subnet` records)
//! * backups: [`BackupSink`] hooks (a directory sink is included; a drive sink can implement the
//!   trait)
//!
//! UI: `/containers`; API: `/containers/{status,list,inspect,logs,start,stop,restart,remove,create,pull,
//! images,hosts,acl,firewall,subnets,backup,config}`.

mod docker;
mod feature;
mod http;
pub mod support;

pub use docker::{
    DEFAULT_SOCKET, Docker, DockerTransport, NodeTransport, Rule, SAFE_PREFIXES, UnixTransport, rule_allows,
    serve_request, valid_ref,
};
pub use feature::{ContainersFeature, ContainersRuntime, api, ui};
pub use http::{HttpResponse, demux_logs, exchange};

use std::path::PathBuf;

/// Where container backups go.
pub trait BackupSink: Send + Sync {
    /// Store `data` (a tar archive) as `name`; returns where it ended up.
    fn store(&self, name: &str, data: &[u8]) -> Result<String, String>;
}

/// Writes backups into a directory.
pub struct DirSink(pub PathBuf);

impl BackupSink for DirSink {
    fn store(&self, name: &str, data: &[u8]) -> Result<String, String> {
        if !valid_ref(name) {
            return Err("invalid backup name".into());
        }
        std::fs::create_dir_all(&self.0).map_err(|e| e.to_string())?;
        let p = self.0.join(format!("{name}.tar"));
        std::fs::write(&p, data).map_err(|e| e.to_string())?;
        Ok(p.to_string_lossy().into_owned())
    }
}

/// Export container `id` and hand the archive to `sink`.
pub fn backup_container(docker: &Docker, id: &str, sink: &dyn BackupSink) -> Result<String, String> {
    let tar = docker.export(id)?;
    sink.store(&format!("{id}-{}", utils::unix_now()), &tar)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_sink_writes_and_validates() {
        let d = std::env::temp_dir().join(format!("tunic-bk-{}", std::process::id()));
        let s = DirSink(d.clone());
        let p = s.store("abc-1", b"tar").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"tar");
        assert!(s.store("../x", b"").is_err());
        let _ = std::fs::remove_dir_all(d);
    }
}
