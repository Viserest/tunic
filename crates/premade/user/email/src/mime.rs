//! RFC 5322 / MIME <-> [`Parsed`], plus the small SMTP client used for the smarthost.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::Duration;

use crate::{Email, bare_address};

/// Everything a message says, protocol independent. [`crate::Email`] is a stored `Parsed`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Parsed {
    pub from: String,
    pub sender: String,
    pub reply_to: Vec<String>,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub message_id: String,
    pub references: Vec<String>,
    pub in_reply_to: String,
    pub text: String,
    pub html: String,
    pub forwards: Vec<String>,
    pub attachments: Vec<String>,
    pub date: u64,
}

impl From<&Email> for Parsed {
    fn from(e: &Email) -> Parsed {
        Parsed {
            from: e.from.clone(),
            sender: e.sender.clone(),
            reply_to: e.reply_to.clone(),
            to: e.to.clone(),
            cc: e.cc.clone(),
            bcc: e.bcc.clone(),
            subject: e.subject.clone(),
            message_id: e.message_id.clone(),
            references: e.references.clone(),
            in_reply_to: e.in_reply_to.clone(),
            text: e.text.clone(),
            html: e.html.clone(),
            forwards: e.forwards.clone(),
            attachments: e.attachments.clone(),
            date: e.date,
        }
    }
}

// ------------------------------------------------------------------ encodings

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(d: &[u8]) -> String {
    let mut o = String::with_capacity(d.len() * 4 / 3 + 4);
    for c in d.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                o.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                o.push('=');
            }
        }
    }
    o
}

/// Lenient: whitespace is skipped, decoding stops at the first `=`.
pub fn b64_decode(s: &str) -> Vec<u8> {
    let (mut out, mut acc, mut bits) = (vec![], 0u32, 0);
    for ch in s.bytes() {
        let v = match ch {
            b'A'..=b'Z' => ch - b'A',
            b'a'..=b'z' => ch - b'a' + 26,
            b'0'..=b'9' => ch - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => continue,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

fn hexv(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

pub fn qp_decode(s: &str, header: bool) -> Vec<u8> {
    let b = s.as_bytes();
    let (mut o, mut i) = (vec![], 0);
    while i < b.len() {
        match b[i] {
            b'=' if i + 1 < b.len() && b[i + 1] == b'\n' => i += 2,
            b'=' if i + 2 < b.len() && b[i + 1] == b'\r' && b[i + 2] == b'\n' => i += 3,
            b'=' if i + 2 < b.len() && hexv(b[i + 1]).is_some() && hexv(b[i + 2]).is_some() => {
                o.push(hexv(b[i + 1]).unwrap() << 4 | hexv(b[i + 2]).unwrap());
                i += 3;
            }
            b'_' if header => {
                o.push(b' ');
                i += 1;
            }
            c => {
                o.push(c);
                i += 1;
            }
        }
    }
    o
}

/// Replace `=?utf-8?B?...?=` / `=?...?Q?...?=` words.
pub fn decode_words(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    let mut last_was_word = false;
    while let Some(i) = rest.find("=?") {
        let (before, tail) = rest.split_at(i);
        let parts: Vec<&str> = tail[2..].splitn(4, '?').collect();
        let ok = parts.len() == 4 && parts[3].starts_with('=') && (parts[1].eq_ignore_ascii_case("b") || parts[1].eq_ignore_ascii_case("q")) && !parts[2].contains(' ');
        if !ok {
            out.push_str(&rest[..i + 2]);
            rest = &rest[i + 2..];
            last_was_word = false;
            continue;
        }
        // whitespace between two encoded words is dropped
        if !(last_was_word && before.trim().is_empty()) {
            out.push_str(before);
        }
        let bytes = if parts[1].eq_ignore_ascii_case("b") { b64_decode(parts[2]) } else { qp_decode(parts[2], true) };
        out.push_str(&String::from_utf8_lossy(&bytes));
        rest = &parts[3][1..];
        last_was_word = true;
    }
    out.push_str(rest);
    out
}

fn encode_word(s: &str) -> String {
    if s.is_ascii() { clean(s) } else { format!("=?UTF-8?B?{}?=", b64_encode(clean(s).as_bytes())) }
}

/// No line breaks inside a header value (header injection).
fn clean(s: &str) -> String {
    s.replace(['\r', '\n'], " ")
}

// ------------------------------------------------------------------ dates

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];

pub fn format_date(t: u64) -> String {
    let (days, secs) = ((t / 86400) as i64, t % 86400);
    let (y, m, d) = civil_from_days(days);
    format!("{}, {} {} {} {:02}:{:02}:{:02} +0000", DAYS[(days % 7) as usize], d, MONTHS[m as usize - 1], y, secs / 3600, secs / 60 % 60, secs % 60)
}

pub fn parse_date(s: &str) -> u64 {
    let s = s.split_once(',').map(|x| x.1).unwrap_or(s);
    let t: Vec<&str> = s.split_whitespace().collect();
    if t.len() < 4 {
        return 0;
    }
    let (Ok(d), Some(m), Ok(y)) = (t[0].parse::<i64>(), MONTHS.iter().position(|m| m.eq_ignore_ascii_case(t[1])), t[2].parse::<i64>()) else { return 0 };
    let y = if y < 50 { y + 2000 } else if y < 100 { y + 1900 } else { y };
    let hms: Vec<i64> = t[3].split(':').filter_map(|x| x.parse().ok()).collect();
    if hms.len() < 2 {
        return 0;
    }
    let zone = t.get(4).and_then(|z| {
        let (sign, digits) = match z.as_bytes().first()? {
            b'+' => (1, &z[1..]),
            b'-' => (-1, &z[1..]),
            _ => return None,
        };
        let n: i64 = digits.parse().ok()?;
        Some(sign * (n / 100 * 3600 + n % 100 * 60))
    });
    let unix = days_from_civil(y, m as i64 + 1, d) * 86400 + hms[0] * 3600 + hms[1] * 60 + hms.get(2).copied().unwrap_or(0) - zone.unwrap_or(0);
    unix.max(0) as u64
}

// ------------------------------------------------------------------ parse

fn split_head(raw: &str) -> (&str, &str) {
    match raw.find("\n\n") {
        Some(i) => (&raw[..i], &raw[i + 2..]),
        None if raw.starts_with('\n') => ("", &raw[1..]),
        None => (raw, ""),
    }
}

fn headers_of(head: &str) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = vec![];
    for line in head.lines() {
        if line.starts_with([' ', '\t']) {
            if let Some(l) = v.last_mut() {
                l.1.push(' ');
                l.1.push_str(line.trim());
            }
        } else if let Some((k, val)) = line.split_once(':') {
            v.push((k.trim().to_ascii_lowercase(), val.trim().to_string()));
        }
    }
    v
}

fn header<'a>(h: &'a [(String, String)], k: &str) -> Option<&'a str> {
    h.iter().find(|(n, _)| n == k).map(|x| x.1.as_str())
}

