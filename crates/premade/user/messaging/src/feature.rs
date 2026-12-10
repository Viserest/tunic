use database::ContextDb;
use router::{FeatureTrait, Router};
use user::ContextUsers;
use utils::{Context, Setting};

use crate::{Messages, relay::RelayServer, router};
use user::Users;

/// Address the line relay listens on.
#[derive(Clone, Copy, Debug)]
pub struct RelayAddr(pub std::net::SocketAddr);

pub struct MessagingFeature;

impl MessagingFeature {
    fn split(ctx: &Context) -> (Router, Router) {
        match (ctx.get::<Messages>(), ctx.get::<Users>()) {
            (Some(m), Some(u)) => router(m, u, ctx.config.str("messaging.ingest-token")).components("/message"),
            _ => (Router::new(), Router::new()),
        }
    }
}

impl FeatureTrait for MessagingFeature {
    fn name(&self) -> &str {
        "messaging"
    }
    fn description(&self) -> &str {
        "group chat, bridge ingest endpoint, line relay"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn mount_point(&self) -> String {
        "/message".into()
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("messaging.scope", Some("messaging"), "database scope this feature stores its data in"),
            Setting::str("messaging.ingest-token", None, "bearer token for POST /message/ingest/:source (endpoint is off without it)"),
            Setting::int("messaging.relay-port", None, "port of the line relay for bots (off without it; needs messaging.relay-token)"),
            Setting::str("messaging.relay-bind", Some("127.0.0.1"), "address of the line relay"),
            Setting::str("messaging.relay-token", None, "token clients send with `AUTH <token>`"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("messaging")?;
        let m = Messages::new(ctx.scope("messaging", "messaging")?).map_err(|e| e.to_string())?;
        if let Some(port) = ctx.config.int("messaging.relay-port") {
            let token = ctx.config.str("messaging.relay-token").ok_or("messaging.relay-port needs messaging.relay-token")?;
            let addr = format!(
                "{}:{}",
                ctx.config.str("messaging.relay-bind").unwrap_or_else(|| "127.0.0.1".into()),
                port
            );
            let relay = RelayServer::start(m.clone(), &addr, token, &ctx.shutdown)
                .map_err(|e| format!("messaging relay on {addr}: {e}"))?;
            ctx.provide(RelayAddr(relay.addr));
            ctx.spawn(std::thread::spawn(move || relay.join()));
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
