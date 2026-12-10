//! The router as a feature: open ports, apply tag/access policy, serve the dashboard.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};

use utils::{Context, NetworkRule, Setting, Value};

use crate::{
    Acceptor, FeatureTrait, Limits, Mounted, Policy, Protocol, Router, Server,
    Tunnel,
};

/// Addresses the router listens on (`http`, `https`, `gopher`, `gemini`).
#[derive(Clone, Debug, Default)]
pub struct RouterAddrs(pub BTreeMap<String, SocketAddr>);

/// TLS implementations for `https` / `gemini`, supplied by the embedding program.
#[derive(Clone, Default)]
pub struct Acceptors(pub HashMap<String, Arc<dyn Acceptor>>);

/// A tunnel to other nodes the router should use for requests it cannot serve.
#[derive(Clone)]
pub struct TunnelHandle(pub Arc<dyn Tunnel>);

/// The router that is being served, plus its live policy (what the dashboard edits).
#[derive(Clone)]
pub struct RouterHandle {
    pub router: Router,
    pub policy: Arc<RwLock<Policy>>,
}

fn is_loopback(bind: &str) -> bool {
    bind == "localhost"
        || bind
            .parse::<std::net::IpAddr>()
            .map(|i| i.is_loopback())
            .unwrap_or(false)
}

/// Build the tag/access policy from `router.tags.*` and `router.access`.
pub fn policy_from(c: &utils::Config) -> Result<Policy, String> {
    let mut p = Policy::default();
    p.all_tags = c.bool("router.tags.all");
    p.tags = c.list("router.tags.enabled");
    let loopback = || NetworkRule::parse("127.0.0.0/8").unwrap();
    // built-in defaults: administrative and internal routes are loopback-only
    for d in ["admin", "*/admin", "internal", "*/internal"] {
        p.set_access(d, vec![loopback()]);
    }
    for (pattern, nets) in c.map("router.access") {
        let mut rules = Vec::new();
        for n in nets.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            rules.push(NetworkRule::parse(n).map_err(|e| format!("router.access.{pattern}: {e}"))?);
        }
        if pattern == "admin" || pattern == "internal" {
            p.set_access(&format!("*/{pattern}"), rules.clone());
        }
        p.set_access(&pattern, rules);
    }
    Ok(p)
}

pub struct RouterFeature;

impl FeatureTrait for RouterFeature {
    fn name(&self) -> &str {
        "router"
    }
    fn description(&self) -> &str {
        "http/gopher/gemini listeners, route tags, access rules, tunnelling, dashboard"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn priority(&self) -> i32 {
        100
    }
    fn mount_point(&self) -> String {
        "/router".into()
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("router.bind", Some("0.0.0.0"), "address the router listens on"),
            Setting::port(
                "router.protocols.http",
                Value::Bool(true),
                "serve http: true (port 8080), false, or a port number",
            ),
            Setting::port(
                "router.protocols.https",
                Value::Bool(false),
                "serve http over TLS (default port 8443; needs a TLS acceptor, library use only)",
            ),
            Setting::port(
                "router.protocols.gopher",
                Value::Bool(false),
                "serve gopher (default port 7070)",
            ),
            Setting::port(
                "router.protocols.gemini",
                Value::Bool(false),
                "serve gemini (default port 1965; needs a TLS acceptor, library use only)",
            ),
            Setting::bool("router.tags.all", true, "serve every route tag"),
            Setting::list(
                "router.tags.enabled",
                "tag patterns served when tags.all is false, e.g. calendar/public, user/*",
            ),
            Setting::map(
                "router.access",
                "restrict a tag pattern to networks: admin=127.0.0.0/8,10.0.0.0/8 (`*/admin` and `internal` default to loopback)",
            ),
            Setting::map(
                "router.reverse-proxy",
                "forward a host name to an upstream: example.com=localhost:2455",
            ),
            Setting::bool(
                "router.tunnel",
                true,
                "send requests this node cannot serve (route tag disabled here) to a node that can",
            ),
            Setting::int(
                "router.max-body-mb",
                Some(64),
                "largest accepted request body in MiB",
            ),
            Setting::int(
                "router.max-connections",
                Some(1024),
                "concurrent connections per listener",
            ),
        ]
    }

    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        // Everything is decided in `serve`, after all features have mounted their components.
        let policy = Arc::new(RwLock::new(policy_from(&ctx.config)?));
        ctx.entry::<crate::RouterView>().policy = policy.clone();
        ctx.provide(RouterHandle {
            router: Router::new(),
            policy,
        });
        Ok(())
    }

    fn serve(&self, ctx: &mut Context) -> Result<(), String> {
        let mounted = ctx.take::<Mounted>().unwrap_or_default();
        let handle = ctx.get::<RouterHandle>().ok_or("router feature not started")?;
        let mut routes = mounted.routes.clone();
        for (host, upstream) in ctx.config.map("router.reverse-proxy") {
            routes = routes.reverse_proxy(&host, &upstream);
        }
        routes = routes.live_policy(handle.policy.clone());
        if ctx.config.bool("router.tunnel") {
            if let Some(t) = ctx.get::<TunnelHandle>() {
                routes = routes.with_tunnel(t.0);
            }
        }
        ctx.provide(RouterHandle {
            router: routes.clone(),
            policy: handle.policy.clone(),
        });
        crate::dashboard::publish_view(ctx, &mounted, routes.stats(), handle.policy.clone());
        ctx.provide(mounted);
        if !ctx.config.bool("router.enabled") {
            return Ok(());
        }
        let acceptors = ctx.get::<Acceptors>().unwrap_or_default();
        let limits = Limits {
            max_body_bytes: (ctx.config.int("router.max-body-mb").unwrap_or(64).max(1) as usize)
                * 1024
                * 1024,
            max_connections: ctx.config.int("router.max-connections").unwrap_or(1024).max(1)
                as usize,
            ..Limits::default()
        };
        let bind = ctx
            .config
            .str("router.bind")
            .unwrap_or_else(|| "0.0.0.0".into());
        let mut addrs = RouterAddrs::default();
        for (name, proto, tls, default_port) in [
            ("http", Protocol::Http, false, 8080),
            ("https", Protocol::Http, true, 8443),
            ("gopher", Protocol::Gopher, false, 7070),
            ("gemini", Protocol::Gemini, true, 1965),
        ] {
            let Some(port) = ctx
                .config
                .port(&format!("router.protocols.{name}"), default_port)
            else {
                continue;
            };
            let mut server = Server::new(routes.clone()).limits(limits.clone());
            if tls {
                let acc = acceptors.0.get(name).cloned().ok_or_else(|| format!("router.protocols.{name} needs TLS, and tunic has no TLS built in: use the library and pass `App::acceptor(\"{name}\", ...)`, or terminate TLS in a reverse proxy and serve plain http"))?;
                server = server.acceptor(proto, acc);
            }
            let addr = format!("{bind}:{port}");
            let l = server
                .listen(proto, &addr, &ctx.shutdown)
                .map_err(|e| format!("{name} on {addr}: {e}"))?;
            addrs.0.insert(name.to_string(), l.addr);
            ctx.spawn(std::thread::spawn(move || l.join()));
        }
        let _ = is_loopback; // kept for dashboards that warn about public binds
        ctx.provide(addrs);
        Ok(())
    }

    fn ui(&self, ctx: &Context) -> Router {
        crate::dashboard::ui(ctx)
    }
    fn api(&self, ctx: &Context) -> Router {
        crate::dashboard::api(ctx)
    }
}
