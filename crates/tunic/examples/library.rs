//! `cargo run --example library` : a website with a tunic app next to it (function method).
use tunic::{App, Router, Value};

fn main() {
    App::new("")
        .nest(
            App::new("shop")
                .nest(App::tunic("tunic").user().storage().store())
                .router(
                    Router::new("index")
                        .get("public", "/", || "<h1>Welcome</h1>")
                        .instead("store/page", "/store", "$/shop/tunic/store/page")
                        .instead("store/apis", "/api/store", "$/shop/tunic/store/apis")
                        .get("admin", "/admin", || "admin only"),
                ),
        )
        .default_value("router.protocols.http", Value::Int(9000))
        .start()
        .expect("start")
        .wait();
}
