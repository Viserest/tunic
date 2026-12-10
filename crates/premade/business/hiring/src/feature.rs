use database::{ContextDb, Uuid};
use element::{Page, button, field, form, heading, table, text};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, owned_crud};
use utils::{Context, Setting, json_obj};

use crate::{Hiring, Stage};

pub trait ContextHiring {
    fn hiring(&self) -> Option<Hiring>;
}
impl ContextHiring for Context {
    fn hiring(&self) -> Option<Hiring> {
        self.get::<Hiring>()
    }
}

pub struct HiringFeature;

impl FeatureTrait for HiringFeature {
    fn name(&self) -> &str {
        "hiring"
    }
    fn description(&self) -> &str {
        "job postings, public application form, paper entry and applicant pipeline"
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![Setting::str("hiring.scope", Some("hiring"), "database scope this feature stores its data in")]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("hiring")?;
        let h = Hiring::new(ctx.scope("hiring", "hiring")?).map_err(|e| e.to_string())?;
        ctx.provide(h);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        match (ctx.get::<Hiring>(), ctx.get::<Users>()) {
            (Some(h), Some(u)) => ui(h, u),
            _ => Router::new(),
        }
    }
    fn api(&self, ctx: &Context) -> Router {
        match (ctx.get::<Hiring>(), ctx.get::<Users>()) {
            (Some(h), Some(u)) => api(h, u),
            _ => Router::new(),
        }
    }
}

fn form_value(req: &Request, k: &str) -> String {
    req.form().into_iter().find(|(n, _)| n == k).map(|(_, v)| v).unwrap_or_default()
}

/// May this request read the applications of `posting`?
fn may_see(users: &Users, h: &Hiring, req: &Request, posting: &Uuid) -> Result<(), Response> {
    let me = users.from_request(req).ok_or_else(Response::unauthorized)?;
    if me.is_admin || h.owns(&me.id, posting) { Ok(()) } else { Err(Response::forbidden()) }
}

/// Public: open postings and the application form. Employer: applicants per posting.
pub fn ui(h: Hiring, users: Users) -> Router {
    let hh = h.clone();
    let jobs = move |req: &Request| {
        let rows: Vec<Vec<String>> = hh.postings.find(|p| p.open).unwrap_or_default().iter().map(|p| vec![p.title.clone(), p.location.clone(), format!("/hiring/apply?posting={}", p.id)]).collect();
        let mut p = Page::new("Jobs").add(heading(1, "Open positions")).add(table(["Position", "Location"], rows.iter().map(|r| r[..2].to_vec()).collect::<Vec<_>>()));
        for r in &rows {
            p = p.add(element::link(r[2].clone(), format!("Apply: {}", r[0])));
        }
        Response::page(req, &p)
    };
    let hh = h.clone();
    let apply_form = move |req: &Request| {
        let Some(p) = req.query_param("posting").and_then(Uuid::parse).and_then(|id| hh.postings.get(&id).ok().flatten()).filter(|p| p.open) else {
            return Response::error(404, "Nothing found");
        };
        let pg = Page::new("Apply")
            .add(heading(1, p.title.clone()))
            .add(text(p.description.clone()))
            .add(form(
                format!("/hiring/apply?posting={}", p.id),
                [field("Name", "name", ""), field("Email", "email", ""), field("Phone", "phone", ""), element::area("Resume / cover letter", "resume", ""), button("Apply")],
            ));
        Response::page(req, &pg)
    };
    let hh = h.clone();
    let apply_post = move |req: &Request| {
        let Some(id) = req.query_param("posting").and_then(Uuid::parse) else { return Response::bad_request("`posting` is required") };
        match hh.apply(&id, "online", &form_value(req, "name"), &form_value(req, "email"), &form_value(req, "phone"), &form_value(req, "resume")) {
            Ok(_) => Response::page(req, &Page::new("Thanks").add(heading(1, "Thank you, your application was received."))),
            Err(e) if e == "Nothing found" => Response::not_found(),
            Err(e) => Response::bad_request(e),
        }
    };
    let (hh, u) = (h, users);
    let applicants = move |req: &Request| {
        let Some(id) = req.query_param("posting").and_then(Uuid::parse) else { return Response::bad_request("`posting` is required") };
        if let Err(r) = may_see(&u, &hh, req, &id) {
            return r;
        }
        let rows: Vec<Vec<String>> = hh.for_posting(&id).iter().map(|a| vec![a.name.clone(), a.email.clone(), a.source.clone(), a.stage.clone()]).collect();
        Response::page(req, &Page::new("Applicants").add(heading(1, "Applicants")).add(table(["Name", "Email", "Source", "Stage"], rows)))
    };
    Router::new()
        .get("/", jobs)
        .tag("hiring/public")
        .get("/apply", apply_form)
        .tag("hiring/public")
        .post("/apply", apply_post)
        .tag("hiring/public")
        .get("/applicants", applicants)
        .tag("hiring/authed")
}

