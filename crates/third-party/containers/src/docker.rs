//! The Docker Engine API behind a transport that is either the local unix socket or a node tunnel.

use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::Duration;

use node::Node;
use utils::{Value, json_obj};

use crate::http::{HttpResponse, demux_logs, exchange};

pub const DEFAULT_SOCKET: &str = "/var/run/docker.sock";

/// Where Docker API requests go. The wire format is always the plain Docker one (method, path,
/// json body), so the same commands work locally and through a node.
pub trait DockerTransport: Send + Sync {
    fn send(&self, method: &str, path: &str, body: &[u8]) -> Result<HttpResponse, String>;
    /// Human readable target (`unix:/var/run/docker.sock`, `node:<id>`).
    fn describe(&self) -> String;
}

/// The docker daemon on this machine.
pub struct UnixTransport {
    pub path: String,
    pub timeout: Duration,
}

impl UnixTransport {
    pub fn new(path: &str) -> UnixTransport {
        UnixTransport { path: path.into(), timeout: Duration::from_secs(120) }
    }
}

impl DockerTransport for UnixTransport {
    fn send(&self, method: &str, path: &str, body: &[u8]) -> Result<HttpResponse, String> {
        let mut s = UnixStream::connect(&self.path).map_err(|e| format!("docker socket {}: {e}", self.path))?;
        let _ = s.set_read_timeout(Some(self.timeout));
        let _ = s.set_write_timeout(Some(self.timeout));
        exchange(&mut s, method, path, body)
    }
    fn describe(&self) -> String {
        format!("unix:{}", self.path)
    }
}

/// The docker daemon of another node: the request is wrapped in a node call (service `docker`,
/// method `request`) and the peer runs it against its own socket.
pub struct NodeTransport {
    pub node: Arc<Node>,
    /// Target node id; `None` = any peer with the `docker` role.
    pub target: Option<String>,
    pub timeout: Duration,
}

impl DockerTransport for NodeTransport {
    fn send(&self, method: &str, path: &str, body: &[u8]) -> Result<HttpResponse, String> {
        let req = json_obj! {"method" => method, "path" => path, "body" => String::from_utf8_lossy(body).into_owned()};
        let v = match &self.target {
            Some(t) => self.node.call_timeout(t, "docker", "request", req, self.timeout)?,
            None => self.node.call_role("docker", "docker", "request", req)?,
        };
        Ok(HttpResponse {
            status: v.get("status").and_then(|s| s.as_u64()).unwrap_or(502) as u16,
            headers: vec![],
            body: v.get("body").and_then(|b| b.as_str()).unwrap_or("").as_bytes().to_vec(),
        })
    }
    fn describe(&self) -> String {
        format!("node:{}", self.target.as_deref().unwrap_or("*"))
    }
}

/// A firewall rule for docker requests arriving from other nodes. First match wins; no match
/// allows only [`SAFE_PREFIXES`]. (The mesh does not tell a service who is calling, so rules cannot
/// be limited to one peer.)
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub allow: bool,
    /// `*` or an http method.
    pub method: String,
    /// Path prefix such as `/containers/json`.
    pub prefix: String,
}

pub const SAFE_PREFIXES: &[&str] = &["/_ping", "/version", "/info", "/containers", "/images", "/networks", "/volumes"];

pub fn rule_allows(rules: &[Rule], method: &str, path: &str) -> bool {
    let path = path.split('?').next().unwrap_or("");
    if path.contains("..") {
        return false;
    }
    for r in rules {
        if (r.method == "*" || r.method.eq_ignore_ascii_case(method)) && path.starts_with(&r.prefix) {
            return r.allow;
        }
    }
    SAFE_PREFIXES.iter().any(|p| path == *p || path.starts_with(&format!("{p}/")))
}

/// Answer a wrapped request from another node (register this as the `docker` service).
pub fn serve_request(local: &dyn DockerTransport, rules: &[Rule], method: &str, body: &Value) -> Result<Value, String> {
    if method != "request" {
        return Err(format!("unknown method `{method}`"));
    }
    let m = body.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let p = body.get("path").and_then(|v| v.as_str()).ok_or("path is required")?;
    let b = body.get("body").and_then(|v| v.as_str()).unwrap_or("");
    if !rule_allows(rules, m, p) {
        return Err(format!("firewall: {m} {p} is not allowed"));
    }
    let r = local.send(m, p, b.as_bytes())?;
    Ok(json_obj! {"status" => r.status as i64, "body" => r.body_str()})
}

/// Convenience calls.
#[derive(Clone)]
pub struct Docker {
    pub transport: Arc<dyn DockerTransport>,
}

fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/:".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// Container ids and names go into URL paths: letters, digits and `_.-` only.
pub fn valid_ref(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

impl Docker {
    pub fn new(t: Arc<dyn DockerTransport>) -> Docker {
        Docker { transport: t }
    }
    pub fn local(socket: &str) -> Docker {
        Docker::new(Arc::new(UnixTransport::new(socket)))
    }

    fn call(&self, method: &str, path: &str, body: &[u8]) -> Result<HttpResponse, String> {
        let r = self.transport.send(method, path, body)?;
        if r.status >= 400 {
            let msg = utils::json::parse(&r.body_str())
                .ok()
                .and_then(|v| v.get("message").and_then(|m| m.as_str().map(String::from)))
                .unwrap_or_else(|| r.body_str());
            return Err(format!("docker {}: {}", r.status, msg.trim()));
        }
        Ok(r)
    }
    fn json(&self, method: &str, path: &str, body: &[u8]) -> Result<Value, String> {
        let r = self.call(method, path, body)?;
        if r.body.is_empty() {
            return Ok(Value::Null);
        }
        utils::json::parse(&r.body_str()).map_err(|e| format!("bad json from docker: {e:?}"))
    }

    pub fn ping(&self) -> Result<(), String> {
        self.call("GET", "/_ping", b"").map(|_| ())
    }
    pub fn version(&self) -> Result<Value, String> {
        self.json("GET", "/version", b"")
    }
    pub fn info(&self) -> Result<Value, String> {
        self.json("GET", "/info", b"")
    }
    pub fn containers(&self, all: bool) -> Result<Vec<Value>, String> {
        Ok(self.json("GET", &format!("/containers/json?all={}", all as u8), b"")?.as_array().cloned().unwrap_or_default())
    }
    pub fn inspect(&self, id: &str) -> Result<Value, String> {
        ref_ok(id)?;
        self.json("GET", &format!("/containers/{id}/json"), b"")
    }
    pub fn start(&self, id: &str) -> Result<(), String> {
        ref_ok(id)?;
        self.call("POST", &format!("/containers/{id}/start"), b"").map(|_| ())
    }
    pub fn stop(&self, id: &str) -> Result<(), String> {
        ref_ok(id)?;
        self.call("POST", &format!("/containers/{id}/stop"), b"").map(|_| ())
    }
    pub fn restart(&self, id: &str) -> Result<(), String> {
        ref_ok(id)?;
        self.call("POST", &format!("/containers/{id}/restart"), b"").map(|_| ())
    }
    pub fn remove(&self, id: &str, force: bool) -> Result<(), String> {
        ref_ok(id)?;
        self.call("DELETE", &format!("/containers/{id}?force={}", force as u8), b"").map(|_| ())
    }
    pub fn logs(&self, id: &str, tail: usize) -> Result<String, String> {
        ref_ok(id)?;
        let r = self.call("GET", &format!("/containers/{id}/logs?stdout=1&stderr=1&tail={tail}"), b"")?;
        Ok(demux_logs(&r.body))
    }
    /// Create a container; returns its id.
    pub fn create(&self, image: &str, name: Option<&str>, cmd: &[String], env: &[String], labels: &[(String, String)]) -> Result<String, String> {
        if image.trim().is_empty() {
            return Err("image is required".into());
        }
        let mut body = json_obj! {"Image" => image};
        if !cmd.is_empty() {
            body.set("Cmd", cmd.to_vec());
        }
        if !env.is_empty() {
            body.set("Env", env.to_vec());
        }
        if !labels.is_empty() {
            let mut l = Value::object();
            for (k, v) in labels {
                l.set(k.clone(), v.clone());
            }
            body.set("Labels", l);
        }
        let path = match name {
            Some(n) => {
                ref_ok(n)?;
                format!("/containers/create?name={n}")
            }
            None => "/containers/create".into(),
        };
        let v = self.json("POST", &path, body.to_json().as_bytes())?;
        v.get("Id").and_then(|i| i.as_str()).map(String::from).ok_or_else(|| "docker did not return an id".into())
    }
    pub fn pull(&self, image: &str) -> Result<(), String> {
        if image.trim().is_empty() {
            return Err("image is required".into());
        }
        let (name, tag) = match image.rsplit_once(':') {
            Some((n, t)) if !t.contains('/') => (n, t),
            _ => (image, "latest"),
        };
        self.call("POST", &format!("/images/create?fromImage={}&tag={}", enc(name), enc(tag)), b"").map(|_| ())
    }
    pub fn images(&self) -> Result<Vec<Value>, String> {
        Ok(self.json("GET", "/images/json", b"")?.as_array().cloned().unwrap_or_default())
    }
    pub fn networks(&self) -> Result<Vec<Value>, String> {
        Ok(self.json("GET", "/networks", b"")?.as_array().cloned().unwrap_or_default())
    }
    pub fn create_network(&self, name: &str, labels: &[(String, String)]) -> Result<(), String> {
        ref_ok(name)?;
        let mut l = Value::object();
        for (k, v) in labels {
            l.set(k.clone(), v.clone());
        }
        let body = json_obj! {"Name" => name, "Labels" => l};
        self.call("POST", "/networks/create", body.to_json().as_bytes()).map(|_| ())
    }
    /// The container's filesystem as a tar archive.
    pub fn export(&self, id: &str) -> Result<Vec<u8>, String> {
        ref_ok(id)?;
        Ok(self.call("GET", &format!("/containers/{id}/export"), b"")?.body)
    }
}

fn ref_ok(s: &str) -> Result<(), String> {
    if valid_ref(s) { Ok(()) } else { Err(format!("`{s}` is not a valid container id or name")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;

    /// A fake docker: answers each connection with `reply(request_head_and_body)`.
    pub fn fake_docker(dir: &std::path::Path, reply: impl Fn(&str) -> Vec<u8> + Send + 'static) -> String {
        let path = dir.join("docker.sock");
        let l = UnixListener::bind(&path).unwrap();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { return };
                // read the head, then as much body as Content-Length announces
                let mut data = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = s.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    data.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&data).into_owned();
                    if let Some(h) = text.find("\r\n\r\n") {
                        let want = text[..h]
                            .lines()
                            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()))
                            .unwrap_or(0);
                        if data.len() >= h + 4 + want {
                            break;
                        }
                    }
                }
                let req = String::from_utf8_lossy(&data).into_owned();
                let _ = s.write_all(&reply(&req));
            }
        });
        path.to_string_lossy().into_owned()
    }

    fn http(status: &str, body: &str) -> Vec<u8> {
        format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("tunic-containers-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn client_talks_to_a_unix_socket() {
        let d = tmp("sock");
        let sock = fake_docker(&d, |req| {
            let first = req.lines().next().unwrap_or("");
            if first.starts_with("GET /_ping") {
                http("200 OK", "OK")
            } else if first.starts_with("GET /containers/json?all=1") {
                http("200 OK", r#"[{"Id":"abc123","Names":["/web"],"Image":"nginx","State":"running","Status":"Up 2 hours"}]"#)
            } else if first.starts_with("POST /containers/create?name=web2") {
                assert!(req.contains(r#""Image":"nginx""#), "{req}");
                http("201 Created", r#"{"Id":"def456","Warnings":[]}"#)
            } else if first.starts_with("POST /containers/abc123/start") {
                http("204 No Content", "")
            } else if first.starts_with("POST /containers/nope/stop") {
                http("404 Not Found", r#"{"message":"No such container: nope"}"#)
            } else if first.starts_with("GET /containers/abc123/logs") {
                let mut f = vec![1, 0, 0, 0, 0, 0, 0, 6];
                f.extend(b"hello\n");
                let mut r = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", f.len()).into_bytes();
                r.extend(f);
                r
            } else {
                http("500 Internal Server Error", r#"{"message":"unexpected"}"#)
            }
        });
        let dk = Docker::local(&sock);
        dk.ping().unwrap();
        let cs = dk.containers(true).unwrap();
        assert_eq!(cs[0].get("Image").unwrap().as_str(), Some("nginx"));
        assert_eq!(dk.create("nginx", Some("web2"), &[], &[], &[]).unwrap(), "def456");
        dk.start("abc123").unwrap();
        assert_eq!(dk.stop("nope").unwrap_err(), "docker 404: No such container: nope");
        assert_eq!(dk.logs("abc123", 10).unwrap(), "hello\n");
        assert!(dk.start("../etc").is_err(), "ids cannot escape the path");
        assert!(Docker::local("/nonexistent/docker.sock").ping().is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    struct Fake;
    impl DockerTransport for Fake {
        fn send(&self, m: &str, p: &str, _: &[u8]) -> Result<HttpResponse, String> {
            Ok(HttpResponse { status: 200, headers: vec![], body: format!("{m} {p}").into_bytes() })
        }
        fn describe(&self) -> String {
            "fake".into()
        }
    }

    #[test]
    fn node_service_applies_the_firewall() {
        let rules = vec![
            Rule { allow: false, method: "DELETE".into(), prefix: "/containers".into() },
            Rule { allow: true, method: "*".into(), prefix: "/exec".into() },
        ];
        let call = |m: &str, p: &str| serve_request(&Fake, &rules, "request", &json_obj! {"method" => m, "path" => p});
        let ok = call("GET", "/containers/json").unwrap();
        assert_eq!(ok.get("body").unwrap().as_str(), Some("GET /containers/json"));
        assert!(call("DELETE", "/containers/abc").is_err(), "explicit deny");
        assert!(call("POST", "/exec/x").is_ok(), "explicit allow beyond the defaults");
        assert!(call("POST", "/swarm/init").is_err(), "not in the safe list");
        assert!(call("GET", "/containers/../etc").is_err());
        assert!(serve_request(&Fake, &rules, "other", &Value::Null).is_err());
    }
}
