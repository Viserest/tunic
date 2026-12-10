//! Node dashboard: who this node is, which peers it sees and what each can do.

use std::sync::Arc;

use element::{Page, button, field, form, heading, section, table, text};
use router::{Request, Response, Router};
use utils::{Context, Value, json_obj};

use crate::Node;

fn peers_page(node: &Arc<Node>) -> Page {
    let me = node.identity();
    let mut page = Page::new("Node").add(heading(1, "Node"));
    page = page.add(table(
        ["", ""],
        vec![
            vec!["name".to_string(), me.name.clone()],
            vec!["id".into(), me.id.to_string()],
            vec!["address".into(), me.addr.clone().unwrap_or_else(|| "(no open port)".into())],
            vec!["mesh token".into(), if node.token_set() { "required".into() } else { "none: anyone may join".into() }],
            vec!["abilities".into(), node.roles().join(", ")],
        ],
    ));
    page = page.add(heading(2, "Peers"));
    let rows: Vec<Vec<String>> = node
        .peers()
        .into_iter()
        .map(|p| {
            vec![
                p.name.clone(),
                p.id[..8].to_string(),
                p.addr.clone().unwrap_or_else(|| "-".into()),
                if p.direct { "direct".into() } else { format!("via {}", p.via.as_deref().map(|v| &v[..8]).unwrap_or("?")) },
                format!("{}s ago", p.last_seen_secs),
                p.capabilities.join(", "),
            ]
        })
        .collect();
    page = page.add(if rows.is_empty() {
        section([text("No peers yet.")])
    } else {
        section([table(["name", "id", "address", "link", "seen", "abilities"], rows)])
    });
    page.add(section([form(
        "/node/join",
        [field("Join the node at", "address", ""), button("Join")],
    )]))
}

pub fn ui(node: Option<Arc<Node>>) -> Router {
    let (a, b) = (node.clone(), node);
    Router::new()
        .get("/", move |req: &Request| match &a {
            Some(n) => Response::page(req, &peers_page(n)),
            None => Response::page(req, &Page::new("Node").add(text("The node is not running (enable it with node.enabled)."))),
        })
        .tagged("node/admin")
        .merge(
            Router::new()
                .post("/join", move |req: &Request| {
                    let Some(n) = &b else { return Response::bad_request("the node is not running") };
                    let addr = req.form().into_iter().find(|(k, _)| k == "address").map(|(_, v)| v).unwrap_or_default();
                    match n.hello(addr.trim()) {
                        Ok(_) => Response::redirect("/node"),
                        Err(e) => Response::bad_request(e),
                    }
                })
                .tagged("node/admin"),
        )
}

pub fn api(node: Option<Arc<Node>>) -> Router {
    let (a, b, c) = (node.clone(), node.clone(), node);
    Router::new()
        .get("/peers", move |_: &Request| match &a {
            Some(n) => Response::json(&n.peers_json()),
            None => Response::json(&json_obj! {"self" => Value::Null, "peers" => Value::Array(vec![])}),
        })
        .get("/self", move |_: &Request| match &b {
            Some(n) => Response::json(&n.peers_json().get("self").cloned().unwrap_or(Value::Null)),
            None => Response::not_found(),
        })
        .post("/join", move |req: &Request| {
            let Some(n) = &c else { return Response::bad_request("the node is not running") };
            let addr = req.json().ok().and_then(|v| v.get("address").and_then(|a| a.as_str().map(String::from))).unwrap_or_default();
            match n.hello(&addr) {
                Ok(i) => Response::json(&json_obj! {"id" => i.id.to_string(), "name" => i.name}),
                Err(e) => Response::bad_request(e),
            }
        })
        .tagged("node/admin")
}

pub fn node_of(ctx: &Context) -> Option<Arc<Node>> {
    ctx.get::<Arc<Node>>()
}
