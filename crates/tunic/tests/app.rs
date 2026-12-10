use tunic::{App, Features, Opt, Route, Router, Value, cb};
use router::Request;

fn quiet(app: App) -> App {
    app.default_value("database.mode", Value::Str("memory".into()))
        .default_value("router.protocols.http", Value::Bool(false))
        .default_value("user.admin-password", Value::Str("correct horse battery".into()))
        .default_value("user.password-iterations", Value::Int(10))
        .default_value("data.dir", Value::Str(std::env::temp_dir().join("tunic-test-data").display().to_string()))
}

fn body(r: &router::Response) -> String {
    String::from_utf8_lossy(&r.body).into_owned()
}

fn site() -> App {
    quiet(App::new(""))
        .nest(
            App::new("csigns")
                .nest(App::tunic("tunic").user().calendar().habits())
                .router(
                    Router::new("index")
                        .get("public", "/", || "home")
                        .get("public", "/about", |_: &Request| "about")
                        .instead("habits/page", "/habits", "$/csigns/tunic/habits/page")
                        .get("admin", "/admin", || "secret"),
                ),
        )
        .nest(App::tunic("tunic").user().documents())
}

#[test]
fn nested_apps_routers_and_instead() {
    let r = site().start().unwrap();
    assert_eq!(body(&r.handle(Request::get("/"))), "home");
    assert_eq!(body(&r.handle(Request::get("/about"))), "about");
    // the habits page of csigns/tunic is also published at /habits (needs a login: 401, not 404)
    assert_eq!(r.handle(Request::get("/habits/")).status, 401, "{}", body(&r.handle(Request::get("/habits/"))));
    // features of the apps below their app names
    assert_eq!(r.handle(Request::get("/csigns/tunic/habits/")).status, 401);
    assert_eq!(r.handle(Request::get("/tunic/documents/")).status, 401);
    assert_eq!(r.handle(Request::get("/nothing")).status, 404);
    let apps: Vec<_> = r.apps().iter().map(|a| a.path.clone()).collect();
    assert_eq!(apps, vec!["", "csigns", "csigns/tunic", "tunic"]);
    assert!(r.features().contains(&"csigns/tunic:user".to_string()) && r.features().contains(&"tunic:documents".to_string()));
    r.stop();
}

#[test]
fn apps_keep_their_data_apart() {
    let r = site().start().unwrap();
    let a: user::Users = r.get_in("csigns/tunic").unwrap();
    let b: user::Users = r.get_in("tunic").unwrap();
    a.create_user("only-in-a", "a long password", false).unwrap();
    assert!(a.find_by_name("only-in-a").is_some());
    assert!(b.find_by_name("only-in-a").is_none(), "scopes are prefixed with the app path");
    // both have their own admin
    assert!(a.find_by_name("admin").is_some() && b.find_by_name("admin").is_some());
    r.stop();
}

#[test]
fn structure_method_and_scope() {
    let app = quiet(App::new("")).nest(App::tunic_with(
        "tunic",
        Features { user: Opt::User { scope: "accounts" }, habits: Opt::Habits { scope: "h" }, ..Default::default() },
    ));
    let r = app.start().unwrap();
    // the feature `habits` pulled in `user`; the scope option is what the data lives in
    assert!(r.get_in::<user::Users>("tunic").is_some());
    let db = r.database();
    assert!(db.scope("tunic/accounts").is_ok());
    r.stop();
    let bad = quiet(App::new("")).nest(App::tunic_with("t", Features { user: Opt::Store { scope: "x" }, ..Default::default() }));
    assert!(bad.start().is_err());
}

#[test]
fn structure_routes_and_unknown_component() {
    let ok = quiet(App::new("")).router(Router::with_routes("r", vec![Route::Get { scope: "public", path: "/x", callback: cb(|| "x") }]));
    let r = ok.start().unwrap();
    assert_eq!(body(&r.handle(Request::get("/x"))), "x");
    r.stop();
    let bad = quiet(App::new("")).router(Router::new("r").instead("a", "/y", "$/nothing/page"));
    match bad.start() {
        Err(e) => assert!(e.contains("not a published component"), "{e}"),
        Ok(_) => panic!("should fail"),
    }
}

#[test]
fn admin_scope_is_loopback_only_by_default_and_tags_can_be_switched_off() {
    let r = site().start().unwrap();
    let remote: std::net::SocketAddr = "203.0.113.9:5000".parse().unwrap();
    let local: std::net::SocketAddr = "127.0.0.1:5000".parse().unwrap();
    assert_eq!(r.handle(Request::get("/admin").with_peer(local)).status, 200);
    assert_ne!(r.handle(Request::get("/admin").with_peer(remote)).status, 200, "admin routes are loopback only");
    assert_eq!(r.handle(Request::get("/about").with_peer(remote)).status, 200);
    r.stop();
    let app = site().default_value("router.tags.all", Value::Bool(false)).default_value("router.tags.enabled", Value::Array(vec![Value::Str("public".into())]));
    let r = app.start().unwrap();
    assert_eq!(body(&r.handle(Request::get("/about"))), "about");
    r.stop();
}

