//! A library of ready-made formulas, and a solver that finds any one variable.
//!
//! Every formula lists its variables with SI units (and defaults for constants such as `g` and `c`).
//! Give values with or without units (`m=2_kg`, `a=3`); values are converted to the formula's units,
//! so `d=1_km` works in a formula written in meters. [`solve`] solves for the missing variable: exactly
//! when the unknown appears linearly, by Newton iteration otherwise.

use std::collections::HashMap;

use crate::quantity::{eval_quantity, parse_value};
use crate::units::{name_dim, parse_unit};
use crate::{Expr, MathError, parse};

pub struct Var {
    pub symbol: &'static str,
    /// Unit text in SI, e.g. `m|s^2`; empty for plain numbers.
    pub unit: &'static str,
    pub description: &'static str,
    pub default: Option<f64>,
}

pub struct Formula {
    pub id: &'static str,
    pub name: &'static str,
    /// physics, geometry, trig, algebra
    pub category: &'static str,
    /// `lhs = rhs`
    pub equation: &'static str,
    pub vars: &'static [Var],
}

const fn v(symbol: &'static str, unit: &'static str, description: &'static str) -> Var {
    Var {
        symbol,
        unit,
        description,
        default: None,
    }
}
const fn k(
    symbol: &'static str,
    unit: &'static str,
    description: &'static str,
    default: f64,
) -> Var {
    Var {
        symbol,
        unit,
        description,
        default: Some(default),
    }
}

