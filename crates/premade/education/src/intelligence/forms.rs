//! Math forms: calculus rules, series, trigonometry, algebra and geometry.

use std::collections::HashMap;
use std::f64::consts::PI;

use utils::{Value, json_obj};

use crate::quantity::{Quantity, parse_value};
use crate::{Expr, MathError, parse};

// ------------------------------------------------------------------ calculus rules

pub const RULES: &[(&str, &str)] = &[
    ("product", "d/dx[f*g] = f'*g + f*g'"),
    ("quotient", "d/dx[f/g] = (f'*g - f*g')/g^2"),
    (
        "chain",
        "d/dx[f(g(x))] = f'(g(x))*g'(x)   (f is written in the variable u)",
    ),
    ("power", "d/dx[x^n] = n*x^(n-1)"),
    ("sum", "d/dx[f+g] = f' + g'"),
    ("by-parts", "integral(f*g') = f*g - integral(f'*g)"),
];

fn show(e: &Expr) -> String {
    e.simplify().to_string()
}

/// Apply a differentiation rule symbolically and return the steps. `f` and `g` are expressions in `var`
/// (for `chain`, `f` is in the variable `u`).
pub fn apply_rule(rule: &str, f: &str, g: &str, var: &str) -> Result<Value, MathError> {
    let (fe, ge) = (
        parse(f)?,
        if g.is_empty() {
            Expr::Num(0.0)
        } else {
            parse(g)?
        },
    );
    let d = |e: &Expr, v: &str| e.derivative(v);
    let (fp, gp) = (d(&fe, var)?, d(&ge, var)?);
    let (formula, result) = match rule {
        "product" => (
            "f'g + fg'",
            parse(&format!(
                "({})*({}) + ({})*({})",
                show(&fp),
                g,
                f,
                show(&gp)
            ))?,
        ),
        "quotient" => (
            "(f'g - fg')/g^2",
            parse(&format!(
                "(({})*({}) - ({})*({}))/({})^2",
                show(&fp),
                g,
                f,
                show(&gp),
                g
            ))?,
        ),
        "sum" => (
            "f' + g'",
            parse(&format!("({}) + ({})", show(&fp), show(&gp)))?,
        ),
        "chain" => {
            let outer = d(&fe, "u")?;
            // f'(g(x)) * g'(x): substitute u = g in f'(u)
            let substituted = substitute(&outer, "u", &ge);
            (
                "f'(g(x)) * g'(x)",
                Expr::Mul(Box::new(substituted), Box::new(gp.clone())),
            )
        }
        "power" => {
            let n = ge.eval(&HashMap::new())?;
            (
                "n*x^(n-1)",
                parse(&format!("({n})*({f})^({})*({}) ", n - 1.0, show(&fp)))?,
            )
        }
        other => {
            return Err(MathError::Unsupported(format!(
                "rule `{other}` (try: product, quotient, chain, power, sum)"
            )));
        }
    };
    let rule_text = RULES
        .iter()
        .find(|(n, _)| *n == rule)
        .map(|(_, t)| *t)
        .unwrap_or("");
    Ok(
        json_obj! {"rule" => rule, "statement" => rule_text, "f" => f, "g" => g, "f_prime" => show(&fp), "g_prime" => show(&gp), "applied" => formula, "result" => show(&result)},
    )
}

fn substitute(e: &Expr, var: &str, with: &Expr) -> Expr {
    use Expr::*;
    let b = |x: &Expr| Box::new(substitute(x, var, with));
    match e {
        Var(x) if x == var => with.clone(),
        Num(_) | Var(_) => e.clone(),
        Neg(a) => Neg(b(a)),
        Add(a, c) => Add(b(a), b(c)),
        Sub(a, c) => Sub(b(a), b(c)),
        Mul(a, c) => Mul(b(a), b(c)),
        Div(a, c) => Div(b(a), b(c)),
        Pow(a, c) => Pow(b(a), b(c)),
        Func(n, a) => Func(n.clone(), b(a)),
    }
}

// ------------------------------------------------------------------ series

