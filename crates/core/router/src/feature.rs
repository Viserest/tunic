//! The feature interface every tunic crate implements.
//!
//! A *feature* is a switchable part of an application (`drive`, `calendar`, `hpc.worker`, ...). It is
//! **not** a cargo feature. Every feature publishes two components:
//!
//! * [`FeatureTrait::ui`]: a [`Router`] of pages made of [`element`]s, and
//! * [`FeatureTrait::api`]: a [`Router`] of programmatic endpoints (json, protocol bridges, streams).
//!
//! Both are relative to the feature's [`mount_point`](FeatureTrait::mount_point). The application
//! registers them under the addresses `$/<app path>/<feature>/page` and `$/<app path>/<feature>/apis`,
//! so another router can attach them somewhere else (`Router::instead`).

use std::collections::BTreeMap;

use utils::{Context, Setting};

use crate::Router;

pub trait FeatureTrait: Send + Sync {
    /// Config section and `--enable`/`--disable` name, e.g. `"drive"` or `"hpc.worker"`.
    fn name(&self) -> &str;
    fn description(&self) -> &str {
        ""
    }
    /// Whether the feature runs when nothing says otherwise.
    fn default_enabled(&self) -> bool {
        false
    }
    /// Settings besides `<name>.enabled` (which is declared for you).
    fn settings(&self) -> Vec<Setting> {
        vec![]
    }
    /// Features that must be enabled (and started before this one).
    fn requires(&self) -> Vec<&str> {
        vec![]
    }
    /// Whether this feature needs the node (turns the node on automatically).
    fn needs_node(&self) -> bool {
        false
    }
    /// Like [`needs_node`](FeatureTrait::needs_node) but may look at the settings (the database needs
    /// the node only in `mesh` mode).
    fn wants_node(&self, _config: &utils::Config) -> bool {
        self.needs_node()
    }
    /// Start order for core parts: negative = before the other features (database, node), positive =
    /// after all of them (router). Ordinary features are 0.
    fn priority(&self) -> i32 {
        0
    }
    /// Open database scopes, start threads, publish services with `ctx.provide`.
    fn start(&self, ctx: &mut Context) -> Result<(), String>;
    /// Go live: called once after every feature started and mounted its components. The router
    /// opens its ports here, the node starts talking to its peers.
    fn serve(&self, _ctx: &mut Context) -> Result<(), String> {
        Ok(())
    }
    /// The UI component: pages of elements. Called after [`start`](FeatureTrait::start).
    fn ui(&self, _ctx: &Context) -> Router {
        Router::new()
    }
    /// The API component. Called after [`start`](FeatureTrait::start).
    fn api(&self, _ctx: &Context) -> Router {
        Router::new()
    }
    /// Where both components are mounted by default. `""` = at the app's root.
    fn mount_point(&self) -> String {
        format!("/{}", self.name().replace('.', "/"))
    }
}

pub use FeatureTrait as Feature;

/// A feature made from a closure; see `App::on_start`.
pub struct FnFeature<F> {
    pub name: String,
    pub enabled: bool,
    pub f: F,
}

impl<F: Fn(&mut Context) -> Result<(), String> + Send + Sync> FeatureTrait for FnFeature<F> {
    fn name(&self) -> &str {
        &self.name
    }
    fn default_enabled(&self) -> bool {
        self.enabled
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        (self.f)(ctx)
    }
}

/// `$/<app path>/<feature>/<component>`: where a component is published.
pub fn component_address(app_path: &str, feature: &str, component: &str) -> String {
    let app = app_path.trim_matches('/');
    let feature = feature.replace('.', "/");
    if app.is_empty() {
        format!("$/{feature}/{component}")
    } else {
        format!("$/{app}/{feature}/{component}")
    }
}

/// One application instance, as the dashboards show it.
#[derive(Clone, Debug, Default)]
pub struct AppInfo {
    pub path: String,
    pub features: Vec<String>,
}

/// Everything features have mounted, collected until the router feature serves it.
#[derive(Clone, Default)]
pub struct Mounted {
    /// Routes with their final paths.
    pub routes: Router,
    /// `(title, path)` shown on the home page.
    pub links: Vec<(String, String)>,
    /// Published components by address.
    pub components: BTreeMap<String, Router>,
    pub apps: Vec<AppInfo>,
}

impl Mounted {
    pub fn absorb(&mut self, other: Mounted) {
        let cur = std::mem::take(&mut self.routes);
        self.routes = cur.merge(other.routes);
        self.links.extend(other.links);
        self.components.extend(other.components);
        self.apps.extend(other.apps);
    }
}

/// Router related helpers on the generic [`Context`].
pub trait ContextRouter {
    fn mounted(&mut self) -> &mut Mounted;
    /// Add routes at their own paths.
    fn mount(&mut self, r: Router);
    /// Add routes below `prefix`.
    fn mount_at(&mut self, prefix: &str, r: Router);
    /// Show a link on the home page.
    fn link(&mut self, title: &str, path: &str);
    /// Publish a component under an address (see [`component_address`]).
    fn component(&mut self, address: &str, r: Router);
}

impl ContextRouter for Context {
    fn mounted(&mut self) -> &mut Mounted {
        self.entry::<Mounted>()
    }
    fn mount(&mut self, r: Router) {
        let m = self.mounted();
        let cur = std::mem::take(&mut m.routes);
        m.routes = cur.merge(r);
    }
    fn mount_at(&mut self, prefix: &str, r: Router) {
        let m = self.mounted();
        let cur = std::mem::take(&mut m.routes);
        m.routes = cur.nest(prefix, r);
    }
    fn link(&mut self, title: &str, path: &str) {
        self.mounted().links.push((title.into(), path.into()));
    }
    fn component(&mut self, address: &str, r: Router) {
        self.mounted().components.insert(address.into(), r);
    }
}
