//! Numbers and variables that carry units.
//!
//! A number takes its unit after an underscore: `5_m`, `2.5_kilometer|hour`, `9.81_m|s^2`.
//! A variable names its unit the same way: `a_meter / b_second` is a variable `a` measured in meters
//! divided by a variable `b` measured in seconds. Mixing is checked: you cannot add meters to
//! seconds, and `a_meter / b_second` is known to be `meter|second` (a speed) even before any value
//! is given ([`analyze`]). Results are reported in SI, named from the operands' own style
//! (`meter|second` if you wrote long names, `m|s` if you wrote symbols), and `newton` instead of
//! `kg.m|s^2` when the dimension has a name.

use std::collections::HashMap;

use crate::MathError;
use crate::units::{Dim, Unit, name_dim, parse_unit};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quantity {
    /// Value in SI units.
    pub value: f64,
    pub dim: Dim,
    /// Whether the operands used long unit names.
    pub long: bool,
}

impl Quantity {
    pub fn unit_name(&self) -> String {
        name_dim(self.dim, self.long)
    }
    /// Value expressed in `unit` (must have the same dimension).
    pub fn to(&self, unit: &str) -> Result<f64, MathError> {
        let u = parse_unit(unit)?;
        if u.dim != self.dim {
            return Err(MathError::Eval(format!(
                "{} is a {}, not a {}",
                unit,
                name_dim(u.dim, true),
                name_dim(self.dim, true)
            )));
        }
        Ok(self.value / u.factor)
    }
    pub fn display(&self) -> String {
        let u = self.unit_name();
        if u.is_empty() {
            fmt_num(self.value)
        } else {
            format!("{} {}", fmt_num(self.value), u)
        }
    }
}

fn fmt_num(v: f64) -> String {
    if v != 0.0 && (v.abs() >= 1e12 || v.abs() < 1e-6) {
        format!("{v:e}")
    } else {
        format!("{}", (v * 1e12).round() / 1e12)
    }
}

/// What an expression's units come out to, without needing values.
#[derive(Clone, Debug, PartialEq)]
pub struct Analysis {
    pub dimension: Dim,
    pub unit_long: String,
    pub unit_short: String,
}

/// Names of the unit style in `text` (`km` short, `kilometer` long).
fn long_style(text: &str) -> bool {
    text.split(['|', '.'])
        .any(|a| a.split('^').next().unwrap_or("").trim().len() > 3)
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64, Option<String>),
    Ident(String),
    Op(char),
    LParen,
    RParen,
}