#[test]
fn disabled_apps_do_not_start_and_explicit_disable_wins() {
    let app = site();
    let mut c = app.config().unwrap();
    c.layer_cli(&["--apps.disabled".into(), "tunic".into(), "--disable".into(), "calendar".into()]).unwrap();
    let r = app.start_with(c).unwrap();
    assert!(r.get_in::<user::Users>("tunic").is_none());
    assert!(!r.features().iter().any(|f| f.ends_with(":calendar")));
    assert!(r.features().contains(&"csigns/tunic:habits".to_string()));
    r.stop();
}

#[test]
fn standard_app_serves_features_at_the_root_and_peers_file_is_written() {
    let dir = std::env::temp_dir().join(format!("tunic-std-{}", utils::Uuid::new_v4()));
    let app = quiet(App::standard())
        .default_value("data.dir", Value::Str(dir.display().to_string()))
        .default_value("node.enabled", Value::Bool(true))
        .default_value("habits.enabled", Value::Bool(true));
    let r = app.start().unwrap();
    assert_eq!(r.handle(Request::get("/habits/")).status, 401);
    assert_eq!(r.handle(Request::get("/node/peers")).status, 200, "peers are visible from outside through the node api");
    assert!(r.node().is_some());
    let file = tunic::cli::peers_file(r.config());
    r.stop();
    assert!(std::path::Path::new(&file).exists(), "peers file {file}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cli_settings_and_peers_command() {
    let app = App::standard();
    let (c, rest) = tunic::cli::load(&app, &["--join".into(), "10.0.0.1:7000".into(), "--enable".into(), "email".into(), "peers".into()], &|_| None).unwrap();
    assert_eq!(c.list("node.join"), vec!["10.0.0.1:7000"]);
    assert!(c.bool("email.enabled"));
    assert_eq!(rest, vec!["peers"]);
    assert!(tunic::cli::load(&app, &["--enable".into(), "nope".into()], &|_| None).is_err());
    let missing = tunic::cli::run(App::standard(), vec!["--data.dir".into(), "/nonexistent-tunic-dir".into(), "peers".into()]);
    assert!(missing.unwrap_err().contains("no peers file"));
}

#[test]
fn every_premade_feature_starts_together_and_answers() {
    let dir = std::env::temp_dir().join(format!("tunic-all-{}", utils::Uuid::new_v4()));
    let app = quiet(App::standard()).default_value("data.dir", Value::Str(dir.display().to_string()));
    let mut c = app.config().unwrap();
    let third = ["containers", "vnc", "ssh", "vpn", "git", "tor-node", "i2p-router", "jellyfin", "xmpp", "signal", "simplex"];
    let mut args = vec![];
    for (name, _, _) in App::feature_names() {
        if !third.contains(&name.as_str()) && !["database", "node", "router", "utils", "element"].contains(&name.as_str()) {
            args.push("--enable".to_string());
            args.push(name);
        }
    }
    c.layer_cli(&args).unwrap();
    let r = app.start_with(c).unwrap();
    for (name, _) in tunic::CATALOGUE {
        let on = r.features().iter().any(|f| f.ends_with(&format!(":{}", if *name == "storage" { "drive" } else { name })));
        let _ = on;
    }
    let mut missing = vec![];
    for (name, _, _) in App::feature_names() {
        if !third.contains(&name.as_str()) && !["database", "node", "router", "utils", "element"].contains(&name.as_str()) && !r.features().iter().any(|f| f.ends_with(&format!(":{name}"))) {
            missing.push(name);
        }
    }
    assert!(missing.is_empty(), "not running: {missing:?}");
    // every feature published a UI and an API component with routes in them
    let comps: std::collections::BTreeMap<String, usize> = r.components().into_iter().collect();
    let mut bad = vec![];
    for f in r.features() {
        let (path, name) = f.split_once(':').unwrap();
        for part in ["page", "apis"] {
            let addr = tunic::component_address(path, name, part);
            if comps.get(&addr).copied().unwrap_or(0) == 0 {
                bad.push(addr);
            }
        }
    }
    assert!(bad.is_empty(), "components without routes: {bad:?}");
    assert_eq!(r.handle(Request::get("/router/")).status, 200);
    r.stop();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn third_party_features_start_without_their_programs_and_publish_both_components() {
    let dir = std::env::temp_dir().join(format!("tunic-third-{}", utils::Uuid::new_v4()));
    let app = quiet(App::standard()).default_value("data.dir", Value::Str(dir.display().to_string()));
    let mut c = app.config().unwrap();
    let third = ["containers", "vnc", "ssh", "vpn", "git", "tor-node", "i2p-router", "jellyfin", "xmpp", "signal", "simplex"];
    let mut args = vec![];
    for t in third {
        args.push("--enable".to_string());
        args.push(t.to_string());
    }
    c.layer_cli(&args).unwrap();
    let r = match app.start_with(c) {
        Ok(r) => r,
        Err(e) => panic!("{e}"),
    };
    let comps: std::collections::BTreeMap<String, usize> = r.components().into_iter().collect();
    for t in third {
        for part in ["page", "apis"] {
            let addr = tunic::component_address("", t, part);
            assert!(comps.get(&addr).copied().unwrap_or(0) > 0, "{addr} has no routes");
        }
    }
    r.stop();
    let _ = std::fs::remove_dir_all(dir);
}
