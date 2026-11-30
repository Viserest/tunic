//! `#[derive(Record)]`: turn a plain Rust struct into a database record.
//!
//! ```ignore
//! #[derive(Clone, Record)]
//! #[record(collection = "songs")]          // optional, defaults to the snake_case struct name
//! struct Song {
//!     id: Uuid,                            // required: the primary key
//!     title: String,
//!     #[record(default)]                   // missing in stored/incoming json => Default::default()
//!     plays: u64,
//!     #[record(hidden)]                    // never shown by the generic http crud routes
//!     secret: String,
//! }
//! ```
//!
//! The derive is written against `proc_macro` only (no `syn`/`quote`), so it adds no dependencies.
//! Use `#[record(crate = "tunic::db")]` when the `database` crate is reached through a re-export.

use proc_macro::{Delimiter, TokenStream, TokenTree};

struct Field {
    name: String,
    default: bool,
    hidden: bool,
    /// letters of `l c r u d` this field takes part in (`None`: not restricted)
    allow: Option<String>,
    /// `(operation letters, expression)` from `#[tunic_event(on_c(..))]`
    events: Vec<(String, String)>,
    /// `(version, operation letters, argument)` from `#[tunic_version(v2:u(..))]`
    versions: Vec<(u32, String, String)>,
}

/// `create`, `cru`, `onc`, `on_cu`, `on_create` ... -> the operation letters.
fn op_letters(word: &str) -> Result<String, String> {
    let w = word.strip_prefix("on_").or_else(|| word.strip_prefix("on")).unwrap_or(word);
    let mut out = String::new();
    if w == "none" {
        return Ok(out);
    }
    let named = [("list", 'l'), ("create", 'c'), ("read", 'r'), ("update", 'u'), ("delete", 'd')];
    if let Some((_, c)) = named.iter().find(|(n, _)| *n == w) {
        out.push(*c);
        return Ok(out);
    }
    for c in w.chars() {
        if !"lcrud".contains(c) {
            return Err(format!("`{word}` is not an operation: use list/create/read/update/delete or the letters l c r u d"));
        }
        if !out.contains(c) {
            out.push(c);
        }
    }
    Ok(out)
}

