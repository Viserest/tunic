use database::ContextDb;
use router::{FeatureTrait, Router};
use user::ContextUsers;
use utils::{Context, Setting};

use crate::{Calendar, router};
use user::Users;

pub struct CalendarFeature;

impl CalendarFeature {
    fn split(ctx: &Context) -> (Router, Router) {
        match (ctx.get::<Calendar>(), ctx.get::<Users>()) {
            (Some(c), Some(u)) => router(c, u).components("/calendar"),
            _ => (Router::new(), Router::new()),
        }
    }
}

impl FeatureTrait for CalendarFeature {
    fn name(&self) -> &str {
        "calendar"
    }
    fn description(&self) -> &str {
        "events with place and time, reminders, iCalendar export"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![Setting::str("calendar.scope", Some("calendar"), "database scope this feature stores its data in")]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("calendar")?;
        let c = Calendar::new(ctx.scope("calendar", "calendar")?).map_err(|e| e.to_string())?;
        ctx.provide(c);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        Self::split(ctx).0
    }
    fn api(&self, ctx: &Context) -> Router {
        Self::split(ctx).1
    }
}
