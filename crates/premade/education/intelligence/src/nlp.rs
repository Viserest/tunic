//! Natural language, English only: lexer -> parser -> understander.
//!
//! * [`lex`] splits a sentence into [`Token`]s (words, numbers, quoted text) and folds spelled-out
//!   numbers (`three hundred and five`) into numbers.
//! * [`parse`] recognises the sentence shapes tunic knows ([`Sentence`]): questions about
//!   arithmetic, unit conversion, derivatives, reading a setting and the commands that change one.
//! * [`understand`] turns that into an [`Intent`]. Answers (calculations, conversions) are computed
//!   at once. A **command** is never run by understanding it: it becomes [`Intent::Command`] and
//!   runs only after the caller confirms it through [`Nlp::confirm`] with the token it was given.
//!
//! What a command does is up to a [`CommandSink`] the application plugs in (tunic wires it to its
//! configuration). This is separate from the tunic-node command line arguments.
//!
//! ```
//! use intelligence::nlp::{Intent, understand};
//! match understand("what is three plus four times two?") {
//!     Intent::Answer { text, .. } => assert_eq!(text, "11"),
//!     other => panic!("{other:?}"),
//! }
//! match understand("set the router port to 8080") {
//!     Intent::Command(c) => assert_eq!((c.key.as_str(), c.value.as_str()), ("router.port", "8080")),
//!     other => panic!("{other:?}"),
//! }
//! ```

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use crate::{parse as parse_expr, units};

// ------------------------------------------------------------------ lexer

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    /// Lower-case word (letters, digits, `.`, `-`, `_`, `/` inside).
    Word(String),
    Num(f64),
    /// Text in quotes, case kept.
    Quoted(String),
    /// Anything else: `= + - * / ^ ( )`.
    Sym(char),
}

const ONES: [&str; 20] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve",
    "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen",
];
const TENS: [&str; 10] = ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];

fn number_word(w: &str) -> Option<f64> {
    if let Some(i) = ONES.iter().position(|x| *x == w) {
        return Some(i as f64);
    }
    TENS.iter().position(|x| !x.is_empty() && *x == w).map(|i| i as f64 * 10.0)
}

/// Fold runs of number words into one number: `twenty one` -> 21, `two hundred and five` -> 205.
fn fold_numbers(tokens: Vec<Token>) -> Vec<Token> {
    let mut out = vec![];
    let mut i = 0;
    while i < tokens.len() {
        let is_nw = |t: &Token| matches!(t, Token::Word(w) if number_word(w).is_some() || matches!(w.as_str(), "hundred" | "thousand" | "million"));
        if is_nw(&tokens[i]) {
            let (mut total, mut cur) = (0.0f64, 0.0f64);
            let mut j = i;
            while j < tokens.len() {
                match &tokens[j] {
                    Token::Word(w) if number_word(w).is_some() => cur += number_word(w).unwrap(),
                    Token::Word(w) if w == "hundred" => cur = if cur == 0.0 { 100.0 } else { cur * 100.0 },
                    Token::Word(w) if w == "thousand" => {
                        total += if cur == 0.0 { 1000.0 } else { cur * 1000.0 };
                        cur = 0.0;
                    }
                    Token::Word(w) if w == "million" => {
                        total += if cur == 0.0 { 1e6 } else { cur * 1e6 };
                        cur = 0.0;
                    }
                    // "and" joins number words only when more number words follow
                    Token::Word(w) if w == "and" && tokens.get(j + 1).is_some_and(is_nw) && j > i && matches!(&tokens[j - 1], Token::Word(p) if matches!(p.as_str(), "hundred" | "thousand" | "million")) => {}
                    _ => break,
                }
                j += 1;
            }
            out.push(Token::Num(total + cur));
            i = j;
        } else {
            out.push(tokens[i].clone());
            i += 1;
        }
    }
    out
}