fn tunic_attr(kind: &str, stream: TokenStream, f: &mut Field) -> Result<(), String> {
    let toks: Vec<TokenTree> = stream.into_iter().collect();
    match kind {
        "allow" => {
            let mut letters = f.allow.take().unwrap_or_default();
            for t in &toks {
                if let TokenTree::Ident(id) = t {
                    for c in op_letters(&id.to_string())?.chars() {
                        if !letters.contains(c) {
                            letters.push(c);
                        }
                    }
                }
            }
            f.allow = Some(letters);
        }
        "event" => {
            let mut i = 0;
            while i < toks.len() {
                if let (TokenTree::Ident(id), Some(TokenTree::Group(g))) = (&toks[i], toks.get(i + 1)) {
                    let name = id.to_string();
                    if !name.starts_with("on") {
                        return Err(format!("tunic_event items are on_c(..), on_u(..) ...; found `{name}`"));
                    }
                    f.events.push((op_letters(&name)?, g.stream().to_string()));
                    i += 2;
                } else if matches!(&toks[i], TokenTree::Punct(p) if p.as_char() == ',') {
                    i += 1;
                } else {
                    return Err("tunic_event items look like on_c(value) or on_cu(|v| ..)".into());
                }
            }
        }
        "version" => {
            let mut i = 0;
            while i < toks.len() {
                match &toks[i] {
                    TokenTree::Punct(p) if p.as_char() == ',' => i += 1,
                    TokenTree::Ident(v) => {
                        let vs = v.to_string();
                        let n: u32 = vs.strip_prefix('v').and_then(|n| n.parse().ok()).ok_or_else(|| format!("`{vs}` is not a version: write v1, v2, ..."))?;
                        if !matches!(toks.get(i + 1), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
                            return Err("tunic_version items look like v2:c or v3:u(|old: u64| Ok(..))".into());
                        }
                        let Some(TokenTree::Ident(ops)) = toks.get(i + 2) else { return Err("expected an operation after `vN:`".into()) };
                        let ops = op_letters(&ops.to_string())?;
                        let mut arg = String::new();
                        i += 3;
                        if let Some(TokenTree::Group(g)) = toks.get(i) {
                            if g.delimiter() == Delimiter::Parenthesis {
                                arg = g.stream().to_string();
                                i += 1;
                            }
                        }
                        f.versions.push((n, ops, arg));
                    }
                    _ => return Err("tunic_version items look like v2:c or v3:u(|old: u64| Ok(..))".into()),
                }
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

fn compile_error(msg: &str) -> TokenStream {
    format!("compile_error!({:?});", msg).parse().unwrap()
}

/// Parse `key = "value"`, `flag` items out of an attribute's parenthesised content.
fn attr_items(stream: TokenStream) -> Vec<(String, Option<String>)> {
    let toks: Vec<TokenTree> = stream.into_iter().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        if let TokenTree::Ident(id) = &toks[i] {
            let key = id.to_string();
            if matches!(toks.get(i + 1), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                if let Some(TokenTree::Literal(l)) = toks.get(i + 2) {
                    out.push((key, Some(l.to_string().trim_matches('"').to_string())));
                    i += 3;
                    continue;
                }
            }
            out.push((key, None));
        } else if let TokenTree::Ident(id) = &toks[i] {
            out.push((id.to_string(), None));
        }
        i += 1;
    }
    out
}

/// If `tok`/`next` is `#[record(...)]`, return its items.
fn record_attr(group: &proc_macro::Group) -> Option<Vec<(String, Option<String>)>> {
    if group.delimiter() != Delimiter::Bracket {
        return None;
    }
    let inner: Vec<TokenTree> = group.stream().into_iter().collect();
    match (inner.first(), inner.get(1)) {
        (Some(TokenTree::Ident(id)), Some(TokenTree::Group(g))) if id.to_string() == "record" => Some(attr_items(g.stream())),
        _ => None,
    }
}

fn snake(name: &str) -> String {
    let mut s = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                s.push('_');
            }
            s.extend(c.to_lowercase());
        } else {
            s.push(c);
        }
    }
    s
}

