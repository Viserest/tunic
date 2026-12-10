//! [`App`]: the tree of tunic apps, routers and features, and the code that starts it.
//!
//! ONE tunic process runs the whole tree. Every `App` with features gets its own [`Context`] (its
//! own `Users`, `Drive`, ... services) that shares the database and the node with the others;
//! the app's *path* (`csigns/tunic`) prefixes every database scope, so two apps that both switch
//! on `user` never see each other's accounts. Components are published at
//! `$/<app path>/<feature>/page` and `.../apis`, where [`Route::Instead`](crate::Route) can pick
//! them up.

use std::any::Any;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;

use database::Database;
use node::Node;
use router::{AppInfo, Feature, Request, Response, RouterAddrs, RouterHandle};
use utils::{Config, Context, Setting, Shutdown, Value};

use crate::features::{Features, all_features};
use crate::routes::Router;

/// A node of the app tree. See the crate docs for the two ways to build one.
pub struct App {
    name: String,
    /// `App::tunic`: mounts its features below `/<name>` (a plain `App::new` only groups).
    is_tunic: bool,
    at: Option<String>,
    all: bool,
    listed: Vec<(String, Option<String>)>,
    custom: Vec<Box<dyn Feature>>,
    children: Vec<App>,
    routers: Vec<Router>,
    defaults: Vec<(String, Value)>,
    acceptors: Vec<(String, Arc<dyn router::Acceptor>)>,
}

impl App {
    /// A group of apps and routers at `$/<name>`; its routes live at the parent's base path.
    pub fn new(name: &str) -> App {
        App { name: name.trim_matches('/').into(), is_tunic: false, at: None, all: false, listed: vec![], custom: vec![], children: vec![], routers: vec![], defaults: vec![], acceptors: vec![] }
    }

    /// A tunic app at `$/<name>`: pick its features with `.user()`, `.storage()`, ... Its pages are
    /// served below `/<name>` (`.at("/")` to serve them at the root).
    pub fn tunic(name: &str) -> App {
        App { is_tunic: true, ..App::new(name) }
    }

    /// The structure method: the features come from a [`Features`] list.
    pub fn tunic_with(name: &str, features: Features) -> App {
        let mut app = App::tunic(name);
        match features.resolve() {
            Ok(v) => app.listed = v.into_iter().map(|(n, s)| (n.to_string(), Some(s.to_string()))).collect(),
            // reported by `start`
            Err(e) => app.defaults.push(("\u{0}error".into(), Value::Str(e))),
        }
        app
    }

    /// What the `tunic` binary runs: every feature, switched by the settings (`--enable drive`).
    pub fn standard() -> App {
        App::tunic("").all()
    }

    /// Every feature, as far as the settings (`<feature>.enabled`) say.
    pub fn all(mut self) -> App {
        self.all = true;
        self
    }

    pub(crate) fn with_feature(mut self, name: &str, scope: Option<&str>) -> App {
        self.listed.push((name.into(), scope.map(String::from)));
        self
    }

    /// Switch on a feature by name (`"hpc.worker"`), e.g. one read from a config file.
    pub fn enable(self, name: &str) -> App {
        self.with_feature(name, None)
    }

    /// Add your own feature next to the built in ones.
    pub fn feature(mut self, f: impl Feature + 'static) -> App {
        self.custom.push(Box::new(f));
        self
    }

    pub fn nest(mut self, app: App) -> App {
        self.children.push(app);
        self
    }

    /// Routes of this app (see [`Router`]), served at the app's base path.
    pub fn router(mut self, r: Router) -> App {
        self.routers.push(r);
        self
    }

    /// Where the app is served: `/shop`, or `/` for the root.
    pub fn at(mut self, path: &str) -> App {
        self.at = Some(path.trim_matches('/').into());
        self
    }

    /// Change a default setting (settings files and the command line still win).
    pub fn default_value(mut self, key: &str, v: Value) -> App {
        self.defaults.push((key.into(), v));
        self
    }

    /// A TLS implementation for `https` / `gemini`.
    pub fn acceptor(mut self, which: &str, a: Arc<dyn router::Acceptor>) -> App {
        self.acceptors.push((which.into(), a));
        self
    }

    /// `(name, description, enabled by default)` of every feature there is.
    pub fn feature_names() -> Vec<(String, String, bool)> {
        all_features().iter().map(|f| (f.name().to_string(), f.description().to_string(), f.default_enabled())).collect()
    }

    fn walk_defaults(&self, out: &mut Vec<(String, Value)>) {
        out.extend(self.defaults.iter().cloned());
        for c in &self.children {
            c.walk_defaults(out);
        }
    }

    fn declare_custom(&self, c: &mut Config) {
        for f in &self.custom {
            c.declare(f.settings());
        }
        for ch in &self.children {
            ch.declare_custom(c);
        }
    }