/// Split an address list at commas outside quotes and `<>`.
pub fn split_addresses(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut q, mut a) = (vec![], String::new(), false, false);
    for c in s.chars() {
        match c {
            '"' => q = !q,
            '<' if !q => a = true,
            '>' if !q => a = false,
            ',' if !q && !a => {
                if !cur.trim().is_empty() {
                    out.push(cur.trim().to_string());
                }
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

fn ids(s: &str) -> Vec<String> {
    s.split_whitespace().filter(|x| x.starts_with('<') && x.ends_with('>')).map(String::from).collect()
}

/// `value; k=v; k2="v 2"` -> (value lowercased, params)
fn params(v: &str) -> (String, Vec<(String, String)>) {
    let mut it = v.split(';');
    let main = it.next().unwrap_or("").trim().to_ascii_lowercase();
    let ps = it
        .filter_map(|p| {
            let (k, val) = p.split_once('=')?;
            Some((k.trim().to_ascii_lowercase(), val.trim().trim_matches('"').to_string()))
        })
        .collect();
    (main, ps)
}

fn decode_body(enc: &str, body: &str) -> String {
    let bytes = match enc.trim().to_ascii_lowercase().as_str() {
        "base64" => b64_decode(body),
        "quoted-printable" => qp_decode(body, false),
        _ => return body.to_string(),
    };
    String::from_utf8_lossy(&bytes).into_owned()
}

fn walk(h: &[(String, String)], body: &str, p: &mut Parsed, depth: u8) {
    let (ct, cps) = params(header(h, "content-type").unwrap_or("text/plain"));
    let (disp, dps) = params(header(h, "content-disposition").unwrap_or(""));
    let name = dps.iter().chain(&cps).find(|(k, _)| k == "filename" || k == "name").map(|x| decode_words(&x.1));
    let enc = header(h, "content-transfer-encoding").unwrap_or("");
    if depth > 8 {
        return;
    }
    if let Some(b) = cps.iter().find(|(k, _)| k == "boundary").map(|x| x.1.as_str()).filter(|_| ct.starts_with("multipart/")) {
        let delim = format!("--{b}");
        let mut parts = body.split(delim.as_str()).skip(1);
        for part in parts.by_ref() {
            if part.starts_with("--") {
                break;
            }
            let part = part.strip_prefix('\n').unwrap_or(part);
            let (ph, pb) = split_head(part);
            walk(&headers_of(ph), pb.strip_suffix('\n').unwrap_or(pb), p, depth + 1);
        }
    } else if ct == "message/rfc822" {
        let inner = decode_body(enc, body);
        let (ih, _) = split_head(&inner);
        let ih = headers_of(ih);
        let id = header(&ih, "message-id").map(String::from).or_else(|| header(&ih, "subject").map(|s| decode_words(s)));
        p.forwards.extend(id);
    } else if (ct == "text/plain" || ct == "text/html") && disp != "attachment" && name.is_none() {
        let t = decode_body(enc, body);
        let dst = if ct == "text/html" { &mut p.html } else { &mut p.text };
        if !dst.is_empty() {
            dst.push('\n');
        }
        dst.push_str(t.trim_end_matches('\n'));
    } else {
        p.attachments.push(name.unwrap_or_else(|| "unnamed".into()));
    }
}

/// Parse a raw message. Never fails: what cannot be understood is left out.
pub fn parse(raw: &str) -> Parsed {
    let raw = raw.replace("\r\n", "\n");
    let (head, body) = split_head(&raw);
    let h = headers_of(head);
    let list = |k: &str| header(&h, k).map(|v| split_addresses(&decode_words(v))).unwrap_or_default();
    let mut p = Parsed {
        from: list("from").into_iter().next().unwrap_or_default(),
        sender: header(&h, "sender").map(decode_words).unwrap_or_default(),
        reply_to: list("reply-to"),
        to: list("to"),
        cc: list("cc"),
        bcc: list("bcc"),
        subject: header(&h, "subject").map(decode_words).unwrap_or_default(),
        message_id: header(&h, "message-id").unwrap_or("").trim().to_string(),
        references: header(&h, "references").map(ids).unwrap_or_default(),
        in_reply_to: header(&h, "in-reply-to").map(ids).and_then(|v| v.into_iter().next()).unwrap_or_default(),
        date: header(&h, "date").map(parse_date).unwrap_or(0),
        ..Default::default()
    };
    walk(&h, body, &mut p, 0);
    if p.references.is_empty() && !p.in_reply_to.is_empty() {
        p.references = vec![p.in_reply_to.clone()];
    }
    p
}

// ------------------------------------------------------------------ render

fn body_lines(s: &str) -> String {
    let s = s.replace("\r\n", "\n").replace('\r', "\n");
    s.split('\n').collect::<Vec<_>>().join("\r\n")
}

fn text_part(ct: &str, body: &str) -> String {
    if body.is_ascii() {
        format!("Content-Type: {ct}; charset=us-ascii\r\nContent-Transfer-Encoding: 7bit\r\n\r\n{}\r\n", body_lines(body))
    } else {
        let enc = b64_encode(body.as_bytes());
        let wrapped: Vec<&str> = enc.as_bytes().chunks(76).map(|c| std::str::from_utf8(c).unwrap()).collect();
        format!("Content-Type: {ct}; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n", wrapped.join("\r\n"))
    }
}

/// Serialise to RFC 5322 text (CRLF). `bcc` is not written: it is an envelope matter.
/// Attachment *names* are kept in `X-Attachments`; their bytes are not stored.
pub fn render(p: &Parsed) -> String {
    let mut s = String::new();
    let mut put = |k: &str, v: &str| {
        if !v.is_empty() {
            s.push_str(&format!("{k}: {}\r\n", clean(v)));
        }
    };
    put("From", &p.from);
    put("Sender", &p.sender);
    put("Reply-To", &p.reply_to.join(", "));
    put("To", &p.to.join(", "));
    put("Cc", &p.cc.join(", "));
    put("Subject", &encode_word(&p.subject));
    put("Date", &format_date(if p.date > 0 { p.date } else { utils::unix_now() }));
    put("Message-ID", &p.message_id);
    put("In-Reply-To", &p.in_reply_to);
    put("References", &p.references.join(" "));
    put("X-Attachments", &p.attachments.iter().map(|a| clean(a)).collect::<Vec<_>>().join(", "));
    put("X-Forwards", &p.forwards.join(" "));
    s.push_str("MIME-Version: 1.0\r\n");
    if p.html.is_empty() {
        s.push_str(&text_part("text/plain", &p.text));
    } else if p.text.is_empty() {
        s.push_str(&text_part("text/html", &p.html));
    } else {
        let b = format!("=_tunic_{}", utils::Uuid::new_v4());
        s.push_str(&format!("Content-Type: multipart/alternative; boundary=\"{b}\"\r\n\r\n--{b}\r\n{}--{b}\r\n{}--{b}--\r\n", text_part("text/plain", &p.text), text_part("text/html", &p.html)));
    }
    s
}

pub fn render_email(e: &Email) -> String {
    render(&Parsed::from(e))
}

// ------------------------------------------------------------------ smtp client

fn reply(r: &mut BufReader<TcpStream>) -> Result<(u16, String), String> {
    let mut all = String::new();
    loop {
        let mut l = String::new();
        if r.read_line(&mut l).map_err(|e| e.to_string())? == 0 {
            return Err("connection closed".into());
        }
        all.push_str(&l);
        if l.len() < 4 || l.as_bytes()[3] != b'-' {
            let code = l.get(..3).and_then(|c| c.parse().ok()).ok_or_else(|| format!("bad reply `{}`", l.trim()))?;
            return Ok((code, all));
        }
    }
}

/// Hand a message to a smarthost (`host:port`, plain text, no authentication).
pub fn smtp_send(relay: &str, helo: &str, from: &str, rcpts: &[String], data: &str) -> Result<(), String> {
    let sock = std::net::ToSocketAddrs::to_socket_addrs(relay).map_err(|e| e.to_string())?.next().ok_or("relay does not resolve")?;
    let s = TcpStream::connect_timeout(&sock, Duration::from_secs(10)).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(30))).ok();
    let mut w = s.try_clone().map_err(|e| e.to_string())?;
    let mut r = BufReader::new(s);
    let expect = |r: &mut BufReader<TcpStream>, ok: u16| -> Result<(), String> {
        let (c, t) = reply(r)?;
        if c / 100 == ok / 100 { Ok(()) } else { Err(t.trim().to_string()) }
    };
    expect(&mut r, 220)?;
    let cmd = |w: &mut TcpStream, r: &mut BufReader<TcpStream>, line: String, ok: u16| -> Result<(), String> {
        w.write_all(format!("{line}\r\n").as_bytes()).map_err(|e| e.to_string())?;
        expect(r, ok)
    };
    cmd(&mut w, &mut r, format!("EHLO {}", clean(helo)), 250)?;
    cmd(&mut w, &mut r, format!("MAIL FROM:<{}>", bare_address(from)), 250)?;
    for t in rcpts {
        cmd(&mut w, &mut r, format!("RCPT TO:<{}>", bare_address(t)), 250)?;
    }
    cmd(&mut w, &mut r, "DATA".into(), 354)?;
    let mut body = String::new();
    for line in data.split("\r\n") {
        if line.starts_with('.') {
            body.push('.');
        }
        body.push_str(line);
        body.push_str("\r\n");
    }
    let body = body.strip_suffix("\r\n").map(|b| format!("{b}\r\n")).unwrap_or(body);
    w.write_all(body.as_bytes()).map_err(|e| e.to_string())?;
    cmd(&mut w, &mut r, ".".into(), 250)?;
    let _ = w.write_all(b"QUIT\r\n");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_and_qp() {
        for s in ["", "f", "fo", "foo", "foob", "fooba", "foobar"] {
            assert_eq!(b64_decode(&b64_encode(s.as_bytes())), s.as_bytes());
        }
        assert_eq!(b64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(String::from_utf8(qp_decode("caf=C3=A9 =\nok", false)).unwrap(), "café ok");
        assert_eq!(decode_words("=?UTF-8?B?Y2Fmw6k=?= x =?utf-8?Q?a_b=C3=A9?="), "café x a bé");
        assert_eq!(decode_words("plain =? not a word"), "plain =? not a word");
    }

    #[test]
    fn dates_round_trip() {
        assert_eq!(parse_date("Thu, 1 Jan 1970 00:00:00 +0000"), 0 + 0);
        let t = 1_700_000_000;
        assert_eq!(format_date(t), "Tue, 14 Nov 2023 22:13:20 +0000");
        assert_eq!(parse_date(&format_date(t)), t);
        assert_eq!(parse_date("Tue, 14 Nov 2023 23:13:20 +0100"), t);
        assert_eq!(parse_date("garbage"), 0);
    }

    #[test]
    fn address_lists() {
        assert_eq!(split_addresses("A <a@b.c>, \"Doe, J\" <j@d.e>,x@y.z"), vec!["A <a@b.c>", "\"Doe, J\" <j@d.e>", "x@y.z"]);
    }

    const RAW: &str = "From: Ann <ann@a.test>\r\nTo: bob@b.test,\r\n carl@c.test\r\nCc: dee@d.test\r\nSubject: =?UTF-8?B?Y2Fmw6k=?=\r\nMessage-ID: <2@a.test>\r\nIn-Reply-To: <1@b.test>\r\nReferences: <0@a.test> <1@b.test>\r\nDate: Tue, 14 Nov 2023 22:13:20 +0000\r\nContent-Type: multipart/mixed; boundary=\"XX\"\r\n\r\n--XX\r\nContent-Type: multipart/alternative; boundary=\"YY\"\r\n\r\n--YY\r\nContent-Type: text/plain\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nhi =C3=A9\r\n--YY\r\nContent-Type: text/html\r\n\r\n<p>hi</p>\r\n--YY--\r\n--XX\r\nContent-Type: application/pdf; name=\"a.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nAAAA\r\n--XX\r\nContent-Type: message/rfc822\r\n\r\nMessage-ID: <old@x.test>\r\nSubject: old\r\n\r\nbody\r\n--XX--\r\n";

    #[test]
    fn parses_a_multipart_message() {
        let p = parse(RAW);
        assert_eq!(p.from, "Ann <ann@a.test>");
        assert_eq!(p.to, vec!["bob@b.test", "carl@c.test"]);
        assert_eq!((p.cc.len(), p.subject.as_str()), (1, "café"));
        assert_eq!((p.message_id.as_str(), p.in_reply_to.as_str()), ("<2@a.test>", "<1@b.test>"));
        assert_eq!(p.references, vec!["<0@a.test>", "<1@b.test>"]);
        assert_eq!(p.text, "hi é");
        assert_eq!(p.html, "<p>hi</p>");
        assert_eq!(p.attachments, vec!["a.pdf"]);
        assert_eq!(p.forwards, vec!["<old@x.test>"]);
        assert_eq!(p.date, 1_700_000_000);
    }

    #[test]
    fn render_parse_round_trip() {
        let p = Parsed {
            from: "a@a.test".into(),
            to: vec!["b@b.test".into(), "c@c.test".into()],
            subject: "héllo".into(),
            message_id: "<1@a.test>".into(),
            references: vec!["<0@a.test>".into()],
            in_reply_to: "<0@a.test>".into(),
            text: "line one\nline two é".into(),
            html: "<b>x</b>".into(),
            date: 1_700_000_000,
            ..Default::default()
        };
        let q = parse(&render(&p));
        assert_eq!((q.from, q.to, q.subject, q.message_id), (p.from, p.to, p.subject, p.message_id));
        assert_eq!((q.text, q.html, q.references, q.date), (p.text, p.html, p.references, p.date));
    }

    #[test]
    fn headers_cannot_be_injected() {
        let p = Parsed { from: "a@a.test".into(), subject: "x\r\nBcc: evil@e.test".into(), text: "t".into(), ..Default::default() };
        let r = render(&p);
        assert!(!r.contains("\r\nBcc:"));
        assert!(parse(&r).bcc.is_empty());
    }

    #[test]
    fn bcc_is_never_written() {
        let r = render(&Parsed { from: "a@a.test".into(), bcc: vec!["s@s.test".into()], ..Default::default() });
        assert!(!r.contains("s@s.test"));
    }
}
