use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use database::Uuid;
use messaging::{Bridge, ChatGroup, Message, Messages};
use user::Users;
use utils::Shutdown;

use crate::xml::{Element, Item, escape, next_item};

const NS_STREAM: &str = "http://etherx.jabber.org/streams";
const NS_SASL: &str = "urn:ietf:params:xml:ns:xmpp-sasl";
const NS_BIND: &str = "urn:ietf:params:xml:ns:xmpp-bind";
const NS_SESSION: &str = "urn:ietf:params:xml:ns:xmpp-session";

pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = vec![];
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace()) {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// An online resource.
struct Session {
    user: Uuid,
    jid: String,
    out: Arc<Mutex<TcpStream>>,
}

#[derive(Clone)]
pub struct XmppServer {
    users: Users,
    msgs: Messages,
    pub domain: String,
    sessions: Arc<Mutex<Vec<Session>>>,
}

/// Delivers messages posted in a group to every online member (the sender included, as the
/// reflection a MUC gives).
struct XmppBridge(XmppServer);

impl Bridge for XmppBridge {
    fn name(&self) -> &str {
        "xmpp"
    }
    fn deliver(&self, group: &ChatGroup, m: &Message) {
        let s = &self.0;
        let from = format!("{}@muc.{}/{}", muc_name(&group.name), s.domain, escape_resource(&m.author));
        let stanza = |to: &str| {
            format!("<message from='{}' to='{}' type='groupchat' id='{}'><body>{}</body></message>", escape(&from), escape(to), m.id, escape(&m.body))
        };
        for sess in utils::lock(&s.sessions).iter().filter(|x| group.members.contains(&x.user)) {
            let _ = utils::lock(&sess.out).write_all(stanza(&sess.jid).as_bytes());
        }
    }
}

fn muc_name(group: &str) -> String {
    group.to_lowercase().chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect()
}

fn escape_resource(s: &str) -> String {
    s.replace('/', "_")
}

impl XmppServer {
    pub fn new(users: Users, msgs: Messages, domain: &str) -> XmppServer {
        let s = XmppServer { users, msgs: msgs.clone(), domain: domain.to_string(), sessions: Default::default() };
        msgs.add_bridge(Arc::new(XmppBridge(s.clone())));
        s
    }

    pub fn online(&self) -> Vec<String> {
        utils::lock(&self.sessions).iter().map(|s| s.jid.clone()).collect()
    }

    pub fn start(&self, addr: &str, shutdown: &Shutdown) -> std::io::Result<(SocketAddr, JoinHandle<()>)> {
        let l = TcpListener::bind(addr)?;
        l.set_nonblocking(true)?;
        let bound = l.local_addr()?;
        let (me, sd) = (self.clone(), shutdown.clone());
        let h = std::thread::spawn(move || {
            while !sd.is_triggered() {
                match l.accept() {
                    Ok((s, _)) => {
                        let (me, sd) = (me.clone(), sd.clone());
                        let _ = std::thread::Builder::new().spawn(move || me.serve(s, &sd));
                    }
                    Err(_) => {
                        sd.sleep(Duration::from_millis(25));
                    }
                }
            }
        });
        Ok((bound, h))
    }

    fn group_by_muc(&self, user: &Uuid, local: &str) -> Option<ChatGroup> {
        self.msgs.groups_of(user).ok()?.into_iter().find(|g| muc_name(&g.name) == local)
    }

    fn stream_header(&self, id: &str, features: &str) -> String {
        format!(
            "<?xml version='1.0'?><stream:stream from='{}' id='{id}' xmlns='jabber:client' xmlns:stream='{NS_STREAM}' version='1.0'><stream:features>{features}</stream:features>",
            escape(&self.domain)
        )
    }

    fn serve(&self, mut conn: TcpStream, shutdown: &Shutdown) {
        let _ = conn.set_nonblocking(false);
        let _ = conn.set_read_timeout(Some(Duration::from_millis(250)));
        let Ok(w) = conn.try_clone() else { return };
        let out = Arc::new(Mutex::new(w));
        let send = |s: &str| utils::lock(&out).write_all(s.as_bytes()).is_ok();
        let mut buf = String::new();
        let mut raw = Vec::new();
        let mut authed: Option<(Uuid, String)> = None;
        let mut jid: Option<String> = None;
        let sid = utils::text::to_hex(&utils::random_bytes(8));
        loop {
            if shutdown.is_triggered() {
                break;
            }
            let mut chunk = [0u8; 4096];
            match conn.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    raw.extend_from_slice(&chunk[..n]);
                    // keep incomplete UTF-8 sequences for the next read
                    match std::str::from_utf8(&raw) {
                        Ok(s) => {
                            buf.push_str(s);
                            raw.clear();
                        }
                        Err(e) => {
                            let good = e.valid_up_to();
                            buf.push_str(std::str::from_utf8(&raw[..good]).unwrap());
                            raw.drain(..good);
                            if raw.len() > 3 {
                                break;
                            }
                        }
                    }
                }
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
            loop {
                let item = match next_item(&mut buf) {
                    Ok(Some(i)) => i,
                    Ok(None) => break,
                    Err(_) => {
                        let _ = send("<stream:error><not-well-formed xmlns='urn:ietf:params:xml:ns:xmpp-streams'/></stream:error></stream:stream>");
                        self.leave(&jid);
                        return;
                    }
                };
                match item {
                    Item::StreamEnd => {
                        let _ = send("</stream:stream>");
                        self.leave(&jid);
                        return;
                    }
                    Item::StreamStart(_) => {
                        let features = match (&authed, &jid) {
                            (None, _) => format!("<mechanisms xmlns='{NS_SASL}'><mechanism>PLAIN</mechanism></mechanisms>"),
                            (Some(_), _) => format!("<bind xmlns='{NS_BIND}'/><session xmlns='{NS_SESSION}'><optional/></session>"),
                        };
                        if !send(&self.stream_header(&sid, &features)) {
                            return;
                        }
                    }
                    Item::Stanza(el) => {
                        if !self.stanza(&el, &out, &mut authed, &mut jid) {
                            let _ = send("</stream:stream>");
                            self.leave(&jid);
                            return;
                        }
                    }
                }
            }
        }
        self.leave(&jid);
    }

    fn leave(&self, jid: &Option<String>) {
        if let Some(j) = jid {
            utils::lock(&self.sessions).retain(|s| &s.jid != j);
        }
    }

    /// Handle one stanza; `false` closes the stream.
    fn stanza(&self, el: &Element, out: &Arc<Mutex<TcpStream>>, authed: &mut Option<(Uuid, String)>, jid: &mut Option<String>) -> bool {
        let send = |s: String| utils::lock(out).write_all(s.as_bytes()).is_ok();
        if authed.is_none() {
            return match el.name.as_str() {
                "auth" if el.attr("mechanism") == Some("PLAIN") => {
                    let creds = base64_decode(el.text.trim()).unwrap_or_default();
                    let mut parts = creds.split(|b| *b == 0);
                    let (_authzid, user, pass) = (parts.next(), parts.next(), parts.next());
                    let ok = match (user, pass) {
                        (Some(u), Some(p)) => self.users.authenticate(&String::from_utf8_lossy(u), &String::from_utf8_lossy(p)).ok(),
                        _ => None,
                    };
                    match ok {
                        Some(u) => {
                            *authed = Some((u.id, u.username));
                            send(format!("<success xmlns='{NS_SASL}'/>"))
                        }
                        None => {
                            send(format!("<failure xmlns='{NS_SASL}'><not-authorized/></failure>"));
                            false
                        }
                    }
                }
                _ => {
                    send(format!("<failure xmlns='{NS_SASL}'><invalid-mechanism/></failure>"));
                    false
                }
            };
        }
        let (uid, uname) = authed.clone().unwrap();
        let id = escape(el.attr("id").unwrap_or(""));
        match el.name.as_str() {
            "iq" => {
                let typ = el.attr("type").unwrap_or("");
                if let Some(b) = el.child("bind").filter(|_| typ == "set") {
                    let res = b.child("resource").map(|r| r.text.trim().to_string()).filter(|r| !r.is_empty()).unwrap_or_else(|| format!("tunic-{}", &utils::text::to_hex(&utils::random_bytes(3))));
                    let full = format!("{}@{}/{}", uname, self.domain, res.replace('/', "_"));
                    utils::lock(&self.sessions).push(Session { user: uid, jid: full.clone(), out: out.clone() });
                    *jid = Some(full.clone());
                    send(format!("<iq type='result' id='{id}'><bind xmlns='{NS_BIND}'><jid>{}</jid></bind></iq>", escape(&full)))
                } else if el.child("session").is_some() {
                    send(format!("<iq type='result' id='{id}'/>"))
                } else if el.child("ping").is_some() {
                    send(format!("<iq type='result' id='{id}'/>"))
                } else if typ == "get" || typ == "set" {
                    send(format!("<iq type='error' id='{id}'><error type='cancel'><service-unavailable xmlns='urn:ietf:params:xml:ns:xmpp-stanzas'/></error></iq>"))
                } else {
                    true
                }
            }
            "presence" => true,
            "message" => {
                let to = el.attr("to").unwrap_or("");
                let body = el.child("body").map(|b| b.text.clone()).unwrap_or_default();
                if body.trim().is_empty() {
                    return true;
                }
                let (local, host) = to.split('@').next().zip(to.split('@').nth(1)).map(|(l, h)| (l.to_string(), h.split('/').next().unwrap_or("").to_string())).unwrap_or_default();
                let reject = |cond: &str| send(format!("<message type='error' id='{id}' to='{}'><error type='cancel'><{cond} xmlns='urn:ietf:params:xml:ns:xmpp-stanzas'/></error></message>", escape(to)));
                if host != format!("muc.{}", self.domain) {
                    // only group chats are bridged; one to one chat stays inside tunic's own ui
                    return reject("feature-not-implemented");
                }
                match self.group_by_muc(&uid, &local) {
                    Some(g) => match self.msgs.post(&uid, &uname, &g.id, &body) {
                        Ok(_) => true,
                        Err(_) => reject("not-acceptable"),
                    },
                    None => reject("item-not-found"),
                }
            }
            _ => true,
        }
    }
}