/// json: postings crud (own postings), paper entry, stage moves, notes, hired export.
pub fn api(h: Hiring, users: Users) -> Router {
    let (hh, u) = (h.clone(), users.clone());
    let list = move |req: &Request| {
        let Some(id) = req.query_param("posting").and_then(Uuid::parse) else { return Response::bad_request("`posting` is required") };
        if let Err(r) = may_see(&u, &hh, req, &id) {
            return r;
        }
        use database::Record;
        let v: Vec<_> = hh.for_posting(&id).iter().map(|a| a.public_value()).collect();
        Response::json(&json_obj! {"applications" => v})
    };
    let (hh, u) = (h.clone(), users.clone());
    let paper = move |req: &Request| {
        let b = match req.json() {
            Ok(b) => b,
            Err(e) => return Response::bad_request(e),
        };
        let g = |k: &str| b.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let Some(id) = Uuid::parse(&g("posting")) else { return Response::bad_request("`posting` is required") };
        if let Err(r) = may_see(&u, &hh, req, &id) {
            return r;
        }
        match hh.apply(&id, "paper", &g("name"), &g("email"), &g("phone"), &g("resume")) {
            Ok(a) => Response::json(&json_obj! {"id" => a.id.to_string()}).status(201),
            Err(e) => Response::bad_request(e),
        }
    };
    let (hh, u) = (h.clone(), users.clone());
    let advance = move |req: &Request| {
        let b = match req.json() {
            Ok(b) => b,
            Err(e) => return Response::bad_request(e),
        };
        let g = |k: &str| b.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let Some(id) = Uuid::parse(&g("application")) else { return Response::bad_request("`application` is required") };
        let Some(a) = hh.applications.get(&id).ok().flatten() else { return Response::not_found() };
        if let Err(r) = may_see(&u, &hh, req, &a.posting) {
            return r;
        }
        let Some(to) = Stage::parse(&g("stage")) else { return Response::bad_request("unknown stage") };
        match hh.move_to(&id, to, &g("note")) {
            Ok(a) => Response::json(&json_obj! {"stage" => a.stage}),
            Err(e) => Response::bad_request(e),
        }
    };
    let (hh, u) = (h.clone(), users.clone());
    let note = move |req: &Request| {
        let b = match req.json() {
            Ok(b) => b,
            Err(e) => return Response::bad_request(e),
        };
        let g = |k: &str| b.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let Some(id) = Uuid::parse(&g("application")) else { return Response::bad_request("`application` is required") };
        let Some(a) = hh.applications.get(&id).ok().flatten() else { return Response::not_found() };
        if let Err(r) = may_see(&u, &hh, req, &a.posting) {
            return r;
        }
        match hh.note(&id, &g("text")) {
            Ok(()) => Response::json(&json_obj! {"msg" => "ok"}),
            Err(e) => Response::bad_request(e),
        }
    };
    let (hh, u) = (h.clone(), users.clone());
    let hired = move |req: &Request| {
        let Some(id) = req.query_param("posting").and_then(Uuid::parse) else { return Response::bad_request("`posting` is required") };
        if let Err(r) = may_see(&u, &hh, req, &id) {
            return r;
        }
        Response::bytes("text/csv; charset=utf-8", hh.hired_csv(&id).into_bytes())
    };
    let hh = h.clone();
    // the public may read open postings
    let open = move |_: &Request| {
        let v: Vec<_> = hh.postings.find(|p| p.open).unwrap_or_default().iter().map(|p| json_obj! {"id" => p.id.to_string(), "title" => p.title.clone(), "location" => p.location.clone(), "description" => p.description.clone()}).collect();
        Response::json(&json_obj! {"postings" => v})
    };
    Router::new()
        .get("/open", open)
        .tag("hiring/public")
        .get("/applications", list)
        .tag("hiring/apis")
        .post("/applications/paper", paper)
        .tag("hiring/apis")
        .post("/applications/advance", advance)
        .tag("hiring/apis")
        .post("/applications/note", note)
        .tag("hiring/apis")
        .get("/hired.csv", hired)
        .tag("hiring/apis")
        .nest("/postings", owned_crud(users, h.postings).tagged("hiring/apis"))
}
