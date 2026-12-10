//! A small incremental XML reader for XMPP streams: the stream header, complete top-level
//! stanzas as [`Element`] trees, and the stream end. No DTDs, no namespaces processing (prefixes are
//! kept in the name), entities `&lt; &gt; &amp; &quot; &apos; &#N; &#xN;`.

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
    pub text: String,
}

impl Element {
    pub fn attr(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }
}

#[derive(Debug, PartialEq)]
pub enum Item {
    /// `<stream:stream ...>` (attributes).
    StreamStart(Vec<(String, String)>),
    Stanza(Element),
    StreamEnd,
}

pub fn escape(s: &str) -> String {
    s.chars().fold(String::new(), |mut o, c| {
        match c {
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '&' => o.push_str("&amp;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\n' | '\t' | '\r') => {}
            c => o.push(c),
        }
        o
    })
}

pub fn unescape(s: &str) -> String {
    let mut o = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        o.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';') else { break };
        let ent = &rest[1..end];
        match ent {
            "lt" => o.push('<'),
            "gt" => o.push('>'),
            "amp" => o.push('&'),
            "quot" => o.push('"'),
            "apos" => o.push('\''),
            e if e.starts_with("#x") => {
                if let Some(c) = u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32) {
                    o.push(c)
                }
            }
            e if e.starts_with('#') => {
                if let Some(c) = e[1..].parse::<u32>().ok().and_then(char::from_u32) {
                    o.push(c)
                }
            }
            _ => o.push_str(&rest[..=end]),
        }
        rest = &rest[end + 1..];
    }
    o.push_str(rest);
    o
}

/// Parse a start tag at the front of `s` (which starts with `<`): `(name, attrs, self_closing, length)`.
fn start_tag(s: &str) -> Option<(String, Vec<(String, String)>, bool, usize)> {
    let b = s.as_bytes();
    let mut i = 1;
    let mut quote: Option<u8> = None;
    while i < b.len() {
        match (quote, b[i]) {
            (Some(q), c) if c == q => quote = None,
            (None, b'"') | (None, b'\'') => quote = Some(b[i]),
            (None, b'>') => break,
            _ => {}
        }
        i += 1;
    }
    if i >= b.len() {
        return None;
    }
    let mut inner = &s[1..i];
    let selfc = inner.ends_with('/');
    if selfc {
        inner = &inner[..inner.len() - 1];
    }
    let name_end = inner.find(|c: char| c.is_whitespace()).unwrap_or(inner.len());
    let name = inner[..name_end].to_string();
    let mut attrs = vec![];
    let mut rest = inner[name_end..].trim_start();
    while !rest.is_empty() {
        let eq = rest.find('=')?;
        let key = rest[..eq].trim().to_string();
        let after = rest[eq + 1..].trim_start();
        let q = after.chars().next()?;
        if q != '"' && q != '\'' {
            return None;
        }
        let close = after[1..].find(q)?;
        attrs.push((key, unescape(&after[1..1 + close])));
        rest = after[close + 2..].trim_start();
    }
    Some((name, attrs, selfc, i + 1))
}

/// Parse one complete element from the front of `s` (which starts with `<`): `(element, consumed)`.
/// `None` when more input is needed or the data is not well formed.
pub fn parse_element(s: &str) -> Option<(Element, usize)> {
    let (name, attrs, selfc, len) = start_tag(s)?;
    let mut el = Element { name: name.clone(), attrs, ..Default::default() };
    if selfc {
        return Some((el, len));
    }
    let mut pos = len;
    loop {
        let rest = &s[pos..];
        let lt = rest.find('<')?;
        el.text.push_str(&unescape(&rest[..lt]));
        pos += lt;
        let rest = &s[pos..];
        if rest.starts_with("</") {
            let end = rest.find('>')?;
            if rest[2..end].trim() != name {
                return None;
            }
            return Some((el, pos + end + 1));
        } else if rest.starts_with("<!--") {
            let end = rest.find("-->")?;
            pos += end + 3;
        } else if rest.starts_with("<![CDATA[") {
            let end = rest.find("]]>")?;
            el.text.push_str(&rest[9..end]);
            pos += end + 3;
        } else {
            let (child, used) = parse_element(rest)?;
            el.children.push(child);
            pos += used;
        }
    }
}

