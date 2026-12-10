use std::sync::{Arc, Mutex};

use database::ContextDb;
use element::{Page, area, button, field, form, heading, table, text};
use node::ContextNode;
use router::{FeatureTrait, Request, Response, Router};
use user::Users;
use utils::{Context, Setting, Value, json_obj};

use crate::docker::{Docker, DockerTransport, NodeTransport, Rule, UnixTransport, serve_request};
use crate::support::{self, Store, body_value, done, err, str_of};
use crate::{BackupSink, DEFAULT_SOCKET, DirSink, backup_container};

/// What start found out, and the pieces the dashboard and API use.
#[derive(Clone)]
pub struct ContainersRuntime {
    pub store: Store,
    pub local: Docker,
    pub node: Option<Arc<node::Node>>,
    pub available: Arc<Mutex<Result<String, String>>>,
    pub backup_dir: Option<String>,
}

impl ContainersRuntime {
    /// Docker of a host record id (`local` = this node).
    pub fn docker_for(&self, host: &str) -> Result<Docker, String> {
        if host.is_empty() || host == "local" {
            return Ok(self.local.clone());
        }
        let h = self.store.get("host", host).ok_or_else(|| format!("unknown host `{host}`"))?;
        match str_of(&h, "kind").as_str() {
            "node" => {
                let node = self.node.clone().ok_or("hosts of kind node need the node feature")?;
                let t = str_of(&h, "node");
                Ok(Docker::new(Arc::new(NodeTransport {
                    node,
                    target: (!t.is_empty()).then_some(t),
                    timeout: std::time::Duration::from_secs(60),
                })))
            }
            "socket" => Ok(Docker::local(&str_of(&h, "socket"))),
            k => Err(format!("host `{host}` has unknown kind `{k}`")),
        }
    }
    pub fn rules(&self) -> Vec<Rule> {
        let mut v: Vec<(i64, Rule)> = self
            .store
            .records("firewall")
            .into_iter()
            .map(|(_, r)| {
                (
                    r.get("order").and_then(|o| o.as_i64()).unwrap_or(0),
                    Rule {
                        allow: str_of(&r, "action") != "deny",
                        method: Some(str_of(&r, "method")).filter(|m| !m.is_empty()).unwrap_or_else(|| "*".into()),
                        prefix: str_of(&r, "prefix"),
                    },
                )
            })
            .collect();
        v.sort_by_key(|(o, _)| *o);
        v.into_iter().map(|(_, r)| r).collect()
    }
}

pub struct ContainersFeature;

impl FeatureTrait for ContainersFeature {
    fn name(&self) -> &str {
        "containers"
    }
    fn description(&self) -> &str {
        "docker management dashboard (Proxmox style): hosts, access control, subnets, backups"
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("containers.scope", Some("containers"), "database scope this feature stores its data in"),
            Setting::str("containers.socket", Some(DEFAULT_SOCKET), "docker unix socket"),
            Setting::str("containers.token", None, "access token when the user feature is not running"),
            Setting::bool("containers.serve-node", false, "let other nodes use this node's docker through the mesh (needs the node)"),
            Setting::str("containers.backup-dir", None, "directory for container backups (default: <data.dir>/container-backups)"),
        ]
    }
    fn wants_node(&self, c: &utils::Config) -> bool {
        c.bool("containers.serve-node")
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        let socket = ctx.config.str("containers.socket").unwrap_or_else(|| DEFAULT_SOCKET.into());
        let local = Docker::local(&socket);
        let avail = match local.ping() {
            Ok(()) => Ok(local.version().ok().and_then(|v| v.get("Version").and_then(|x| x.as_str().map(String::from))).unwrap_or_default()),
            Err(e) => Err(e),
        };
        let store = Store { db: ctx.scope("containers", "containers")? };
        let node = ctx.node();
        let backup_dir = ctx.config.str("containers.backup-dir").or_else(|| {
            Some(format!("{}/container-backups", ctx.config.str("data.dir").unwrap_or_else(|| "data".into())))
        });
        let rt = ContainersRuntime { store, local: local.clone(), node: node.clone(), available: Arc::new(Mutex::new(avail)), backup_dir };
        if ctx.config.bool("containers.serve-node") {
            let node = node.ok_or("containers.serve-node needs the node")?;
            let (rt2, t) = (rt.clone(), Arc::new(UnixTransport::new(&socket)));
            node.register_service("docker", move |m, b| serve_request(&*t as &dyn DockerTransport, &rt2.rules(), m, &b));
            node.add_role("docker");
        }
        ctx.provide(rt);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        match ctx.get::<ContainersRuntime>() {
            Some(rt) => ui(rt, support::guard(ctx, "containers")),
            None => Router::new(),
        }
    }
    fn api(&self, ctx: &Context) -> Router {
        match ctx.get::<ContainersRuntime>() {
            Some(rt) => api(rt, ctx.get::<Users>(), support::guard(ctx, "containers")),
            None => Router::new(),
        }
    }
}

