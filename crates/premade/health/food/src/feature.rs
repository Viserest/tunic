use database::ContextDb;
use router::{FeatureTrait, Router};
use user::ContextUsers;
use utils::{Context, Setting};

use crate::{Food, router};
use user::Users;
use workout::Workouts;

pub struct FoodFeature;

impl FoodFeature {
    fn split(ctx: &Context) -> (Router, Router) {
        match (ctx.get::<Food>(), ctx.get::<Users>()) {
            (Some(f), Some(u)) => router(f, u, ctx.get::<Workouts>()).components("/food"),
            _ => (Router::new(), Router::new()),
        }
    }
}

impl FeatureTrait for FoodFeature {
    fn name(&self) -> &str {
        "food"
    }
    fn description(&self) -> &str {
        "ingredients, meals and daily nutrition totals (calories burned come from workout)"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![Setting::str("food.scope", Some("food"), "database scope this feature stores its data in")]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("food")?;
        let f = Food::new(ctx.scope("food", "food")?).map_err(|e| e.to_string())?;
        ctx.provide(f);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        Self::split(ctx).0
    }
    fn api(&self, ctx: &Context) -> Router {
        Self::split(ctx).1
    }
}
