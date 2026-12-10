use element::{Page, button, field, form, heading, link, text};
use router::{FeatureTrait, Request, Response, Router};
use utils::{Context, json_obj};

use crate::nlp::{Intent, Nlp, Understood};
use crate::router;

pub struct IntelligenceFeature;

/// `ctx.nlp()`: the natural-language service. Plug a [`crate::CommandSink`] in with
/// `ctx.nlp().set_sink(..)` to let confirmed commands change something.
pub trait ContextNlp {
    fn nlp(&self) -> Nlp;
}
impl ContextNlp for Context {
    fn nlp(&self) -> Nlp {
        self.get::<Nlp>().unwrap_or_default()
    }
}

fn arg(req: &Request, name: &str) -> Option<String> {
    req.query_param(name)
        .map(String::from)
        .or_else(|| req.json().ok().and_then(|b| b.get(name).and_then(|v| v.as_str().map(String::from))))
        .or_else(|| req.form().into_iter().find(|(k, _)| k == name).map(|(_, v)| v))
}

fn understood_json(text: &str, u: &Understood) -> utils::Value {
    let mut o = json_obj! {"text" => text};
    match &u.intent {
        Intent::Answer { input, text } => {
            o.set("kind", "answer");
            o.set("input", input.as_str());
            o.set("answer", text.as_str());
        }
        Intent::Command(c) => {
            o.set("kind", "command");
            o.set("description", c.describe());
            o.set("key", c.key.as_str());
            o.set("value", c.value.as_str());
            o.set("confirm_required", true);
            if let Some(t) = &u.token {
                o.set("token", t.as_str());
            }
        }
        Intent::Setting { key } => {
            o.set("kind", "setting");
            o.set("key", key.as_str());
            o.set("value", u.setting_value.clone());
        }
        Intent::Unknown(_) => o.set("kind", "unknown"),
        Intent::Refused(why) => {
            o.set("kind", "refused");
            o.set("reason", why.as_str());
        }
    }
    o
}

/// `POST /intelligence/nlp/understand` {text} and `POST /intelligence/nlp/confirm` {token}.
pub fn nlp_api(nlp: Nlp) -> Router {
    let n = nlp.clone();
    let understand = move |req: &Request| {
        let Some(t) = arg(req, "text") else { return Response::bad_request("`text` is required") };
        if t.len() > 2000 {
            return Response::bad_request("`text` is too long");
        }
        Response::json(&understood_json(&t, &n.understand(&t)))
    };
    let n = nlp.clone();
    let confirm = move |req: &Request| {
        let Some(t) = arg(req, "token") else { return Response::bad_request("`token` is required") };
        match n.confirm(&t) {
            Ok(msg) => Response::json(&json_obj! {"ok" => true, "result" => msg}),
            Err(e) => Response::error(409, e),
        }
    };
    let n = nlp;
    let cancel = move |req: &Request| {
        let Some(t) = arg(req, "token") else { return Response::bad_request("`token` is required") };
        Response::json(&json_obj! {"cancelled" => n.cancel(&t)})
    };
    Router::new()
        .post("/intelligence/nlp/understand", understand)
        .tag("intelligence/apis")
        .post("/intelligence/nlp/confirm", confirm)
        .tag("intelligence/apis")
        .post("/intelligence/nlp/cancel", cancel)
        .tag("intelligence/apis")
}

/// `GET /intelligence/ask?text=` shows the understanding; commands get a confirm form.
pub fn nlp_ui(nlp: Nlp) -> Router {
    let n = nlp.clone();
    let ask = move |req: &Request| {
        let q = req.query_param("text").unwrap_or("").to_string();
        let mut p = Page::new("Ask").add(heading(1, "Ask tunic")).add(form("/intelligence/ask", [field("Say something", "text", q.clone()), button("Ask")]));
        if !q.trim().is_empty() {
            let u = n.understand(&q);
            p = match (&u.intent, &u.token) {
                (Intent::Answer { input, text: a }, _) => p.add(text(format!("{input} = {a}"))),
                (Intent::Command(c), Some(t)) => p
                    .add(text(format!("Do you want me to {}?", c.describe())))
                    .add(form("/intelligence/ask/confirm", [field("Token", "token", t.clone()), button("Yes, do it")])),
                (Intent::Setting { key }, _) => p.add(text(format!("{key} = {}", u.setting_value.clone().unwrap_or_else(|| "(unavailable)".into())))),
                (Intent::Refused(why), _) => p.add(text(format!("I can't do that: {why}"))),
                _ => p.add(text("I did not understand that.")),
            };
        }
        Response::page(req, &p.add(link("/intelligence/forms", "Math forms")))
    };
    let n = nlp;
    let confirm = move |req: &Request| {
        let Some(t) = arg(req, "token") else { return Response::bad_request("`token` is required") };
        let msg = match n.confirm(&t) {
            Ok(m) => m,
            Err(e) => format!("Not done: {e}"),
        };
        Response::page(req, &Page::new("Ask").add(heading(1, "Ask tunic")).add(text(msg)).add(link("/intelligence/ask", "Ask again")))
    };
    Router::new().get("/intelligence/ask", ask).tag("intelligence/page").post("/intelligence/ask/confirm", confirm).tag("intelligence/page")
}

impl FeatureTrait for IntelligenceFeature {
    fn name(&self) -> &str {
        "intelligence"
    }
    fn description(&self) -> &str {
        "calculator, natural-language questions and (confirmed) commands, game AI search"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        if ctx.get::<Nlp>().is_none() {
            ctx.provide(Nlp::new());
        }
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        let (ui, _) = router().components("/intelligence");
        ui.merge(nlp_ui(ctx.nlp()).strip_prefix("/intelligence"))
    }
    fn api(&self, ctx: &Context) -> Router {
        let (_, api) = router().components("/intelligence");
        api.merge(nlp_api(ctx.nlp()).strip_prefix("/intelligence"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nlp_over_http() {
        let nlp = Nlp::new();
        let r = nlp_api(nlp.clone());
        let post = |p: &str, b: &str| r.handle(Request::post(p, b));
        let a = post("/intelligence/nlp/understand", r#"{"text":"what is 3 plus 4 times 2"}"#).json_body().unwrap();
        assert_eq!(a.get("answer").unwrap().as_str(), Some("11"));
        let c = post("/intelligence/nlp/understand", r#"{"text":"set the router port to 8080"}"#).json_body().unwrap();
        assert_eq!(c.get("kind").unwrap().as_str(), Some("command"));
        let token = c.get("token").unwrap().as_str().unwrap().to_string();
        // confirming without a sink does not run anything
        let r1 = post("/intelligence/nlp/confirm", &format!(r#"{{"token":"{token}"}}"#));
        assert_eq!(r1.status, 409);
        assert_eq!(post("/intelligence/nlp/understand", "{}").status, 400);
    }
}