pub const SERIES: &[(&str, &str)] = &[
    ("sin", "sum (-1)^k x^(2k+1)/(2k+1)!"),
    ("cos", "sum (-1)^k x^(2k)/(2k)!"),
    ("exp", "sum x^k/k!"),
    ("ln1p", "ln(1+x) = sum (-1)^(k+1) x^k/k   (|x| < 1)"),
    ("atan", "sum (-1)^k x^(2k+1)/(2k+1)   (|x| <= 1)"),
    ("geometric", "sum x^k = 1/(1-x)   (|x| < 1)"),
];

pub struct SeriesResult {
    pub kind: String,
    pub terms: Vec<f64>,
    pub sum: f64,
    pub exact: f64,
    pub error: f64,
}

fn fact(n: usize) -> f64 {
    (1..=n).fold(1.0, |a, b| a * b as f64)
}

/// Partial sum of a well-known series with `n` terms (1..=60).
pub fn series(kind: &str, x: f64, n: usize) -> Result<SeriesResult, MathError> {
    if !(1..=60).contains(&n) {
        return Err(MathError::Eval("terms must be between 1 and 60".into()));
    }
    let term = |k: usize| -> f64 {
        let s = if k % 2 == 0 { 1.0 } else { -1.0 };
        match kind {
            "sin" => s * x.powi(2 * k as i32 + 1) / fact(2 * k + 1),
            "cos" => s * x.powi(2 * k as i32) / fact(2 * k),
            "exp" => x.powi(k as i32) / fact(k),
            "ln1p" => s * x.powi(k as i32 + 1) / (k as f64 + 1.0),
            "atan" => s * x.powi(2 * k as i32 + 1) / (2 * k + 1) as f64,
            _ => x.powi(k as i32),
        }
    };
    let exact = match kind {
        "sin" => x.sin(),
        "cos" => x.cos(),
        "exp" => x.exp(),
        "ln1p" => {
            if x <= -1.0 || x > 1.0 {
                return Err(MathError::Eval("ln1p series needs -1 < x <= 1".into()));
            }
            x.ln_1p()
        }
        "atan" => {
            if x.abs() > 1.0 {
                return Err(MathError::Eval("atan series needs |x| <= 1".into()));
            }
            x.atan()
        }
        "geometric" => {
            if x.abs() >= 1.0 {
                return Err(MathError::Eval("the geometric series needs |x| < 1".into()));
            }
            1.0 / (1.0 - x)
        }
        other => {
            return Err(MathError::Unsupported(format!(
                "series `{other}` (try: sin, cos, exp, ln1p, atan, geometric)"
            )));
        }
    };
    let terms: Vec<f64> = (0..n).map(term).collect();
    let sum = terms.iter().sum();
    Ok(SeriesResult {
        kind: kind.into(),
        terms,
        sum,
        exact,
        error: (sum - exact).abs(),
    })
}

/// Taylor polynomial of `expr` around `at`: coefficients `c_k` of `(var-at)^k` for k = 0..=order.
pub fn taylor(expr: &str, var: &str, at: f64, order: usize) -> Result<Vec<f64>, MathError> {
    if order > 12 {
        return Err(MathError::Eval("order is limited to 12".into()));
    }
    let mut e = parse(expr)?;
    let mut out = vec![];
    for k in 0..=order {
        out.push(e.eval_at(var, at)? / fact(k));
        if k < order {
            e = e.derivative(var)?;
        }
    }
    Ok(out)
}

pub fn taylor_text(coeffs: &[f64], var: &str, at: f64) -> String {
    let base = if at == 0.0 {
        var.to_string()
    } else {
        format!("({var}-{at})")
    };
    let mut parts = vec![];
    for (k, c) in coeffs.iter().enumerate() {
        if c.abs() < 1e-14 {
            continue;
        }
        let c = (c * 1e10).round() / 1e10;
        parts.push(match k {
            0 => format!("{c}"),
            1 => format!("{c}*{base}"),
            _ => format!("{c}*{base}^{k}"),
        });
    }
    if parts.is_empty() {
        "0".into()
    } else {
        parts.join(" + ").replace("+ -", "- ")
    }
}

