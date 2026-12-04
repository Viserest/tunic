//! Units and dimensions.
//!
//! A unit is written `name` or `name^n`, joined with `.` (times) and `|` (per):
//! `meter|second`, `m|s^2`, `kg.m|s^2`. Everything after the first `|` is in the denominator,
//! so `kg|m|s` means kilogram per (meter times second). Long names (`kilometer`, `meters`) and short
//! symbols (`km`) both work, and SI prefixes apply to every unit that allows them.

use std::fmt;

use crate::MathError;

/// Exponents of the seven SI base dimensions: length, mass, time, current, temperature, amount, luminosity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Dim(pub [i8; 7]);

const BASE_LONG: [&str; 7] = [
    "meter", "kilogram", "second", "ampere", "kelvin", "mole", "candela",
];
const BASE_SHORT: [&str; 7] = ["m", "kg", "s", "A", "K", "mol", "cd"];

impl Dim {
    pub const NONE: Dim = Dim([0; 7]);
    pub fn is_none(&self) -> bool {
        *self == Dim::NONE
    }
    pub fn mul(self, o: Dim) -> Dim {
        let mut d = self.0;
        for (i, x) in o.0.iter().enumerate() {
            d[i] += x;
        }
        Dim(d)
    }
    pub fn div(self, o: Dim) -> Dim {
        let mut d = self.0;
        for (i, x) in o.0.iter().enumerate() {
            d[i] -= x;
        }
        Dim(d)
    }
    pub fn pow(self, n: i32) -> Dim {
        let mut d = self.0;
        for x in d.iter_mut() {
            *x = (*x as i32 * n) as i8;
        }
        Dim(d)
    }
    /// Square root, when every exponent is even.
    pub fn sqrt(self) -> Option<Dim> {
        self.0
            .iter()
            .all(|x| x % 2 == 0)
            .then(|| Dim(self.0.map(|x| x / 2)))
    }
}

struct Def {
    long: &'static str,
    short: &'static str,
    /// Value of one unit in SI.
    factor: f64,
    dim: Dim,
    /// SI prefixes allowed (`km`, `millisecond`)
    prefixes: bool,
    /// Preferred for naming a result of this dimension.
    derived: bool,
}

const fn d(l: i8, m: i8, t: i8, i: i8, k: i8, n: i8, c: i8) -> Dim {
    Dim([l, m, t, i, k, n, c])
}

const fn def(
    long: &'static str,
    short: &'static str,
    factor: f64,
    dim: Dim,
    prefixes: bool,
    derived: bool,
) -> Def {
    Def {
        long,
        short,
        factor,
        dim,
        prefixes,
        derived,
    }
}

const LENGTH: Dim = d(1, 0, 0, 0, 0, 0, 0);
const MASS: Dim = d(0, 1, 0, 0, 0, 0, 0);
const TIME: Dim = d(0, 0, 1, 0, 0, 0, 0);

const UNITS: &[Def] = &[
    def("meter", "m", 1.0, LENGTH, true, false),
    def("gram", "g", 1e-3, MASS, true, false),
    def("second", "s", 1.0, TIME, true, false),
    def("ampere", "A", 1.0, d(0, 0, 0, 1, 0, 0, 0), true, false),
    def("kelvin", "K", 1.0, d(0, 0, 0, 0, 1, 0, 0), true, false),
    def("mole", "mol", 1.0, d(0, 0, 0, 0, 0, 1, 0), true, false),
    def("candela", "cd", 1.0, d(0, 0, 0, 0, 0, 0, 1), true, false),
    def("newton", "N", 1.0, d(1, 1, -2, 0, 0, 0, 0), true, true),
    def("joule", "J", 1.0, d(2, 1, -2, 0, 0, 0, 0), true, true),
    def("watt", "W", 1.0, d(2, 1, -3, 0, 0, 0, 0), true, true),
    def("pascal", "Pa", 1.0, d(-1, 1, -2, 0, 0, 0, 0), true, true),
    def("hertz", "Hz", 1.0, d(0, 0, -1, 0, 0, 0, 0), true, true),
    def("coulomb", "C", 1.0, d(0, 0, 1, 1, 0, 0, 0), true, true),
    def("volt", "V", 1.0, d(2, 1, -3, -1, 0, 0, 0), true, true),
    def("ohm", "ohm", 1.0, d(2, 1, -3, -2, 0, 0, 0), true, true),
    def("farad", "F", 1.0, d(-2, -1, 4, 2, 0, 0, 0), true, true),
    def("henry", "H", 1.0, d(2, 1, -2, -2, 0, 0, 0), true, true),
    def("tesla", "T", 1.0, d(0, 1, -2, -1, 0, 0, 0), true, true),
    def("liter", "L", 1e-3, d(3, 0, 0, 0, 0, 0, 0), true, false),
    def("minute", "min", 60.0, TIME, false, false),
    def("hour", "h", 3600.0, TIME, false, false),
    def("day", "d", 86400.0, TIME, false, false),
    def("inch", "in", 0.0254, LENGTH, false, false),
    def("foot", "ft", 0.3048, LENGTH, false, false),
    def("yard", "yd", 0.9144, LENGTH, false, false),
    def("mile", "mi", 1609.344, LENGTH, false, false),
    def("pound", "lb", 0.45359237, MASS, false, false),
    def("ounce", "oz", 0.028349523125, MASS, false, false),
    def("tonne", "t", 1000.0, MASS, false, false),
    def("radian", "rad", 1.0, Dim::NONE, false, false),
    def(
        "degree",
        "deg",
        std::f64::consts::PI / 180.0,
        Dim::NONE,
        false,
        false,
    ),
    def("percent", "pct", 0.01, Dim::NONE, false, false),
];

