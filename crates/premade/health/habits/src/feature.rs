use database::{ContextDb, Uuid};
use element::{Page, heading, table};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, acting_user, owned_crud};
use utils::{Context, Setting, json_obj};

use crate::{Habits, today};

pub trait ContextHabits {
    fn habits(&self) -> Option<Habits>;
}
impl ContextHabits for Context {
    fn habits(&self) -> Option<Habits> {
        self.get::<Habits>()
    }
}

pub struct HabitsFeature;

impl FeatureTrait for HabitsFeature {
    fn name(&self) -> &str {
        "habits"
    }
    fn description(&self) -> &str {
        "daily habits with schedules, check-ins and streaks"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![Setting::str("habits.scope", Some("habits"), "database scope this feature stores its data in")]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("habits")?;
        let h = Habits::new(ctx.scope("habits", "habits")?).map_err(|e| e.to_string())?;
        ctx.provide(h);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        match (ctx.get::<Habits>(), ctx.get::<Users>()) {
            (Some(h), Some(u)) => ui(h, u),
            _ => Router::new(),
        }
    }
    fn api(&self, ctx: &Context) -> Router {
        match (ctx.get::<Habits>(), ctx.get::<Users>()) {
            (Some(h), Some(u)) => api(h, u),
            _ => Router::new(),
        }
    }
}

/// Today's habits with streaks. Mounted at `/habits`.
pub fn ui(hb: Habits, users: Users) -> Router {
    let page = move |req: &Request| {
        let me = match acting_user(&users, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let rows: Vec<Vec<String>> = hb
            .overview(&me, today())
            .iter()
            .map(|(h, cur, best, done)| {
                vec![h.name.clone(), if h.schedule.is_empty() { "daily".into() } else { h.schedule.join(" ") }, cur.to_string(), best.to_string(), if *done { "done".into() } else { "open".into() }]
            })
            .collect();
        let p = Page::new("Habits")
            .add(heading(1, "Habits"))
            .add(table(["Habit", "Schedule", "Streak", "Best", "Today"], rows))
            .add(element::text("Add habits and check in through the json api: POST /habits/create, POST /habits/checkin."));
        Response::page(req, &p)
    };
    Router::new().get("/", page).tag("habits/authed")
}

/// json crud on habits, check-ins and stats. Mounted at `/habits`.
pub fn api(hb: Habits, users: Users) -> Router {
    let (h, u) = (hb.clone(), users.clone());
    let checkin = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let body = req.json().ok();
        let id = body.as_ref().and_then(|b| b.get("habit")).and_then(|v| v.as_str()).map(String::from).or_else(|| req.query_param("habit").map(String::from)).and_then(|s| Uuid::parse(&s));
        let Some(id) = id else { return Response::bad_request("`habit` (uuid) is required") };
        let day = body.as_ref().and_then(|b| b.get("day")).and_then(|v| v.as_u64()).or_else(|| req.query_param("day").and_then(|d| d.parse().ok())).unwrap_or_else(today);
        match h.check_in(&me, &id, day) {
            Ok(()) => Response::json(&json_obj! {"msg" => "ok", "day" => day}),
            Err(e) if e == "Nothing found" => Response::not_found(),
            Err(e) => Response::bad_request(e),
        }
    };
    let (h, u) = (hb.clone(), users.clone());
    let stats = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let v: Vec<_> = h
            .overview(&me, today())
            .iter()
            .map(|(x, cur, best, done)| json_obj! {"id" => x.id.to_string(), "name" => x.name.clone(), "current" => *cur as u64, "longest" => *best as u64, "done_today" => *done})
            .collect();
        Response::json(&json_obj! {"habits" => v})
    };
    Router::new()
        .post("/checkin", checkin)
        .tag("habits/apis")
        .get("/stats", stats)
        .tag("habits/apis")
        .merge(owned_crud(users, hb.habits).tagged("habits/apis"))
}
