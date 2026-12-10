//! The node as a feature.

use std::path::PathBuf;
use std::sync::Arc;

use router::{FeatureTrait, TunnelHandle};
use utils::{Context, Setting, Value};

use crate::tunnel::route_abilities;
use crate::{Node, NodeConfig, NodeId, RouterTunnel};

pub struct NodeFeature;

fn data_dir(ctx: &Context) -> String {
    ctx.config.str("data.dir").unwrap_or_else(|| "data".into()).trim_end_matches('/').to_string()
}

fn load_identity(path: &PathBuf) -> Option<(NodeId, [u8; 32])> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    let id = NodeId::parse(lines.next()?)?;
    let secret: [u8; 32] = utils::text::from_hex(lines.next()?.trim())?.try_into().ok()?;
    Some((id, secret))
}

fn create_identity(path: &PathBuf) -> Result<(NodeId, [u8; 32]), String> {
    let id = NodeId::random();
    let secret = libnoders::crypto::x25519_keypair().map_err(|e| format!("{e:?}"))?.0;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    std::fs::write(path, format!("{id}\n{}\n", utils::text::to_hex(&secret)))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok((id, secret))
}

impl FeatureTrait for NodeFeature {
    fn name(&self) -> &str {
        "node"
    }
    fn description(&self) -> &str {
        "peer to peer node: identity, peers and what they can do, tunnelled requests"
    }
    fn default_enabled(&self) -> bool {
        false
    }
    fn priority(&self) -> i32 {
        -5
    }
    fn mount_point(&self) -> String {
        "/node".into()
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::new("node.auto", utils::Kind::Bool, Value::Null, "turn the node on when node.port, node.join or a feature that needs it is set (default true)"),
            Setting::str("node.name", None, "name shown to other nodes (default: host name)"),
            Setting::int("node.port", None, "port other nodes can reach this node on; without it the node connects out only"),
            Setting::str("node.bind", Some("0.0.0.0"), "address the node port listens on"),
            Setting::str("node.advertise", None, "host:port peers should use to reach this node"),
            Setting::list("node.join", "addresses of nodes to join, host:port"),
            Setting::str("node.token", None, "mesh secret: nodes without it cannot join"),
            Setting::str("node.identity-file", None, "where the node keeps its id and key (default <data.dir>/node.key)"),
            Setting::str("node.peers-file", None, "json file listing current peers, rewritten on every change (default <data.dir>/peers.json)"),
            Setting::list("node.roles", "extra abilities to announce"),
        ]
    }

    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        let dir = data_dir(ctx);
        let ident_path = PathBuf::from(ctx.config.str("node.identity-file").unwrap_or_else(|| format!("{dir}/node.key")));
        let identity = match load_identity(&ident_path) {
            Some(i) => i,
            None => create_identity(&ident_path)?,
        };
        let name = ctx.config.str("node.name").unwrap_or_else(|| {
            std::env::var("HOSTNAME").or_else(|_| std::env::var("COMPUTERNAME")).unwrap_or_else(|_| "tunic".into())
        });
        let port = ctx.config.int("node.port");
        let cfg = NodeConfig {
            name,
            listen: port.map(|p| format!("{}:{p}", ctx.config.str("node.bind").unwrap_or_else(|| "0.0.0.0".into()))),
            advertise: ctx.config.str("node.advertise"),
            join: ctx.config.list("node.join"),
            roles: ctx.config.list("node.roles"),
            token: ctx.config.str("node.token"),
            identity: Some(identity),
            peers_file: Some(PathBuf::from(ctx.config.str("node.peers-file").unwrap_or_else(|| format!("{dir}/peers.json")))),
            ..NodeConfig::default()
        };
        let node = Node::new(cfg)?;
        ctx.provide(node.clone());
        ctx.provide(TunnelHandle(Arc::new(RouterTunnel::new(node))));
        Ok(())
    }

    fn serve(&self, ctx: &mut Context) -> Result<(), String> {
        let Some(node) = ctx.get::<Arc<Node>>() else { return Ok(()) };
        for f in ctx.enabled().to_vec() {
            node.add_role(&format!("feature:{f}"));
        }
        if ctx.config.bool("router.tunnel") {
            let all = ctx.config.bool("router.tags.all");
            for a in route_abilities(all, &ctx.config.list("router.tags.enabled")) {
                node.add_role(&a);
            }
        }
        node.start(&ctx.shutdown)?;
        let n = node.clone();
        ctx.spawn(std::thread::spawn(move || n.join()));
        Ok(())
    }

    fn ui(&self, ctx: &Context) -> router::Router {
        crate::dashboard::ui(crate::dashboard::node_of(ctx))
    }
    fn api(&self, ctx: &Context) -> router::Router {
        crate::dashboard::api(crate::dashboard::node_of(ctx))
    }
}