const PREFIXES: &[(&str, &str, f64)] = &[
    ("tera", "T", 1e12),
    ("giga", "G", 1e9),
    ("mega", "M", 1e6),
    ("kilo", "k", 1e3),
    ("hecto", "h", 1e2),
    ("centi", "c", 1e-2),
    ("milli", "m", 1e-3),
    ("micro", "u", 1e-6),
    ("nano", "n", 1e-9),
    ("pico", "p", 1e-12),
];

/// A resolved single unit name: factor to SI and dimension.
fn lookup(name: &str) -> Option<(f64, Dim)> {
    let n = name.trim();
    // exact matches first, so `min` is minutes and `mol` is moles, not milli-something
    let try_exact = |s: &str| {
        UNITS
            .iter()
            .find(|u| u.short == s || u.long == s)
            .map(|u| (u.factor, u.dim, u))
    };
    let singular = |s: &str| -> String {
        if let Some(x) = s
            .strip_suffix("es")
            .filter(|x| matches!(x.chars().last(), Some('h' | 's' | 'x')))
        {
            x.to_string()
        } else {
            s.strip_suffix('s').unwrap_or(s).to_string()
        }
    };
    for cand in [n.to_string(), singular(n)] {
        if let Some((f, dm, _)) = try_exact(&cand) {
            return Some((f, dm));
        }
        // "kilogram" is the base mass unit spelled with a prefix on gram: handled by the prefix path
        for (pl, ps, pf) in PREFIXES.iter().chain([("", "", 1.0)].iter()) {
            for (p, long) in [(*pl, true), (*ps, false)] {
                if p.is_empty() && !(pl.is_empty()) {
                    continue;
                }
                if let Some(rest) = cand.strip_prefix(p) {
                    if rest.is_empty() {
                        continue;
                    }
                    if let Some(u) = UNITS.iter().find(|u| {
                        u.prefixes
                            && if long {
                                u.long == rest
                            } else {
                                u.short == rest
                            }
                    }) {
                        return Some((pf * u.factor, u.dim));
                    }
                }
            }
        }
    }
    None
}

/// A parsed unit expression.
#[derive(Clone, Debug, PartialEq)]
pub struct Unit {
    pub factor: f64,
    pub dim: Dim,
    /// The text as written, for display.
    pub text: String,
}

impl fmt::Display for Unit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.text)
    }
}

impl Unit {
    pub const NONE: Unit = Unit {
        factor: 1.0,
        dim: Dim::NONE,
        text: String::new(),
    };
}

/// `kg.m|s^2` -> factor 1, dimension of force.
pub fn parse_unit(s: &str) -> Result<Unit, MathError> {
    let s = s.trim();
    if s.is_empty() {
        return Err(MathError::Parse("empty unit".into()));
    }
    let mut factor = 1.0;
    let mut dim = Dim::NONE;
    for (idx, group) in s.split('|').enumerate() {
        for atom in group.split('.') {
            let (name, exp) = match atom.split_once('^') {
                Some((n, e)) => (
                    n,
                    e.trim()
                        .parse::<i32>()
                        .map_err(|_| MathError::Parse(format!("bad exponent in unit `{s}`")))?,
                ),
                None => (atom, 1),
            };
            if exp.abs() > 12 {
                return Err(MathError::Parse(format!(
                    "exponent too large in unit `{s}`"
                )));
            }
            let (f, dm) = lookup(name)
                .ok_or_else(|| MathError::Parse(format!("unknown unit `{}`", name.trim())))?;
            let e = if idx == 0 { exp } else { -exp };
            factor *= f.powi(e);
            dim = dim.mul(dm.pow(e));
        }
    }
    Ok(Unit {
        factor,
        dim,
        text: s.to_string(),
    })
}

