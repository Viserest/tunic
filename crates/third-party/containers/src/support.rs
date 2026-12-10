//! Helpers shared by the dashboard style features of this crate: access guard, persisted
//! config/records, probing and running external programs.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use database::Database;
use router::{Request, Response};
use utils::{Context, Value};

/// Returns a response to stop the request, or `None` to let it through.
pub type Guard = Arc<dyn Fn(&Request) -> Option<Response> + Send + Sync>;

/// Who may use the dashboard and API of feature `name`:
/// administrators when the `user` feature is running, otherwise holders of `<name>.token`
/// (`Authorization: Bearer ..` or `X-Token`). Without either, everything is refused.
pub fn guard(ctx: &Context, name: &str) -> Guard {
    let users = ctx.get::<user::Users>();
    let token = ctx.config.str(&format!("{name}.token")).filter(|t| !t.is_empty());
    let name = name.to_string();
    Arc::new(move |req: &Request| {
        if let Some(u) = &users {
            return match u.from_request(req) {
                None => Some(Response::unauthorized()),
                Some(me) if !me.is_admin => Some(Response::forbidden()),
                Some(_) => None,
            };
        }
        match &token {
            Some(t) => {
                let given = req.bearer_token().or_else(|| req.header("x-token")).unwrap_or("");
                if utils::password::ct_eq(given.as_bytes(), t.as_bytes()) {
                    None
                } else {
                    Some(Response::unauthorized())
                }
            }
            None => Some(Response::error(
                403,
                format!("enable the `user` feature or set `{name}.token` to use this"),
            )),
        }
    })
}

/// Wrap a handler so it only runs when the guard lets the request through.
pub fn guarded<R: Into<Response>>(
    g: &Guard,
    f: impl Fn(&Request) -> R + Send + Sync + 'static,
) -> impl Fn(&Request) -> Response + Send + Sync + 'static {
    let g = g.clone();
    move |req: &Request| g(req).unwrap_or_else(|| f(req).into())
}

/// A feature's persisted state: one `config` document and named record collections.
#[derive(Clone)]
pub struct Store {
    pub db: Database,
}

impl Store {
    pub fn config(&self) -> Value {
        self.db.get("config", "main").ok().flatten().unwrap_or_else(Value::object)
    }
    /// Merge `patch` into the stored config and return the result.
    pub fn patch_config(&self, patch: &Value) -> Result<Value, String> {
        let mut c = self.config();
        c.merge(patch);
        self.db.put("config", "main", &c).map_err(|e| e.to_string())?;
        Ok(c)
    }
    pub fn records(&self, col: &str) -> Vec<(String, Value)> {
        self.db.list(col).unwrap_or_default()
    }
    pub fn get(&self, col: &str, id: &str) -> Option<Value> {
        self.db.get(col, id).ok().flatten()
    }
    pub fn put(&self, col: &str, id: &str, v: &Value) -> Result<(), String> {
        self.db.put(col, id, v).map_err(|e| e.to_string())
    }
    pub fn delete(&self, col: &str, id: &str) -> bool {
        self.db.delete(col, id).unwrap_or(false)
    }
}

/// Path of an executable on `PATH`.
pub fn which(bin: &str) -> Option<PathBuf> {
    if bin.contains('/') {
        let p = PathBuf::from(bin);
        return p.is_file().then_some(p);
    }
    std::env::var_os("PATH")?
        .to_string_lossy()
        .split(':')
        .map(|d| PathBuf::from(d).join(bin))
        .find(|p| p.is_file())
}

pub struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Run a program (no shell), optionally feeding stdin, killing it after `timeout`.
pub fn run(bin: &str, args: &[&str], stdin: Option<&str>, timeout: Duration) -> Result<Output, String> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{bin}: {e}"))?;
    if let (Some(data), Some(mut si)) = (stdin, child.stdin.take()) {
        let data = data.to_string();
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = si.write_all(data.as_bytes());
        });
    }
    let mut so = child.stdout.take().unwrap();
    let mut se = child.stderr.take().unwrap();
    let t1 = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = so.read_to_end(&mut b);
        b
    });
    let t2 = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = se.read_to_end(&mut b);
        b
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{bin}: timed out after {}s", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(e.to_string()),
        }
    };
    Ok(Output {
        code: status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&t1.join().unwrap_or_default()).into_owned(),
        stderr: String::from_utf8_lossy(&t2.join().unwrap_or_default()).into_owned(),
    })
}

/// `Ok(first line of output)` when `bin args` runs, e.g. `version_of("git", &["--version"])`.
pub fn version_of(bin: &str, args: &[&str]) -> Option<String> {
    which(bin)?;
    let o = run(bin, args, None, Duration::from_secs(5)).ok()?;
    let t = if o.stdout.trim().is_empty() { o.stderr } else { o.stdout };
    t.lines().next().map(|l| l.trim().to_string())
}

pub fn str_of(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

pub fn bool_of(v: &Value, k: &str) -> bool {
    v.get(k).and_then(|x| x.as_bool()).unwrap_or(false)
}

/// Body of a post as a flat json object: json body, or the fields of a html form.
pub fn body_value(req: &Request) -> Value {
    if let Ok(v) = req.json() {
        if v.as_object().is_some() {
            return v;
        }
    }
    let mut o = Value::object();
    for (k, v) in req.form() {
        o.set(k, v);
    }
    o
}

/// Does a request come from a browser form (answer with a redirect) rather than json?
pub fn is_form(req: &Request) -> bool {
    req.header("content-type").is_some_and(|c| c.contains("x-www-form-urlencoded"))
}

/// Answer for an action: redirect back to `back` for html forms, json otherwise.
pub fn done(req: &Request, back: &str, v: Value) -> Response {
    if is_form(req) {
        Response::redirect(back)
    } else {
        Response::json(&v)
    }
}

pub fn err(e: impl std::fmt::Display) -> Response {
    Response::error(400, e.to_string())
}
