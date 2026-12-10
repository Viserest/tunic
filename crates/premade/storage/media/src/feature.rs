use database::ContextDb;
use router::{FeatureTrait, Router};
use user::ContextUsers;
use utils::{Context, Setting};

use crate::{LibraryKind, Media, router};
use user::Users;

pub struct MediaFeature;

impl MediaFeature {
    fn split(ctx: &Context) -> (Router, Router) {
        match (ctx.get::<Media>(), ctx.get::<Users>()) {
            (Some(m), Some(u)) => router(m, u, "/user/login").components("/media"),
            _ => (Router::new(), Router::new()),
        }
    }
}

impl FeatureTrait for MediaFeature {
    fn name(&self) -> &str {
        "media"
    }
    fn description(&self) -> &str {
        "media libraries (a drive directory of movies, shows, music, ...) with a streaming-site interface"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("media.scope", Some("media"), "database scope this feature stores its data in"),
            Setting::map("media.libraries", "libraries to keep in sync with this list: name=kind:/path"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("media")?;
        let m = Media::new(ctx.scope("media", "media")?).map_err(|e| e.to_string())?;
        for (name, spec) in ctx.config.map("media.libraries") {
            let (kind, path) = spec
                .split_once(':')
                .ok_or_else(|| format!("media.libraries.{name}: expected kind:/path, got `{spec}`"))?;
            let kind = LibraryKind::parse(kind).ok_or_else(|| format!("media.libraries.{name}: unknown kind `{kind}`"))?;
            m.add_library(&name, path, kind).map_err(|e| format!("media.libraries.{name}: {e}"))?;
        }
        ctx.provide(m);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        Self::split(ctx).0
    }
    fn api(&self, ctx: &Context) -> Router {
        Self::split(ctx).1
    }
}
