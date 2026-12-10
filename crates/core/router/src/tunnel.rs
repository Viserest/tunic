//! Request tunnelling and request statistics.
//!
//! "Nodes may not have all routes enabled": a node whose route tag is switched off (or which has no
//! such route at all) hands the request to a [`Tunnel`], which sends it to a node that can serve it
//! and returns that node's response. The `tunic-node` crate provides the tunnel that uses the mesh.

use std::collections::BTreeMap;
use std::sync::Mutex;

use utils::lock;

use crate::{Method, Request, Response};

/// Request extension marking a request that already crossed a node, so it is never tunnelled twice.
pub const TUNNELED: &str = "tunic-tunneled";

pub trait Tunnel: Send + Sync {
    /// `tag` is the disabled tag of the route that matched, if a route matched. Return `None` when
    /// no other node can serve the request.
    fn forward(&self, tag: Option<&str>, req: &Request) -> Option<Response>;
}

/// Hits per route, for the router dashboard.
#[derive(Default)]
pub struct RouteStats {
    inner: Mutex<StatsInner>,
}

#[derive(Default)]
struct StatsInner {
    routes: BTreeMap<(String, String), RouteCount>,
    tunneled: u64,
    tunnel_errors: u64,
}

#[derive(Clone, Debug, Default)]
pub struct RouteCount {
    pub tag: Option<String>,
    pub hits: u64,
    pub client_errors: u64,
    pub server_errors: u64,
}

impl RouteStats {
    pub(crate) fn record(
        &self,
        _index: usize,
        method: &Option<Method>,
        pattern: &str,
        tag: Option<&str>,
        status: u16,
    ) {
        let m = method.map(|m| m.to_string()).unwrap_or_else(|| "ANY".into());
        let mut g = lock(&self.inner);
        let c = g.routes.entry((m, pattern.to_string())).or_default();
        c.tag = tag.map(str::to_string);
        c.hits += 1;
        match status {
            400..=499 => c.client_errors += 1,
            500..=599 => c.server_errors += 1,
            _ => {}
        }
    }

    pub(crate) fn record_tunnel(&self, status: u16) {
        let mut g = lock(&self.inner);
        g.tunneled += 1;
        if status >= 500 {
            g.tunnel_errors += 1;
        }
    }

    /// `((method, pattern), counts)` for every route that was hit.
    pub fn routes(&self) -> Vec<((String, String), RouteCount)> {
        lock(&self.inner)
            .routes
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    pub fn total_hits(&self) -> u64 {
        lock(&self.inner).routes.values().map(|c| c.hits).sum()
    }

    /// `(requests handed to another node, of which failed)`.
    pub fn tunneled(&self) -> (u64, u64) {
        let g = lock(&self.inner);
        (g.tunneled, g.tunnel_errors)
    }
}
