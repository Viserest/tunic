use std::sync::{Arc, RwLock};

use database::{ContextDb, Record, Table, Uuid};
use element::{Page, field, form, button, heading, table, text};
use media::Media;
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users};
use utils::{Context, Setting, json_obj};

use crate::protocol::{ServerName, routes_named};

/// Persisted configuration (one row).
#[derive(Clone, Debug, PartialEq, Record)]
pub struct JellyfinConfig {
    pub id: Uuid,
    pub server_name: String,
}

#[derive(Clone)]
struct State {
    name: ServerName,
    table: Table<JellyfinConfig>,
}

impl State {
    fn set_name(&self, n: &str) -> Result<(), String> {
        let n: String = n.chars().filter(|c| !c.is_control()).take(60).collect();
        if n.trim().is_empty() {
            return Err("server name cannot be empty".into());
        }
        let cur = self.table.find(|_| true).map_err(|e| e.to_string())?;
        match cur.first() {
            Some(c) => {
                self.table.update(&c.id, |c| c.server_name = n.clone()).map_err(|e| e.to_string())?;
            }
            None => {
                self.table
                    .insert(&JellyfinConfig { id: Uuid::new_v4(), server_name: n.clone() })
                    .map_err(|e| e.to_string())?;
            }
        }
        *self.name.write().map_err(|e| e.to_string())? = n;
        Ok(())
    }
}

pub struct JellyfinFeature;

impl FeatureTrait for JellyfinFeature {
    fn name(&self) -> &str {
        "jellyfin"
    }
    fn description(&self) -> &str {
        "Jellyfin-compatible API over the media libraries"
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user", "media"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("jellyfin.scope", Some("jellyfin"), "database scope this feature stores its data in"),
            Setting::str("jellyfin.server-name", Some("Tunic"), "server name shown to clients (the dashboard value, once saved, wins)"),
        ]
    }
    /// The Jellyfin routes live at the root (`/System/Info/Public`, `/Items`, ...) as clients expect;
    /// the dashboard sits below `/jellyfin`.
    fn mount_point(&self) -> String {
        "".into()
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("jellyfin")?;
        ctx.get::<Media>().ok_or("`jellyfin` needs the `media` feature")?;
        let table: Table<JellyfinConfig> = Table::new(ctx.scope("jellyfin", "jellyfin")?).map_err(|e| e.to_string())?;
        let stored = table.find(|_| true).map_err(|e| e.to_string())?.into_iter().next();
        let name = stored
            .map(|c| c.server_name)
            .or_else(|| ctx.config.str("jellyfin.server-name"))
            .unwrap_or_else(|| "Tunic".into());
        ctx.provide(State { name: Arc::new(RwLock::new(name)), table });
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        match (ctx.get::<State>(), ctx.get::<Media>(), ctx.get::<Users>()) {
            (Some(s), Some(m), Some(u)) => ui_with(s, m, u),
            _ => Router::new(),
        }
    }
    fn api(&self, ctx: &Context) -> Router {
        match (ctx.get::<State>(), ctx.get::<Media>(), ctx.get::<Users>()) {
            (Some(s), Some(m), Some(u)) => api_with(s, m, u),
            _ => Router::new(),
        }
    }
}

fn admin(users: &Users, req: &Request) -> Result<(), Response> {
    match users.from_request(req) {
        None => Err(Response::unauthorized()),
        Some(u) if !u.is_admin => Err(Response::forbidden()),
        Some(_) => Ok(()),
    }
}

