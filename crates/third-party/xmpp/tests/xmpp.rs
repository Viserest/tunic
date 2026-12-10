use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use database::Database;
use messaging::Messages;
use user::{Users, UsersConfig};
use utils::Shutdown;
use xmpp::XmppServer;

fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        o.push(T[(n >> 18) as usize & 63] as char);
        o.push(T[(n >> 12) as usize & 63] as char);
        o.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        o.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    o
}

struct Client(TcpStream, String);

impl Client {
    fn connect(addr: std::net::SocketAddr) -> Client {
        let s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        Client(s, String::new())
    }
    fn send(&mut self, s: &str) {
        self.0.write_all(s.as_bytes()).unwrap();
    }
    /// Read until `needle` shows up in what the server sent since the last match.
    fn expect(&mut self, needle: &str) -> String {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(i) = self.1.find(needle) {
                let got = self.1[..i + needle.len()].to_string();
                self.1.drain(..i + needle.len());
                return got;
            }
            assert!(Instant::now() < end, "timed out waiting for {needle:?}; got {:?}", self.1);
            let mut b = [0u8; 4096];
            if let Ok(n) = self.0.read(&mut b) {
                self.1.push_str(&String::from_utf8_lossy(&b[..n]));
            }
        }
    }
    fn login(&mut self, user: &str, pass: &str, resource: &str) {
        let open = "<?xml version='1.0'?><stream:stream to='test.local' xmlns='jabber:client' xmlns:stream='http://etherx.jabber.org/streams' version='1.0'>";
        self.send(open);
        self.expect("<mechanism>PLAIN</mechanism>");
        let plain = b64(format!("\0{user}\0{pass}").as_bytes());
        self.send(&format!("<auth xmlns='urn:ietf:params:xml:ns:xmpp-sasl' mechanism='PLAIN'>{plain}</auth>"));
        self.expect("<success");
        self.send(open);
        self.expect("<bind xmlns=");
        self.send(&format!("<iq type='set' id='b1'><bind xmlns='urn:ietf:params:xml:ns:xmpp-bind'><resource>{resource}</resource></bind></iq>"));
        let r = self.expect("</iq>");
        assert!(r.contains(&format!("<jid>{user}@test.local/{resource}</jid>")), "{r}");
    }
}

fn setup() -> (std::net::SocketAddr, Messages, Users, Shutdown) {
    let db = Database::memory();
    let users = Users::with_config(db.scope("u").unwrap(), UsersConfig { password_iterations: 20, ..Default::default() }).unwrap();
    users.create_user("alice", "alice password", false).unwrap();
    users.create_user("bob", "bob password", false).unwrap();
    let msgs = Messages::new(db.scope("m").unwrap()).unwrap();
    let sd = Shutdown::new();
    let srv = XmppServer::new(users.clone(), msgs.clone(), "test.local");
    let (addr, _h) = srv.start("127.0.0.1:0", &sd).unwrap();
    (addr, msgs, users, sd)
}

#[test]
fn wrong_password_is_refused() {
    let (addr, _, _, sd) = setup();
    let mut c = Client::connect(addr);
    c.send("<stream:stream to='test.local' xmlns='jabber:client' xmlns:stream='http://etherx.jabber.org/streams' version='1.0'>");
    c.expect("<mechanism>PLAIN</mechanism>");
    c.send(&format!("<auth xmlns='urn:ietf:params:xml:ns:xmpp-sasl' mechanism='PLAIN'>{}</auth>", b64(b"\0alice\0wrong")));
    c.expect("<not-authorized/>");
    sd.trigger();
}

#[test]
fn groupchat_both_ways() {
    let (addr, msgs, users, sd) = setup();
    let alice = users.find_by_name("alice").unwrap();
    let bob = users.find_by_name("bob").unwrap();
    let g = msgs.create_group(alice.id, "Team Chat").unwrap();
    msgs.add_member(&alice.id, &g.id, bob.id).unwrap();

    let mut a = Client::connect(addr);
    a.login("alice", "alice password", "phone");
    let mut b = Client::connect(addr);
    b.login("bob", "bob password", "laptop");

    // xmpp -> tunic, and the reflection reaches both members
    a.send("<message to='team-chat@muc.test.local' type='groupchat'><body>hello &amp; welcome</body></message>");
    let got = b.expect("</message>");
    assert!(got.contains("from='team-chat@muc.test.local/alice'") && got.contains("hello &amp; welcome"), "{got}");
    a.expect("hello &amp; welcome");
    let h = msgs.history(&bob.id, &g.id, 0, 10).unwrap();
    assert_eq!((h.len(), h[0].body.as_str()), (1, "hello & welcome"));

    // tunic -> xmpp (posted from the web side)
    msgs.post(&bob.id, "bob", &g.id, "from the web").unwrap();
    a.expect("from the web");

    // unknown rooms and non-muc targets are answered with errors
    a.send("<message to='nothing@muc.test.local' id='m9' type='groupchat'><body>x</body></message>");
    a.expect("<item-not-found");
    a.send("<message to='bob@test.local' id='m10' type='chat'><body>x</body></message>");
    a.expect("<feature-not-implemented");

    // ping and unknown iq
    a.send("<iq type='get' id='p1'><ping xmlns='urn:xmpp:ping'/></iq>");
    a.expect("<iq type='result' id='p1'/>");
    a.send("<iq type='get' id='q1'><query xmlns='jabber:iq:roster'/></iq>");
    a.expect("<service-unavailable");
    sd.trigger();
}
