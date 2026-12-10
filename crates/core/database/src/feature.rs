//! The database as a feature: where data lives, how it is distributed, a dashboard.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use element::{Page, button, field, form, heading, section, table, text};
use node::ContextNode;
use router::{FeatureTrait, Request, Response, Router};
use utils::{Config, Context, Setting, Value, json_obj};

use crate::{
    Backend, CachedBackend, CallBackend, Database, DbError, DbServer, MirrorBackend, RemoteBackend,
    RoutedBackend, ShardedBackend, Tokens, backup_json, serve_call,
};

/// `ctx.db()` / `ctx.scope(..)` for features.
pub trait ContextDb {
    /// The root database (no scope: open one with `scope`).
    fn db(&self) -> Database;
    /// The scope a feature keeps its data in: `<app path>/<feature.scope setting or default>`.
    fn scope(&self, feature: &str, default: &str) -> Result<Database, String>;
}

impl ContextDb for Context {
    fn db(&self) -> Database {
        self.get::<Database>().expect("the database feature has not started")
    }
    fn scope(&self, feature: &str, default: &str) -> Result<Database, String> {
        self.db()
            .scope(&self.scope_of_name(feature, default))
            .map_err(|e| e.to_string())
    }
}

/// Counts what the application asks of the database.
#[derive(Default)]
pub struct DbStats {
    pub gets: AtomicU64,
    pub puts: AtomicU64,
    pub deletes: AtomicU64,
    pub lists: AtomicU64,
    pub errors: AtomicU64,
}

struct Counting {
    inner: Arc<dyn Backend>,
    stats: Arc<DbStats>,
}

impl Counting {
    fn note<T>(&self, c: &AtomicU64, r: Result<T, DbError>) -> Result<T, DbError> {
        c.fetch_add(1, Ordering::Relaxed);
        if r.is_err() {
            self.stats.errors.fetch_add(1, Ordering::Relaxed);
        }
        r
    }
}

impl Backend for Counting {
    fn get(&self, ns: &str, col: &str, id: &str) -> Result<Option<Value>, DbError> {
        self.note(&self.stats.gets, self.inner.get(ns, col, id))
    }
    fn put(&self, ns: &str, col: &str, id: &str, v: &Value) -> Result<(), DbError> {
        self.note(&self.stats.puts, self.inner.put(ns, col, id, v))
    }
    fn delete(&self, ns: &str, col: &str, id: &str) -> Result<bool, DbError> {
        self.note(&self.stats.deletes, self.inner.delete(ns, col, id))
    }
    fn list(&self, ns: &str, col: &str) -> Result<Vec<(String, Value)>, DbError> {
        self.note(&self.stats.lists, self.inner.list(ns, col))
    }
    fn collections(&self, ns: &str) -> Result<Vec<String>, DbError> {
        self.inner.collections(ns)
    }
    fn dump(&self, prefix: &str) -> Result<Vec<crate::Entry>, DbError> {
        self.inner.dump(prefix)
    }
}

/// What the dashboard can change while running.
#[derive(Clone, Default)]
pub struct DbRuntime {
    pub backup_dir: Arc<RwLock<Option<PathBuf>>>,
    pub backup_secs: Arc<AtomicU64>,
    pub stats: Arc<DbStats>,
    pub mode: Arc<RwLock<String>>,
}

