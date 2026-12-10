//! A WebSocket (RFC 6455) to TCP bridge: what noVNC needs between the browser and a VNC server.
//! Binary frames only, no extensions, no fragmentation of outgoing frames.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::thread::JoinHandle;
use std::time::Duration;

use utils::Shutdown;

pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 20];
    for (i, x) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&x.to_be_bytes());
    }
    out
}

pub fn base64(data: &[u8]) -> String {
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

/// `Sec-WebSocket-Accept` for a client key.
pub fn accept_key(key: &str) -> String {
    base64(&sha1(format!("{}258EAFA5-E914-47DA-95CA-C5AB0DC85B11", key.trim()).as_bytes()))
}

/// A server frame (unmasked).
pub fn frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut f = vec![0x80 | opcode];
    match payload.len() {
        n if n < 126 => f.push(n as u8),
        n if n <= 0xffff => {
            f.push(126);
            f.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            f.push(127);
            f.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    f.extend_from_slice(payload);
    f
}

/// Read one frame: `(opcode, unmasked payload)`. Fragments are not reassembled (noVNC does not send them).
pub fn read_frame(s: &mut impl Read) -> std::io::Result<(u8, Vec<u8>)> {
    let mut h = [0u8; 2];
    s.read_exact(&mut h)?;
    let opcode = h[0] & 0x0f;
    let masked = h[1] & 0x80 != 0;
    let mut len = (h[1] & 0x7f) as u64;
    if len == 126 {
        let mut b = [0u8; 2];
        s.read_exact(&mut b)?;
        len = u16::from_be_bytes(b) as u64;
    } else if len == 127 {
        let mut b = [0u8; 8];
        s.read_exact(&mut b)?;
        len = u64::from_be_bytes(b);
    }
    if len > 16 << 20 {
        return Err(std::io::Error::other("frame too large"));
    }
    let mut mask = [0u8; 4];
    if masked {
        s.read_exact(&mut mask)?;
    }
    let mut p = vec![0u8; len as usize];
    s.read_exact(&mut p)?;
    if masked {
        for (i, b) in p.iter_mut().enumerate() {
            *b ^= mask[i % 4];
        }
    }
    Ok((opcode, p))
}

fn handshake(s: &mut TcpStream) -> std::io::Result<()> {
    let mut buf = Vec::new();
    let mut b = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        s.read_exact(&mut b)?;
        buf.push(b[0]);
        if buf.len() > 16384 {
            return Err(std::io::Error::other("handshake too large"));
        }
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    let key = text
        .lines()
        .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("sec-websocket-key")).map(|(_, v)| v.trim().to_string()))
        .ok_or_else(|| std::io::Error::other("not a websocket upgrade"))?;
    write!(s, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", accept_key(&key))
}

/// Bridge one accepted client to `target`.
pub fn bridge(mut client: TcpStream, target: SocketAddr) -> std::io::Result<()> {
    client.set_read_timeout(Some(Duration::from_secs(10)))?;
    handshake(&mut client)?;
    client.set_read_timeout(None)?;
    let tcp = TcpStream::connect_timeout(&target, Duration::from_secs(5))?;
    let (mut tcp_r, mut tcp_w) = (tcp.try_clone()?, tcp);
    let mut ws_w = client.try_clone()?;
    // server -> browser
    let t = std::thread::spawn(move || {
        let mut buf = [0u8; 16384];
        while let Ok(n) = tcp_r.read(&mut buf) {
            if n == 0 || ws_w.write_all(&frame(2, &buf[..n])).is_err() {
                break;
            }
        }
        let _ = ws_w.shutdown(std::net::Shutdown::Both);
    });
    // browser -> server
    let mut ws_r = client.try_clone()?;
    loop {
        match read_frame(&mut ws_r) {
            Ok((0x1, p)) | Ok((0x2, p)) | Ok((0x0, p)) => {
                if tcp_w.write_all(&p).is_err() {
                    break;
                }
            }
            Ok((0x9, p)) => {
                let _ = client.write_all(&frame(0xA, &p));
            }
            Ok((0x8, _)) | Err(_) => break,
            Ok(_) => {}
        }
    }
    let _ = tcp_w.shutdown(std::net::Shutdown::Both);
    let _ = client.shutdown(std::net::Shutdown::Both);
    let _ = t.join();
    Ok(())
}

/// The listener thread of the proxy.
pub struct WsProxy {
    pub addr: SocketAddr,
    handle: JoinHandle<()>,
}

impl WsProxy {
    pub fn start(listen: &str, target: SocketAddr, shutdown: &Shutdown) -> std::io::Result<WsProxy> {
        let l = TcpListener::bind(listen)?;
        l.set_nonblocking(true)?;
        let addr = l.local_addr()?;
        let sd = shutdown.clone();
        let handle = std::thread::spawn(move || {
            while !sd.is_triggered() {
                match l.accept() {
                    Ok((s, _)) => {
                        let _ = s.set_nonblocking(false);
                        let _ = std::thread::Builder::new().spawn(move || {
                            let _ = bridge(s, target);
                        });
                    }
                    Err(_) => {
                        sd.sleep(Duration::from_millis(25));
                    }
                }
            }
        });
        Ok(WsProxy { addr, handle })
    }
    pub fn join(self) {
        let _ = self.handle.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_vectors() {
        // RFC 3174 / FIPS 180 test vectors
        assert_eq!(utils::text::to_hex(&sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(utils::text::to_hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        // RFC 6455 section 1.3
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }

    #[test]
    fn frames_round_trip() {
        for n in [0usize, 5, 125, 126, 70000] {
            let p = vec![9u8; n];
            let (op, got) = read_frame(&mut &frame(2, &p)[..]).unwrap();
            assert_eq!((op, got), (2, p));
        }
    }

    #[test]
    fn bridges_a_websocket_client_to_tcp() {
        // a fake VNC server answering "RFB 003.008\n" and echoing
        let vnc = TcpListener::bind("127.0.0.1:0").unwrap();
        let target = vnc.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut s, _) = vnc.accept().unwrap();
            s.write_all(b"RFB 003.008\n").unwrap();
            let mut b = [0u8; 64];
            while let Ok(n) = s.read(&mut b) {
                if n == 0 || s.write_all(&b[..n]).is_err() {
                    break;
                }
            }
        });
        let sd = Shutdown::new();
        let p = WsProxy::start("127.0.0.1:0", target, &sd).unwrap();
        let mut c = TcpStream::connect(p.addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(b"GET / HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n").unwrap();
        let mut head = Vec::new();
        let mut one = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            c.read_exact(&mut one).unwrap();
            head.push(one[0]);
        }
        let head = String::from_utf8(head).unwrap();
        assert!(head.starts_with("HTTP/1.1 101") && head.contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="), "{head}");
        let (op, hello) = read_frame(&mut c).unwrap();
        assert_eq!((op, hello.as_slice()), (2, &b"RFB 003.008\n"[..]));
        // client frames are masked
        let mask = [1u8, 2, 3, 4];
        let msg = b"RFB 003.008\n".to_vec();
        let mut f = vec![0x82, 0x80 | msg.len() as u8];
        f.extend_from_slice(&mask);
        f.extend(msg.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        c.write_all(&f).unwrap();
        let (_, echo) = read_frame(&mut c).unwrap();
        assert_eq!(echo, msg);
        sd.trigger();
    }
}
