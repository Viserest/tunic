use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use database::{ContextDb, Table, Uuid};
use element::{Page, heading, table, text};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, admin_handler};
use utils::{Context, Setting, json_obj, unix_now};

use crate::{Interface, Network, Peer, PeerStatus, parse_dump, render_conf};

#[derive(Clone)]
pub struct VpnState {
    pub interface: Interface,
    pub network: Network,
    pub peers: Table<Peer>,
    pub dir: PathBuf,
}

fn run(prog: &str, args: &[&str]) -> Result<String, String> {
    let o = Command::new(prog).args(args).output().map_err(|e| format!("{prog}: {e}"))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
    } else {
        Err(format!("{prog} {}: {}", args.join(" "), String::from_utf8_lossy(&o.stderr).trim()))
    }
}

impl VpnState {
    pub fn conf_path(&self) -> PathBuf {
        self.dir.join(format!("{}.conf", self.interface.name))
    }
    pub fn all_peers(&self) -> Vec<Peer> {
        self.peers.all().unwrap_or_default()
    }
    /// Write the configuration (mode 0600) without applying it.
    pub fn write_conf(&self) -> Result<PathBuf, String> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let p = self.conf_path();
        std::fs::write(&p, render_conf(&self.interface, &self.network, &self.all_peers())).map_err(|e| e.to_string())?;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
        Ok(p)
    }
    /// Live peers if `wg` is installed and the interface is up.
    pub fn live(&self) -> Result<Vec<PeerStatus>, String> {
        run("wg", &["show", &self.interface.name, "dump"]).map(|d| parse_dump(&d))
    }
    /// Write the config and sync it into the running interface (brings it up when needed).
    pub fn apply(&self) -> Result<String, String> {
        let p = self.write_conf()?;
        let path = p.to_string_lossy().to_string();
        if self.live().is_ok() {
            // syncconf takes the stripped form (no wg-quick keys)
            let stripped = run("wg-quick", &["strip", &path])?;
            let tmp = self.dir.join(format!("{}.strip", self.interface.name));
            std::fs::write(&tmp, stripped).map_err(|e| e.to_string())?;
            run("wg", &["syncconf", &self.interface.name, &tmp.to_string_lossy()])?;
            let _ = std::fs::remove_file(tmp);
            Ok("synced".into())
        } else {
            run("wg-quick", &["up", &path])?;
            Ok("up".into())
        }
    }
    pub fn down(&self) -> Result<String, String> {
        run("wg-quick", &["down", &self.conf_path().to_string_lossy()])
    }
}

pub struct VpnFeature;

fn load_key(ctx: &Context, dir: &std::path::Path, name: &str) -> Result<String, String> {
    if let Some(k) = ctx.config.str("vpn.private-key") {
        return Ok(k);
    }
    let f = dir.join(format!("{name}.key"));
    if let Ok(k) = std::fs::read_to_string(&f) {
        return Ok(k.trim().to_string());
    }
    // generated once, kept out of ordinary views
    let k = run("wg", &["genkey"]).map_err(|e| format!("no vpn.private-key set and cannot generate one: {e}"))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    std::fs::write(&f, &k).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    Ok(k)
}

