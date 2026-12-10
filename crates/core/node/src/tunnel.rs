//! Serving a request on behalf of another node.
//!
//! "Nodes may not have all routes enabled": when this node has a route's tag switched off, the
//! router asks a [`RouterTunnel`], which sends the request to a peer that announced `route:<tag>`
//! (or `route:*`) and returns its response.

use std::sync::Arc;

use router::{Headers, Method, Request, Response, Router, TUNNELED, Tunnel, tag_matches};

use crate::payload::{RouterRequest, RouterResponse};
use crate::{Node, Payload};

pub struct RouterTunnel {
    pub node: Arc<Node>,
}

impl RouterTunnel {
    pub fn new(node: Arc<Node>) -> Self {
        Self { node }
    }
}

/// Abilities of a router that serves `tags` (`*` = all).
pub fn route_abilities(all: bool, tags: &[String]) -> Vec<String> {
    if all {
        vec!["route:*".into()]
    } else {
        tags.iter().map(|t| format!("route:{t}")).collect()
    }
}

impl Tunnel for RouterTunnel {
    fn forward(&self, tag: Option<&str>, req: &Request) -> Option<Response> {
        let mut peers: Vec<_> = self
            .node
            .peers()
            .into_iter()
            .filter(|p| {
                p.capabilities.iter().any(|c| match c.strip_prefix("route:") {
                    Some("*") => true,
                    Some(pat) => tag.map(|t| tag_matches(pat, t)).unwrap_or(false),
                    None => false,
                })
            })
            .collect();
        peers.sort_by_key(|p| (!p.direct, p.last_seen_secs));
        let rr = RouterRequest {
            method: req.method.to_string(),
            target: req.target.clone(),
            host: req.host.clone(),
            headers: req.headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            body: req.body.clone(),
        };
        for p in peers {
            if let Ok(Payload::RouterReply(r)) = self.node.request(&p.target(), Payload::Router(rr.clone())) {
                // a peer that has no such route either answers 404: ask the next one
                if r.status == 404 && tag.is_none() {
                    continue;
                }
                let mut resp = Response::default();
                resp.status = r.status;
                resp.content_type = r.content_type;
                resp.headers = Headers(r.headers);
                resp.body = r.body;
                return Some(resp);
            }
        }
        None
    }
}

/// Let the node answer tunnelled requests with `router`. Requests that already crossed a node are
/// marked so they are never tunnelled a second time.
pub fn attach_router(node: &Arc<Node>, router: Router) {
    node.set_router_handler(Arc::new(move |r: RouterRequest| {
        let method = Method::parse(&r.method).unwrap_or(Method::Get);
        let mut req = Request::new(method, &r.target);
        req.host = r.host;
        req.headers = Headers(r.headers);
        req.body = r.body;
        req.extensions.insert(TUNNELED.into(), "1".into());
        // the original client address is not forwarded: peers see the tunnel as loopback
        req.peer = Some("127.0.0.1:0".parse().unwrap());
        let resp = router.handle(req);
        RouterResponse {
            status: resp.status,
            content_type: resp.content_type,
            headers: resp.headers.0,
            body: resp.body,
        }
    }));
}
