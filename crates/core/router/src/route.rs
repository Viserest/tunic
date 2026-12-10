use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, RwLock};

use utils::NetworkRule;

use crate::{Method, Request, Response, RouteStats, Tunnel, normalize_host};

pub type Handler = Arc<dyn Fn(&Request) -> Response + Send + Sync + 'static>;

#[derive(Clone, Debug, PartialEq)]
enum Seg {
    Lit(String),
    Param(String),
    Rest(String),
}

fn pattern_string(segs: &[Seg]) -> String {
    let pat: String = segs
        .iter()
        .map(|s| match s {
            Seg::Lit(l) => format!("/{l}"),
            Seg::Param(p) => format!("/:{p}"),
            Seg::Rest(p) => format!("/*{p}"),
        })
        .collect();
    if pat.is_empty() { "/".into() } else { pat }
}

fn parse_pattern(p: &str) -> Vec<Seg> {
    p.split('/')
        .filter(|s| !s.is_empty())
        .map(|s| {
            if let Some(n) = s.strip_prefix(':') {
                Seg::Param(n.to_string())
            } else if let Some(n) = s.strip_prefix('*') {
                Seg::Rest(if n.is_empty() {
                    "rest".into()
                } else {
                    n.to_string()
                })
            } else {
                Seg::Lit(s.to_string())
            }
        })
        .collect()
}

fn match_path(segs: &[Seg], path: &str) -> Option<HashMap<String, String>> {
    let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let mut params = HashMap::new();
    for (i, seg) in segs.iter().enumerate() {
        match seg {
            Seg::Lit(l) => {
                if parts.get(i)? != l {
                    return None;
                }
            }
            Seg::Param(n) => {
                params.insert(n.clone(), parts.get(i)?.to_string());
            }
            Seg::Rest(n) => {
                params.insert(n.clone(), parts.get(i..).unwrap_or(&[]).join("/"));
                return Some(params);
            }
        }
    }
    if parts.len() == segs.len() {
        Some(params)
    } else {
        None
    }
}

#[derive(Clone)]
struct Route {
    method: Option<Method>,
    segs: Vec<Seg>,
    handler: Handler,
    tag: Option<String>,
}

/// Route tags are free-form, `/`-separated hierarchies such as `calendar/public`, `calendar/authed`
/// or `calendar/apis`. They have no schema: they only keep routes apart, so that one server can serve
/// the calendar pages and another the calendar api.
///
/// A *pattern* is a list of segments; it matches a tag when it is the same or a prefix of it, and the
/// segment `*` matches any one segment: `calendar` matches `calendar/apis`, `*/apis` matches
/// `calendar/apis` and `food/apis`, `calendar/apis` matches only itself (and anything below it).
pub fn tag_matches(pattern: &str, tag: &str) -> bool {
    let p: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    let t: Vec<&str> = tag.split('/').filter(|s| !s.is_empty()).collect();
    p.len() <= t.len() && p.iter().zip(&t).all(|(a, b)| *a == "*" || a == b)
}

/// Which route tags are served and from where.
///
/// A route with tag `calendar/apis` is reachable when `all_tags` is set or some enabled pattern
/// matches it, and, if access rules match it, only from client addresses inside the most specific
/// matching rule.
#[derive(Clone, Debug)]
pub struct Policy {
    pub all_tags: bool,
    /// Patterns of the tags served when `all_tags` is off.
    pub tags: Vec<String>,
    /// `(pattern, networks)`; the most specific matching pattern decides. No match: open.
    pub access: Vec<(String, Vec<NetworkRule>)>,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            all_tags: true,
            tags: Vec::new(),
            access: Vec::new(),
        }
    }
}

impl Policy {
    pub fn tag_enabled(&self, tag: &str) -> bool {
        self.all_tags || self.tags.iter().any(|p| tag_matches(p, tag))
    }
    /// Allow `rule` for tags matching `pattern` (several calls add several networks).
    pub fn allow(&mut self, pattern: &str, rule: NetworkRule) {
        match self.access.iter_mut().find(|(p, _)| p == pattern) {
            Some((_, rules)) => rules.push(rule),
            None => self.access.push((pattern.to_string(), vec![rule])),
        }
    }
    /// Replace the networks of one pattern.
    pub fn set_access(&mut self, pattern: &str, rules: Vec<NetworkRule>) {
        self.access.retain(|(p, _)| p != pattern);
        self.access.push((pattern.to_string(), rules));
    }
    fn rules_for(&self, tag: &str) -> Option<&Vec<NetworkRule>> {
        // literal segments weigh more than wildcards, then longer wins
        let weight = |p: &str| {
            let segs: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
            (segs.iter().filter(|s| **s != "*").count(), segs.len())
        };
        self.access
            .iter()
            .filter(|(p, _)| tag_matches(p, tag))
            .max_by_key(|(p, _)| weight(p))
            .map(|(_, r)| r)
    }
    pub fn permits(&self, tag: &str, peer: Option<std::net::SocketAddr>) -> bool {
        match (self.rules_for(tag), peer) {
            (None, _) => true,
            // in-process calls (tests, library use) have no peer address
            (_, None) => true,
            (Some(rules), Some(p)) => rules.iter().any(|r| r.contains(p.ip())),
        }
    }
}

