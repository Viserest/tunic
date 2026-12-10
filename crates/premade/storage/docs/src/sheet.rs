//! The spreadsheet engine: a sparse grid whose cells hold numbers, text or formulas.
//!
//! Stored form (one cell per line): `A1<TAB>raw text`, where raw text starting with `=` is a formula.
//!
//! Formulas: numbers, cell references (`B2`), ranges (`A1:B3`, only as function arguments),
//! `+ - * /`, unary minus, parentheses and the functions `SUM AVG AVERAGE MIN MAX COUNT ABS ROUND`.
//! Errors are values (`#DIV/0!`, `#REF!`, `#VALUE!`, `#CYCLE!`, `#NAME?`, `#ERR!`) and propagate.

use std::collections::{BTreeMap, HashSet};

/// Largest accepted column / row (keeps ranges and storage bounded).
pub const MAX_COL: u32 = 702; // ZZ
pub const MAX_ROW: u32 = 10_000;

#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Num(f64),
    Text(String),
    Err(&'static str),
}

impl Cell {
    /// Display form: integers without a fraction.
    pub fn show(&self) -> String {
        match self {
            Cell::Num(n) if n.fract() == 0.0 && n.abs() < 1e15 => format!("{}", *n as i64),
            Cell::Num(n) => {
                let s = format!("{n:.10}");
                s.trim_end_matches('0').trim_end_matches('.').to_string()
            }
            Cell::Text(t) => t.clone(),
            Cell::Err(e) => e.to_string(),
        }
    }
}

/// `(col, row)`, both 1-based.
pub type Pos = (u32, u32);