fn lex(s: &str) -> Result<Vec<Tok>, MathError> {
    if s.len() > 1000 {
        return Err(MathError::Parse(
            "expression longer than 1000 characters".into(),
        ));
    }
    let c: Vec<char> = s.chars().collect();
    let (mut i, mut out) = (0, vec![]);
    let unit_at = |mut j: usize| -> (usize, String) {
        // after `_`: letters, `|`, `.`, `^`, digits, and `-` right after `^`
        let start = j;
        while j < c.len() {
            let ch = c[j];
            let ok = ch.is_ascii_alphabetic()
                || ch == '|'
                || ch == '^'
                || (ch == '.' && c.get(j + 1).is_some_and(|n| n.is_ascii_alphabetic()))
                || (ch.is_ascii_digit() && j > start && matches!(c[j - 1], '^' | '-'))
                || (ch == '-' && j > start && c[j - 1] == '^');
            if !ok {
                break;
            }
            j += 1;
        }
        (j, c[start..j].iter().collect())
    };
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch.is_ascii_digit()
            || (ch == '.' && c.get(i + 1).is_some_and(|d| d.is_ascii_digit()))
        {
            let st = i;
            while i < c.len() && (c[i].is_ascii_digit() || c[i] == '.') {
                i += 1;
            }
            if i < c.len() && (c[i] == 'e' || c[i] == 'E') {
                let mut j = i + 1;
                if j < c.len() && (c[j] == '+' || c[j] == '-') {
                    j += 1;
                }
                if j < c.len() && c[j].is_ascii_digit() {
                    while j < c.len() && c[j].is_ascii_digit() {
                        j += 1;
                    }
                    i = j;
                }
            }
            let txt: String = c[st..i].iter().collect();
            let n: f64 = txt
                .parse()
                .map_err(|_| MathError::Parse(format!("bad number `{txt}`")))?;
            let mut unit = None;
            if i < c.len() && c[i] == '_' {
                let (j, u) = unit_at(i + 1);
                if u.is_empty() {
                    return Err(MathError::Parse("a unit must follow `_`".into()));
                }
                unit = Some(u);
                i = j;
            }
            out.push(Tok::Num(n, unit));
        } else if ch.is_ascii_alphabetic() {
            let st = i;
            while i < c.len() && (c[i].is_ascii_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            let mut name: String = c[st..i].iter().collect();
            // a variable's unit may use | . ^ too: a_meter|second
            if name.contains('_') && i < c.len() && matches!(c[i], '|' | '^') {
                let (j, extra) = unit_at(i);
                name.push_str(&extra);
                i = j;
            } else if name.contains('_')
                && i < c.len()
                && c[i] == '.'
                && c.get(i + 1).is_some_and(|n| n.is_ascii_alphabetic())
            {
                let (j, extra) = unit_at(i);
                name.push_str(&extra);
                i = j;
            }
            out.push(Tok::Ident(name));
        } else if "+-*/^".contains(ch) {
            out.push(Tok::Op(ch));
            i += 1;
        } else if ch == '(' {
            out.push(Tok::LParen);
            i += 1;
        } else if ch == ')' {
            out.push(Tok::RParen);
            i += 1;
        } else {
            return Err(MathError::Parse(format!("unexpected `{ch}`")));
        }
    }
    Ok(out)
}

struct Ev<'a> {
    toks: Vec<Tok>,
    pos: usize,
    vars: &'a HashMap<String, String>,
    /// Missing variables count as 1 of their unit (for unit analysis).
    lenient: bool,
    depth: usize,
}

type R = Result<Quantity, MathError>;

fn unitless(v: f64) -> Quantity {
    Quantity {
        value: v,
        dim: Dim::NONE,
        long: false,
    }
}

fn with_unit(v: f64, u: &Unit) -> Quantity {
    Quantity {
        value: v * u.factor,
        dim: u.dim,
        long: long_style(&u.text),
    }
}

