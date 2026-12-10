//! The routers of an application (not of a feature): your own pages next to tunic's.
//!
//! A [`Router`] is a named list of [`Route`]s. Every route has a *scope*: the route tag the
//! [`router`] crate checks against its tag policy (`router.tags.enabled`, `router.access`), so
//! `"admin"` is loopback only by default and `"public"` is whatever you decide. A route is either
//! a callback or an `Instead`: "this path is that component of a tunic app", addressed as
//! `$/<app path>/<feature>/page` or `.../apis`.
//!
//! ```
//! use tunic::{Route, Router, cb};
//! // function method
//! let a = Router::new("index").get("public", "/", || {}).instead("store/page", "/store", "$/shop/store/page");
//! // structure method
//! let b = Router::with_routes("index", vec![
//!     Route::Get { scope: "public", path: "/", callback: cb(|| {}) },
//!     Route::Instead { scope: "store/page", path: "/store", other: "$/shop/store/page" },
//! ]);
//! assert_eq!(a.len(), b.len());
//! ```

use std::sync::Arc;

use router::{Request, Response};

pub type Callback = Arc<dyn Fn(&Request) -> Response + Send + Sync>;

/// What a callback may return.
pub trait Reply {
    fn reply(self) -> Response;
}
impl Reply for Response {
    fn reply(self) -> Response {
        self
    }
}
/// `|| {}` answers with an empty page.
impl Reply for () {
    fn reply(self) -> Response {
        Response::html("")
    }
}
impl Reply for String {
    fn reply(self) -> Response {
        Response::html(self)
    }
}
impl Reply for &str {
    fn reply(self) -> Response {
        Response::html(self)
    }
}
impl Reply for element::Page {
    fn reply(self) -> Response {
        // the protocol is not known without the request: html
        Response::html(self.to_html())
    }
}

/// Closures with or without the request: `|| ..` and `|req| ..`.
pub trait IntoCallback<M> {
    fn callback(self) -> Callback;
}
impl<F, R> IntoCallback<fn() -> R> for F
where
    F: Fn() -> R + Send + Sync + 'static,
    R: Reply,
{
    fn callback(self) -> Callback {
        Arc::new(move |_| self().reply())
    }
}
impl<F, R> IntoCallback<fn(&Request) -> R> for F
where
    F: Fn(&Request) -> R + Send + Sync + 'static,
    R: Reply,
{
    fn callback(self) -> Callback {
        Arc::new(move |r| self(r).reply())
    }
}

/// Turn a closure into a [`Callback`] (for the structure method).
pub fn cb<M>(f: impl IntoCallback<M>) -> Callback {
    f.callback()
}

#[derive(Clone)]
pub enum Route {
    Get { scope: &'static str, path: &'static str, callback: Callback },
    Post { scope: &'static str, path: &'static str, callback: Callback },
    Put { scope: &'static str, path: &'static str, callback: Callback },
    Delete { scope: &'static str, path: &'static str, callback: Callback },
    /// Publish another component under `path`: `other` is `$/<app path>/<feature>/page|apis`.
    Instead { scope: &'static str, path: &'static str, other: &'static str },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Verb {
    Get,
    Post,
    Put,
    Delete,
}

#[derive(Clone)]
pub(crate) enum Target {
    Call(Verb, Callback),
    Instead(String),
}

#[derive(Clone)]
pub(crate) struct Spec {
    pub scope: String,
    pub path: String,
    pub target: Target,
}

/// A named set of routes: `$/<app path>/<name>`.
#[derive(Clone)]
pub struct Router {
    pub name: String,
    pub(crate) specs: Vec<Spec>,
}

impl Router {
    pub fn new(name: &str) -> Router {
        Router { name: name.trim_matches('/').to_string(), specs: vec![] }
    }

    /// The structure method.
    pub fn with_routes(name: &str, routes: Vec<Route>) -> Router {
        routes.into_iter().fold(Router::new(name), |r, route| match route {
            Route::Get { scope, path, callback } => r.add(Verb::Get, scope, path, callback),
            Route::Post { scope, path, callback } => r.add(Verb::Post, scope, path, callback),
            Route::Put { scope, path, callback } => r.add(Verb::Put, scope, path, callback),
            Route::Delete { scope, path, callback } => r.add(Verb::Delete, scope, path, callback),
            Route::Instead { scope, path, other } => r.instead(scope, path, other),
        })
    }

    fn add(mut self, v: Verb, scope: &str, path: &str, cb: Callback) -> Router {
        self.specs.push(Spec { scope: scope.into(), path: path.into(), target: Target::Call(v, cb) });
        self
    }

    pub fn get<M>(self, scope: &str, path: &str, f: impl IntoCallback<M>) -> Router {
        self.add(Verb::Get, scope, path, f.callback())
    }
    pub fn post<M>(self, scope: &str, path: &str, f: impl IntoCallback<M>) -> Router {
        self.add(Verb::Post, scope, path, f.callback())
    }
    pub fn put<M>(self, scope: &str, path: &str, f: impl IntoCallback<M>) -> Router {
        self.add(Verb::Put, scope, path, f.callback())
    }
    pub fn delete<M>(self, scope: &str, path: &str, f: impl IntoCallback<M>) -> Router {
        self.add(Verb::Delete, scope, path, f.callback())
    }

    /// Connect `path` with the component published at `other` (see [`crate::component_address`]).
    pub fn instead(mut self, scope: &str, path: &str, other: &str) -> Router {
        self.specs.push(Spec { scope: scope.into(), path: path.into(), target: Target::Instead(other.into()) });
        self
    }

    pub fn len(&self) -> usize {
        self.specs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }
}
