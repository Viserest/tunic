use database::{ContextDb, Record, Uuid};
use drive::Drive;
use element::{Page, button, field, form, heading, link, table, text};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, acting_user};
use utils::{Context, Setting, Value, json_obj};

use crate::{Post, SocialMedia, algo::Matrix};

pub trait ContextSocial {
    fn social(&self, who: &str) -> Result<SocialMedia, String>;
}
impl ContextSocial for Context {
    fn social(&self, who: &str) -> Result<SocialMedia, String> {
        self.get::<SocialMedia>().ok_or_else(|| format!("`{who}` needs the `social-media` feature"))
    }
}

pub struct SocialFeature;

impl FeatureTrait for SocialFeature {
    fn name(&self) -> &str {
        "social-media"
    }
    fn description(&self) -> &str {
        "publish text and Drive files; personalised for-you feed"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("social-media.scope", Some("social-media"), "database scope this feature stores its data in"),
            Setting::int("social-media.feed-size", Some(50), "posts per feed page"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("social-media")?;
        let s = SocialMedia::new(ctx.scope("social-media", "social-media")?).map_err(|e| e.to_string())?;
        ctx.provide(s);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        match (ctx.get::<SocialMedia>(), ctx.get::<Users>()) {
            (Some(s), Some(u)) => ui(s, u, ctx.config.int("social-media.feed-size").unwrap_or(50).clamp(1, 500) as usize),
            _ => Router::new(),
        }
    }
    fn api(&self, ctx: &Context) -> Router {
        match (ctx.get::<SocialMedia>(), ctx.get::<Users>()) {
            // the drive feature is looked up here (after every feature started)
            (Some(s), Some(u)) => api(s, u, ctx.get::<Drive>()),
            _ => Router::new(),
        }
    }
}

fn params(req: &Request) -> Value {
    if let Ok(v) = req.json() {
        return v;
    }
    let mut o = Value::object();
    for (k, v) in req.form() {
        o.set(k, v);
    }
    o
}

fn tags_of(v: &Value) -> Vec<String> {
    match v.get("tags") {
        Some(Value::Str(s)) => s.split([',', ' ']).filter(|t| !t.is_empty()).map(String::from).collect(),
        Some(a) => a.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
        None => vec![],
    }
}

fn posts_json(ps: &[Post]) -> Value {
    json_obj! {"posts" => ps.iter().map(|p| p.public_value()).collect::<Vec<Value>>()}
}

fn rows(ps: &[Post]) -> Vec<Vec<String>> {
    ps.iter().map(|p| vec![p.kind.clone(), p.text.lines().next().unwrap_or("").chars().take(80).collect(), p.tags.join(" "), p.views.to_string()]).collect()
}

/// Pages: feed, search, compose. Mounted at `/social-media`.
pub fn ui(sm: SocialMedia, users: Users, feed_size: usize) -> Router {
    let (s, u) = (sm.clone(), users.clone());
    let feed = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let posts = s.feed(&me, feed_size);
        let mut p = Page::new("For you")
            .add(heading(1, "For you"))
            .add(link("/social-media/new", "New post"))
            .add(form("/social-media/search", [field("Search", "q", ""), button("Search")]))
            .add(table(["Kind", "Post", "Tags", "Views"], rows(&posts)));
        let prof = s.profile(&me);
        p = p.add(text(format!("Average view time {:.1}s over {} views, sway {:.0}%", prof.average_view, prof.views, prof.sway * 100.0)));
        Response::page(req, &p)
    };
    let (s, u) = (sm.clone(), users.clone());
    let search = move |req: &Request| {
        if let Err(r) = acting_user(&u, req) {
            return r;
        }
        let q = req.query_param("q").map(String::from).or_else(|| req.form().into_iter().find(|(k, _)| k == "q").map(|(_, v)| v)).unwrap_or_default();
        let found = s.search(&q, 100);
        Response::page(req, &Page::new("Search").add(heading(1, format!("Search: {q}"))).add(table(["Kind", "Post", "Tags", "Views"], rows(&found))))
    };
    let u = users;
    let new = move |req: &Request| {
        if let Err(r) = acting_user(&u, req) {
            return r;
        }
        let p = Page::new("New post").add(heading(1, "New post")).add(form("/social-media/quick", [element::area("Markdown", "text", ""), field("Tags", "tags", ""), button("Post")]));
        Response::page(req, &p)
    };
    Router::new().get("/", feed).tag("social-media/authed").any("/search", search).tag("social-media/authed").get("/new", new).tag("social-media/authed")
}