/// `A` = 1 ... `Z` = 26, `AA` = 27.
pub fn col_name(mut c: u32) -> String {
    let mut s = Vec::new();
    while c > 0 {
        c -= 1;
        s.push(b'A' + (c % 26) as u8);
        c /= 26;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

/// `B12` -> `(2, 12)`. Case-insensitive; rejects `A0` and out-of-limit references.
pub fn parse_ref(s: &str) -> Option<Pos> {
    let s = s.trim();
    let letters = s.chars().take_while(|c| c.is_ascii_alphabetic()).count();
    if letters == 0 || letters > 2 || letters == s.len() {
        return None;
    }
    let (l, d) = s.split_at(letters);
    if !d.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let col = l.to_ascii_uppercase().bytes().fold(0u32, |a, b| a * 26 + (b - b'A' + 1) as u32);
    let row: u32 = d.parse().ok()?;
    (col >= 1 && col <= MAX_COL && row >= 1 && row <= MAX_ROW).then_some((col, row))
}

pub fn ref_name(p: Pos) -> String {
    format!("{}{}", col_name(p.0), p.1)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    cells: BTreeMap<Pos, String>,
}

impl Sheet {
    pub fn new() -> Sheet {
        Sheet::default()
    }

    /// Parse the stored form. Blank lines are ignored.
    pub fn parse(content: &str) -> Result<Sheet, String> {
        let mut s = Sheet::new();
        for (i, line) in content.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let (r, raw) = line.split_once('\t').unwrap_or((line, ""));
            let p = parse_ref(r).ok_or_else(|| format!("line {}: `{}` is not a cell reference", i + 1, r.trim()))?;
            s.set(p, raw);
        }
        Ok(s)
    }

    /// The stored form (sorted by row, then column).
    pub fn to_content(&self) -> String {
        let mut v: Vec<_> = self.cells.iter().collect();
        v.sort_by_key(|((c, r), _)| (*r, *c));
        v.iter().map(|(p, raw)| format!("{}\t{}\n", ref_name(**p), raw)).collect()
    }

    /// Set a cell; an empty value clears it. Tabs and newlines become spaces.
    pub fn set(&mut self, p: Pos, raw: &str) {
        let raw = raw.replace(['\t', '\n', '\r'], " ");
        if raw.trim().is_empty() {
            self.cells.remove(&p);
        } else {
            self.cells.insert(p, raw.trim().to_string());
        }
    }

    pub fn raw(&self, p: Pos) -> Option<&str> {
        self.cells.get(&p).map(|s| s.as_str())
    }

    /// `(columns, rows)` that contain data.
    pub fn extent(&self) -> (u32, u32) {
        self.cells.keys().fold((0, 0), |(c, r), p| (c.max(p.0), r.max(p.1)))
    }

    /// Value of a cell.
    pub fn eval(&self, p: Pos) -> Cell {
        self.eval_in(p, &mut HashSet::new())
    }

    fn eval_in(&self, p: Pos, stack: &mut HashSet<Pos>) -> Cell {
        let Some(raw) = self.cells.get(&p) else {
            return Cell::Num(0.0);
        };
        let Some(f) = raw.strip_prefix('=') else {
            return match raw.trim().parse::<f64>() {
                Ok(n) if n.is_finite() => Cell::Num(n),
                _ => Cell::Text(raw.clone()),
            };
        };
        if stack.len() > 256 {
            return Cell::Err("#ERR!"); // reference chain too long
        }
        if !stack.insert(p) {
            return Cell::Err("#CYCLE!");
        }
        let out = match Parser::new(f).parse() {
            Ok(ast) => self.run(&ast, stack),
            Err(_) => Cell::Err("#ERR!"),
        };
        stack.remove(&p);
        out
    }

    /// Evaluated cells as `(position, value)`.
    pub fn eval_all(&self) -> Vec<(Pos, Cell)> {
        self.cells.keys().map(|p| (*p, self.eval(*p))).collect()
    }

    /// Evaluated grid as CSV (RFC 4180 quoting).
    pub fn to_csv(&self) -> String {
        let (cols, rows) = self.extent();
        let mut out = String::new();
        for r in 1..=rows {
            let line: Vec<String> = (1..=cols)
                .map(|c| {
                    let v = if self.cells.contains_key(&(c, r)) { self.eval((c, r)).show() } else { String::new() };
                    if v.contains([',', '"', '\n']) { format!("\"{}\"", v.replace('"', "\"\"")) } else { v }
                })
                .collect();
            out.push_str(&line.join(","));
            out.push_str("\r\n");
        }
        out
    }

    fn scalar(&self, e: &Ast, stack: &mut HashSet<Pos>) -> Result<f64, &'static str> {
        match self.run(e, stack) {
            Cell::Num(n) => Ok(n),
            Cell::Text(_) => Err("#VALUE!"),
            Cell::Err(e) => Err(e),
        }
    }

    fn run(&self, e: &Ast, stack: &mut HashSet<Pos>) -> Cell {
        let r: Result<f64, &'static str> = (|| match e {
            Ast::Num(n) => Ok(*n),
            Ast::Ref(p) => match self.eval_in(*p, stack) {
                Cell::Num(n) => Ok(n),
                Cell::Text(_) => Err("#VALUE!"),
                Cell::Err(e) => Err(e),
            },
            Ast::Range(..) => Err("#VALUE!"),
            Ast::Neg(a) => Ok(-self.scalar(a, stack)?),
            Ast::Bin(op, a, b) => {
                let (x, y) = (self.scalar(a, stack)?, self.scalar(b, stack)?);
                match op {
                    '+' => Ok(x + y),
                    '-' => Ok(x - y),
                    '*' => Ok(x * y),
                    _ => {
                        if y == 0.0 {
                            Err("#DIV/0!")
                        } else {
                            Ok(x / y)
                        }
                    }
                }
            }
            Ast::Call(name, args) => self.call(name, args, stack),
        })();
        match r {
            Ok(n) if n.is_finite() => Cell::Num(n),
            Ok(_) => Cell::Err("#ERR!"),
            Err(e) => Cell::Err(e),
        }
    }

    /// Numbers an argument list stands for (ranges expand; text cells are skipped, errors propagate).
    fn numbers(&self, args: &[Ast], stack: &mut HashSet<Pos>) -> Result<Vec<f64>, &'static str> {
        let mut v = Vec::new();
        for a in args {
            match a {
                Ast::Range(a, b) => {
                    let (c0, c1) = (a.0.min(b.0), a.0.max(b.0));
                    let (r0, r1) = (a.1.min(b.1), a.1.max(b.1));
                    for r in r0..=r1 {
                        for c in c0..=c1 {
                            if !self.cells.contains_key(&(c, r)) {
                                continue;
                            }
                            match self.eval_in((c, r), stack) {
                                Cell::Num(n) => v.push(n),
                                Cell::Text(_) => {}
                                Cell::Err(e) => return Err(e),
                            }
                        }
                    }
                }
                other => v.push(self.scalar(other, stack)?),
            }
        }
        Ok(v)
    }

    fn call(&self, name: &str, args: &[Ast], stack: &mut HashSet<Pos>) -> Result<f64, &'static str> {
        match name {
            "SUM" => Ok(self.numbers(args, stack)?.iter().sum()),
            "AVG" | "AVERAGE" => {
                let v = self.numbers(args, stack)?;
                if v.is_empty() {
                    Err("#DIV/0!")
                } else {
                    Ok(v.iter().sum::<f64>() / v.len() as f64)
                }
            }
            "MIN" => self.numbers(args, stack)?.into_iter().reduce(f64::min).ok_or("#VALUE!"),
            "MAX" => self.numbers(args, stack)?.into_iter().reduce(f64::max).ok_or("#VALUE!"),
            "COUNT" => Ok(self.numbers(args, stack)?.len() as f64),
            "ABS" if args.len() == 1 => Ok(self.scalar(&args[0], stack)?.abs()),
            "ROUND" if args.len() == 1 || args.len() == 2 => {
                let x = self.scalar(&args[0], stack)?;
                let d = if args.len() == 2 { self.scalar(&args[1], stack)? } else { 0.0 };
                let k = 10f64.powi(d.clamp(-10.0, 10.0) as i32);
                Ok((x * k).round() / k)
            }
            "ABS" | "ROUND" => Err("#ERR!"),
            _ => Err("#NAME?"),
        }
    }
}