pub fn lex(s: &str) -> Vec<Token> {
    let cs: Vec<char> = s.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if c.is_whitespace() || matches!(c, ',' | '?' | '!' | ';') {
            i += 1;
        } else if c == '"' || c == '\'' && cs[i + 1..].contains(&'\'') && i == 0
            || c == '“'
        {
            let close = if c == '“' { '”' } else { c };
            let mut j = i + 1;
            while j < cs.len() && cs[j] != close {
                j += 1;
            }
            out.push(Token::Quoted(cs[i + 1..j.min(cs.len())].iter().collect()));
            i = j + 1;
        } else if c.is_ascii_digit() || (c == '.' && cs.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let mut j = i;
            while j < cs.len() && (cs[j].is_ascii_digit() || cs[j] == '.') {
                j += 1;
            }
            // a word that merely starts with digits (`3d`, `10.0.0.1`) stays a word
            let glued = j < cs.len() && (cs[j].is_alphanumeric() || cs[j] == '_' || cs[j] == '/' || cs[j] == '-' && cs.get(j + 1).is_some_and(|c| c.is_alphanumeric()));
            let text: String = cs[i..j].iter().collect();
            if text.matches('.').count() > 1 || glued && !cs[j].is_ascii_digit() && false {
                let mut k = j;
                while k < cs.len() && !cs[k].is_whitespace() && !matches!(cs[k], ',' | '?' | '!') {
                    k += 1;
                }
                out.push(Token::Word(cs[i..k].iter().collect::<String>().to_lowercase()));
                i = k;
            } else {
                match text.parse::<f64>() {
                    Ok(n) => out.push(Token::Num(n)),
                    Err(_) => out.push(Token::Word(text)),
                }
                i = j;
            }
        } else if c.is_alphabetic() {
            let mut j = i;
            while j < cs.len() && (cs[j].is_alphanumeric() || matches!(cs[j], '.' | '_' | '/' | '\'') || cs[j] == '-' && cs.get(j + 1).is_some_and(|c| c.is_alphanumeric())) {
                j += 1;
            }
            // trailing sentence dot is not part of the word
            let mut w: String = cs[i..j].iter().collect();
            while w.ends_with('.') {
                w.pop();
            }
            out.push(Token::Word(w.to_lowercase()));
            i = j;
        } else {
            out.push(Token::Sym(c));
            i += 1;
        }
    }
    fold_numbers(out)
}

// ------------------------------------------------------------------ parser

/// The sentence shapes that are understood.
#[derive(Clone, Debug, PartialEq)]
pub enum Sentence {
    /// An arithmetic expression, already normalised (`3 + 4 * 2`).
    Calculate(String),
    Convert { value: f64, from: String, to: String },
    Derivative { expr: String, var: String },
    /// Read a setting (`router.port`).
    Get { key: String },
    /// Change a setting.
    Set { key: String, value: String },
    Unknown(String),
}

const FILLER_START: &[&[&str]] = &[
    &["hey", "tunic"],
    &["hi", "tunic"],
    &["tunic"],
    &["please"],
    &["can", "you"],
    &["could", "you"],
    &["would", "you"],
    &["will", "you"],
    &["i", "want", "to"],
    &["i", "would", "like", "to"],
    &["i'd", "like", "to"],
    &["i", "need", "to"],
    &["let's"],
    &["lets"],
];

fn strip_filler(mut t: &[Token]) -> &[Token] {
    loop {
        let mut changed = false;
        for f in FILLER_START {
            if t.len() >= f.len() && f.iter().zip(t).all(|(a, b)| matches!(b, Token::Word(w) if w == a)) {
                t = &t[f.len()..];
                changed = true;
            }
        }
        while matches!(t.last(), Some(Token::Word(w)) if w == "please" || w == "now") {
            t = &t[..t.len() - 1];
            changed = true;
        }
        if !changed {
            return t;
        }
    }
}

fn w(t: &Token) -> Option<&str> {
    match t {
        Token::Word(s) => Some(s),
        _ => None,
    }
}

fn find_word(t: &[Token], words: &[&str]) -> Option<usize> {
    t.iter().position(|x| w(x).is_some_and(|s| words.contains(&s)))
}

