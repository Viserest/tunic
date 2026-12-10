use std::net::SocketAddr;

use database::{ContextDb, Record, Uuid};
use element::{Page, button, field, area, form, heading, link, table, text};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, acting_user, owned_crud};
use utils::{Context, Setting, json_obj};

use crate::mime::{Parsed, split_addresses};
use crate::server::{MailServer, Protocol};
use crate::{Email, FOLDERS, Mail};

/// Where the mail servers listen (for tests, the dashboard and clients on the same machine).
#[derive(Clone, Copy, Debug, Default)]
pub struct EmailAddrs {
    pub smtp: Option<SocketAddr>,
    pub imap: Option<SocketAddr>,
    pub pop3: Option<SocketAddr>,
}

pub trait ContextEmail {
    fn email(&self, who: &str) -> Result<Mail, String>;
}
impl ContextEmail for Context {
    fn email(&self, who: &str) -> Result<Mail, String> {
        self.get::<Mail>().ok_or_else(|| format!("`{who}` needs the `email` feature"))
    }
}

pub struct EmailFeature;

impl FeatureTrait for EmailFeature {
    fn name(&self) -> &str {
        "email"
    }
    fn description(&self) -> &str {
        "mailboxes with threads; SMTP, IMAP and POP3 servers"
    }
    fn default_enabled(&self) -> bool {
        false
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("email.scope", Some("email"), "database scope this feature stores its data in"),
            Setting::str("email.domain", Some("localhost"), "domain of the local mailboxes (`<username>@<domain>`)"),
            Setting::str("email.relay", None, "smarthost `host:port` for mail to other domains (none: local mail only)"),
            Setting::str("email.bind", Some("127.0.0.1"), "address the mail servers listen on"),
            Setting::int("email.smtp-port", None, "SMTP port (off without it)"),
            Setting::int("email.imap-port", None, "IMAP port (off without it)"),
            Setting::int("email.pop3-port", None, "POP3 port (off without it)"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        let users = ctx.users("email")?;
        let domain = ctx.config.str("email.domain").unwrap_or_else(|| "localhost".into());
        let mail = Mail::new(ctx.scope("email", "email")?, users, &domain, ctx.config.str("email.relay")).map_err(|e| e.to_string())?;
        let bind = ctx.config.str("email.bind").unwrap_or_else(|| "127.0.0.1".into());
        let mut addrs = EmailAddrs::default();
        for (key, proto) in [("email.smtp-port", Protocol::Smtp), ("email.imap-port", Protocol::Imap), ("email.pop3-port", Protocol::Pop3)] {
            let Some(port) = ctx.config.int(key) else { continue };
            let addr = format!("{bind}:{port}");
            let s = MailServer::start(mail.clone(), proto, &addr, &ctx.shutdown).map_err(|e| format!("{key} on {addr}: {e}"))?;
            match proto {
                Protocol::Smtp => addrs.smtp = Some(s.addr),
                Protocol::Imap => addrs.imap = Some(s.addr),
                Protocol::Pop3 => addrs.pop3 = Some(s.addr),
            }
            ctx.spawn(std::thread::spawn(move || s.join()));
        }
        ctx.provide(addrs);
        ctx.provide(mail);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        match (ctx.get::<Mail>(), ctx.get::<Users>()) {
            (Some(m), Some(u)) => ui(m, u),
            _ => Router::new(),
        }
    }
    fn api(&self, ctx: &Context) -> Router {
        match (ctx.get::<Mail>(), ctx.get::<Users>()) {
            (Some(m), Some(u)) => api(m, u),
            _ => Router::new(),
        }
    }
}

fn folder_of(req: &Request) -> &'static str {
    let f = req.query_param("folder").unwrap_or("inbox");
    FOLDERS.iter().copied().find(|x| *x == f).unwrap_or("inbox")
}

fn summary(e: &Email) -> database::Value {
    // bodies are only in `read`
    json_obj! {"id" => e.id, "uid" => e.uid, "folder" => e.folder.clone(), "from" => e.from.clone(), "to" => e.to.clone(), "subject" => e.subject.clone(), "thread" => e.thread.clone(), "date" => e.date, "seen" => e.seen, "attachments" => e.attachments.clone()}
}

