//! SMTP (receive + submission), POP3 and an IMAP4rev1 subset over plain TCP. Put TLS in front
//! (stunnel, the tor/vpn features) when exposing them: credentials travel in clear text.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::thread::JoinHandle;
use std::time::Duration;

use database::Uuid;
use utils::Shutdown;

use crate::mime::{b64_decode, parse, render_email, render};
use crate::{Email, Mail, bare_address};

const MAX_LINE: u64 = 65_536;
const MAX_MESSAGE: usize = 10 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Protocol {
    Smtp,
    Pop3,
    Imap,
}

pub struct MailServer {
    pub addr: SocketAddr,
    handle: JoinHandle<()>,
}

impl MailServer {
    pub fn start(mail: Mail, proto: Protocol, addr: &str, shutdown: &Shutdown) -> std::io::Result<MailServer> {
        let l = TcpListener::bind(addr)?;
        l.set_nonblocking(true)?;
        let addr = l.local_addr()?;
        let sd = shutdown.clone();
        let handle = std::thread::spawn(move || {
            while !sd.is_triggered() {
                match l.accept() {
                    Ok((s, _)) => {
                        let m = mail.clone();
                        let _ = std::thread::Builder::new().spawn(move || {
                            s.set_nonblocking(false).ok();
                            s.set_read_timeout(Some(Duration::from_secs(300))).ok();
                            let _ = match proto {
                                Protocol::Smtp => smtp(s, &m),
                                Protocol::Pop3 => pop3(s, &m),
                                Protocol::Imap => imap(s, &m),
                            };
                        });
                    }
                    Err(_) => {
                        sd.sleep(Duration::from_millis(25));
                    }
                }
            }
        });
        Ok(MailServer { addr, handle })
    }
    pub fn join(self) {
        let _ = self.handle.join();
    }
}

type R = BufReader<TcpStream>;

/// One CRLF line without its terminator; `None` at EOF or when the line is absurdly long.
fn line(r: &mut R) -> Option<String> {
    let mut s = String::new();
    let n = r.by_ref().take(MAX_LINE).read_line(&mut s).ok()?;
    if n == 0 || (n as u64 == MAX_LINE && !s.ends_with('\n')) {
        return None;
    }
    Some(s.trim_end_matches(['\r', '\n']).to_string())
}

fn send(w: &mut TcpStream, s: &str) -> std::io::Result<()> {
    w.write_all(s.as_bytes())?;
    w.write_all(b"\r\n")
}

fn split_cmd(l: &str) -> (String, &str) {
    let (c, rest) = l.split_once(' ').unwrap_or((l, ""));
    (c.to_ascii_uppercase(), rest.trim())
}

// ------------------------------------------------------------------ SMTP

fn path_arg(rest: &str, key: &str) -> Option<String> {
    let r = rest.trim();
    let r = r.get(..key.len()).filter(|k| k.eq_ignore_ascii_case(key)).map(|_| r[key.len()..].trim_start())?;
    let r = r.trim_start_matches(':').trim_start();
    let r = r.split_whitespace().next().unwrap_or("");
    Some(r.trim_start_matches('<').trim_end_matches('>').to_string())
}

fn plain_login(mail: &Mail, b64: &str) -> Option<user::User> {
    let raw = b64_decode(b64);
    let mut parts = raw.split(|b| *b == 0);
    let (_authz, name, pass) = (parts.next()?, parts.next()?, parts.next()?);
    let (name, pass) = (String::from_utf8_lossy(name).into_owned(), String::from_utf8_lossy(pass).into_owned());
    // `alice@domain` and `alice` both work
    let name = name.split_once('@').filter(|(_, d)| d.eq_ignore_ascii_case(&mail.domain)).map(|x| x.0.to_string()).unwrap_or(name);
    mail.users.authenticate(&name, &pass).ok()
}

