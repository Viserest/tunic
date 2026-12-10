//! The tunic client in HTML Web mode: a small local server (default <http://127.0.0.1:8081>)
//! that shows the UI of a tunic node in any browser. The node is `--client.node host:port`
//! (default 127.0.0.1:8080); pages render as html there, so nothing but a browser is needed.
//!
//! The native clients (Linux, Windows, macOS, iOS, Android) draw `element::NativeView`s, which
//! `GET /element/gallery?target=<platform>` of any node demonstrates; the toolkit bindings
//! (egui and friends) are outside this workspace. CRE Web is `unimplemented!()` in `element`.

use tunic_facade::router::{FeatureTrait, proxy_handler};
use tunic_facade::utils::{Context, Setting, Value};
use tunic_facade::{App, Router};

struct Client;

impl FeatureTrait for Client {
    fn name(&self) -> &str {
        "client"
    }
    fn description(&self) -> &str {
        "show the UI of a tunic node in a browser"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn mount_point(&self) -> String {
        "".into()
    }
    fn settings(&self) -> Vec<Setting> {
        vec![Setting::str("client.node", Some("127.0.0.1:8080"), "the node whose UI to show, host:port")]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        let node = ctx.config.str("client.node").unwrap_or_else(|| "127.0.0.1:8080".into());
        use tunic_facade::router::ContextRouter;
        ctx.mount(tunic_facade::router::Router::new().fallback(proxy_handler(&node)));
        Ok(())
    }
}

fn main() -> std::process::ExitCode {
    let app = App::new("")
        .feature(Client)
        .default_value("router.protocols.http", Value::Int(8081))
        .default_value("router.bind", Value::Str("127.0.0.1".into()))
        .default_value("database.mode", Value::Str("memory".into()));
    let _ = Router::new;
    tunic_facade::cli::main_with(app)
}