/// Sum of `term` (an expression in `var`) for `var` = from..=to.
pub fn series_sum(term: &str, var: &str, from: i64, to: i64) -> Result<f64, MathError> {
    if to < from || to - from > 1_000_000 {
        return Err(MathError::Eval(
            "range must have from <= to and at most 1,000,000 terms".into(),
        ));
    }
    let e = parse(term)?;
    let mut total = 0.0;
    for n in from..=to {
        total += e.eval_at(var, n as f64)?;
    }
    Ok(total)
}

// ------------------------------------------------------------------ trigonometry

pub fn trig(angle: f64, unit: &str) -> Result<Value, MathError> {
    let rad = match unit {
        "deg" | "degree" | "degrees" => angle * PI / 180.0,
        "rad" | "radian" | "radians" => angle,
        "turn" | "turns" => angle * 2.0 * PI,
        other => {
            return Err(MathError::Parse(format!(
                "angle unit must be deg, rad or turn, not `{other}`"
            )));
        }
    };
    let (s, c) = (rad.sin(), rad.cos());
    let clean = |x: f64| if x.abs() < 1e-12 { 0.0 } else { x };
    let inv = |x: f64| {
        if x.abs() < 1e-12 {
            Value::Null
        } else {
            Value::Float(1.0 / x)
        }
    };
    Ok(
        json_obj! {"radians" => rad, "degrees" => rad * 180.0 / PI, "sin" => clean(s), "cos" => clean(c),
        "tan" => if c.abs() < 1e-12 { Value::Null } else { Value::Float(clean(s / c)) },
        "csc" => inv(s), "sec" => inv(c), "cot" => if s.abs() < 1e-12 { Value::Null } else { Value::Float(c / s) },
        "identity_sin2_plus_cos2" => s * s + c * c},
    )
}

// ------------------------------------------------------------------ algebra

#[derive(Debug, Clone, PartialEq)]
pub enum Roots {
    Two(f64, f64),
    One(f64),
    /// real part, imaginary part (the roots are `re ± im i`)
    Complex(f64, f64),
}

/// Roots of `a x^2 + b x + c`.
pub fn quadratic(a: f64, b: f64, c: f64) -> Result<(f64, Roots), MathError> {
    if a == 0.0 {
        return Err(MathError::Eval(
            "a must not be 0 (that is a linear equation: x = -c/b)".into(),
        ));
    }
    let disc = b * b - 4.0 * a * c;
    let roots = if disc > 0.0 {
        // numerically stable form
        let q = -0.5 * (b + b.signum().max(0.0).mul_add(2.0, -1.0) * disc.sqrt());
        let (x1, x2) = (q / a, if q == 0.0 { 0.0 } else { c / q });
        Roots::Two(x1.min(x2), x1.max(x2))
    } else if disc == 0.0 {
        Roots::One(-b / (2.0 * a))
    } else {
        Roots::Complex(-b / (2.0 * a), (-disc).sqrt() / (2.0 * a).abs())
    };
    Ok((disc, roots))
}

/// Real roots of `expr` in `[from, to]`, found by scanning for sign changes and bisecting.
pub fn roots(expr: &str, var: &str, from: f64, to: f64) -> Result<Vec<f64>, MathError> {
    if !(from < to) {
        return Err(MathError::Eval("from must be less than to".into()));
    }
    let e = parse(expr)?;
    let steps = 20_000;
    let h = (to - from) / steps as f64;
    let f = |x: f64| e.eval_at(var, x).ok();
    let mut out: Vec<f64> = vec![];
    let mut prev = f(from);
    for i in 1..=steps {
        let (a, b) = (from + (i - 1) as f64 * h, from + i as f64 * h);
        let cur = f(b);
        if let (Some(p), Some(c)) = (prev, cur) {
            if p == 0.0 {
                out.push(a);
            } else if p * c < 0.0 {
                let (mut lo, mut hi) = (a, b);
                for _ in 0..80 {
                    let mid = 0.5 * (lo + hi);
                    match f(mid) {
                        Some(m) if m * p <= 0.0 => hi = mid,
                        Some(_) => lo = mid,
                        None => break,
                    }
                }
                out.push(0.5 * (lo + hi));
            }
        }
        prev = cur;
    }
    if prev == Some(0.0) {
        out.push(to);
    }
    out.dedup_by(|a, b| (*a - *b).abs() < h);
    Ok(out)
}

