# Tunic

One executable, many optional parts, all of them nodes of a distributed mesh. Use it as the `tunic`
binary (`apps/node`), configured by command line, `tunic.toml` or environment variables, or as a Rust
library: a tree of apps, each switching on the features it wants.

"Feature" means a switchable part (drive, calendar, hpc.worker, ...), not a cargo feature. Every
feature publishes a **UI** component (pages made of `element`s) and an **API** component, both
implementing `router::Feature`; the app publishes them at `$/<app path>/<feature>/page` and
`.../apis`.

## Layout

```text
apps/node             tunic daemon (tunic::cli::main_with(App::standard()))
apps/client           HTML Web client: a local proxy that shows a node's UI in a browser
crates/tunic          the crate external projects use (App, Router, Features, cli)
crates/core           utils, element, router, database, node + the utils/element dashboards
crates/premade        user (user contacts calling messaging email calendar social-media wallet maps)
                      storage (drive docs media)  health (habits food workout)
                      education (hpc games intelligence)  business (hiring store)
crates/third-party    containers vnc ssh vpn git tor-node i2p-router jellyfin xmpp signal simplex
```

Every group directory is itself a crate (`tunic-user`, `tunic-storage`, ...) that re-exports its
members and lists their features (`features()`).

## Library API

Function method (the standard API). One process runs the whole tree; the path of an app prefixes its
database scopes, so `csigns/tunic` and `tunic` never see each other's accounts.

```rust
use tunic::{App, Router};
fn main() {
    App::new("")
        .nest(App::new("csigns")
            .nest(App::tunic("tunic").user().storage().store())           // $/csigns/tunic
            .router(Router::new("index")                                   // $/csigns/index
                .get("public", "/", || {})
                .instead("store/page", "/store", "$/csigns/tunic/store/page")
                .instead("store/apis", "/api/store", "$/csigns/tunic/store/apis")
                .get("admin", "/admin", || {})))
        .nest(App::tunic("tunic").user().storage().documents().presentation().spreadsheet().illistrator())
        .start().unwrap().wait();
}
```

Structure method: `App::tunic_with("tunic", Features { user: Opt::User { scope: "user" }, ..Default::default() })`
and `Router::with_routes("index", vec![Route::Get { scope: "public", path: "/", callback: cb(|| {}) }])`.

A route's *scope* is its router tag: `router.tags.enabled`, `router.access` and the built in
"`admin` is loopback only" rule apply to it. Apps are served at `/<path>`; a plain `App::new` only
groups (its routers live at the parent's base). `.at("/x")` overrides.

## Settings

Defaults < environment (`TUNIC_ROUTER_PROTOCOLS_HTTP`) < `tunic.toml` (`--config`) < command line.
`tunic --help` lists every setting, `--list-features` the features, `--print-config` the result.
`--enable x` / `--disable x` switch features; `apps.disabled = ["csigns/tunic"]` keeps an app from
starting. `--join host:port` enters a mesh.

## Seeing peers from outside the process

* `tunic peers`: prints the node's peers file (`<data.dir>/peers.json`, rewritten on every change)
* `GET /node/peers` and `GET /node/self` on the running node (json)

## Not finished, or not verified (read before relying on it)

* **CRE Web**: `element::render_cre_web` and friends are `unimplemented!()` as requested.
* **Native clients**: `element` renders to a toolkit independent `NativeView`; no egui/UIKit/Compose
  binding exists in this workspace. `apps/client` is the HTML Web mode only.
* **Third party** crates were written from knowledge of the programs and are tested against fakes,
  never against the real daemons: signal (signal-cli JSON-RPC), simplex (CLI websocket), docker/podman,
  wireguard, i2pd, tor, x11vnc, git. `git` has no transport yet (repos are created and backed up, but
  push/pull over ssh/http is not served); `ssh` has no container fallback; `vnc` does not bundle noVNC;
  `xmpp` has no TLS and supports groupchat only.
* **Plain text everywhere**: SMTP/IMAP/POP3, XMPP, LDAP, the mesh transport's optional token. Put TLS in front.
* UIs link with absolute `/<feature>/...` paths, so a feature mounted below another prefix links wrongly.
* Email: no TLS, no attachment bodies (names only), IMAP is a subset, mail to other domains needs
  `email.relay`.
* Chess has no repetition rule; the maps A* works on an OSM extract you supply.
* Nothing was run on a real multi-machine mesh; the `Deployments` section of TODO.md is not implemented
  (only the peers view).