/// Pull the next item out of `buf`, removing what it consumed. `Err` for malformed input.
pub fn next_item(buf: &mut String) -> Result<Option<Item>, String> {
    loop {
        let trimmed = buf.trim_start();
        let skipped = buf.len() - trimmed.len();
        if skipped > 0 {
            buf.drain(..skipped);
        }
        if buf.is_empty() {
            return Ok(None);
        }
        if !buf.starts_with('<') {
            return Err("text outside of a stanza".into());
        }
        if buf.starts_with("<?") {
            match buf.find("?>") {
                Some(e) => {
                    buf.drain(..e + 2);
                    continue;
                }
                None => return Ok(None),
            }
        }
        if buf.starts_with("<!--") {
            match buf.find("-->") {
                Some(e) => {
                    buf.drain(..e + 3);
                    continue;
                }
                None => return Ok(None),
            }
        }
        if buf.starts_with("</") {
            return match buf.find('>') {
                Some(e) => {
                    let name = buf[2..e].trim().to_string();
                    buf.drain(..e + 1);
                    if name == "stream:stream" { Ok(Some(Item::StreamEnd)) } else { Err("unexpected closing tag".into()) }
                }
                None => Ok(None),
            };
        }
        if buf.starts_with("<stream:stream") {
            return Ok(start_tag(buf).map(|(_, attrs, _, len)| {
                buf.drain(..len);
                Item::StreamStart(attrs)
            }));
        }
        if buf.len() > 1 << 20 {
            return Err("stanza too large".into());
        }
        return Ok(parse_element(buf).map(|(el, used)| {
            buf.drain(..used);
            Item::Stanza(el)
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entities() {
        assert_eq!(unescape("a &lt;b&gt; &amp; &#65;&#x42; &quot;&apos;"), "a <b> & AB \"'");
        assert_eq!(unescape(&escape("<x a='1'> & \"q\"")), "<x a='1'> & \"q\"");
        assert_eq!(unescape("broken &amp"), "broken &amp");
    }

    #[test]
    fn stream_items_arrive_incrementally() {
        let mut b = String::from("<?xml version='1.0'?><stream:stream to='d' xmlns='jabber:client' version='1.0'><message to='a@d' type='chat'><bo");
        match next_item(&mut b).unwrap().unwrap() {
            Item::StreamStart(a) => assert!(a.iter().any(|(k, v)| k == "to" && v == "d")),
            x => panic!("{x:?}"),
        }
        assert_eq!(next_item(&mut b).unwrap(), None, "waits for the rest");
        b.push_str("dy>hi &amp; bye</body><!-- c --><x/></message><presence/></stream:stream>");
        let Item::Stanza(m) = next_item(&mut b).unwrap().unwrap() else { panic!() };
        assert_eq!(m.name, "message");
        assert_eq!(m.attr("to"), Some("a@d"));
        assert_eq!(m.child("body").unwrap().text, "hi & bye");
        assert!(m.child("x").is_some());
        let Item::Stanza(p) = next_item(&mut b).unwrap().unwrap() else { panic!() };
        assert_eq!(p.name, "presence");
        assert_eq!(next_item(&mut b).unwrap(), Some(Item::StreamEnd));
        assert_eq!(next_item(&mut b).unwrap(), None);
    }

    #[test]
    fn rejects_garbage() {
        assert!(next_item(&mut "hello".to_string()).is_err());
        assert!(next_item(&mut "</foo>".to_string()).is_err());
        let mut mismatched = "<a><b></a>".to_string();
        assert_eq!(next_item(&mut mismatched).unwrap(), None);
    }
}