#[proc_macro_derive(Record, attributes(record, tunic, tunic_allow, tunic_event, tunic_version))]
pub fn derive_record(input: TokenStream) -> TokenStream {
    let toks: Vec<TokenTree> = input.into_iter().collect();
    let mut collection: Option<String> = None;
    let mut krate = "::database".to_string();
    let mut i = 0;
    let mut name = String::new();
    let mut body = None;

    while i < toks.len() {
        match &toks[i] {
            TokenTree::Punct(p) if p.as_char() == '#' => {
                if let Some(TokenTree::Group(g)) = toks.get(i + 1) {
                    if let Some(items) = record_attr(g) {
                        for (k, v) in items {
                            match (k.as_str(), v) {
                                ("collection", Some(v)) => collection = Some(v),
                                ("crate", Some(v)) => krate = v,
                                _ => return compile_error("unknown #[record(..)] option on struct"),
                            }
                        }
                    }
                }
                i += 2;
                continue;
            }
            TokenTree::Ident(id) if id.to_string() == "struct" => {
                match toks.get(i + 1) {
                    Some(TokenTree::Ident(n)) => name = n.to_string(),
                    _ => return compile_error("expected struct name"),
                }
                match toks.get(i + 2) {
                    Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Brace => body = Some(g.stream()),
                    Some(TokenTree::Punct(p)) if p.as_char() == '<' => return compile_error("derive(Record) does not support generic structs"),
                    _ => return compile_error("derive(Record) only supports structs with named fields"),
                }
                break;
            }
            TokenTree::Ident(id) if id.to_string() == "enum" || id.to_string() == "union" => {
                return compile_error("derive(Record) only supports structs");
            }
            _ => {}
        }
        i += 1;
    }
    let Some(body) = body else { return compile_error("derive(Record) only supports structs with named fields") };

    // fields
    let ft: Vec<TokenTree> = body.into_iter().collect();
    let mut fields: Vec<Field> = Vec::new();
    let mut j = 0;
    while j < ft.len() {
        let (mut default, mut hidden) = (false, false);
        let mut meta = Field { name: String::new(), default: false, hidden: false, allow: None, events: vec![], versions: vec![] };
        // attributes
        while matches!(&ft.get(j), Some(TokenTree::Punct(p)) if p.as_char() == '#') {
            if let Some(TokenTree::Group(g)) = ft.get(j + 1) {
                if g.delimiter() == Delimiter::Bracket {
                    let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                    if let (Some(TokenTree::Ident(id)), Some(TokenTree::Group(args))) = (inner.first(), inner.get(1)) {
                        let name = id.to_string();
                        let r = match name.as_str() {
                            "tunic_allow" => tunic_attr("allow", args.stream(), &mut meta),
                            "tunic_event" => tunic_attr("event", args.stream(), &mut meta),
                            "tunic_version" => tunic_attr("version", args.stream(), &mut meta),
                            "tunic" => {
                                // #[tunic(allow(..), event(..), version(..))]
                                let t: Vec<TokenTree> = args.stream().into_iter().collect();
                                let mut r = Ok(());
                                let mut k = 0;
                                while k < t.len() && r.is_ok() {
                                    if let (TokenTree::Ident(kind), Some(TokenTree::Group(a))) = (&t[k], t.get(k + 1)) {
                                        let kind = kind.to_string();
                                        r = match kind.as_str() {
                                            "allow" | "event" | "version" => tunic_attr(&kind, a.stream(), &mut meta),
                                            _ => Err(format!("unknown #[tunic({kind}(..))]: use allow, event or version")),
                                        };
                                        k += 2;
                                    } else {
                                        k += 1;
                                    }
                                }
                                r
                            }
                            _ => Ok(()),
                        };
                        if let Err(e) = r {
                            return compile_error(&e);
                        }
                    }
                }
                if let Some(items) = record_attr(g) {
                    for (k, _) in items {
                        match k.as_str() {
                            "default" => default = true,
                            "hidden" => hidden = true,
                            _ => return compile_error("unknown #[record(..)] option on field"),
                        }
                    }
                }
            }
            j += 2;
        }
        // visibility
        if matches!(&ft.get(j), Some(TokenTree::Ident(id)) if id.to_string() == "pub") {
            j += 1;
            if matches!(&ft.get(j), Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis) {
                j += 1;
            }
        }
        let fname = match ft.get(j) {
            Some(TokenTree::Ident(id)) => id.to_string(),
            None => break,
            _ => return compile_error("expected field name"),
        };
        j += 1;
        if !matches!(&ft.get(j), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
            return compile_error("expected `:` after field name");
        }
        j += 1;
        // skip the type up to the next top-level comma
        let mut depth = 0i32;
        while j < ft.len() {
            match &ft[j] {
                TokenTree::Punct(p) if p.as_char() == '<' => depth += 1,
                TokenTree::Punct(p) if p.as_char() == '>' => depth -= 1,
                TokenTree::Punct(p) if p.as_char() == ',' && depth <= 0 => break,
                _ => {}
            }
            j += 1;
        }
        j += 1; // the comma
        meta.name = fname.trim_start_matches("r#").to_string();
        meta.default = default;
        meta.hidden = hidden;
        fields.push(meta);
    }

    if !fields.iter().any(|f| f.name == "id") {
        return compile_error("derive(Record) requires a field `id: Uuid`");
    }

    let collection = collection.unwrap_or_else(|| snake(&name));
    let mut to_v = String::new();
    let mut from_v = String::new();
    for f in &fields {
        to_v.push_str(&format!("o.set({n:?}, {k}::FieldValue::to_value(&self.{n}));\n", n = f.name, k = krate));
        let missing = if f.default {
            "::core::default::Default::default()".to_string()
        } else {
            format!("{k}::FieldValue::from_missing().map_err(|e| format!(\"field `{n}`: {{e}}\"))?", k = krate, n = f.name)
        };
        from_v.push_str(&format!(
            "{n}: match v.get({n:?}) {{ Some(x) if !x.is_null() || {opt} => {k}::FieldValue::from_value(x).map_err(|e| format!(\"field `{n}`: {{e}}\"))?, _ => {missing} }},\n",
            n = f.name,
            k = krate,
            missing = missing,
            opt = "false",
        ));
    }
    // tunic_allow
    let mut allow_arms = String::new();
    for f in fields.iter().filter(|f| f.allow.is_some()) {
        let pats: Vec<String> = f.allow.as_deref().unwrap().chars().map(|c| format!("{c:?}")).collect();
        let m = if pats.is_empty() { "false".to_string() } else { format!("matches!(op, {})", pats.join(" | ")) };
        allow_arms.push_str(&format!("{:?} => {m},\n", f.name));
    }
    // tunic_event
    let mut events = String::new();
    for f in &fields {
        for (ops, expr) in &f.events {
            let pats: Vec<String> = ops.chars().map(|c| format!("{c:?}")).collect();
            let e = expr.trim();
            let value = if e.starts_with('|') || e.starts_with("move |") {
                format!("{k}::derive_support::event(cur, {e})", k = krate)
            } else if e.chars().all(|c| c.is_alphanumeric() || c == '_' || c == ':') && !e.is_empty() && e != "true" && e != "false" && !e.chars().next().unwrap().is_ascii_digit() {
                format!("{k}::FieldValue::to_value(&({e})())", k = krate)
            } else {
                format!("{k}::FieldValue::to_value(&({e}))", k = krate)
            };
            events.push_str(&format!("if matches!(op, {}) {{ let cur = doc.get({:?}).cloned().unwrap_or({k}::Value::Null); let _ = &cur; doc.set({:?}, {value}); }}\n", pats.join(" | "), f.name, f.name, k = krate));
        }
    }
    // tunic_version
    let mut version = 1u32;
    let mut migrations = String::new();
    for f in &fields {
        for (n, ops, arg) in &f.versions {
            version = version.max(*n);
            if ops.contains('u') && !arg.trim().is_empty() {
                migrations.push_str(&format!(
                    "if from < {n} {{ if let Some(old) = doc.get({fname:?}).cloned() {{ let new = {k}::derive_support::convert(&old, {arg})?; doc.set({fname:?}, new); }} }}\n",
                    n = n, fname = f.name, k = krate, arg = arg
                ));
            }
        }
    }
    let hidden: Vec<String> = fields.iter().filter(|f| f.hidden).map(|f| format!("{:?}", f.name)).collect();
    let code = format!(
        "impl {k}::Record for {name} {{
            const COLLECTION: &'static str = {coll:?};
            fn id(&self) -> {k}::Uuid {{ self.id }}
            fn to_value(&self) -> {k}::Value {{
                let mut o = {k}::Value::object();
                {to_v}
                o
            }}
            fn from_value(v: &{k}::Value) -> ::core::result::Result<Self, ::std::string::String> {{
                if v.as_object().is_none() {{ return Err(\"expected a json object\".to_string()); }}
                Ok(Self {{ {from_v} }})
            }}
            fn hidden_fields() -> &'static [&'static str] {{ &[{hidden}] }}
            fn allowed(field: &str, op: char) -> bool {{ let _ = op; match field {{ {allow_arms} _ => true }} }}
            fn apply_event(op: char, doc: &mut {k}::Value) {{ let _ = (op, &doc); {events} }}
            const VERSION: u32 = {version};
            fn migrate(doc: &mut {k}::Value, from: u32) -> ::core::result::Result<(), ::std::string::String> {{ let _ = (&doc, from); {migrations} Ok(()) }}
        }}",
        allow_arms = allow_arms,
        events = events,
        version = version,
        migrations = migrations,
        k = krate,
        name = name,
        coll = collection,
        to_v = to_v,
        from_v = from_v,
        hidden = hidden.join(", "),
    );
    code.parse().unwrap_or_else(|_| compile_error("derive(Record) generated invalid code"))
}