fn build_database(c: &Config, node: Option<Arc<node::Node>>) -> Result<Database, String> {
    let token = c.str("database.token");
    let remote = |addr: &str| -> Result<Arc<dyn Backend>, String> {
        let (tok, addr) = match addr.split_once('@') {
            Some((t, a)) => (Some(t.to_string()), a),
            None => (token.clone(), addr),
        };
        Ok(Arc::new(RemoteBackend::connect(addr, tok.as_deref()).map_err(|e| e.to_string())?))
    };
    let mode = c.str("database.mode").unwrap_or_else(|| "fs".into());
    let local = || -> Result<Arc<dyn Backend>, String> {
        let dir = c.str("database.path").unwrap_or_else(|| {
            format!("{}/db", c.str("data.dir").unwrap_or_else(|| "data".into()).trim_end_matches('/'))
        });
        Ok(Database::open(&dir).map_err(|e| format!("database at {dir}: {e}"))?.backend())
    };
    let own: Arc<dyn Backend> = match mode.as_str() {
        "memory" => Database::memory().backend(),
        "fs" => local()?,
        "remote" => remote(&c.str("database.connect").ok_or("database.mode = remote needs database.connect")?)?,
        "mesh" => {
            let node = node.ok_or("database.mode = mesh needs the node")?;
            Arc::new(CallBackend::new(move |method, payload| {
                node.call_role("database", "database", method, payload)
            }))
        }
        other => return Err(format!("database.mode must be memory, fs, remote or mesh, not `{other}`")),
    };
    let mut peers = Vec::new();
    for p in c.list("database.peers") {
        peers.push(remote(&p)?);
    }
    let mut base: Arc<dyn Backend> = match c.str("database.strategy").as_deref().unwrap_or("single") {
        "single" => {
            if !peers.is_empty() {
                return Err("database.peers needs database.strategy = mirror or shard".into());
            }
            own
        }
        "mirror" => {
            peers.insert(0, own);
            Arc::new(MirrorBackend::new(peers))
        }
        "shard" => {
            peers.insert(0, own);
            Arc::new(ShardedBackend::new(peers))
        }
        other => return Err(format!("database.strategy must be single, mirror or shard, not `{other}`")),
    };
    let routes = c.map("database.route");
    if !routes.is_empty() {
        let mut rb = RoutedBackend::new(base);
        for (scope, addr) in routes {
            rb = rb.route(&scope, remote(&addr)?);
        }
        base = Arc::new(rb);
    }
    let cache = c.int("database.cache-secs").unwrap_or(0);
    if cache > 0 {
        base = Arc::new(CachedBackend::new(base, Duration::from_secs(cache as u64), 10_000));
    }
    Ok(Database::new(base))
}

pub struct DatabaseFeature;

impl FeatureTrait for DatabaseFeature {
    fn name(&self) -> &str {
        "database"
    }
    fn description(&self) -> &str {
        "scoped storage; fs/memory/remote/mesh, mirror/shard, cache, json backup, dashboard"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn priority(&self) -> i32 {
        -4
    }
    fn mount_point(&self) -> String {
        "/database".into()
    }
    fn wants_node(&self, c: &Config) -> bool {
        c.bool("database.mesh") || c.str("database.mode").as_deref() == Some("mesh")
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::bool("database.mesh", false, "also serve this node's database to mesh peers (needs the node; peers use database.mode = mesh)"),
            Setting::list("database.peers", "extra database servers [token@]host:port used by database.strategy mirror/shard"),
            Setting::str("database.strategy", Some("single"), "single, mirror (every write to every server) or shard (documents split by hash over the servers)"),
            Setting::int("database.cache-secs", Some(0), "cache reads for this many seconds (0 = off); own writes invalidate at once"),
            Setting::bool("database.server", false, "serve this node's database to other nodes over TCP"),
            Setting::str("database.bind", Some("127.0.0.1"), "address the database server listens on"),
            Setting::int("database.port", Some(54000), "port of the database server"),
            Setting::str("database.mode", Some("fs"), "where this node keeps data: memory, fs (binary files), remote or mesh (any mesh peer that serves its database)"),
            Setting::str("database.path", None, "directory of the fs database (default: <data.dir>/db)"),
            Setting::str("database.connect", None, "address of the database server to use when mode = remote"),
            Setting::str("database.token", None, "token: required from clients (server) / presented to the server (client)"),
            Setting::map("database.tokens", "extra server tokens limited to a scope: token=scope"),
            Setting::map("database.route", "send a scope prefix to another database server: scope=[token@]host:port"),
            Setting::str("database.backup-dir", None, "write a readable json backup of every collection here"),
            Setting::int("database.backup-secs", Some(0), "backup every this many seconds (0 = only on demand from the dashboard)"),
        ]
    }

    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        let node = ctx.node();
        let db = build_database(&ctx.config, node.clone())?;
        // count what is asked of the database
        let rt = DbRuntime::default();
        let db = Database::new(Arc::new(Counting { inner: db.backend(), stats: rt.stats.clone() }));
        *rt.mode.write().unwrap() = format!(
            "{} / {}",
            ctx.config.str("database.mode").unwrap_or_else(|| "fs".into()),
            ctx.config.str("database.strategy").unwrap_or_else(|| "single".into())
        );
        *rt.backup_dir.write().unwrap() = ctx.config.str("database.backup-dir").map(PathBuf::from);
        rt.backup_secs.store(ctx.config.int("database.backup-secs").unwrap_or(0).max(0) as u64, Ordering::Relaxed);

