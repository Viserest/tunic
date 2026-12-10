//! The runtime handed to every feature: settings, shutdown signal, a typed service registry and
//! the threads the feature wants joined when the application stops.
//!
//! `utils` sits below the router, database and node crates, so it cannot name their types. They add
//! their own accessors to [`Context`] through extension traits (`ctx.scope("x")`, `ctx.node()`,
//! `ctx.mount(router)`), all of which are backed by the type-keyed service registry here.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::thread::JoinHandle;

use crate::{Shutdown, config::Config};

pub struct Context {
    /// Resolved settings (shared by every app instance).
    pub config: Config,
    pub shutdown: Shutdown,
    /// Path of the app instance a feature runs in, `""` for the root: `csigns/tunic`.
    pub app_path: String,
    pub(crate) threads: Vec<JoinHandle<()>>,
    services: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
    enabled: Vec<String>,
}

impl Context {
    pub fn new(config: Config, shutdown: Shutdown, app_path: &str) -> Context {
        Context {
            config,
            shutdown,
            app_path: app_path.trim_matches('/').to_string(),
            threads: vec![],
            services: HashMap::new(),
            enabled: vec![],
        }
    }

    /// Share a service with features that start later (and with the running app handle).
    pub fn provide<T: Any + Send + Sync + Clone>(&mut self, v: T) {
        self.services.insert(TypeId::of::<T>(), Box::new(v));
    }

    pub fn get<T: Any + Send + Sync + Clone>(&self) -> Option<T> {
        self.services
            .get(&TypeId::of::<T>())
            .and_then(|b| b.downcast_ref::<T>())
            .cloned()
    }

    /// Take a service out (used for accumulated state such as the router being assembled).
    pub fn take<T: Any + Send + Sync>(&mut self) -> Option<T> {
        self.services
            .remove(&TypeId::of::<T>())
            .and_then(|b| b.downcast::<T>().ok())
            .map(|b| *b)
    }

    /// Mutable access to a service, creating it with `T::default()` when missing.
    pub fn entry<T: Any + Send + Sync + Default>(&mut self) -> &mut T {
        self.services
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Box::new(T::default()))
            .downcast_mut::<T>()
            .expect("service type")
    }

    /// Keep a background thread; it is joined when the app stops (it must watch `shutdown`).
    pub fn spawn(&mut self, h: JoinHandle<()>) {
        self.threads.push(h);
    }

    pub fn take_threads(&mut self) -> Vec<JoinHandle<()>> {
        std::mem::take(&mut self.threads)
    }

    pub fn set_enabled(&mut self, names: Vec<String>) {
        self.enabled = names;
    }

    pub fn is_enabled(&self, feature: &str) -> bool {
        self.enabled.iter().any(|f| f == feature)
    }

    pub fn enabled(&self) -> &[String] {
        &self.enabled
    }

    /// Prefix a scope name with this app's path (`csigns/tunic` + `user` = `csigns/tunic/user`).
    pub fn scope_name(&self, scope: &str) -> String {
        let scope = scope.trim_matches('/');
        if self.app_path.is_empty() {
            scope.to_string()
        } else {
            format!("{}/{scope}", self.app_path)
        }
    }

    /// The scope a feature uses: its `<feature>.scope` setting, else `default`, below the app path.
    pub fn scope_of_name(&self, feature: &str, default: &str) -> String {
        let name = self
            .config
            .str(&format!("{feature}.scope"))
            .unwrap_or_else(|| default.to_string());
        self.scope_name(&name)
    }
}