/// Pages: folder list, threads, one message, compose. Mounted at `/email`.
pub fn ui(mail: Mail, users: Users) -> Router {
    let (m, u) = (mail.clone(), users.clone());
    let index = move |req: &Request| {
        let owner = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let folder = folder_of(req);
        let mut p = Page::new("Email").add(heading(1, format!("Email: {}", m.address_of(&u.get(&owner).map(|x| x.username).unwrap_or_default()))));
        for f in FOLDERS {
            let n = m.folder(&owner, f).iter().filter(|e| !e.seen).count();
            p = p.add(link(format!("/email?folder={f}"), format!("{f} ({n} unread)")));
        }
        p = p.add(link("/email/compose", "Compose"));
        let threads = m.threads(&owner, folder);
        let rows: Vec<Vec<String>> = threads
            .iter()
            .map(|t| {
                let last = t.messages.last().unwrap();
                vec![if t.subject.is_empty() { "(no subject)".into() } else { t.subject.clone() }, last.from.clone(), t.messages.len().to_string(), utils::unix_to_date(last.date)]
            })
            .collect();
        p = p.add(heading(2, folder)).add(table(["Subject", "Last from", "Messages", "Date"], rows));
        for t in &threads {
            p = p.add(link(format!("/email/thread?folder={folder}&id={}", escape(&t.id)), format!("Open: {}", if t.subject.is_empty() { "(no subject)" } else { &t.subject })));
        }
        Response::page(req, &p)
    };
    let (m, u) = (mail.clone(), users.clone());
    let thread = move |req: &Request| {
        let owner = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let id = req.query_param("id").unwrap_or("");
        let Some(t) = m.threads(&owner, folder_of(req)).into_iter().find(|t| t.id == id) else { return Response::error(404, "Nothing found") };
        let mut p = Page::new(&t.subject).add(heading(1, t.subject.clone()));
        for e in &t.messages {
            m.set_seen(&owner, &e.id, true).ok();
            p = p
                .add(heading(3, format!("{} - {}", e.from, utils::unix_to_date(e.date))))
                .add(text(format!("To: {}", e.to.join(", "))))
                .add(text(e.text.clone()));
            if !e.attachments.is_empty() {
                p = p.add(text(format!("Attachments: {}", e.attachments.join(", "))));
            }
            p = p.add(link(format!("/email/compose?reply={}", e.id), "Reply"));
            p = p.add(form("/email/trash", [element::field("", "id", e.id.to_string()), button("Move to trash")]));
        }
        Response::page(req, &p)
    };
    let (m, u) = (mail.clone(), users.clone());
    let compose = move |req: &Request| {
        let owner = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let (mut to, mut subject, mut body, mut irt) = (String::new(), String::new(), String::new(), String::new());
        if let Some(src) = req.query_param("reply").and_then(Uuid::parse).and_then(|id| m.get(&owner, &id)) {
            to = src.reply_to.first().cloned().unwrap_or(src.from.clone());
            subject = if src.subject.to_ascii_lowercase().starts_with("re:") { src.subject.clone() } else { format!("Re: {}", src.subject) };
            body = src.text.lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n");
            irt = src.id.to_string();
        }
        let p = Page::new("Compose").add(heading(1, "Compose")).add(form(
            "/email/send",
            [field("To (comma separated)", "to", to), field("Cc", "cc", ""), field("Bcc", "bcc", ""), field("Subject", "subject", subject), area("Message", "text", body), field("In reply to", "reply", irt), button("Send")],
        ));
        Response::page(req, &p)
    };
    let (m, u) = (mail.clone(), users.clone());
    let send = move |req: &Request| {
        let owner = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let f = req.form();
        let get = |k: &str| f.iter().find(|(n, _)| n == k).map(|x| x.1.clone()).unwrap_or_default();
        let mut p = Parsed { to: split_addresses(&get("to")), cc: split_addresses(&get("cc")), bcc: split_addresses(&get("bcc")), subject: get("subject"), text: get("text"), ..Default::default() };
        if let Some(src) = Uuid::parse(&get("reply")).and_then(|id| m.get(&owner, &id)) {
            p.in_reply_to = src.message_id.clone();
            p.references = src.references.iter().cloned().chain([src.message_id.clone()]).collect();
        }
        let Some(user) = u.get(&owner) else { return Response::unauthorized() };
        match m.send(&user, p) {
            Ok(_) => Response::redirect("/email?folder=sent"),
            Err(e) => Response::bad_request(&e),
        }
    };
    let (m, u) = (mail.clone(), users.clone());
    let trash = move |req: &Request| {
        let owner = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let id = req.form().iter().find(|(k, _)| k == "id").and_then(|x| Uuid::parse(&x.1));
        match id.map(|id| m.move_to(&owner, &id, "trash")) {
            Some(Ok(())) => Response::redirect("/email"),
            _ => Response::not_found(),
        }
    };
    Router::new()
        .get("/", index)
        .tag("email/authed")
        .get("/thread", thread)
        .tag("email/authed")
        .get("/compose", compose)
        .tag("email/authed")
        .post("/send", send)
        .tag("email/authed")
        .post("/trash", trash)
        .tag("email/authed")
}