fn ui_with(s: State, m: Media, users: Users) -> Router {
    let (s2, u2) = (s.clone(), users.clone());
    let page = move |req: &Request| {
        if let Err(r) = admin(&u2, req) {
            return r;
        }
        let libs = m.libraries().unwrap_or_default();
        let name = s2.name.read().map(|n| n.clone()).unwrap_or_default();
        let rows: Vec<Vec<String>> = libs.iter().map(|l| vec![l.name.clone(), format!("{:?}", l.kind), l.path.clone()]).collect();
        let p = Page::new("Jellyfin")
            .add(heading(1, "Jellyfin compatibility"))
            .add(text(format!("Server name: {name}. Add this node as a Jellyfin server in any client; sign in with a tunic account.")))
            .add(table(["Library", "Kind", "Path"], rows))
            .add(form("/jellyfin/save", [field("Server name", "name", name), button("Save")]));
        Response::page(req, &p)
    };
    let (s3, u3) = (s, users);
    let save = move |req: &Request| {
        if let Err(r) = admin(&u3, req) {
            return r;
        }
        let name = req.form().into_iter().find(|(k, _)| k == "name").map(|(_, v)| v).unwrap_or_default();
        match s3.set_name(&name) {
            Ok(()) => Response::redirect("/jellyfin"),
            Err(e) => Response::bad_request(e),
        }
    };
    Router::new().get("/jellyfin", page).tag("jellyfin/admin").post("/jellyfin/save", save).tag("jellyfin/admin")
}

fn api_with(s: State, m: Media, users: Users) -> Router {
    let (s2, u2) = (s.clone(), users.clone());
    let get = move |req: &Request| {
        if let Err(r) = admin(&u2, req) {
            return r;
        }
        let name = s2.name.read().map(|n| n.clone()).unwrap_or_default();
        Response::json(&json_obj! {"server_name" => name})
    };
    let (s3, u3) = (s.clone(), users.clone());
    let set = move |req: &Request| {
        if let Err(r) = admin(&u3, req) {
            return r;
        }
        let v = match req.json() {
            Ok(v) => v,
            Err(e) => return Response::bad_request(e),
        };
        match s3.set_name(v.get("server_name").and_then(|x| x.as_str()).unwrap_or("")) {
            Ok(()) => Response::ok_msg("saved"),
            Err(e) => Response::bad_request(e),
        }
    };
    Router::new()
        .get("/jellyfin/api/config", get)
        .post("/jellyfin/api/config", set)
        .tag("jellyfin/admin")
        .merge(routes_named(m, users, s.name.clone()).tagged("jellyfin/apis"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use database::Database;

    #[test]
    fn config_is_persisted_and_guarded() {
        let db = Database::memory();
        let users = Users::with_config(
            db.scope("u").unwrap(),
            user::UsersConfig { password_iterations: 20, ..Default::default() },
        )
        .unwrap();
        users.create_user("root", "root password", true).unwrap();
        users.create_user("kim", "kims password", false).unwrap();
        let media = Media::new(db.scope("m").unwrap()).unwrap();
        let table: Table<JellyfinConfig> = Table::new(db.scope("j").unwrap()).unwrap();
        let st = State { name: Arc::new(RwLock::new("Tunic".into())), table: table.clone() };
        let r = api_with(st.clone(), media.clone(), users.clone());
        let cookie = |n: &str, p: &str| format!("session_id={}", users.login(n, p).unwrap().1.id);
        let (a, k) = (cookie("root", "root password"), cookie("kim", "kims password"));
        let mut req = Request::post("/jellyfin/api/config", r#"{"server_name":"Home"}"#);
        assert_eq!(r.handle(req.clone().with_header("cookie", &k)).status, 403);
        req = req.with_header("cookie", &a);
        assert_eq!(r.handle(req).status, 200);
        assert_eq!(table.find(|_| true).unwrap()[0].server_name, "Home");
        let info = r.handle(Request::get("/System/Info/Public")).json_body().unwrap();
        assert_eq!(info.get("ServerName").unwrap().as_str(), Some("Home"));
        assert_eq!(
            r.handle(Request::post("/jellyfin/api/config", r#"{"server_name":" "}"#).with_header("cookie", &a)).status,
            400
        );
        let ui = ui_with(st, media, users);
        assert_eq!(ui.handle(Request::get("/jellyfin")).status, 401);
        assert!(ui.handle(Request::get("/jellyfin").with_header("cookie", &a)).body_str().contains("Home"));
    }
}
