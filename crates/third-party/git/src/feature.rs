use std::path::PathBuf;
use std::sync::Arc;

use database::{ContextDb, Table, Uuid};
use element::{Page, heading, table, text};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, admin_handler};
use utils::{Context, Setting, json_obj, unix_now};

use crate::*;

#[derive(Clone)]
pub struct GitState {
    pub dir: PathBuf,
    pub backup_dir: PathBuf,
    pub server_name: String,
    pub hostname: String,
    pub default_visibility: String,
    pub methods: Vec<String>,
    pub repos: Table<Repo>,
}

impl GitState {
    pub fn create(&self, name: &str, owner: &str, visibility: Option<&str>, branch: Option<&str>) -> Result<Repo, String> {
        let vis = visibility.unwrap_or(&self.default_visibility);
        if !matches!(vis, "private" | "internal" | "public") {
            return Err("visibility is private, internal or public".into());
        }
        let branch = branch.unwrap_or("main");
        if self.repos.first(|r| r.name == name).map_err(|e| e.to_string())?.is_some() {
            return Err("a repository with this name exists".into());
        }
        init_bare(&self.dir, name, branch)?;
        let r = Repo {
            id: Uuid::new_v4(),
            name: name.into(),
            description: String::new(),
            owner: owner.into(),
            visibility: vis.into(),
            default_branch: branch.into(),
            access: vec![],
            protected_branches: vec![branch.into()],
            archived: false,
            created_at: unix_now(),
        };
        self.repos.insert(&r).map_err(|e| e.to_string())?;
        Ok(r)
    }
    pub fn delete(&self, id: &Uuid) -> Result<bool, String> {
        let Some(r) = self.repos.get(id).map_err(|e| e.to_string())? else { return Ok(false) };
        let p = repo_path(&self.dir, &r.name);
        if p.exists() {
            std::fs::remove_dir_all(&p).map_err(|e| e.to_string())?;
        }
        self.repos.remove(id).map_err(|e| e.to_string())
    }
}

pub struct GitFeature;

