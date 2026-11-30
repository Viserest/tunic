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
//! Routes: `GET /intelligence/{calc,derive,integrate,limit}?expr=...` (json answers).

mod expr;
pub mod forms;
pub mod formulas;
pub mod quantity;
mod routes;
pub mod units;

pub use expr::{Expr, MathError, integrate, limit, parse};
pub use routes::router;
