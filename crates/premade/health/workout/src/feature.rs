use database::{ContextDb, Uuid};
use element::{Page, heading, table, text};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, acting_user, owned_crud};
use utils::{Context, Setting, json_obj, unix_now};

use crate::Workouts;

pub trait ContextWorkouts {
    fn workouts(&self) -> Option<Workouts>;
}
impl ContextWorkouts for Context {
    fn workouts(&self) -> Option<Workouts> {
        self.get::<Workouts>()
    }
}

pub struct WorkoutFeature;

impl FeatureTrait for WorkoutFeature {
    fn name(&self) -> &str {
        "workout"
    }
    fn description(&self) -> &str {
        "workout log: runs, rides, gym sessions, weekly totals"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![Setting::str("workout.scope", Some("workout"), "database scope this feature stores its data in")]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("workout")?;
        let w = Workouts::new(ctx.scope("workout", "workout")?).map_err(|e| e.to_string())?;
        ctx.provide(w);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        match (ctx.get::<Workouts>(), ctx.get::<Users>()) {
            (Some(w), Some(u)) => ui(w, u),
            _ => Router::new(),
        }
    }
    fn api(&self, ctx: &Context) -> Router {
        match (ctx.get::<Workouts>(), ctx.get::<Users>()) {
            (Some(w), Some(u)) => api(w, u),
            _ => Router::new(),
        }
    }
}

fn range(req: &Request) -> (u64, u64) {
    let now = unix_now();
    let from = req.query_param("from").and_then(|s| s.parse().ok()).unwrap_or(now.saturating_sub(7 * 86400));
    let to = req.query_param("to").and_then(|s| s.parse().ok()).unwrap_or(now + 1);
    (from, to)
}

/// Recent sessions and totals. Mounted at `/workout`.
pub fn ui(ws: Workouts, users: Users) -> Router {
    let page = move |req: &Request| {
        let me: Uuid = match acting_user(&users, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let (from, to) = range(req);
        let s = ws.stats(&me, from, to);
        let rows: Vec<Vec<String>> = ws
            .between(&me, from, to)
            .iter()
            .map(|w| {
                vec![
                    utils::unix_to_date(w.performed_at),
                    w.name.clone(),
                    w.kind.clone(),
                    format!("{:.0}", w.duration_minutes),
                    format!("{:.1}", w.distance_km),
                    w.pace().map(|p| format!("{p:.1}")).unwrap_or_default(),
                    format!("{:.0}", w.kcalories_burned),
                ]
            })
            .collect();
        let p = Page::new("Workouts")
            .add(heading(1, "Workouts"))
            .add(text(format!(
                "{} session(s), {:.0} min, {:.1} km, {:.0} kcal",
                s.sessions, s.minutes, s.distance_km, s.kcalories
            )))
            .add(table(["Day", "Name", "Kind", "Min", "Km", "Min/km", "kcal"], rows));
        Response::page(req, &p)
    };
    Router::new().get("/", page).tag("workout/authed")
}

/// json crud and totals. Mounted at `/workout`.
pub fn api(ws: Workouts, users: Users) -> Router {
    let (w, u) = (ws.clone(), users.clone());
    let stats = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let (from, to) = range(req);
        let s = w.stats(&me, from, to);
        Response::json(&json_obj! {"sessions" => s.sessions, "minutes" => s.minutes, "distance_km" => s.distance_km, "kcalories" => s.kcalories})
    };
    Router::new()
        .get("/stats", stats)
        .tag("workout/apis")
        .merge(owned_crud(users, ws.table).tagged("workout/apis"))
}