impl Ev<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn expr(&mut self) -> R {
        let mut l = self.term()?;
        while let Some(Tok::Op(o @ ('+' | '-'))) = self.peek().cloned() {
            self.pos += 1;
            let r = self.term()?;
            if l.dim != r.dim {
                return Err(MathError::Eval(format!(
                    "cannot {} {} and {}",
                    if o == '+' { "add" } else { "subtract" },
                    describe(l.dim),
                    describe(r.dim)
                )));
            }
            l = Quantity {
                value: if o == '+' {
                    l.value + r.value
                } else {
                    l.value - r.value
                },
                dim: l.dim,
                long: l.long || r.long,
            };
        }
        Ok(l)
    }
    fn term(&mut self) -> R {
        let mut l = self.unary()?;
        while let Some(Tok::Op(o @ ('*' | '/'))) = self.peek().cloned() {
            self.pos += 1;
            let r = self.unary()?;
            l = if o == '*' {
                Quantity {
                    value: l.value * r.value,
                    dim: l.dim.mul(r.dim),
                    long: l.long || r.long,
                }
            } else {
                if r.value == 0.0 && !self.lenient {
                    return Err(MathError::Eval("division by zero".into()));
                }
                Quantity {
                    value: l.value / r.value,
                    dim: l.dim.div(r.dim),
                    long: l.long || r.long,
                }
            };
        }
        Ok(l)
    }
    fn unary(&mut self) -> R {
        match self.peek() {
            Some(Tok::Op('-')) => {
                self.pos += 1;
                let q = self.unary()?;
                Ok(Quantity {
                    value: -q.value,
                    ..q
                })
            }
            Some(Tok::Op('+')) => {
                self.pos += 1;
                self.unary()
            }
            _ => self.power(),
        }
    }
    fn power(&mut self) -> R {
        let base = self.atom()?;
        if let Some(Tok::Op('^')) = self.peek() {
            self.pos += 1;
            self.depth += 1;
            if self.depth > 50 {
                return Err(MathError::Parse("expression nested too deeply".into()));
            }
            let e = self.unary()?; // right associative
            self.depth -= 1;
            if !e.dim.is_none() {
                return Err(MathError::Eval(format!(
                    "an exponent cannot have a unit ({})",
                    describe(e.dim)
                )));
            }
            let n = e.value;
            if base.dim.is_none() {
                return Ok(Quantity {
                    value: base.value.powf(n),
                    ..base
                });
            }
            let dim = if n.fract() == 0.0 && n.abs() <= 12.0 {
                base.dim.pow(n as i32)
            } else if n == 0.5 {
                base.dim.sqrt().ok_or_else(|| {
                    MathError::Eval(format!(
                        "cannot take the square root of {}",
                        describe(base.dim)
                    ))
                })?
            } else {
                return Err(MathError::Eval(format!(
                    "{} can only be raised to whole powers (or 0.5)",
                    describe(base.dim)
                )));
            };
            return Ok(Quantity {
                value: base.value.powf(n),
                dim,
                long: base.long,
            });
        }
        Ok(base)
    }
    fn atom(&mut self) -> R {
        let t = self
            .peek()
            .cloned()
            .ok_or_else(|| MathError::Parse("expression ended unexpectedly".into()))?;
        self.pos += 1;
        match t {
            Tok::Num(n, None) => Ok(unitless(n)),
            Tok::Num(n, Some(u)) => Ok(with_unit(n, &parse_unit(&u)?)),
            Tok::LParen => {
                self.depth += 1;
                if self.depth > 50 {
                    return Err(MathError::Parse("expression nested too deeply".into()));
                }
                let q = self.expr()?;
                self.depth -= 1;
                match self.peek() {
                    Some(Tok::RParen) => {
                        self.pos += 1;
                        Ok(q)
                    }
                    _ => Err(MathError::Parse("missing `)`".into())),
                }
            }
            Tok::Ident(name) => {
                if let Some(Tok::LParen) = self.peek() {
                    self.pos += 1;
                    let arg = self.expr()?;
                    match self.peek() {
                        Some(Tok::RParen) => self.pos += 1,
                        _ => return Err(MathError::Parse("missing `)`".into())),
                    }
                    return func(&name, arg);
                }
                self.variable(&name)
            }
            Tok::Op(o) => Err(MathError::Parse(format!("unexpected `{o}`"))),
            Tok::RParen => Err(MathError::Parse("unexpected `)`".into())),
        }
    }

    fn variable(&self, name: &str) -> R {
        // value as given for the full name (`a_meter`) or the bare name (`a`)
        let (bare, unit_text) = match name.split_once('_') {
            Some((b, u)) => (b, Some(u)),
            None => (name, None),
        };
        let unit = unit_text.and_then(|u| parse_unit(u).ok());
        let given = self.vars.get(name).or_else(|| self.vars.get(bare));
        match (given, &unit) {
            (Some(raw), unit) => {
                let q = parse_value(raw)?;
                match unit {
                    // `a_meter` = 10 means ten meters; `a_meter` = 3_km is converted
                    Some(u) if q.dim.is_none() => Ok(with_unit(q.value, u)),
                    Some(u) if q.dim != u.dim => Err(MathError::Eval(format!(
                        "`{name}` is declared in {} but was given {}",
                        describe(u.dim),
                        describe(q.dim)
                    ))),
                    _ => Ok(q),
                }
            }
            (None, None) => match name {
                "pi" => Ok(unitless(std::f64::consts::PI)),
                "e" => Ok(unitless(std::f64::consts::E)),
                _ if self.lenient => Ok(unitless(1.0)),
                _ => Err(MathError::Eval(format!("no value for `{name}`"))),
            },
            (None, Some(u)) if self.lenient => Ok(with_unit(1.0, u)),
            (None, Some(_)) => Err(MathError::Eval(format!("no value for `{name}`"))),
        }
    }
}