#[derive(Debug, Clone)]
enum Ast {
    Num(f64),
    Ref(Pos),
    Range(Pos, Pos),
    Neg(Box<Ast>),
    Bin(char, Box<Ast>, Box<Ast>),
    Call(String, Vec<Ast>),
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    depth: u32,
}

impl<'a> Parser<'a> {
    fn new(s: &'a str) -> Self {
        Parser { s: s.as_bytes(), i: 0, depth: 0 }
    }
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.s.get(self.i).copied()
    }
    fn parse(mut self) -> Result<Ast, ()> {
        let e = self.expr()?;
        if self.peek().is_some() {
            return Err(());
        }
        Ok(e)
    }
    fn expr(&mut self) -> Result<Ast, ()> {
        self.depth += 1;
        if self.depth > 64 {
            return Err(());
        }
        let mut l = self.term()?;
        while let Some(c @ (b'+' | b'-')) = self.peek() {
            self.i += 1;
            let r = self.term()?;
            l = Ast::Bin(c as char, Box::new(l), Box::new(r));
        }
        self.depth -= 1;
        Ok(l)
    }
    fn term(&mut self) -> Result<Ast, ()> {
        let mut l = self.factor()?;
        while let Some(c @ (b'*' | b'/')) = self.peek() {
            self.i += 1;
            let r = self.factor()?;
            l = Ast::Bin(c as char, Box::new(l), Box::new(r));
        }
        Ok(l)
    }
    fn factor(&mut self) -> Result<Ast, ()> {
        match self.peek().ok_or(())? {
            b'-' => {
                self.i += 1;
                Ok(Ast::Neg(Box::new(self.factor()?)))
            }
            b'+' => {
                self.i += 1;
                self.factor()
            }
            b'(' => {
                self.i += 1;
                let e = self.expr()?;
                if self.peek() != Some(b')') {
                    return Err(());
                }
                self.i += 1;
                Ok(e)
            }
            c if c.is_ascii_digit() || c == b'.' => {
                let st = self.i;
                while self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || self.s[self.i] == b'.') {
                    self.i += 1;
                }
                std::str::from_utf8(&self.s[st..self.i]).ok().and_then(|t| t.parse().ok()).map(Ast::Num).ok_or(())
            }
            c if c.is_ascii_alphabetic() => {
                let st = self.i;
                while self.i < self.s.len() && self.s[self.i].is_ascii_alphanumeric() {
                    self.i += 1;
                }
                let word = std::str::from_utf8(&self.s[st..self.i]).map_err(|_| ())?.to_string();
                if self.peek() == Some(b'(') {
                    self.i += 1;
                    let mut args = vec![];
                    if self.peek() != Some(b')') {
                        loop {
                            args.push(self.arg()?);
                            match self.peek() {
                                Some(b',') => self.i += 1,
                                Some(b')') => break,
                                _ => return Err(()),
                            }
                        }
                    }
                    self.i += 1;
                    return Ok(Ast::Call(word.to_ascii_uppercase(), args));
                }
                parse_ref(&word).map(Ast::Ref).ok_or(())
            }
            _ => Err(()),
        }
    }
    /// A function argument: an expression or a range `A1:B3`.
    fn arg(&mut self) -> Result<Ast, ()> {
        let save = self.i;
        self.ws();
        let st = self.i;
        while self.i < self.s.len() && self.s[self.i].is_ascii_alphanumeric() {
            self.i += 1;
        }
        if let Some(a) = std::str::from_utf8(&self.s[st..self.i]).ok().and_then(parse_ref) {
            if self.peek() == Some(b':') {
                self.i += 1;
                self.ws();
                let st2 = self.i;
                while self.i < self.s.len() && self.s[self.i].is_ascii_alphanumeric() {
                    self.i += 1;
                }
                let b = std::str::from_utf8(&self.s[st2..self.i]).ok().and_then(parse_ref).ok_or(())?;
                return Ok(Ast::Range(a, b));
            }
        }
        self.i = save;
        self.expr()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(rows: &[(&str, &str)]) -> Sheet {
        let mut s = Sheet::new();
        for (r, v) in rows {
            s.set(parse_ref(r).unwrap(), v);
        }
        s
    }
    fn val(s: &Sheet, r: &str) -> String {
        s.eval(parse_ref(r).unwrap()).show()
    }

    #[test]
    fn refs_and_names() {
        assert_eq!(parse_ref("A1"), Some((1, 1)));
        assert_eq!(parse_ref("aa10"), Some((27, 10)));
        assert_eq!(parse_ref("A0"), None);
        assert_eq!(parse_ref("1A"), None);
        assert_eq!(parse_ref("AAA1"), None);
        assert_eq!(col_name(27), "AA");
        assert_eq!(ref_name((26, 3)), "Z3");
    }

    #[test]
    fn arithmetic_precedence_and_refs() {
        let s = sheet(&[("A1", "2"), ("A2", "3"), ("B1", "=A1+A2*4"), ("B2", "=(A1+A2)*4"), ("B3", "=-A1+10/4"), ("B4", "= 1.5 * 2")]);
        assert_eq!(val(&s, "B1"), "14");
        assert_eq!(val(&s, "B2"), "20");
        assert_eq!(val(&s, "B3"), "0.5");
        assert_eq!(val(&s, "B4"), "3");
    }

    #[test]
    fn functions_and_ranges() {
        let s = sheet(&[("A1", "1"), ("A2", "2"), ("A3", "6"), ("A4", "note"), ("B1", "=SUM(A1:A4)"), ("B2", "=AVG(A1:A3)"), ("B3", "=MAX(A1:A3, 10)"), ("B4", "=MIN(A1:A3)"), ("B5", "=COUNT(A1:A4)"), ("B6", "=ROUND(2.345, 2)"), ("B7", "=ABS(-4)"), ("B8", "=sum(A1, A2)")]);
        assert_eq!(val(&s, "B1"), "9");
        assert_eq!(val(&s, "B2"), "3");
        assert_eq!(val(&s, "B3"), "10");
        assert_eq!(val(&s, "B4"), "1");
        assert_eq!(val(&s, "B5"), "3", "text is not counted");
        assert_eq!(val(&s, "B6"), "2.35");
        assert_eq!(val(&s, "B7"), "4");
        assert_eq!(val(&s, "B8"), "3");
    }

    #[test]
    fn errors_propagate() {
        let s = sheet(&[("A1", "=1/0"), ("A2", "=A1+1"), ("A3", "hello"), ("A4", "=A3+1"), ("A5", "=NOPE(1)"), ("A6", "=1+"), ("A7", "=A7"), ("B1", "=B2"), ("B2", "=B1"), ("A8", "=AVG(C1:C3)"), ("A9", "=SUM(A1:A2)")]);
        assert_eq!(val(&s, "A1"), "#DIV/0!");
        assert_eq!(val(&s, "A2"), "#DIV/0!");
        assert_eq!(val(&s, "A4"), "#VALUE!");
        assert_eq!(val(&s, "A5"), "#NAME?");
        assert_eq!(val(&s, "A6"), "#ERR!");
        assert_eq!(val(&s, "A7"), "#CYCLE!");
        assert_eq!(val(&s, "B1"), "#CYCLE!");
        assert_eq!(val(&s, "A8"), "#DIV/0!");
        assert_eq!(val(&s, "A9"), "#DIV/0!");
    }

    #[test]
    fn shared_dependencies_are_not_cycles() {
        // a diamond: D1 depends on B1 and C1 which both depend on A1
        let s = sheet(&[("A1", "2"), ("B1", "=A1*2"), ("C1", "=A1*3"), ("D1", "=B1+C1")]);
        assert_eq!(val(&s, "D1"), "10");
    }

    #[test]
    fn storage_round_trip_and_csv() {
        let s = sheet(&[("A1", "name"), ("B1", "qty"), ("A2", "a, \"b\""), ("B2", "=1+1")]);
        let c = s.to_content();
        assert_eq!(Sheet::parse(&c).unwrap(), s);
        assert_eq!(s.to_csv(), "name,qty\r\n\"a, \"\"b\"\"\",2\r\n");
        assert!(Sheet::parse("zz9999999\tx").is_err());
        assert!(Sheet::parse("not a ref\tx").is_err());
        let mut t = s.clone();
        t.set((1, 1), "  ");
        assert!(t.raw((1, 1)).is_none());
    }

    #[test]
    fn long_reference_chains_do_not_overflow() {
        let mut s = Sheet::new();
        for r in 1..2000u32 {
            s.set((1, r), &format!("=A{}+1", r + 1));
        }
        s.set((1, 2000), "1");
        assert_eq!(s.eval((1, 1)), Cell::Err("#ERR!"));
        assert_eq!(s.eval((1, 1900)).show(), "101");
    }

    #[test]
    fn deep_nesting_is_rejected_not_overflowed() {
        let f = format!("={}1{}", "(".repeat(500), ")".repeat(500));
        let s = sheet(&[("A1", &f)]);
        assert_eq!(val(&s, "A1"), "#ERR!");
    }
}
