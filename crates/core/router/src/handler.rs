//! Handlers written the way a developer wants to write them.
//!
//! A callback may take the request or not, and may return a [`Response`], a string, a page, `()` or a
//! `Result` of those:
//!
//! ```
//! use tunic_router::{IntoHandler, Request, Response};
//! let a = (|| "hello").into_handler();
//! let b = (|req: &Request| Response::text(req.path.clone())).into_handler();
//! assert_eq!(a(&Request::get("/")).body_str(), "hello");
//! assert_eq!(b(&Request::get("/x")).body_str(), "/x");
//! ```

use std::fmt::Display;
use std::sync::Arc;

use crate::{Handler, Request, Response};

/// Anything a handler may return.
pub trait IntoResponse {
    fn into_response(self, req: &Request) -> Response;
}

impl IntoResponse for Response {
    fn into_response(self, _: &Request) -> Response {
        self
    }
}
impl IntoResponse for () {
    fn into_response(self, _: &Request) -> Response {
        Response::text("")
    }
}
impl IntoResponse for String {
    fn into_response(self, _: &Request) -> Response {
        Response::text(self)
    }
}
impl IntoResponse for &str {
    fn into_response(self, _: &Request) -> Response {
        Response::text(self.to_string())
    }
}
impl IntoResponse for element::Page {
    fn into_response(self, req: &Request) -> Response {
        Response::page(req, &self)
    }
}
impl IntoResponse for utils::Value {
    fn into_response(self, _: &Request) -> Response {
        Response::json(&self)
    }
}
impl<R: IntoResponse, E: Display> IntoResponse for Result<R, E> {
    fn into_response(self, req: &Request) -> Response {
        match self {
            Ok(r) => r.into_response(req),
            Err(e) => Response::internal(e.to_string()),
        }
    }
}

/// Turns a closure into a [`Handler`]. `M` only keeps the two closure shapes apart.
pub trait IntoHandler<M> {
    fn into_handler(self) -> Handler;
}

impl<F, R> IntoHandler<(Request,)> for F
where
    F: Fn(&Request) -> R + Send + Sync + 'static,
    R: IntoResponse,
{
    fn into_handler(self) -> Handler {
        Arc::new(move |req| self(req).into_response(req))
    }
}

impl<F, R> IntoHandler<()> for F
where
    F: Fn() -> R + Send + Sync + 'static,
    R: IntoResponse,
{
    fn into_handler(self) -> Handler {
        Arc::new(move |req| self().into_response(req))
    }
}

impl IntoHandler<Handler> for Handler {
    fn into_handler(self) -> Handler {
        self
    }
}
