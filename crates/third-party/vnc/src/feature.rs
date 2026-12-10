use std::net::{SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

use element::{Page, heading, link, table, text};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, admin_handler};
use utils::{Context, Setting, json_obj};

use crate::ws::WsProxy;

/// Where the desktop comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Desktop {
    /// A VNC server program found on this node.
    Native { program: PathBuf },
    /// No local desktop: needs docker (through `containers`) to start a desktop image.
    Container { image: String },
    /// Neither a desktop package nor docker.
    Unavailable(String),
}

fn which(bin: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")?.to_string_lossy().split(':').map(|d| PathBuf::from(d).join(bin)).find(|p| p.is_file())
}

/// Decide what this node can offer.
pub fn probe(image: &str) -> Desktop {
    for p in ["x11vnc", "Xvnc", "vncserver", "tigervncserver"] {
        if let Some(path) = which(p) {
            return Desktop::Native { program: path };
        }
    }
    if which("docker").is_some() {
        Desktop::Container { image: image.into() }
    } else {
        Desktop::Unavailable("no VNC server program and no docker on this node".into())
    }
}

pub struct VncState {
    pub desktop: Desktop,
    pub vnc_target: String,
    pub display: String,
    pub novnc_url: String,
    pub proxy: Mutex<Option<SocketAddr>>,
    pub child: Mutex<Option<std::process::Child>>,
}

impl VncState {
    /// Start the VNC server (native mode) on the configured display.
    pub fn start_server(&self) -> Result<u32, String> {
        let Desktop::Native { program } = &self.desktop else {
            return Err(match &self.desktop {
                Desktop::Container { .. } => "container desktops are started through the containers feature".into(),
                Desktop::Unavailable(e) => e.clone(),
                _ => unreachable!(),
            });
        };
        let mut g = utils::lock(&self.child);
        if g.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None))) {
            return Err("already running".into());
        }
        let name = program.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let mut cmd = Command::new(program);
        if name == "x11vnc" {
            // localhost only: the websocket proxy is the way in
            cmd.args(["-display", &self.display, "-localhost", "-forever", "-shared", "-nopw", "-rfbport", "5900"]);
        } else {
            return Err(format!("don't know how to start `{name}`; start it yourself and set vnc.target"));
        }
        let child = cmd.spawn().map_err(|e| e.to_string())?;
        let pid = child.id();
        *g = Some(child);
        Ok(pid)
    }
    pub fn stop_server(&self) {
        if let Some(mut c) = utils::lock(&self.child).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

pub struct VncFeature;

impl FeatureTrait for VncFeature {
    fn name(&self) -> &str {
        "vnc"
    }
    fn description(&self) -> &str {
        "view a node's desktop in the browser (VNC through a WebSocket bridge for noVNC)"
    }
    fn mount_point(&self) -> String {
        "/vnc".into()
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("vnc.target", Some("127.0.0.1:5900"), "address of the VNC server to bridge"),
            Setting::str("vnc.display", Some(":0"), "X display the VNC server shows"),
            Setting::int("vnc.ws-port", None, "port of the WebSocket bridge (off without it)"),
            Setting::str("vnc.ws-bind", Some("127.0.0.1"), "address of the WebSocket bridge"),
            Setting::str("vnc.novnc-url", None, "where a noVNC client is hosted (linked from the dashboard)"),
            Setting::str("vnc.container-image", Some("dorowu/ubuntu-desktop-lxde-vnc"), "desktop image for nodes without a desktop"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("vnc")?;
        let st = Arc::new(VncState {
            desktop: probe(&ctx.config.str("vnc.container-image").unwrap_or_default()),
            vnc_target: ctx.config.str("vnc.target").unwrap_or_else(|| "127.0.0.1:5900".into()),
            display: ctx.config.str("vnc.display").unwrap_or_else(|| ":0".into()),
            novnc_url: ctx.config.str("vnc.novnc-url").unwrap_or_default(),
            proxy: Mutex::new(None),
            child: Mutex::new(None),
        });
        if let Some(port) = ctx.config.int("vnc.ws-port") {
            let target = st.vnc_target.to_socket_addrs().map_err(|e| format!("vnc.target: {e}"))?.next().ok_or("vnc.target: no address")?;
            let listen = format!("{}:{}", ctx.config.str("vnc.ws-bind").unwrap_or_else(|| "127.0.0.1".into()), port);
            let p = WsProxy::start(&listen, target, &ctx.shutdown).map_err(|e| format!("vnc websocket on {listen}: {e}"))?;
            *utils::lock(&st.proxy) = Some(p.addr);
            ctx.spawn(std::thread::spawn(move || p.join()));
        }
        let (s2, sd) = (st.clone(), ctx.shutdown.clone());
        ctx.spawn(std::thread::spawn(move || {
            while !sd.is_triggered() {
                sd.sleep(std::time::Duration::from_millis(200));
            }
            s2.stop_server();
        }));
        ctx.provide(st);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        let (Some(st), Some(u)) = (ctx.get::<Arc<VncState>>(), ctx.get::<Users>()) else { return Router::new() };
        Router::new()
            .get(
                "/",
                admin_handler(u, move |req: &Request| {
                    let proxy = *utils::lock(&st.proxy);
                    let mut p = Page::new("VNC").add(heading(1, "Desktop (VNC)")).add(table(
                        ["", ""],
                        vec![
                            vec!["Desktop".to_string(), format!("{:?}", st.desktop)],
                            vec!["VNC server".into(), st.vnc_target.clone()],
                            vec!["WebSocket bridge".into(), proxy.map(|a| a.to_string()).unwrap_or_else(|| "off".into())],
                        ],
                    ));
                    if let (Some(a), false) = (proxy, st.novnc_url.is_empty()) {
                        p = p.add(link(format!("{}?host={}&port={}", st.novnc_url, a.ip(), a.port()), "Open noVNC"));
                    } else {
                        p = p.add(text("Set vnc.ws-port and vnc.novnc-url to get a browser link."));
                    }
                    Response::page(req, &p)
                }),
            )
            .tag("vnc/admin")
    }
    fn api(&self, ctx: &Context) -> Router {
        let (Some(st), Some(u)) = (ctx.get::<Arc<VncState>>(), ctx.get::<Users>()) else { return Router::new() };
        let s = st.clone();
        let status = admin_handler(u.clone(), move |_: &Request| {
            let (mode, detail) = match &s.desktop {
                Desktop::Native { program } => ("native", program.display().to_string()),
                Desktop::Container { image } => ("container", image.clone()),
                Desktop::Unavailable(e) => ("unavailable", e.clone()),
            };
            Response::json(&json_obj! {"mode" => mode, "detail" => detail, "target" => s.vnc_target.clone(),
                "websocket" => utils::lock(&s.proxy).map(|a| a.to_string()).unwrap_or_default()})
        });
        let s = st.clone();
        let start = admin_handler(u.clone(), move |_: &Request| match s.start_server() {
            Ok(pid) => Response::json(&json_obj! {"pid" => pid as u64}),
            Err(e) => Response::bad_request(e),
        });
        let s = st;
        let stop = admin_handler(u, move |_: &Request| {
            s.stop_server();
            Response::json(&json_obj! {"msg" => "ok"})
        });
        Router::new().get("/status", status).tag("vnc/apis").post("/start", start).tag("vnc/apis").post("/stop", stop).tag("vnc/apis")
    }
}