impl FeatureTrait for GitFeature {
    fn name(&self) -> &str {
        "git"
    }
    fn description(&self) -> &str {
        "git repositories with access policy, backups and a dashboard (transport is left to sshd / git http-backend)"
    }
    fn mount_point(&self) -> String {
        "/git".into()
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("git.scope", Some("git"), "database scope for repository records"),
            Setting::str("git.server-name", Some("tunic git"), "server name"),
            Setting::str("git.hostname", None, "public hostname shown in clone urls"),
            Setting::str("git.dir", None, "repository storage directory (default: <data.dir>/git)"),
            Setting::str("git.backup-dir", None, "where backups are written (default: <data.dir>/git-backups)"),
            Setting::list("git.methods", "enabled access methods: ssh, https"),
            Setting::int("git.ssh-port", Some(22), "SSH port shown in clone urls"),
            Setting::int("git.https-port", Some(443), "HTTPS port shown in clone urls"),
            Setting::str("git.default-visibility", Some("private"), "visibility of new repositories"),
            Setting::int("git.max-push-mb", Some(0), "largest accepted push in MiB (0 = unlimited; enforced by the transport)"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("git")?;
        let data = PathBuf::from(ctx.config.str("data.dir").unwrap_or_else(|| "data".into()));
        let st = GitState {
            dir: ctx.config.str("git.dir").map(PathBuf::from).unwrap_or_else(|| data.join("git")),
            backup_dir: ctx.config.str("git.backup-dir").map(PathBuf::from).unwrap_or_else(|| data.join("git-backups")),
            server_name: ctx.config.str("git.server-name").unwrap_or_default(),
            hostname: ctx.config.str("git.hostname").unwrap_or_default(),
            default_visibility: ctx.config.str("git.default-visibility").unwrap_or_else(|| "private".into()),
            methods: ctx.config.list("git.methods"),
            repos: Table::new(ctx.scope("git", "git")?).map_err(|e| e.to_string())?,
        };
        ctx.provide(Arc::new(st));
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        let (Some(st), Some(u)) = (ctx.get::<Arc<GitState>>(), ctx.get::<Users>()) else { return Router::new() };
        Router::new()
            .get(
                "/",
                admin_handler(u, move |req: &Request| {
                    let repos = st.repos.all().unwrap_or_default();
                    let mut total = 0;
                    let rows: Vec<Vec<String>> = repos
                        .iter()
                        .map(|r| {
                            let p = repo_path(&st.dir, &r.name);
                            let size = dir_size(&p);
                            total += size;
                            vec![r.name.clone(), r.owner.clone(), r.visibility.clone(), r.default_branch.clone(), size.to_string(), last_activity(&p).to_string()]
                        })
                        .collect();
                    let p = Page::new("Git")
                        .add(heading(1, st.server_name.clone()))
                        .add(text(format!("{} · {} repositories · {} bytes", git_version().unwrap_or_else(|| "git is not installed".into()), repos.len(), total)))
                        .add(table(["Name", "Owner", "Visibility", "Branch", "Bytes", "Last activity"], rows));
                    Response::page(req, &p)
                }),
            )
            .tag("git/admin")
    }
    fn api(&self, ctx: &Context) -> Router {
        let (Some(st), Some(u)) = (ctx.get::<Arc<GitState>>(), ctx.get::<Users>()) else { return Router::new() };
        let s = st.clone();
        let status = admin_handler(u.clone(), move |_: &Request| {
            let repos = s.repos.all().unwrap_or_default();
            let size: u64 = repos.iter().map(|r| dir_size(&repo_path(&s.dir, &r.name))).sum();
            Response::json(&json_obj! {"git" => git_version().unwrap_or_default(), "available" => git_version().is_some(),
                "repositories" => repos.len(), "bytes" => size, "methods" => s.methods.clone()})
        });
        let s = st.clone();
        let list = admin_handler(u.clone(), move |_: &Request| {
            let v: Vec<_> = s
                .repos
                .all()
                .unwrap_or_default()
                .iter()
                .map(|r| {
                    let p = repo_path(&s.dir, &r.name);
                    json_obj! {"id" => r.id.to_string(), "name" => r.name.clone(), "owner" => r.owner.clone(), "visibility" => r.visibility.clone(),
                        "default_branch" => r.default_branch.clone(), "archived" => r.archived, "bytes" => dir_size(&p), "last_activity" => last_activity(&p),
                        "clone" => format!("{}:{}", s.hostname, r.name)}
                })
                .collect();
            Response::json(&json_obj! {"repositories" => v})
        });
        let s = st.clone();
        let create = admin_handler(u.clone(), move |req: &Request| {
            let b = match req.json() {
                Ok(b) => b,
                Err(e) => return Response::bad_request(e),
            };
            let g = |k: &str| b.get(k).and_then(|v| v.as_str()).map(String::from);
            match s.create(&g("name").unwrap_or_default(), &g("owner").unwrap_or_else(|| "admin".into()), g("visibility").as_deref(), g("default_branch").as_deref()) {
                Ok(r) => Response::json(&json_obj! {"id" => r.id.to_string()}).status(201),
                Err(e) => Response::bad_request(e),
            }
        });
        let s = st.clone();
        let delete = admin_handler(u.clone(), move |req: &Request| {
            let Some(id) = req.query_param("id").and_then(Uuid::parse) else { return Response::bad_request("`id` is required") };
            match s.delete(&id) {
                Ok(true) => Response::json(&json_obj! {"msg" => "ok"}),
                Ok(false) => Response::not_found(),
                Err(e) => Response::error(500, e),
            }
        });
        let s = st;
        let backup = admin_handler(u, move |req: &Request| {
            let Some(id) = req.query_param("id").and_then(Uuid::parse) else { return Response::bad_request("`id` is required") };
            let Ok(Some(r)) = s.repos.get(&id) else { return Response::not_found() };
            let out = s.backup_dir.join(format!("{}-{}.bundle", r.name, unix_now()));
            match backup_bundle(&repo_path(&s.dir, &r.name), &out) {
                Ok(()) => Response::json(&json_obj! {"file" => out.to_string_lossy().to_string()}),
                Err(e) => Response::error(502, e),
            }
        });
        Router::new()
            .get("/status", status)
            .tag("git/apis")
            .get("/repos", list)
            .tag("git/apis")
            .post("/repos", create)
            .tag("git/apis")
            .post("/repos/delete", delete)
            .tag("git/apis")
            .post("/repos/backup", backup)
            .tag("git/apis")
    }
}