impl FeatureTrait for VpnFeature {
    fn name(&self) -> &str {
        "vpn"
    }
    fn description(&self) -> &str {
        "WireGuard: interface, peers, routing network settings, live status"
    }
    fn mount_point(&self) -> String {
        "/vpn".into()
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("vpn.scope", Some("vpn"), "database scope this feature stores its peers in"),
            Setting::str("vpn.interface", Some("wg0"), "interface name"),
            Setting::list("vpn.addresses", "interface addresses, e.g. 10.8.0.1/24"),
            Setting::int("vpn.listen-port", Some(51820), "UDP listen port"),
            Setting::str("vpn.private-key", None, "server private key (default: generated with `wg genkey` and kept in <data.dir>/vpn)"),
            Setting::int("vpn.fwmark", None, "optional firewall mark"),
            Setting::bool("vpn.ip-forwarding", false, "enable IP forwarding when the interface comes up"),
            Setting::str("vpn.masquerade-via", None, "masquerade (NAT) behind this outgoing interface"),
            Setting::list("vpn.firewall-rules", "iptables FORWARD rules (%i = the interface)"),
            Setting::list("vpn.routes", "routes to networks reachable through the VPN"),
            Setting::bool("vpn.autoapply", false, "apply the configuration when tunic starts"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("vpn")?;
        let dir = PathBuf::from(ctx.config.str("data.dir").unwrap_or_else(|| "data".into())).join("vpn");
        let name = ctx.config.str("vpn.interface").unwrap_or_else(|| "wg0".into());
        let mut addresses = ctx.config.list("vpn.addresses");
        if addresses.is_empty() {
            addresses.push("10.8.0.1/24".into());
        }
        let interface = Interface {
            private_key: load_key(ctx, &dir, &name).unwrap_or_default(),
            name,
            addresses,
            listen_port: ctx.config.int("vpn.listen-port").unwrap_or(51820) as u16,
            fwmark: ctx.config.int("vpn.fwmark").map(|v| v as u32),
        };
        interface.validate()?;
        let network = Network {
            ip_forwarding: ctx.config.bool("vpn.ip-forwarding"),
            masquerade_via: ctx.config.str("vpn.masquerade-via").unwrap_or_default(),
            firewall_rules: ctx.config.list("vpn.firewall-rules"),
            routes: ctx.config.list("vpn.routes"),
        };
        let st = Arc::new(VpnState { interface, network, peers: Table::new(ctx.scope("vpn", "vpn")?).map_err(|e| e.to_string())?, dir });
        if ctx.config.bool("vpn.autoapply") {
            st.apply()?;
        }
        ctx.provide(st);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        let (Some(st), Some(u)) = (ctx.get::<Arc<VpnState>>(), ctx.get::<Users>()) else { return Router::new() };
        Router::new()
            .get(
                "/",
                admin_handler(u, move |req: &Request| {
                    let live = st.live();
                    let rows: Vec<Vec<String>> = st
                        .all_peers()
                        .iter()
                        .map(|p| {
                            let s = live.as_ref().ok().and_then(|l| l.iter().find(|s| s.public_key == p.public_key).cloned());
                            vec![
                                p.name.clone(),
                                p.allowed_ips.join(", "),
                                if p.enabled { "enabled" } else { "disabled" }.into(),
                                s.as_ref().map(|s| if s.latest_handshake == 0 { "never".into() } else { format!("{}s ago", unix_now().saturating_sub(s.latest_handshake)) }).unwrap_or_default(),
                                s.as_ref().map(|s| format!("{} / {}", s.rx_bytes, s.tx_bytes)).unwrap_or_default(),
                                s.map(|s| s.endpoint).unwrap_or_default(),
                            ]
                        })
                        .collect();
                    let page = Page::new("VPN")
                        .add(heading(1, format!("VPN {}", st.interface.name)))
                        .add(text(format!("{} port {}", st.interface.addresses.join(", "), st.interface.listen_port)))
                        .add(text(match &live { Ok(_) => "interface is up".to_string(), Err(e) => format!("interface not running: {e}") }))
                        .add(table(["Peer", "Allowed IPs", "State", "Handshake", "rx / tx", "Endpoint"], rows));
                    Response::page(req, &page)
                }),
            )
            .tag("vpn/admin")
    }
    fn api(&self, ctx: &Context) -> Router {
        let (Some(st), Some(u)) = (ctx.get::<Arc<VpnState>>(), ctx.get::<Users>()) else { return Router::new() };
        let s = st.clone();
        let status = admin_handler(u.clone(), move |_: &Request| {
            let live = s.live();
            let peers: Vec<_> = s
                .all_peers()
                .iter()
                .map(|p| {
                    let l = live.as_ref().ok().and_then(|l| l.iter().find(|x| x.public_key == p.public_key));
                    json_obj! {"id" => p.id.to_string(), "name" => p.name.clone(), "public_key" => p.public_key.clone(), "allowed_ips" => p.allowed_ips.clone(), "enabled" => p.enabled,
                        "latest_handshake" => l.map(|l| l.latest_handshake).unwrap_or(0), "rx_bytes" => l.map(|l| l.rx_bytes).unwrap_or(0), "tx_bytes" => l.map(|l| l.tx_bytes).unwrap_or(0), "endpoint" => l.map(|l| l.endpoint.clone()).unwrap_or_default()}
                })
                .collect();
            // the private key is never part of this answer
            Response::json(&json_obj! {"interface" => s.interface.name.clone(), "addresses" => s.interface.addresses.clone(), "listen_port" => s.interface.listen_port as u64,
                "up" => live.is_ok(), "peers" => peers})
        });
        let s = st.clone();
        let add = admin_handler(u.clone(), move |req: &Request| {
            let b = match req.json() {
                Ok(b) => b,
                Err(e) => return Response::bad_request(e),
            };
            let get = |k: &str| b.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
            let p = Peer {
                id: Uuid::new_v4(),
                name: get("name"),
                public_key: get("public_key"),
                preshared_key: get("preshared_key"),
                allowed_ips: b.get("allowed_ips").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
                endpoint: get("endpoint"),
                persistent_keepalive: b.get("persistent_keepalive").and_then(|v| v.as_u64()).unwrap_or(0),
                enabled: true,
            };
            if let Err(e) = p.validate() {
                return Response::bad_request(e);
            }
            if s.peers.first(|x| x.public_key == p.public_key).ok().flatten().is_some() {
                return Response::error(409, "a peer with this public key exists");
            }
            match s.peers.insert(&p) {
                Ok(()) => Response::json(&json_obj! {"id" => p.id.to_string()}).status(201),
                Err(e) => Response::error(500, e.to_string()),
            }
        });
        let s = st.clone();
        let toggle = admin_handler(u.clone(), move |req: &Request| {
            let Some(id) = req.query_param("id").and_then(Uuid::parse) else { return Response::bad_request("`id` is required") };
            let on = req.query_param("enabled") != Some("false");
            match s.peers.update(&id, |p| p.enabled = on) {
                Ok(Some(_)) => Response::json(&json_obj! {"enabled" => on}),
                _ => Response::not_found(),
            }
        });
        let s = st.clone();
        let remove = admin_handler(u.clone(), move |req: &Request| {
            let Some(id) = req.query_param("id").and_then(Uuid::parse) else { return Response::bad_request("`id` is required") };
            match s.peers.remove(&id) {
                Ok(true) => Response::json(&json_obj! {"msg" => "ok"}),
                _ => Response::not_found(),
            }
        });
        let s = st.clone();
        let conf = admin_handler(u.clone(), move |_: &Request| {
            // preview without the private key
            let mut i = s.interface.clone();
            i.private_key = "<hidden>".into();
            Response::text(render_conf(&i, &s.network, &s.all_peers()))
        });
        let s = st;
        let apply = admin_handler(u, move |_: &Request| match s.apply() {
            Ok(m) => Response::json(&json_obj! {"result" => m}),
            Err(e) => Response::error(502, e),
        });
        Router::new()
            .get("/status", status)
            .tag("vpn/apis")
            .post("/peers", add)
            .tag("vpn/apis")
            .post("/peers/toggle", toggle)
            .tag("vpn/apis")
            .post("/peers/remove", remove)
            .tag("vpn/apis")
            .get("/config", conf)
            .tag("vpn/apis")
            .post("/apply", apply)
            .tag("vpn/apis")
    }
}