fn s(v: &Value, k: &str) -> String {
    str_of(v, k)
}

fn short(id: &str) -> String {
    id.chars().take(12).collect()
}

/// Dashboard at `/containers`.
pub fn ui(rt: ContainersRuntime, g: support::Guard) -> Router {
    let page = support::guarded(&g, move |req: &Request| {
        let host = req.query_param("host").unwrap_or("local").to_string();
        let mut p = Page::new("Containers").add(heading(1, "Containers"));
        let avail = rt.available.lock().map(|a| a.clone()).unwrap_or(Err("poisoned".into()));
        p = p.add(text(match &avail {
            Ok(v) => format!("docker {v} at {}", rt.local.transport.describe()),
            Err(e) => format!("docker is not available on this node: {e}"),
        }));
        match rt.docker_for(&host).and_then(|d| d.containers(true)) {
            Ok(cs) => {
                let rows: Vec<Vec<String>> = cs
                    .iter()
                    .map(|c| {
                        vec![
                            short(&s(c, "Id")),
                            c.get("Names").and_then(|n| n.as_array()).and_then(|n| n.first()).and_then(|n| n.as_str()).unwrap_or("").trim_start_matches('/').to_string(),
                            s(c, "Image"),
                            s(c, "State"),
                            s(c, "Status"),
                        ]
                    })
                    .collect();
                p = p.add(heading(2, format!("Containers on {host}"))).add(table(["Id", "Name", "Image", "State", "Status"], rows));
            }
            Err(e) => p = p.add(text(format!("cannot list containers on {host}: {e}"))),
        }
        p = p.add(heading(2, "Run a container")).add(form(
            format!("/containers/create?host={host}"),
            [field("Image", "image", ""), field("Name", "name", ""), button("Create")],
        ));
        let hosts: Vec<Vec<String>> = rt.store.records("host").iter().map(|(id, h)| vec![id.clone(), s(h, "kind"), s(h, "node"), s(h, "socket")]).collect();
        p = p.add(heading(2, "Hosts")).add(table(["Id", "Kind", "Node", "Socket"], hosts)).add(form(
            "/containers/hosts",
            [field("Id", "id", ""), field("Kind (node/socket)", "kind", "node"), field("Node id", "node", ""), field("Socket", "socket", ""), button("Add host")],
        ));
        let acl: Vec<Vec<String>> = rt.store.records("acl").iter().map(|(id, a)| vec![id.clone(), s(a, "actions")]).collect();
        p = p.add(heading(2, "Access")).add(table(["User", "Actions"], acl)).add(form(
            "/containers/acl",
            [field("User", "id", ""), field("Actions (list,start,stop,create,remove or *)", "actions", "list"), button("Save")],
        ));
        let fw: Vec<Vec<String>> = rt.store.records("firewall").iter().map(|(id, r)| vec![id.clone(), s(r, "action"), s(r, "method"), s(r, "prefix")]).collect();
        p = p.add(heading(2, "Firewall (requests from other nodes)")).add(table(["Id", "Action", "Method", "Prefix"], fw)).add(form(
            "/containers/firewall",
            [field("Id", "id", ""), field("Action (allow/deny)", "action", "deny"), field("Method", "method", "*"), field("Prefix", "prefix", "/containers"), button("Save rule")],
        ));
        let sn: Vec<Vec<String>> = rt.store.records("subnet").iter().map(|(id, r)| vec![id.clone(), s(r, "nodes")]).collect();
        p = p.add(heading(2, "Subnets (by node id)")).add(table(["Name", "Nodes"], sn)).add(form(
            "/containers/subnets",
            [field("Name", "id", ""), area("Node ids (comma separated)", "nodes", ""), button("Save subnet")],
        ));
        Response::page(req, &p)
    });
    Router::new().get("/", page).tag("containers/admin")
}

