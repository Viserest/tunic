//! A small LDAPv3 server over the user directory (RFC 4511 subset).
//!
//! Supported: simple bind (`uid=<name>,ou=users,<base>`), search with equality / presence / and / or /
//! not filters, unbind. Entries are `inetOrgPerson` with `uid`, `cn`, `sn`, `objectClass` and
//! `memberOf` (`cn=admins` for administrators). Searching requires a successful bind. No TLS: bind to
//! localhost or tunnel it.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::thread::JoinHandle;
use std::time::Duration;

use utils::Shutdown;

use crate::{User, Users};

#[derive(Clone, Copy, Debug)]
pub struct LdapAddr(pub SocketAddr);

pub struct LdapServer {
    pub addr: SocketAddr,
    handle: JoinHandle<()>,
}

impl LdapServer {
    pub fn start(users: Users, addr: &str, base: &str, shutdown: &Shutdown) -> std::io::Result<LdapServer> {
        let l = TcpListener::bind(addr)?;
        l.set_nonblocking(true)?;
        let addr = l.local_addr()?;
        let (sd, base) = (shutdown.clone(), base.to_string());
        let handle = std::thread::spawn(move || {
            while !sd.is_triggered() {
                match l.accept() {
                    Ok((s, _)) => {
                        let (u, b) = (users.clone(), base.clone());
                        let _ = std::thread::Builder::new().spawn(move || serve(s, u, &b));
                    }
                    Err(_) => {
                        sd.sleep(Duration::from_millis(25));
                    }
                }
            }
        });
        Ok(LdapServer { addr, handle })
    }
    pub fn join(self) {
        let _ = self.handle.join();
    }
}

// ------------------------------------------------------------------ BER

#[derive(Debug, Clone)]
struct Tlv<'a> {
    tag: u8,
    body: &'a [u8],
}

/// Read one TLV from the front of `b`: `(tlv, rest)`.
fn read_tlv(b: &[u8]) -> Option<(Tlv<'_>, &[u8])> {
    let tag = *b.first()?;
    let l0 = *b.get(1)?;
    let (len, off) = if l0 < 0x80 {
        (l0 as usize, 2)
    } else {
        let n = (l0 & 0x7f) as usize;
        if n == 0 || n > 4 {
            return None;
        }
        let mut len = 0usize;
        for i in 0..n {
            len = (len << 8) | *b.get(2 + i)? as usize;
        }
        (len, 2 + n)
    };
    let body = b.get(off..off.checked_add(len)?)?;
    Some((Tlv { tag, body }, &b[off + len..]))
}

fn children(b: &[u8]) -> Option<Vec<Tlv<'_>>> {
    let mut v = vec![];
    let mut rest = b;
    while !rest.is_empty() {
        let (t, r) = read_tlv(rest)?;
        v.push(t);
        rest = r;
    }
    Some(v)
}

fn int_of(b: &[u8]) -> i64 {
    let mut v: i64 = if b.first().is_some_and(|x| x & 0x80 != 0) { -1 } else { 0 };
    for x in b {
        v = (v << 8) | *x as i64;
    }
    v
}

fn enc_len(n: usize, out: &mut Vec<u8>) {
    if n < 0x80 {
        out.push(n as u8);
    } else {
        let bytes = n.to_be_bytes();
        let skip = bytes.iter().take_while(|b| **b == 0).count();
        out.push(0x80 | (bytes.len() - skip) as u8);
        out.extend_from_slice(&bytes[skip..]);
    }
}

fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut v = vec![tag];
    enc_len(body.len(), &mut v);
    v.extend_from_slice(body);
    v
}

fn enc_int(tag: u8, v: i64) -> Vec<u8> {
    let mut b = v.to_be_bytes().to_vec();
    while b.len() > 1 && ((b[0] == 0 && b[1] & 0x80 == 0) || (b[0] == 0xff && b[1] & 0x80 != 0)) {
        b.remove(0);
    }
    tlv(tag, &b)
}

fn octets(s: &str) -> Vec<u8> {
    tlv(0x04, s.as_bytes())
}

