use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use element::{Page, heading, table, text};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, admin_only};
use utils::{Context, Setting, json_obj};

use crate::control::{ControlClient, TorStatus};
use crate::supervisor::{State, Supervisor, find_binary};
use crate::{TorConfig, render_torrc};

/// Everything the dashboard and api work with.
#[derive(Clone)]
pub struct TorState {
    pub config: TorConfig,
    pub binary: String,
    pub dir: PathBuf,
    pub supervisor: Supervisor,
}

impl TorState {
    pub fn available(&self) -> Option<PathBuf> {
        find_binary(&self.binary)
    }
    pub fn torrc_path(&self) -> PathBuf {
        self.dir.join("torrc")
    }
    pub fn start(&self) -> Result<u32, String> {
        let bin = self.available().ok_or_else(|| format!("`{}` was not found in PATH (install tor)", self.binary))?;
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        std::fs::write(self.torrc_path(), render_torrc(&self.config, &self.dir)).map_err(|e| e.to_string())?;
        let mut cmd = Command::new(bin);
        cmd.arg("-f").arg(self.torrc_path());
        self.supervisor.start(cmd)
    }
    /// Bootstrap status over the control port (cookie authentication).
    pub fn status(&self) -> Result<TorStatus, String> {
        let cookie = std::fs::read(self.dir.join("control_auth_cookie")).unwrap_or_default();
        let mut c = ControlClient::connect(("127.0.0.1", self.config.control_port as u16), Duration::from_secs(2))?;
        c.authenticate(&cookie)?;
        c.status()
    }
}

pub struct TorFeature;

fn config_from(ctx: &Context) -> TorConfig {
    let mut c = TorConfig::default_client();
    if let Some(m) = ctx.config.str("tor.mode") {
        c.mode = m;
    }
    c.nickname = ctx.config.str("tor.nickname").unwrap_or_default();
    c.contact_info = ctx.config.str("tor.contact").unwrap_or_default();
    c.socks_port = ctx.config.int("tor.socks-port").unwrap_or(9050) as u64;
    c.control_port = ctx.config.int("tor.control-port").unwrap_or(9051) as u64;
    c.or_port = ctx.config.int("tor.or-port").unwrap_or(0) as u64;
    c.dir_port = ctx.config.int("tor.dir-port").unwrap_or(0) as u64;
    c.bandwidth_rate_kb = ctx.config.int("tor.bandwidth-kb").unwrap_or(0) as u64;
    c.bandwidth_burst_kb = c.bandwidth_rate_kb * 2;
    c.exit_policy = ctx.config.list("tor.exit-policy");
    c.transports = ctx.config.list("tor.transports");
    c.extra = ctx.config.list("tor.extra");
    c
}