/// json endpoints. Mounted at `/social-media`.
pub fn api(sm: SocialMedia, users: Users, drive: Option<Drive>) -> Router {
    let (s, u) = (sm.clone(), users.clone());
    let create = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let b = params(req);
        let media: Vec<Uuid> = b.get("media").and_then(|m| m.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().and_then(Uuid::parse)).collect()).unwrap_or_default();
        match s.publish(me, b.get("kind").and_then(|v| v.as_str()).unwrap_or("microblog"), b.get("text").and_then(|v| v.as_str()).unwrap_or(""), media, tags_of(&b)) {
            Ok(p) => Response::json(&p.public_value()).status(201),
            Err(e) => Response::bad_request(e),
        }
    };
    let (s, u) = (sm.clone(), users.clone());
    let quick = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let b = params(req);
        match s.quick_post(me, b.get("text").and_then(|v| v.as_str()).unwrap_or(""), tags_of(&b), drive.as_ref()) {
            Ok(p) => Response::json(&p.public_value()).status(201),
            Err(e) => Response::bad_request(e),
        }
    };
    let (s, u) = (sm.clone(), users.clone());
    let feed = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let n = req.query_param("limit").and_then(|v| v.parse().ok()).unwrap_or(50usize).min(500);
        Response::json(&posts_json(&s.feed(&me, n)))
    };
    let (s, u) = (sm.clone(), users.clone());
    let search = move |req: &Request| {
        if let Err(r) = acting_user(&u, req) {
            return r;
        }
        Response::json(&posts_json(&s.search(req.query_param("q").unwrap_or(""), 100)))
    };
    let (s, u) = (sm.clone(), users.clone());
    let view = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let b = params(req);
        let Some(post) = b.get("post").and_then(|v| v.as_str()).and_then(Uuid::parse) else {
            return Response::bad_request("`post` (uuid) is required");
        };
        let secs = match b.get("seconds") {
            Some(Value::Str(x)) => x.parse().ok(),
            Some(x) => x.as_f64(),
            None => None,
        };
        let Some(secs) = secs else {
            return Response::bad_request("`seconds` is required");
        };
        match s.record_view(&me, &post, secs) {
            Ok(p) => Response::json(&json_obj! {"average_view" => p.average_view, "views" => p.views}),
            Err(e) => Response::error(404, e),
        }
    };
    let (s, u) = (sm.clone(), users.clone());
    let get_prefs = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        Response::json(&s.profile(&me).public_value())
    };
    let (s, u) = (sm.clone(), users.clone());
    let set_prefs = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let b = params(req);
        let mut m = Matrix::new();
        if let Some(o) = b.get("matrix").and_then(|v| v.as_object()) {
            for (k, v) in o {
                match v.as_f64() {
                    Some(x) if x.is_finite() => {
                        m.insert(k.to_lowercase(), x);
                    }
                    _ => return Response::bad_request("matrix values must be numbers"),
                }
            }
        }
        let sway = b.get("sway").and_then(|v| v.as_f64()).unwrap_or(0.0);
        match s.set_preferences(&me, m, sway) {
            Ok(p) => Response::json(&p.public_value()),
            Err(e) => Response::bad_request(e),
        }
    };
    let (s, u) = (sm, users);
    let delete = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let Some(id) = params(req).get("id").and_then(|v| v.as_str()).and_then(Uuid::parse) else {
            return Response::bad_request("`id` (uuid) is required");
        };
        match s.posts.get(&id) {
            Ok(Some(p)) if p.owner == me => {
                let _ = s.posts.remove(&id);
                Response::ok_msg("deleted")
            }
            _ => Response::error(404, "Nothing found"),
        }
    };
    Router::new()
        .post("/posts", create)
        .post("/posts/delete", delete)
        .post("/quick", quick)
        .get("/feed", feed)
        .get("/search", search)
        .post("/view", view)
        .get("/preferences", get_prefs)
        .post("/preferences", set_prefs)
        .tagged("social-media/apis")
}

