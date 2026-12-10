//! The `utils` and `element` crates as features. They sit below the router, so their dashboards
//! live here, in the crate that ties the core together.

use element::{NativeView, Page, Target, Widget, button, code, field, form, heading, link, list, table, text};
use router::{FeatureTrait, Request, Response, Router};
use utils::{Context, Value, json_obj};

fn redact(rendered: &str) -> String {
    rendered
        .lines()
        .map(|l| match l.split_once('=') {
            Some((k, _)) if ["token", "password", "secret", "key"].iter().any(|w| k.to_ascii_lowercase().contains(w)) => format!("{}= \"***\"", k),
            _ => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub struct UtilsFeature;

impl FeatureTrait for UtilsFeature {
    fn name(&self) -> &str {
        "utils"
    }
    fn description(&self) -> &str {
        "dashboard of the settings in effect (secrets hidden), the running features and the time"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.provide(Started(utils::unix_now()));
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        let (cfg, started) = (redact(&ctx.config.render()), ctx.get::<Started>().map(|s| s.0).unwrap_or(0));
        let features = ctx.enabled().to_vec();
        Router::new()
            .get("/", move |req: &Request| {
                Response::page(
                    req,
                    &Page::new("Settings")
                        .add(heading(1, "Settings in effect"))
                        .add(text(format!("Running since {} UTC. Features: {}", utils::unix_to_date(started), features.join(", "))))
                        .add(code(cfg.clone())),
                )
            })
            .tag("utils/admin")
    }
    fn api(&self, ctx: &Context) -> Router {
        let (cfg, started) = (redact(&ctx.config.render()), ctx.get::<Started>().map(|s| s.0).unwrap_or(0));
        let features = ctx.enabled().to_vec();
        let f2 = features.clone();
        Router::new()
            .get("/config", move |_: &Request| Response::json(&json_obj! {"config" => cfg.clone()}))
            .tag("utils/admin")
            .get("/info", move |_: &Request| Response::json(&json_obj! {"version" => env!("CARGO_PKG_VERSION"), "now" => utils::unix_now(), "started" => started, "features" => f2.clone()}))
            .tag("utils/apis")
    }
}

#[derive(Clone)]
struct Started(u64);

pub struct ElementFeature;

pub fn widget_json(w: &Widget) -> Value {
    let list = |v: &[Widget]| Value::Array(v.iter().map(widget_json).collect());
    match w {
        Widget::Heading { level, text } => json_obj! {"widget" => "heading", "level" => *level as u64, "text" => text.clone()},
        Widget::Text(t) => json_obj! {"widget" => "text", "text" => t.clone()},
        Widget::Link { href, label } => json_obj! {"widget" => "link", "href" => href.clone(), "label" => label.clone()},
        Widget::Button { label } => json_obj! {"widget" => "button", "label" => label.clone()},
        Widget::Input { name, label, value, multiline } => json_obj! {"widget" => "input", "name" => name.clone(), "label" => label.clone(), "value" => value.clone(), "multiline" => *multiline},
        Widget::Form { action, children } => json_obj! {"widget" => "form", "action" => action.clone(), "children" => list(children)},
        Widget::Table { headers, rows } => json_obj! {"widget" => "table", "headers" => headers.clone(), "rows" => Value::Array(rows.iter().map(|r| Value::from(r.clone())).collect())},
        Widget::List(items) => json_obj! {"widget" => "list", "items" => list(items)},
        Widget::Code(c) => json_obj! {"widget" => "code", "text" => c.clone()},
        Widget::Image { src, alt } => json_obj! {"widget" => "image", "src" => src.clone(), "alt" => alt.clone()},
        Widget::Group(items) => json_obj! {"widget" => "group", "children" => list(items)},
    }
}

pub fn view_json(v: &NativeView) -> Value {
    json_obj! {"title" => v.title.clone(), "platform" => v.platform.name(), "widgets" => Value::Array(v.widgets.iter().map(widget_json).collect())}
}

/// A page with one of everything.
pub fn gallery() -> Page {
    Page::new("Elements")
        .add(heading(1, "Elements"))
        .add(heading(2, "Heading, text, link"))
        .add(text("Paragraph of text."))
        .add(link("/element/", "A link"))
        .add(heading(2, "List"))
        .add(list(["first", "second"]))
        .add(heading(2, "Table"))
        .add(table(["Name", "Value"], vec![vec!["a", "1"], vec!["b", "2"]]))
        .add(heading(2, "Form"))
        .add(form("/element/", [field("Name", "name", "value"), element::area("Message", "message", "text"), button("Send")]))
        .add(heading(2, "Code"))
        .add(code("fn main() {}"))
}

impl FeatureTrait for ElementFeature {
    fn name(&self) -> &str {
        "element"
    }
    fn description(&self) -> &str {
        "gallery of the UI elements and how they render for every device"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn start(&self, _ctx: &mut Context) -> Result<(), String> {
        Ok(())
    }
    fn ui(&self, _ctx: &Context) -> Router {
        Router::new()
            .get("/", |req: &Request| {
                let mut p = gallery();
                for t in Target::ALL {
                    p = p.add(link(format!("/element/render?target={}", t.name()), format!("Render for {}", t.name())));
                }
                Response::page(req, &p)
            })
            .tag("element/public")
            .get("/render", |req: &Request| {
                match Target::parse(req.query_param("target").unwrap_or("html-web")) {
                    None => Response::bad_request("unknown target"),
                    Some(Target::CreWeb) => Response::error(501, "CRE Web rendering is not implemented yet"),
                    Some(Target::HtmlWeb) => Response::html(gallery().to_html()),
                    Some(t) => Response::text(format!("{:#?}", gallery().to_native(t))),
                }
            })
            .tag("element/public")
    }
    fn api(&self, _ctx: &Context) -> Router {
        Router::new()
            .get("/targets", |_: &Request| Response::json(&json_obj! {"targets" => Target::ALL.iter().map(|t| t.name().to_string()).collect::<Vec<_>>()}))
            .tag("element/apis")
            .get("/gallery", |req: &Request| match Target::parse(req.query_param("target").unwrap_or("linux")) {
                Some(Target::CreWeb) => Response::error(501, "CRE Web rendering is not implemented yet"),
                Some(Target::HtmlWeb) => Response::json(&json_obj! {"html" => gallery().to_html()}),
                Some(t) => Response::json(&view_json(&gallery().to_native(t))),
                None => Response::bad_request("unknown target"),
            })
            .tag("element/apis")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_secrets_are_hidden() {
        let r = redact("node.token = \"hunter2\"\nrouter.bind = \"0.0.0.0\"\nuser.admin-password = \"x\"");
        assert!(!r.contains("hunter2") && !r.contains("= \"x\"") && r.contains("0.0.0.0"));
    }

    #[test]
    fn element_pages_and_json() {
        let f = ElementFeature;
        let (ui, api) = (f.ui(&Context::new(utils::Config::new(vec![]), utils::Shutdown::new(), "")), f.api(&Context::new(utils::Config::new(vec![]), utils::Shutdown::new(), "")));
        assert_eq!(ui.handle(Request::get("/")).status, 200);
        assert_eq!(ui.handle(Request::get("/render?target=cre-web")).status, 501);
        assert_eq!(ui.handle(Request::get("/render?target=android")).status, 200);
        assert_eq!(api.handle(Request::get("/gallery?target=ios")).status, 200);
        assert_eq!(api.handle(Request::get("/gallery?target=cre-web")).status, 501);
        assert_eq!(api.handle(Request::get("/gallery?target=nope")).status, 400);
        let j = String::from_utf8_lossy(&api.handle(Request::get("/targets")).body).into_owned();
        assert!(j.contains("html-web") && j.contains("cre-web"));
    }
}
