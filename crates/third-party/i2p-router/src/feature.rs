use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use element::{Page, heading, table};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, admin_handler};
use utils::{Context, Setting, json_obj};

use crate::{I2pConfig, parse_console_status, render_conf};

pub struct I2pState {
    pub config: I2pConfig,
    pub binary: String,
    pub dir: PathBuf,
    child: Mutex<Option<Child>>,
    log: Arc<Mutex<Vec<String>>>,
}

fn which(bin: &str) -> Option<PathBuf> {
    if bin.contains('/') {
        return PathBuf::from(bin).is_file().then(|| PathBuf::from(bin));
    }
    std::env::var_os("PATH")?.to_string_lossy().split(':').map(|d| PathBuf::from(d).join(bin)).find(|p| p.is_file())
}

impl I2pState {
    pub fn available(&self) -> Option<PathBuf> {
        which(&self.binary)
    }
    pub fn running(&self) -> bool {
        utils::lock(&self.child).as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }
    pub fn start(&self) -> Result<u32, String> {
        let bin = self.available().ok_or_else(|| format!("`{}` was not found in PATH (install i2pd)", self.binary))?;
        if self.running() {
            return Err("already running".into());
        }
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let conf = self.dir.join("i2pd.conf");
        std::fs::write(&conf, render_conf(&self.config, &self.dir)).map_err(|e| e.to_string())?;
        let mut child = Command::new(bin)
            .arg(format!("--conf={}", conf.display()))
            .arg(format!("--datadir={}", self.dir.display()))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let pid = child.id();
        for stream in [child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>)].into_iter().flatten() {
            let log = self.log.clone();
            std::thread::spawn(move || {
                for l in BufReader::new(stream).lines().map_while(Result::ok) {
                    let mut g = utils::lock(&log);
                    if g.len() >= 300 {
                        g.remove(0);
                    }
                    g.push(l);
                }
            });
        }
        *utils::lock(&self.child) = Some(child);
        Ok(pid)
    }
    pub fn stop(&self) {
        if let Some(mut c) = utils::lock(&self.child).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    pub fn log(&self) -> Vec<String> {
        utils::lock(&self.log).clone()
    }
    /// Network status from the web console, if it answers.
    pub fn console_status(&self) -> Option<String> {
        if self.config.console_port == 0 {
            return None;
        }
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], self.config.console_port));
        let mut s = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(1)).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
        s.write_all(b"GET / HTTP/1.0\r\nHost: localhost\r\n\r\n").ok()?;
        let mut body = String::new();
        s.take(1 << 20).read_to_string(&mut body).ok()?;
        parse_console_status(&body)
    }
}

pub struct I2pFeature;

fn port(ctx: &Context, key: &str, d: i64) -> u16 {
    ctx.config.int(key).unwrap_or(d).clamp(0, 65535) as u16
}

impl FeatureTrait for I2pFeature {
    fn name(&self) -> &str {
        "i2p-router"
    }
    fn description(&self) -> &str {
        "supervises a system i2pd router with a dashboard"
    }
    fn mount_point(&self) -> String {
        "/i2p".into()
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("i2p.binary", Some("i2pd"), "the i2pd program"),
            Setting::bool("i2p.autostart", false, "start the router together with tunic"),
            Setting::int("i2p.port", Some(0), "router port (0 = random)"),
            Setting::str("i2p.bandwidth", Some("L"), "bandwidth class (L, M, N, O, P, X) or KB/s"),
            Setting::bool("i2p.floodfill", false, "run as a floodfill router"),
            Setting::int("i2p.http-proxy-port", Some(4444), "HTTP proxy port (0 = off)"),
            Setting::int("i2p.socks-proxy-port", Some(4447), "SOCKS proxy port (0 = off)"),
            Setting::int("i2p.console-port", Some(7070), "web console port (0 = off)"),
            Setting::bool("i2p.ipv6", false, "use IPv6"),
            Setting::list("i2p.extra", "extra raw i2pd.conf lines"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("i2p-router")?;
        let config = I2pConfig {
            port: port(ctx, "i2p.port", 0),
            bandwidth: ctx.config.str("i2p.bandwidth").unwrap_or_else(|| "L".into()),
            floodfill: ctx.config.bool("i2p.floodfill"),
            http_proxy_port: port(ctx, "i2p.http-proxy-port", 4444),
            socks_proxy_port: port(ctx, "i2p.socks-proxy-port", 4447),
            console_port: port(ctx, "i2p.console-port", 7070),
            ipv6: ctx.config.bool("i2p.ipv6"),
            extra: ctx.config.list("i2p.extra"),
        };
        config.validate()?;
        let st = Arc::new(I2pState {
            config,
            binary: ctx.config.str("i2p.binary").unwrap_or_else(|| "i2pd".into()),
            dir: PathBuf::from(ctx.config.str("data.dir").unwrap_or_else(|| "data".into())).join("i2p"),
            child: Mutex::new(None),
            log: Arc::new(Mutex::new(vec![])),
        });
        if ctx.config.bool("i2p.autostart") {
            st.start()?;
        }
        let (s2, sd) = (st.clone(), ctx.shutdown.clone());
        ctx.spawn(std::thread::spawn(move || {
            while !sd.is_triggered() {
                sd.sleep(Duration::from_millis(200));
            }
            s2.stop();
        }));
        ctx.provide(st);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        let (Some(st), Some(u)) = (ctx.get::<Arc<I2pState>>(), ctx.get::<Users>()) else { return Router::new() };
        Router::new()
            .get(
                "/",
                admin_handler(u, move |req: &Request| {
                    let p = Page::new("I2P")
                        .add(heading(1, "I2P router"))
                        .add(table(
                            ["", ""],
                            vec![
                                vec!["Binary".to_string(), st.available().map(|p| p.display().to_string()).unwrap_or("not found".into())],
                                vec!["Running".into(), st.running().to_string()],
                                vec!["Network".into(), st.console_status().unwrap_or_default()],
                                vec!["HTTP proxy".into(), st.config.http_proxy_port.to_string()],
                                vec!["SOCKS proxy".into(), st.config.socks_proxy_port.to_string()],
                            ],
                        ))
                        .add(heading(2, "Log"))
                        .add(element::code(st.log().join("\n")));
                    Response::page(req, &p)
                }),
            )
            .tag("i2p-router/admin")
    }
    fn api(&self, ctx: &Context) -> Router {
        let (Some(st), Some(u)) = (ctx.get::<Arc<I2pState>>(), ctx.get::<Users>()) else { return Router::new() };
        let s = st.clone();
        let status = admin_handler(u.clone(), move |_: &Request| {
            Response::json(&json_obj! {"available" => s.available().is_some(), "running" => s.running(), "network" => s.console_status().unwrap_or_default()})
        });
        let s = st.clone();
        let start = admin_handler(u.clone(), move |_: &Request| match s.start() {
            Ok(pid) => Response::json(&json_obj! {"pid" => pid as u64}),
            Err(e) => Response::bad_request(e),
        });
        let s = st.clone();
        let stop = admin_handler(u.clone(), move |_: &Request| {
            s.stop();
            Response::json(&json_obj! {"msg" => "ok"})
        });
        let s = st;
        let conf = admin_handler(u, move |_: &Request| Response::text(render_conf(&s.config, &s.dir)));
        Router::new()
            .get("/status", status)
            .tag("i2p-router/apis")
            .post("/start", start)
            .tag("i2p-router/apis")
            .post("/stop", stop)
            .tag("i2p-router/apis")
            .get("/config", conf)
            .tag("i2p-router/apis")
    }
}