// ------------------------------------------------------------------ geometry

/// Area, perimeter and volume of a shape. Parameters may carry units: `r=2_m`.
pub fn geometry(shape: &str, p: &HashMap<String, String>) -> Result<Value, MathError> {
    let get = |n: &str| -> Result<Quantity, MathError> {
        let q = parse_value(
            p.get(n)
                .ok_or_else(|| MathError::Eval(format!("`{n}` is required for a {shape}")))?,
        )?;
        if q.value < 0.0 {
            return Err(MathError::Eval(format!("`{n}` must not be negative")));
        }
        Ok(q)
    };
    let mut out = utils::Value::object();
    let mut put = |k: &str, q: Quantity| {
        out.set(
            k,
            json_obj! {"value" => q.value, "unit" => q.unit_name(), "text" => q.display()},
        )
    };
    let sq = |q: Quantity, k: f64| Quantity {
        value: q.value * q.value * k,
        dim: q.dim.pow(2),
        long: q.long,
    };
    let area_of = |a: Quantity, b: Quantity, k: f64| Quantity {
        value: a.value * b.value * k,
        dim: a.dim.mul(b.dim),
        long: a.long || b.long,
    };
    let cube = |q: Quantity, k: f64| Quantity {
        value: q.value.powi(3) * k,
        dim: q.dim.pow(3),
        long: q.long,
    };
    let len = |q: Quantity, k: f64| Quantity {
        value: q.value * k,
        ..q
    };
    match shape {
        "circle" => {
            let r = get("r")?;
            put("area", sq(r, PI));
            put("perimeter", len(r, 2.0 * PI));
        }
        "square" => {
            let s = get("s")?;
            put("area", sq(s, 1.0));
            put("perimeter", len(s, 4.0));
        }
        "rectangle" => {
            let (w, h) = (get("w")?, get("h")?);
            if w.dim != h.dim {
                return Err(MathError::Eval("w and h must have the same unit".into()));
            }
            put("area", area_of(w, h, 1.0));
            put(
                "perimeter",
                Quantity {
                    value: 2.0 * (w.value + h.value),
                    ..w
                },
            );
        }
        "triangle" => {
            let (a, b, c) = (get("a")?, get("b")?, get("c")?);
            if a.dim != b.dim || b.dim != c.dim {
                return Err(MathError::Eval("a, b and c must have the same unit".into()));
            }
            let (x, y, z) = (a.value, b.value, c.value);
            if x + y <= z || x + z <= y || y + z <= x {
                return Err(MathError::Eval("those sides do not make a triangle".into()));
            }
            let s = (x + y + z) / 2.0;
            put(
                "area",
                Quantity {
                    value: (s * (s - x) * (s - y) * (s - z)).sqrt(),
                    dim: a.dim.pow(2),
                    long: a.long,
                },
            );
            put(
                "perimeter",
                Quantity {
                    value: x + y + z,
                    ..a
                },
            );
        }
        "sphere" => {
            let r = get("r")?;
            put("area", sq(r, 4.0 * PI));
            put("volume", cube(r, 4.0 / 3.0 * PI));
        }
        "cube" => {
            let s = get("s")?;
            put("area", sq(s, 6.0));
            put("volume", cube(s, 1.0));
        }
        "cylinder" => {
            let (r, h) = (get("r")?, get("h")?);
            put(
                "area",
                Quantity {
                    value: 2.0 * PI * r.value * (r.value + h.value),
                    dim: r.dim.pow(2),
                    long: r.long || h.long,
                },
            );
            put(
                "volume",
                Quantity {
                    value: PI * r.value * r.value * h.value,
                    dim: r.dim.pow(2).mul(h.dim),
                    long: r.long || h.long,
                },
            );
        }
        "cone" => {
            let (r, h) = (get("r")?, get("h")?);
            let slant = (r.value * r.value + h.value * h.value).sqrt();
            put(
                "area",
                Quantity {
                    value: PI * r.value * (r.value + slant),
                    dim: r.dim.pow(2),
                    long: r.long || h.long,
                },
            );
            put(
                "volume",
                Quantity {
                    value: PI * r.value * r.value * h.value / 3.0,
                    dim: r.dim.pow(2).mul(h.dim),
                    long: r.long || h.long,
                },
            );
        }
        other => {
            return Err(MathError::Unsupported(format!(
                "shape `{other}` (circle, square, rectangle, triangle, sphere, cube, cylinder, cone)"
            )));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6 * b.abs().max(1.0)
    }

    #[test]
    fn rules_agree_with_direct_differentiation() {
        for (rule, f, g) in [
            ("product", "sin(x)", "x^2"),
            ("quotient", "x^3", "cos(x)+2"),
            ("sum", "x^2", "exp(x)"),
            ("chain", "sin(u)", "x^2+1"),
        ] {
            let r = apply_rule(rule, f, g, "x").unwrap();
            let got = parse(r.get("result").unwrap().as_str().unwrap()).unwrap();
            let whole = match rule {
                "product" => format!("({f})*({g})"),
                "quotient" => format!("({f})/({g})"),
                "sum" => format!("({f})+({g})"),
                _ => "sin(x^2+1)".to_string(),
            };
            let want = parse(&whole).unwrap().derivative("x").unwrap();
            for x in [0.3, 1.1, 2.0] {
                assert!(
                    close(got.eval_at("x", x).unwrap(), want.eval_at("x", x).unwrap()),
                    "{rule} at {x}: {} vs {}",
                    got,
                    want
                );
            }
        }
        let p = apply_rule("power", "x", "3", "x").unwrap();
        assert!(close(
            parse(p.get("result").unwrap().as_str().unwrap())
                .unwrap()
                .eval_at("x", 2.0)
                .unwrap(),
            12.0
        ));
        assert!(apply_rule("magic", "x", "x", "x").is_err());
    }

    #[test]
    fn cosine_as_a_series() {
        let s = series("cos", 1.0, 8).unwrap();
        assert!(s.error < 1e-10, "{}", s.error);
        assert!(close(s.terms[1], -0.5) && close(s.terms[2], 1.0 / 24.0));
        assert!(
            series("cos", 1.0, 2).unwrap().error > 1e-3,
            "fewer terms is less accurate"
        );
        for (k, x) in [
            ("sin", 0.7),
            ("exp", 1.5),
            ("ln1p", 0.5),
            ("atan", 0.5),
            ("geometric", 0.3),
        ] {
            assert!(series(k, x, 40).unwrap().error < 1e-6, "{k}");
        }
        assert!(
            series("ln1p", 2.0, 5).is_err()
                && series("geometric", 1.0, 5).is_err()
                && series("sin", 1.0, 0).is_err()
                && series("zeta", 1.0, 3).is_err()
        );
    }

    #[test]
    fn taylor_polynomials() {
        let c = taylor("cos(x)", "x", 0.0, 6).unwrap();
        assert!(
            close(c[0], 1.0)
                && c[1].abs() < 1e-12
                && close(c[2], -0.5)
                && close(c[4], 1.0 / 24.0)
                && close(c[6], -1.0 / 720.0)
        );
        assert_eq!(
            taylor_text(&c[..5], "x", 0.0),
            "1 - 0.5*x^2 + 0.0416666667*x^4"
        );
        let e = taylor("exp(x)", "x", 1.0, 5).unwrap();
        assert!(close(e[0], std::f64::consts::E) && close(e[3], std::f64::consts::E / 6.0));
        assert!(taylor("x", "x", 0.0, 13).is_err());
        assert!(
            (series_sum("1/n^2", "n", 1, 100_000).unwrap() - (PI * PI / 6.0 - 1e-5)).abs() < 1e-6,
            "partial sum is short of pi^2/6 by about 1/N"
        );
        assert!(series_sum("n", "n", 5, 1).is_err());
    }

    #[test]
    fn trig_values() {
        let t = trig(30.0, "deg").unwrap();
        assert!(
            close(t.get("sin").unwrap().as_f64().unwrap(), 0.5)
                && close(t.get("cos").unwrap().as_f64().unwrap(), 3f64.sqrt() / 2.0)
        );
        assert!(close(
            t.get("identity_sin2_plus_cos2").unwrap().as_f64().unwrap(),
            1.0
        ));
        let r = trig(90.0, "deg").unwrap();
        assert!(r.get("tan").unwrap().is_null(), "tan(90 deg) is undefined");
        assert!(close(
            trig(1.0, "turn")
                .unwrap()
                .get("radians")
                .unwrap()
                .as_f64()
                .unwrap(),
            2.0 * PI
        ));
        assert!(trig(1.0, "grad").is_err());
    }

    #[test]
    fn quadratic_and_roots() {
        assert_eq!(quadratic(1.0, -3.0, 2.0).unwrap().1, Roots::Two(1.0, 2.0));
        assert_eq!(quadratic(1.0, -2.0, 1.0).unwrap().1, Roots::One(1.0));
        assert_eq!(
            quadratic(1.0, 0.0, 1.0).unwrap().1,
            Roots::Complex(0.0, 1.0)
        );
        assert!(quadratic(0.0, 1.0, 1.0).is_err());
        let Roots::Two(a, b) = quadratic(1.0, 1e8, 1.0).unwrap().1 else {
            panic!()
        };
        assert!(
            close(b, -1e-8) && close(a, -1e8),
            "stable for ill-conditioned input: {a} {b}"
        );
        let r = roots("x^3 - x", "x", -2.0, 2.0).unwrap();
        assert_eq!(r.len(), 3, "{r:?}");
        assert!(close(r[0], -1.0) && r[1].abs() < 1e-6 && close(r[2], 1.0));
        assert!(roots("x^2+1", "x", -5.0, 5.0).unwrap().is_empty());
        assert!(roots("x", "x", 1.0, 1.0).is_err());
    }

    #[test]
    fn geometry_with_units() {
        let p = |a: &[(&str, &str)]| {
            a.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<HashMap<_, _>>()
        };
        let c = geometry("circle", &p(&[("r", "2_m")])).unwrap();
        assert!(close(
            c.path("area.value").unwrap().as_f64().unwrap(),
            4.0 * PI
        ));
        assert_eq!(c.path("area.unit").unwrap().as_str(), Some("m^2"));
        let s = geometry("sphere", &p(&[("r", "1_meter")])).unwrap();
        assert!(close(
            s.path("volume.value").unwrap().as_f64().unwrap(),
            4.0 / 3.0 * PI
        ));
        assert_eq!(s.path("volume.unit").unwrap().as_str(), Some("meter^3"));
        let t = geometry("triangle", &p(&[("a", "3"), ("b", "4"), ("c", "5")])).unwrap();
        assert!(close(t.path("area.value").unwrap().as_f64().unwrap(), 6.0));
        assert!(geometry("triangle", &p(&[("a", "1"), ("b", "1"), ("c", "5")])).is_err());
        assert!(geometry("rectangle", &p(&[("w", "1_m"), ("h", "2_s")])).is_err());
        assert!(geometry("circle", &p(&[])).is_err());
        assert!(geometry("circle", &p(&[("r", "-1")])).is_err());
        assert!(geometry("hexagon", &p(&[])).is_err());
        let cyl = geometry("cylinder", &p(&[("r", "1"), ("h", "2")])).unwrap();
        assert!(close(
            cyl.path("volume.value").unwrap().as_f64().unwrap(),
            2.0 * PI
        ));
    }
}