fn result(op: u8, code: i64, msg: &str) -> Vec<u8> {
    let mut b = enc_int(0x0a, code);
    b.extend(octets(""));
    b.extend(octets(msg));
    tlv(op, &b)
}

fn message(id: i64, op: Vec<u8>) -> Vec<u8> {
    let mut b = enc_int(0x02, id);
    b.extend(op);
    tlv(0x30, &b)
}

// ------------------------------------------------------------------ directory

fn dn_of(u: &User, base: &str) -> String {
    format!("uid={},ou=users,{base}", u.username)
}

fn attrs_of(u: &User, base: &str) -> Vec<(String, Vec<String>)> {
    let mut a = vec![
        ("objectClass".into(), vec!["top".into(), "person".into(), "inetOrgPerson".into()]),
        ("uid".into(), vec![u.username.clone()]),
        ("cn".into(), vec![u.username.clone()]),
        ("sn".into(), vec![u.username.clone()]),
        ("entryUUID".into(), vec![u.id.to_string()]),
    ];
    if u.is_admin {
        a.push(("memberOf".into(), vec![format!("cn=admins,ou=groups,{base}")]));
    }
    a
}

fn username_of_dn(dn: &str, base: &str) -> Option<String> {
    let dn = dn.trim();
    let first = dn.split(',').next()?;
    let (k, v) = first.split_once('=')?;
    if !k.trim().eq_ignore_ascii_case("uid") {
        return None;
    }
    let rest = dn[first.len()..].trim_start_matches(',').replace(' ', "").to_ascii_lowercase();
    let want = format!("ou=users,{base}").replace(' ', "").to_ascii_lowercase();
    if rest != want {
        return None;
    }
    Some(v.trim().to_string())
}

fn matches(f: &Tlv, attrs: &[(String, Vec<String>)]) -> bool {
    let get = |name: &str| attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v);
    match f.tag {
        0xa0 => children(f.body).is_some_and(|c| c.iter().all(|x| matches(x, attrs))), // and
        0xa1 => children(f.body).is_some_and(|c| c.iter().any(|x| matches(x, attrs))), // or
        0xa2 => read_tlv(f.body).is_some_and(|(x, _)| !matches(&x, attrs)),            // not
        0xa3 => {
            // equality
            let Some(c) = children(f.body) else { return false };
            if c.len() != 2 {
                return false;
            }
            let (name, want) = (String::from_utf8_lossy(c[0].body), String::from_utf8_lossy(c[1].body));
            get(&name).is_some_and(|vs| vs.iter().any(|v| v.eq_ignore_ascii_case(&want)))
        }
        0x87 => get(&String::from_utf8_lossy(f.body)).is_some(), // present
        0xa4 => {
            // substrings: initial [0], any [1], final [2]
            let Some(c) = children(f.body) else { return false };
            let Some(name) = c.first().map(|t| String::from_utf8_lossy(t.body).to_string()) else { return false };
            let Some(vs) = get(&name) else { return false };
            let Some(parts) = c.get(1).and_then(|t| children(t.body)) else { return false };
            vs.iter().any(|v| {
                let v = v.to_ascii_lowercase();
                let mut pos = 0usize;
                for p in &parts {
                    let s = String::from_utf8_lossy(p.body).to_ascii_lowercase();
                    match p.tag {
                        0x80 => {
                            if !v.starts_with(&s) {
                                return false;
                            }
                            pos = s.len();
                        }
                        0x81 => match v[pos..].find(&s) {
                            Some(i) => pos += i + s.len(),
                            None => return false,
                        },
                        0x82 => {
                            if !(v.len() >= pos + s.len() && v.ends_with(&s)) {
                                return false;
                            }
                        }
                        _ => return false,
                    }
                }
                true
            })
        }
        _ => false,
    }
}

// ------------------------------------------------------------------ connection