    /// The settings of this app tree with their defaults, before any file or command line.
    pub fn config(&self) -> Result<Config, String> {
        let mut c = Config::new(vec![
            Setting::str("data.dir", Some("data"), "directory for files tunic writes (node key, peers file, database)"),
            Setting::list("apps.disabled", "paths of apps that must not start, e.g. csigns/tunic"),
        ]);
        for f in all_features() {
            let mut opts = vec![Setting::bool(&format!("{}.enabled", f.name()), f.default_enabled() || f.name() == "router", f.description())];
            opts.extend(f.settings());
            c.declare(opts);
        }
        self.declare_custom(&mut c);
        let mut d = vec![];
        self.walk_defaults(&mut d);
        for (k, v) in d {
            if k == "\u{0}error" {
                return Err(v.as_str().unwrap_or("bad Features").to_string());
            }
            c.set_default(&k, v)?;
        }
        Ok(c)
    }

    pub fn start(self) -> Result<Running, String> {
        let c = self.config()?;
        self.start_with(c)
    }

    pub fn start_with(self, config: Config) -> Result<Running, String> {
        crate::runtime::start(self, config)
    }
}

// ------------------------------------------------------------------ flattened tree

pub(crate) struct Inst {
    pub path: String,
    pub base: String,
    pub all: bool,
    pub listed: Vec<(String, Option<String>)>,
    pub custom: Vec<Box<dyn Feature>>,
    pub routers: Vec<Router>,
}

fn join(a: &str, b: &str) -> String {
    let (a, b) = (a.trim_matches('/'), b.trim_matches('/'));
    match (a.is_empty(), b.is_empty()) {
        (true, true) => String::new(),
        (true, false) => b.into(),
        (false, true) => a.into(),
        _ => format!("{a}/{b}"),
    }
}

pub(crate) fn flatten(app: App, parent_path: &str, parent_base: &str, out: &mut Vec<Inst>) {
    let path = join(parent_path, &app.name);
    let base = match (&app.at, app.is_tunic) {
        (Some(at), _) => join("", at),
        (None, true) => path.clone(),
        (None, false) => parent_base.to_string(),
    };
    let (children, inst) = (
        app.children,
        Inst { path: path.clone(), base: base.clone(), all: app.all, listed: app.listed, custom: app.custom, routers: app.routers },
    );
    out.push(inst);
    for c in children {
        flatten(c, &path, &base, out);
    }
}

pub(crate) fn acceptors_of(app: &mut App, out: &mut Vec<(String, Arc<dyn router::Acceptor>)>) {
    out.append(&mut app.acceptors);
    for c in &mut app.children {
        acceptors_of(c, out);
    }
}

// ------------------------------------------------------------------ running

/// A started tree. `stop` (or Ctrl-C through [`Running::shutdown_handle`]) ends it.
pub struct Running {
    pub(crate) root: Context,
    pub(crate) children: Vec<Context>,
    pub(crate) features: Vec<String>,
    pub(crate) apps: Vec<AppInfo>,
    pub(crate) shutdown: Shutdown,
}

impl Running {
    pub fn addrs(&self) -> BTreeMap<String, SocketAddr> {
        self.root.get::<RouterAddrs>().map(|a| a.0).unwrap_or_default()
    }
    /// `"http"`, `"https"`, `"gopher"`, `"gemini"`.
    pub fn addr(&self, what: &str) -> Option<SocketAddr> {
        self.addrs().get(what).copied()
    }
    pub fn http_addr(&self) -> Option<SocketAddr> {
        self.addr("http")
    }
    /// Serve one request without a socket (tests, embedding).
    pub fn handle(&self, req: Request) -> Response {
        match self.root.get::<RouterHandle>() {
            Some(h) => h.router.handle(req),
            None => Response::error(503, "router is not running"),
        }
    }
    pub fn node(&self) -> Option<Arc<Node>> {
        self.root.get::<Arc<Node>>()
    }
    pub fn database(&self) -> Database {
        self.root.get::<Database>().expect("database")
    }
    pub fn config(&self) -> &Config {
        &self.root.config
    }
    /// `<app path>:<feature>` of everything that runs.
    pub fn features(&self) -> &[String] {
        &self.features
    }
    /// Every published component (`$/<app path>/<feature>/page|apis`) and how many routes it has.
    pub fn components(&self) -> Vec<(String, usize)> {
        self.root.get::<router::Mounted>().map(|m| m.components.iter().map(|(k, v)| (k.clone(), v.route_count())).collect()).unwrap_or_default()
    }
    pub fn apps(&self) -> &[AppInfo] {
        &self.apps
    }
    pub fn shutdown_handle(&self) -> Shutdown {
        self.shutdown.clone()
    }
    /// A service of the root app, or of the first app that has it.
    pub fn get<T: Any + Send + Sync + Clone>(&self) -> Option<T> {
        self.root.get::<T>().or_else(|| self.children.iter().find_map(|c| c.get::<T>()))
    }
    /// A service of one app (`path` as in `$/<path>`).
    pub fn get_in<T: Any + Send + Sync + Clone>(&self, path: &str) -> Option<T> {
        let path = path.trim_matches('/');
        self.children.iter().find(|c| c.app_path == path).and_then(|c| c.get::<T>())
    }
    pub fn stop(mut self) {
        self.shutdown.trigger();
        let mut threads = self.root.take_threads();
        for c in &mut self.children {
            threads.extend(c.take_threads());
        }
        for t in threads {
            let _ = t.join();
        }
    }
    /// Block until shutdown is triggered, then stop.
    pub fn wait(self) {
        while !self.shutdown.sleep(std::time::Duration::from_millis(500)) {}
        self.stop();
    }
}