/// List of routes (method, path pattern, optional tag) and a handler per route.
///
/// Patterns: `/literal`, `/:param`, `/*rest`. Hosts (virtual hosts and reverse proxies) are
/// routed before paths.
#[derive(Clone, Default)]
pub struct Router {
    routes: Vec<Route>,
    fallback: Option<Handler>,
    hosts: Vec<(String, Router)>,
    pub policy: Policy,
    tunnel: Option<Arc<dyn Tunnel>>,
    stats: Arc<RouteStats>,
    live: Option<Arc<RwLock<Policy>>>,
}

impl Router {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn route<F>(mut self, method: Option<Method>, pattern: &str, handler: F) -> Self
    where
        F: Fn(&Request) -> Response + Send + Sync + 'static,
    {
        self.routes.push(Route {
            method,
            segs: parse_pattern(pattern),
            handler: Arc::new(handler),
            tag: None,
        });
        self
    }

    /// Add a route whose handler is already boxed (see [`crate::IntoHandler`]).
    pub fn route_handler(mut self, method: Option<Method>, pattern: &str, handler: Handler) -> Self {
        self.routes.push(Route {
            method,
            segs: parse_pattern(pattern),
            handler,
            tag: None,
        });
        self
    }

    pub fn get<F: Fn(&Request) -> Response + Send + Sync + 'static>(self, p: &str, h: F) -> Self {
        self.route(Some(Method::Get), p, h)
    }
    pub fn post<F: Fn(&Request) -> Response + Send + Sync + 'static>(self, p: &str, h: F) -> Self {
        self.route(Some(Method::Post), p, h)
    }
    pub fn put<F: Fn(&Request) -> Response + Send + Sync + 'static>(self, p: &str, h: F) -> Self {
        self.route(Some(Method::Put), p, h)
    }
    pub fn delete<F: Fn(&Request) -> Response + Send + Sync + 'static>(
        self,
        p: &str,
        h: F,
    ) -> Self {
        self.route(Some(Method::Delete), p, h)
    }
    /// Any method.
    pub fn any<F: Fn(&Request) -> Response + Send + Sync + 'static>(self, p: &str, h: F) -> Self {
        self.route(None, p, h)
    }

    /// Set the handler for requests which match nothing.
    pub fn fallback<F: Fn(&Request) -> Response + Send + Sync + 'static>(mut self, h: F) -> Self {
        self.fallback = Some(Arc::new(h));
        self
    }

    /// Tag every route that has no tag yet.
    pub fn tagged(mut self, tag: &str) -> Self {
        for r in &mut self.routes {
            r.tag.get_or_insert_with(|| tag.to_string());
        }
        self
    }

    /// Tag the route added last (replacing any tag it had): per-route tagging.
    pub fn tag(mut self, tag: &str) -> Self {
        if let Some(r) = self.routes.last_mut() {
            r.tag = Some(tag.to_string());
        }
        self
    }

    /// Push `prefix` onto the tag of every route of this router: untagged routes get `prefix`,
    /// `public` becomes `prefix/public`. Per-router tagging that reaches all nested routes.
    pub fn scoped(mut self, prefix: &str) -> Self {
        let prefix = prefix.trim_matches('/');
        for r in &mut self.routes {
            r.tag = Some(match r.tag.take() {
                Some(t) => format!("{prefix}/{t}"),
                None => prefix.to_string(),
            });
        }
        self
    }

    /// Mount `other` under `prefix`. Tags on `other`'s routes are kept.
    pub fn nest(mut self, prefix: &str, other: Router) -> Self {
        let pre = parse_pattern(prefix);
        for mut r in other.routes {
            let mut segs = pre.clone();
            segs.extend(r.segs);
            r.segs = segs;
            self.routes.push(r);
        }
        self
    }

    /// Add all routes of `other` (same as `nest("/", other)`).
    pub fn merge(self, other: Router) -> Self {
        self.nest("/", other)
    }

    /// Serve `router` for requests whose `Host` is `host`.
    pub fn host(mut self, host: &str, router: Router) -> Self {
        self.hosts.push((normalize_host(host), router));
        self
    }

    /// Reverse proxy: forward everything for `host` to `upstream` (`host:port`).
    pub fn reverse_proxy(self, host: &str, upstream: &str) -> Self {
        let r = Router::new().fallback(crate::proxy::proxy_handler(upstream));
        self.host(host, r)
    }

    pub fn with_policy(mut self, p: Policy) -> Self {
        self.policy = p;
        self
    }

    /// Replace the tag of every route (a mounted component takes the tag of where it is mounted).
    pub fn retag(mut self, tag: &str) -> Self {
        for r in &mut self.routes {
            r.tag = Some(tag.to_string());
        }
        self
    }

    /// Split into `(rest, matching)`: routes for which `pred(pattern, tag)` is true go to the second
    /// router. Fallback and hosts stay with the first one.
    pub fn partition<F: Fn(&str, Option<&str>) -> bool>(self, pred: F) -> (Router, Router) {
        let mut rest = Router {
            routes: vec![],
            fallback: self.fallback.clone(),
            hosts: self.hosts.clone(),
            policy: self.policy.clone(),
            tunnel: self.tunnel.clone(),
            stats: self.stats.clone(),
            live: self.live.clone(),
        };
        let mut yes = Router::new();
        for r in self.routes {
            let pat = pattern_string(&r.segs);
            if pred(&pat, r.tag.as_deref()) {
                yes.routes.push(r);
            } else {
                rest.routes.push(r);
            }
        }
        (rest, yes)
    }

    /// Split the routes of a legacy "everything in one router" feature into `(ui, api)`: routes
    /// tagged `.../apis`, `.../ingest`, `.../stream` or `.../jellyfin` are the API component.
    pub fn split_api(self) -> (Router, Router) {
        self.partition(|_, tag| {
            tag.map(|t| {
                matches!(
                    t.rsplit('/').next().unwrap_or(""),
                    "apis" | "ingest" | "stream" | "jellyfin"
                )
            })
            .unwrap_or(false)
        })
    }

    /// Turn a legacy single router whose routes start with `base` into the two components of a
    /// feature: `(ui, api)`, both relative to the feature's mount point.
    pub fn components(self, base: &str) -> (Router, Router) {
        self.strip_prefix(base).split_api()
    }

    /// Remove `prefix` from the start of every route that has it (routes without it are kept).
    pub fn strip_prefix(mut self, prefix: &str) -> Self {
        let pre = parse_pattern(prefix);
        for r in &mut self.routes {
            if r.segs.len() >= pre.len() && r.segs[..pre.len()] == pre[..] {
                r.segs.drain(..pre.len());
            }
        }
        self
    }

    /// Hand requests this router cannot serve (tag disabled on this node, or no such route) to
    /// another node. See [`Tunnel`].
    pub fn with_tunnel(mut self, t: Arc<dyn Tunnel>) -> Self {
        self.tunnel = Some(t);
        self
    }

    /// Use a policy that can be changed while the router is serving (dashboards edit it).
    pub fn live_policy(mut self, p: Arc<RwLock<Policy>>) -> Self {
        self.live = Some(p);
        self
    }

    fn current_policy(&self) -> Policy {
        match &self.live {
            Some(p) => p.read().map(|g| g.clone()).unwrap_or_else(|e| e.into_inner().clone()),
            None => self.policy.clone(),
        }
    }

    /// Request counters per route, for dashboards.
    pub fn stats(&self) -> Arc<RouteStats> {
        self.stats.clone()
    }

    pub fn route_count(&self) -> usize {
        self.routes.len()
    }

    /// Patterns and tags of the registered routes, for dashboards.
    pub fn describe(&self) -> Vec<(String, String, Option<String>)> {
        self.routes
            .iter()
            .map(|r| {
                (
                    r.method
                        .map(|m| m.to_string())
                        .unwrap_or_else(|| "ANY".into()),
                    pattern_string(&r.segs),
                    r.tag.clone(),
                )
            })
            .collect()
    }

    /// Handle a request. Never panics: handler panics become `500`.
    pub fn handle(&self, mut req: Request) -> Response {
        // 1. virtual hosts / reverse proxies
        if let Some(host) = req.host.clone() {
            if let Some((_, sub)) = self.hosts.iter().find(|(h, _)| *h == host) {
                let mut sub = sub.clone();
                sub.policy = self.policy.clone();
                sub.live = self.live.clone();
                return sub.handle_paths(req);
            }
        }
        req.params.clear();
        self.handle_paths(req)
    }

    fn handle_paths(&self, mut req: Request) -> Response {
        let method = if req.method == Method::Head {
            Method::Get
        } else {
            req.method
        };
        let tunneled = req.extensions.contains_key(crate::TUNNELED);
        let policy = self.current_policy();
        let mut path_matched = false;
        let mut allowed: Vec<&'static str> = Vec::new();
        let mut disabled_tag: Option<String> = None;
        for (i, r) in self.routes.iter().enumerate() {
            let Some(params) = match_path(&r.segs, &req.path) else {
                continue;
            };
            path_matched = true;
            if let Some(m) = r.method {
                if m != method {
                    allowed.push(m.as_str());
                    continue;
                }
            }
            if let Some(tag) = &r.tag {
                if !policy.tag_enabled(tag) {
                    disabled_tag.get_or_insert_with(|| tag.clone());
                    continue; // as if it did not exist
                }
                if !policy.permits(tag, req.peer) {
                    self.stats.record(i, &r.method, &r.segs_string(), r.tag.as_deref(), 403);
                    return Response::forbidden();
                }
            }
            req.params = params;
            let h = r.handler.clone();
            let resp = run(&h, &req);
            self.stats
                .record(i, &r.method, &r.segs_string(), r.tag.as_deref(), resp.status);
            return resp;
        }
        // Not served here: maybe another node serves it.
        if !tunneled {
            if let Some(t) = &self.tunnel {
                if let Some(resp) = t.forward(disabled_tag.as_deref(), &req) {
                    self.stats.record_tunnel(resp.status);
                    return resp;
                }
            }
        }
        if let Some(f) = &self.fallback {
            return run(f, &req);
        }
        if path_matched && !allowed.is_empty() {
            allowed.sort();
            allowed.dedup();
            return Response::error(405, "Method Not Allowed").header("Allow", allowed.join(", "));
        }
        Response::not_found()
    }
}

