use std::net::SocketAddr;

use element::{Page, heading, table, text};
use messaging::Messages;
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, admin_handler};
use utils::{Context, Setting, json_obj};

use crate::XmppServer;

#[derive(Clone, Copy, Debug)]
pub struct XmppAddr(pub SocketAddr);

pub struct XmppFeature;

impl FeatureTrait for XmppFeature {
    fn name(&self) -> &str {
        "xmpp"
    }
    fn description(&self) -> &str {
        "XMPP c2s subset over the messaging groups (no TLS, groupchat only)"
    }
    fn mount_point(&self) -> String {
        "/xmpp".into()
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user", "messaging"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::int("xmpp.port", Some(5222), "client-to-server port"),
            Setting::str("xmpp.bind", Some("127.0.0.1"), "address to listen on (there is no TLS: keep it local)"),
            Setting::str("xmpp.domain", Some("localhost"), "XMPP domain of the JIDs"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        let users = ctx.users("xmpp")?;
        let msgs = ctx.get::<Messages>().ok_or("`xmpp` needs the `messaging` feature")?;
        let domain = ctx.config.str("xmpp.domain").unwrap_or_else(|| "localhost".into());
        let server = XmppServer::new(users, msgs, &domain);
        let addr = format!("{}:{}", ctx.config.str("xmpp.bind").unwrap_or_else(|| "127.0.0.1".into()), ctx.config.int("xmpp.port").unwrap_or(5222));
        let (bound, handle) = server.start(&addr, &ctx.shutdown).map_err(|e| format!("xmpp on {addr}: {e}"))?;
        ctx.spawn(handle);
        ctx.provide(XmppAddr(bound));
        ctx.provide(server);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        let (Some(s), Some(u), Some(a)) = (ctx.get::<XmppServer>(), ctx.get::<Users>(), ctx.get::<XmppAddr>()) else { return Router::new() };
        Router::new()
            .get(
                "/",
                admin_handler(u, move |req: &Request| {
                    let rows: Vec<Vec<String>> = s.online().into_iter().map(|j| vec![j]).collect();
                    let p = Page::new("XMPP")
                        .add(heading(1, "XMPP"))
                        .add(text(format!("domain {} listening on {} (no TLS)", s.domain, a.0)))
                        .add(table(["Online resources"], rows));
                    Response::page(req, &p)
                }),
            )
            .tag("xmpp/admin")
    }
    fn api(&self, ctx: &Context) -> Router {
        let (Some(s), Some(u), Some(a)) = (ctx.get::<XmppServer>(), ctx.get::<Users>(), ctx.get::<XmppAddr>()) else { return Router::new() };
        Router::new()
            .get(
                "/status",
                admin_handler(u, move |_: &Request| {
                    Response::json(&json_obj! {"domain" => s.domain.clone(), "listen" => a.0.to_string(), "online" => s.online()})
                }),
            )
            .tag("xmpp/apis")
    }
}

