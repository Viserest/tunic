use std::collections::BTreeMap;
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

use crate::{convert_events, send_command, ws};

pub struct SimplexState {
    addr: String,
    /// simplex group name -> tunic group id
    groups: Mutex<BTreeMap<String, Uuid>>,
    writer: Mutex<Option<TcpStream>>,
    connected: AtomicBool,
    next_id: AtomicU64,
    pub received: AtomicU64,
    pub sent: AtomicU64,
}

struct SimplexBridge(Arc<SimplexState>);

impl Bridge for SimplexBridge {
    fn name(&self) -> &str {
        "simplex"
    }
    fn deliver(&self, group: &ChatGroup, m: &Message) {
        if m.author.starts_with("simplex:") {
            return;
        }
        let s = &self.0;
        let name = utils::lock(&s.groups).iter().find(|(_, g)| **g == group.id).map(|(k, _)| k.clone());
        if let Some(name) = name {
            let cmd = send_command(s.next_id.fetch_add(1, Ordering::Relaxed), &name, &format!("{}: {}", m.author, m.body));
            let ok = utils::lock(&s.writer).as_mut().is_some_and(|w| ws::send_text(w, &cmd).is_ok());
            if ok {
                s.sent.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

pub struct SimplexFeature;

impl FeatureTrait for SimplexFeature {
    fn name(&self) -> &str {
        "simplex"
    }
    fn description(&self) -> &str {
        "bridge messaging groups to SimpleX groups through the simplex-chat CLI WebSocket API"
    }
    fn mount_point(&self) -> String {
        "/simplex".into()
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user", "messaging"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("simplex.address", Some("127.0.0.1:5225"), "address of `simplex-chat -p 5225`"),
            Setting::map("simplex.groups", "simplex group name = tunic group name"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("simplex")?;
        let msgs = ctx.get::<Messages>().ok_or("`simplex` needs the `messaging` feature")?;
        let all = msgs.groups.all().map_err(|e| e.to_string())?;
        let mut map = BTreeMap::new();
        for (sx, name) in ctx.config.map("simplex.groups") {
            let g = all.iter().find(|g| g.name == name).ok_or_else(|| format!("simplex.groups: no messaging group named `{name}`"))?;
            map.insert(sx, g.id);
        }
        let st = Arc::new(SimplexState {
            addr: ctx.config.str("simplex.address").unwrap_or_else(|| "127.0.0.1:5225".into()),
            groups: Mutex::new(map),
            writer: Mutex::new(None),
            connected: AtomicBool::new(false),
            next_id: AtomicU64::new(1),
            received: AtomicU64::new(0),
            sent: AtomicU64::new(0),
        });
        msgs.add_bridge(Arc::new(SimplexBridge(st.clone())));
        let (s2, sd) = (st.clone(), ctx.shutdown.clone());
        ctx.spawn(std::thread::spawn(move || {
            while !sd.is_triggered() {
                let conn = s2.addr.to_socket_addrs().ok().and_then(|mut a| a.next()).and_then(|a| TcpStream::connect_timeout(&a, Duration::from_secs(3)).ok());
                let Some(mut conn) = conn else {
                    sd.sleep(Duration::from_secs(5));
                    continue;
                };
                let _ = conn.set_read_timeout(Some(Duration::from_secs(3)));
                if ws::connect(&mut conn, &s2.addr).is_err() {
                    sd.sleep(Duration::from_secs(5));
                    continue;
                }
                let _ = conn.set_read_timeout(Some(Duration::from_millis(500)));
                *utils::lock(&s2.writer) = conn.try_clone().ok();
                s2.connected.store(true, Ordering::Relaxed);
                while !sd.is_triggered() {
                    match ws::read_frame(&mut conn) {
                        Ok((1, p)) => {
                            for inc in convert_events(&String::from_utf8_lossy(&p)) {
                                let gid = utils::lock(&s2.groups).get(&inc.group).copied();
                                if let Some(g) = gid {
                                    if msgs.ingest(&g, "simplex", &inc.author, &inc.body).is_ok() {
                                        s2.received.fetch_add(1, Ordering::Relaxed);
                                    }
                                }
                            }
                        }
                        Ok((8, _)) => break,
                        Ok(_) => {}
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
        let (Some(st), Some(u)) = (ctx.get::<Arc<SimplexState>>(), ctx.get::<Users>()) else { return Router::new() };
        Router::new()
            .get(
                "/",
                admin_handler(u, move |req: &Request| {
                    let p = Page::new("SimpleX")
                        .add(heading(1, "SimpleX bridge"))
                        .add(text("Uses the simplex-chat CLI. Bridged messages are plain text inside tunic."))
                        .add(table(
                            ["", ""],
                            vec![
                                vec!["CLI".to_string(), st.addr.clone()],
                                vec!["Connected".into(), st.connected.load(Ordering::Relaxed).to_string()],
                                vec!["Groups mapped".into(), utils::lock(&st.groups).len().to_string()],
                                vec!["Received / sent".into(), format!("{} / {}", st.received.load(Ordering::Relaxed), st.sent.load(Ordering::Relaxed))],
                            ],
                        ));
                    Response::page(req, &p)
                }),
            )
            .tag("simplex/admin")
    }
    fn api(&self, ctx: &Context) -> Router {
        let (Some(st), Some(u)) = (ctx.get::<Arc<SimplexState>>(), ctx.get::<Users>()) else { return Router::new() };
        Router::new()
            .get(
                "/status",
                admin_handler(u, move |_: &Request| {
                    Response::json(&json_obj! {"address" => st.addr.clone(), "connected" => st.connected.load(Ordering::Relaxed),
                        "groups" => utils::lock(&st.groups).len(), "received" => st.received.load(Ordering::Relaxed), "sent" => st.sent.load(Ordering::Relaxed)})
                }),
            )
            .tag("simplex/apis")
    }
}