/// Name a dimension: a named derived unit when one fits (`newton`), otherwise built from base units
/// (`meter|second^2`). `long` picks `meter` over `m`.
pub fn name_dim(dim: Dim, long: bool) -> String {
    if dim.is_none() {
        return String::new();
    }
    // single base unit or named derived unit with factor 1
    if let Some(u) = UNITS.iter().find(|u| u.derived && u.dim == dim) {
        return if long { u.long } else { u.short }.to_string();
    }
    let names = if long { BASE_LONG } else { BASE_SHORT };
    let part = |e: i8, i: usize| {
        if e.abs() == 1 {
            names[i].to_string()
        } else {
            format!("{}^{}", names[i], e.abs())
        }
    };
    let num: Vec<String> = dim
        .0
        .iter()
        .enumerate()
        .filter(|(_, e)| **e > 0)
        .map(|(i, e)| part(*e, i))
        .collect();
    let den: Vec<String> = dim
        .0
        .iter()
        .enumerate()
        .filter(|(_, e)| **e < 0)
        .map(|(i, e)| part(*e, i))
        .collect();
    let mut out = if num.is_empty() {
        "1".to_string()
    } else {
        num.join(".")
    };
    for dn in den {
        out.push('|');
        out.push_str(&dn);
    }
    out
}

/// Convert `value` between two units of the same dimension.
pub fn convert(value: f64, from: &str, to: &str) -> Result<f64, MathError> {
    let (a, b) = (parse_unit(from)?, parse_unit(to)?);
    if a.dim != b.dim {
        return Err(MathError::Eval(format!(
            "cannot convert {} ({}) to {} ({})",
            a.text,
            name_dim(a.dim, true),
            b.text,
            name_dim(b.dim, true)
        )));
    }
    Ok(value * a.factor / b.factor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_long_short_and_prefixed() {
        assert_eq!(parse_unit("m").unwrap().dim, LENGTH);
        assert_eq!(parse_unit("meters").unwrap().dim, LENGTH);
        let km = parse_unit("kilometer").unwrap();
        assert_eq!((km.factor, km.dim), (1000.0, LENGTH));
        assert_eq!(parse_unit("km").unwrap().factor, 1000.0);
        assert_eq!(
            parse_unit("kg").unwrap().factor,
            1.0,
            "kilogram is the SI base"
        );
        assert_eq!(
            parse_unit("min").unwrap().factor,
            60.0,
            "min is minutes, not milli-inch"
        );
        assert_eq!(parse_unit("mol").unwrap().dim, d(0, 0, 0, 0, 0, 1, 0));
        assert_eq!(parse_unit("ms").unwrap().factor, 1e-3);
        assert!(parse_unit("furlongs").is_err());
        assert!(parse_unit("").is_err());
        assert!(parse_unit("m^x").is_err());
    }

    #[test]
    fn compound_units_and_per() {
        let v = parse_unit("meter|second").unwrap();
        assert_eq!(v.dim, d(1, 0, -1, 0, 0, 0, 0));
        let f = parse_unit("kg.m|s^2").unwrap();
        assert_eq!(f.dim, d(1, 1, -2, 0, 0, 0, 0));
        assert_eq!(f.dim, parse_unit("newton").unwrap().dim);
        let kmh = parse_unit("km|h").unwrap();
        assert!((kmh.factor - 1000.0 / 3600.0).abs() < 1e-12);
        assert_eq!(
            parse_unit("kg|m|s").unwrap().dim,
            d(-1, 1, -1, 0, 0, 0, 0),
            "everything after the first | is divided"
        );
    }

    #[test]
    fn naming_dimensions() {
        assert_eq!(name_dim(d(1, 0, -1, 0, 0, 0, 0), true), "meter|second");
        assert_eq!(name_dim(d(1, 0, -1, 0, 0, 0, 0), false), "m|s");
        assert_eq!(name_dim(d(1, 0, -2, 0, 0, 0, 0), true), "meter|second^2");
        assert_eq!(name_dim(d(1, 1, -2, 0, 0, 0, 0), true), "newton");
        assert_eq!(name_dim(d(2, 1, -3, -1, 0, 0, 0), false), "V");
        assert_eq!(name_dim(d(2, 0, 0, 0, 0, 0, 0), true), "meter^2");
        assert_eq!(name_dim(d(0, 0, -1, 0, 0, 0, 0), true), "hertz");
        assert_eq!(name_dim(Dim::NONE, true), "");
        // names round-trip
        for dim in [
            d(1, 0, -1, 0, 0, 0, 0),
            d(3, -1, 0, 0, 0, 0, 0),
            d(2, 0, -2, 0, -1, 0, 0),
        ] {
            assert_eq!(parse_unit(&name_dim(dim, true)).unwrap().dim, dim);
        }
    }

    #[test]
    fn conversion() {
        assert!((convert(5.0, "km", "m").unwrap() - 5000.0).abs() < 1e-9);
        assert!((convert(90.0, "km|h", "m|s").unwrap() - 25.0).abs() < 1e-9);
        assert!((convert(1.0, "mile", "km").unwrap() - 1.609344).abs() < 1e-9);
        assert!((convert(180.0, "deg", "rad").unwrap() - std::f64::consts::PI).abs() < 1e-12);
        assert!(
            convert(1.0, "m", "s")
                .unwrap_err()
                .to_string()
                .contains("meter")
        );
    }
}