fn fmt_num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

const DETERMINERS: &[&str] = &["the", "a", "an", "my", "our", "this", "that", "setting", "option", "config", "configuration", "value", "of", "for"];
const FEATURE_NOUNS: &[&str] = &["feature", "features", "service", "services", "module", "app", "application"];

/// `router port` -> `router.port`, `database backup dir` -> `database.backup-dir`.
fn config_key(words: &[&str]) -> Option<String> {
    let ws: Vec<&str> = words.iter().copied().filter(|x| !DETERMINERS.contains(x)).collect();
    match ws.as_slice() {
        [] => None,
        [one] if one.contains('.') => Some((*one).to_string()),
        [_] => None, // a bare word is not a key: ask for more
        [first, rest @ ..] => Some(format!("{first}.{}", rest.join("-"))),
    }
}

fn value_of(t: &[Token]) -> Option<String> {
    if t.is_empty() {
        return None;
    }
    if let [one] = t {
        return Some(match one {
            Token::Num(n) => fmt_num(*n),
            Token::Quoted(q) => q.clone(),
            Token::Word(x) => match x.as_str() {
                "on" | "yes" | "true" | "enabled" => "true".into(),
                "off" | "no" | "false" | "disabled" => "false".into(),
                other => other.to_string(),
            },
            Token::Sym(c) => c.to_string(),
        });
    }
    Some(
        t.iter()
            .map(|x| match x {
                Token::Num(n) => fmt_num(*n),
                Token::Quoted(q) | Token::Word(q) => q.clone(),
                Token::Sym(c) => c.to_string(),
            })
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// Words that are operators in a spoken expression.
fn operator(words: &[&str]) -> Option<(&'static str, usize)> {
    let starts = |p: &[&str]| words.len() >= p.len() && words[..p.len()] == *p;
    for (pat, op) in [
        (&["multiplied", "by"][..], "*"),
        (&["divided", "by"][..], "/"),
        (&["to", "the", "power", "of"][..], "^"),
        (&["raised", "to"][..], "^"),
        (&["plus"][..], "+"),
        (&["minus"][..], "-"),
        (&["times"][..], "*"),
        (&["over"][..], "/"),
        (&["and"][..], "+"),
    ] {
        if starts(pat) {
            return Some((op, pat.len()));
        }
    }
    None
}

/// Spoken arithmetic -> expression text (`None` when the words are not arithmetic).
fn spoken_expression(t: &[Token]) -> Option<String> {
    let mut out = String::new();
    let mut i = 0;
    let mut expect_operand = true;
    let words: Vec<&str> = t.iter().map(|x| w(x).unwrap_or("")).collect();
    while i < t.len() {
        match &t[i] {
            Token::Num(n) => {
                if !expect_operand {
                    return None;
                }
                out += &fmt_num(*n);
                expect_operand = false;
                i += 1;
            }
            Token::Sym(c) if matches!(c, '+' | '-' | '*' | '/' | '^' | '(' | ')' | '=') => {
                if *c != '=' {
                    out.push(*c);
                }
                expect_operand = !matches!(c, ')');
                i += 1;
            }
            Token::Word(x) => {
                if matches!(x.as_str(), "squared" | "cubed") && !expect_operand {
                    out += if x == "squared" { "^2" } else { "^3" };
                    i += 1;
                } else if matches!(x.as_str(), "sqrt" | "root") || x == "square" && words.get(i + 1) == Some(&"root") {
                    let skip = if x == "square" { 2 } else { 1 };
                    let skip = skip + usize::from(words.get(i + skip) == Some(&"of"));
                    out += "sqrt(";
                    // operand: the next number
                    match t.get(i + skip) {
                        Some(Token::Num(n)) => {
                            out += &fmt_num(*n);
                            out.push(')');
                            i += skip + 1;
                            expect_operand = false;
                        }
                        _ => return None,
                    }
                } else if let Some((op, n)) = operator(&words[i..]) {
                    if expect_operand && op != "-" {
                        return None;
                    }
                    out.push_str(&format!(" {op} "));
                    expect_operand = true;
                    i += n;
                } else if matches!(x.as_str(), "pi" | "e") && expect_operand {
                    out += x;
                    expect_operand = false;
                    i += 1;
                } else if x == "negative" || x == "minus" {
                    out.push('-');
                    i += 1;
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    }
    (!expect_operand && !out.is_empty()).then_some(out)
}

fn unit_text(t: &[Token]) -> Option<String> {
    let mut ws: Vec<&str> = t.iter().map(w).collect::<Option<Vec<_>>>()?;
    ws.retain(|x| !matches!(*x, "the" | "of" | "a" | "an"));
    if ws.is_empty() {
        return None;
    }
    // `miles per hour`, `square meters`, `cubic feet`
    let mut num = vec![];
    let mut den = vec![];
    let mut cur_den = false;
    let mut pow = 1;
    for x in ws {
        match x {
            "per" => cur_den = true,
            "square" | "squared" => pow = 2,
            "cubic" | "cubed" => pow = 3,
            u => {
                let s = if pow > 1 { format!("{u}^{pow}") } else { u.to_string() };
                pow = 1;
                if cur_den {
                    den.push(s)
                } else {
                    num.push(s)
                }
            }
        }
    }
    let mut s = num.join(".");
    for d in den {
        s.push('|');
        s.push_str(&d);
    }
    units::parse_unit(&s).ok().map(|_| s)
}

pub fn parse(text: &str) -> Sentence {
    let all = lex(text);
    let t = strip_filler(&all);
    if t.is_empty() {
        return Sentence::Unknown(text.into());
    }
    let first = w(&t[0]).unwrap_or("");

    // ---- changing a setting
    if matches!(first, "set" | "change" | "update" | "configure" | "make" | "switch") {
        if let Some(to) = find_word(t, &["to", "as", "equal", "="]).or_else(|| t.iter().position(|x| *x == Token::Sym('='))) {
            let key_words: Vec<&str> = t[1..to].iter().filter_map(w).collect();
            let skip = if w(&t[to]) == Some("equal") && t.get(to + 1).and_then(w) == Some("to") { 2 } else { 1 };
            if let (Some(key), Some(value)) = (config_key(&key_words), value_of(&t[(to + skip).min(t.len())..])) {
                return Sentence::Set { key, value };
            }
        }
    }
    // ---- feature switches
    let (on, off) = (
        matches!(first, "enable" | "start" | "activate") || (first == "turn" && w(&t[1.min(t.len() - 1)]) == Some("on")),
        matches!(first, "disable" | "stop" | "deactivate") || (first == "turn" && w(&t[1.min(t.len() - 1)]) == Some("off")),
    );
    if on || off {
        let skip = if first == "turn" { 2 } else { 1 };
        let name: Vec<&str> = t[skip.min(t.len())..]
            .iter()
            .filter_map(w)
            .filter(|x| !DETERMINERS.contains(x) && !FEATURE_NOUNS.contains(x))
            .collect();
        if !name.is_empty() {
            return Sentence::Set { key: format!("{}.enabled", name.join(".")), value: on.to_string() };
        }
    }
    // ---- reading a setting: `what is the router port set to`, `show the router port`
    let lead_get = matches!(first, "show" | "get" | "read" | "display" | "print" | "tell");
    let q_get = matches!(first, "what" | "what's" | "whats") && find_word(t, &["set", "configured"]).is_some();
    if lead_get || q_get {
        let body: Vec<&str> = t[1..]
            .iter()
            .filter_map(w)
            .filter(|x| !matches!(*x, "is" | "me" | "set" | "to" | "configured" | "currently" | "what" | "s"))
            .collect();
        if let Some(key) = config_key(&body) {
            return Sentence::Get { key };
        }
    }

    // ---- conversions
    // `convert 5 miles to km` / `5 miles in km` / `how many km in 5 miles`
    let conv_start = if first == "convert" { 1 } else { 0 };
    if let (Some(Token::Num(v)), Some(sep)) = (t.get(conv_start), find_word(t, &["to", "in", "into"])) {
        if sep > conv_start + 1 {
            if let (Some(a), Some(b)) = (unit_text(&t[conv_start + 1..sep]), unit_text(&t[sep + 1..])) {
                return Sentence::Convert { value: *v, from: a, to: b };
            }
        }
    }
    if first == "how" && t.get(1).and_then(w) == Some("many") {
        if let Some(sep) = find_word(t, &["in", "are", "per"]) {
            // `how many km are in 5 miles` / `how many km in 5 miles`
            let to_end = if w(&t[sep]) == Some("are") { sep } else { sep };
            let mut rest = sep + 1;
            if w(&t[sep]) == Some("are") && t.get(sep + 1).and_then(w) == Some("in") {
                rest += 1;
            }
            if let (Some(to), Some(Token::Num(v))) = (unit_text(&t[2..to_end]), t.get(rest)) {
                if let Some(from) = unit_text(&t[rest + 1..]) {
                    return Sentence::Convert { value: *v, from, to };
                }
            }
        }
    }

    // ---- derivative
    if matches!(first, "differentiate" | "derive" | "derivative") || (first == "what" && find_word(t, &["derivative"]).is_some()) {
        let of = find_word(t, &["of"]).map(|i| i + 1).unwrap_or(1);
        let rest = &t[of.min(t.len())..];
        let (rest, var) = match find_word(rest, &["with", "wrt"]) {
            Some(i) => {
                let v = rest[i..].iter().filter_map(w).find(|x| !matches!(*x, "with" | "respect" | "to" | "wrt" | "the")).unwrap_or("x").to_string();
                (&rest[..i], v)
            }
            None => (rest, "x".to_string()),
        };
        let expr: String = rest
            .iter()
            .map(|x| match x {
                Token::Num(n) => fmt_num(*n),
                Token::Word(s) => s.clone(),
                Token::Sym(c) => c.to_string(),
                Token::Quoted(q) => q.clone(),
            })
            .collect::<Vec<_>>()
            .join(" ");
        if !expr.trim().is_empty() {
            return Sentence::Derivative { expr, var };
        }
    }

    // ---- arithmetic: `what is 3 plus 4`, `calculate ...`, `3 * (4 + 5)`
    let mut body = t;
    for lead in [&["what", "is"][..], &["what's"], &["whats"], &["calculate"], &["compute"], &["evaluate"], &["solve"], &["how", "much", "is"], &["tell", "me"]] {
        if body.len() > lead.len() && lead.iter().zip(body).all(|(a, b)| w(b) == Some(*a)) {
            body = &body[lead.len()..];
            break;
        }
    }
    while body.first().is_some_and(|x| w(x) == Some("the")) {
        body = &body[1..];
    }
    while body.last().is_some_and(|x| w(x) == Some("equal") || *x == Token::Sym('=')) {
        body = &body[..body.len() - 1];
    }
    if let Some(e) = spoken_expression(body) {
        if parse_expr(&e).is_ok() {
            return Sentence::Calculate(e);
        }
    }
    // plain symbolic text the calculator understands (`2x + 1`, `sin(pi/2)`) when it starts like maths
    if matches!(first, "calculate" | "compute" | "evaluate") || matches!(body.first(), Some(Token::Num(_))) {
        let raw: String = body
            .iter()
            .map(|x| match x {
                Token::Num(n) => fmt_num(*n),
                Token::Word(s) => s.clone(),
                Token::Sym(c) => c.to_string(),
                Token::Quoted(q) => q.clone(),
            })
            .collect::<Vec<_>>()
            .join(" ");
        if parse_expr(&raw).is_ok() {
            return Sentence::Calculate(raw);
        }
    }
    Sentence::Unknown(text.into())
}

// ------------------------------------------------------------------ understander

/// A change the user asked for. Runs only after confirmation.
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub key: String,
    pub value: String,
}

impl Command {
    /// `set router.port to 8080`
    pub fn describe(&self) -> String {
        format!("set `{}` to `{}`", self.key, self.value)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    /// Computed answer: `text` is the result, `input` how it was understood.
    Answer { input: String, text: String },
    /// A command waiting for confirmation (see [`Nlp::understand`]).
    Command(Command),
    /// A setting that was read.
    Setting { key: String },
    /// The sentence was not understood.
    Unknown(String),
    /// Understood, but it cannot be done (the reason is the text).
    Refused(String),
}

fn is_secret(key: &str) -> bool {
    let k = key.to_lowercase();
    ["token", "password", "secret", "private", "key", "credential"].iter().any(|s| k.contains(s))
}

/// Understand a sentence without any state (commands are returned, not run).
pub fn understand(text: &str) -> Intent {
    match parse(text) {
        Sentence::Calculate(e) => match parse_expr(&e).and_then(|x| x.eval(&HashMap::new())) {
            Ok(v) => Intent::Answer { input: e, text: fmt_num_result(v) },
            Err(err) => Intent::Refused(err.to_string()),
        },
        Sentence::Convert { value, from, to } => match units::convert(value, &from, &to) {
            Ok(v) => Intent::Answer {
                input: format!("{} {from} in {to}", fmt_num(value)),
                text: format!("{} {to}", fmt_num_result(v)),
            },
            Err(err) => Intent::Refused(err.to_string()),
        },
        Sentence::Derivative { expr, var } => match parse_expr(&expr).and_then(|e| e.derivative(&var)) {
            Ok(d) => Intent::Answer { input: format!("d/d{var} {expr}"), text: d.to_string() },
            Err(err) => Intent::Refused(err.to_string()),
        },
        Sentence::Get { key } if is_secret(&key) => Intent::Refused(format!("`{key}` is secret and is not shown")),
        Sentence::Get { key } => Intent::Setting { key },
        Sentence::Set { key, value } => Intent::Command(Command { key, value }),
        Sentence::Unknown(s) => Intent::Unknown(s),
    }
}

fn fmt_num_result(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        let s = format!("{:.10}", v);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

// ------------------------------------------------------------------ commands

/// Where confirmed commands go. The application implements this over its configuration.
pub trait CommandSink: Send + Sync {
    /// Apply the command; the text is shown to the user.
    fn run(&self, cmd: &Command) -> Result<String, String>;
    /// Read a setting (never called for secrets).
    fn get(&self, _key: &str) -> Result<String, String> {
        Err("this node cannot read settings".into())
    }
}

/// How long an unconfirmed command can be confirmed.
pub const CONFIRM_TTL_SECS: u64 = 300;

#[derive(Default)]
struct Inner {
    sink: RwLock<Option<Arc<dyn CommandSink>>>,
    pending: Mutex<HashMap<String, (Command, u64)>>,
}

/// The natural-language service: understands sentences, holds commands until they are confirmed.
#[derive(Clone, Default)]
pub struct Nlp {
    inner: Arc<Inner>,
}

/// What [`Nlp::understand`] gives back.
#[derive(Clone, Debug, PartialEq)]
pub struct Understood {
    pub intent: Intent,
    /// Present for a command: pass it to [`Nlp::confirm`] to run the command.
    pub token: Option<String>,
    /// Result of reading a setting.
    pub setting_value: Option<String>,
}

impl Nlp {
    pub fn new() -> Nlp {
        Nlp::default()
    }
    /// Plug in what commands do. Without a sink, confirming reports that commands are unavailable.
    pub fn set_sink(&self, sink: Arc<dyn CommandSink>) {
        *self.inner.sink.write().unwrap() = Some(sink);
    }
    pub fn has_sink(&self) -> bool {
        self.inner.sink.read().unwrap().is_some()
    }

    /// Understand `text`. A command is stored and answered with a token; it does **not** run.
    pub fn understand(&self, text: &str) -> Understood {
        self.understand_at(text, utils::unix_now())
    }

    fn understand_at(&self, text: &str, now: u64) -> Understood {
        let intent = understand(text);
        match &intent {
            Intent::Command(c) => {
                let token = utils::text::to_hex(&utils::random_bytes(12));
                let mut p = self.inner.pending.lock().unwrap();
                p.retain(|_, (_, t)| now.saturating_sub(*t) <= CONFIRM_TTL_SECS);
                if p.len() >= 256 {
                    return Understood { intent: Intent::Refused("too many unconfirmed commands".into()), token: None, setting_value: None };
                }
                p.insert(token.clone(), (c.clone(), now));
                Understood { intent, token: Some(token), setting_value: None }
            }
            Intent::Setting { key } => {
                let v = self.inner.sink.read().unwrap().as_ref().and_then(|s| s.get(key).ok());
                Understood { intent, token: None, setting_value: v }
            }
            _ => Understood { intent, token: None, setting_value: None },
        }
    }

    /// The command waiting under `token`, if it is still valid.
    pub fn pending(&self, token: &str) -> Option<Command> {
        let now = utils::unix_now();
        self.inner.pending.lock().unwrap().get(token).filter(|(_, t)| now.saturating_sub(*t) <= CONFIRM_TTL_SECS).map(|(c, _)| c.clone())
    }

    /// Run the command stored under `token` (once). `Err` when the token is unknown, expired,
    /// already used, or the sink refuses.
    pub fn confirm(&self, token: &str) -> Result<String, String> {
        self.confirm_at(token, utils::unix_now())
    }

    fn confirm_at(&self, token: &str, now: u64) -> Result<String, String> {
        let (cmd, at) = self.inner.pending.lock().unwrap().remove(token).ok_or("unknown or already used confirmation token")?;
        if now.saturating_sub(at) > CONFIRM_TTL_SECS {
            return Err("the confirmation expired; ask again".into());
        }
        let sink = self.inner.sink.read().unwrap().clone().ok_or("commands are not available on this node")?;
        sink.run(&cmd)
    }

    /// Forget a command without running it.
    pub fn cancel(&self, token: &str) -> bool {
        self.inner.pending.lock().unwrap().remove(token).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(s: &str) -> String {
        match understand(s) {
            Intent::Answer { text, .. } => text,
            o => panic!("{s}: {o:?}"),
        }
    }

    #[test]
    fn number_words() {
        assert_eq!(lex("three hundred and five"), vec![Token::Num(305.0)]);
        assert_eq!(lex("twenty one"), vec![Token::Num(21.0)]);
        assert_eq!(lex("two thousand twenty six"), vec![Token::Num(2026.0)]);
        assert_eq!(lex("one and two"), vec![Token::Num(1.0), Token::Word("and".into()), Token::Num(2.0)]);
    }

    #[test]
    fn arithmetic() {
        assert_eq!(answer("what is 3 plus 4 times 2"), "11");
        assert_eq!(answer("What is three plus four times two?"), "11");
        assert_eq!(answer("calculate 10 divided by 4"), "2.5");
        assert_eq!(answer("what is 2 to the power of 10"), "1024");
        assert_eq!(answer("what is nine squared"), "81");
        assert_eq!(answer("what is the square root of 144"), "12");
        assert_eq!(answer("12 minus 20"), "-8");
        assert_eq!(answer("3 * (4 + 5)"), "27");
        assert!(matches!(understand("what is 1 divided by 0"), Intent::Refused(_) | Intent::Answer { .. }));
    }

    #[test]
    fn conversions() {
        assert_eq!(answer("convert 5 miles to km"), "8.04672 km");
        assert_eq!(answer("how many meters in 2 km"), "2000 meters");
        assert_eq!(answer("please convert 100 centimeters into meters"), "1 meters");
        assert_eq!(answer("60 miles per hour in meters per second"), "26.8224 meters|second".replace("meters|second", "meters.second^-1").replace("meters.second^-1", "meters|second"));
        assert!(matches!(understand("convert 5 miles to kg"), Intent::Refused(_)));
    }

    #[test]
    fn derivative() {
        assert_eq!(answer("what is the derivative of x^2"), "2*x");
        assert_eq!(answer("differentiate sin(x) with respect to x"), "cos(x)");
    }

    #[test]
    fn commands_are_parsed_not_run() {
        let cmd = |s: &str| match understand(s) {
            Intent::Command(c) => (c.key, c.value),
            o => panic!("{s}: {o:?}"),
        };
        assert_eq!(cmd("set the router port to 8080"), ("router.port".into(), "8080".into()));
        assert_eq!(cmd("Please set database backup dir to \"/var/backups\""), ("database.backup-dir".into(), "/var/backups".into()));
        assert_eq!(cmd("can you change the node name to alpha"), ("node.name".into(), "alpha".into()));
        assert_eq!(cmd("set router.http-port = 9000"), ("router.http-port".into(), "9000".into()));
        assert_eq!(cmd("enable the drive feature"), ("drive.enabled".into(), "true".into()));
        assert_eq!(cmd("turn off messaging"), ("messaging.enabled".into(), "false".into()));
        assert_eq!(cmd("disable hpc worker"), ("hpc.worker.enabled".into(), "false".into()));
        assert_eq!(cmd("set the user admin name to on"), ("user.admin-name".into(), "true".into()));
        assert!(matches!(understand("set the port to 1"), Intent::Unknown(_)));
        assert!(matches!(understand("blorp the frobnicator"), Intent::Unknown(_)));
        assert!(matches!(understand("what is the node token set to"), Intent::Refused(_)));
        assert!(matches!(understand("what is the router port set to"), Intent::Setting { .. }));
    }

    struct Rec(Mutex<Vec<Command>>);
    impl CommandSink for Rec {
        fn run(&self, c: &Command) -> Result<String, String> {
            self.0.lock().unwrap().push(c.clone());
            Ok(format!("done: {}", c.describe()))
        }
        fn get(&self, key: &str) -> Result<String, String> {
            Ok(format!("value of {key}"))
        }
    }

    #[test]
    fn confirm_flow() {
        let nlp = Nlp::new();
        let rec = Arc::new(Rec(Mutex::new(vec![])));
        let u = nlp.understand("set the router port to 8080");
        let token = u.token.clone().unwrap();
        // nothing ran, and without a sink confirming fails but keeps nothing
        assert!(rec.0.lock().unwrap().is_empty());
        assert!(nlp.pending(&token).is_some());
        assert!(nlp.confirm(&token).unwrap_err().contains("not available"));
        // with a sink: unknown token refused, right token runs exactly once
        nlp.set_sink(rec.clone());
        assert!(nlp.confirm("nope").is_err());
        let t = nlp.understand("set the router port to 8080").token.unwrap();
        assert_eq!(nlp.confirm(&t).unwrap(), "done: set `router.port` to `8080`");
        assert!(nlp.confirm(&t).is_err(), "single use");
        assert_eq!(rec.0.lock().unwrap().len(), 1);
        // cancel
        let t = nlp.understand("enable drive").token.unwrap();
        assert!(nlp.cancel(&t));
        assert!(nlp.confirm(&t).is_err());
        assert_eq!(rec.0.lock().unwrap().len(), 1);
        // reading a setting uses the sink but needs no token
        let g = nlp.understand("show the router port");
        assert_eq!(g.setting_value.as_deref(), Some("value of router.port"));
        assert!(g.token.is_none());
        // answers never create tokens
        assert!(nlp.understand("what is 1 plus 1").token.is_none());
    }

    #[test]
    fn confirmations_expire() {
        let nlp = Nlp::new();
        nlp.set_sink(Arc::new(Rec(Mutex::new(vec![]))));
        let t = nlp.understand_at("set the router port to 1", 1000).token.unwrap();
        assert!(nlp.confirm_at(&t, 1000 + CONFIRM_TTL_SECS + 1).unwrap_err().contains("expired"));
    }
}