pub const FORMULAS: &[Formula] = &[
    // ---- physics
    Formula {
        id: "newton-second-law",
        name: "Newton's second law",
        category: "physics",
        equation: "F = m*a",
        vars: &[
            v("F", "N", "force"),
            v("m", "kg", "mass"),
            v("a", "m|s^2", "acceleration"),
        ],
    },
    Formula {
        id: "ohms-law",
        name: "Ohm's law",
        category: "physics",
        equation: "V = I*R",
        vars: &[
            v("V", "V", "voltage"),
            v("I", "A", "current"),
            v("R", "ohm", "resistance"),
        ],
    },
    Formula {
        id: "electric-power",
        name: "Electric power",
        category: "physics",
        equation: "P = V*I",
        vars: &[
            v("P", "W", "power"),
            v("V", "V", "voltage"),
            v("I", "A", "current"),
        ],
    },
    Formula {
        id: "mass-energy",
        name: "Mass-energy equivalence",
        category: "physics",
        equation: "E = m*c^2",
        vars: &[
            v("E", "J", "energy"),
            v("m", "kg", "mass"),
            k("c", "m|s", "speed of light", 299_792_458.0),
        ],
    },
    Formula {
        id: "kinetic-energy",
        name: "Kinetic energy",
        category: "physics",
        equation: "KE = 0.5*m*v^2",
        vars: &[
            v("KE", "J", "kinetic energy"),
            v("m", "kg", "mass"),
            v("v", "m|s", "speed"),
        ],
    },
    Formula {
        id: "potential-energy",
        name: "Gravitational potential energy",
        category: "physics",
        equation: "PE = m*g*h",
        vars: &[
            v("PE", "J", "potential energy"),
            v("m", "kg", "mass"),
            k("g", "m|s^2", "gravitational acceleration", 9.80665),
            v("h", "m", "height"),
        ],
    },
    Formula {
        id: "speed",
        name: "Average speed",
        category: "physics",
        equation: "v = d/t",
        vars: &[
            v("v", "m|s", "speed"),
            v("d", "m", "distance"),
            v("t", "s", "time"),
        ],
    },
    Formula {
        id: "acceleration",
        name: "Average acceleration",
        category: "physics",
        equation: "a = dv/t",
        vars: &[
            v("a", "m|s^2", "acceleration"),
            v("dv", "m|s", "change in speed"),
            v("t", "s", "time"),
        ],
    },
    Formula {
        id: "momentum",
        name: "Momentum",
        category: "physics",
        equation: "p = m*v",
        vars: &[
            v("p", "kg.m|s", "momentum"),
            v("m", "kg", "mass"),
            v("v", "m|s", "speed"),
        ],
    },
    Formula {
        id: "work",
        name: "Work",
        category: "physics",
        equation: "W = F*d",
        vars: &[
            v("W", "J", "work"),
            v("F", "N", "force"),
            v("d", "m", "distance"),
        ],
    },
    Formula {
        id: "power",
        name: "Mechanical power",
        category: "physics",
        equation: "P = W/t",
        vars: &[
            v("P", "W", "power"),
            v("W", "J", "work"),
            v("t", "s", "time"),
        ],
    },
    Formula {
        id: "density",
        name: "Density",
        category: "physics",
        equation: "rho = m/V",
        vars: &[
            v("rho", "kg|m^3", "density"),
            v("m", "kg", "mass"),
            v("V", "m^3", "volume"),
        ],
    },
    Formula {
        id: "pressure",
        name: "Pressure",
        category: "physics",
        equation: "p = F/A",
        vars: &[
            v("p", "Pa", "pressure"),
            v("F", "N", "force"),
            v("A", "m^2", "area"),
        ],
    },
    Formula {
        id: "coulomb",
        name: "Coulomb's law",
        category: "physics",
        equation: "F = ke*q1*q2/r^2",
        vars: &[
            v("F", "N", "force"),
            k("ke", "N.m^2|C^2", "Coulomb constant", 8.987_551_792_3e9),
            v("q1", "C", "first charge"),
            v("q2", "C", "second charge"),
            v("r", "m", "distance"),
        ],
    },
    Formula {
        id: "gravitation",
        name: "Newton's law of gravitation",
        category: "physics",
        equation: "F = G*m1*m2/r^2",
        vars: &[
            v("F", "N", "force"),
            k("G", "m^3|kg|s^2", "gravitational constant", 6.6743e-11),
            v("m1", "kg", "first mass"),
            v("m2", "kg", "second mass"),
            v("r", "m", "distance"),
        ],
    },
    Formula {
        id: "ideal-gas",
        name: "Ideal gas law",
        category: "physics",
        equation: "P*V = n*R*T",
        vars: &[
            v("P", "Pa", "pressure"),
            v("V", "m^3", "volume"),
            v("n", "mol", "amount"),
            k("R", "J|mol|K", "gas constant", 8.314_462_618),
            v("T", "K", "temperature"),
        ],
    },
    Formula {
        id: "wave-speed",
        name: "Wave speed",
        category: "physics",
        equation: "v = f*lambda",
        vars: &[
            v("v", "m|s", "wave speed"),
            v("f", "Hz", "frequency"),
            v("lambda", "m", "wavelength"),
        ],
    },
    Formula {
        id: "heat",
        name: "Heat capacity",
        category: "physics",
        equation: "Q = m*c*dT",
        vars: &[
            v("Q", "J", "heat"),
            v("m", "kg", "mass"),
            v("c", "J|kg|K", "specific heat"),
            v("dT", "K", "temperature change"),
        ],
    },
    Formula {
        id: "pendulum",
        name: "Pendulum period",
        category: "physics",
        equation: "T = 2*pi*sqrt(L/g)",
        vars: &[
            v("T", "s", "period"),
            v("L", "m", "length"),
            k("g", "m|s^2", "gravitational acceleration", 9.80665),
        ],
    },
    Formula {
        id: "centripetal",
        name: "Centripetal acceleration",
        category: "physics",
        equation: "a = v^2/r",
        vars: &[
            v("a", "m|s^2", "acceleration"),
            v("v", "m|s", "speed"),
            v("r", "m", "radius"),
        ],
    },
    // ---- geometry
    Formula {
        id: "circle-area",
        name: "Area of a circle",
        category: "geometry",
        equation: "A = pi*r^2",
        vars: &[v("A", "m^2", "area"), v("r", "m", "radius")],
    },
    Formula {
        id: "circumference",
        name: "Circumference",
        category: "geometry",
        equation: "C = 2*pi*r",
        vars: &[v("C", "m", "circumference"), v("r", "m", "radius")],
    },
    Formula {
        id: "sphere-volume",
        name: "Volume of a sphere",
        category: "geometry",
        equation: "V = 4/3*pi*r^3",
        vars: &[v("V", "m^3", "volume"), v("r", "m", "radius")],
    },
    Formula {
        id: "sphere-area",
        name: "Surface of a sphere",
        category: "geometry",
        equation: "A = 4*pi*r^2",
        vars: &[v("A", "m^2", "area"), v("r", "m", "radius")],
    },
    Formula {
        id: "cylinder-volume",
        name: "Volume of a cylinder",
        category: "geometry",
        equation: "V = pi*r^2*h",
        vars: &[
            v("V", "m^3", "volume"),
            v("r", "m", "radius"),
            v("h", "m", "height"),
        ],
    },
    Formula {
        id: "cone-volume",
        name: "Volume of a cone",
        category: "geometry",
        equation: "V = pi*r^2*h/3",
        vars: &[
            v("V", "m^3", "volume"),
            v("r", "m", "radius"),
            v("h", "m", "height"),
        ],
    },
    Formula {
        id: "triangle-area",
        name: "Area of a triangle",
        category: "geometry",
        equation: "A = 0.5*b*h",
        vars: &[
            v("A", "m^2", "area"),
            v("b", "m", "base"),
            v("h", "m", "height"),
        ],
    },
    Formula {
        id: "rectangle-area",
        name: "Area of a rectangle",
        category: "geometry",
        equation: "A = w*h",
        vars: &[
            v("A", "m^2", "area"),
            v("w", "m", "width"),
            v("h", "m", "height"),
        ],
    },
    Formula {
        id: "pythagoras",
        name: "Pythagorean theorem",
        category: "geometry",
        equation: "c^2 = a^2 + b^2",
        vars: &[
            v("a", "m", "leg"),
            v("b", "m", "leg"),
            v("c", "m", "hypotenuse"),
        ],
    },
    Formula {
        id: "law-of-cosines",
        name: "Law of cosines",
        category: "geometry",
        equation: "c^2 = a^2 + b^2 - 2*a*b*cos(C)",
        vars: &[
            v("a", "m", "side"),
            v("b", "m", "side"),
            v("c", "m", "side opposite C"),
            v("C", "rad", "angle"),
        ],
    },
    // ---- trig
    Formula {
        id: "pythagorean-identity",
        name: "Pythagorean identity",
        category: "trig",
        equation: "sin(x)^2 + cos(x)^2 = 1",
        vars: &[v("x", "rad", "angle")],
    },
    Formula {
        id: "tangent",
        name: "Tangent from sine and cosine",
        category: "trig",
        equation: "tan(x) = sin(x)/cos(x)",
        vars: &[v("x", "rad", "angle")],
    },
    Formula {
        id: "law-of-sines",
        name: "Law of sines",
        category: "trig",
        equation: "a/sin(A) = b/sin(B)",
        vars: &[
            v("a", "m", "side"),
            v("A", "rad", "angle opposite a"),
            v("b", "m", "side"),
            v("B", "rad", "angle opposite b"),
        ],
    },
    Formula {
        id: "right-triangle-sine",
        name: "Sine in a right triangle",
        category: "trig",
        equation: "sin(A) = o/h",
        vars: &[
            v("A", "rad", "angle"),
            v("o", "m", "opposite side"),
            v("h", "m", "hypotenuse"),
        ],
    },
    // ---- algebra
    Formula {
        id: "slope-intercept",
        name: "Line (slope-intercept)",
        category: "algebra",
        equation: "y = m*x + b",
        vars: &[
            v("y", "", "y"),
            v("m", "", "slope"),
            v("x", "", "x"),
            v("b", "", "intercept"),
        ],
    },
    Formula {
        id: "slope",
        name: "Slope between two points",
        category: "algebra",
        equation: "m = (y2-y1)/(x2-x1)",
        vars: &[
            v("m", "", "slope"),
            v("x1", "", "x of first point"),
            v("y1", "", "y of first point"),
            v("x2", "", "x of second point"),
            v("y2", "", "y of second point"),
        ],
    },
    Formula {
        id: "distance",
        name: "Distance between two points",
        category: "algebra",
        equation: "d = sqrt((x2-x1)^2 + (y2-y1)^2)",
        vars: &[
            v("d", "", "distance"),
            v("x1", "", "x of first point"),
            v("y1", "", "y of first point"),
            v("x2", "", "x of second point"),
            v("y2", "", "y of second point"),
        ],
    },
    Formula {
        id: "difference-of-squares",
        name: "Difference of squares",
        category: "algebra",
        equation: "a^2 - b^2 = (a-b)*(a+b)",
        vars: &[v("a", "", "a"), v("b", "", "b")],
    },
    Formula {
        id: "compound-interest",
        name: "Compound interest",
        category: "algebra",
        equation: "A = P*(1 + r/n)^(n*t)",
        vars: &[
            v("A", "", "final amount"),
            v("P", "", "principal"),
            v("r", "", "yearly rate (0.05 = 5%)"),
            v("n", "", "compounding periods per year"),
            v("t", "", "years"),
        ],
    },
];