#[cfg(test)]
const ACTIONS: &[&str] = &["list", "inspect", "logs", "start", "stop", "restart", "remove", "create", "pull", "backup", "manage"];

/// json API at `/containers`.
pub fn api(rt: ContainersRuntime, users: Option<Users>, g: support::Guard) -> Router {
    // admins (or the token) may do everything; other users need an `acl` entry naming the action
    let auth = {
        let (rt, g) = (rt.clone(), g.clone());
        Arc::new(move |req: &Request, action: &str| -> Option<Response> {
            let denied = g(req)?;
            let (Some(u), 403) = (&users, denied.status) else { return Some(denied) };
            let me = u.from_request(req)?; // unreachable denial path: unauthenticated were 401
            let ok = rt.store.get("acl", &me.username).is_some_and(|a| {
                let acts = s(&a, "actions");
                acts.split(',').map(str::trim).any(|x| x == "*" || x == action)
            });
            (!ok).then(Response::forbidden)
        })
    };
    let mut r = Router::new();

    macro_rules! route {
        ($method:ident, $path:expr, $action:expr, $f:expr) => {{
            let (a, rt) = (auth.clone(), rt.clone());
            let f: fn(&ContainersRuntime, &Request) -> Result<Value, String> = $f;
            r = r.$method($path, move |req: &Request| -> Response {
                if let Some(d) = a(req, $action) {
                    return d;
                }
                match f(&rt, req) {
                    Ok(v) => done(req, "/containers", v),
                    Err(e) => err(e),
                }
            }).tag("containers/apis");
        }};
    }
    fn host(req: &Request) -> &str {
        req.query_param("host").unwrap_or("local")
    }
    fn id_of(req: &Request) -> String {
        let b = body_value(req);
        Some(s(&b, "id")).filter(|x| !x.is_empty()).or_else(|| req.query_param("id").map(String::from)).unwrap_or_default()
    }

    route!(get, "/status", "list", |rt, _| {
        let a = rt.available.lock().map(|a| a.clone()).unwrap_or(Err("poisoned".into()));
        Ok(json_obj! {"available" => a.is_ok(), "version" => a.clone().unwrap_or_default(), "reason" => a.err().unwrap_or_default(), "transport" => rt.local.transport.describe()})
    });
    route!(get, "/list", "list", |rt, req| {
        Ok(json_obj! {"containers" => rt.docker_for(host(req))?.containers(req.query_param("all") != Some("0"))?})
    });
    route!(get, "/inspect", "inspect", |rt, req| rt.docker_for(host(req))?.inspect(&id_of(req)));
    route!(get, "/logs", "logs", |rt, req| {
        let tail = req.query_param("tail").and_then(|t| t.parse().ok()).unwrap_or(100).min(10_000);
        Ok(json_obj! {"logs" => rt.docker_for(host(req))?.logs(&id_of(req), tail)?})
    });
    route!(post, "/start", "start", |rt, req| rt.docker_for(host(req))?.start(&id_of(req)).map(|_| json_obj! {"ok" => true}));
    route!(post, "/stop", "stop", |rt, req| rt.docker_for(host(req))?.stop(&id_of(req)).map(|_| json_obj! {"ok" => true}));
    route!(post, "/restart", "restart", |rt, req| rt.docker_for(host(req))?.restart(&id_of(req)).map(|_| json_obj! {"ok" => true}));
    route!(post, "/remove", "remove", |rt, req| {
        let force = support::bool_of(&body_value(req), "force");
        rt.docker_for(host(req))?.remove(&id_of(req), force).map(|_| json_obj! {"ok" => true})
    });
    route!(post, "/create", "create", |rt, req| {
        let b = body_value(req);
        let list = |k: &str| -> Vec<String> {
            match b.get(k) {
                Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
                Some(Value::Str(t)) => t.split_whitespace().map(String::from).collect(),
                _ => vec![],
            }
        };
        let name = s(&b, "name");
        let id = rt.docker_for(host(req))?.create(&s(&b, "image"), Some(name.as_str()).filter(|n| !n.is_empty()), &list("cmd"), &list("env"), &[])?;
        if support::bool_of(&b, "start") {
            rt.docker_for(host(req))?.start(&id)?;
        }
        Ok(json_obj! {"id" => id})
    });
    route!(post, "/pull", "pull", |rt, req| rt.docker_for(host(req))?.pull(&s(&body_value(req), "image")).map(|_| json_obj! {"ok" => true}));
    route!(get, "/images", "list", |rt, req| Ok(json_obj! {"images" => rt.docker_for(host(req))?.images()?}));
    route!(post, "/backup", "backup", |rt, req| {
        let dir = rt.backup_dir.clone().ok_or("no backup directory")?;
        let sink: Box<dyn BackupSink> = Box::new(DirSink(dir.into()));
        let path = backup_container(&rt.docker_for(host(req))?, &id_of(req), &*sink)?;
        Ok(json_obj! {"path" => path})
    });
    route!(get, "/config", "manage", |rt, _| Ok(rt.store.config()));
    route!(post, "/config", "manage", |rt, req| rt.store.patch_config(&body_value(req)));

    // record collections: hosts, acl, firewall, subnets
    for (col, plural, fields) in [
        ("host", "hosts", &["kind", "node", "socket"][..]),
        ("acl", "acl", &["actions"][..]),
        ("firewall", "firewall", &["action", "method", "prefix", "order"][..]),
        ("subnet", "subnets", &["nodes"][..]),
    ] {
        let (a, rt1) = (auth.clone(), rt.clone());
        r = r.get(&format!("/{plural}"), move |req: &Request| -> Response {
            if let Some(d) = a(req, "manage") {
                return d;
            }
            let list: Vec<Value> = rt1.store.records(col).into_iter().map(|(id, mut v)| {
                v.set("id", id);
                v
            }).collect();
            Response::json(&json_obj! {plural => list})
        }).tag("containers/apis");
        let (a, rt2) = (auth.clone(), rt.clone());
        r = r.post(&format!("/{plural}"), move |req: &Request| -> Response {
            if let Some(d) = a(req, "manage") {
                return d;
            }
            let b = body_value(req);
            let id = s(&b, "id");
            if !crate::valid_ref(&id) {
                return err("`id` is required (letters, digits, `_.-`)");
            }
            let mut rec = Value::object();
            for f in fields {
                if let Some(v) = b.get(f) {
                    rec.set(*f, v.clone());
                }
            }
            if let Err(e) = validate(col, &rec) {
                return err(e);
            }
            if let Err(e) = rt2.store.put(col, &id, &rec) {
                return err(e);
            }
            // a subnet is a docker network named after it (labels list the node ids)
            if col == "subnet" {
                let _ = rt2.local.create_network(&format!("tunic-{id}"), &[("tunic.nodes".into(), s(&rec, "nodes"))]);
            }
            done(req, "/containers", json_obj! {"ok" => true})
        }).tag("containers/apis");
        let (a, rt3) = (auth.clone(), rt.clone());
        r = r.post(&format!("/{plural}/delete"), move |req: &Request| -> Response {
            if let Some(d) = a(req, "manage") {
                return d;
            }
            let id = s(&body_value(req), "id");
            done(req, "/containers", json_obj! {"deleted" => rt3.store.delete(col, &id)})
        }).tag("containers/apis");
    }
    r
}