fn describe(d: Dim) -> String {
    if d.is_none() {
        "a plain number".into()
    } else {
        name_dim(d, true)
    }
}

fn func(name: &str, a: Quantity) -> R {
    let need_plain = |a: Quantity| -> Result<f64, MathError> {
        if a.dim.is_none() {
            Ok(a.value)
        } else {
            Err(MathError::Eval(format!(
                "{name}() needs a plain number or an angle, not {}",
                describe(a.dim)
            )))
        }
    };
    let f = match name {
        "sin" => need_plain(a)?.sin(),
        "cos" => need_plain(a)?.cos(),
        "tan" => need_plain(a)?.tan(),
        "asin" => need_plain(a)?.asin(),
        "acos" => need_plain(a)?.acos(),
        "atan" => need_plain(a)?.atan(),
        "exp" => need_plain(a)?.exp(),
        "ln" => need_plain(a)?.ln(),
        "log" => need_plain(a)?.log10(),
        "abs" => {
            return Ok(Quantity {
                value: a.value.abs(),
                ..a
            });
        }
        "sqrt" => {
            let dim = a.dim.sqrt().ok_or_else(|| {
                MathError::Eval(format!(
                    "cannot take the square root of {}",
                    describe(a.dim)
                ))
            })?;
            return Ok(Quantity {
                value: a.value.sqrt(),
                dim,
                long: a.long,
            });
        }
        _ => return Err(MathError::Parse(format!("unknown function `{name}`"))),
    };
    if f.is_finite() {
        Ok(unitless(f))
    } else {
        Err(MathError::Eval(format!("{name}() is not defined there")))
    }
}

fn run(src: &str, vars: &HashMap<String, String>, lenient: bool) -> R {
    let mut ev = Ev {
        toks: lex(src)?,
        pos: 0,
        vars,
        lenient,
        depth: 0,
    };
    let q = ev.expr()?;
    if ev.pos != ev.toks.len() {
        return Err(MathError::Parse(
            "unexpected text after the expression".into(),
        ));
    }
    if !q.value.is_finite() && !lenient {
        return Err(MathError::Eval("the result is not a finite number".into()));
    }
    Ok(q)
}

/// A value such as `10`, `3.5_km` or `9.81_m|s^2`.
pub fn parse_value(s: &str) -> R {
    run(s, &HashMap::new(), false)
}

/// Evaluate with unit checking. `vars` maps a variable (`a_meter` or `a`) to a value text (`10`, `3_km`).
pub fn eval_quantity(src: &str, vars: &HashMap<String, String>) -> R {
    run(src, vars, false)
}

