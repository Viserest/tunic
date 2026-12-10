use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use database::Uuid;
use element::{Page, heading, table, text};
use messaging::{Bridge, ChatGroup, Message, Messages};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, admin_handler};
use utils::{Context, Setting, json_obj};

use crate::{convert_incoming, send_request};

pub struct SignalState {
    daemon: String,
    account: String,
    /// signal group id -> tunic group id
    groups: Mutex<BTreeMap<String, Uuid>>,
    writer: Mutex<Option<TcpStream>>,
    connected: AtomicBool,
    next_id: AtomicU64,
    pub received: AtomicU64,
    pub sent: AtomicU64,
}

impl SignalState {
    fn send_line(&self, line: &str) -> bool {
        let mut g = utils::lock(&self.writer);
        match g.as_mut() {
            Some(w) => w.write_all(format!("{line}\n").as_bytes()).is_ok(),
            None => false,
        }
    }
}

struct SignalBridge(Arc<SignalState>);

impl Bridge for SignalBridge {
    fn name(&self) -> &str {
        "signal"
    }
    fn deliver(&self, group: &ChatGroup, m: &Message) {
        if m.author.starts_with("signal:") {
            return; // came from Signal
        }
        let s = &self.0;
        let gid = utils::lock(&s.groups).iter().find(|(_, g)| **g == group.id).map(|(k, _)| k.clone());
        if let Some(gid) = gid {
            let text = format!("{}: {}", m.author, m.body);
            if s.send_line(&send_request(s.next_id.fetch_add(1, Ordering::Relaxed), &s.account, &gid, &text)) {
                s.sent.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

pub struct SignalFeature;

impl FeatureTrait for SignalFeature {
    fn name(&self) -> &str {
        "signal"
    }
    fn description(&self) -> &str {
        "bridge messaging groups to Signal groups through a signal-cli daemon (not end-to-end encrypted on the tunic side)"
    }
    fn mount_point(&self) -> String {
        "/signal".into()
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user", "messaging"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("signal.daemon", Some("127.0.0.1:7583"), "address of `signal-cli daemon --tcp`"),
            Setting::str("signal.account", None, "the registered phone number (needed when the daemon serves several accounts)"),
            Setting::map("signal.groups", "signal group id = tunic group name"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("signal")?;
        let msgs = ctx.get::<Messages>().ok_or("`signal` needs the `messaging` feature")?;
        // resolve the group mapping by name
        let mut map = BTreeMap::new();
        let all = msgs.groups.all().map_err(|e| e.to_string())?;
        for (sig, name) in ctx.config.map("signal.groups") {
            let g = all.iter().find(|g| g.name == name).ok_or_else(|| format!("signal.groups: no messaging group named `{name}`"))?;
            map.insert(sig, g.id);
        }
        let st = Arc::new(SignalState {
            daemon: ctx.config.str("signal.daemon").unwrap_or_else(|| "127.0.0.1:7583".into()),
            account: ctx.config.str("signal.account").unwrap_or_default(),
            groups: Mutex::new(map),
            writer: Mutex::new(None),
            connected: AtomicBool::new(false),
            next_id: AtomicU64::new(1),
            received: AtomicU64::new(0),
            sent: AtomicU64::new(0),
        });
        msgs.add_bridge(Arc::new(SignalBridge(st.clone())));
        // connection thread: (re)connect, read notifications
        let (s2, sd) = (st.clone(), ctx.shutdown.clone());
        ctx.spawn(std::thread::spawn(move || {
            while !sd.is_triggered() {
                let conn = s2.daemon.to_socket_addrs().ok().and_then(|mut a| a.next()).and_then(|a| TcpStream::connect_timeout(&a, Duration::from_secs(3)).ok());
                let Some(conn) = conn else {
                    sd.sleep(Duration::from_secs(5));
                    continue;
                };
                let _ = conn.set_read_timeout(Some(Duration::from_millis(500)));
                *utils::lock(&s2.writer) = conn.try_clone().ok();
                s2.connected.store(true, Ordering::Relaxed);
                let mut r = BufReader::new(conn);
                let mut line = String::new();
                while !sd.is_triggered() {
                    match r.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(_) => {
                            if let Some(inc) = convert_incoming(line.trim()) {
                                let gid = utils::lock(&s2.groups).get(&inc.group_id).copied();
                                if let Some(g) = gid {
                                    if msgs.ingest(&g, "signal", &inc.author, &inc.body).is_ok() {
                                        s2.received.fetch_add(1, Ordering::Relaxed);
                                    }
                                }
                            }
                            line.clear();
                        }
                        Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                        Err(_) => break,
                    }
                }
                s2.connected.store(false, Ordering::Relaxed);
                *utils::lock(&s2.writer) = None;
            }
        }));
        ctx.provide(st);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        let (Some(st), Some(u)) = (ctx.get::<Arc<SignalState>>(), ctx.get::<Users>()) else { return Router::new() };
        Router::new()
            .get(
                "/",
                admin_handler(u, move |req: &Request| {
                    let p = Page::new("Signal")
                        .add(heading(1, "Signal bridge"))
                        .add(text("Uses signal-cli. Messages are not end-to-end encrypted inside tunic."))
                        .add(table(
                            ["", ""],
                            vec![
                                vec!["Daemon".to_string(), st.daemon.clone()],
                                vec!["Connected".into(), st.connected.load(Ordering::Relaxed).to_string()],
                                vec!["Groups mapped".into(), utils::lock(&st.groups).len().to_string()],
                                vec!["Received / sent".into(), format!("{} / {}", st.received.load(Ordering::Relaxed), st.sent.load(Ordering::Relaxed))],
                            ],
                        ));
                    Response::page(req, &p)
                }),
            )
            .tag("signal/admin")
    }
    fn api(&self, ctx: &Context) -> Router {
        let (Some(st), Some(u)) = (ctx.get::<Arc<SignalState>>(), ctx.get::<Users>()) else { return Router::new() };
        Router::new()
            .get(
                "/status",
                admin_handler(u, move |_: &Request| {
                    Response::json(&json_obj! {"daemon" => st.daemon.clone(), "connected" => st.connected.load(Ordering::Relaxed),
                        "groups" => utils::lock(&st.groups).len(), "received" => st.received.load(Ordering::Relaxed), "sent" => st.sent.load(Ordering::Relaxed)})
                }),
            )
            .tag("signal/apis")
    }
}