        if ctx.config.bool("database.server") {
            let mut tokens = match ctx.config.str("database.token") {
                Some(t) => Tokens::new().admin(&t),
                None if ctx.config.map("database.tokens").is_empty() => Tokens::open(),
                None => Tokens::new(),
            };
            for (tok, scope) in ctx.config.map("database.tokens") {
                tokens = tokens.scoped(&tok, &scope);
            }
            let addr = format!(
                "{}:{}",
                ctx.config.str("database.bind").unwrap_or_else(|| "127.0.0.1".into()),
                ctx.config.int("database.port").unwrap_or(54000)
            );
            let s = DbServer::start(db.backend(), &addr, tokens, &ctx.shutdown).map_err(|e| format!("database server on {addr}: {e}"))?;
            ctx.provide(DbServerAddr(s.addr));
            ctx.spawn(std::thread::spawn(move || s.join()));
        }
        if ctx.config.bool("database.mesh") {
            let node = node.ok_or("database.mesh needs the node")?;
            let backend = db.backend();
            node.register_service("database", move |m, p| serve_call(&*backend, m, &p));
            node.add_role("database");
        }
        // periodic json backup
        {
            let (rt2, backend, sd) = (rt.clone(), db.backend(), ctx.shutdown.clone());
            ctx.spawn(std::thread::spawn(move || {
                let mut waited = 0u64;
                while !sd.sleep(Duration::from_secs(1)) {
                    waited += 1;
                    let every = rt2.backup_secs.load(Ordering::Relaxed);
                    if every > 0 && waited >= every {
                        waited = 0;
                        let dir = rt2.backup_dir.read().unwrap().clone();
                        if let Some(d) = dir {
                            let _ = backup_json(&*backend, &d, "");
                        }
                    }
                }
            }));
        }
        ctx.provide(db);
        ctx.provide(rt);
        Ok(())
    }

    fn ui(&self, ctx: &Context) -> Router {
        ui(ctx.get::<Database>(), ctx.get::<DbRuntime>().unwrap_or_default())
    }
    fn api(&self, ctx: &Context) -> Router {
        api(ctx.get::<Database>(), ctx.get::<DbRuntime>().unwrap_or_default())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct DbServerAddr(pub std::net::SocketAddr);

fn overview(db: &Database) -> Vec<(String, String, usize)> {
    let mut counts: std::collections::BTreeMap<(String, String), usize> = Default::default();
    if let Ok(entries) = db.backend().dump("") {
        for e in entries {
            *counts.entry((e.ns, e.col)).or_default() += 1;
        }
    }
    counts.into_iter().map(|((n, c), k)| (n, c, k)).collect()
}

fn ui(db: Option<Database>, rt: DbRuntime) -> Router {
    let (d1, d2, d3) = (db.clone(), db.clone(), db);
    let (r1, r2, r3) = (rt.clone(), rt.clone(), rt);
    Router::new()
        .get("/", move |req: &Request| {
            let mut page = Page::new("Database").add(heading(1, "Database"));
            page = page.add(text(format!("mode / strategy: {}", r1.mode.read().unwrap())));
            let s = &r1.stats;
            page = page.add(text(format!(
                "reads {}, writes {}, deletes {}, lists {}, errors {}",
                s.gets.load(Ordering::Relaxed), s.puts.load(Ordering::Relaxed), s.deletes.load(Ordering::Relaxed),
                s.lists.load(Ordering::Relaxed), s.errors.load(Ordering::Relaxed)
            )));
            if let Some(db) = &d1 {
                page = page.add(heading(2, "Scopes and collections"));
                page = page.add(table(
                    ["scope", "collection", "documents", ""],
                    overview(db)
                        .into_iter()
                        .map(|(n, c, k)| vec![n.clone(), c.clone(), k.to_string(), format!("/database/browse?ns={}&col={}", utils::percent_encode(&n, false), c)])
                        .map(|mut r| {
                            let href = r.pop().unwrap();
                            vec![element::Node::from(r[0].clone()), r[1].clone().into(), r[2].clone().into(), element::link(href, "browse").into()]
                        })
                        .collect::<Vec<_>>(),
                ));
            }
            page = page.add(heading(2, "Configuration"));
            page = page.add(section([form(
                "/database/config",
                [
                    field("json backup directory", "backup_dir", r1.backup_dir.read().unwrap().as_ref().map(|p| p.display().to_string()).unwrap_or_default()),
                    field("backup every (seconds, 0 = off)", "backup_secs", r1.backup_secs.load(Ordering::Relaxed).to_string()),
                    button("Save"),
                ],
            )]));
            page = page.add(section([form("/database/backup", [button("Back up now")])]));
            Response::page(req, &page)
        })
        .tagged("database/admin")
        .merge(
            Router::new()
                .get("/browse", move |req: &Request| {
                    let (ns, col) = (req.query_param("ns").unwrap_or_default(), req.query_param("col").unwrap_or_default());
                    let Some(db) = &d2 else { return Response::not_found() };
                    let docs = db.backend().list(&ns, &col).unwrap_or_default();
                    let page = Page::new("Browse")
                        .add(heading(1, format!("{ns} / {col}")))
                        .add(table(
                            ["id", "document"],
                            docs.into_iter().take(500).map(|(id, v)| vec![id, v.to_json()]).collect::<Vec<_>>(),
                        ));
                    Response::page(req, &page)
                })
                .post("/config", move |req: &Request| {
                    let f = req.form();
                    let get = |k: &str| f.iter().find(|(n, _)| n == k).map(|(_, v)| v.trim().to_string()).unwrap_or_default();
                    let dir = get("backup_dir");
                    *r2.backup_dir.write().unwrap() = if dir.is_empty() { None } else { Some(PathBuf::from(dir)) };
                    r2.backup_secs.store(get("backup_secs").parse().unwrap_or(0), Ordering::Relaxed);
                    Response::redirect("/database")
                })
                .post("/backup", move |_: &Request| {
                    let Some(db) = &d3 else { return Response::not_found() };
                    let Some(dir) = r3.backup_dir.read().unwrap().clone() else {
                        return Response::bad_request("no backup directory: set one in the configuration");
                    };
                    match backup_json(&*db.backend(), &dir, "") {
                        Ok(_) => Response::redirect("/database"),
                        Err(e) => Response::internal(e.to_string()),
                    }
                })
                .tagged("database/admin"),
        )
}

fn api(db: Option<Database>, rt: DbRuntime) -> Router {
    let (d1, d2, d3) = (db.clone(), db.clone(), db);
    let (r1, r2) = (rt.clone(), rt);
    Router::new()
        .get("/stats", move |_: &Request| {
            let s = &r1.stats;
            Response::json(&json_obj! {
                "mode" => r1.mode.read().unwrap().clone(),
                "reads" => s.gets.load(Ordering::Relaxed), "writes" => s.puts.load(Ordering::Relaxed),
                "deletes" => s.deletes.load(Ordering::Relaxed), "lists" => s.lists.load(Ordering::Relaxed),
                "errors" => s.errors.load(Ordering::Relaxed),
            })
        })
        .get("/scopes", move |_: &Request| {
            let Some(db) = &d1 else { return Response::json(&Value::Array(vec![])) };
            Response::json(&Value::Array(
                overview(db).into_iter().map(|(n, c, k)| json_obj! {"scope" => n, "collection" => c, "documents" => k as u64}).collect(),
            ))
        })
        .post("/backup", move |_: &Request| {
            let Some(db) = &d2 else { return Response::not_found() };
            let Some(dir) = r2.backup_dir.read().unwrap().clone() else {
                return Response::bad_request("no backup directory: set database.backup-dir");
            };
            match backup_json(&*db.backend(), &dir, "") {
                Ok(n) => Response::json(&json_obj! {"documents" => n as u64, "dir" => dir.display().to_string()}),
                Err(e) => Response::internal(e.to_string()),
            }
        })
        .tagged("database/admin")
        .merge(Router::new().get("/healthz", move |_: &Request| match &d3 {
            Some(db) => match db.backend().collections("healthz") {
                Ok(_) => Response::text("ok"),
                Err(e) => Response::internal(e.to_string()),
            },
            None => Response::internal("no database"),
        }).tagged("database/apis"))
}
