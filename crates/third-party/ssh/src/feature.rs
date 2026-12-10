use std::process::{Command, Stdio};
use std::sync::Arc;

use database::{ContextDb, Table, Uuid};
use element::{Page, heading, table, text};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, admin_handler};
use utils::{Context, Setting, json_obj, unix_now};

use crate::*;

pub struct SshState {
    pub hosts: Table<Host>,
    pub audit: Table<Audit>,
    pub client: Option<std::path::PathBuf>,
    pub sshd: bool,
}

fn which(bin: &str) -> Option<std::path::PathBuf> {
    std::env::var_os("PATH")?
        .to_string_lossy()
        .split(':')
        .chain(["/usr/sbin", "/sbin"])
        .map(|d| std::path::PathBuf::from(d).join(bin))
        .find(|p| p.is_file())
}

impl SshState {
    /// Run `command` on `host`; always audited.
    pub fn run(&self, who: &str, host: &Host, command: &str) -> Result<(i64, String, String), String> {
        let allowed = host.allows(command);
        let mut entry = Audit { id: Uuid::new_v4(), at: unix_now(), who: who.into(), host: host.name.clone(), command: command.into(), allowed, exit: -1 };
        let result = if !allowed {
            Err("command is not on the allow-list of this host".to_string())
        } else if let Some(bin) = &self.client {
            Command::new(bin)
                .args(build_args(host, command, None))
                .stdin(Stdio::null())
                .output()
                .map_err(|e| e.to_string())
                .map(|o| (o.status.code().unwrap_or(-1) as i64, String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned()))
        } else {
            Err("no `ssh` client on this node (container fallback is not implemented)".to_string())
        };
        if let Ok((code, _, _)) = &result {
            entry.exit = *code;
        }
        let _ = self.audit.insert(&entry);
        result
    }
}

pub struct SshFeature;

impl FeatureTrait for SshFeature {
    fn name(&self) -> &str {
        "ssh"
    }
    fn description(&self) -> &str {
        "run allow-listed commands on remote hosts through OpenSSH, with an audit log"
    }
    fn mount_point(&self) -> String {
        "/ssh".into()
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![Setting::str("ssh.scope", Some("ssh"), "database scope for hosts and the audit log")]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("ssh")?;
        let db = ctx.scope("ssh", "ssh")?;
        ctx.provide(Arc::new(SshState {
            hosts: Table::new(db.clone()).map_err(|e| e.to_string())?,
            audit: Table::new(db).map_err(|e| e.to_string())?,
            client: which("ssh"),
            sshd: which("sshd").is_some(),
        }));
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        let (Some(st), Some(u)) = (ctx.get::<Arc<SshState>>(), ctx.get::<Users>()) else { return Router::new() };
        Router::new()
            .get(
                "/",
                admin_handler(u, move |req: &Request| {
                    let hosts: Vec<Vec<String>> = st.hosts.all().unwrap_or_default().iter().map(|h| vec![h.name.clone(), format!("{}@{}:{}", h.user, h.address, h.port), h.allowed.join(", ")]).collect();
                    let mut log = st.audit.all().unwrap_or_default();
                    log.sort_by(|a, b| b.at.cmp(&a.at));
                    let rows: Vec<Vec<String>> = log.iter().take(50).map(|a| vec![a.at.to_string(), a.who.clone(), a.host.clone(), a.command.clone(), if a.allowed { a.exit.to_string() } else { "refused".into() }]).collect();
                    let p = Page::new("SSH")
                        .add(heading(1, "SSH"))
                        .add(text(format!("ssh client: {} · sshd: {}", st.client.as_ref().map(|p| p.display().to_string()).unwrap_or("missing".into()), st.sshd)))
                        .add(table(["Host", "Target", "Allowed"], hosts))
                        .add(heading(2, "Audit log"))
                        .add(table(["At", "Who", "Host", "Command", "Exit"], rows));
                    Response::page(req, &p)
                }),
            )
            .tag("ssh/admin")
    }
    fn api(&self, ctx: &Context) -> Router {
        let (Some(st), Some(u)) = (ctx.get::<Arc<SshState>>(), ctx.get::<Users>()) else { return Router::new() };
        let s = st.clone();
        let status = admin_handler(u.clone(), move |_: &Request| {
            Response::json(&json_obj! {"client" => s.client.is_some(), "sshd" => s.sshd, "hosts" => s.hosts.count().unwrap_or(0)})
        });
        let s = st.clone();
        let add = admin_handler(u.clone(), move |req: &Request| {
            let b = match req.json() {
                Ok(b) => b,
                Err(e) => return Response::bad_request(e),
            };
            let g = |k: &str| b.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
            let h = Host {
                id: Uuid::new_v4(),
                name: g("name"),
                address: g("address"),
                port: b.get("port").and_then(|v| v.as_u64()).unwrap_or(22),
                user: g("user"),
                identity_file: g("identity_file"),
                allowed: b.get("allowed").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
            };
            if let Err(e) = h.validate() {
                return Response::bad_request(e);
            }
            match s.hosts.insert(&h) {
                Ok(()) => Response::json(&json_obj! {"id" => h.id.to_string()}).status(201),
                Err(e) => Response::error(500, e.to_string()),
            }
        });
        let s = st.clone();
        let users = u.clone();
        let run = admin_handler(u.clone(), move |req: &Request| {
            let who = users.from_request(req).map(|u| u.username).unwrap_or_default();
            let b = match req.json() {
                Ok(b) => b,
                Err(e) => return Response::bad_request(e),
            };
            let Some(id) = b.get("host").and_then(|v| v.as_str()).and_then(Uuid::parse) else { return Response::bad_request("`host` (uuid) is required") };
            let Ok(Some(h)) = s.hosts.get(&id) else { return Response::not_found() };
            match s.run(&who, &h, b.get("command").and_then(|v| v.as_str()).unwrap_or("")) {
                Ok((code, out, err)) => Response::json(&json_obj! {"exit" => code, "stdout" => out, "stderr" => err}),
                Err(e) => Response::error(403, e),
            }
        });
        let s = st;
        let audit = admin_handler(u, move |_: &Request| {
            let mut v = s.audit.all().unwrap_or_default();
            v.sort_by(|a, b| b.at.cmp(&a.at));
            let rows: Vec<_> = v.iter().take(200).map(|a| json_obj! {"at" => a.at, "who" => a.who.clone(), "host" => a.host.clone(), "command" => a.command.clone(), "allowed" => a.allowed, "exit" => a.exit}).collect();
            Response::json(&json_obj! {"audit" => rows})
        });
        Router::new()
            .get("/status", status)
            .tag("ssh/apis")
            .post("/hosts", add)
            .tag("ssh/apis")
            .post("/run", run)
            .tag("ssh/apis")
            .get("/audit", audit)
            .tag("ssh/apis")
    }
}
