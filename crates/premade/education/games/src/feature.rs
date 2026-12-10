use database::{ContextDb, Uuid};
use element::{Page, button, field, form, heading, link, section, table, text};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users};
use utils::{Context, Setting, Value, json_obj};

use crate::store::{Games, SavedGame, engine, engines};

pub trait ContextGames {
    fn games(&self) -> Option<Games>;
}
impl ContextGames for Context {
    fn games(&self) -> Option<Games> {
        self.get::<Games>()
    }
}

pub struct GamesFeature;

impl FeatureTrait for GamesFeature {
    fn name(&self) -> &str {
        "games"
    }
    fn description(&self) -> &str {
        "chess, checkers, sudoku, wordle, solitaire, hex conquest; matches between users or against the computer"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![Setting::str("games.scope", Some("games"), "database scope this feature stores its data in")]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("games")?;
        let g = Games::new(ctx.scope("games", "games")?).map_err(|e| e.to_string())?;
        ctx.provide(g);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        match (ctx.get::<Games>(), ctx.get::<Users>()) {
            (Some(g), Some(u)) => ui(g, u),
            _ => Router::new(),
        }
    }
    fn api(&self, ctx: &Context) -> Router {
        match (ctx.get::<Games>(), ctx.get::<Users>()) {
            (Some(g), Some(u)) => api(g, u),
            _ => Router::new(),
        }
    }
}

/// Request parameters from the query string, a json body or a form.
fn param(req: &Request, name: &str) -> Option<String> {
    req.query_param(name)
        .map(String::from)
        .or_else(|| {
            req.json().ok().and_then(|b| {
                b.get(name).and_then(|v| v.as_str().map(String::from).or_else(|| v.as_f64().map(|f| f.to_string())))
            })
        })
        .or_else(|| req.form().into_iter().find(|(k, _)| k == name).map(|(_, v)| v))
}

fn me(users: &Users, req: &Request) -> Result<Uuid, Response> {
    users.from_request(req).map(|u| u.id).ok_or_else(Response::unauthorized)
}

fn game_id(req: &Request) -> Result<Uuid, Response> {
    param(req, "id").and_then(|s| Uuid::parse(&s)).ok_or_else(|| Response::bad_request("`id` (uuid) is required"))
}

/// Game options typed as `key=value, key=value` (numbers become numbers).
fn parse_options(s: &str) -> Value {
    let mut o = Value::object();
    for part in s.split([',', ';']) {
        if let Some((k, v)) = part.split_once('=') {
            let v = v.trim();
            match v.parse::<f64>() {
                Ok(n) if v.chars().all(|c| c.is_ascii_digit()) => o.set(k.trim(), Value::Int(n as i64)),
                _ => o.set(k.trim(), v),
            }
        }
    }
    o
}

fn summary(g: &SavedGame, user: &Uuid) -> Value {
    let seat = g.seat(user);
    json_obj! {
        "id" => g.id, "kind" => g.kind.as_str(), "status" => g.status.as_str(),
        "players" => g.players.len(), "open" => g.is_open(),
        "your_turn" => g.status == "active" && !g.is_open() && (g.players.len() == 1 || seat.map(|s| s as u64) == Some(g.turn)),
        "moves" => g.moves as usize, "updated_at" => g.updated_at as usize,
    }
}

fn fail(e: String) -> Response {
    Response::bad_request(e)
}