fn validate(col: &str, rec: &Value) -> Result<(), String> {
    match col {
        "host" => match s(rec, "kind").as_str() {
            "node" | "socket" => Ok(()),
            _ => Err("kind must be `node` or `socket`".into()),
        },
        "firewall" => match s(rec, "action").as_str() {
            "allow" | "deny" => Ok(()),
            _ => Err("action must be `allow` or `deny`".into()),
        },
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use database::Database;

    fn rt() -> ContainersRuntime {
        ContainersRuntime {
            store: Store { db: Database::memory().scope("c").unwrap() },
            local: Docker::local("/nonexistent/docker.sock"),
            node: None,
            available: Arc::new(Mutex::new(Err("no docker".into()))),
            backup_dir: None,
        }
    }

    #[test]
    fn api_status_records_and_access() {
        let g: support::Guard = Arc::new(|req: &Request| if req.header("x-token") == Some("t") { None } else { Some(Response::unauthorized()) });
        let r = api(rt(), None, g.clone());
        let auth = |q: Request| q.with_header("x-token", "t");
        assert_eq!(r.handle(Request::get("/status")).status, 401);
        let st = r.handle(auth(Request::get("/status"))).json_body().unwrap();
        assert_eq!(st.get("available").and_then(|a| a.as_bool()), Some(false));
        assert_eq!(r.handle(auth(Request::post("/hosts", r#"{"id":"h1","kind":"bogus"}"#))).status, 400);
        assert_eq!(r.handle(auth(Request::post("/hosts", r#"{"id":"h1","kind":"node","node":"abc"}"#))).status, 200);
        let l = r.handle(auth(Request::get("/hosts"))).json_body().unwrap();
        assert_eq!(l.get("hosts").unwrap().as_array().unwrap().len(), 1);
        // docker is not there: listing fails cleanly with a message
        let e = r.handle(auth(Request::get("/list")));
        assert_eq!(e.status, 400);
        assert!(e.body_str().contains("docker socket"), "{}", e.body_str());
        // host of kind node without a node feature
        assert!(r.handle(auth(Request::get("/list?host=h1"))).body_str().contains("need the node"));
        assert_eq!(r.handle(auth(Request::post("/hosts/delete", r#"{"id":"h1"}"#))).status, 200);
        // firewall rules feed rule_allows in order
        for (id, act, order) in [("a", "deny", 1), ("b", "allow", 2)] {
            let body = format!(r#"{{"id":"{id}","action":"{act}","prefix":"/containers","method":"DELETE","order":{order}}}"#);
            assert_eq!(r.handle(auth(Request::post("/firewall", body))).status, 200);
        }
    }

    #[test]
    fn firewall_records_become_ordered_rules() {
        let rt = rt();
        rt.store.put("firewall", "x", &json_obj! {"action" => "allow", "method" => "", "prefix" => "/exec", "order" => 2}).unwrap();
        rt.store.put("firewall", "y", &json_obj! {"action" => "deny", "method" => "POST", "prefix" => "/containers/create", "order" => 1}).unwrap();
        let rules = rt.rules();
        assert_eq!(rules[0].prefix, "/containers/create");
        assert!(!rules[0].allow && rules[1].allow && rules[1].method == "*");
        let _ = ACTIONS;
    }
}