#[cfg(test)]
mod tests {
    use super::*;
    use database::Database;
    use drive::DriveConfig;

    #[test]
    fn http_flow_with_drive() {
        let db = Database::memory();
        let users = Users::with_config(db.scope("u").unwrap(), user::UsersConfig { password_iterations: 20, ..Default::default() }).unwrap();
        users.create_user("ann", "ann password", false).unwrap();
        users.create_user("bob", "bob password", false).unwrap();
        let ck = |n: &str, p: &str| format!("session_id={}", users.login(n, p).unwrap().1.id);
        let (ca, cb) = (ck("ann", "ann password"), ck("bob", "bob password"));
        let dir = std::env::temp_dir().join(format!("tunic-social-{}", Uuid::new_v4()));
        let drive = Drive::new(db.scope("d").unwrap(), &dir, DriveConfig::default()).unwrap();
        let sm = SocialMedia::new(db.scope("s").unwrap()).unwrap();
        let r = api(sm.clone(), users.clone(), Some(drive.clone()));
        let post = |p: &str, b: &str, c: &str| r.handle(Request::post(p, b.to_string()).with_header("cookie", c));

        assert_eq!(r.handle(Request::get("/feed")).status, 401);
        let q = post("/quick", r##"{"text":"# Hi\nlearning #rust","tags":["dev"]}"##, &ca);
        assert_eq!(q.status, 201, "{}", q.body_str());
        let id = q.json_body().unwrap().get("id").unwrap().as_str().unwrap().to_string();
        let media = q.json_body().unwrap().get("media").unwrap().as_array().unwrap().len();
        assert_eq!(media, 1, "markdown was saved to drive");
        assert_eq!(drive.files.count().unwrap(), 1);
        assert_eq!(post("/posts", r#"{"kind":"video","text":"x"}"#, &ca).status, 400);

        let feed = r.handle(Request::get("/feed").with_header("cookie", &cb)).json_body().unwrap();
        assert_eq!(feed.get("posts").unwrap().as_array().unwrap().len(), 1);
        assert_eq!(r.handle(Request::get("/feed").with_header("cookie", &ca)).json_body().unwrap().get("posts").unwrap().as_array().unwrap().len(), 0);
        assert_eq!(post("/view", &format!(r#"{{"post":"{id}","seconds":12}}"#), &cb).status, 200);
        assert_eq!(post("/view", r#"{"post":"x","seconds":1}"#, &cb).status, 400);
        assert_eq!(post("/preferences", r#"{"matrix":{"cats":1},"sway":2}"#, &cb).status, 400);
        assert_eq!(post("/preferences", r#"{"matrix":{"Cats":1},"sway":0.5}"#, &cb).status, 200);
        let prefs = r.handle(Request::get("/preferences").with_header("cookie", &cb)).json_body().unwrap();
        assert_eq!(prefs.get("sway").unwrap().as_f64(), Some(0.5));
        let found = r.handle(Request::get("/search?q=rust").with_header("cookie", &cb)).json_body().unwrap();
        assert_eq!(found.get("posts").unwrap().as_array().unwrap().len(), 1);
        // only the author deletes
        assert_eq!(post("/posts/delete", &format!(r#"{{"id":"{id}"}}"#), &cb).status, 404);
        assert_eq!(post("/posts/delete", &format!(r#"{{"id":"{id}"}}"#), &ca).status, 200);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pages_render() {
        let db = Database::memory();
        let users = Users::with_config(db.scope("u").unwrap(), user::UsersConfig { password_iterations: 20, ..Default::default() }).unwrap();
        users.create_user("ann", "ann password", false).unwrap();
        let c = format!("session_id={}", users.login("ann", "ann password").unwrap().1.id);
        let sm = SocialMedia::new(db.scope("s").unwrap()).unwrap();
        let r = ui(sm, users, 10);
        for p in ["/", "/new", "/search?q=x"] {
            let res = r.handle(Request::get(p).with_header("cookie", &c));
            assert_eq!(res.status, 200, "{p}");
        }
        assert_eq!(r.handle(Request::get("/")).status, 401);
    }
}