impl FeatureTrait for TorFeature {
    fn name(&self) -> &str {
        "tor-node"
    }
    fn description(&self) -> &str {
        "supervises a system Tor process (client, relay, exit or bridge) with a dashboard"
    }
    fn mount_point(&self) -> String {
        "/tor".into()
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("tor.binary", Some("tor"), "the tor program"),
            Setting::bool("tor.autostart", false, "start tor together with tunic"),
            Setting::str("tor.mode", Some("client"), "client, relay, exit or bridge"),
            Setting::str("tor.nickname", None, "relay nickname"),
            Setting::str("tor.contact", None, "relay contact info"),
            Setting::int("tor.socks-port", Some(9050), "SOCKS port"),
            Setting::int("tor.control-port", Some(9051), "control port (used for the status)"),
            Setting::int("tor.or-port", Some(0), "relay port (0 = none)"),
            Setting::int("tor.dir-port", Some(0), "directory port (0 = none)"),
            Setting::int("tor.bandwidth-kb", Some(0), "bandwidth limit in KiB/s (0 = unlimited)"),
            Setting::list("tor.exit-policy", "exit policy lines for an exit relay"),
            Setting::list("tor.transports", "ServerTransportPlugin lines for a bridge"),
            Setting::list("tor.extra", "extra raw torrc lines"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("tor-node")?;
        let config = config_from(ctx);
        config.validate()?;
        let dir = PathBuf::from(ctx.config.str("data.dir").unwrap_or_else(|| "data".into())).join("tor");
        let st = Arc::new(TorState {
            config,
            binary: ctx.config.str("tor.binary").unwrap_or_else(|| "tor".into()),
            dir,
            supervisor: Supervisor::new(),
        });
        if ctx.config.bool("tor.autostart") {
            st.start()?;
        }
        let sup = st.supervisor.clone();
        let sd = ctx.shutdown.clone();
        ctx.spawn(std::thread::spawn(move || {
            while !sd.is_triggered() {
                sd.sleep(Duration::from_millis(200));
            }
            sup.stop();
        }));
        ctx.provide(st);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        let (Some(st), Some(u)) = (ctx.get::<Arc<TorState>>(), ctx.get::<Users>()) else { return Router::new() };
        Router::new()
            .get("/", move |req: &Request| {
                if let Err(r) = admin_only(&u, req) {
                    return r;
                }
                let state = match st.supervisor.state() {
                    State::Stopped => "stopped".to_string(),
                    State::Running { pid } => format!("running (pid {pid})"),
                    State::Exited { code } => format!("exited ({code:?})"),
                };
                let bs = st.status().map(|s| format!("{}% {}", s.bootstrap_percent, s.bootstrap_summary)).unwrap_or_else(|e| e);
                let p = Page::new("Tor")
                    .add(heading(1, "Tor node"))
                    .add(text(format!("binary: {}", st.available().map(|p| p.display().to_string()).unwrap_or("not found".into()))))
                    .add(table(
                        ["", ""],
                        vec![
                            vec!["State".to_string(), state],
                            vec!["Mode".into(), st.config.mode.clone()],
                            vec!["Bootstrap".into(), bs],
                            vec!["SOCKS port".into(), st.config.socks_port.to_string()],
                        ],
                    ))
                    .add(heading(2, "Log"))
                    .add(element::code(st.supervisor.log().join("\n")));
                Response::page(req, &p)
            })
            .tag("tor-node/admin")
    }
    fn api(&self, ctx: &Context) -> Router {
        let (Some(st), Some(u)) = (ctx.get::<Arc<TorState>>(), ctx.get::<Users>()) else { return Router::new() };
        let guard = move |u: &Users, req: &Request| admin_only(u, req);
        let (s1, u1) = (st.clone(), u.clone());
        let status = move |req: &Request| {
            if let Err(r) = guard(&u1, req) {
                return r;
            }
            let (st_v, err) = match s1.status() {
                Ok(s) => (Some(s), String::new()),
                Err(e) => (None, e),
            };
            Response::json(&json_obj! {
                "available" => s1.available().is_some(),
                "running" => matches!(s1.supervisor.state(), State::Running { .. }),
                "mode" => s1.config.mode.clone(),
                "bootstrap_percent" => st_v.as_ref().map(|s| s.bootstrap_percent as u64).unwrap_or(0),
                "bytes_read" => st_v.as_ref().map(|s| s.bytes_read).unwrap_or(0),
                "bytes_written" => st_v.as_ref().map(|s| s.bytes_written).unwrap_or(0),
                "error" => err
            })
        };
        let (s2, u2) = (st.clone(), u.clone());
        let start = move |req: &Request| {
            if let Err(r) = guard(&u2, req) {
                return r;
            }
            match s2.start() {
                Ok(pid) => Response::json(&json_obj! {"pid" => pid as u64}),
                Err(e) => Response::bad_request(e),
            }
        };
        let (s3, u3) = (st.clone(), u.clone());
        let stop = move |req: &Request| {
            if let Err(r) = guard(&u3, req) {
                return r;
            }
            s3.supervisor.stop();
            Response::json(&json_obj! {"msg" => "ok"})
        };
        let (s4, u4) = (st, u);
        let torrc = move |req: &Request| {
            if let Err(r) = guard(&u4, req) {
                return r;
            }
            Response::text(render_torrc(&s4.config, &s4.dir))
        };
        Router::new()
            .get("/status", status)
            .tag("tor-node/apis")
            .post("/start", start)
            .tag("tor-node/apis")
            .post("/stop", stop)
            .tag("tor-node/apis")
            .get("/torrc", torrc)
            .tag("tor-node/apis")
    }
}