/// The unit an expression has, without values: `a_meter / b_second` is `meter|second`.
pub fn analyze(src: &str) -> Result<Analysis, MathError> {
    let q = run(src, &HashMap::new(), true)?;
    Ok(Analysis {
        dimension: q.dim,
        unit_long: name_dim(q.dim, true),
        unit_short: name_dim(q.dim, false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(p: &[(&str, &str)]) -> HashMap<String, String> {
        p.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }
    fn ev(s: &str) -> Quantity {
        eval_quantity(s, &HashMap::new()).unwrap()
    }

    #[test]
    fn numbers_carry_units() {
        let q = ev("5_km + 300_m");
        assert!((q.value - 5300.0).abs() < 1e-9);
        assert_eq!(q.unit_name(), "m", "short symbols in, short name out");
        assert_eq!(ev("5_kilometer + 300_meter").unit_name(), "meter");
        assert_eq!(ev("2_kg * 3_m|s^2").unit_name(), "N");
        assert_eq!(ev("2_kilogram * 3_meter|second^2").unit_name(), "newton");
        assert!((ev("2_kg * 3_m|s^2").value - 6.0).abs() < 1e-12);
        assert_eq!(ev("3 * 4").display(), "12");
        assert_eq!(ev("10_m / 2_s").display(), "5 m|s");
        assert!((ev("90_km|h").value - 25.0).abs() < 1e-9);
        assert!(
            (ev("sin(90_deg)").value - 1.0).abs() < 1e-12,
            "degrees are an angle unit"
        );
        assert!((ev("2.5e3_m").value - 2500.0).abs() < 1e-9);
    }

    #[test]
    fn variables_with_units_and_unit_intelligence() {
        // a_meter / b_second = c_meter|second
        let a = analyze("a_meter / b_second").unwrap();
        assert_eq!(a.unit_long, "meter|second");
        assert_eq!(a.unit_short, "m|s");
        assert_eq!(analyze("a_kg * b_m|s^2").unwrap().unit_long, "newton");
        assert_eq!(
            analyze("a_meter / b_second / c_second").unwrap().unit_long,
            "meter|second^2"
        );
        assert_eq!(analyze("a_newton * b_meter").unwrap().unit_long, "joule");
        assert_eq!(analyze("a_joule / b_second").unwrap().unit_long, "watt");
        assert_eq!(analyze("a_meter / b_meter").unwrap().unit_long, "");

        let q = eval_quantity(
            "a_meter / b_second",
            &vars(&[("a_meter", "10"), ("b_second", "4")]),
        )
        .unwrap();
        assert_eq!((q.value, q.unit_name()), (2.5, "meter|second".to_string()));
        // a value given with its own unit is converted to the declared one
        let q = eval_quantity(
            "a_meter / b_second",
            &vars(&[("a_meter", "1_km"), ("b_second", "100")]),
        )
        .unwrap();
        assert!((q.value - 10.0).abs() < 1e-9);
        // a bare variable takes its unit from the value
        assert_eq!(
            eval_quantity("x * 2", &vars(&[("x", "3_kg")]))
                .unwrap()
                .display(),
            "6 kg"
        );
    }

    #[test]
    fn mistakes_are_caught() {
        let err = |s: &str| eval_quantity(s, &HashMap::new()).unwrap_err().to_string();
        assert!(err("5_m + 3_s").contains("cannot add meter and second"));
        assert!(err("5_m - 3").contains("plain number"));
        assert!(err("5_furlong").contains("unknown unit"));
        assert!(err("sin(5_m)").contains("sin()"));
        assert!(err("sqrt(5_m)").contains("square root"));
        assert!(err("2^(3_m)").contains("exponent"));
        assert!(err("(5_m)^0.3").contains("whole powers"));
        assert!(err("1_m / 0").contains("division by zero"));
        assert!(err("x_m").contains("no value"));
        assert!(err("5_").contains("unit must follow"));
        assert!(err("5 +").contains("ended"));
        assert!(
            eval_quantity("a_meter", &vars(&[("a_meter", "3_s")]))
                .unwrap_err()
                .to_string()
                .contains("declared in meter")
        );
        assert!(err(&"(".repeat(200)).contains("deeply"));
        assert_eq!(ev("(3_m)^2").unit_name(), "m^2");
        assert_eq!(ev("sqrt(9_m^2)").unit_name(), "m");
    }

    #[test]
    fn to_converts() {
        let q = ev("100_m / 10_s");
        assert!((q.to("km|h").unwrap() - 36.0).abs() < 1e-9);
        assert!(q.to("kg").is_err());
    }
}