fn read_message(s: &mut TcpStream) -> Option<Vec<u8>> {
    let mut head = [0u8; 2];
    s.read_exact(&mut head).ok()?;
    let mut buf = head.to_vec();
    if head[1] & 0x80 != 0 {
        let n = (head[1] & 0x7f) as usize;
        if n == 0 || n > 3 {
            return None;
        }
        let mut l = vec![0u8; n];
        s.read_exact(&mut l).ok()?;
        buf.extend(&l);
    }
    // total length from the header we have
    let len = {
        if head[1] & 0x80 == 0 {
            head[1] as usize
        } else {
            buf[2..].iter().fold(0usize, |a, b| (a << 8) | *b as usize)
        }
    };
    if len > 1 << 20 {
        return None;
    }
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).ok()?;
    buf.extend(body);
    Some(buf)
}

fn is_done(msg: &[u8]) -> bool {
    read_tlv(msg)
        .and_then(|(e, _)| children(e.body))
        .is_some_and(|c| c.get(1).is_some_and(|t| t.tag == 0x65))
}

fn serve(mut s: TcpStream, users: Users, base: &str) {
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(Duration::from_secs(120)));
    let mut bound = false;
    while let Some(raw) = read_message(&mut s) {
        let Some((env, _)) = read_tlv(&raw) else { return };
        let Some(c) = children(env.body) else { return };
        if c.len() < 2 {
            return;
        }
        let id = int_of(c[0].body);
        let op = &c[1];
        let out: Vec<Vec<u8>> = match op.tag {
            0x60 => {
                // bind
                let Some(b) = children(op.body) else { return };
                let (dn, pw) = match (b.get(1), b.get(2)) {
                    (Some(dn), Some(pw)) if pw.tag == 0x80 => {
                        (String::from_utf8_lossy(dn.body).to_string(), String::from_utf8_lossy(pw.body).to_string())
                    }
                    _ => {
                        let _ = s.write_all(&message(id, result(0x61, 7, "only simple bind is supported")));
                        continue;
                    }
                };
                if dn.is_empty() && pw.is_empty() {
                    bound = false; // anonymous bind: allowed but may not search
                    vec![message(id, result(0x61, 0, ""))]
                } else {
                    let ok = username_of_dn(&dn, base).is_some_and(|u| users.authenticate(&u, &pw).is_ok());
                    bound = ok;
                    vec![message(id, if ok { result(0x61, 0, "") } else { result(0x61, 49, "invalid credentials") })]
                }
            }
            0x42 => return, // unbind
            0x63 => {
                // search
                if !bound {
                    vec![message(id, result(0x65, 50, "bind first"))]
                } else {
                    let Some(r) = children(op.body) else { return };
                    if r.len() < 7 {
                        return;
                    }
                    let scope = int_of(r[1].body);
                    let size_limit = int_of(r[3].body).max(0) as usize;
                    let filter = &r[6];
                    let base_dn = String::from_utf8_lossy(r[0].body).to_ascii_lowercase().replace(' ', "");
                    let root = base.to_ascii_lowercase().replace(' ', "");
                    let mut out = vec![];
                    let mut sent = 0;
                    if base_dn == root || base_dn.ends_with(&format!(",{root}")) || base_dn.is_empty() {
                        for u in users.list() {
                            // scope 0 = the base object itself: only a user's own DN can be a base
                            if scope == 0 && base_dn != dn_of(&u, base).to_ascii_lowercase().replace(' ', "") {
                                continue;
                            }
                            let attrs = attrs_of(&u, base);
                            if !matches(filter, &attrs) {
                                continue;
                            }
                            if size_limit > 0 && sent >= size_limit {
                                out.push(message(id, result(0x65, 4, "size limit exceeded")));
                                break;
                            }
                            let mut al = vec![];
                            for (k, vs) in &attrs {
                                let mut set = vec![];
                                for v in vs {
                                    set.extend(octets(v));
                                }
                                let mut a = octets(k);
                                a.extend(tlv(0x31, &set));
                                al.extend(tlv(0x30, &a));
                            }
                            let mut e = octets(&dn_of(&u, base));
                            e.extend(tlv(0x30, &al));
                            out.push(message(id, tlv(0x64, &e)));
                            sent += 1;
                        }
                    }
                    if out.last().is_none_or(|l| !is_done(l)) {
                        out.push(message(id, result(0x65, 0, "")));
                    }
                    out
                }
            }
            _ => vec![message(id, result(0x65, 2, "operation not supported"))],
        };
        for m in out {
            if s.write_all(&m).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use database::Database;

    fn bind_req(id: i64, dn: &str, pw: &str) -> Vec<u8> {
        let mut b = enc_int(0x02, 3);
        b.extend(octets(dn));
        b.extend(tlv(0x80, pw.as_bytes()));
        message(id, tlv(0x60, &b))
    }
    fn search_req(id: i64, base: &str, filter: Vec<u8>) -> Vec<u8> {
        let mut b = octets(base);
        b.extend(enc_int(0x0a, 2));
        b.extend(enc_int(0x0a, 0));
        b.extend(enc_int(0x02, 0));
        b.extend(enc_int(0x02, 0));
        b.extend(tlv(0x01, &[0]));
        b.extend(filter);
        b.extend(tlv(0x30, &[]));
        message(id, tlv(0x63, &b))
    }
    fn eq(attr: &str, v: &str) -> Vec<u8> {
        let mut b = octets(attr);
        b.extend(octets(v));
        tlv(0xa3, &b)
    }
    fn code(raw: &[u8]) -> i64 {
        let (env, _) = read_tlv(raw).unwrap();
        let c = children(env.body).unwrap();
        let r = children(c[1].body).unwrap();
        int_of(r[0].body)
    }

    #[test]
    fn bind_and_search() {
        let users = Users::with_config(
            Database::memory().scope("u").unwrap(),
            crate::UsersConfig { password_iterations: 20, ..Default::default() },
        )
        .unwrap();
        users.create_user("alice", "alice password", true).unwrap();
        users.create_user("bob", "bob password", false).unwrap();
        let sd = Shutdown::new();
        let srv = LdapServer::start(users, "127.0.0.1:0", "dc=test", &sd).unwrap();
        let mut c = TcpStream::connect(srv.addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        // searching before bind is refused
        c.write_all(&search_req(1, "dc=test", eq("uid", "bob"))).unwrap();
        assert_eq!(code(&read_message(&mut c).unwrap()), 50);
        // wrong password
        c.write_all(&bind_req(2, "uid=alice,ou=users,dc=test", "nope")).unwrap();
        assert_eq!(code(&read_message(&mut c).unwrap()), 49);
        c.write_all(&bind_req(3, "uid=alice,ou=users,dc=test", "alice password")).unwrap();
        assert_eq!(code(&read_message(&mut c).unwrap()), 0);
        c.write_all(&search_req(4, "dc=test", eq("uid", "bob"))).unwrap();
        let entry = read_message(&mut c).unwrap();
        let (env, _) = read_tlv(&entry).unwrap();
        let ch = children(env.body).unwrap();
        assert_eq!(ch[1].tag, 0x64);
        assert!(String::from_utf8_lossy(ch[1].body).contains("uid=bob,ou=users,dc=test"));
        assert_eq!(code(&read_message(&mut c).unwrap()), 0, "done");
        // and: members of admins
        let mut f = eq("objectClass", "person");
        f.extend(eq("memberOf", "cn=admins,ou=groups,dc=test"));
        c.write_all(&search_req(5, "dc=test", tlv(0xa0, &f))).unwrap();
        let entry = read_message(&mut c).unwrap();
        assert!(String::from_utf8_lossy(&entry).contains("alice"));
        assert!(!String::from_utf8_lossy(&entry).contains("bob"));
        sd.trigger();
    }

    #[test]
    fn ber_lengths_round_trip() {
        for n in [0usize, 1, 127, 128, 255, 256, 70000] {
            let body = vec![7u8; n];
            let t = tlv(0x04, &body);
            let (r, rest) = read_tlv(&t).unwrap();
            assert_eq!(r.body.len(), n);
            assert!(rest.is_empty());
        }
        for v in [0i64, 1, 127, 128, 255, 256, -1, -129, 70000] {
            let t = enc_int(0x02, v);
            let (r, _) = read_tlv(&t).unwrap();
            assert_eq!(int_of(r.body), v);
        }
    }
}