fn smtp(s: TcpStream, mail: &Mail) -> std::io::Result<()> {
    let mut w = s.try_clone()?;
    let mut r = BufReader::new(s);
    send(&mut w, &format!("220 {} tunic ESMTP", mail.domain))?;
    let (mut auth, mut from, mut rcpt): (Option<user::User>, Option<String>, Vec<String>) = (None, None, vec![]);
    while let Some(l) = line(&mut r) {
        let (cmd, rest) = split_cmd(&l);
        match cmd.as_str() {
            "EHLO" => send(&mut w, &format!("250-{}\r\n250-SIZE {MAX_MESSAGE}\r\n250 AUTH PLAIN", mail.domain))?,
            "HELO" => send(&mut w, &format!("250 {}", mail.domain))?,
            "AUTH" => {
                let (mech, init) = rest.split_once(' ').unwrap_or((rest, ""));
                if !mech.eq_ignore_ascii_case("plain") {
                    send(&mut w, "504 only PLAIN")?;
                    continue;
                }
                let cred = if init.is_empty() {
                    send(&mut w, "334 ")?;
                    line(&mut r).unwrap_or_default()
                } else {
                    init.to_string()
                };
                match plain_login(mail, &cred) {
                    Some(u) => {
                        auth = Some(u);
                        send(&mut w, "235 authenticated")?
                    }
                    None => send(&mut w, "535 authentication failed")?,
                }
            }
            "MAIL" => {
                let Some(f) = path_arg(rest, "FROM") else { send(&mut w, "501 syntax: MAIL FROM:<address>")?; continue };
                if let Some(u) = &auth {
                    if bare_address(&f) != mail.address_of(&u.username) {
                        send(&mut w, "553 you can only send as yourself")?;
                        continue;
                    }
                }
                from = Some(f);
                rcpt.clear();
                send(&mut w, "250 ok")?
            }
            "RCPT" => {
                let (Some(_), Some(t)) = (&from, path_arg(rest, "TO")) else { send(&mut w, "503 MAIL first")?; continue };
                let t = bare_address(&t);
                if !crate::valid_address(&t) {
                    send(&mut w, "501 bad address")?
                } else if mail.local_user(&t).is_some() {
                    rcpt.push(t);
                    send(&mut w, "250 ok")?
                } else if auth.is_some() && mail.relay.is_some() {
                    rcpt.push(t);
                    send(&mut w, "250 ok (relay)")?
                } else if auth.is_some() {
                    send(&mut w, "550 no relay configured")?
                } else {
                    send(&mut w, "550 relaying denied: authenticate first")?
                }
            }
            "DATA" => {
                if from.is_none() || rcpt.is_empty() {
                    send(&mut w, "503 MAIL and RCPT first")?;
                    continue;
                }
                send(&mut w, "354 end with <CRLF>.<CRLF>")?;
                let mut data = String::new();
                let mut too_big = false;
                loop {
                    let Some(l) = line(&mut r) else { return Ok(()) };
                    if l == "." {
                        break;
                    }
                    if data.len() + l.len() > MAX_MESSAGE {
                        too_big = true;
                        continue;
                    }
                    data.push_str(l.strip_prefix('.').filter(|_| l.starts_with("..")).unwrap_or(&l));
                    data.push_str("\r\n");
                }
                if too_big {
                    send(&mut w, "552 message too large")?;
                } else {
                    let mut p = parse(&data);
                    if p.from.is_empty() {
                        p.from = from.clone().unwrap_or_default();
                    }
                    if p.message_id.is_empty() {
                        p.message_id = format!("<{}@{}>", Uuid::new_v4(), mail.domain);
                    }
                    if p.date == 0 {
                        p.date = utils::unix_now();
                    }
                    if let Some(u) = &auth {
                        // submission: the visible From must be the account too
                        if bare_address(&p.from) != mail.address_of(&u.username) {
                            send(&mut w, "553 From header does not match the account")?;
                            from = None;
                            continue;
                        }
                    }
                    let res = mail.deliver_local(&rcpt, &p).and_then(|remote| {
                        if !remote.is_empty() {
                            let relay = mail.relay.as_ref().ok_or("no relay")?;
                            crate::mime::smtp_send(relay, &mail.domain, &bare_address(&p.from), &remote, &render(&p))?;
                        }
                        if let Some(u) = &auth {
                            mail.store(&u.id, "sent", &p, true)?;
                        }
                        Ok(())
                    });
                    match res {
                        Ok(()) => send(&mut w, "250 queued")?,
                        Err(e) => send(&mut w, &format!("451 {}", e.replace(['\r', '\n'], " ")))?,
                    }
                }
                from = None;
                rcpt.clear();
            }
            "RSET" => {
                from = None;
                rcpt.clear();
                send(&mut w, "250 ok")?
            }
            "NOOP" => send(&mut w, "250 ok")?,
            "QUIT" => return send(&mut w, "221 bye"),
            _ => send(&mut w, "502 command not implemented")?,
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ POP3

fn dot_stuff(s: &str) -> String {
    let mut o = String::new();
    for l in s.split("\r\n") {
        if l.starts_with('.') {
            o.push('.');
        }
        o.push_str(l);
        o.push_str("\r\n");
    }
    o.strip_suffix("\r\n").map(|x| x.to_string()).filter(|_| s.ends_with("\r\n")).unwrap_or(o)
}

fn pop3(s: TcpStream, mail: &Mail) -> std::io::Result<()> {
    let mut w = s.try_clone()?;
    let mut r = BufReader::new(s);
    send(&mut w, "+OK tunic pop3")?;
    let mut name: Option<String> = None;
    let mut me: Option<user::User> = None;
    let mut msgs: Vec<Email> = vec![];
    let mut gone: HashSet<usize> = HashSet::new();
    while let Some(l) = line(&mut r) {
        let (cmd, rest) = split_cmd(&l);
        let n = |rest: &str| rest.parse::<usize>().ok().filter(|n| *n >= 1 && *n <= msgs.len() && !gone.contains(&(n - 1)));
        match (cmd.as_str(), me.is_some()) {
            ("USER", false) => {
                name = Some(rest.split_once('@').filter(|(_, d)| d.eq_ignore_ascii_case(&mail.domain)).map(|x| x.0).unwrap_or(rest).to_string());
                send(&mut w, "+OK")?
            }
            ("PASS", false) => match name.as_deref().map(|u| mail.users.authenticate(u, rest)) {
                Some(Ok(u)) => {
                    msgs = mail.folder(&u.id, "inbox");
                    send(&mut w, &format!("+OK {} messages", msgs.len()))?;
                    me = Some(u);
                }
                _ => send(&mut w, "-ERR authentication failed")?,
            },
            ("QUIT", _) => {
                if let Some(u) = &me {
                    for i in &gone {
                        mail.purge(&u.id, &msgs[*i].id);
                    }
                }
                return send(&mut w, "+OK bye");
            }
            ("CAPA", _) => send(&mut w, "+OK\r\nUSER\r\nUIDL\r\n.")?,
            ("NOOP", _) => send(&mut w, "+OK")?,
            ("STAT", true) => {
                let live: Vec<_> = msgs.iter().enumerate().filter(|(i, _)| !gone.contains(i)).collect();
                send(&mut w, &format!("+OK {} {}", live.len(), live.iter().map(|(_, e)| render_email(e).len()).sum::<usize>()))?
            }
            ("LIST", true) | ("UIDL", true) => {
                let uidl = cmd == "UIDL";
                let item = |i: usize| if uidl { format!("{} {}", i + 1, msgs[i].id) } else { format!("{} {}", i + 1, render_email(&msgs[i]).len()) };
                if rest.is_empty() {
                    let mut o = String::from("+OK\r\n");
                    for i in (0..msgs.len()).filter(|i| !gone.contains(i)) {
                        o.push_str(&item(i));
                        o.push_str("\r\n");
                    }
                    o.push('.');
                    send(&mut w, &o)?
                } else {
                    match n(rest) {
                        Some(k) => send(&mut w, &format!("+OK {}", item(k - 1)))?,
                        None => send(&mut w, "-ERR no such message")?,
                    }
                }
            }
            ("RETR", true) => match n(rest) {
                Some(k) => {
                    let body = dot_stuff(&render_email(&msgs[k - 1]));
                    send(&mut w, &format!("+OK\r\n{}{}.", body, if body.ends_with("\r\n") { "" } else { "\r\n" }))?;
                    mail.set_seen(&me.as_ref().unwrap().id, &msgs[k - 1].id, true).ok();
                }
                None => send(&mut w, "-ERR no such message")?,
            },
            ("DELE", true) => match n(rest) {
                Some(k) => {
                    gone.insert(k - 1);
                    send(&mut w, "+OK deleted")?
                }
                None => send(&mut w, "-ERR no such message")?,
            },
            ("RSET", true) => {
                gone.clear();
                send(&mut w, "+OK")?
            }
            (_, false) if matches!(cmd.as_str(), "STAT" | "LIST" | "RETR" | "DELE" | "UIDL" | "RSET") => send(&mut w, "-ERR authenticate first")?,
            _ => send(&mut w, "-ERR unknown command")?,
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ IMAP

fn imap_folder(name: &str) -> Option<&'static str> {
    match name.trim_matches('"').to_ascii_lowercase().as_str() {
        "inbox" => Some("inbox"),
        "sent" => Some("sent"),
        "drafts" => Some("drafts"),
        "trash" => Some("trash"),
        _ => None,
    }
}

fn imap_name(f: &str) -> &'static str {
    match f {
        "inbox" => "INBOX",
        "sent" => "Sent",
        "drafts" => "Drafts",
        _ => "Trash",
    }
}

/// Words, quoted strings and `( ... )` groups.
fn tokens(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut depth, mut q) = (vec![], String::new(), 0, false);
    for c in s.chars() {
        match c {
            '"' if depth == 0 => q = !q,
            '(' if !q => {
                depth += 1;
                cur.push(c)
            }
            ')' if !q => {
                depth -= 1;
                cur.push(c)
            }
            ' ' if !q && depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `1:3,5,7:*` over `max` messages -> sorted indexes (1-based).
fn seq_set(s: &str, max: u64) -> Vec<u64> {
    let mut v = vec![];
    for part in s.split(',') {
        let num = |x: &str| if x == "*" { Some(max) } else { x.parse::<u64>().ok() };
        let (a, b) = match part.split_once(':') {
            Some((a, b)) => (num(a), num(b)),
            None => (num(part), num(part)),
        };
        if let (Some(a), Some(b)) = (a, b) {
            let (lo, hi) = (a.min(b), a.max(b).min(max.max(1_000_000)));
            v.extend((lo..=hi).take(100_000));
        }
    }
    v.sort_unstable();
    v.dedup();
    v
}

fn flags(e: &Email, deleted: bool) -> String {
    let mut f = vec![];
    if e.seen {
        f.push("\\Seen");
    }
    if deleted {
        f.push("\\Deleted");
    }
    format!("({})", f.join(" "))
}

fn imap(s: TcpStream, mail: &Mail) -> std::io::Result<()> {
    let mut w = s.try_clone()?;
    let mut r = BufReader::new(s);
    send(&mut w, "* OK tunic imap ready")?;
    let mut me: Option<user::User> = None;
    let mut sel: Option<&'static str> = None;
    let mut view: Vec<Email> = vec![];
    let mut deleted: HashSet<Uuid> = HashSet::new();
    while let Some(l) = line(&mut r) {
        let (tag, rest) = l.split_once(' ').unwrap_or((&l, ""));
        let (cmd, args) = split_cmd(rest);
        let (uid_mode, cmd, args) = if cmd == "UID" { let (c, a) = split_cmd(args); (true, c, a) } else { (false, cmd, args) };
        let a = tokens(args);
        macro_rules! done { ($s:expr) => { send(&mut w, &format!("{tag} {}", $s))? }; }
        match cmd.as_str() {
            "CAPABILITY" => {
                send(&mut w, "* CAPABILITY IMAP4rev1 AUTH=PLAIN")?;
                done!("OK done")
            }
            "NOOP" => done!("OK done"),
            "LOGOUT" => {
                send(&mut w, "* BYE")?;
                return send(&mut w, &format!("{tag} OK bye"));
            }
            "LOGIN" => {
                let name = a.first().map(|x| x.trim_matches('"')).unwrap_or("");
                let name = name.split_once('@').filter(|(_, d)| d.eq_ignore_ascii_case(&mail.domain)).map(|x| x.0).unwrap_or(name);
                match mail.users.authenticate(name, a.get(1).map(|x| x.trim_matches('"')).unwrap_or("")) {
                    Ok(u) => {
                        me = Some(u);
                        done!("OK logged in")
                    }
                    Err(_) => done!("NO authentication failed"),
                }
            }
            _ if me.is_none() => done!("NO log in first"),
            "LIST" | "LSUB" => {
                for f in crate::FOLDERS {
                    send(&mut w, &format!("* {cmd} () \"/\" {}", imap_name(f)))?;
                }
                done!("OK done")
            }
            "SELECT" | "EXAMINE" => match a.first().and_then(|n| imap_folder(n)) {
                Some(f) => {
                    let u = me.as_ref().unwrap();
                    view = mail.folder(&u.id, f);
                    deleted.clear();
                    sel = Some(f);
                    send(&mut w, &format!("* {} EXISTS\r\n* 0 RECENT\r\n* FLAGS (\\Seen \\Deleted)", view.len()))?;
                    send(&mut w, &format!("* OK [UIDVALIDITY 1]\r\n* OK [UIDNEXT {}]", view.iter().map(|e| e.uid).max().unwrap_or(0) + 1))?;
                    done!(format!("OK [{}] selected", if cmd == "SELECT" { "READ-WRITE" } else { "READ-ONLY" }))
                }
                None => done!("NO no such mailbox"),
            },
            "STATUS" => match a.first().and_then(|n| imap_folder(n)) {
                Some(f) => {
                    let v = mail.folder(&me.as_ref().unwrap().id, f);
                    send(&mut w, &format!("* STATUS {} (MESSAGES {} UNSEEN {})", imap_name(f), v.len(), v.iter().filter(|e| !e.seen).count()))?;
                    done!("OK done")
                }
                None => done!("NO no such mailbox"),
            },
            "FETCH" | "STORE" | "EXPUNGE" | "CLOSE" | "SEARCH" if sel.is_none() => done!("NO select a mailbox first"),
            "FETCH" => {
                let items: Vec<String> = a.get(1).map(|x| x.trim_matches(['(', ')']).split_whitespace().map(|s| s.to_ascii_uppercase()).collect()).unwrap_or_default();
                let u = me.as_ref().unwrap();
                let max = if uid_mode { view.iter().map(|e| e.uid).max().unwrap_or(0) } else { view.len() as u64 };
                for k in seq_set(a.first().map(|s| s.as_str()).unwrap_or(""), max) {
                    let idx = if uid_mode { view.iter().position(|e| e.uid == k) } else { (k as usize).checked_sub(1).filter(|i| *i < view.len()) };
                    let Some(i) = idx else { continue };
                    let e = view[i].clone();
                    let raw = render_email(&e);
                    let mut out: Vec<String> = vec![];
                    if uid_mode && !items.iter().any(|i| i == "UID") {
                        out.push(format!("UID {}", e.uid));
                    }
                    let mut literal: Option<&str> = None;
                    for it in &items {
                        match it.as_str() {
                            "UID" => out.push(format!("UID {}", e.uid)),
                            "FLAGS" => out.push(format!("FLAGS {}", flags(&e, deleted.contains(&e.id)))),
                            "RFC822.SIZE" => out.push(format!("RFC822.SIZE {}", raw.len())),
                            "INTERNALDATE" => out.push(format!("INTERNALDATE \"{}\"", crate::mime::format_date(e.date))),
                            "RFC822" | "BODY[]" => {
                                literal = Some(if it == "RFC822" { "RFC822" } else { "BODY[]" });
                                mail.set_seen(&u.id, &e.id, true).ok();
                                view[i].seen = true;
                            }
                            "BODY.PEEK[]" => literal = Some("BODY[]"),
                            "ALL" => out.extend([format!("FLAGS {}", flags(&e, false)), format!("RFC822.SIZE {}", raw.len())]),
                            _ => {}
                        }
                    }
                    let mut resp = format!("* {} FETCH ({}", i + 1, out.join(" "));
                    if let Some(name) = literal {
                        if !out.is_empty() {
                            resp.push(' ');
                        }
                        resp.push_str(&format!("{name} {{{}}}\r\n{raw}", raw.len()));
                    }
                    resp.push(')');
                    send(&mut w, &resp)?;
                }
                done!("OK fetch done")
            }
            "STORE" => {
                // STORE <set> [+-]FLAGS[.SILENT] (<flags>)
                let (mode, silent) = {
                    let m = a.get(1).map(|s| s.to_ascii_uppercase()).unwrap_or_default();
                    (m.chars().next().filter(|c| *c == '+' || *c == '-').unwrap_or('='), m.ends_with(".SILENT"))
                };
                let want = a.get(2).map(|s| s.to_ascii_lowercase()).unwrap_or_default();
                let u = me.as_ref().unwrap();
                let max = if uid_mode { view.iter().map(|e| e.uid).max().unwrap_or(0) } else { view.len() as u64 };
                for k in seq_set(a.first().map(|s| s.as_str()).unwrap_or(""), max) {
                    let idx = if uid_mode { view.iter().position(|e| e.uid == k) } else { (k as usize).checked_sub(1).filter(|i| *i < view.len()) };
                    let Some(i) = idx else { continue };
                    let id = view[i].id;
                    for (flag, name) in [("\\seen", 0), ("\\deleted", 1)] {
                        let has = want.contains(flag);
                        let set = match mode {
                            '+' if has => Some(true),
                            '-' if has => Some(false),
                            '=' => Some(has),
                            _ => None,
                        };
                        match (name, set) {
                            (0, Some(v)) => {
                                mail.set_seen(&u.id, &id, v).ok();
                                view[i].seen = v;
                            }
                            (1, Some(true)) => {
                                deleted.insert(id);
                            }
                            (1, Some(false)) => {
                                deleted.remove(&id);
                            }
                            _ => {}
                        }
                    }
                    if !silent {
                        send(&mut w, &format!("* {} FETCH (FLAGS {})", i + 1, flags(&view[i], deleted.contains(&id))))?;
                    }
                }
                done!("OK store done")
            }
            "EXPUNGE" | "CLOSE" => {
                let u = me.as_ref().unwrap();
                let in_trash = sel == Some("trash");
                let mut n = 0;
                let mut i = 0;
                while i < view.len() {
                    if deleted.contains(&view[i].id) {
                        let id = view[i].id;
                        if in_trash { mail.purge(&u.id, &id); } else { mail.move_to(&u.id, &id, "trash").ok(); }
                        view.remove(i);
                        deleted.remove(&id);
                        n += 1;
                        if cmd == "EXPUNGE" {
                            send(&mut w, &format!("* {} EXPUNGE", i + 1))?;
                        }
                    } else {
                        i += 1;
                    }
                }
                let _ = n;
                if cmd == "CLOSE" {
                    sel = None;
                    view.clear();
                }
                done!("OK done")
            }
            "SEARCH" => {
                let unseen = args.to_ascii_uppercase().contains("UNSEEN");
                let hits: Vec<String> = view.iter().enumerate().filter(|(_, e)| !unseen || !e.seen).map(|(i, e)| if uid_mode { e.uid } else { i as u64 + 1 }.to_string()).collect();
                send(&mut w, &format!("* SEARCH {}", hits.join(" ")).trim_end().to_string())?;
                done!("OK done")
            }
            _ => done!("BAD command not supported"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::setup;
    use std::io::{BufRead, Write};

    struct Client {
        r: BufReader<TcpStream>,
        w: TcpStream,
    }
    impl Client {
        fn new(addr: SocketAddr) -> Client {
            let s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            Client { w: s.try_clone().unwrap(), r: BufReader::new(s) }
        }
        fn line(&mut self) -> String {
            let mut s = String::new();
            self.r.read_line(&mut s).unwrap();
            s.trim_end().to_string()
        }
        /// send, then read until a line satisfies `end`
        fn cmd(&mut self, c: &str, end: impl Fn(&str) -> bool) -> Vec<String> {
            self.w.write_all(format!("{c}\r\n").as_bytes()).unwrap();
            self.until(end)
        }
        fn until(&mut self, end: impl Fn(&str) -> bool) -> Vec<String> {
            let mut v = vec![];
            loop {
                let l = self.line();
                let stop = end(&l);
                v.push(l);
                if stop {
                    return v;
                }
            }
        }
    }

    fn start(m: &Mail, p: Protocol, sd: &Shutdown) -> MailServer {
        MailServer::start(m.clone(), p, "127.0.0.1:0", sd).unwrap()
    }
    fn code(c: &'static str) -> impl Fn(&str) -> bool {
        move |l| l.starts_with(c) && l.as_bytes().get(3) != Some(&b'-')
    }

    #[test]
    fn smtp_receive_submit_pop_and_imap() {
        let m = setup();
        let sd = Shutdown::new();
        let (smtp_s, pop_s, imap_s) = (start(&m, Protocol::Smtp, &sd), start(&m, Protocol::Pop3, &sd), start(&m, Protocol::Imap, &sd));

        // anonymous mail from outside to bob works, relaying does not
        let mut c = Client::new(smtp_s.addr);
        assert!(c.line().starts_with("220"));
        c.cmd("EHLO me.test", code("250"));
        c.cmd("MAIL FROM:<x@far.test>", code("250"));
        assert!(c.cmd("RCPT TO:<elsewhere@far.test>", code("550"))[0].starts_with("550"));
        c.cmd("RCPT TO:<bob@example.test>", code("250"));
        c.cmd("DATA", code("354"));
        c.w.write_all(b"From: X <x@far.test>\r\nTo: bob@example.test\r\nSubject: outside\r\n\r\n.dot line\r\nbye\r\n.\r\n").unwrap();
        assert!(c.until(code("250"))[0].starts_with("250"));
        c.cmd("QUIT", code("221"));

        // alice submits with AUTH PLAIN: spoofing the sender is refused
        let mut c = Client::new(smtp_s.addr);
        c.line();
        c.cmd("EHLO me.test", code("250"));
        let mut cred = vec![0u8];
        cred.extend(b"alice\0alice password");
        assert!(c.cmd(&format!("AUTH PLAIN {}", crate::mime::b64_encode(&cred)), code("235"))[0].starts_with("235"));
        assert!(c.cmd("MAIL FROM:<bob@example.test>", code("553"))[0].starts_with("553"));
        c.cmd("MAIL FROM:<alice@example.test>", code("250"));
        c.cmd("RCPT TO:<bob@example.test>", code("250"));
        c.cmd("DATA", code("354"));
        c.w.write_all(b"From: alice@example.test\r\nTo: bob@example.test\r\nSubject: inside\r\n\r\nhello bob\r\n.\r\n").unwrap();
        assert!(c.until(code("250"))[0].starts_with("250"));
        c.cmd("QUIT", code("221"));
        let alice = m.users.find_by_name("alice").unwrap();
        assert_eq!(m.folder(&alice.id, "sent").len(), 1);

        // bob reads over POP3
        let mut p = Client::new(pop_s.addr);
        p.line();
        p.cmd("USER bob", |l| l.starts_with('+'));
        assert!(p.cmd("PASS wrong", |l| l.starts_with('-') || l.starts_with('+'))[0].starts_with("-ERR"));
        p.cmd("PASS bob password", |l| l.starts_with('+'));
        assert!(p.cmd("STAT", |l| l.starts_with('+'))[0].starts_with("+OK 2 "));
        let r = p.cmd("RETR 1", |l| l == ".");
        assert!(r.iter().any(|l| l == ".dot line" || l == "..dot line") && r.iter().any(|l| l.starts_with("Subject: outside")), "{r:?}");
        p.cmd("DELE 1", |l| l.starts_with('+'));
        p.cmd("QUIT", |l| l.starts_with('+'));
        let bob = m.users.find_by_name("bob").unwrap();
        assert_eq!(m.folder(&bob.id, "inbox").len(), 1, "DELE + QUIT removed one");

        // ... and over IMAP
        let mut i = Client::new(imap_s.addr);
        i.line();
        assert!(i.cmd("a1 LOGIN bob wrong", |l| l.starts_with("a1 "))[0].starts_with("a1 NO"));
        i.cmd("a2 LOGIN bob \"bob password\"", |l| l.starts_with("a2 "));
        let sel = i.cmd("a3 SELECT INBOX", |l| l.starts_with("a3 "));
        assert!(sel.contains(&"* 1 EXISTS".to_string()), "{sel:?}");
        let f = i.cmd("a4 FETCH 1 (UID FLAGS BODY.PEEK[])", |l| l.starts_with("a4 "));
        assert!(f[0].starts_with("* 1 FETCH (UID ") && f[0].contains("BODY[] {"), "{f:?}");
        assert!(f.iter().any(|l| l.starts_with("Subject: inside")));
        i.cmd("a5 STORE 1 +FLAGS (\\Deleted)", |l| l.starts_with("a5 "));
        let ex = i.cmd("a6 EXPUNGE", |l| l.starts_with("a6 "));
        assert_eq!(ex[0], "* 1 EXPUNGE");
        assert_eq!(m.folder(&bob.id, "trash").len(), 1);
        let l = i.cmd("a7 LIST \"\" *", |l| l.starts_with("a7 "));
        assert_eq!(l.len(), 5);
        i.cmd("a8 LOGOUT", |l| l.starts_with("a8 "));

        sd.trigger();
        smtp_s.join();
        pop_s.join();
        imap_s.join();
    }

    #[test]
    fn sequence_sets_and_tokens() {
        assert_eq!(seq_set("1:3,5,7:*", 8), vec![1, 2, 3, 5, 7, 8]);
        assert_eq!(seq_set("3:1", 5), vec![1, 2, 3]);
        assert_eq!(tokens("1 (UID FLAGS) \"a b\""), vec!["1", "(UID FLAGS)", "a b"]);
        assert_eq!(path_arg("FROM:<a@b.c> SIZE=5", "FROM").as_deref(), Some("a@b.c"));
        assert_eq!(path_arg("to: <x@y.zz>", "TO").as_deref(), Some("x@y.zz"));
    }
}