impl Route {
    fn segs_string(&self) -> String {
        pattern_string(&self.segs)
    }
}

fn run(h: &Handler, req: &Request) -> Response {
    match catch_unwind(AssertUnwindSafe(|| h(req))) {
        Ok(r) => r,
        Err(_) => Response::internal("Internal server error"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(s: &'static str) -> impl Fn(&Request) -> Response + Send + Sync + 'static {
        move |_| Response::text(s)
    }

    #[test]
    fn matches_methods_and_params() {
        let r = Router::new()
            .get("/", ok("home"))
            .get("/user/:id", |req| {
                Response::text(req.param("id").unwrap().to_string())
            })
            .post("/user/:id", ok("post"))
            .get("/files/*path", |req| {
                Response::text(req.param("path").unwrap().to_string())
            });
        assert_eq!(r.handle(Request::get("/")).body_str(), "home");
        assert_eq!(r.handle(Request::get("/user/42")).body_str(), "42");
        assert_eq!(r.handle(Request::post("/user/42", "")).body_str(), "post");
        assert_eq!(
            r.handle(Request::get("/files/a/b/c.txt")).body_str(),
            "a/b/c.txt"
        );
        assert_eq!(r.handle(Request::get("/nope")).status, 404);
        let m = r.handle(Request::new(Method::Delete, "/user/1"));
        assert_eq!(m.status, 405);
        assert_eq!(m.headers.get("allow"), Some("GET, POST"));
        // trailing slash tolerated, HEAD falls back to GET
        assert_eq!(r.handle(Request::get("/user/7/")).body_str(), "7");
        assert_eq!(r.handle(Request::new(Method::Head, "/")).status, 200);
    }

    #[test]
    fn nest_and_tags() {
        let inner = Router::new().get("/page", ok("p")).tagged("admin");
        let mut r = Router::new()
            .nest("/app", inner)
            .get("/pub", ok("pub"))
            .tagged("public");
        assert_eq!(r.handle(Request::get("/app/page")).body_str(), "p");
        // disable admin
        r.policy.all_tags = false;
        r.policy.tags.push("public".into());
        assert_eq!(r.handle(Request::get("/app/page")).status, 404);
        assert_eq!(r.handle(Request::get("/pub")).status, 200);
    }

    #[test]
    fn hierarchical_tags() {
        assert!(tag_matches("calendar", "calendar/apis"));
        assert!(tag_matches("calendar/apis", "calendar/apis"));
        assert!(tag_matches("*/apis", "food/apis"));
        assert!(tag_matches("*", "anything/at/all"));
        assert!(!tag_matches("calendar/apis", "calendar"));
        assert!(!tag_matches("calendar/apis", "calendar/public"));
        assert!(!tag_matches("cal", "calendar/apis"), "whole segments only");

        // one server runs the calendar pages, not its api
        let cal = Router::new()
            .get("/calendar", ok("page"))
            .tag("calendar/authed")
            .get("/calendar/api", ok("api"))
            .tag("calendar/apis")
            .get("/other", ok("o"));
        let mut r = cal.clone().scoped("app1");
        assert_eq!(
            r.describe()
                .iter()
                .map(|d| d.2.clone().unwrap())
                .collect::<Vec<_>>(),
            ["app1/calendar/authed", "app1/calendar/apis", "app1"]
        );
        r.policy.all_tags = false;
        r.policy.tags = vec!["app1/calendar/authed".into()];
        assert_eq!(r.handle(Request::get("/calendar")).status, 200);
        assert_eq!(r.handle(Request::get("/calendar/api")).status, 404);
        // `tagged` only fills routes without a tag; `tag` overrides
        let t = Router::new()
            .get("/a", ok("a"))
            .get("/b", ok("b"))
            .tag("x")
            .tagged("y");
        assert_eq!(
            t.describe()
                .iter()
                .map(|d| d.2.clone().unwrap())
                .collect::<Vec<_>>(),
            ["y", "x"]
        );
    }

    #[test]
    fn most_specific_access_rule_wins() {
        let mut r = Router::new()
            .get("/a", ok("a"))
            .tag("calendar/apis")
            .get("/b", ok("b"))
            .tag("food/apis")
            .get("/c", ok("c"))
            .tag("calendar/public");
        r.policy
            .allow("*/apis", NetworkRule::parse("10.0.0.0/8").unwrap());
        r.policy.allow(
            "calendar/apis",
            NetworkRule::parse("192.168.0.0/16").unwrap(),
        );
        let from = |ip: &str, path: &str| {
            r.handle(Request::get(path).with_peer(format!("{ip}:1").parse().unwrap()))
                .status
        };
        assert_eq!(
            from("10.1.1.1", "/b"),
            200,
            "wildcard rule covers food/apis"
        );
        assert_eq!(from("8.8.8.8", "/b"), 403);
        assert_eq!(
            from("192.168.1.1", "/a"),
            200,
            "the specific rule replaces the wildcard for calendar/apis"
        );
        assert_eq!(from("10.1.1.1", "/a"), 403);
        assert_eq!(from("8.8.8.8", "/c"), 200, "no matching rule: open");
    }

    #[test]
    fn access_rules() {
        let mut r = Router::new().get("/admin", ok("a")).tagged("admin");
        r.policy
            .allow("admin", NetworkRule::parse("10.1.0.0/16").unwrap());
        let inside = Request::get("/admin").with_peer("10.1.2.3:5555".parse().unwrap());
        let outside = Request::get("/admin").with_peer("8.8.8.8:5555".parse().unwrap());
        assert_eq!(r.handle(inside).status, 200);
        assert_eq!(r.handle(outside).status, 403);
        assert_eq!(r.handle(Request::get("/admin")).status, 200); // in-process, no peer
    }

    #[test]
    fn hosts() {
        let r = Router::new()
            .get("/", ok("default"))
            .host("a.example.com", Router::new().get("/", ok("site a")));
        assert_eq!(
            r.handle(Request::get("/").with_header("Host", "a.example.com:8080"))
                .body_str(),
            "site a"
        );
        assert_eq!(
            r.handle(Request::get("/").with_header("Host", "other.com"))
                .body_str(),
            "default"
        );
    }

    #[test]
    fn panics_become_500() {
        let r = Router::new().get("/boom", |_| panic!("boom"));
        assert_eq!(r.handle(Request::get("/boom")).status, 500);
    }

    #[test]
    fn fallback() {
        let r = Router::new().fallback(|req| Response::text(format!("fb {}", req.path)));
        assert_eq!(r.handle(Request::get("/x")).body_str(), "fb /x");
    }
}