/// json endpoints. Mounted at `/games`.
pub fn api(games: Games, users: Users) -> Router {
    let (g, u) = (games.clone(), users.clone());
    let kinds = move |req: &Request| {
        if let Err(r) = me(&u, req) {
            return r;
        }
        let _ = &g;
        let list: Vec<Value> = engines()
            .iter()
            .map(|e| {
                let (lo, hi) = e.player_range();
                json_obj! {"kind" => e.kind(), "name" => e.name(), "help" => e.help(), "min_players" => lo, "max_players" => hi, "computer_opponent" => e.has_ai_opponent()}
            })
            .collect();
        Response::json(&json_obj! {"games" => list})
    };
    let (g, u) = (games.clone(), users.clone());
    let list = move |req: &Request| {
        let user = match me(&u, req) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let v: Vec<Value> = g.list(&user).iter().map(|x| summary(x, &user)).collect();
        Response::json(&json_obj! {"games" => v})
    };
    let (g, u) = (games.clone(), users.clone());
    let open = move |req: &Request| {
        let user = match me(&u, req) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let v: Vec<Value> = g.open(&user).iter().map(|x| summary(x, &user)).collect();
        Response::json(&json_obj! {"games" => v})
    };
    let (g, u) = (games.clone(), users.clone());
    let create = move |req: &Request| {
        let user = match me(&u, req) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let body = req.json().unwrap_or_else(|_| Value::object());
        let Some(kind) = param(req, "kind") else { return Response::bad_request("`kind` is required") };
        let mut opponents: Vec<String> = body.get("opponents").and_then(|o| o.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        if let Some(o) = param(req, "opponent").filter(|o| !o.is_empty()) {
            opponents.push(o);
        }
        let second = matches!(param(req, "color").as_deref(), Some("black" | "second")) || param(req, "play_as").as_deref() == Some("second");
        let level = param(req, "level").and_then(|l| l.parse::<f64>().ok()).unwrap_or(2.0) as u32;
        let opts = body.get("options").cloned().unwrap_or_else(|| param(req, "options").map(|s| parse_options(&s)).unwrap_or_else(Value::object));
        match g.create(user, &kind, &opts, &opponents, second, level).and_then(|x| g.view(&x, &user)) {
            Ok(v) => Response::json(&v).status(201),
            Err(e) => fail(e),
        }
    };
    let (g, u) = (games.clone(), users.clone());
    let state = move |req: &Request| {
        let user = match me(&u, req) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let id = match game_id(req) {
            Ok(i) => i,
            Err(r) => return r,
        };
        match g.get_for(&id, &user) {
            Some(x) => g.view(&x, &user).map(|v| Response::json(&v)).unwrap_or_else(fail),
            None => Response::not_found(),
        }
    };
    let (g, u) = (games.clone(), users.clone());
    let mv = move |req: &Request| {
        let user = match me(&u, req) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let id = match game_id(req) {
            Ok(i) => i,
            Err(r) => return r,
        };
        let Some(m) = param(req, "move") else { return Response::bad_request("`move` is required") };
        match g.play(&id, &user, &m).and_then(|x| g.view(&x, &user)) {
            Ok(v) => Response::json(&v),
            Err(e) => fail(e),
        }
    };
    let (g, u) = (games.clone(), users.clone());
    let hint = move |req: &Request| {
        let user = match me(&u, req) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let id = match game_id(req) {
            Ok(i) => i,
            Err(r) => return r,
        };
        match g.hint(&id, &user) {
            Ok(m) => Response::json(&json_obj! {"move" => m}),
            Err(e) => fail(e),
        }
    };
    let (g, u) = (games.clone(), users.clone());
    let join = move |req: &Request| {
        let user = match me(&u, req) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let id = match game_id(req) {
            Ok(i) => i,
            Err(r) => return r,
        };
        match g.join(&id, &user).and_then(|x| g.view(&x, &user)) {
            Ok(v) => Response::json(&v),
            Err(e) => fail(e),
        }
    };
    let (g, u) = (games.clone(), users.clone());
    let resign = move |req: &Request| {
        let user = match me(&u, req) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let id = match game_id(req) {
            Ok(i) => i,
            Err(r) => return r,
        };
        match g.resign(&id, &user).and_then(|x| g.view(&x, &user)) {
            Ok(v) => Response::json(&v),
            Err(e) => fail(e),
        }
    };
    let u = users;
    let solve = move |req: &Request| {
        if let Err(r) = me(&u, req) {
            return r;
        }
        let Some(p) = param(req, "puzzle") else { return Response::bad_request("`puzzle` (81 characters) is required") };
        let grid = match crate::sudoku::parse_grid(&p) {
            Ok(g) => g,
            Err(e) => return fail(e),
        };
        let n = crate::sudoku::count_solutions(&grid, 2);
        let conflicts: Vec<Value> = crate::sudoku::conflicts(&grid).into_iter().map(|i| Value::from(i as f64)).collect();
        Response::json(&json_obj! {
            "solutions" => n, "unique" => n == 1, "conflicts" => conflicts,
            "solution" => crate::sudoku::solve(&grid).map(|s| crate::sudoku::grid_text(&s)),
        })
    };
    Router::new()
        .get("/kinds", kinds)
        .tag("games/apis")
        .get("/list", list)
        .tag("games/apis")
        .get("/open", open)
        .tag("games/apis")
        .post("/create", create)
        .tag("games/apis")
        .get("/state", state)
        .tag("games/apis")
        .post("/move", mv)
        .tag("games/apis")
        .get("/hint", hint)
        .tag("games/apis")
        .post("/join", join)
        .tag("games/apis")
        .post("/resign", resign)
        .tag("games/apis")
        .post("/sudoku/solve", solve)
        .tag("games/apis")
}

fn play_page(games: &Games, g: &SavedGame, user: &Uuid, note: Option<String>) -> Page {
    let e = engine(&g.kind);
    let seat = g.seat(user);
    let name = e.as_ref().map(|e| e.name()).unwrap_or("Game");
    let mut p = Page::new(name).add(heading(1, name));
    let who = |i: usize| match g.players[i].as_str() {
        "ai" => "computer".to_string(),
        "open" => "(open seat)".to_string(),
        s if Some(i) == seat => format!("you ({})", &s[..8.min(s.len())]),
        s => s[..8.min(s.len())].to_string(),
    };
    let seats: Vec<String> = (0..g.players.len()).map(|i| format!("{}: {}", i + 1, who(i))).collect();
    p = p.add(text(format!("Players: {}", seats.join(" · "))));
    let status = match g.status.as_str() {
        "active" if g.is_open() => "Waiting for an opponent.".to_string(),
        "active" if g.players.len() == 1 || seat.map(|s| s as u64) == Some(g.turn) => "Your move.".to_string(),
        "active" => format!("Waiting for {}.", who(g.turn as usize)),
        "won" => format!("Won by {}.", who(g.winner as usize)),
        "draw" => "Draw.".to_string(),
        _ => "Failed.".to_string(),
    };
    p = p.add(text(status));
    if let Some(n) = note {
        p = p.add(text(n));
    }
    if let Some(e) = &e {
        if let Ok(board) = e.render(&g.state, seat) {
            p = p.add(board);
        }
        p = p.add(text(e.help()));
    }
    if g.status == "active" && !g.is_open() && seat.is_some() {
        p = p.add(form(format!("/games/play?id={}", g.id), [field("Move", "move", ""), button("Play")]));
        p = p.add(form(format!("/games/resign?id={}", g.id), [button("Resign")]));
    }
    let _ = games;
    p.add(link("/games", "All games"))
}

/// Pages: your games and new-game forms, a board with a move form. Mounted at `/games`.
pub fn ui(games: Games, users: Users) -> Router {
    let (g, u) = (games.clone(), users.clone());
    let index = move |req: &Request| {
        let user = match me(&u, req) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let rows: Vec<Vec<String>> = g.list(&user).iter().map(|x| vec![x.kind.clone(), x.status.clone(), x.moves.to_string(), format!("/games/play?id={}", x.id)]).collect();
        let mut p = Page::new("Games").add(heading(1, "Games")).add(heading(2, "Your games")).add(table(["Game", "Status", "Moves", "Link"], rows));
        let open = g.open(&user);
        if !open.is_empty() {
            p = p.add(heading(2, "Waiting for an opponent"));
            for x in open {
                p = p.add(form(format!("/games/join?id={}", x.id), [text(format!("{} ({} moves)", x.kind, x.moves)), button("Join")]));
            }
        }
        p = p.add(heading(2, "New game"));
        for e in engines() {
            let mut fields = vec![text(format!("{}: {}", e.name(), e.help())), field("Kind", "kind", e.kind())];
            if e.player_range().1 > 1 {
                fields.push(field("Opponent (ai, open or a user id)", "opponent", if e.has_ai_opponent() { "ai" } else { "open" }));
                fields.push(field("Play as (first or second)", "color", "first"));
            }
            fields.push(field("Options (key=value, ...)", "options", ""));
            fields.push(button("Start"));
            p = p.add(section(fields));
            let _ = &mut p;
        }
        let _ = &mut p;
        Response::page(req, &p)
    };
    let (g, u) = (games.clone(), users.clone());
    let new = move |req: &Request| {
        let user = match me(&u, req) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let Some(kind) = param(req, "kind") else { return Response::bad_request("`kind` is required") };
        let opponents: Vec<String> = param(req, "opponent").filter(|o| !o.trim().is_empty()).map(|o| vec![o.trim().to_string()]).unwrap_or_default();
        let second = matches!(param(req, "color").as_deref(), Some("second" | "black"));
        let opts = param(req, "options").map(|s| parse_options(&s)).unwrap_or_else(Value::object);
        match g.create(user, kind.trim(), &opts, &opponents, second, 2) {
            Ok(x) => Response::redirect(&format!("/games/play?id={}", x.id)),
            Err(e) => fail(e),
        }
    };
    let (g, u) = (games.clone(), users.clone());
    let play = move |req: &Request| {
        let user = match me(&u, req) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let id = match game_id(req) {
            Ok(i) => i,
            Err(r) => return r,
        };
        let mut note = None;
        if req.method == router::Method::Post {
            if let Some(m) = param(req, "move") {
                if let Err(e) = g.play(&id, &user, &m) {
                    note = Some(format!("Not allowed: {e}"));
                }
            }
        }
        match g.get_for(&id, &user) {
            Some(x) => Response::page(req, &play_page(&g, &x, &user, note)),
            None => Response::not_found(),
        }
    };
    let (g, u) = (games.clone(), users.clone());
    let join = move |req: &Request| {
        let user = match me(&u, req) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let id = match game_id(req) {
            Ok(i) => i,
            Err(r) => return r,
        };
        match g.join(&id, &user) {
            Ok(x) => Response::redirect(&format!("/games/play?id={}", x.id)),
            Err(e) => fail(e),
        }
    };
    let (g, u) = (games, users);
    let resign = move |req: &Request| {
        let user = match me(&u, req) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let id = match game_id(req) {
            Ok(i) => i,
            Err(r) => return r,
        };
        match g.resign(&id, &user) {
            Ok(x) => Response::redirect(&format!("/games/play?id={}", x.id)),
            Err(e) => fail(e),
        }
    };
    Router::new()
        .get("/", index)
        .tag("games/authed")
        .post("/new", new)
        .tag("games/authed")
        .get("/play", play.clone())
        .tag("games/authed")
        .post("/play", play)
        .tag("games/authed")
        .post("/join", join)
        .tag("games/authed")
        .post("/resign", resign)
        .tag("games/authed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use database::Database;

    fn setup() -> (Router, Router, String, String) {
        let db = Database::memory();
        let users = Users::with_config(db.scope("u").unwrap(), user::UsersConfig { password_iterations: 20, ..Default::default() }).unwrap();
        users.create_user("alice", "alice password", false).unwrap();
        users.create_user("bob", "bob password", false).unwrap();
        let c = |n: &str| format!("session_id={}", users.login(n, &format!("{n} password")).unwrap().1.id);
        let (ca, cb) = (c("alice"), c("bob"));
        let games = Games::new(db.scope("g").unwrap()).unwrap();
        (api(games.clone(), users.clone()), ui(games, users), ca, cb)
    }

    #[test]
    fn api_flow_between_two_users() {
        let (api, _, ca, cb) = setup();
        let post = |c: &str, p: &str, b: &str| api.handle(Request::post(p, b).with_header("cookie", c));
        let get = |c: &str, p: &str| api.handle(Request::get(p).with_header("cookie", c));
        assert_eq!(api.handle(Request::get("/kinds")).status, 401);
        assert_eq!(get(&ca, "/kinds").json_body().unwrap().get("games").unwrap().as_array().unwrap().len(), 6);
        let created = post(&ca, "/create", r#"{"kind":"chess"}"#);
        assert_eq!(created.status, 201, "{}", created.body_str());
        let id = created.json_body().unwrap().get("id").unwrap().as_str().unwrap().to_string();
        assert_eq!(get(&cb, "/open").json_body().unwrap().get("games").unwrap().as_array().unwrap().len(), 1);
        assert_eq!(post(&cb, "/join", &format!(r#"{{"id":"{id}"}}"#)).status, 200);
        assert_eq!(post(&ca, "/move", &format!(r#"{{"id":"{id}","move":"e2e4"}}"#)).status, 200);
        assert_eq!(post(&ca, "/move", &format!(r#"{{"id":"{id}","move":"d2d4"}}"#)).status, 400, "not alice's turn");
        let st = get(&cb, &format!("/state?id={id}")).json_body().unwrap();
        assert_eq!(st.get("your_turn").unwrap().as_bool(), Some(true));
        assert!(st.path("game.legal_moves").unwrap().as_array().unwrap().len() > 10);
        assert_eq!(post(&ca, "/create", r#"{"kind":"nope"}"#).status, 400);
        let s = post(&ca, "/sudoku/solve", r#"{"puzzle":"530070000600195000098000060800060003400803001700020006060000280000419005000080079"}"#).json_body().unwrap();
        assert_eq!(s.get("unique").unwrap().as_bool(), Some(true));
    }

    #[test]
    fn ui_pages_and_move_form() {
        let (_, ui, ca, _) = setup();
        let r = ui.handle(Request::post("/new", "kind=sudoku&options=seed%3D5").with_header("cookie", &ca).with_header("content-type", "application/x-www-form-urlencoded"));
        assert_eq!(r.status, 302, "{}", r.body_str());
        let loc = r.headers.get("location").unwrap().replace("/games", "");
        let page = ui.handle(Request::get(&loc).with_header("cookie", &ca));
        assert!(page.body_str().contains("Sudoku") && page.body_str().contains("Your move"), "{} {}", page.status, page.body_str());
        let bad = ui.handle(Request::post(&loc, "move=0+0+0").with_header("cookie", &ca).with_header("content-type", "application/x-www-form-urlencoded"));
        assert!(bad.body_str().contains("Not allowed"));
        assert!(ui.handle(Request::get("/").with_header("cookie", &ca)).body_str().contains("New game"));
        assert_eq!(ui.handle(Request::get("/")).status, 401);
    }
}
