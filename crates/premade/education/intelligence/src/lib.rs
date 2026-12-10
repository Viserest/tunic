//! # Intelligence
//!
//! AI that is not an LLM: a small exact-rules maths engine.
//!
//! * [`parse`] text into an [`Expr`] tree (`2 + 3*x^2`, `sin(x)/x`, implicit `2x`)
//! * [`Expr::eval`] numerically with variables
//! * [`Expr::derivative`] symbolically, with simplification
//! * [`integrate`] numerically (adaptive Simpson), [`limit`] numerically from both sides
//!
//! * [`units`] and [`quantity`]: numbers and variables with units (`5_m`, `a_meter / b_second`), unit analysis
//! * [`formulas`]: a library of ready-made formulas with a solver for any variable
//! * [`forms`]: calculus rules, series and Taylor polynomials, trigonometry, algebra, geometry
//!
//! * [`nlp`]: English sentences -> answers and (confirmed) commands.
//! * [`game`]: generic alpha-beta search used by the games crate for AI opponents.
//!
//! Routes: `GET /intelligence/{calc,derive,integrate,limit}?expr=...` (json answers),
//! `POST /intelligence/nlp/{understand,confirm}`, page `/intelligence/ask`.

mod feature;
pub use feature::{ContextNlp, IntelligenceFeature, nlp_api, nlp_ui};
pub use nlp::{Command, CommandSink, Intent, Nlp};

mod expr;
pub mod game;
pub mod nlp;
pub mod forms;
pub mod formulas;
pub mod quantity;
mod routes;
pub mod units;

pub use expr::{Expr, MathError, integrate, limit, parse};
pub use routes::router;