pub fn find(id: &str) -> Option<&'static Formula> {
    FORMULAS.iter().find(|f| f.id == id)
}

impl Formula {
    fn sides(&self) -> Result<(Expr, Expr), MathError> {
        let (l, r) = self
            .equation
            .split_once('=')
            .ok_or_else(|| MathError::Parse("formula has no =".into()))?;
        Ok((parse(l)?, parse(r)?))
    }
    pub fn var(&self, sym: &str) -> Option<&Var> {
        self.vars.iter().find(|x| x.symbol == sym)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Solution {
    pub variable: String,
    pub value: f64,
    pub unit: String,
    /// `exact` (unknown appears linearly) or `numeric`.
    pub method: &'static str,
    /// The values the answer was computed from, in the formula's units.
    pub inputs: Vec<(String, f64)>,
}

/// Solve `formula` for `target`. `given` maps symbols to values (`10`, `2_kg`, `3_km`). Constants with
/// defaults (`g`, `c`, ...) are filled in unless overridden.
pub fn solve(
    f: &Formula,
    target: &str,
    given: &HashMap<String, String>,
) -> Result<Solution, MathError> {
    let tv = f.var(target).ok_or_else(|| {
        MathError::Eval(format!(
            "`{target}` is not a variable of {} ({})",
            f.name,
            f.vars
                .iter()
                .map(|v| v.symbol)
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })?;
    let (l, r) = f.sides()?;
    let mut env: HashMap<String, f64> = HashMap::new();
    let mut inputs = vec![];
    for var in f.vars.iter().filter(|x| x.symbol != target) {
        let unit = if var.unit.is_empty() {
            None
        } else {
            Some(parse_unit(var.unit)?)
        };
        let value = match given.get(var.symbol) {
            Some(raw) => {
                let q = parse_value(raw)?;
                match &unit {
                    Some(u) if q.dim.is_none() => q.value, // plain number: already in the formula's unit
                    Some(u) if q.dim == u.dim => q.value / u.factor,
                    Some(u) => {
                        return Err(MathError::Eval(format!(
                            "`{}` must be a {} ({}), not a {}",
                            var.symbol,
                            name_dim(u.dim, true),
                            var.unit,
                            name_dim(q.dim, true)
                        )));
                    }
                    None if q.dim.is_none() => q.value,
                    None => {
                        return Err(MathError::Eval(format!(
                            "`{}` is a plain number, not a {}",
                            var.symbol,
                            name_dim(q.dim, true)
                        )));
                    }
                }
            }
            None => var.default.ok_or_else(|| {
                MathError::Eval(format!(
                    "a value for `{}` ({}) is needed to find `{target}`",
                    var.symbol, var.description
                ))
            })?,
        };
        env.insert(var.symbol.to_string(), value);
        inputs.push((var.symbol.to_string(), value));
    }
    let mut g = |x: f64| -> Result<f64, MathError> {
        env.insert(target.to_string(), x);
        Ok(l.eval(&env)? - r.eval(&env)?)
    };
    let (value, method) = find_root(&mut g)?;
    let unit_factor = if tv.unit.is_empty() {
        1.0
    } else {
        parse_unit(tv.unit)?.factor
    };
    Ok(Solution {
        variable: target.into(),
        value: value / unit_factor,
        unit: tv.unit.to_string(),
        method,
        inputs,
    })
}

fn find_root(
    g: &mut dyn FnMut(f64) -> Result<f64, MathError>,
) -> Result<(f64, &'static str), MathError> {
    // linear in the unknown? then one division gives the exact answer
    if let (Ok(g0), Ok(g1), Ok(g2)) = (g(0.0), g(1.0), g(2.0)) {
        let s = g1 - g0;
        let scale = g0.abs().max(g1.abs()).max(g2.abs()).max(1e-300);
        if ((g2 - g0) - 2.0 * s).abs() <= 1e-9 * scale && s.abs() > 1e-300 {
            return Ok((-g0 / s, "exact"));
        }
    }
    let mut best: Option<(f64, f64)> = None;
    for start in [1.0, 0.5, 2.0, 10.0, 0.1, 100.0, -1.0, -10.0, 1000.0, 1e-3] {
        let mut x = start;
        for _ in 0..200 {
            let Ok(y) = g(x) else { break };
            let h = (x.abs() * 1e-7).max(1e-9);
            let (Ok(a), Ok(b)) = (g(x + h), g(x - h)) else {
                break;
            };
            let d = (a - b) / (2.0 * h);
            if d == 0.0 || !d.is_finite() {
                break;
            }
            let nx = x - y / d;
            if !nx.is_finite() {
                break;
            }
            if (nx - x).abs() <= 1e-12 * x.abs().max(1.0) {
                x = nx;
                break;
            }
            x = nx;
        }
        if let Ok(y) = g(x) {
            let scale = g(x + 1.0).map(|v| v.abs()).unwrap_or(1.0).max(1.0);
            if y.abs() <= 1e-9 * scale && best.is_none_or(|(bx, _)| x > 0.0 && bx <= 0.0) {
                best = Some((x, y));
            }
        }
    }
    best.map(|(x, _)| (x, "numeric"))
        .ok_or_else(|| MathError::Eval("no solution found for those values".into()))
}

/// Check that both sides of a formula have the same dimension, given the units of its variables.
pub fn check_dimensions(f: &Formula) -> Result<(), MathError> {
    let (l, r) = f
        .equation
        .split_once('=')
        .ok_or_else(|| MathError::Parse("no =".into()))?;
    let vars: HashMap<String, String> = f
        .vars
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let n = format!("{}", 2 + i);
            (
                v.symbol.to_string(),
                if v.unit.is_empty() {
                    n
                } else {
                    format!("{n}_{}", v.unit)
                },
            )
        })
        .collect();
    let (a, b) = (eval_quantity(l, &vars)?, eval_quantity(r, &vars)?);
    if a.dim == b.dim {
        Ok(())
    } else {
        Err(MathError::Eval(format!(
            "{}: left side is {}, right side is {}",
            f.id,
            name_dim(a.dim, true),
            name_dim(b.dim, true)
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(p: &[(&str, &str)]) -> HashMap<String, String> {
        p.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn every_formula_is_dimensionally_consistent_and_parses() {
        let mut ids = std::collections::HashSet::new();
        for f in FORMULAS {
            assert!(ids.insert(f.id), "duplicate id {}", f.id);
            f.sides().unwrap_or_else(|e| panic!("{}: {e}", f.id));
            check_dimensions(f).unwrap_or_else(|e| panic!("{e}"));
            for v in f.vars {
                parse_unit(v.unit)
                    .or_else(|e| {
                        if v.unit.is_empty() {
                            Ok(crate::units::Unit::NONE)
                        } else {
                            Err(e)
                        }
                    })
                    .unwrap_or_else(|e| panic!("{}.{}: {e}", f.id, v.symbol));
            }
        }
        assert!(FORMULAS.len() >= 30);
    }

    #[test]
    fn solves_for_any_variable() {
        let f = find("newton-second-law").unwrap();
        let s = solve(f, "F", &g(&[("m", "2_kg"), ("a", "3")])).unwrap();
        assert_eq!((s.value, s.unit.as_str(), s.method), (6.0, "N", "exact"));
        assert_eq!(
            solve(f, "a", &g(&[("F", "10_N"), ("m", "2_kg")]))
                .unwrap()
                .value,
            5.0
        );
        assert_eq!(
            solve(f, "m", &g(&[("F", "10_kg.m|s^2"), ("a", "5")]))
                .unwrap()
                .value,
            2.0
        );
        // units are converted: 500 g is 0.5 kg
        assert!(
            (solve(f, "F", &g(&[("m", "500_g"), ("a", "2")]))
                .unwrap()
                .value
                - 1.0)
                .abs()
                < 1e-12
        );
        // wrong dimension
        assert!(
            solve(f, "F", &g(&[("m", "2_s"), ("a", "3")]))
                .unwrap_err()
                .to_string()
                .contains("must be a kilogram")
        );
        assert!(
            solve(f, "F", &g(&[("m", "2")]))
                .unwrap_err()
                .to_string()
                .contains("value for `a`")
        );
        assert!(solve(f, "zz", &g(&[])).is_err());
    }

    #[test]
    fn constants_default_and_can_be_overridden() {
        let pe = find("potential-energy").unwrap();
        assert!(
            (solve(pe, "PE", &g(&[("m", "2"), ("h", "10")]))
                .unwrap()
                .value
                - 196.133)
                .abs()
                < 1e-9
        );
        assert!(
            (solve(pe, "PE", &g(&[("m", "2"), ("h", "10"), ("g", "1.62")]))
                .unwrap()
                .value
                - 32.4)
                .abs()
                < 1e-9,
            "on the moon"
        );
        let e = find("mass-energy").unwrap();
        assert!(
            (solve(e, "E", &g(&[("m", "1")])).unwrap().value - 8.987_551_787_368_176e16).abs()
                / 8.99e16
                < 1e-12
        );
    }

    #[test]
    fn nonlinear_unknowns_use_newton() {
        let c = find("circle-area").unwrap();
        let s = solve(c, "r", &g(&[("A", "78.53981633974483")])).unwrap();
        assert!(
            (s.value - 5.0).abs() < 1e-6 && s.method == "numeric",
            "{s:?}"
        );
        let p = find("pythagoras").unwrap();
        assert!((solve(p, "c", &g(&[("a", "3"), ("b", "4")])).unwrap().value - 5.0).abs() < 1e-6);
        assert!((solve(p, "a", &g(&[("c", "5"), ("b", "4")])).unwrap().value - 3.0).abs() < 1e-6);
        let pend = find("pendulum").unwrap();
        let l = solve(pend, "L", &g(&[("T", "2")])).unwrap().value;
        assert!((l - 0.99363).abs() < 1e-4, "{l}");
        let ci = find("compound-interest").unwrap();
        let a = solve(
            ci,
            "A",
            &g(&[("P", "1000"), ("r", "0.05"), ("n", "12"), ("t", "10")]),
        )
        .unwrap()
        .value;
        assert!((a - 1647.0095).abs() < 1e-3, "{a}");
        let years = solve(
            ci,
            "t",
            &g(&[("A", "2000"), ("P", "1000"), ("r", "0.05"), ("n", "1")]),
        )
        .unwrap()
        .value;
        assert!((years - 14.2067).abs() < 1e-3, "{years}");
        // no real solution
        assert!(solve(p, "c", &g(&[("a", "i"), ("b", "4")])).is_err());
    }

    #[test]
    fn results_use_the_formula_unit() {
        // distance in km gives back meters
        let s = find("speed").unwrap();
        assert_eq!(
            solve(s, "v", &g(&[("d", "1_km"), ("t", "100")]))
                .unwrap()
                .value,
            10.0
        );
        assert!(
            (solve(s, "d", &g(&[("v", "36_km|h"), ("t", "10")]))
                .unwrap()
                .value
                - 100.0)
                .abs()
                < 1e-9
        );
    }
}