fn escape(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// json: `list`, `threads`, `read`, `send`, `move`, `flag`, `delete` and crud on the table.
/// Mounted at `/email`.
pub fn api(mail: Mail, users: Users) -> Router {
    macro_rules! me {
        ($u:expr, $req:expr) => {
            match acting_user(&$u, $req) {
                Ok(o) => o,
                Err(r) => return r,
            }
        };
    }
    let (m, u) = (mail.clone(), users.clone());
    let list = move |req: &Request| {
        let owner = me!(u, req);
        let v: Vec<_> = m.folder(&owner, folder_of(req)).iter().map(summary).collect();
        Response::json(&json_obj! {"emails" => v})
    };
    let (m, u) = (mail.clone(), users.clone());
    let threads = move |req: &Request| {
        let owner = me!(u, req);
        let v: Vec<_> = m.threads(&owner, folder_of(req)).iter().map(|t| json_obj! {"id" => t.id.clone(), "subject" => t.subject.clone(), "count" => t.messages.len() as u64, "emails" => t.messages.iter().map(summary).collect::<Vec<_>>()}).collect();
        Response::json(&json_obj! {"threads" => v})
    };
    let (m, u) = (mail.clone(), users.clone());
    let read = move |req: &Request| {
        let owner = me!(u, req);
        match req.query_param("id").and_then(Uuid::parse).and_then(|id| m.get(&owner, &id)) {
            Some(e) => Response::json(&e.public_value()),
            None => Response::not_found(),
        }
    };
    let (m, u) = (mail.clone(), users.clone());
    let send = move |req: &Request| {
        let owner = me!(u, req);
        let Ok(b) = req.json() else { return Response::bad_request("expected a json body") };
        let list = |k: &str| -> Vec<String> {
            match b.get(k) {
                Some(v) => v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).or_else(|| v.as_str().map(split_addresses)).unwrap_or_default(),
                None => vec![],
            }
        };
        let s = |k: &str| b.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let mut p = Parsed { to: list("to"), cc: list("cc"), bcc: list("bcc"), reply_to: list("reply_to"), subject: s("subject"), text: s("text"), html: s("html"), forwards: list("forwards"), ..Default::default() };
        if let Some(src) = Uuid::parse(&s("in_reply_to")).and_then(|id| m.get(&owner, &id)) {
            p.in_reply_to = src.message_id.clone();
            p.references = src.references.iter().cloned().chain([src.message_id.clone()]).collect();
        }
        let Some(user) = u.get(&owner) else { return Response::unauthorized() };
        match m.send(&user, p) {
            Ok(e) => Response::json(&summary(&e)),
            Err(e) => Response::bad_request(&e),
        }
    };
    let (m, u) = (mail.clone(), users.clone());
    let mv = move |req: &Request| {
        let owner = me!(u, req);
        let Ok(b) = req.json() else { return Response::bad_request("expected a json body") };
        let (Some(id), Some(f)) = (b.get("id").and_then(|v| v.as_str()).and_then(Uuid::parse), b.get("folder").and_then(|v| v.as_str())) else { return Response::bad_request("`id` and `folder` are required") };
        match m.move_to(&owner, &id, f) {
            Ok(()) => Response::json(&json_obj! {"msg" => "ok"}),
            Err(e) if e == "Nothing found" => Response::not_found(),
            Err(e) => Response::bad_request(&e),
        }
    };
    let (m, u) = (mail.clone(), users.clone());
    let flag = move |req: &Request| {
        let owner = me!(u, req);
        let Ok(b) = req.json() else { return Response::bad_request("expected a json body") };
        let Some(id) = b.get("id").and_then(|v| v.as_str()).and_then(Uuid::parse) else { return Response::bad_request("`id` is required") };
        match m.set_seen(&owner, &id, b.get("seen").and_then(|v| v.as_bool()).unwrap_or(true)) {
            Ok(()) => Response::json(&json_obj! {"msg" => "ok"}),
            Err(_) => Response::not_found(),
        }
    };
    let (m, u) = (mail.clone(), users.clone());
    // trash first, gone for good when it is already in the trash
    let delete = move |req: &Request| {
        let owner = me!(u, req);
        let id = req.json().ok().and_then(|b| b.get("id").and_then(|v| v.as_str()).and_then(Uuid::parse)).or_else(|| req.query_param("id").and_then(Uuid::parse));
        let Some(e) = id.and_then(|id| m.get(&owner, &id)) else { return Response::not_found() };
        if e.folder == "trash" {
            m.purge(&owner, &e.id);
        } else {
            m.move_to(&owner, &e.id, "trash").ok();
        }
        Response::json(&json_obj! {"msg" => "ok"})
    };
    Router::new()
        .get("/list", list)
        .tag("email/apis")
        .get("/threads", threads)
        .tag("email/apis")
        .get("/read", read)
        .tag("email/apis")
        .post("/send", send)
        .tag("email/apis")
        .post("/move", mv)
        .tag("email/apis")
        .post("/flag", flag)
        .tag("email/apis")
        .post("/delete", delete)
        .tag("email/apis")
        .merge(owned_crud(users, mail.emails).tagged("email/apis"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::setup;
    use utils::json;

    fn login(m: &Mail, who: &str, pw: &str) -> String {
        let (_, sess) = m.users.login(who, pw).unwrap();
        format!("session_id={}", sess.id)
    }

    #[test]
    fn api_send_read_thread_delete() {
        let m = setup();
        let r = api(m.clone(), m.users.clone());
        let a = login(&m, "alice", "alice password");
        let b = login(&m, "bob", "bob password");
        assert_eq!(r.handle(Request::get("/list")).status, 401);
        let body = r#"{"to":["bob@example.test"],"subject":"hello","text":"first"}"#;
        let res = r.handle(Request::post("/send", body).with_header("cookie", &a));
        assert_eq!(res.status, 200, "{}", String::from_utf8_lossy(&res.body));
        let sent = json::parse(&String::from_utf8_lossy(&res.body)).unwrap();
        // bob lists, reads, answers with in_reply_to
        let l = r.handle(Request::get("/list").with_header("cookie", &b));
        let l = json::parse(&String::from_utf8_lossy(&l.body)).unwrap();
        let id = l.get("emails").unwrap().as_array().unwrap()[0].get("id").unwrap().as_str().unwrap().to_string();
        let read = r.handle(Request::get(&format!("/read?id={id}")).with_header("cookie", &b));
        assert!(String::from_utf8_lossy(&read.body).contains("first"));
        assert_eq!(r.handle(Request::get(&format!("/read?id={id}")).with_header("cookie", &a)).status, 404, "not alice's copy");
        let reply = format!(r#"{{"to":"alice@example.test","subject":"Re: hello","text":"second","in_reply_to":"{id}"}}"#);
        assert_eq!(r.handle(Request::post("/send", reply.as_str()).with_header("cookie", &b)).status, 200);
        let t = r.handle(Request::get("/threads").with_header("cookie", &a));
        let t = json::parse(&String::from_utf8_lossy(&t.body)).unwrap();
        assert_eq!(t.get("threads").unwrap().as_array().unwrap().len(), 1);
        let _ = sent;
        // delete twice: trash, then gone
        let del = format!(r#"{{"id":"{id}"}}"#);
        assert_eq!(r.handle(Request::post("/delete", del.as_str()).with_header("cookie", &b)).status, 200);
        assert_eq!(m.folder(&m.users.find_by_name("bob").unwrap().id, "trash").len(), 1);
        assert_eq!(r.handle(Request::post("/delete", del.as_str()).with_header("cookie", &b)).status, 200);
        assert_eq!(r.handle(Request::post("/delete", del.as_str()).with_header("cookie", &b)).status, 404);
        assert_eq!(r.handle(Request::post("/send", "{}").with_header("cookie", &a)).status, 400);
    }

    #[test]
    fn pages_render() {
        let m = setup();
        let r = ui(m.clone(), m.users.clone());
        let a = login(&m, "alice", "alice password");
        let p = Parsed { to: vec!["alice@example.test".into()], subject: "<b>x</b>".into(), text: "body".into(), ..Default::default() };
        let bob = m.users.find_by_name("bob").unwrap();
        m.send(&bob, p).unwrap();
        let res = r.handle(Request::get("/").with_header("cookie", &a));
        let html = String::from_utf8_lossy(&res.body).into_owned();
        assert!(res.status == 200 && html.contains("&lt;b&gt;x&lt;/b&gt;") && !html.contains("<b>x</b>"), "{html}");
        assert_eq!(r.handle(Request::get("/compose")).status, 401);
    }
}
